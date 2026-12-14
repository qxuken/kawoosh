//! Keep the version accepted at the command, even when formatting delays
//! the save. Only the worker asks for its digest.
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use kawoosh_doc::{DiskHash, Stamp};

use super::{Conflict, Content, TIDY_MAX, hash_file, hash_reader};

#[derive(Debug)]
enum Source {
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    Clone(File),
    Pinned(Mutex<Option<File>>, Stamp),
    // A domain's second-resolution stamp cannot identify the bytes.
    Host(Vec<u8>),
}

#[derive(Debug)]
pub(super) struct Snapshot {
    source: Source,
    digest: OnceLock<io::Result<DiskHash>>,
}

impl Snapshot {
    /// Freeze a pinned file before a rename changes its change time or
    /// an in-place writer needs exclusive access on Windows.
    pub(super) fn freeze_pinned(&self) -> io::Result<()> {
        if matches!(self.source, Source::Pinned(..)) {
            self.hash()?;
        }
        Ok(())
    }

    /// Compare an immutable clone directly, avoiding two full hashes.
    /// Positional reads keep the snapshot reusable across cloned targets.
    pub(super) fn matches_file(&self, path: &Path) -> io::Result<bool> {
        #[cfg(any(target_vendor = "apple", target_os = "linux"))]
        if let Source::Clone(copy) = &self.source {
            use std::os::unix::fs::FileExt;
            let file = File::open(path)?;
            let len = copy.metadata()?.len();
            if file.metadata()?.len() != len {
                return Ok(false);
            }
            let mut a = vec![0; super::WINDOW];
            let mut b = vec![0; super::WINDOW];
            let mut offset = 0;
            while offset < len {
                let n = (len - offset).min(super::WINDOW as u64) as usize;
                copy.read_exact_at(&mut a[..n], offset)?;
                file.read_exact_at(&mut b[..n], offset)?;
                if a[..n] != b[..n] {
                    return Ok(false);
                }
                offset += n as u64;
            }
            return Ok(true);
        }
        Ok(self.hash()? == hash_file(path)?)
    }

    pub(super) fn hash(&self) -> io::Result<DiskHash> {
        let result = self.digest.get_or_init(|| match &self.source {
            Source::Host(bytes) => Ok(kawoosh_doc::disk_hash(bytes)),
            #[cfg(any(target_vendor = "apple", target_os = "linux"))]
            Source::Clone(file) => hash_reader(file),
            Source::Pinned(pin, stamp) => {
                // All target clones share this digest. Release the deny-write
                // handle as soon as the one reader has finished with it.
                let file = pin.lock().unwrap().take().expect("first digest");
                let hash = hash_reader(&file)?;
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
    Ok(Source::Pinned(Mutex::new(Some(file)), stamp))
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
