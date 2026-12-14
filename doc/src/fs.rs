//! A domain's file system (docs/design/domains.md Decision 4): the
//! operations a path on a host (`box:/…`, [`crate::paths::domain_of`])
//! goes through, as a trait, and the registry of the domains connected.
//! The local disk is not in it — `kawoosh_systems::fs` runs a local
//! path's operations itself and asks [`remote`] only whether a path is
//! somewhere else — so nothing here touches a disk.
//!
//! The registry is the process's: a domain is connected once for the
//! window, as its master connection is (Decision 3). Every path the
//! trait takes and gives is the host's own, without the domain.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

/// One entry of a listing. `is_dir` follows a link, so a link to a
/// directory lists as one and descends; `is_symlink` says it was a link.
/// `size` and `modified` (seconds since the epoch) are the target's,
/// for a listing that shows what each entry is beside its name; an
/// entry whose metadata cannot be read is listed with none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<u64>,
}

/// What a path is: the same facts as an [`Entry`] for one path, the
/// link followed for all but `is_symlink`; and, where the disk says
/// them, its permission bits (`mode`, `0o7777` of them) and its owner
/// and group by number — a host's shell says none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stat {
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

/// A guarded upload must claim the previous directory entry, verify
/// that exact entry, and install the upload without replacing a new
/// arrival. The two callbacks take host paths, without the domain.
pub struct WriteGuard<'a> {
    pub existing: bool,
    pub validate: &'a dyn Fn(&Path) -> io::Result<()>,
    pub displaced: &'a dyn Fn(&Path) -> io::Result<()>,
}

impl WriteGuard<'_> {
    /// A fresh name even across processes and machines sharing a host.
    pub fn sibling(path: &Path) -> io::Result<PathBuf> {
        use crate::paths::{host_join, host_parent};
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let id = u128::from_le_bytes(bytes);
        let name = format!(".kawoosh-{id:032x}");
        Ok(host_join(
            host_parent(path).unwrap_or(Path::new("")),
            Path::new(&name),
        ))
    }

    /// Only the claim can move the destination. Both installation and
    /// recovery must refuse to replace *anything*. Keep a recovery file
    /// when a third writer wins or the transport goes away.
    pub fn publish(
        &self,
        path: &Path,
        staged: &Path,
        claim: impl FnOnce(&Path, &Path) -> io::Result<()>,
        install: impl Fn(&Path, &Path) -> io::Result<()>,
        unlink: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        (self.validate)(staged)?;
        if !self.existing {
            return install(staged, path);
        }
        let old = Self::sibling(path)?;
        let recovery = |e| {
            io::Error::other(format!(
                "{e}. Check for the previous file at {}",
                old.display()
            ))
        };
        claim(path, &old).map_err(recovery)?;
        if let Err(e) = (self.displaced)(&old).and_then(|()| install(staged, path)) {
            install(&old, path).map_err(recovery)?;
            return Err(e);
        }
        unlink(&old).map_err(recovery)
    }
}

/// A host's files. Each call blocks until the host answers; errors are
/// the host's, named by the caller.
pub trait Fs: Send + Sync {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// `len` bytes from `offset`, fewer at the end: a file's head looked
    /// at (is it binary, a database, a vault) without the whole of it
    /// crossing the link. Read whole and cut where a host has no better.
    fn read_at(&self, path: &Path, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let all = self.read(path)?;
        let from = offset.min(all.len() as u64) as usize;
        let to = from.saturating_add(len).min(all.len());
        Ok(all[from..to].to_vec())
    }
    /// The whole file, replaced — through a sibling written first and
    /// renamed over it, so a dropped connection leaves the old text, not
    /// half of the new.
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// Backends without guarded publication cannot silently downgrade
    /// an editor save to an unconditional write.
    fn write_checked(
        &self,
        _path: &Path,
        _bytes: &[u8],
        _guard: &WriteGuard<'_>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn stat(&self, path: &Path) -> io::Result<Stat>;
    /// The entries, in no order (the caller sorts).
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>>;
    /// A rename; `to`'s directory made first when it is missing.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// A file, a link, or a directory with everything in it.
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// A directory with its parents, or an empty file (refused where
    /// one is).
    fn create(&self, path: &Path, is_dir: bool) -> io::Result<()>;
    /// The path with `~`, `.`, `..` and links resolved by the host.
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
    /// The permission bits set (`0o755`), where the host has them.
    fn set_mode(&self, _path: &Path, _mode: u32) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no modes here"))
    }
    /// `change` made to the path's permission bits (`:dir chmod`, the
    /// link followed): read with [`Fs::stat`], changed, set with
    /// [`Fs::set_mode`] — a host whose stat says no mode overrides it
    /// with its own `chmod`.
    fn chmod(&self, path: &Path, change: &crate::perms::ModeChange) -> io::Result<()> {
        let st = self.stat(path)?;
        let Some(mode) = st.mode else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the host says no mode",
            ));
        };
        self.set_mode(path, change.apply(mode, st.is_dir))
    }
    /// The path's owner and group set (`:dir chown`, the link
    /// followed), where the host has them.
    fn chown(&self, _path: &Path, _owner: &crate::perms::Owner) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no owners here"))
    }
    /// False once the connection underneath is gone (a dropped master):
    /// the domain is down, and its next use connects it again.
    fn is_alive(&self) -> bool {
        true
    }
    /// Where this machine reaches the host's `path` itself, when it does
    /// — a WSL distro's share — so a walk goes through the local walker,
    /// `.gitignore` and all. None over SFTP.
    fn local(&self, _path: &Path) -> Option<PathBuf> {
        None
    }
    /// How the files travel, as `:domain` and the domains' picker say
    /// it: `SFTP`, `shell commands`, `the \\wsl.localhost share`.
    fn via(&self) -> &'static str {
        ""
    }
}

/// How a connected domain's files travel ([`Fs::via`]); none when it is
/// not connected.
pub fn via(name: &str) -> Option<&'static str> {
    domains()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .map(|fs| fs.via())
}

type Domains = RwLock<HashMap<String, Arc<dyn Fs>>>;

fn domains() -> &'static Domains {
    static D: OnceLock<Domains> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// `name`'s files from now on, until [`unregister`].
pub fn register(name: &str, fs: Arc<dyn Fs>) {
    domains()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(name.to_string(), fs);
}

/// `name` disconnected: its paths fail until it is registered again.
pub fn unregister(name: &str) {
    domains()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(name);
}

/// `name`'s files as registered, alive or not.
pub fn registered(name: &str) -> Option<Arc<dyn Fs>> {
    domains()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .cloned()
}

/// Whether `name` is connected: registered, and its connection alive.
pub fn is_registered(name: &str) -> bool {
    domains()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .is_some_and(|fs| fs.is_alive())
}

/// Where a path's operations go: `None` for a local path; for one on a
/// domain, its file system and the host's path — or an error saying the
/// domain is not connected.
pub fn remote(path: &Path) -> Option<io::Result<(Arc<dyn Fs>, PathBuf)>> {
    let (name, rest) = crate::paths::domain_of(path)?;
    let fs = domains()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .cloned();
    Some(match fs {
        Some(fs) => Ok((fs, rest.to_path_buf())),
        None => Err(io::Error::new(
            io::ErrorKind::NotConnected,
            format!("{name}: not connected (:domain connect {name})"),
        )),
    })
}
