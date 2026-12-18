//! A buffer against its file (roadmap step 12): whether someone else
//! changed the file since the buffer read or wrote it, the disk's text
//! loaded back as one undoable edit, and every modified file written.
//! The stamp is the cheap question and the texts the real one: a stamp
//! that moved over the same text (a `touch`, a checkout of what was
//! there) is taken as the new stamp and nothing more is said.

mod accept;
mod publish;

use std::io::{self, BufRead, Read, Seek};

use kawoosh_doc::{Buffer, BufferId, DiskBaseline, DiskHash, Stamp};

use crate::Editor;

/// Past this a moved stamp is taken as a change without reading the file
/// to compare: a file this big is not read on the frame for a question.
pub const COMPARE_MAX: u64 = 64 << 20;

/// Past this a save writes the text untidied: a pass over every line of
/// a file this big is not made on a keystroke.
pub const TIDY_MAX: usize = 16 << 20;

/// Immutable evidence for the bytes the writer is allowed to replace.
/// A piece tree clone shares its blocks. A mapping may change underneath us,
/// so it always enters here with a digest captured on the open worker.
#[derive(Clone, Debug)]
enum Content {
    Text(text_buffer::Buffer),
    Hash(DiskHash),
    Snapshot(std::sync::Arc<accept::Snapshot>),
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.same_text(b),
            (Self::Snapshot(a), Self::Snapshot(b)) => std::sync::Arc::ptr_eq(a, b),
            (Self::Hash(a), Self::Hash(b)) => a == b,
            _ => false,
        }
    }
}

impl Content {
    fn saved(b: &Buffer) -> Self {
        b.disk_hash()
            .map_or_else(|| Self::Text(b.saved_text().clone()), Self::Hash)
    }

    fn matches_bytes(&self, bytes: &[u8]) -> io::Result<bool> {
        Ok(match self {
            Self::Text(text) => text.eq_bytes(bytes),
            Self::Hash(hash) => *hash == kawoosh_doc::disk_hash(bytes),
            Self::Snapshot(s) => s.hash()? == kawoosh_doc::disk_hash(bytes),
        })
    }

    fn matches(&self, path: &std::path::Path) -> io::Result<bool> {
        match self {
            Self::Text(text) => {
                if let Some(host) = kawoosh_doc::fs::remote(path) {
                    let (fs, p) = host?;
                    return Ok(text.eq_bytes(&fs.read(&p)?));
                }
                let mut file = std::fs::File::open(path)?;
                Ok(compare_prefix(&mut file, text, None)? && file.read(&mut [0])? == 0)
            }
            Self::Snapshot(s) => s.matches_file(path),
            Self::Hash(hash) => Ok(*hash == hash_file(path)?),
        }
    }
}

fn hash_file(path: &std::path::Path) -> io::Result<DiskHash> {
    if let Some(host) = kawoosh_doc::fs::remote(path) {
        let (fs, p) = host?;
        return Ok(kawoosh_doc::disk_hash(&fs.read(&p)?));
    }
    // Bound memory even for multi-gigabyte mappings. Give BLAKE3 enough
    // contiguous data to parallelize, without mapping a changing destination.
    hash_reader(&std::fs::File::open(path)?)
}

fn hash_reader(file: &std::fs::File) -> io::Result<DiskHash> {
    let mut hash = blake3::Hasher::new();
    if file.metadata()?.len() < WINDOW as u64 {
        return Ok(hash.update_reader(file)?.finalize());
    }
    let mut reader = io::BufReader::with_capacity(HASH_WINDOW, file);
    loop {
        let bytes = reader.fill_buf()?;
        let n = bytes.len();
        if n == 0 {
            return Ok(hash.finalize());
        }
        hash.update_rayon(bytes);
        reader.consume(n);
    }
}

/// Preserve the check's outcome across a worker reply. Reporting a failure
/// must not reread a large file on the UI thread or mistake I/O for consent.
#[derive(Debug)]
struct Conflict(std::path::PathBuf);

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} changed on disk", self.0.display())
    }
}

impl std::error::Error for Conflict {}

pub fn is_conflict(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|cause| cause.is::<Conflict>())
}

/// A missing name has no file identity to compare. Ask the closest
/// existing directory whether it folds case.
fn ignores_case(dir: &std::path::Path) -> bool {
    #[cfg(target_vendor = "apple")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: path is NUL-terminated and lives through the call.
        unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) == 0 }
    }
    #[cfg(target_os = "linux")]
    {
        // ext4 and f2fs opt into Unicode case folding per directory.
        const FS_CASEFOLD_FL: u32 = 0x4000_0000;
        std::fs::File::open(dir)
            .ok()
            .and_then(|f| rustix::fs::ioctl_getflags(f).ok())
            .is_some_and(|flags| flags.bits() & FS_CASEFOLD_FL != 0)
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    {
        let _ = dir;
        cfg!(windows)
    }
}

/// Different spellings of a missing component can identify the same
/// name. Return whether that requires a case-insensitive volume, or
/// None for unrelated names. Do not create a probe beside a user's file.
fn missing_alias(x: &std::ffi::OsStr, y: &std::ffi::OsStr) -> Option<bool> {
    #[cfg(any(target_vendor = "apple", windows, target_os = "linux"))]
    if x.is_ascii() && y.is_ascii() {
        return x.eq_ignore_ascii_case(y).then_some(true);
    }
    #[cfg(target_vendor = "apple")]
    {
        use core_foundation::base::{CFComparisonResult, TCFType};
        use core_foundation::string::{
            CFString, CFStringCompare, kCFCompareCaseInsensitive, kCFCompareNonliteral,
        };

        // Apple volumes can identify canonical equivalents even when
        // case-sensitive. Lowercasing misses forms such as ς and σ.
        let (x, y) = (CFString::new(x.to_str()?), CFString::new(y.to_str()?));
        let equal = |flags| {
            // SAFETY: both owning strings live through the comparison.
            unsafe {
                CFStringCompare(x.as_concrete_TypeRef(), y.as_concrete_TypeRef(), flags)
                    == CFComparisonResult::EqualTo
            }
        };
        if equal(kCFCompareNonliteral) {
            Some(false)
        } else {
            equal(kCFCompareNonliteral | kCFCompareCaseInsensitive).then_some(true)
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

        let x: Vec<_> = x.encode_wide().collect();
        let y: Vec<_> = y.encode_wide().collect();
        // SAFETY: the lengths count UTF-16 code units in the live slices.
        let order = unsafe {
            CompareStringOrdinal(
                x.as_ptr(),
                x.len().try_into().ok()?,
                y.as_ptr(),
                y.len().try_into().ok()?,
                1,
            )
        };
        (order == CSTR_EQUAL).then_some(true)
    }
    #[cfg(target_os = "linux")]
    {
        caseless::canonical_caseless_match_str(x.to_str()?, y.to_str()?).then_some(true)
    }
    #[cfg(not(any(target_vendor = "apple", windows, target_os = "linux")))]
    {
        let _ = (x, y);
        None
    }
}

/// Naming the current file through a link or a second spelling does
/// not grant permission to overwrite an intervening edit or a draft.
pub fn same_destination(a: &std::path::Path, b: &std::path::Path) -> bool {
    use kawoosh_doc::paths::{domain_of, file_name, parent, same};
    use std::borrow::Cow;

    if same(a, b) {
        return true;
    }
    let (mut left, mut right) = (Cow::Borrowed(a), Cow::Borrowed(b));
    let mut needs_case_fold = false;
    loop {
        let remote = domain_of(&left);
        let result = match (remote, domain_of(&right)) {
            (None, None) => same_file::is_same_file(&left, &right),
            (Some((l, x)), Some((r, y))) if l == r => {
                let Some(Ok((fs, _))) = kawoosh_doc::fs::remote(&left) else {
                    return false;
                };
                fs.canonicalize(x)
                    .and_then(|x| fs.canonicalize(y).map(|y| x == y))
            }
            _ => return false,
        };
        match result {
            Ok(equal) => return equal && (!needs_case_fold || ignores_case(&left)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
        // A new buffer may have no file yet. Compare the existing
        // ancestors under a matching suffix, including on hosts whose
        // canonicalize requires the entire path to exist.
        let Some((x, y)) = file_name(&left).zip(file_name(&right)) else {
            return false;
        };
        if x != y {
            if remote.is_some() {
                return false;
            }
            let Some(fold) = missing_alias(x, y) else {
                return false;
            };
            needs_case_fold |= fold;
        }
        let Some((l, r)) = parent(&left).zip(parent(&right)) else {
            return false;
        };
        (left, right) = (Cow::Owned(l), Cow::Owned(r));
    }
}

/// The destination of one save. Formatting and background I/O can outlive
/// the command, so neither the path nor its disk guard is looked up anew.
#[derive(Clone, Debug, PartialEq)]
pub struct WriteTarget {
    pub buffer: BufferId,
    pub path: std::path::PathBuf,
    source: Option<std::path::PathBuf>,
    expected: Option<(Stamp, Content)>,
    probe: Probe,
}

#[derive(Clone, Debug, PartialEq)]
enum Probe {
    Stable,
    // Check the contents before exchange as well as after displacement.
    Changed,
    // Probe the host on the worker, including any competing reservations
    // whose different spellings might resolve to the same file.
    Remote {
        reserved: Vec<std::path::PathBuf>,
        reviewed: bool,
    },
}

impl WriteTarget {
    /// Overwrite only the disk version used to render a conflict preview.
    /// An absent file may only be created exclusively.
    pub fn reviewed(
        buffer: BufferId,
        path: &std::path::Path,
        expected: Option<(Stamp, DiskHash)>,
    ) -> Self {
        let probe = if kawoosh_doc::paths::domain_of(path).is_some() {
            Probe::Remote {
                reserved: Vec::new(),
                reviewed: true,
            }
        } else {
            Probe::Changed
        };
        Self {
            buffer,
            path: path.to_owned(),
            source: Some(path.to_owned()),
            expected: expected.map(|(stamp, hash)| (stamp, Content::Hash(hash))),
            probe,
        }
    }

    pub fn matches(&self, b: &Buffer) -> bool {
        b.path == self.source && b.ensure_loaded().is_ok()
    }

    pub fn is_save_as(&self) -> bool {
        self.source.as_ref() != Some(&self.path)
    }

    /// Save As and the first write to a missing local path may each
    /// alias an unopened draft. Both need the shell's store check.
    pub fn needs_draft_check(&self) -> bool {
        self.is_save_as()
            || (self.expected.is_none() && kawoosh_doc::paths::domain_of(&self.path).is_none())
    }

    /// Resolve the captured overwrite version for Keep mine. Large
    /// captures must be resolved by the same workers as large writes.
    pub fn accepted_baseline(&self) -> io::Result<DiskBaseline> {
        let Some((stamp, content)) = &self.expected else {
            return Ok(DiskBaseline::default());
        };
        let hash = match content {
            Content::Hash(hash) => *hash,
            Content::Snapshot(s) => s.hash()?,
            Content::Text(_) => return Err(io::Error::other("expected an explicit overwrite")),
        };
        if Stamp::probe(&self.path)? != Some(*stamp) {
            return Err(io::Error::other(Conflict(self.path.clone())));
        }
        Ok(DiskBaseline {
            stamp: Some(*stamp),
            hash: Some(hash),
        })
    }

    pub fn validate(&self) -> io::Result<()> {
        self.validate_bytes_at(&self.path)
    }

    /// Only staged local writes can inspect the actual displaced file.
    /// Reject known changes before publishing. For a stable large file,
    /// leave the one full destination comparison to verify_displaced.
    fn preflight(&self, method: publish::Method) -> io::Result<()> {
        if let publish::Method::Replace = method
            && self.probe == Probe::Stable
            && let Some((stamp, content)) = &self.expected
            && stamp.len > TIDY_MAX as u64
        {
            if Stamp::probe(&self.path)? != Some(*stamp) {
                return Err(io::Error::other(Conflict(self.path.clone())));
            }
            let file = std::fs::File::open(&self.path)?;
            if let Content::Snapshot(snapshot) = content {
                snapshot.freeze_pinned()?;
            }
            if Stamp::from_metadata(&file.metadata()?) != Some(*stamp) {
                return Err(io::Error::other(Conflict(self.path.clone())));
            }
            return Ok(());
        }
        self.validate()
    }

    /// Leave the helper a verified copy to compare after its dialog. The
    /// caller owns the private staging directory and removes it on return.
    pub fn stage_comparison(&self, before: &std::path::Path) -> io::Result<()> {
        if self.expected.is_some() {
            std::fs::copy(&self.path, before)?;
        }
        self.validate_bytes_at(before)
    }

    fn validate_bytes_at(&self, bytes: &std::path::Path) -> io::Result<()> {
        let matches = match (Stamp::probe(&self.path)?, &self.expected) {
            (None, None) => true,
            (Some(now), Some((stamp, content))) => {
                now == *stamp && content.matches(bytes)?
                    // The name can be replaced during a long local read.
                    && (kawoosh_doc::fs::remote(&self.path).is_some()
                        || Stamp::probe(&self.path)? == Some(now))
            }
            _ => false,
        };
        if matches {
            Ok(())
        } else {
            Err(io::Error::other(Conflict(self.path.clone())))
        }
    }

    pub fn save_snapshot(&self, text: &text_buffer::Buffer, mapped: bool) -> io::Result<()> {
        if let Probe::Remote { reserved, reviewed } = &self.probe {
            if reserved.iter().any(|p| same_destination(p, &self.path)) {
                return Err(io::Error::other("a save is already in progress"));
            }
            // A reviewed overwrite must retain the preview's exact stamp.
            if *reviewed {
                return self.publish_snapshot(text, mapped);
            }
            // A missing file can be recreated exclusively. A touch alone
            // can change the stamp, but never which bytes we may replace.
            let mut target = self.clone();
            target.expected = match (Stamp::probe(&self.path)?, target.expected) {
                (None, _) => None,
                (Some(now), Some((old, content))) if old.len == now.len => Some((now, content)),
                _ => return Err(io::Error::other(Conflict(self.path.clone()))),
            };
            target.probe = Probe::Stable;
            return target.publish_snapshot(text, mapped);
        }
        self.publish_snapshot(text, mapped)
    }

    fn publish_snapshot(&self, text: &text_buffer::Buffer, mapped: bool) -> io::Result<()> {
        let path = &self.path;
        // A host's file: the text whole, through its domain, which writes a
        // sibling and renames it over (docs/design/domains.md Decision 4).
        if let Some(host) = kawoosh_doc::fs::remote(path) {
            let (fs, p) = host?;
            // A mounted host (WSL) can use the local publication primitives.
            if let Some(local) = fs.local(&p) {
                let mut target = self.clone();
                target.path = local;
                return publish::local(&target, text, mapped, |_| self.validate());
            }
            let guard = kawoosh_doc::fs::WriteGuard {
                existing: self.expected.is_some(),
                validate: &|_| self.validate(),
                displaced: &|old| {
                    let meta = fs.stat(old)?;
                    if meta.is_file
                        && !meta.is_symlink
                        && let Some((stamp, content)) = &self.expected
                        && stamp.len == meta.size
                        && content.matches_bytes(&fs.read(old)?)?
                    {
                        return Ok(());
                    }
                    Err(io::Error::other(Conflict(self.path.clone())))
                },
            };
            let p = if guard.existing && fs.stat(&p)?.is_symlink {
                fs.canonicalize(&p)?
            } else {
                p
            };
            let mut bytes = Vec::with_capacity(text.len());
            text.write_to(&mut bytes)?;
            // Written first and its directory made only when it is missing:
            // a stat before every write is a round trip a save waits on. The
            // host's path, cut on `/` alone: a `\` there is a name's.
            return match fs.write_checked(&p, &bytes, &guard) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    match kawoosh_doc::paths::host_parent(&p) {
                        Some(dir) if !dir.as_os_str().is_empty() && fs.stat(dir).is_err() => {
                            fs.create(dir, true)?;
                            fs.write_checked(&p, &bytes, &guard)
                        }
                        _ => Err(e),
                    }
                }
                r => r,
            };
        }
        publish::local(self, text, mapped, |method| self.preflight(method))
    }

    /// A rename can change ctime. Compare the actual displaced bytes,
    /// refusing links and non-files even if they resolve to identical text.
    fn verify_displaced(&self, path: &std::path::Path) -> io::Result<()> {
        if let Some((stamp, content)) = &self.expected
            && std::fs::symlink_metadata(path)?.is_file()
            && let Some(now) = Stamp::probe(path)?
            && now.len == stamp.len
            && content.matches(path)?
            && Stamp::probe(path)? == Some(now)
        {
            return Ok(());
        }
        Err(io::Error::other(Conflict(self.path.clone())))
    }

    /// Publish a Save As only once the destination holds the snapshot.
    fn saved(&self, b: &mut Buffer, text: text_buffer::Buffer, stamp: Option<Stamp>) {
        if self.is_save_as() {
            b.path = Some(self.path.clone());
            b.name = kawoosh_doc::paths::file_name(&self.path)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.display().to_string());
        }
        b.mark_snapshot_saved(text);
        b.set_disk_baseline(DiskBaseline { stamp, hash: None });
    }
}

/// Where a buffer stands against its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    /// As the buffer last read or wrote it — or no file to stand against
    /// (a scratch, a hooked buffer, one still opening).
    Same,
    /// Its text is not the one the buffer read or wrote.
    Changed,
    /// It was there and is not now.
    Gone,
    /// The destination could not be inspected. Keep any outstanding warning.
    Unavailable(io::ErrorKind),
}

/// Capture the saved bytes for a worker without copying the buffer's journal
/// or asking the frame to compare a large file.
pub struct DiskCheck {
    stamp: Option<Stamp>,
    content: Content,
}

impl DiskCheck {
    pub fn new(b: &Buffer) -> Self {
        Self {
            stamp: b.disk_stamp(),
            content: Content::saved(b),
        }
    }

    pub fn compare(&self, path: &std::path::Path, now: Option<Stamp>) -> Disk {
        let Some(stamp) = now else {
            return if self.stamp.is_some() {
                Disk::Gone
            } else {
                Disk::Same
            };
        };
        if self.stamp.is_none_or(|saved| saved.len != stamp.len) {
            return Disk::Changed;
        }
        match self.content.matches(path) {
            Ok(true) => Disk::Same,
            Ok(false) => Disk::Changed,
            Err(e) => Disk::Unavailable(e.kind()),
        }
    }
}

/// A file read against a text: the window it is read through.
const WINDOW: usize = 1 << 20;
const HASH_WINDOW: usize = 4 << 20;

/// How a file stands against a text, read through a window of
/// [`WINDOW`] bytes rather than whole: a log followed under its buffer
/// is read once a change, and a fresh 20 MB vector a change — never
/// the same size twice, so never reused — was 20 MB the process kept
/// each time. A host's file is read whole, its domain having no
/// window to read through.
#[derive(Debug)]
pub enum Against {
    /// The file is the text.
    Same,
    /// The file is the text and then these bytes.
    Grew(Vec<u8>),
    /// The file differs within the text's length, or is shorter.
    Other,
}

/// `path` against `text`.
pub fn file_against(
    path: &std::path::Path,
    text: &text_buffer::Buffer,
) -> std::io::Result<Against> {
    let len = text.len();
    if kawoosh_doc::fs::remote(path).is_some() {
        let (_, bytes) = Buffer::read_file(path)?;
        return Ok(
            if bytes.len() < len || !text.eq_bytes_at(0, &bytes[..len]) {
                Against::Other
            } else if bytes.len() == len {
                Against::Same
            } else {
                Against::Grew(bytes[len..].to_vec())
            },
        );
    }
    reader_against(std::fs::File::open(path)?, text)
}

fn compare_prefix(
    file: &mut impl Read,
    text: &text_buffer::Buffer,
    mut hash: Option<&mut blake3::Hasher>,
) -> io::Result<bool> {
    let len = text.len();
    let size = if hash.is_some() { HASH_WINDOW } else { WINDOW };
    let mut window = vec![0u8; size.min(len.max(1))];
    let mut at = 0;
    while at < len {
        let want = (len - at).min(window.len());
        let got = file.read(&mut window[..want])?;
        if got == 0 || !text.eq_bytes_at(at, &window[..got]) {
            return Ok(false);
        }
        if let Some(hash) = &mut hash {
            hash.update_rayon(&window[..got]);
        }
        at += got;
    }
    Ok(true)
}

fn reader_against(mut file: impl Read, text: &text_buffer::Buffer) -> io::Result<Against> {
    if !compare_prefix(&mut file, text, None)? {
        return Ok(Against::Other);
    }
    read_tail(file)
}

fn read_tail(mut file: impl Read) -> io::Result<Against> {
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    Ok(if tail.is_empty() {
        Against::Same
    } else {
        Against::Grew(tail)
    })
}

/// Disk contents prepared against one buffer snapshot. Reading, indexing and
/// finding a replacement's changed range can all run on the file worker.
pub enum DiskText {
    Same(Option<DiskHash>),
    Append(String, Option<DiskHash>),
    Replace(text_buffer::Buffer, kawoosh_doc::Edit, Option<DiskHash>),
}

impl DiskText {
    pub fn read(
        path: &std::path::Path,
        text: &text_buffer::Buffer,
        modified: bool,
        mapped_hash: Option<DiskHash>,
    ) -> Result<Self, String> {
        let cannot = |e| format!("cannot read {}: {e}", path.display());
        if mapped_hash.is_some() && kawoosh_doc::fs::remote(path).is_none() {
            let file = std::fs::File::open(path).map_err(cannot)?;
            let len = file.metadata().map_err(cannot)?.len();
            return Self::read_prefix(path, &file, len, text, modified, mapped_hash)
                .map_err(cannot);
        }
        let comparison = file_against(path, text).map_err(cannot)?;
        Self::from_comparison(path, text, modified, comparison, None, || {
            Buffer::read_file(path).map(|(_, bytes)| bytes)
        })
        .map_err(cannot)
    }

    /// Read exactly the bytes present when the worker sampled the open file.
    /// Later writes belong to the next check, including when a rewrite needs
    /// a second pass to build a replacement.
    pub fn read_prefix(
        path: &std::path::Path,
        mut file: &std::fs::File,
        len: u64,
        text: &text_buffer::Buffer,
        modified: bool,
        mapped_hash: Option<DiskHash>,
    ) -> io::Result<Self> {
        let mut prefix = file.take(len);
        // A live mapping can compare equal to rewritten bytes while its
        // line index describes the old prefix. Check the frozen prefix before
        // sharing it, then extend its hash with the tail in this same pass.
        let mut hash = mapped_hash.map(|_| blake3::Hasher::new());
        let comparison = if compare_prefix(&mut prefix, text, hash.as_mut())?
            && hash.as_ref().map(blake3::Hasher::finalize) == mapped_hash
        {
            let result = read_tail(&mut prefix)?;
            if prefix.limit() != 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if let (Some(h), Against::Grew(tail)) = (&mut hash, &result) {
                h.update_rayon(tail);
            }
            result
        } else {
            Against::Other
        };
        let hash = hash.map(|h| h.finalize());
        Self::from_comparison(path, text, modified, comparison, hash, || {
            file.rewind()?;
            let mut prefix = file.take(len);
            let mut bytes = Vec::new();
            prefix.read_to_end(&mut bytes)?;
            if prefix.limit() != 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(bytes)
        })
    }

    fn from_comparison(
        path: &std::path::Path,
        text: &text_buffer::Buffer,
        modified: bool,
        comparison: Against,
        hash: Option<DiskHash>,
        read_whole: impl FnOnce() -> io::Result<Vec<u8>>,
    ) -> io::Result<Self> {
        match comparison {
            Against::Same if !modified => return Ok(Self::Same(hash)),
            Against::Grew(bytes) => {
                if let Ok(tail) = String::from_utf8(bytes) {
                    return Ok(Self::Append(tail, hash));
                }
            }
            _ => {}
        }
        let loaded = Buffer::from_read(path, None, read_whole()?);
        let root = loaded.text_root();
        // An in-place rewrite can make the mapping already show the new
        // bytes. Diffing against that view would leave stale layer offsets.
        let edit = if hash.is_some() {
            kawoosh_doc::Edit {
                range: 0..text.len(),
                new_len: root.len(),
            }
        } else {
            kawoosh_doc::diff_trees(text, &root)
        };
        Ok(Self::Replace(root, edit, loaded.disk_hash()))
    }
}

/// What [`Editor::reload_from_disk`] did.
#[derive(Debug)]
pub struct Reloaded {
    /// The message line's account.
    pub message: String,
    /// The bytes the file grew by, when its text up to there was the
    /// buffer's own: taken as an append, the text before shared.
    pub appended: Option<usize>,
}

/// What [`Editor::write_all`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    pub written: usize,
    /// Left to the shell to format first (`format_on_save`), then write
    /// (`Effect::FormatThenWrite`).
    pub deferred: Vec<WriteTarget>,
    /// Left as they are: changed on disk since they were read.
    pub changed: Vec<String>,
    pub failed: Vec<String>,
}

impl From<WriteTarget> for Written {
    fn from(target: WriteTarget) -> Self {
        Self {
            deferred: vec![target],
            ..Self::default()
        }
    }
}

impl Written {
    /// The message line's account: `3 files written`, and what was not.
    pub fn message(&self) -> String {
        let mut s = match self.written {
            0 if !self.deferred.is_empty() => String::new(),
            0 => "nothing written".to_string(),
            1 => "1 file written".to_string(),
            n => format!("{n} files written"),
        };
        if !self.deferred.is_empty() {
            if !s.is_empty() {
                s += "; ";
            }
            s += &format!("formatting {} before writing", self.deferred.len());
        }
        if !self.changed.is_empty() {
            s += &format!(
                "; changed on disk, not written: {} (:w! in it writes over)",
                self.changed.join(", ")
            );
        }
        if !self.failed.is_empty() {
            s += &format!("; failed: {}", self.failed.join(", "));
        }
        s
    }

    pub fn complete(&self) -> bool {
        self.changed.is_empty() && self.failed.is_empty()
    }
}

/// The edits [`Editor::tidy`] makes to `text`, ascending.
pub fn tidy_edits(
    text: &str,
    trim: bool,
    final_newline: bool,
    eol: Option<&str>,
) -> Vec<(std::ops::Range<usize>, String)> {
    let mut edits = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    // The first line's ending: what a final newline is when
    // `end_of_line` does not say.
    let mut first_eol: Option<&str> = None;
    loop {
        let nl = memchr::memchr(b'\n', &bytes[start..]).map(|i| start + i);
        let end = nl.unwrap_or(bytes.len());
        let cr = nl.is_some() && end > start && bytes[end - 1] == b'\r';
        let content_end = if cr { end - 1 } else { end };
        if trim {
            let kept = text[start..content_end].trim_end_matches([' ', '\t']).len();
            if start + kept < content_end {
                edits.push((start + kept..content_end, String::new()));
            }
        }
        let Some(nl) = nl else { break };
        let ending = if cr { "\r\n" } else { "\n" };
        first_eol.get_or_insert(ending);
        if let Some(want) = eol
            && want != ending
        {
            edits.push((content_end..nl + 1, want.to_string()));
        }
        start = nl + 1;
    }
    if final_newline && !text.is_empty() && !text.ends_with(['\n', '\r']) {
        let at = text.len();
        let want = eol.or(first_eol).unwrap_or("\n");
        edits.push((at..at, want.to_string()));
    }
    edits
}

impl Editor {
    /// Explicit checks compare bytes even when the filesystem reports the
    /// same size and timestamp. Ordinary polling only calls this on a hint.
    pub fn disk_state(&mut self, id: BufferId) -> Disk {
        let Some(b) = self.buffers.get(id) else {
            return Disk::Same;
        };
        let Some(path) = b.path.as_deref() else {
            return Disk::Same;
        };
        let now = match Stamp::probe(path) {
            Ok(now) => now,
            Err(e) => return Disk::Unavailable(e.kind()),
        };
        self.disk_state_at(id, now)
    }

    pub fn disk_state_at(&mut self, id: BufferId, now: Option<Stamp>) -> Disk {
        let Some(b) = self.buffers.get(id) else {
            return Disk::Same;
        };
        let Some(path) = b.path.as_deref() else {
            return Disk::Same;
        };
        if b.ensure_loaded().is_err() || b.hook.is_some() {
            return Disk::Same;
        }
        let state = DiskCheck::new(b).compare(path, now);
        if state == Disk::Same {
            self.buffers[id].set_disk_stamp(now);
        }
        state
    }

    pub fn keep_mine(&mut self, id: BufferId) -> io::Result<()> {
        let path = self.buffers[id]
            .path
            .clone()
            .ok_or_else(|| io::Error::other("no file name"))?;
        let target = self.plan_write(id, path, true)?;
        self.buffers[id].set_disk_baseline(target.accepted_baseline()?);
        Ok(())
    }

    /// The file's text put into buffer `id` as one journaled edit — `u`
    /// brings back what was there — and the buffer clean on it, with
    /// the file's stamp. Every view on it keeps its carets inside the
    /// text. A file that grew, its text up to the buffer's end the
    /// buffer's own — a log written under it — is followed: the new
    /// bytes go in as an append, so the text before them is the same
    /// pieces still (a fresh tree a reload held 20 MB more each time
    /// the file grew, in the undo history, until the machine swapped)
    /// and the layers over it stay. The message line's account, or why
    /// not.
    pub fn reload_from_disk(&mut self, id: BufferId) -> Result<Reloaded, String> {
        let Some(buf) = self.buffers.get(id) else {
            return Err("no such buffer".into());
        };
        let Some(path) = buf.path.clone() else {
            return Err("no file to reload from".into());
        };
        if buf.loading().is_some() {
            return Err("still opening".into());
        }
        if buf.open_failed() {
            // There was no original text to undo to.
            let loaded = Buffer::from_file(&path).map_err(|e| e.to_string())?;
            let b = &mut self.buffers[id];
            b.attach(loaded.text_root());
            b.mapped = loaded.mapped;
            b.set_disk_baseline(loaded.disk_baseline());
            self.effects.push(crate::Effect::OpenRetried(id));
            return Ok(Reloaded {
                message: format!("{} loaded from disk", path.display()),
                appended: None,
            });
        }
        let stamp = Stamp::of(&path);
        let text = DiskText::read(&path, &buf.text_root(), buf.modified, buf.mapped_hash())?;
        Ok(self.apply_disk_text(id, stamp, text))
    }

    /// Apply a read whose buffer snapshot the caller has checked.
    pub fn apply_disk_text(
        &mut self,
        id: BufferId,
        stamp: Option<Stamp>,
        text: DiskText,
    ) -> Reloaded {
        let buf = &mut self.buffers[id];
        let path = buf.path.clone().expect("disk-backed buffer");
        if let DiskText::Same(hash) = text {
            buf.set_disk_baseline(DiskBaseline { stamp, hash });
            return Reloaded {
                message: format!("\"{}\" is as on disk", path.display()),
                appended: None,
            };
        }
        // One undo node, as `apply_edits` makes one: a checkpoint around
        // the edit unless a typing session is already open on it.
        let own = self.begin_checkpoint(id, None);
        let b = &mut self.buffers[id];
        let (appended, hash) = match text {
            DiskText::Append(tail, hash) => {
                let end = b.len();
                b.replace(end..end, &tail);
                b.mark_saved();
                (Some(tail.len()), hash)
            }
            DiskText::Replace(root, edit, hash) => {
                b.restore_disk_text(root, edit);
                (None, hash)
            }
            DiskText::Same(_) => unreachable!(),
        };
        b.set_disk_baseline(DiskBaseline { stamp, hash });
        let (len, lines) = (b.len(), b.line_count());
        if own {
            self.settle_checkpoint(id);
        }
        for v in self.views.values_mut().filter(|v| v.buffer == id) {
            v.sels.snap_to(&self.buffers[id]);
        }
        let p = path.display();
        let message = match appended {
            Some(n) => format!("\"{p}\" grew by {n}B on disk: {lines}L, {len}B (u takes it back)"),
            None => {
                format!("\"{p}\" {lines}L, {len}B loaded from disk (u brings the changes back)")
            }
        };
        Reloaded { message, appended }
    }

    pub fn background_write(&self, target: &WriteTarget) -> bool {
        self.background_writes
            && (kawoosh_doc::paths::domain_of(&target.path).is_some()
                || self
                    .buffers
                    .get(target.buffer)
                    .is_some_and(|b| b.len() > TIDY_MAX)
                || target
                    .expected
                    .as_ref()
                    .is_some_and(|(stamp, _)| stamp.len > TIDY_MAX as u64))
    }

    /// A background save reserves its destination until the worker replies.
    /// During Save As the source buffer still carries its old path.
    pub fn writing_to(&self, path: &std::path::Path) -> bool {
        self.writing.values().any(|p| same_destination(p, path))
    }

    /// Check local aliases and exact host paths immediately. A host's
    /// aliases are checked by the open worker before reading the file.
    pub fn open_reserved(&self, path: &std::path::Path) -> bool {
        if kawoosh_doc::paths::domain_of(path).is_some() {
            self.writing.values().any(|p| p == path)
        } else {
            self.writing_to(path)
        }
    }

    pub fn remote_open_guard(&self) -> impl FnOnce(&std::path::Path) -> bool + use<> {
        let reserved: Vec<_> = self.writing.values().cloned().collect();
        move |path| {
            kawoosh_doc::paths::domain_of(path).is_some()
                && reserved.iter().any(|p| same_destination(p, path))
        }
    }

    pub fn check_write_available(&self, id: BufferId, path: &std::path::Path) -> io::Result<()> {
        self.buffers[id].ensure_loaded().map_err(io::Error::other)?;
        if self.writing.contains_key(&id) || self.writing_to(path) {
            return Err(io::Error::other("a save is already in progress"));
        }
        // Save As transfers the buffer's recovery row to this path. Never
        // take another buffer's row, even for a forced write or a hidden
        // buffer. Repeat the check after any asynchronous formatting.
        if self.buffers[id].path.as_deref() != Some(path)
            && self.buffers.iter().any(|(other, b)| {
                other != id && b.path.as_deref().is_some_and(|p| same_destination(p, path))
            })
        {
            return Err(io::Error::other(format!(
                "{} is already open in another buffer",
                path.display()
            )));
        }
        Ok(())
    }

    /// Check the destination again after formatting, when the worker
    /// can take a snapshot of any other saves still in flight.
    pub fn prepare_background_write(&self, target: &mut WriteTarget) -> io::Result<()> {
        if let Probe::Remote { reserved, .. } = &mut target.probe {
            self.check_remote_write(target.buffer, &target.path)?;
            *reserved = self.writing.values().cloned().collect();
            Ok(())
        } else {
            self.check_write_available(target.buffer, &target.path)
        }
    }

    fn check_remote_write(&self, id: BufferId, path: &std::path::Path) -> io::Result<()> {
        self.buffers[id].ensure_loaded().map_err(io::Error::other)?;
        if self.writing.contains_key(&id) || self.writing.values().any(|p| p == path) {
            return Err(io::Error::other("a save is already in progress"));
        }
        Ok(())
    }

    /// Take one baseline before any formatting, tidying or worker I/O.
    /// An explicit overwrite accepts the file as it stands *now*.
    /// A conflict and a failure to inspect the destination are distinct.
    pub fn plan_write(
        &mut self,
        id: BufferId,
        path: std::path::PathBuf,
        overwrite: bool,
    ) -> io::Result<WriteTarget> {
        let source = self.buffers[id].path.clone();
        let mut probe = Probe::Stable;
        let remote = self.background_writes
            && !overwrite
            && source.as_ref() == Some(&path)
            && kawoosh_doc::paths::domain_of(&path).is_some();
        if !remote {
            self.check_write_available(id, &path)?;
        }
        let expected = if remote {
            self.check_remote_write(id, &path)?;
            probe = Probe::Remote {
                reserved: Vec::new(),
                reviewed: false,
            };
            let buf = &self.buffers[id];
            buf.disk_stamp().map(|stamp| (stamp, Content::saved(buf)))
        } else if overwrite
            || source
                .as_deref()
                .is_none_or(|p| !same_destination(p, &path))
        {
            accept::accepted(&path, self.background_writes)?
        } else {
            let now = Stamp::probe(&path)?;
            let buf = &self.buffers[id];
            // Avoid a second full pass in the common case. Publication
            // always verifies the bytes, including after async formatting.
            if let Some(stamp) = now
                && now != buf.disk_stamp()
            {
                probe = Probe::Changed;
                if buf.disk_stamp().is_none_or(|old| old.len != stamp.len) {
                    return Err(io::Error::other(Conflict(path)));
                }
                // A touch or chmod alone is not a conflict. Leave a large
                // comparison to the writer, which checks before publishing.
                if stamp.len <= TIDY_MAX as u64 {
                    match self.disk_state_at(id, now) {
                        Disk::Changed => return Err(io::Error::other(Conflict(path))),
                        Disk::Unavailable(kind) => return Err(kind.into()),
                        _ => {}
                    }
                }
            }
            now.map(|stamp| (stamp, Content::saved(&self.buffers[id])))
        };
        Ok(WriteTarget {
            buffer: id,
            path,
            source,
            expected,
            probe,
        })
    }

    pub fn save(&mut self, id: BufferId) -> io::Result<()> {
        self.save_file(id, false)
    }

    pub fn save_file(&mut self, id: BufferId, overwrite: bool) -> io::Result<()> {
        let path = self.buffers[id]
            .path
            .clone()
            .ok_or_else(|| io::Error::other("no file name"))?;
        let target = self.plan_write(id, path, overwrite)?;
        self.save_target(&target)
    }

    pub(crate) fn save_target(&mut self, target: &WriteTarget) -> io::Result<()> {
        let id = target.buffer;
        if !self.buffers.get(id).is_some_and(|b| target.matches(b)) {
            return Err(io::Error::other("file no longer available for writing"));
        }
        self.check_write_available(id, &target.path)?;
        self.tidy(id);
        let b = &mut self.buffers[id];
        let text = b.text_root();
        target.save_snapshot(&text, b.mapped)?;
        self.commit_write(target, text, Stamp::of(&target.path))
    }

    /// A successful write publishes exactly the snapshot that reached
    /// disk. Only this transition tells the shell to settle recovery.
    pub fn commit_write(
        &mut self,
        target: &WriteTarget,
        text: text_buffer::Buffer,
        stamp: Option<Stamp>,
    ) -> io::Result<()> {
        let Some(b) = self
            .buffers
            .get_mut(target.buffer)
            .filter(|b| target.matches(b))
        else {
            return Err(io::Error::other("buffer closed or destination changed"));
        };
        target.saved(b, text, stamp);
        self.effects.push(crate::Effect::Wrote(target.buffer));
        Ok(())
    }

    /// What the buffer's settings ask of a save
    /// (docs/design/editorconfig.md Decision 4), made as one undoable
    /// edit before it is written: `trim_trailing_whitespace` takes the
    /// spaces and tabs off every line's end, `end_of_line` makes every
    /// line end the one way (`lf`, `crlf`, `cr`), and
    /// `insert_final_newline` ends the text with one — the file's own
    /// kind when `end_of_line` says none. Nothing for a buffer read-only
    /// or past [`TIDY_MAX`]. Whether it changed anything.
    pub fn tidy(&mut self, id: BufferId) -> bool {
        let Some(b) = self.buffers.get(id) else {
            return false;
        };
        if b.read_only || b.len() > TIDY_MAX {
            return false;
        }
        let flag = |k: &str| self.setting_in(id, k).and_then(crate::Setting::as_bool) == Some(true);
        let trim = flag("trim_trailing_whitespace");
        let final_newline = flag("insert_final_newline");
        let eol = match self
            .setting_in(id, "end_of_line")
            .and_then(crate::Setting::as_str)
        {
            Some("lf") => Some("\n"),
            Some("crlf") => Some("\r\n"),
            Some("cr") => Some("\r"),
            _ => None,
        };
        if !trim && !final_newline && eol.is_none() {
            return false;
        }
        let text = b.text();
        let edits = tidy_edits(&text, trim, final_newline, eol);
        !edits.is_empty() && self.apply_edits(id, &edits)
    }

    /// Whether a save of buffer `id` formats it first: its
    /// `format_on_save`, read through its scope (formatters.md
    /// Decision 4).
    pub fn formats_on_save(&self, id: BufferId) -> bool {
        self.buffers
            .get(id)
            .is_some_and(|b| b.path.is_some() && b.hook.is_none())
            && self.format_enabled(id)
    }

    pub(crate) fn format_enabled(&self, id: BufferId) -> bool {
        self.setting_in(id, "format_on_save")
            .and_then(crate::Setting::as_bool)
            == Some(true)
    }

    /// Writes buffer `id` now and says so — the message line's
    /// `"path" 3L, 20B written`, `Effect::Wrote` — or why not: `:w`'s
    /// last step, and the shell's once a format on save has landed.
    pub fn write_now(&mut self, id: BufferId) -> bool {
        let Some(path) = self.buffers.get(id).and_then(|b| b.path.clone()) else {
            self.message = "no file name (use :w <path>)".into();
            return false;
        };
        match self.plan_write(id, path, false) {
            Ok(target) => self.write_target(&target),
            Err(e) => self.report_plan_error(id, e),
        }
    }

    pub(crate) fn report_plan_error(&mut self, id: BufferId, e: io::Error) -> bool {
        if is_conflict(&e) {
            self.message = format!("{e} since it was read; :w! writes over it, :e! loads it");
            self.effects.push(crate::Effect::DiskConflict(id));
        } else {
            self.message = format!("write failed: {e}");
        }
        false
    }

    pub fn write_target(&mut self, target: &WriteTarget) -> bool {
        let result = self.save_target(target);
        self.report_write(target, result)
    }

    pub fn report_write(&mut self, target: &WriteTarget, result: io::Result<()>) -> bool {
        let id = target.buffer;
        let path = &target.path;
        match result {
            Ok(()) => {
                let b = &self.buffers[id];
                self.message = format!(
                    "\"{}\" {}L, {}B written",
                    path.display(),
                    b.line_count(),
                    b.len()
                );
                if b.modified {
                    self.message = format!(
                        "\"{}\" {}B written; newer edits remain unsaved",
                        path.display(),
                        b.saved_text().len()
                    );
                }
                !b.modified
            }
            Err(e) => {
                self.message = format!("write failed: {e}");
                // Refused for permission on this machine: the shell may
                // write it as an administrator, asked first.
                if target.is_save_as() || !self.buffers.get(id).is_some_and(|b| target.matches(b)) {
                    return false;
                }
                if is_conflict(&e) {
                    self.effects.push(crate::Effect::DiskConflict(id));
                } else if e.kind() == std::io::ErrorKind::PermissionDenied
                    && kawoosh_doc::fs::remote(path).is_none()
                {
                    self.effects.push(crate::Effect::WriteRefused(id));
                }
                false
            }
        }
    }

    /// `:wa`, and `:wqa` before it quits: every modified buffer with a
    /// file written, except one whose file changed on disk since it was
    /// read — that one is named, not written over.
    pub fn write_all(&mut self) -> Written {
        let ids: Vec<BufferId> = self
            .buffers
            .iter()
            .filter(|(_, b)| b.modified && b.path.is_some() && b.ensure_loaded().is_ok())
            .map(|(id, _)| id)
            .collect();
        self.write_sources(ids, false, true)
    }

    pub(crate) fn write_sources(
        &mut self,
        ids: Vec<BufferId>,
        overwrite: bool,
        format: bool,
    ) -> Written {
        let mut out = Written::default();
        for id in ids {
            let name = self.buffers[id].name.clone();
            let path = self.buffers[id].path.clone().unwrap();
            let result = match self.plan_write(id, path, overwrite) {
                Ok(target)
                    if (format && self.formats_on_save(id))
                        || self.background_write(&target)
                        || (self.background_writes && target.needs_draft_check()) =>
                {
                    out.deferred.push(target);
                    continue;
                }
                Ok(target) => self.save_target(&target),
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => out.written += 1,
                Err(e) if is_conflict(&e) => out.changed.push(name),
                Err(e) => out.failed.push(format!("{name} ({e})")),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{Against, Buffer, file_against, tidy_edits};
    use crate::Editor;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kawoosh-editor-disk-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file against a text: the same, grown, shrunk, changed within
    /// the text — read through the window, so a text longer than it
    /// crosses a seam — and an empty text against anything.
    #[test]
    fn a_file_stands_against_a_text() {
        let dir = tmp("against");
        let f = dir.join("a.txt");
        let long: String = (0..200_000).map(|i| format!("line {i}\n")).collect();
        assert!(long.len() > super::WINDOW, "crosses the window");
        let text = text_buffer::Buffer::with_text(long.as_bytes());
        std::fs::write(&f, &long).unwrap();
        assert!(matches!(file_against(&f, &text).unwrap(), Against::Same));
        std::fs::write(&f, format!("{long}more\n")).unwrap();
        match file_against(&f, &text).unwrap() {
            Against::Grew(t) => assert_eq!(t, b"more\n"),
            o => panic!("{o:?}"),
        }
        std::fs::write(&f, &long[..long.len() - 1]).unwrap();
        assert!(
            matches!(file_against(&f, &text).unwrap(), Against::Other),
            "shrank"
        );
        let mut changed = long.clone();
        changed.replace_range(5..6, "X");
        std::fs::write(&f, &changed).unwrap();
        assert!(
            matches!(file_against(&f, &text).unwrap(), Against::Other),
            "changed within"
        );
        let empty = text_buffer::Buffer::new();
        match file_against(&f, &empty).unwrap() {
            Against::Grew(t) => assert_eq!(t.len(), changed.len()),
            o => panic!("{o:?}"),
        }
        std::fs::write(&f, "").unwrap();
        assert!(matches!(file_against(&f, &empty).unwrap(), Against::Same));
        assert!(file_against(&dir.join("none"), &empty).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn both_follow_and_replacement_stop_at_the_sampled_length() {
        use super::DiskText;
        let dir = tmp("sampled-prefix");
        let path = dir.join("consumer.log");
        std::fs::write(&path, b"a\nb\nc\n").unwrap();
        let read = |old: &[u8], len| {
            let file = std::fs::File::open(&path).unwrap();
            DiskText::read_prefix(
                &path,
                &file,
                len,
                &text_buffer::Buffer::with_text(old),
                false,
                None,
            )
        };
        assert!(matches!(read(b"a\n", 4).unwrap(), DiskText::Append(s, _) if s == "b\n"));
        assert!(
            matches!(read(b"x\n", 4).unwrap(), DiskText::Replace(root, _, _) if root.len() == 4 && root.eq_bytes_at(0, b"a\nb\n"))
        );
        assert!(read(b"a\n", 8).is_err());
        assert!(read(b"x\n", 8).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn rewrite(path: &std::path::Path, bytes: &[u8]) {
        let before = std::fs::metadata(path).unwrap();
        assert_eq!(before.len(), bytes.len() as u64);
        std::fs::write(path, bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        assert_eq!(
            std::fs::metadata(path).unwrap().modified().unwrap(),
            before.modified().unwrap()
        );
    }

    #[test]
    fn publication_never_overwrites_a_late_writer() {
        for existing in [true, false] {
            let dir = tmp(if existing { "late-edit" } else { "late-create" });
            let path = dir.join("file");
            if existing {
                std::fs::write(&path, b"base").unwrap();
            }
            let mut ed = Editor::new();
            let id = ed.add_buffer(Buffer::new("scratch", ""));
            let target = ed.plan_write(id, path.clone(), true).unwrap();
            let mine = text_buffer::Buffer::with_text(b"mine");
            let result = super::publish::local(&target, &mine, false, |method| {
                target.preflight(method)?;
                if existing {
                    rewrite(&path, b"peer");
                    Ok(())
                } else {
                    std::fs::write(&path, b"peer")
                }
            });
            assert_eq!(std::fs::read(&path).unwrap(), b"peer");
            assert!(super::is_conflict(&result.unwrap_err()));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn overlapping_publications_do_not_share_a_stage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let sibling = dir.path().join(".file.kawoosh~");
        std::fs::write(&sibling, b"unrelated").unwrap();
        std::fs::write(&path, b"base").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        let target = ed.plan_write(id, path.clone(), false).unwrap();
        let mine = text_buffer::Buffer::with_text(b"mine");
        let peer = text_buffer::Buffer::with_text(b"peer");
        let result = super::publish::local(&target, &mine, false, |method| {
            target.preflight(method)?;
            target.save_snapshot(&peer, false)
        });
        assert!(super::is_conflict(&result.unwrap_err()));
        assert_eq!(std::fs::read(path).unwrap(), b"peer");
        assert_eq!(std::fs::read(sibling).unwrap(), b"unrelated");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn large_overwrites_check_the_last_byte_of_the_displaced_file() {
        use std::io::{Seek, Write};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large");
        let len = super::TIDY_MAX as u64 + 1;
        std::fs::File::create_new(&path)
            .unwrap()
            .set_len(len)
            .unwrap();
        let mut ed = Editor::new();
        ed.background_writes = true;
        let id = ed.add_buffer(Buffer::new("scratch", "mine"));
        let target = ed.plan_write(id, path.clone(), true).unwrap();
        let mine = ed.buffers[id].text_root();
        let result = super::publish::local(&target, &mine, false, |method| {
            target.preflight(method)?;
            let mut f = std::fs::File::options().write(true).open(&path)?;
            let time = f.metadata()?.modified()?;
            f.seek(std::io::SeekFrom::End(-1))?;
            f.write_all(b"!")?;
            f.set_modified(time)
        });
        assert!(super::is_conflict(&result.unwrap_err()));
        let saved = std::fs::read(&path).unwrap();
        assert_eq!(saved.len(), len as usize);
        assert_eq!(saved.last(), Some(&b'!'));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_pinned_overwrite_is_frozen_before_the_rename_changes_ctime() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large");
        std::fs::File::create_new(&path)
            .unwrap()
            .set_len(super::TIDY_MAX as u64 + 1)
            .unwrap();
        let mut ed = Editor::new();
        ed.background_writes = true;
        let id = ed.add_buffer(Buffer::new("scratch", "mine"));
        // Prevent creation of a clone at planning, then allow staging.
        let Some(target) = with_dir_mode(dir.path(), 0o555, || {
            ed.plan_write(id, path.clone(), true).unwrap()
        }) else {
            return;
        };
        assert!(ed.write_target(&target), "{}", ed.message);
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
    }

    #[test]
    fn large_forced_overwrites_keep_hard_links_and_release_the_read_handle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large");
        let alias = dir.path().join("alias");
        std::fs::File::create_new(&path)
            .unwrap()
            .set_len(super::TIDY_MAX as u64 + 1)
            .unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let mut ed = Editor::new();
        ed.background_writes = true;
        let id = ed.add_buffer(Buffer::new("scratch", "mine"));
        let target = ed.plan_write(id, path.clone(), true).unwrap();
        let work = target.clone();
        assert!(ed.write_target(&work), "{}", ed.message);
        assert!(same_file::is_same_file(&path, &alias).unwrap());
        assert_eq!(std::fs::read(alias).unwrap(), b"mine");
    }

    #[test]
    fn large_in_place_saves_still_check_bytes_with_an_identical_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("linked");
        let alias = dir.path().join("alias");
        let original = vec![b'a'; super::TIDY_MAX + 1];
        std::fs::write(&path, &original).unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let mut ed = Editor::new();
        ed.background_writes = true;
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        ed.buffers[id].replace(0..1, "m");
        let mut peer = original;
        *peer.last_mut().unwrap() = b'z';
        rewrite(&path, &peer);
        // Simulate a filesystem whose stamp did not move.
        ed.buffers[id].set_disk_stamp(kawoosh_doc::Stamp::of(&path));
        assert!(super::is_conflict(&ed.save(id).unwrap_err()));
        assert!(std::fs::read(&alias).unwrap() == peer);
        assert!(ed.buffers[id].modified);
    }

    #[test]
    fn a_known_large_change_is_refused_before_exchange() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large");
        let mut bytes = vec![b'a'; super::TIDY_MAX + 1];
        std::fs::write(&path, &bytes).unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        ed.buffers[id].replace(0..1, "m");
        bytes[0] = b'z';
        std::fs::write(&path, &bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
            .unwrap();
        let before = kawoosh_doc::Stamp::of(&path);
        assert_ne!(before, ed.buffers[id].disk_stamp());
        assert!(super::is_conflict(&ed.save(id).unwrap_err()));
        assert_eq!(kawoosh_doc::Stamp::of(&path), before);
        assert!(std::fs::read(&path).unwrap() == bytes);
    }

    #[test]
    fn a_deferred_save_as_cannot_accept_a_later_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("existing");
        let mut bytes = vec![b'a'; super::TIDY_MAX + 1];
        std::fs::write(&path, &bytes).unwrap();
        let mut ed = Editor::new();
        ed.background_writes = true;
        let id = ed.add_buffer(Buffer::new("scratch", "mine"));
        let target = ed.plan_write(id, path.clone(), false).unwrap();
        assert!(ed.background_write(&target));
        bytes[0] = b'b';
        #[cfg(not(windows))]
        rewrite(&path, &bytes);
        // Windows denies in-place writes while the accepted version is
        // pinned. A competing writer can still replace the named file.
        #[cfg(windows)]
        {
            let peer = dir.path().join("peer");
            std::fs::write(&peer, &bytes).unwrap();
            std::fs::rename(peer, &path).unwrap();
        }
        assert!(!ed.write_target(&target));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert!(ed.buffers[id].path.is_none());
    }

    #[test]
    fn same_stamp_edits_block_direct_and_bulk_writes() {
        let dir = tmp("same-stamp");
        let path = dir.join("a");
        std::fs::write(&path, "base").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        retype(&mut ed, id, "mine");
        rewrite(&path, b"peer");
        assert!(ed.save(id).is_err());
        assert_eq!(ed.disk_state(id), super::Disk::Changed);
        assert_eq!(ed.write_all().changed, ["a"]);
        assert_eq!(std::fs::read(&path).unwrap(), b"peer");
        assert!(ed.buffers[id].modified);
        ed.save_file(id, true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(ed.disk_state(id), super::Disk::Same);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn same_stamp_change_after_planning_blocks_every_destination() {
        let dir = tmp("staged");
        let file = dir.join("source");
        let other = dir.join("other");
        std::fs::write(&file, "base").unwrap();
        std::fs::write(&other, "dest").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&file).unwrap());
        retype(&mut ed, id, "mine");
        for (path, force, bytes) in [
            (&file, false, b"next"),
            (&file, true, b"more"),
            (&other, false, b"last"),
        ] {
            let target = ed.plan_write(id, path.clone(), force).unwrap();
            rewrite(path, bytes);
            assert!(!ed.write_target(&target));
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            assert!(ed.buffers[id].modified);
            assert_eq!(ed.buffers[id].path.as_ref(), Some(&file));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn same_stamp_repairs_preserve_the_identity_of_the_raw_bytes() {
        let dir = tmp("repair");
        let path = dir.join("raw");
        std::fs::write(&path, b"a\xff").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        rewrite(&path, b"a\xfe");
        assert_eq!(ed.disk_state(id), super::Disk::Changed);
        ed.reload_from_disk(id).unwrap();
        assert_eq!(ed.disk_state(id), super::Disk::Same);
        rewrite(&path, b"a\xff");
        assert!(ed.save(id).is_err());
        // A valid replacement may have exactly the repaired display text.
        std::fs::write(&path, "a\u{fffd}").unwrap();
        ed.reload_from_disk(id).unwrap();
        assert_eq!(ed.disk_state(id), super::Disk::Same);
        assert!(ed.buffers[id].disk_hash().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_mapped_rewrite_cannot_pass_for_an_append() {
        // Simulate a live mapping showing the writer's new bytes without
        // mutating an actual mmap while the test holds references to it.
        let dir = tmp("mapped-rewrite");
        let path = dir.join("a");
        std::fs::write(&path, b"late+tail").unwrap();
        let visible = text_buffer::Buffer::with_text(b"late");
        let hash = Some(blake3::hash(b"base"));
        for modified in [false, true] {
            let result = super::DiskText::read(&path, &visible, modified, hash).unwrap();
            let super::DiskText::Replace(root, edit, _) = result else {
                panic!("rewritten mapping was shared");
            };
            assert!(root.eq_bytes(b"late+tail"));
            assert_eq!(edit.range, 0..4);
            assert_eq!(edit.new_len, 9);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writing_through_a_second_name_still_checks_the_original_bytes() {
        let dir = tmp("alias");
        let path = dir.join("file");
        let alias = dir.join("second");
        std::fs::write(&path, "base").unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
        retype(&mut ed, id, "mine");
        rewrite(&path, b"peer");
        let result = ed
            .plan_write(id, alias, false)
            .and_then(|target| ed.save_target(&target));
        assert!(super::is_conflict(&result.unwrap_err()));
        assert_eq!(std::fs::read(&path).unwrap(), b"peer");
        assert!(ed.buffers[id].modified);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_target_must_still_be_missing_at_publication() {
        let dir = tmp("absent");
        let path = dir.join("new");
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::new("draft", ""));
        retype(&mut ed, id, "mine");
        let target = ed.plan_write(id, path.clone(), false).unwrap();
        std::fs::write(&path, b"peer").unwrap();
        assert!(!ed.write_target(&target));
        assert_eq!(std::fs::read(&path).unwrap(), b"peer");
        assert!(ed.buffers[id].path.is_none());
        assert!(ed.buffers[id].modified);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn direct_saves_share_the_command_disk_guard() {
        let dir = tmp("direct-save");
        let file = dir.join("a.txt");
        std::fs::write(&file, "old").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&file).unwrap());
        retype(&mut ed, id, "mine");
        std::fs::write(&file, "someone else's edit").unwrap();
        assert!(!ed.write_now(id));
        assert!(ed.save(id).is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "someone else's edit"
        );
        assert!(ed.buffers[id].modified);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The reload: a grown file is an append sharing the text before,
    /// a tail that is not UTF-8 or a file changed within is the whole
    /// file again (repaired), and a file that is not UTF-8 and did not
    /// change is no change.
    #[test]
    fn a_reload_follows_or_loads_whole() {
        use crate::disk::Disk;
        let dir = tmp("reload");
        let f = dir.join("a.txt");
        std::fs::write(&f, "one\n").unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&f).unwrap());
        let pieces = ed.buffers[id].piece_count();
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, "one\ntwo\n").unwrap();
        assert_eq!(ed.disk_state(id), Disk::Changed);
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, Some(4));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n");
        assert_eq!(ed.buffers[id].piece_count(), pieces + 1);
        assert!(!ed.buffers[id].modified);
        assert_eq!(ed.disk_state(id), Disk::Same);
        // The first follow landed while hidden. It too is an undo node.
        let v = ed.add_view(id);
        // A tail that is not UTF-8: the whole file, repaired.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, b"one\ntwo\n\xff\n").unwrap();
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, None);
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n\u{fffd}\n");
        assert!(!ed.buffers[id].modified);
        // The same bytes, a new stamp: not a change, though the text
        // is not the bytes.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, b"one\ntwo\n\xff\n").unwrap();
        assert_eq!(ed.disk_state(id), Disk::Same);
        // Changed within: whole.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, "ONE\ntwo\n").unwrap();
        assert_eq!(ed.disk_state(id), Disk::Changed);
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, None);
        assert_eq!(ed.buffers[id].text(), "ONE\ntwo\n");
        // Each a node: undo walks them back.
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n\u{fffd}\n");
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\n");
        assert!(ed.undo(v));
        assert_eq!(ed.buffers[id].text(), "one\n");
        // A modified buffer whose text is a head of the file: the
        // reload appends and the buffer is clean on the file's text.
        assert!(ed.apply_edits(id, &[(4..4, "two\n".into())]));
        assert!(ed.buffers[id].modified);
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, Some(6));
        assert_eq!(ed.buffers[id].text(), "one\ntwo\nthree\n");
        assert!(!ed.buffers[id].modified);
        // A modified buffer whose file is its saved text: `:e!` loads
        // the disk back, whole.
        assert!(ed.apply_edits(id, &[(0..4, String::new())]));
        let r = ed.reload_from_disk(id).unwrap();
        assert_eq!(r.appended, None);
        assert_eq!(ed.buffers[id].text(), "one\ntwo\nthree\n");
        assert!(!ed.buffers[id].modified);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn tidied(text: &str, trim: bool, nl: bool, eol: Option<&str>) -> String {
        let mut out = text.to_string();
        for (r, t) in tidy_edits(text, trim, nl, eol).into_iter().rev() {
            out.replace_range(r, &t);
        }
        out
    }

    #[test]
    fn a_save_tidies_as_the_settings_say() {
        assert_eq!(tidied("a  \nb\t\n  \nc ", true, false, None), "a\nb\n\nc");
        assert_eq!(
            tidied("a \r\nb", true, true, None),
            "a\r\nb\r\n",
            "the file's own ending"
        );
        assert_eq!(tidied("a\r\nb\n", false, false, Some("\n")), "a\nb\n");
        assert_eq!(tidied("a\nb", false, true, Some("\r\n")), "a\r\nb\r\n");
        assert_eq!(
            tidied("", true, true, None),
            "",
            "an empty file stays empty"
        );
        assert_eq!(tidied("x\n", true, true, None), "x\n");
        assert!(tidy_edits("a\nb\n", true, true, Some("\n")).is_empty());
    }

    /// Buffer `id`'s text made `text` as an edit, so it is modified.
    fn retype(ed: &mut Editor, id: crate::BufferId, text: &str) {
        let b = &mut ed.buffers[id];
        let len = b.len();
        b.replace(0..len, text);
        assert!(b.modified);
    }

    /// A directory `dir` set to `mode` for as long as `f` runs, put back
    /// after — and `None` when it does not refuse a new file even so (a
    /// root that writes anywhere): the case cannot be made here.
    #[cfg(unix)]
    fn with_dir_mode<T>(dir: &std::path::Path, mode: u32, f: impl FnOnce() -> T) -> Option<T> {
        use std::os::unix::fs::PermissionsExt;
        let was = std::fs::metadata(dir).unwrap().permissions();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        let probe = dir.join(".probe");
        let refuses = std::fs::File::create(&probe).is_err();
        let _ = std::fs::remove_file(&probe);
        let got = refuses.then(f);
        std::fs::set_permissions(dir, was).unwrap();
        got
    }

    /// The NAS's case (docs/design/disk.md Decision 4): a file this user
    /// may write in a directory that refuses a new name — an SMB share
    /// whose ACL said so, `EACCES` (os error 13) at the sibling. The save
    /// steps down to writing the file in place, as vim does, cut to the
    /// new text, its mode its own, nothing left beside it.
    #[test]
    #[cfg(unix)]
    fn a_save_where_nothing_can_be_made_beside_writes_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("in-place");
        let f = dir.join("prometheus.yml");
        std::fs::write(&f, "scrape_interval: 15s and an old long tail\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&f).unwrap());
        retype(&mut ed, id, "scrape_interval: 30s\n");
        let Some(saved) = with_dir_mode(&dir, 0o555, || ed.save(id)) else {
            return;
        };
        saved.unwrap();
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "scrape_interval: 30s\n"
        );
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(!ed.buffers[id].modified);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "nothing beside it"
        );

        // A buffer reading the file's mapping is not written in place:
        // it would read the bytes being written over it.
        ed.buffers[id].mapped = true;
        retype(&mut ed, id, "scrape_interval: 45s\n");
        let refused = with_dir_mode(&dir, 0o555, || ed.save(id)).unwrap();
        assert_eq!(refused.unwrap_err().kind(), std::io::ErrorKind::Other);
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "scrape_interval: 30s\n"
        );
        ed.buffers[id].mapped = false;

        // A file that may not be written either: refused as permission,
        // which the shell offers to write as an administrator.
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o400)).unwrap();
        retype(&mut ed, id, "scrape_interval: 60s\n");
        let refused = with_dir_mode(&dir, 0o555, || ed.save(id)).unwrap();
        assert_eq!(
            refused.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "scrape_interval: 30s\n"
        );
        assert!(ed.buffers[id].modified);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file with a second name is written in place, so the other name
    /// reads the new text too: a rename over it would have parted them.
    #[test]
    fn a_save_keeps_a_hard_link() {
        let dir = tmp("hard-link");
        let f = dir.join("a.txt");
        std::fs::write(&f, "old\n").unwrap();
        std::fs::hard_link(&f, dir.join("b.txt")).unwrap();
        let mut ed = Editor::new();
        let id = ed.add_buffer(Buffer::from_file(&f).unwrap());
        retype(&mut ed, id, "new\n");
        ed.save(id).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "new\n");
        std::fs::remove_dir_all(&dir).ok();
    }
}
