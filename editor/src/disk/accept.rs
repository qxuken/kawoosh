//! Keep the version accepted at the command, even when formatting delays
//! the save. Only the worker asks for its digest.
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use kawoosh_doc::{DiskHash, Stamp};

use super::{Conflict, Content, TIDY_MAX, hash_file, hash_reader};

#[derive(Debug)]
enum Source {
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    Clone(File),
    Pinned(File, Stamp),
    // A domain's second-resolution stamp cannot identify the bytes.
    Host(Vec<u8>),
}

#[derive(Debug)]
pub(super) struct Snapshot {
    source: Source,
    digest: OnceLock<io::Result<DiskHash>>,
}

impl Snapshot {
    pub(super) fn hash(&self) -> io::Result<DiskHash> {
        let result = self.digest.get_or_init(|| match &self.source {
            Source::Host(bytes) => Ok(kawoosh_doc::disk_hash(bytes)),
            #[cfg(any(target_vendor = "apple", target_os = "linux"))]
            Source::Clone(file) => hash_reader(file),
            Source::Pinned(file, stamp) => {
                let hash = hash_reader(file)?;
                if Stamp::from_metadata(&file.metadata()?) != Some(*stamp) {
                    return Err(io::Error::other("file changed during overwrite"));
                }
                Ok(hash)
            }
        });
        result
            .as_ref()
            .copied()
            .map_err(|e| io::Error::new(e.kind(), e.to_string()))
    }
}

// A private copy-on-write snapshot. Unlink it immediately, retaining
// only the open descriptor. No copying fallbacks on the command thread.
#[cfg(target_vendor = "apple")]
fn clone_file(file: &File, parent: &Path) -> io::Result<File> {
    use rustix::fs::{CWD, CloneFlags, fclonefileat};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix(".kawoosh-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let copy = dir.path().join("accepted");
    fclonefileat(file, CWD, &copy, CloneFlags::empty())?;
    File::open(copy)
}

#[cfg(target_os = "linux")]
fn clone_file(file: &File, parent: &Path) -> io::Result<File> {
    let copy = tempfile::tempfile_in(parent)?;
    rustix::fs::ioctl_ficlone(&copy, file)?;
    Ok(copy)
}

fn capture(path: &Path, stamp: Stamp) -> io::Result<Source> {
    if let Some(host) = kawoosh_doc::fs::remote(path) {
        let (fs, p) = host?;
        return Ok(Source::Host(fs.read(&p)?));
    }
    let mut options = File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1 | 4); // read and delete, deny in-place writers
    }
    let file = options.read(true).open(path)?;
    if Stamp::from_metadata(&file.metadata()?) != Some(stamp) {
        return Err(io::Error::other(Conflict(path.to_owned())));
    }
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    if let Some(parent) = path.parent()
        && let Ok(copy) = clone_file(&file, parent)
    {
        return Ok(Source::Clone(copy));
    }
    Ok(Source::Pinned(file, stamp))
}

pub(super) fn accepted(path: &Path, background: bool) -> io::Result<Option<(Stamp, Content)>> {
    let Some(stamp) = Stamp::probe(path)? else {
        return Ok(None);
    };
    let content = if background && stamp.len > TIDY_MAX as u64 {
        Content::Snapshot(Arc::new(Snapshot {
            source: capture(path, stamp)?,
            digest: OnceLock::new(),
        }))
    } else {
        Content::Hash(hash_file(path)?)
    };
    if Stamp::probe(path)? != Some(stamp) {
        return Err(io::Error::other(Conflict(path.to_owned())));
    }
    Ok(Some((stamp, content)))
}
