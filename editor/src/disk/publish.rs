//! Publication owns the staged file until it has verified the entry that
//! was actually displaced. Never remove a recovery copy on an error path.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use kawoosh_doc::durable;
use same_file::Handle;

use super::{Conflict, WriteTarget};

/// A unique, private directory. Never recursively clean this up. A failure
/// to restore a displaced file must leave it available for recovery.
struct Stage(PathBuf);

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn stage(path: &Path) -> io::Result<Stage> {
    let dir = path.parent().unwrap_or(Path::new("."));
    if !dir.as_os_str().is_empty() && !dir.exists() {
        fs::create_dir_all(dir)?;
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".kawoosh-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(Stage(builder.tempdir_in(dir)?.keep()))
}

/// Install without replacing any directory entry, including a dangling link.
#[cfg(windows)]
use durable::move_new as install;

#[cfg(not(windows))]
fn install(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            Err(e) if durable::unsupported(&e.into()) => {}
            Err(e) => return Err(e.into()),
        }
    }
    fs::hard_link(from, to)?;
    let _ = fs::remove_file(from);
    Ok(())
}

fn recovery(path: &Path, e: io::Error) -> io::Error {
    io::Error::other(format!(
        "{e}. Recover the previous file at {}",
        path.display()
    ))
}

/// If the exchange displaced a concurrent edit, put that edit back. Even
/// rollback can race another save. Capture the current entry first and
/// only discard it if it is still our exact output.
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
fn rollback(path: &Path, old: &Path, ours: &Handle, text: &text_buffer::Buffer) -> io::Result<()> {
    use std::io::Read;
    let current = old.with_file_name("current");
    fs::rename(path, &current)?;
    let unchanged = || -> io::Result<bool> {
        if !fs::symlink_metadata(&current)?.is_file() || Handle::from_path(&current)? != *ours {
            return Ok(false);
        }
        let mut file = File::open(&current)?;
        Ok(super::compare_prefix(&mut file, text, None)? && file.read(&mut [0])? == 0)
    };
    if !unchanged().unwrap_or(false) {
        install(&current, path).map_err(|e| recovery(&current, e))?;
        return Err(io::Error::other(
            "another writer changed the file during recovery",
        ));
    }
    let result = install(old, path);
    let _ = fs::remove_file(current);
    result
}

fn conflict(path: &Path, e: io::Error) -> io::Error {
    if matches!(
        e.kind(),
        io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
    ) {
        io::Error::other(Conflict(path.to_owned()))
    } else {
        e
    }
}

fn replace(
    target: &WriteTarget,
    path: &Path,
    staged: &Path,
    _ours: &Handle,
    _text: &text_buffer::Buffer,
) -> io::Result<()> {
    if target.expected.is_none() {
        return install(staged, path).map_err(|e| conflict(path, e));
    }
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        match renameat_with(CWD, staged, CWD, path, RenameFlags::EXCHANGE) {
            Ok(()) => {
                // The staged name now belongs to the displaced file.
                if let Err(e) = target.verify_displaced(staged) {
                    rollback(path, staged, _ours, _text).map_err(|err| recovery(staged, err))?;
                    return Err(e);
                }
                return fs::remove_file(staged).map_err(|e| recovery(staged, e));
            }
            Err(e) if durable::unsupported(&e.into()) => {}
            Err(e) => return Err(conflict(path, e.into())),
        }
    }
    // No atomic exchange here. Claim the entry in the private directory,
    // verify what moved, and use exclusive creation in *both* directions.
    // Prove this volume supports exclusive installation before moving
    // anything out of the way. In particular, some shares lack links.
    let probe = staged.with_file_name("probe");
    File::create_new(&probe)?;
    let moved = staged.with_file_name("moved");
    let supported = install(&probe, &moved);
    let _ = fs::remove_file(probe);
    let _ = fs::remove_file(moved);
    supported?;
    let old = staged.with_file_name("previous");
    fs::rename(path, &old).map_err(|e| conflict(path, e))?;
    if let Err(e) = target
        .verify_displaced(&old)
        .and_then(|()| install(staged, path))
    {
        install(&old, path).map_err(|err| recovery(&old, err))?;
        return Err(conflict(path, e));
    }
    fs::remove_file(&old).map_err(|e| recovery(&old, e))
}

pub(super) enum Method {
    InPlace,
    Replace,
}

pub(super) fn local(
    target: &WriteTarget,
    text: &text_buffer::Buffer,
    mapped: bool,
    validate: impl Fn(Method) -> io::Result<()>,
) -> io::Result<()> {
    let path = fs::canonicalize(&target.path).unwrap_or_else(|_| target.path.clone());
    let meta = fs::metadata(&path).ok();
    let in_place = || {
        if mapped {
            return Err(io::Error::other(
                "the buffer reads its text from the file's mapping, so it cannot be written in place. Use :w PATH to save elsewhere",
            ));
        }
        if let Some((_, super::Content::Snapshot(snapshot))) = &target.expected {
            snapshot.freeze_pinned()?;
        }
        let mut opts = File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(1); // FILE_SHARE_READ only
        }
        let file = opts.write(true).open(&path)?;
        // Windows locks deny our own comparison reader too.
        #[cfg(not(windows))]
        file.try_lock()?;
        let pinned = Handle::from_file(file.try_clone()?)?;
        let check = || {
            if Handle::from_path(&path)? == pinned {
                Ok(())
            } else {
                Err(io::Error::other(Conflict(path.clone())))
            }
        };
        check()?;
        validate(Method::InPlace)?;
        check()?;
        durable::write_open(&file, |mut out| text.write_to(&mut out))?;
        check()
    };
    if meta
        .as_ref()
        .is_some_and(|m| durable::kept_in_place(&path, m))
    {
        return in_place();
    }
    let dir = match stage(&path) {
        Err(e) if meta.is_some() && e.kind() == io::ErrorKind::PermissionDenied => {
            return in_place();
        }
        r => r?,
    };
    let staged = dir.0.join("new");
    let prepare = || {
        let file = File::create_new(&staged)?;
        let mut out = io::BufWriter::with_capacity(1 << 20, &file);
        text.write_to(&mut out)?;
        out.flush()?;
        durable::sync(&file)?;
        if let Some(meta) = meta
            && let Err(e) = file.set_permissions(meta.permissions())
            && !durable::unsupported(&e)
        {
            return Err(e);
        }
        validate(Method::Replace)?;
        if target.expected.is_some() && fs::canonicalize(&target.path)? != path {
            return Err(io::Error::other(Conflict(target.path.clone())));
        }
        Handle::from_path(&staged)
    };
    let ours = match prepare() {
        Ok(file) => file,
        Err(e) => {
            let _ = fs::remove_file(&staged);
            return Err(e);
        }
    };
    let result = replace(target, &path, &staged, &ours, text);
    // Only an unpublished stage belongs to us. A failed rollback may
    // have left somebody else's file at this name.
    if result.is_err() && Handle::from_path(&staged).is_ok_and(|h| h == ours) {
        let _ = fs::remove_file(staged);
    }
    result
}
