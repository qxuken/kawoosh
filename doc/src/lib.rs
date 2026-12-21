//! `doc`: buffers, the edit journal, and layers of runs (kui.md crate
//! table; core.md's reasoning is the spec). Nothing here knows what a
//! pixel is — or a selection: those are the editor's.
//!
//! A [`Buffer`] is a piece-tree text plus a [`Journal`] of every edit, so a
//! coordinate computed at an older [`Version`] — a highlighter's run, an
//! LSP diagnostic — can be carried forward. Layers are named, sorted lists
//! of [`Run`]s; a provider submits an [`Update`] for a span at the version
//! it read, and the buffer transforms it to now. Runs are shifted eagerly
//! on every edit, so reading a layer is a slice, never a transform; a run
//! an edit lands inside is carried over it — stretched, shrunk, cut —
//! rather than dropped, so a token keeps its colour while it is typed in
//! and the producer's answer, which covers the edit, corrects it.

pub mod conflicts;
pub mod diagnostic;
pub mod durable;
pub mod fs;
pub mod line_diff;
pub mod paths;
pub mod perms;
pub mod version;

use std::ops::Range;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

pub use diagnostic::Diagnostic;
use slotmap::new_key_type;
pub use version::{Bias, Changed, Edit, Journal, Move, Stale, Version};

new_key_type! {
    /// A buffer's identity in the editor's table.
    pub struct BufferId;
}

/// A cheap hint for the watcher. Equal metadata never authorizes a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub mtime: Option<std::time::SystemTime>,
    #[cfg(unix)]
    change: Option<(u64, u64, i64, i64)>,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        Self::probe(path).ok().flatten()
    }

    /// Only a missing destination can be treated as a new file at save time.
    pub fn probe(path: &Path) -> std::io::Result<Option<Stamp>> {
        use std::io::{Error, ErrorKind};
        let result = if let Some(host) = crate::fs::remote(path) {
            let (fs, p) = host?;
            fs.stat(&p).map(|st| {
                st.is_file.then(|| Stamp {
                    len: st.size,
                    mtime: st
                        .modified
                        .map(|s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s)),
                    #[cfg(unix)]
                    change: None,
                })
            })
        } else {
            std::fs::metadata(path).map(|m| Self::from_metadata(&m))
        };
        match result {
            Ok(Some(stamp)) => Ok(Some(stamp)),
            Ok(None) => Err(Error::other("not a regular file")),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn from_metadata(m: &std::fs::Metadata) -> Option<Stamp> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        m.is_file().then(|| Stamp {
            len: m.len(),
            mtime: m.modified().ok(),
            #[cfg(unix)]
            change: Some((m.dev(), m.ino(), m.ctime(), m.ctime_nsec())),
        })
    }
}

/// Most buffers already own the exact saved bytes. Freeze a digest instead
/// when they do not (a live mapping, repaired UTF-8, or an accepted conflict).
pub type DiskHash = blake3::Hash;

/// Metadata and byte identity from one read or explicit acceptance. Without
/// a separate digest the buffer's saved piece tree holds the original bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskBaseline {
    pub stamp: Option<Stamp>,
    pub hash: Option<DiskHash>,
}

pub fn disk_hash(bytes: &[u8]) -> DiskHash {
    if bytes.len() < 1 << 20 {
        blake3::hash(bytes)
    } else {
        blake3::Hasher::new().update_rayon(bytes).finalize()
    }
}

/// One styled range in a layer. `style` and `tag` mean whatever the layer's
/// producer says — a token class, a diagnostic severity plus a message id.
/// How far to either side of an offset a grapheme boundary is looked
/// for, bytes; see `Buffer::grapheme_window`.
const GRAPHEME_WINDOW: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub range: Range<usize>,
    pub style: u32,
    pub tag: u32,
}

/// A whole span of a layer, replaced at once — how highlighters work.
#[derive(Clone, Debug)]
pub struct Update {
    pub layer: &'static str,
    /// The version the producer read.
    pub version: Version,
    /// The region the producer is authoritative over; runs outside it in
    /// the existing layer are kept.
    pub span: Range<usize>,
    pub runs: Vec<Run>,
}

/// A layer's runs, in chunks of up to [`CHUNK_RUNS`] with a base offset
/// each and the runs' ranges relative to it. An edit moves everything
/// after it by one delta, so the chunks past it move by their base —
/// a few thousand additions for a bundle's four million runs — and only
/// the chunk or two it landed in has its runs walked; a producer's
/// update likewise replaces whole chunks inside its span and walks the
/// two at its edges. Every walk that was `O(runs)` per keystroke is
/// `O(chunks + a chunk)`.
///
/// Runs may overlap — a diagnostic over a whole call with errors inside
/// it — and then their ends are not in order, which every binary search
/// over ends assumes: a layer whose runs nest (`nested`) is walked run
/// by run. Highlights are painted flat and never nest; the
/// layers that do are a buffer's diagnostics, a few hundred runs.
#[derive(Clone, Debug, Default)]
struct Layer {
    /// Ascending by start, none empty; they overlap only when `nested`.
    chunks: Vec<Chunk>,
    /// Whether any run overlaps another, in one chunk or across two
    /// ([`Layer::seal`]).
    nested: bool,
    /// How many times a producer replaced runs ([`Buffer::layer_changes`]).
    changes: u64,
}

const CHUNK_RUNS: usize = 512;

#[derive(Clone, Debug)]
struct Chunk {
    base: usize,
    /// Ascending by start, non-empty, `range` relative to `base`.
    runs: Vec<Run>,
    /// The furthest end, relative to `base`: the last run's unless they
    /// nest.
    reach: usize,
    /// Whether a run overlaps another ([`nests`]).
    nested: bool,
}

impl Chunk {
    /// The runs as one chunk, `base` their first start. None for none.
    fn of(runs: &[Run]) -> Option<Self> {
        let base = runs.first()?.range.start;
        Some(Self {
            base,
            runs: runs
                .iter()
                .map(|r| Run {
                    range: r.range.start - base..r.range.end - base,
                    ..r.clone()
                })
                .collect(),
            reach: runs.iter().map(|r| r.range.end).max()? - base,
            nested: nests(runs),
        })
    }

    fn start(&self) -> usize {
        self.base + self.runs[0].range.start
    }

    fn end(&self) -> usize {
        self.base + self.reach
    }

    fn absolute(&self) -> Vec<Run> {
        self.runs
            .iter()
            .map(|r| Run {
                range: r.range.start + self.base..r.range.end + self.base,
                ..r.clone()
            })
            .collect()
    }

    /// An edit can move or remove runs but cannot split a chunk.
    /// Work in absolute bytes, then rebase the survivors in the same
    /// allocation. Return false when the whole chunk disappeared.
    fn edit_runs(&mut self, edit: impl FnOnce(&mut Vec<Run>)) -> bool {
        for r in &mut self.runs {
            r.range.start += self.base;
            r.range.end += self.base;
        }
        edit(&mut self.runs);
        let Some(first) = self.runs.first() else {
            return false;
        };
        self.base = first.range.start;
        self.reach = 0;
        for r in &mut self.runs {
            r.range.start -= self.base;
            r.range.end -= self.base;
            self.reach = self.reach.max(r.range.end);
        }
        self.nested = nests(&self.runs);
        true
    }

    fn shift(&mut self, delta: isize) {
        self.base = (self.base as isize + delta) as usize;
    }
}

/// Sorted absolute runs as chunks.
fn chunked(runs: &[Run]) -> impl Iterator<Item = Chunk> + '_ {
    runs.chunks(CHUNK_RUNS).filter_map(Chunk::of)
}

impl Layer {
    fn set(&mut self, mut runs: Vec<Run>) {
        runs.sort_by_key(|r| r.range.start);
        self.chunks = chunked(&runs).collect();
        self.seal();
    }

    fn clear(&mut self) {
        self.chunks.clear();
        self.nested = false;
    }

    /// Says whether the runs nest, after the chunks changed.
    fn seal(&mut self) {
        self.nested = self.chunks.iter().any(|c| c.nested)
            || self.chunks.windows(2).any(|w| w[0].end() > w[1].start());
    }

    /// The first chunk that may reach past `at`: the first whose end
    /// does when the chunks' ends are in order, the first of all when
    /// they nest.
    fn reaching(&self, at: usize) -> usize {
        if self.nested {
            0
        } else {
            self.chunks.partition_point(|c| c.end() <= at)
        }
    }

    /// Every run, absolute, in order.
    fn flat(&self) -> Vec<Run> {
        self.chunks.iter().flat_map(Chunk::absolute).collect()
    }

    /// The runs overlapping `range`, absolute, in order.
    fn visit(&self, range: &Range<usize>, mut emit: impl FnMut(Run)) {
        let lo = self.reaching(range.start);
        let hi = self.chunks.partition_point(|c| c.start() < range.end);
        for c in &self.chunks[lo..hi.max(lo)] {
            if c.end() <= range.start {
                continue;
            }
            let a = if c.nested {
                0
            } else {
                c.runs
                    .partition_point(|r| r.range.end + c.base <= range.start)
            };
            let b = c
                .runs
                .partition_point(|r| r.range.start + c.base < range.end);
            for r in &c.runs[a..b.max(a)] {
                if r.range.end + c.base <= range.start {
                    continue;
                }
                emit(Run {
                    range: r.range.start + c.base..r.range.end + c.base,
                    ..r.clone()
                });
            }
        }
    }

    #[cfg(test)]
    fn query(&self, range: &Range<usize>) -> Vec<Run> {
        let mut runs = Vec::new();
        self.visit(range, |r| runs.push(r));
        runs
    }

    /// Every run, absolute — a test's reading.
    #[cfg(test)]
    fn all(&self) -> Vec<Run> {
        self.flat()
    }

    /// Across one edit: chunks before it stay, chunks after it move by
    /// its delta, the ones it touches have their runs carried one by one
    /// ([`shift_runs`]).
    fn shift(&mut self, edit: &Edit) {
        let delta = edit.new_len as isize - edit.removed() as isize;
        self.chunks.retain_mut(|c| {
            if c.end() <= edit.range.start {
                return true;
            }
            if c.start() >= edit.range.end {
                c.shift(delta);
                return true;
            }
            c.edit_runs(|runs| shift_runs(runs, edit))
        });
        self.seal();
    }

    /// [`Self::shift_many`] over edits that moved text: the chunks an edit
    /// reaches into are walked as one ([`carry_moving_many`]), since a run
    /// it moved may land before one it did not; the chunks between the
    /// edits move by the delta of the edits before them.
    fn shift_many_moving(&mut self, edits: &[(Edit, Vec<Move>)]) {
        let mut before = Vec::with_capacity(edits.len() + 1);
        before.push(0isize);
        for (e, _) in edits {
            before.push(before[before.len() - 1] + e.new_len as isize - e.removed() as isize);
        }
        let mut out = Vec::with_capacity(self.chunks.len());
        let mut reached: Vec<Run> = Vec::new();
        for mut c in self.chunks.drain(..) {
            let lo = edits.partition_point(|(e, _)| e.range.end <= c.start());
            if edits.get(lo).is_some_and(|(e, _)| e.range.start < c.end()) {
                reached.extend(c.absolute());
                continue;
            }
            if !reached.is_empty() {
                out.extend(chunked(&carry_moving_many(
                    std::mem::take(&mut reached),
                    edits,
                )));
            }
            c.shift(before[lo]);
            out.push(c);
        }
        if !reached.is_empty() {
            out.extend(chunked(&carry_moving_many(reached, edits)));
        }
        self.chunks = out;
        self.seal();
    }

    /// Across several ascending, disjoint edits at once: the delta of the
    /// edits passed accumulates over the chunks, and a chunk an edit
    /// reaches into has its runs walked ([`shift_runs_many_from`]). Runs
    /// that nest go one by one ([`carry_each`]): the walk keeps one delta,
    /// the edits before the run it is on, and a long run's carry takes it
    /// past the start of the runs inside it.
    fn shift_many(&mut self, edits: &[Edit]) {
        if self.nested {
            let mut runs = self.flat();
            carry_each(&mut runs, edits);
            self.set(runs);
            return;
        }
        let (mut ei, mut delta) = (0usize, 0isize);
        self.chunks.retain_mut(|c| {
            let (start, end) = (c.start(), c.end());
            // Edits wholly before the chunk shift all of it.
            while ei < edits.len() && edits[ei].range.end <= start {
                delta += edits[ei].new_len as isize - edits[ei].removed() as isize;
                ei += 1;
            }
            if ei < edits.len() && edits[ei].range.start < end {
                c.edit_runs(|runs| shift_runs_many_from(runs, edits, &mut ei, &mut delta))
            } else {
                c.shift(delta);
                true
            }
        });
        self.seal();
    }

    /// Replaces the runs in `span` with `fresh` (sorted, inside it): the
    /// chunks wholly inside go, the two at the edges keep their runs
    /// outside the span — a run straddling an edge keeps its part
    /// outside, the producer's fresh run for the same token ending where
    /// the span does — and the region is chunked again.
    fn splice(&mut self, span: &Range<usize>, fresh: Vec<Run>) {
        let lo = self.reaching(span.start);
        let hi = self
            .chunks
            .partition_point(|c| c.start() < span.end)
            .max(lo);
        let mut region: Vec<Run> = Vec::new();
        for c in &self.chunks[lo..hi] {
            if c.start() >= span.start && c.end() <= span.end {
                continue;
            }
            for r in c.absolute() {
                if r.range.end <= span.start || r.range.start >= span.end {
                    region.push(r);
                    continue;
                }
                if r.range.start < span.start {
                    region.push(Run {
                        range: r.range.start..span.start,
                        ..r.clone()
                    });
                }
                if r.range.end > span.end {
                    region.push(Run {
                        range: span.end..r.range.end,
                        ..r
                    });
                }
            }
        }
        region.extend(fresh);
        region.sort_by_key(|r| r.range.start);
        let fresh: Vec<Chunk> = chunked(&region).collect();
        self.chunks.splice(lo..hi, fresh);
        self.seal();
    }
}

/// An immutable, `Send` view of a buffer's text at one version, for a
/// provider on another thread. Cloning the piece tree is O(1).
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub text: text_buffer::Buffer,
    pub version: Version,
}

// Keep the piece tree's allocation for valid text. Byte ranges can
// also split a scalar, so the lossy fallback is part of the contract.
fn decode(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

impl Snapshot {
    pub fn len(&self) -> usize {
        self.text.len()
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn text(&self) -> String {
        decode(self.text.collect())
    }
    pub fn slice(&self, range: Range<usize>) -> String {
        decode(self.text.collect_range(range))
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Snapshot>();
};

/// From this many edits at once, `replace_many` rebuilds the tree in one
/// pass rather than splicing each: below it a few path copies are
/// cheaper than a rebuild, above it the rebuild is.
const BULK_EDITS: usize = 32;
/// The most a compaction copies: a session's small pieces in a file of
/// any size; a huge file edited on every line has more, and is left as
/// its edits made it.
const COMPACT_BUDGET: usize = 64 << 20;

#[derive(Clone, Debug)]
pub struct Buffer {
    text: text_buffer::Buffer,
    journal: Journal,
    layers: Vec<(&'static str, Layer)>,
    pub name: String,
    pub path: Option<PathBuf>,
    /// Whether the text is not what was last written or loaded
    /// ([`Buffer::mark_saved`]). An edit sets it; an undo or redo asks
    /// the text (`saved`), so stepping back to what was saved is clean.
    pub modified: bool,
    /// The text as it was last written or loaded: a piece tree, shared
    /// with the text until an edit, so `restore` can tell in one
    /// pointer compare whether an undo landed back on it.
    saved: text_buffer::Buffer,
    pub read_only: bool,
    /// Holds secrets (docs/design/secrets.md): no history row, no
    /// moment, not in a session, not sent to a server, and a yank from
    /// it a secret in the register and concealed on the clipboard.
    pub private: bool,
    /// Show secret values in this buffer’s editor panes.
    pub show_secrets: bool,
    /// Its text reads the file's own mapping (a big file opened on the io
    /// thread), and so may its undo states: a save never writes that
    /// file in place, which would change the text under the buffer
    /// (docs/design/disk.md Decision 4).
    pub mapped: bool,
    /// The file a buffer that is not one stands for — a vault decrypted
    /// into a scratch — which `%` names in a command line.
    pub about: Option<PathBuf>,
    file: FileState,
    /// The kind of thing this is, for the systems: `"rust"`, `"lua"`,
    /// `"text"`… Set by whoever made it — the shell detects a file's
    /// (`kawoosh_languages::detect`); `doc` knows no language.
    pub language: Arc<str>,
    /// For a buffer that is not a file: who handles its writes (a Lua
    /// `on_write` — the file manager's directory listing).
    pub hook: Option<String>,
    /// The piece count past which the next edit compacts the tree
    /// (`text_buffer::Buffer::compact`): twice what the text had when it
    /// was last whole, so a session's edits are gathered up now and then
    /// and a search's spans stay long. Raised past the count either way,
    /// so a text the budget will not gather is not asked on every edit.
    compact_at: usize,
    /// Recently measured prefix of a long line, shared by status and jump tracking.
    column_prefix: std::cell::Cell<Option<(Version, usize, usize, usize)>>,
    /// Contiguous regional indicators already measured. Repeated grapheme
    /// lookups in one run must not rescan the prefix for every flag.
    indicator_run: std::cell::Cell<Option<(Version, usize, usize)>>,
    /// Adjacent typing sites may all lie inside one composed character.
    /// Reuse its boundaries until the text changes.
    last_cluster: std::cell::Cell<Option<(Version, usize, usize)>>,
}

/// A missing disk stamp is meaningful only for a ready buffer (a new
/// file or scratch). A placeholder can never be treated as a new file.
#[derive(Clone, Copy, Debug)]
enum FileState {
    Opening {
        progress: (usize, usize),
        before: Option<Stamp>,
    },
    Failed,
    Ready(DiskBaseline),
}

impl Buffer {
    pub fn new(name: impl Into<String>, text: &str) -> Self {
        let compact_at = 2 * text_buffer::natural_pieces(text.len());
        let text = text_buffer::Buffer::with_text(text.as_bytes());
        Self {
            saved: text.clone(),
            text,
            journal: Journal::new(),
            layers: Vec::new(),
            name: name.into(),
            path: None,
            modified: false,
            read_only: false,
            private: false,
            show_secrets: false,
            mapped: false,
            about: None,
            file: FileState::Ready(DiskBaseline::default()),
            language: Arc::from("text"),
            hook: None,
            compact_at,
            column_prefix: Default::default(),
            indicator_run: Default::default(),
            last_cluster: Default::default(),
        }
    }

    /// After an edit: the tree gathered up when its pieces have grown
    /// past the mark (see `compact_at`). The text and its history are
    /// what they were; only the pieces change.
    fn settle(&mut self) {
        let pieces = self.text.piece_count();
        if pieces <= self.compact_at {
            return;
        }
        self.text.compact(COMPACT_BUDGET);
        let natural = text_buffer::natural_pieces(self.text.len());
        self.compact_at = (2 * natural).max(2 * self.text.piece_count());
    }

    /// A buffer for `path` whose text is still on its way — the io
    /// system's `open_file` is mapping and indexing it — so a pane can
    /// show it and say how far it is. [`Buffer::attach`] brings the text.
    pub fn opening(path: &Path, total: usize) -> Self {
        let name = crate::paths::file_name(path)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let mut buf = Self::new(name, "");
        buf.path = Some(path.to_path_buf());
        buf.read_only = true;
        // Sample before mapping. A remote worker takes the stamp itself.
        let before = crate::fs::remote(path)
            .is_none()
            .then(|| Stamp::of(path))
            .flatten();
        buf.file = FileState::Opening {
            progress: (0, total),
            before,
        };
        buf
    }

    pub fn loading(&self) -> Option<(usize, usize)> {
        match self.file {
            FileState::Opening { progress, .. } => Some(progress),
            _ => None,
        }
    }

    pub fn open_progress(&mut self, done: usize, total: usize) {
        if let FileState::Opening { progress, .. } = &mut self.file {
            *progress = (done, total);
        }
    }

    pub fn fail_open(&mut self) {
        if self.loading().is_some() {
            self.file = FileState::Failed;
        }
    }

    pub fn open_failed(&self) -> bool {
        matches!(self.file, FileState::Failed)
    }

    pub fn disk_baseline(&self) -> DiskBaseline {
        match self.file {
            FileState::Ready(baseline) => baseline,
            _ => DiskBaseline::default(),
        }
    }

    pub fn disk_stamp(&self) -> Option<Stamp> {
        self.disk_baseline().stamp
    }

    pub fn disk_hash(&self) -> Option<DiskHash> {
        self.disk_baseline().hash
    }

    pub fn mapped_hash(&self) -> Option<DiskHash> {
        if self.mapped { self.disk_hash() } else { None }
    }

    pub fn set_disk_baseline(&mut self, baseline: DiskBaseline) {
        if self.ensure_loaded().is_ok() {
            self.file = FileState::Ready(baseline);
        }
    }

    /// Only an attached document may accept a new disk baseline.
    pub fn set_disk_stamp(&mut self, stamp: Option<Stamp>) {
        if let FileState::Ready(baseline) = &mut self.file {
            baseline.stamp = stamp;
        }
    }

    /// The text an [`Buffer::opening`] buffer was waiting for: what
    /// `set_text` does, with a piece tree in hand, and the buffer
    /// writable again. History starts here.
    pub fn attach(&mut self, text: text_buffer::Buffer) -> Version {
        let len = text.len();
        self.compact_at = 2 * text_buffer::natural_pieces(len);
        self.text = text;
        for (_, layer) in &mut self.layers {
            layer.clear();
        }
        let stamp = match self.file {
            FileState::Opening { before, .. } => before,
            _ => None,
        };
        self.file = FileState::Ready(DiskBaseline { stamp, hash: None });
        self.read_only = false;
        self.mark_saved();
        let v = self.journal.version().next();
        self.journal.reset_to(v);
        v
    }

    /// All save paths, including forced writes, need an actual document.
    pub fn ensure_loaded(&self) -> Result<(), &'static str> {
        match self.file {
            FileState::Opening { .. } => Err("still opening"),
            FileState::Failed => Err("open failed, use :e! to retry before writing"),
            FileState::Ready(_) => Ok(()),
        }
    }

    /// Writes the text to `out` piece by piece, never as one string —
    /// a ten-gigabyte save allocates nothing.
    pub fn write_to(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        self.text.write_to(out)
    }

    pub fn from_file(path: &Path) -> std::io::Result<Self> {
        let (disk, read) = Self::read_file(path)?;
        Ok(Self::from_read(path, disk, read))
    }

    /// The file's stamp, then its bytes as they are — a host's file
    /// through its domain (docs/design/domains.md). The stamp before
    /// the read: a write that lands between the two reads as a change
    /// later, which a comparison of the texts answers, where the other
    /// order would miss it.
    pub fn read_file(path: &Path) -> std::io::Result<(Option<Stamp>, Vec<u8>)> {
        let disk = Stamp::of(path);
        let read = match crate::fs::remote(path) {
            Some(host) => {
                let (fs, p) = host?;
                fs.read(&p)?
            }
            None => std::fs::read(path)?,
        };
        Ok((disk, read))
    }

    /// A buffer on `path` from what [`Buffer::read_file`] read there.
    pub fn from_read(path: &Path, disk: Option<Stamp>, read: Vec<u8>) -> Self {
        // The bytes read are the text's one block: a valid file is not
        // copied again, an invalid one is repaired into a fresh vector.
        let (bytes, hash) = match String::from_utf8(read) {
            Ok(s) => (s.into_bytes(), None),
            Err(e) => (
                String::from_utf8_lossy(e.as_bytes())
                    .into_owned()
                    .into_bytes(),
                Some(disk_hash(e.as_bytes())),
            ),
        };
        let name = crate::paths::file_name(path)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let mut buf = Self::new(name, "");
        buf.text = text_buffer::Buffer::from_bytes(bytes);
        buf.saved = buf.text.clone();
        buf.path = Some(path.to_path_buf());
        buf.file = FileState::Ready(DiskBaseline { stamp: disk, hash });
        buf
    }

    // ------------------------------------------------------------ reading

    pub fn version(&self) -> Version {
        self.journal.version()
    }

    /// The text is what is on disk (or what a scratch buffer was filled
    /// with): clean now, and clean again whenever an undo or redo brings
    /// this text back.
    pub fn mark_saved(&mut self) {
        self.saved = self.text.clone();
        self.modified = false;
    }

    /// A background save landed. Edits made since the snapshot remain dirty.
    pub fn mark_snapshot_saved(&mut self, snapshot: text_buffer::Buffer) {
        self.modified = !self.text.same_text(&snapshot);
        self.saved = snapshot;
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Whether `root` is the text that was last written or loaded — the
    /// undo history asking which of its states is the clean one. One
    /// pointer compare when it is the very tree; else the pieces they
    /// share are skipped and the rest read.
    pub fn is_saved_text(&self, root: &text_buffer::Buffer) -> bool {
        root.same_text(&self.saved)
    }

    /// The text as it was last written or loaded — what an undo lands
    /// on to be clean again, and what a draft of this buffer is a
    /// draft of.
    pub fn saved_text(&self) -> &text_buffer::Buffer {
        &self.saved
    }

    /// Back to the saved text, as one journaled edit ([`Buffer::restore`]):
    /// what `:q!` does to a buffer whose changes it discards. Clean after.
    pub fn revert(&mut self) -> Version {
        let saved = self.saved.clone();
        self.restore(saved)
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            version: self.version(),
        }
    }

    /// The piece tree itself, for a reader that walks the bytes in place
    /// — a search over a mapped file, which copies nothing of it.
    pub fn tree(&self) -> &text_buffer::Buffer {
        &self.text
    }

    /// The whole text. Allocates; for a provider use [`Buffer::snapshot`].
    pub fn text(&self) -> String {
        decode(self.text.collect())
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        let range = range.start.min(self.len())..range.end.min(self.len());
        decode(self.text.collect_range(range))
    }

    /// Borrow a contiguous range when possible. A range crossing a piece
    /// boundary must be decoded together, since a piece may split a scalar.
    pub fn slice_cow(&self, range: Range<usize>) -> std::borrow::Cow<'_, str> {
        let range = range.start.min(self.len())..range.end.min(self.len());
        if let Some(bytes) = self.text.chunk_at(range.start).get(..range.len()) {
            String::from_utf8_lossy(bytes)
        } else {
            std::borrow::Cow::Owned(self.slice(range))
        }
    }

    /// `range` as the piece tree's chunks, in order, borrowed — a scan
    /// that copies nothing (a long line's cells). A chunk may end inside
    /// a char.
    pub fn visit_range(&self, range: Range<usize>, f: impl FnMut(&[u8])) {
        let range = range.start.min(self.len())..range.end.min(self.len());
        self.text.visit_range(range, f);
    }

    /// Count scalar starts in valid UTF-8 without allocating a line prefix.
    /// A chunk boundary can split a scalar.
    pub fn char_count(&self, range: Range<usize>) -> usize {
        let scalars = |range: Range<usize>| {
            let mut count = 0;
            self.visit_range(range, |bytes| {
                count += if bytes.is_ascii() {
                    bytes.len()
                } else {
                    bytes.iter().filter(|&&b| (b as i8) >= -64).count()
                };
            });
            count
        };
        const STRIDE: usize = 4096;
        if range.len() < STRIDE {
            return scalars(range);
        }
        let end = range.start + range.len() / STRIDE * STRIDE;
        let version = self.version();
        let prefix = match self.column_prefix.get() {
            Some((v, start, old, count)) if v == version && start == range.start && old <= end => {
                count + scalars(old..end)
            }
            _ => scalars(range.start..end),
        };
        self.column_prefix
            .set(Some((version, range.start, end, prefix)));
        prefix + scalars(end..range.end)
    }

    pub fn byte_at(&self, offset: usize) -> Option<u8> {
        self.text.byte_at(offset)
    }

    /// Lines, counting the one after a trailing newline: `"a\n"` is two.
    pub fn line_count(&self) -> usize {
        self.text.newline_count() + 1
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.text.line_of_offset(offset.min(self.len()))
    }

    /// The byte range of line `ln` without its newline; the last line
    /// runs to the end of the text.
    pub fn line_range(&self, ln: usize) -> Range<usize> {
        let ln = ln.min(self.line_count() - 1);
        match self.text.get_line_range(ln) {
            Some(r) => {
                let mut end = r.end;
                if end > r.start && self.text.byte_at(end - 1) == Some(b'\n') {
                    end -= 1;
                }
                if end > r.start && self.text.byte_at(end - 1) == Some(b'\r') {
                    end -= 1;
                }
                r.start..end
            }
            None => self.len()..self.len(),
        }
    }

    pub fn line_start(&self, ln: usize) -> usize {
        self.line_range(ln).start
    }

    /// The journal's replacement widened to complete lines, including
    /// the final line break when present. Both versions share the prefix
    /// before the first touched line and the suffix after the last, even
    /// when an edit splits or joins lines. A stale journal requires a rebuild.
    pub fn changed_lines_since(&self, from: Version) -> Result<Option<Changed>, Stale> {
        let Some(mut change) = self.journal.changed_since(from, self.len())? else {
            return Ok(None);
        };
        change.start = self.line_start(self.line_of(change.start));
        let next = self.line_of(change.new_end) + 1;
        let end = if next < self.line_count() {
            self.line_start(next)
        } else {
            self.len()
        };
        change.old_end += end - change.new_end;
        change.new_end = end;
        Ok(Some(change))
    }

    /// Where every line starts, in one pass over the text: the way to
    /// ask about every line at once — each line's range, or the line
    /// of each of many offsets by binary search — where asking one at a
    /// time would scan a piece per question.
    pub fn line_starts(&self) -> Vec<usize> {
        let mut starts = vec![0];
        let mut base = 0;
        self.visit_range(0..self.len(), |chunk| {
            starts.extend(
                chunk
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| **b == b'\n')
                    .map(|(i, _)| base + i + 1),
            );
            base += chunk.len();
        });
        starts
    }

    /// The line (from 0) at `offset`, given [`Buffer::line_starts`].
    pub fn line_at(starts: &[usize], offset: usize) -> usize {
        starts.partition_point(|s| *s <= offset).saturating_sub(1)
    }

    /// The range of line `ln` without its newline, given
    /// [`Buffer::line_starts`] — the last line runs to the end.
    pub fn line_range_in(&self, starts: &[usize], ln: usize) -> Range<usize> {
        let start = starts[ln.min(starts.len() - 1)];
        let mut end = starts.get(ln + 1).map_or(self.len(), |s| s - 1);
        if end > start && self.byte_at(end - 1) == Some(b'\r') {
            end -= 1;
        }
        start..end
    }

    /// Where the line whose bytes were `line` (its `line_range`) at
    /// version `from` is now — the line it became, however the text
    /// was edited since — or `None` once it was deleted. A line's
    /// identity through the journal: its bytes, carried through every
    /// edit since as `Journal::carry_range` carries a result — text
    /// typed at the edges falls out, which is what keeps a line opened
    /// above or below from being it — and, while none are left,
    /// growing over what is typed where they were: `cc` takes exactly
    /// a line's bytes, and what is typed then is the same line. The
    /// line is deleted by the one edit that leaves none of its bytes
    /// and took bytes beyond them — its newline, before or after,
    /// whichever `dd` takes where the line is by then; a range of
    /// lines — and nothing typed where it was, an undo among them
    /// (which the journal cannot tell from typing), brings it back, so
    /// a tracker treats a deletion and a creation of one name as no
    /// change, and a listing reads the directory again.
    pub fn line_now(&self, line: Range<usize>, from: Version) -> Option<usize> {
        let r = self.line_carried(line, from, self.version())?;
        Some(self.line_of(r.start))
    }

    /// The bytes of the line `line` was at version `from` as of version
    /// `to` — where it was then, by the same carry as [`Buffer::line_now`]
    /// — or `None` once it was deleted by then. A range in the text of
    /// version `to`, which is not this text unless `to` is now.
    pub fn line_carried(
        &self,
        line: Range<usize>,
        from: Version,
        to: Version,
    ) -> Option<Range<usize>> {
        let mut r = line;
        for edit in self.journal.edits_between(from, to).ok()? {
            let before = r.clone();
            let (start_bias, end_bias) = if r.is_empty() {
                (Bias::Left, Bias::Right)
            } else {
                (Bias::Right, Bias::Left)
            };
            let a = edit.transform_offset(r.start, start_bias);
            let b = edit.transform_offset(r.end, end_bias);
            r = a..b.max(a);
            // Gone when the edit left none of its bytes and took bytes
            // beyond them; a line with no bytes left (emptied, or empty
            // from the start) goes when the byte where it was is taken
            // — an edit elsewhere is not its business.
            let gone = if before.is_empty() {
                edit.range.start <= before.start && edit.range.end > before.start
            } else {
                edit.range.start < before.start || edit.range.end > before.end
            };
            if r.is_empty() && edit.removed() > 0 && gone {
                return None;
            }
        }
        Some(r)
    }

    pub fn line_text(&self, ln: usize) -> String {
        self.slice(self.line_range(ln))
    }

    /// Steps `offset` (clamped to the text) back to a char boundary.
    pub fn floor_byte(&self, mut offset: usize) -> usize {
        offset = offset.min(self.len());
        while offset > 0 && matches!(self.byte_at(offset), Some(b) if (b & 0xC0) == 0x80) {
            offset -= 1;
        }
        offset
    }

    /// Start with a small window. Expand only when the cluster touches
    /// a clipped edge. Never interpret a partial cluster as a selection.
    fn grapheme_window(&self, offset: usize) -> (usize, usize) {
        let version = self.version();
        if let Some((v, left, right)) = self.last_cluster.get()
            && v == version
            && (left..right).contains(&offset)
        {
            return (left, right);
        }
        let line = self.line_range(self.line_of(offset));
        let mut radius = GRAPHEME_WINDOW;
        loop {
            let mut start = self.floor_byte(offset.saturating_sub(radius).max(line.start));
            let indicator = |i| {
                self.byte_at(i) == Some(0xf0)
                    && self.byte_at(i + 1) == Some(0x9f)
                    && self.byte_at(i + 2) == Some(0x87)
                    && matches!(self.byte_at(i + 3), Some(0xa6..=0xbf))
            };
            if start > line.start && indicator(start) {
                let cached = self.indicator_run.get();
                let mut run = start;
                let mut end = start + 4;
                loop {
                    if let Some((v, lo, hi)) = cached
                        && v == version
                        && (lo..=hi).contains(&run)
                    {
                        run = lo;
                        end = end.max(hi);
                        break;
                    }
                    if run < line.start + 4 || !indicator(run - 4) {
                        break;
                    }
                    run -= 4;
                }
                self.indicator_run.set(Some((version, run, end)));
                if !(start - run).is_multiple_of(8) {
                    start -= 4;
                }
            }
            let end = self.floor_byte(offset.saturating_add(radius).min(line.end));
            let text = self.slice(start..end);
            let mut left = start;
            let mut right = end;
            let mut seen = 0;
            for (i, _) in text.grapheme_indices(true) {
                if start + i > offset {
                    right = start + i;
                    break;
                }
                left = start + i;
                seen += 1;
            }
            // The first internal break may be spurious when the window
            // starts inside the Extend* before an emoji joiner.
            if (seen <= 2 && start > line.start) || (right == end && end < line.end) {
                radius = radius.saturating_mul(2);
                continue;
            }
            self.last_cluster.set(Some((version, left, right)));
            return (left, right);
        }
    }

    /// The line's text end, when `offset` sits in its terminator — the
    /// `\n`, or the `\r` of a `\r\n` — and where the next line starts.
    fn in_terminator(&self, offset: usize) -> Option<(usize, usize)> {
        let ln = self.line_of(offset);
        let end = self.line_range(ln).end;
        (offset >= end && offset < self.len()).then(|| {
            // The raw range stops at the `\n`; the next line is past it.
            let next = self
                .text
                .get_line_range(ln)
                .map_or(self.len(), |r| (r.end + 1).min(self.len()));
            (end, next)
        })
    }

    /// Between ASCII bytes the only joined pair is CRLF. Avoid reading
    /// the line for every caret in a large selection set.
    fn ascii_boundary(&self, offset: usize) -> bool {
        matches!(
            (self.byte_at(offset - 1), self.byte_at(offset)),
            (Some(a), Some(b)) if a.is_ascii() && b.is_ascii() && (a, b) != (b'\r', b'\n')
        )
    }

    /// Steps `offset` back to the start of the grapheme cluster it is in
    /// — a flag's two regional indicators, a letter and its combining
    /// mark, an emoji sequence are one unit for a caret.
    pub fn floor_char(&self, offset: usize) -> usize {
        let offset = self.floor_byte(offset);
        if offset == 0 || offset >= self.len() || self.ascii_boundary(offset) {
            return offset;
        }
        if let Some((end, _)) = self.in_terminator(offset) {
            return end;
        }
        self.grapheme_window(offset).0
    }

    /// The grapheme boundary after `offset`, or the end.
    pub fn next_char(&self, offset: usize) -> usize {
        if offset >= self.len() {
            return self.len();
        }
        if self.ascii_boundary(offset + 1) {
            return offset + 1;
        }
        if let Some((_, next)) = self.in_terminator(offset) {
            return next;
        }
        self.grapheme_window(offset).1
    }

    /// The grapheme boundary before `offset`, or 0.
    pub fn prev_char(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        self.floor_char(offset - 1)
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        let end = self.next_char(offset);
        if end <= offset {
            return None;
        }
        self.slice(offset..end).chars().next()
    }

    // ------------------------------------------------------------ writing

    /// Replaces `range` with `text`, journals it, shifts every layer, and
    /// returns the version produced. `range` must sit on char boundaries.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Version {
        let range = range.start.min(self.len())..range.end.min(self.len());
        let range = range.start..range.end.max(range.start);
        if range.is_empty() && text.is_empty() {
            return self.version();
        }
        if !range.is_empty() {
            self.text.erase(range.start, range.len());
        }
        if !text.is_empty() {
            self.text.insert(range.start, text.as_bytes());
        }
        let edit = Edit {
            range: range.clone(),
            new_len: text.len(),
        };
        for (_, layer) in &mut self.layers {
            layer.shift(&edit);
        }
        self.modified = true;
        let v = self.journal.record(edit);
        self.settle();
        v
    }

    /// [`Self::replace`], where `moves` say which of the text replaced is
    /// in `text` again, unchanged, and where ([`Move`]): the layers carry
    /// those parts' runs to their new place — a line moved keeps its
    /// colours — and so does a producer's late answer. A move that is not
    /// inside the edit on both sides is left out, as is one whose text
    /// differs, so a wrong one costs the colours, never a run on the
    /// wrong text.
    pub fn replace_moving(&mut self, range: Range<usize>, text: &str, moves: &[Move]) -> Version {
        self.replace_many_moving(&[(range, text, moves)])
    }

    /// [`Self::replace_many`] with what each replacement moved, as
    /// [`Self::replace_moving`] takes it: a line moved at every cursor
    /// (`<A-j>`), each edit journaled with its moves and the layers
    /// shifted in one pass over the runs the edits reach. Edits that are
    /// not ascending and disjoint go one at a time.
    pub fn replace_many_moving(&mut self, edits: &[(Range<usize>, &str, &[Move])]) -> Version {
        let len = self.len();
        let edits: Vec<(Range<usize>, &str, Vec<Move>)> = edits
            .iter()
            .map(|(r, t, m)| {
                let range = r.start.min(len)..r.end.min(len).max(r.start.min(len));
                let moves = self.valid_moves(&range, t, m);
                (range, *t, moves)
            })
            .collect();
        if edits.iter().all(|(_, _, m)| m.is_empty()) {
            let plain: Vec<(Range<usize>, &str)> =
                edits.iter().map(|(r, t, _)| (r.clone(), *t)).collect();
            return self.replace_many(&plain);
        }
        let disjoint = edits
            .windows(2)
            .all(|w| w[0].0.end <= w[1].0.start && w[0].0.start < w[1].0.start);
        if !disjoint {
            let mut v = self.version();
            for (r, t, m) in edits.iter().rev() {
                v = self.replace_many_moving(&[(r.clone(), t, m)]);
            }
            return v;
        }
        let mut v = self.version();
        for (range, text, moves) in edits.iter().rev() {
            if !range.is_empty() {
                self.text.erase(range.start, range.len());
            }
            if !text.is_empty() {
                self.text.insert(range.start, text.as_bytes());
            }
            v = self.journal.record_moving(
                Edit {
                    range: range.clone(),
                    new_len: text.len(),
                },
                moves.clone(),
            );
        }
        let shifts: Vec<(Edit, Vec<Move>)> = edits
            .into_iter()
            .map(|(range, text, moves)| {
                (
                    Edit {
                        range,
                        new_len: text.len(),
                    },
                    moves,
                )
            })
            .collect();
        for (_, layer) in &mut self.layers {
            layer.shift_many_moving(&shifts);
        }
        self.modified = true;
        self.settle();
        v
    }

    /// The moves of a replacement of `range` by `text` that hold: inside
    /// the edit on both sides, and the same text at both places.
    fn valid_moves(&self, range: &Range<usize>, text: &str, moves: &[Move]) -> Vec<Move> {
        moves
            .iter()
            .filter(|m| {
                let len = m.from.len();
                let at = m.to.wrapping_sub(range.start);
                range.start <= m.from.start
                    && m.from.end <= range.end
                    && m.to >= range.start
                    && at + len <= text.len()
                    && self.text.collect_range(m.from.clone()) == text.as_bytes()[at..at + len]
            })
            .cloned()
            .collect()
    }

    /// Several replacements at once — a multicursor keystroke — given
    /// ascending and disjoint in the text as it is (an insertion may
    /// share a point with the edit before it). Applied to the text from
    /// the last to the first, so each keeps its coordinates, and
    /// journaled in that order; the layers are shifted in one pass over
    /// their runs instead of one pass per edit (a minified bundle has
    /// half a million runs, and forty cursors made forty walks).
    pub fn replace_many(&mut self, edits: &[(Range<usize>, &str)]) -> Version {
        let disjoint = edits
            .windows(2)
            .all(|w| w[0].0.end <= w[1].0.start && w[0].0.start <= w[1].0.start);
        if !disjoint || edits.len() < 2 {
            let mut v = self.version();
            for (r, t) in edits {
                v = self.replace(r.clone(), t);
            }
            return v;
        }
        let mut v = self.version();
        let mut shifts = Vec::with_capacity(edits.len());
        for (range, text) in edits {
            shifts.push(Edit {
                range: range.clone(),
                new_len: text.len(),
            });
        }
        if edits.len() >= BULK_EDITS {
            // One tree for the lot (`text_buffer::Buffer::replace_bulk`):
            // a substitution over a file. The journal has them one by
            // one, back to front, as the splicing path records them.
            let raw: Vec<(Range<usize>, &[u8])> = edits
                .iter()
                .map(|(r, t)| (r.clone(), t.as_bytes()))
                .collect();
            self.text.replace_bulk(&raw);
            for (range, text) in edits.iter().rev() {
                v = self.journal.record(Edit {
                    range: range.clone(),
                    new_len: text.len(),
                });
            }
        } else {
            for (range, text) in edits.iter().rev() {
                if !range.is_empty() {
                    self.text.erase(range.start, range.len());
                }
                if !text.is_empty() {
                    self.text.insert(range.start, text.as_bytes());
                }
                v = self.journal.record(Edit {
                    range: range.clone(),
                    new_len: text.len(),
                });
            }
        }
        for (_, layer) in &mut self.layers {
            layer.shift_many(&shifts);
        }
        self.modified = true;
        self.settle();
        v
    }

    /// Replaces the whole text — a restore, a reload. History is reset:
    /// nothing computed before can be carried across.
    pub fn set_text(&mut self, text: &str) -> Version {
        self.text.set_text(text.as_bytes());
        for (_, layer) in &mut self.layers {
            layer.clear();
        }
        let v = self.journal.version().next();
        self.journal.reset_to(v);
        v
    }

    /// The piece tree at the current version, for an undo entry; put it
    /// back with [`Buffer::restore`].
    pub fn text_root(&self) -> text_buffer::Buffer {
        self.text.clone()
    }

    /// Puts a piece tree back — an undo or redo — as one journaled edit:
    /// the span between the two texts' common prefix and suffix. Every
    /// run outside it is carried across, so the colours stay where the
    /// change was not (clearing the layers left the whole buffer plain
    /// until the highlighter answered), and a producer's answer to the
    /// version before is transformed rather than stale. The buffer is
    /// modified unless this is the text that was saved.
    pub fn restore(&mut self, root: text_buffer::Buffer) -> Version {
        let edit = diff_trees(&self.text, &root);
        self.modified = !root.same_text(&self.saved);
        self.install_root(root, edit)
    }

    /// Install the disk's verified replacement and its precomputed journal edit.
    pub fn restore_disk_text(&mut self, root: text_buffer::Buffer, edit: Edit) -> Version {
        let version = self.install_root(root, edit);
        self.mark_saved();
        version
    }

    fn install_root(&mut self, root: text_buffer::Buffer, edit: Edit) -> Version {
        self.text = root;
        for (_, layer) in &mut self.layers {
            layer.shift(&edit);
        }
        let v = self.journal.record(edit);
        self.settle();
        v
    }

    // ------------------------------------------------------------ layers

    /// Applies a producer's update: the span and every run are carried
    /// from `update.version` to now — a run over an edit since stretched
    /// or cut as the layer's own are (`Journal::carry_range`), so a late
    /// answer leaves no hole where the next one will paint — and the
    /// span's old runs are replaced.
    pub fn apply(&mut self, update: Update) -> Result<(), Stale> {
        let mut fresh = update.runs;
        fresh.sort_by_key(|r| r.range.start);
        // Across a line moved since it was asked for, the answer's runs
        // for the moved text go with it, as the layer's own did. Its span
        // grows over the whole edit, as a scope does, and so over text a
        // move brought in from outside it, which the answer never read:
        // there the layer keeps its own runs, carried with that text.
        let Some(edits) = self.journal.moved_since(update.version)? else {
            let span = self.journal.clamp_range(update.span, update.version)?;
            let edits: Vec<Edit> = self.journal.edits_since(update.version)?.cloned().collect();
            carry_runs(&mut fresh, &edits);
            self.layer_mut(update.layer).splice(&span, fresh);
            return Ok(());
        };
        let mut span = update.span;
        let mut kept: Vec<Run> = Vec::new();
        for (e, moves) in edits {
            kept = carry_moving(kept, e, moves);
            fresh = carry_moving(fresh, e, moves);
            let start = e.transform_offset(span.start, Bias::Left);
            let end = e.transform_offset(span.end, Bias::Right);
            let grown = start..end.max(start);
            // Only an edit the span grows over brings text into it: one
            // elsewhere moves what the answer never covered, and stays
            // the layer's.
            let over = e.new_len > 0
                && grown.start <= e.range.start
                && e.range.start + e.new_len <= grown.end;
            for m in moves.iter().filter(|_| over) {
                let outside = [
                    m.from.start..m.from.end.min(span.start),
                    m.from.start.max(span.end)..m.from.end,
                ];
                for part in outside.into_iter().filter(|p| p.start < p.end) {
                    let at = m.to + (part.start - m.from.start);
                    kept.push(Run {
                        range: at..at + part.len(),
                        style: 0,
                        tag: 0,
                    });
                }
            }
            span = grown;
        }
        for k in kept {
            fresh.extend(
                self.runs(update.layer, k.range.clone())
                    .into_iter()
                    .filter_map(|r| {
                        let range = r.range.start.max(k.range.start)..r.range.end.min(k.range.end);
                        (range.start < range.end).then_some(Run { range, ..r })
                    }),
            );
        }
        // `splice` takes runs inside its span: whatever an answer had
        // outside it is cut there, never spliced over the layer's own.
        fresh.retain_mut(|r| {
            r.range = r.range.start.max(span.start)..r.range.end.min(span.end);
            r.range.start < r.range.end
        });
        fresh.sort_by_key(|r| r.range.start);
        self.layer_mut(update.layer).splice(&span, fresh);
        Ok(())
    }

    /// Replaces a layer wholesale at the current version — for layers the
    /// editor writes directly (search hits), where there is no version to
    /// check.
    pub fn set_layer(&mut self, name: &'static str, runs: Vec<Run>) {
        self.layer_mut(name).set(runs);
    }

    pub fn clear_layer(&mut self, name: &'static str) {
        if let Some((_, l)) = self.layers.iter_mut().find(|(n, _)| *n == name) {
            l.clear();
            l.changes += 1;
        }
    }

    /// How many times layer `name`'s runs were replaced or cleared — an
    /// edit carries them along and changes the version instead. What is
    /// worked out from a layer and kept across frames is stale when this
    /// or the version moved on.
    pub fn layer_changes(&self, name: &str) -> u64 {
        self.layers
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(0, |(_, l)| l.changes)
    }

    /// The runs of `name` overlapping `range`, in order — a line's few,
    /// gathered from the chunk or two they sit in.
    pub fn runs(&self, name: &str, range: Range<usize>) -> Vec<Run> {
        let mut runs = Vec::new();
        self.visit_runs(name, range, |r| runs.push(r));
        runs
    }

    /// Visit overlapping runs in the same order as [`Self::runs`], without
    /// allocating an intermediate list. Ranges are absolute and unclipped.
    pub fn visit_runs(&self, name: &str, range: Range<usize>, emit: impl FnMut(Run)) {
        if let Some((_, layer)) = self.layers.iter().find(|(n, _)| *n == name) {
            layer.visit(&range, emit);
        }
    }

    /// Each layer's name, its runs and the chunks they sit in — a devtools
    /// reading.
    pub fn layer_stats(&self) -> Vec<(&'static str, usize, usize)> {
        self.layers
            .iter()
            .map(|(n, l)| {
                (
                    *n,
                    l.chunks.iter().map(|c| c.runs.len()).sum(),
                    l.chunks.len(),
                )
            })
            .collect()
    }

    /// The piece tree's pieces — a devtools reading.
    pub fn piece_count(&self) -> usize {
        self.text.piece_count()
    }

    pub fn layer_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.layers.iter().map(|(n, _)| *n)
    }

    /// Layer `name` for its runs to be replaced, counted as a change.
    fn layer_mut(&mut self, name: &'static str) -> &mut Layer {
        let i = match self.layers.iter().position(|(n, _)| *n == name) {
            Some(i) => i,
            None => {
                self.layers.push((name, Layer::default()));
                self.layers.len() - 1
            }
        };
        let layer = &mut self.layers[i].1;
        layer.changes += 1;
        layer
    }
}

/// Two texts' one difference as lines: the lines of `old` the change
/// touched and what they are in `new` — for a diff view of an undo
/// state against its parent, or a buffer against its file. One edit is
/// one span ([`diff_trees`]), so one hunk; a long one is clipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// The first line of the hunk, from 1, in `old`.
    pub line: usize,
    /// The lines carried: the first [`Hunk::MAX_LINES`] of each side.
    pub old: Vec<String>,
    pub new: Vec<String>,
    /// How many lines each side's span crosses, carried or not: a
    /// side is clipped when its total is past what it carries.
    pub old_total: usize,
    pub new_total: usize,
}

impl Hunk {
    /// How many lines a side of a hunk carries at most.
    pub const MAX_LINES: usize = 200;

    /// Whether either side has lines past the ones carried.
    pub fn clipped(&self) -> bool {
        self.old.len() < self.old_total || self.new.len() < self.new_total
    }

    /// The hunk between two texts. A side's lines are the ones its
    /// span crosses. A span that ends in a line takes the whole line,
    /// on both sides — the rest of it is text they share — so a join
    /// shows the two lines it took and the one it made. Spans that both
    /// end at a line start are whole lines: `dd` takes lines out and
    /// puts none in.
    pub fn between(old: &text_buffer::Buffer, new: &text_buffer::Buffer) -> Self {
        let edit = diff_trees(old, new);
        let start = edit.range.start;
        let line = old.line_of_offset(start);
        let new_end = start + edit.new_len;
        let at_line_start =
            |t: &text_buffer::Buffer, off: usize| off == 0 || t.byte_at(off - 1) == Some(b'\n');
        let mid = !at_line_start(old, edit.range.end) || !at_line_start(new, new_end);
        // A side's lines, and how many there are: the count is one
        // line lookup, whatever the span's size.
        let lines = |text: &text_buffer::Buffer, end: usize| -> (Vec<String>, usize) {
            if end == start && !mid {
                return (Vec::new(), 0);
            }
            let last = text.line_of_offset(if mid { end } else { end - 1 });
            let mut out = Vec::new();
            for ln in line..=last.min(line + Hunk::MAX_LINES - 1) {
                let Some(r) = text.get_line_range(ln) else {
                    break;
                };
                let mut bytes = text.collect_range(r);
                if bytes.last() == Some(&b'\n') {
                    bytes.pop();
                }
                out.push(String::from_utf8_lossy(&bytes).into_owned());
            }
            (out, last - line + 1)
        };
        let (old_lines, old_total) = lines(old, edit.range.end);
        let (new_lines, new_total) = lines(new, new_end);
        Self {
            line: line + 1,
            old: old_lines,
            new: new_lines,
            old_total,
            new_total,
        }
    }
}

/// [`diff_edit`] over two piece trees, without collecting either: the
/// pieces they share are skipped by identity (an undo's snapshot and the
/// text it came from share all but the edited ones), and the boundary
/// backs off to a char the way the byte form's does.
pub fn diff_trees(old: &text_buffer::Buffer, new: &text_buffer::Buffer) -> Edit {
    let is_boundary = |b: Option<u8>| b.is_none_or(|b| (b & 0xC0) != 0x80);
    let mut prefix = old.common_prefix(new);
    while prefix > 0 && !is_boundary(old.byte_at(prefix)) {
        prefix -= 1;
    }
    let mut suffix = old.common_suffix(new, prefix);
    while suffix > 0 && !is_boundary(old.byte_at(old.len() - suffix)) {
        suffix -= 1;
    }
    slide_to_line(
        Edit {
            range: prefix..old.len() - suffix,
            new_len: new.len() - prefix - suffix,
        },
        |i| old.byte_at(i),
        |i| new.byte_at(i),
    )
}

/// How far back an edit is slid looking for a line start.
const SLIDE_MAX: usize = 4096;

/// Slides an edit back onto whole lines when the text allows. The span
/// between a common prefix and suffix is one of several when the text
/// repeats: `300dd` at line 2 of `line 1`, `line 2`, … reads as
/// `2⏎line 3⏎…line ` cut out after `line 1⏎line `, where a reader sees
/// `line 2⏎…line 301⏎` cut out after `line 1⏎`. A one-byte slide is
/// sound when the byte leaving the old span's end is the byte the new
/// text has at the same place — it becomes shared suffix and the byte
/// before becomes span, on both sides alike — and the first slide
/// whose span starts on a line and ends on one, on both sides, is
/// taken; none within [`SLIDE_MAX`], and the edit stays.
fn slide_to_line(
    edit: Edit,
    old: impl Fn(usize) -> Option<u8>,
    new: impl Fn(usize) -> Option<u8>,
) -> Edit {
    // A line's edge: the text's start or end, or after a newline.
    let edge = |t: &dyn Fn(usize) -> Option<u8>, p: usize| {
        p == 0 || t(p).is_none() || t(p - 1) == Some(b'\n')
    };
    let (mut start, mut end, n) = (edit.range.start, edit.range.end, edit.new_len);
    let whole =
        |start: usize, end: usize| edge(&old, start) && edge(&old, end) && edge(&new, start + n);
    if whole(start, end) || (start == end && n == 0) {
        return edit;
    }
    for _ in 0..SLIDE_MAX {
        if start == 0 || old(end - 1) != new(start + n - 1) {
            return edit;
        }
        start -= 1;
        end -= 1;
        if whole(start, end) {
            return Edit {
                range: start..end,
                new_len: n,
            };
        }
    }
    edit
}

/// The one edit that turns `old` into `new`: what lies between their
/// common prefix and common suffix, both backed off to a char boundary
/// so a run's offsets never land inside one. What `restore` journals,
/// and what the ts system hands tree-sitter as the edit since the text
/// it last parsed.
pub fn diff_edit(old: &[u8], new: &[u8]) -> Edit {
    let is_boundary = |b: u8| (b & 0xC0) != 0x80;
    let mut prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    while prefix > 0 && !old.get(prefix).is_none_or(|b| is_boundary(*b)) {
        prefix -= 1;
    }
    let room = old.len().min(new.len()) - prefix;
    let mut suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(room);
    while suffix > 0 && !is_boundary(old[old.len() - suffix]) {
        suffix -= 1;
    }
    slide_to_line(
        Edit {
            range: prefix..old.len() - suffix,
            new_len: new.len() - prefix - suffix,
        },
        |i| old.get(i).copied(),
        |i| new.get(i).copied(),
    )
}

/// Shifts sorted runs across one edit: runs before it stay, runs after it
/// move by the length delta, and a run the edit landed inside is carried
/// over it — stretched over an insertion, shrunk around a removal, cut
/// to its part outside an edit over one of its edges, and gone once an
/// edit swallowed it. The token's colour stays over what was typed until
/// the producer answers, so typing inside a string does not blank it
/// (the highlighter's answer covers the edit, not the token around it).
/// Text inserted at either edge is not the run's (`Bias`).
fn shift_runs(runs: &mut Vec<Run>, edit: &Edit) {
    // Ends are in order only when no run nests in another.
    let first = if nests(runs) {
        0
    } else {
        runs.partition_point(|r| r.range.end <= edit.range.start)
    };
    let mut i = first;
    let mut write = first;
    while i < runs.len() {
        let r = runs[i].clone();
        i += 1;
        let range = edit.transform_offset(r.range.start, Bias::Right)
            ..edit.transform_offset(r.range.end, Bias::Left);
        if range.end > range.start {
            runs[write] = Run { range, ..r };
            write += 1;
        }
    }
    runs.truncate(write);
}

/// [`shift_runs`] for several edits at once, ascending and disjoint in
/// one coordinate space: one walk over the runs, the delta of the edits
/// passed accumulating, a run carried over the edits inside it. The same
/// answer the edits applied one at a time give, in `O(runs + edits)`.
/// `ei` and `delta` are the edits consumed so far and their delta,
/// carried across the chunks of a layer.
fn shift_runs_many_from(runs: &mut Vec<Run>, edits: &[Edit], ei: &mut usize, delta: &mut isize) {
    let d = |e: &Edit| e.new_len as isize - e.removed() as isize;
    let mut write = 0;
    for i in 0..runs.len() {
        let r = runs[i].range.clone();
        // Edits wholly before the run (an insertion at its start among
        // them: the run starts after the new text) shift it.
        while *ei < edits.len() && edits[*ei].range.end <= r.start {
            *delta += d(&edits[*ei]);
            *ei += 1;
        }
        // The start: after the new text of an edit over it (`Bias::Right`).
        let mut start = (r.start as isize + *delta) as usize;
        if let Some(e) = edits.get(*ei)
            && e.range.start <= r.start
            && r.start < e.range.end
        {
            start = (e.range.start as isize + *delta) as usize + e.new_len;
        }
        // Edits ending inside the run move its end by their delta; an
        // insertion at its end is not inside (`Bias::Left`). One reaching
        // past the end cuts the run there, and stays for the next run.
        let mut inside = 0isize;
        let mut j = *ei;
        while j < edits.len() && edits[j].range.end <= r.end && edits[j].range.start < r.end {
            inside += d(&edits[j]);
            j += 1;
        }
        let end = match edits.get(j) {
            Some(e) if e.range.start < r.end => (e.range.start as isize + *delta + inside) as usize,
            _ => (r.end as isize + *delta + inside) as usize,
        };
        *ei = j;
        *delta += inside;
        if end > start {
            runs.swap(write, i);
            runs[write].range = start..end;
            write += 1;
        }
    }
    runs.truncate(write);
}

/// Whether a run of sorted `runs` overlaps another — then one does the
/// next, and the ends are out of order.
fn nests(runs: &[Run]) -> bool {
    runs.windows(2).any(|w| w[0].range.end > w[1].range.start)
}

/// [`shift_runs_many_from`] for runs that may nest: each carried on its
/// own over the edits it reaches, the last first, each in the text as it
/// was, and moved by the delta of those before it.
fn carry_each(runs: &mut Vec<Run>, edits: &[Edit]) {
    let mut before = Vec::with_capacity(edits.len() + 1);
    before.push(0isize);
    for e in edits {
        before.push(before[before.len() - 1] + e.new_len as isize - e.removed() as isize);
    }
    for r in runs.iter_mut() {
        let lo = edits.partition_point(|e| e.range.end <= r.range.start);
        let hi = edits.partition_point(|e| e.range.start < r.range.end);
        let (mut start, mut end) = (r.range.start, r.range.end);
        for e in edits[lo..hi.max(lo)].iter().rev() {
            start = e.transform_offset(start, Bias::Right);
            end = e.transform_offset(end, Bias::Left);
        }
        let at = |o: usize| (o as isize + before[lo]) as usize;
        r.range = at(start)..at(end.max(start));
    }
    runs.retain(|r| !r.range.is_empty());
    runs.sort_by_key(|r| r.range.start);
}

/// `runs` carried over one edit that moved text, sorted: a run's part
/// inside a [`Move`]'s `from` goes where that text went, and the rest is
/// carried as any run is — stretched over the edit, cut by it, dropped
/// when it swallowed the run. A run around the whole edit (a string the
/// moved lines are inside) covers the new text whole, and its parts are
/// not moved again inside it.
fn carry_moving(runs: Vec<Run>, edit: &Edit, moves: &[Move]) -> Vec<Run> {
    let mut out = Vec::with_capacity(runs.len());
    for r in runs {
        let start = edit.transform_offset(r.range.start, Bias::Right);
        let end = edit.transform_offset(r.range.end, Bias::Left);
        // Around it when its own carry covers the new text whole: a run
        // starting with the edit is cut at its start, and is moved.
        let around = r.range.start < edit.range.start && r.range.end >= edit.range.end;
        if !around {
            for m in moves {
                let a = r.range.start.max(m.from.start);
                let b = r.range.end.min(m.from.end);
                if a < b {
                    out.push(Run {
                        range: m.to + (a - m.from.start)..m.to + (b - m.from.start),
                        ..r.clone()
                    });
                }
            }
        }
        if end > start {
            out.push(Run {
                range: start..end,
                ..r
            });
        }
    }
    out.sort_by_key(|r| r.range.start);
    out
}

/// [`carry_moving`] over several ascending, disjoint edits of one text
/// (a `replace_many_moving`): a run no edit reaches moves by the delta of
/// the edits before it; one an edit reaches is carried over those it
/// reaches, the last first, each in the text as it was.
fn carry_moving_many(runs: Vec<Run>, edits: &[(Edit, Vec<Move>)]) -> Vec<Run> {
    let mut before = Vec::with_capacity(edits.len() + 1);
    before.push(0isize);
    for (e, _) in edits {
        before.push(before[before.len() - 1] + e.new_len as isize - e.removed() as isize);
    }
    let shift = |o: usize, d: isize| (o as isize + d) as usize;
    let mut out = Vec::with_capacity(runs.len());
    for r in runs {
        let lo = edits.partition_point(|(e, _)| e.range.end <= r.range.start);
        let hi = edits.partition_point(|(e, _)| e.range.start < r.range.end);
        if lo >= hi {
            out.push(Run {
                range: shift(r.range.start, before[lo])..shift(r.range.end, before[lo]),
                ..r
            });
            continue;
        }
        let mut pieces = vec![r];
        for (e, moves) in edits[lo..hi].iter().rev() {
            pieces = carry_moving(pieces, e, moves);
        }
        out.extend(pieces.into_iter().map(|p| Run {
            range: shift(p.range.start, before[lo])..shift(p.range.end, before[lo]),
            ..p
        }));
    }
    out.sort_by_key(|r| r.range.start);
    out
}

/// A late answer's `runs` (sorted) carried across the edits made since
/// it was asked for, as [`Journal::carry_range`] carries each, and those
/// an edit swallowed dropped. Edits that descend, disjoint — one
/// `replace_many`, journaled back to front, every one in the same text —
/// are one walk over the runs ([`shift_runs_many_from`]): a format of a
/// minified bundle is a hundred thousand edits, and a whole answer to
/// the text before it carried half a million runs across each in turn.
/// Runs that overlap (a diagnostic inside another) go one by one.
fn carry_runs(runs: &mut Vec<Run>, edits: &[Edit]) {
    if nests(runs) {
        for r in runs.iter_mut() {
            for e in edits {
                let start = e.transform_offset(r.range.start, Bias::Right);
                let end = e.transform_offset(r.range.end, Bias::Left);
                r.range = start..end.max(start);
            }
        }
        runs.retain(|r| !r.range.is_empty());
        return;
    }
    runs.retain(|r| !r.range.is_empty());
    let mut i = 0;
    while i < edits.len() {
        let mut j = i + 1;
        while j < edits.len() && edits[j].range.end <= edits[j - 1].range.start {
            j += 1;
        }
        let ascending: Vec<Edit> = edits[i..j].iter().rev().cloned().collect();
        shift_runs_many_from(runs, &ascending, &mut 0, &mut 0);
        i = j;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_column_counts_follow_edits_and_utf8_boundaries() {
        let source = format!("{}λ{}", "x".repeat(4095), "界".repeat(3000));
        let mut b = Buffer::new("line", &source);
        assert_eq!(b.char_count(0..b.len()), source.chars().count());
        assert_eq!(b.char_count(0..4097), 4096);
        b.replace(0..3, "界");
        assert_eq!(b.char_count(0..b.len()), source.chars().count() - 2);
    }

    #[test]
    fn slices_preserve_lossy_decoding_at_split_characters() {
        let text = "ab界λ";
        let buf = Buffer::new("line", text);
        let snap = buf.snapshot();
        for a in 0..=text.len() {
            for b in a..=text.len() {
                let want = String::from_utf8_lossy(&text.as_bytes()[a..b]);
                assert_eq!(buf.slice(a..b), want);
                assert_eq!(buf.slice_cow(a..b), want);
                assert_eq!(snap.slice(a..b), want);
            }
        }
    }

    #[test]
    fn a_slice_spanning_an_edit_joins_the_pieces() {
        let mut buf = Buffer::new("line", "ab");
        assert!(matches!(
            buf.slice_cow(0..2),
            std::borrow::Cow::Borrowed("ab")
        ));
        buf.replace(1..1, "界");
        assert_eq!(buf.slice_cow(0..buf.len()), "a界b");
    }

    #[test]
    fn changed_lines_include_both_sides_of_splits_and_joins() {
        let mut buf = Buffer::new("line", "a\r\nbb\ncc\ndd");
        let v = buf.version();
        assert_eq!(buf.changed_lines_since(v), Ok(None));
        buf.replace(5..6, "");
        buf.replace(4..4, "界\n");
        let lines = buf.changed_lines_since(v).unwrap().unwrap();
        assert_eq!(lines.start..lines.old_end, 3..9);
        assert_eq!(buf.slice(lines.start..lines.new_end), "b界\nbcc\n");
        let v = buf.version();
        buf.replace(buf.len()..buf.len(), "\n");
        let lines = buf.changed_lines_since(v).unwrap().unwrap();
        assert_eq!(buf.slice(lines.start..lines.new_end), "dd\n");
        buf.set_text("reloaded");
        assert!(buf.changed_lines_since(v).is_err());
    }

    #[test]
    fn lines_and_ranges() {
        let b = Buffer::new("t", "ab\ncd\n");
        assert_eq!(b.line_count(), 3);
        assert_eq!(b.line_range(0), 0..2);
        assert_eq!(b.line_range(1), 3..5);
        assert_eq!(b.line_range(2), 6..6);
        assert_eq!(b.line_of(4), 1);
        assert_eq!(b.line_text(1), "cd");
        let b = Buffer::new("t", "");
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line_range(0), 0..0);
    }

    #[test]
    fn restore_is_one_edit_and_keeps_the_runs_around_it() {
        let mut b = Buffer::new("t", "fn main() { let x = 1; }");
        let before = b.text_root();
        let v0 = b.version();
        b.set_layer(
            "syntax",
            vec![
                Run {
                    range: 0..2,
                    style: 1,
                    tag: 0,
                },
                Run {
                    range: 12..17,
                    style: 2,
                    tag: 0,
                },
                Run {
                    range: 20..21,
                    style: 3,
                    tag: 0,
                },
            ],
        );
        // Type over the middle, then undo it: the runs before stay, the
        // one the edit landed in follows the text, the ones after come
        // back.
        b.replace(16..17, "value");
        assert_eq!(b.runs("syntax", 16..17)[0].range, 12..21);
        let v1 = b.restore(before);
        assert_eq!(b.text(), "fn main() { let x = 1; }");
        assert!(v1 > v0);
        let runs: Vec<Range<usize>> = b
            .runs("syntax", 0..b.len())
            .iter()
            .map(|r| r.range.clone())
            .collect();
        assert_eq!(runs, [0..2, 12..17, 20..21]);
        // The journal ran through it: an update from before both edits
        // still lands.
        assert_eq!(b.journal().transform_range(20..21, v0), Ok(20..21));
    }

    #[test]
    fn typing_reuses_the_layer_and_its_touched_chunk() {
        let mut layer = Layer::default();
        layer.set(
            (0..2 * CHUNK_RUNS)
                .map(|i| Run {
                    range: 4 * i..4 * i + 3,
                    style: 1,
                    tag: 0,
                })
                .collect(),
        );
        let chunks = layer.chunks.as_ptr();
        let runs = layer.chunks[0].runs.as_ptr();
        layer.shift(&Edit {
            range: 1..1,
            new_len: 1,
        });
        assert_eq!(layer.chunks.as_ptr(), chunks);
        assert_eq!(layer.chunks[0].runs.as_ptr(), runs);
        assert_eq!(layer.chunks[0].end(), CHUNK_RUNS * 4);
        assert_eq!(layer.chunks[1].start(), CHUNK_RUNS * 4 + 1);
    }

    /// `replace_many` answers as the edits applied one at a time do —
    /// the text, the journal's transform, the runs' shift and drops.
    /// The chunked layer answers as a flat list of runs would: over many
    /// chunks and edits of every kind — single, several at once, and a
    /// producer's update over a span — the runs come out the same,
    /// checked against the per-run walks applied to one flat vector,
    /// which is what the layer was before it was chunked.
    #[test]
    fn chunked_layers_match_a_flat_walk() {
        // A deterministic generator: no rand in the tree.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: usize| -> usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        // 3000 runs of 1..=4 bytes with gaps: six chunks.
        let mut flat: Vec<Run> = Vec::new();
        let mut at = 0;
        for i in 0..3000 {
            let len = 1 + next(4);
            flat.push(Run {
                range: at..at + len,
                style: (i % 7) as u32,
                tag: 0,
            });
            at += len + next(3);
        }
        let text_len = at + 10;
        let mut layer = Layer::default();
        layer.set(flat.clone());
        assert!(layer.chunks.len() >= 5, "{} chunks", layer.chunks.len());
        assert_eq!(layer.all(), flat);
        for round in 0..400 {
            match round % 3 {
                0 => {
                    let start = next(text_len);
                    let removed = next(4);
                    let edit = Edit {
                        range: start..(start + removed).min(text_len),
                        new_len: next(5),
                    };
                    shift_runs(&mut flat, &edit);
                    layer.shift(&edit);
                }
                1 => {
                    // Up to five ascending, disjoint edits.
                    let mut edits = Vec::new();
                    let mut pos = 0;
                    for _ in 0..1 + next(5) {
                        let start = pos + next(text_len / 4);
                        if start >= text_len {
                            break;
                        }
                        let removed = next(3);
                        let end = (start + removed).min(text_len);
                        edits.push(Edit {
                            range: start..end,
                            new_len: next(4),
                        });
                        pos = end + 1;
                    }
                    let (mut ei, mut delta) = (0, 0);
                    shift_runs_many_from(&mut flat, &edits, &mut ei, &mut delta);
                    layer.shift_many(&edits);
                }
                _ => {
                    let start = next(text_len);
                    let span = start..(start + next(600)).min(text_len);
                    let mut fresh = Vec::new();
                    let mut p = span.start;
                    while p < span.end {
                        let len = 1 + next(5);
                        fresh.push(Run {
                            range: p..(p + len).min(span.end),
                            style: 9,
                            tag: 0,
                        });
                        p += len + next(2);
                    }
                    // The flat form of `splice`, as `apply` walked it.
                    let mut kept = Vec::new();
                    for r in flat.drain(..) {
                        if r.range.end <= span.start || r.range.start >= span.end {
                            kept.push(r);
                            continue;
                        }
                        if r.range.start < span.start {
                            kept.push(Run {
                                range: r.range.start..span.start,
                                ..r.clone()
                            });
                        }
                        if r.range.end > span.end {
                            kept.push(Run {
                                range: span.end..r.range.end,
                                ..r
                            });
                        }
                    }
                    kept.extend(fresh.iter().cloned());
                    kept.sort_by_key(|r| r.range.start);
                    flat = kept;
                    layer.splice(&span, fresh);
                }
            }
            assert_eq!(layer.all(), flat, "round {round}");
            for c in &layer.chunks {
                assert!(!c.runs.is_empty());
            }
            // A window's query is the flat slice of it.
            let qs = next(text_len);
            let q = qs..(qs + 300).min(text_len);
            let want: Vec<Run> = flat
                .iter()
                .filter(|r| r.range.start < q.end && r.range.end > q.start)
                .cloned()
                .collect();
            assert_eq!(layer.query(&q), want, "query {q:?} in round {round}");
        }
    }

    /// A diagnostic over a whole call with shorter ones inside it, as a
    /// TypeScript `await` over an object literal: every row under the
    /// long one finds it, though the runs after it end before it does.
    #[test]
    fn a_run_over_others_is_found_on_every_row_of_it() {
        let mut layer = Layer::default();
        let run = |range: Range<usize>, style| Run {
            range,
            style,
            tag: 0,
        };
        layer.set(vec![
            run(0..5, 1),
            run(3..100, 4),
            run(50..55, 1),
            run(60..62, 2),
        ]);
        for row in [10..20, 56..58, 70..80, 98..99] {
            let found = layer.query(&row);
            assert!(
                found.iter().any(|r| r.range == (3..100)),
                "{row:?}: {found:?}"
            );
        }
        // An edit past the inner runs, inside the long one, stretches it.
        layer.shift(&Edit {
            range: 80..80,
            new_len: 10,
        });
        assert_eq!(layer.query(&(105..106)).len(), 1);
        assert_eq!(layer.query(&(105..106))[0].range, 3..110);
    }

    /// The chunked layer over runs that nest — long ones over many short
    /// ones, across chunks — answers as each run carried on its own does.
    #[test]
    fn nested_layers_match_a_per_run_walk() {
        let mut seed = 0xD1B5_4A32_D192_ED03u64;
        let mut next = |n: usize| -> usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        // 1500 short runs, one in fifty a long one over a few hundred
        // bytes: three chunks, and runs that reach out of their own.
        let mut flat: Vec<Run> = Vec::new();
        let mut at = 0;
        for i in 0..1500 {
            let len = if i % 50 == 7 {
                100 + next(600)
            } else {
                1 + next(4)
            };
            flat.push(Run {
                range: at..at + len,
                style: (i % 5) as u32,
                tag: i as u32,
            });
            at += 1 + next(4);
        }
        let text_len = flat.iter().map(|r| r.range.end).max().unwrap() + 10;
        let sorted = |mut v: Vec<Run>| {
            v.sort_by_key(|r| (r.range.start, r.range.end, r.tag));
            v
        };
        let mut layer = Layer::default();
        layer.set(flat.clone());
        assert!(layer.chunks.len() >= 3 && layer.nested);
        let carry = |flat: &mut Vec<Run>, edits: &[Edit]| {
            for r in flat.iter_mut() {
                let (mut s, mut e) = (r.range.start, r.range.end);
                for ed in edits.iter().rev() {
                    s = ed.transform_offset(s, Bias::Right);
                    e = ed.transform_offset(e, Bias::Left);
                }
                r.range = s..e.max(s);
            }
            flat.retain(|r| !r.range.is_empty());
        };
        for round in 0..300 {
            match round % 3 {
                0 => {
                    let start = next(text_len);
                    let edit = Edit {
                        range: start..(start + next(4)).min(text_len),
                        new_len: next(5),
                    };
                    carry(&mut flat, std::slice::from_ref(&edit));
                    layer.shift(&edit);
                }
                1 => {
                    let mut edits = Vec::new();
                    let mut pos = 0;
                    for _ in 0..1 + next(5) {
                        let start = pos + next(text_len / 4);
                        if start >= text_len {
                            break;
                        }
                        let end = (start + next(3)).min(text_len);
                        edits.push(Edit {
                            range: start..end,
                            new_len: next(4),
                        });
                        pos = end + 1;
                    }
                    carry(&mut flat, &edits);
                    layer.shift_many(&edits);
                }
                _ => {
                    // A producer's answer over a span, a long run in it.
                    let start = next(text_len);
                    let span = start..(start + next(400)).min(text_len);
                    let mut fresh = Vec::new();
                    let mut p = span.start;
                    while p < span.end {
                        let len = if next(20) == 0 { 50 } else { 1 + next(5) };
                        fresh.push(Run {
                            range: p..(p + len).min(span.end),
                            style: 9,
                            tag: 9999,
                        });
                        p += 1 + next(4);
                    }
                    let mut kept = Vec::new();
                    for r in flat.drain(..) {
                        if r.range.end <= span.start || r.range.start >= span.end {
                            kept.push(r);
                            continue;
                        }
                        if r.range.start < span.start {
                            kept.push(Run {
                                range: r.range.start..span.start,
                                ..r.clone()
                            });
                        }
                        if r.range.end > span.end {
                            kept.push(Run {
                                range: span.end..r.range.end,
                                ..r
                            });
                        }
                    }
                    kept.extend(fresh.iter().cloned());
                    flat = kept;
                    layer.splice(&span, fresh);
                }
            }
            assert_eq!(sorted(layer.all()), sorted(flat.clone()), "round {round}");
            for c in &layer.chunks {
                assert!(!c.runs.is_empty());
            }
            let qs = next(text_len);
            let q = qs..(qs + 1 + next(40)).min(text_len);
            let want: Vec<Run> = flat
                .iter()
                .filter(|r| r.range.start < q.end && r.range.end > q.start)
                .cloned()
                .collect();
            assert_eq!(
                sorted(layer.query(&q)),
                sorted(want),
                "query {q:?} in round {round}"
            );
        }
    }

    /// `diff_trees` answers what `diff_edit` does over the collected
    /// bytes — on trees that share most pieces (an undo's), on ones that
    /// share none (a reload's), with multi-byte chars at the edges — and
    /// so `restore` journals the same edit it did before it stopped
    /// collecting the two texts.
    #[test]
    fn diff_trees_matches_diff_edit() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |n: usize| -> usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let pieces = ["ab", "cé", "ф", "\n", "日本", "x"];
        let mut text = String::new();
        for _ in 0..6000 {
            text.push_str(pieces[next(pieces.len())]);
        }
        let mut b = Buffer::new("t", &text);
        for round in 0..300 {
            let snapshot = b.text_root();
            let before = snapshot.collect();
            // One to four edits at arbitrary bytes (the diff is over
            // bytes; a split char is a case, not a fault), then the diff
            // of the two trees against the diff of the two byte strings.
            for _ in 0..1 + next(4) {
                let len = b.len();
                let at = next(len + 1);
                let end = (at + next(6)).min(len);
                let ins = pieces[next(pieces.len())];
                b.replace(at..end, if next(3) == 0 { "" } else { ins });
            }
            let after = b.text_root().collect();
            let want = diff_edit(&after, &before);
            let got = diff_trees(&b.text_root(), &snapshot);
            assert_eq!(got, want, "round {round}");
            // And the whole-text case: nothing shared.
            let other = text_buffer::Buffer::with_text(&before);
            assert_eq!(
                diff_trees(&b.text_root(), &other),
                want,
                "round {round}, unshared"
            );
            if round % 7 == 0 {
                b.restore(snapshot);
                assert_eq!(b.text_root().collect(), before);
            }
        }
    }

    /// A line taken out of, or put into, repeating text is the whole
    /// line, not the span the prefix and suffix left between them; a
    /// span that starts on a line already, or cannot slide, stays.
    #[test]
    fn a_diff_slides_to_the_line_start() {
        let old = b"line 1\nline 2\nline 3\n";
        let new = b"line 1\nline 3\n";
        assert_eq!(
            diff_edit(old, new),
            Edit {
                range: 7..14,
                new_len: 0
            }
        );
        assert_eq!(
            diff_edit(new, old),
            Edit {
                range: 7..7,
                new_len: 7
            }
        );
        let (o, n) = (
            text_buffer::Buffer::with_text(old),
            text_buffer::Buffer::with_text(new),
        );
        assert_eq!(diff_trees(&o, &n), diff_edit(old, new));
        assert_eq!(diff_trees(&n, &o), diff_edit(new, old));
        // Mid-line, nothing repeating: as it was.
        assert_eq!(
            diff_edit(b"abc\ndef", b"abc\ndXf"),
            Edit {
                range: 5..6,
                new_len: 1
            }
        );
        // A run of one byte with no line start behind it: as it was.
        assert_eq!(
            diff_edit(b"xaaa", b"xaa"),
            Edit {
                range: 3..4,
                new_len: 0
            }
        );
    }

    /// Past twice the natural piece count the next edit compacts: the
    /// text and its lines are what they were, an undo's snapshot still
    /// restores, and the count is back near natural.
    #[test]
    fn edits_past_the_mark_compact_the_tree() {
        let mut b = Buffer::new("t", &"abcdefghij\n".repeat(200));
        let snapshot = b.text_root();
        let v0 = b.version();
        for k in 0..9000 {
            let at = (k * 31) % b.len();
            b.replace(at..at, "x");
        }
        let text = b.text();
        let lines = b.line_count();
        assert!(
            b.piece_count() < 9000,
            "{} pieces: the tree was compacted along the way",
            b.piece_count()
        );
        assert_eq!(b.text(), text);
        assert_eq!(b.line_count(), lines);
        assert!(b.version() > v0);
        b.restore(snapshot);
        assert_eq!(b.text(), "abcdefghij\n".repeat(200));
    }

    #[test]
    fn replace_many_matches_one_at_a_time() {
        let text = "aaaa bbbb cccc dddd eeee ffff";
        let runs = || {
            (0..6)
                .map(|i| Run {
                    range: i * 5..i * 5 + 4,
                    style: 1 + i as u32,
                    tag: 0,
                })
                .collect::<Vec<_>>()
        };
        // Past `BULK_EDITS`, so the rebuild path is what is compared.
        let bulk: Vec<(Range<usize>, &str)> = (0..text.len() / 2)
            .filter(|i| i % 3 != 0)
            .map(|i| (i * 2..i * 2 + 1, "Q"))
            .collect();
        assert!(bulk.len() >= 9, "{} edits", bulk.len());
        let text_long = text.repeat(8);
        let bulk_long: Vec<(Range<usize>, &str)> = (0..text_long.len() / 4)
            .map(|i| (i * 4..i * 4 + 2, "QQQ"))
            .collect();
        assert!(bulk_long.len() >= BULK_EDITS);
        let cases: Vec<Vec<(Range<usize>, &str)>> = vec![
            // Three cursors typing.
            vec![(2..2, "x"), (12..12, "x"), (22..22, "x")],
            // A removal touching a run's end, an insertion at a run's
            // start, one inside a run.
            vec![(3..5, ""), (10..10, "yy"), (16..17, "z")],
            // Two insertions at one point (the second after the first).
            vec![(7..7, "1"), (7..7, "2")],
            // Whole words replaced, one deleted.
            vec![(0..4, "AAAAAA"), (10..14, ""), (25..29, "F")],
            // Two cursors inside one run, a removal over a run's start,
            // one over its end, one swallowing a run, one at its end.
            vec![
                (1..1, "x"),
                (2..2, "y"),
                (8..11, ""),
                (17..21, "Z"),
                (24..29, ""),
            ],
            vec![(4..4, "x"), (5..5, "y"), (14..21, "Q"), (23..23, "e")],
            bulk,
        ];
        let long_cases = vec![bulk_long];
        for (text, edits) in cases
            .into_iter()
            .map(|e| (text, e))
            .chain(long_cases.into_iter().map(|e| (text_long.as_str(), e)))
        {
            let mut a = Buffer::new("t", text);
            a.set_layer("l", runs());
            let v0 = a.version();
            // One at a time from the last, so each keeps its coordinates.
            for (r, t) in edits.iter().rev() {
                a.replace(r.clone(), t);
            }
            let mut b = Buffer::new("t", text);
            b.set_layer("l", runs());
            b.replace_many(&edits);
            assert_eq!(a.text(), b.text(), "{edits:?}");
            assert_eq!(
                a.runs("l", 0..a.len()),
                b.runs("l", 0..b.len()),
                "{edits:?}"
            );
            assert_eq!(a.version(), b.version());
            assert_eq!(
                a.journal().transform_range(20..24, v0),
                b.journal().transform_range(20..24, v0),
                "{edits:?}"
            );
            // A late answer to the text before them, a letter typed at
            // the start and one at the end since: carried across the
            // lot as each run is alone.
            b.replace(0..0, "t");
            b.replace(b.len()..b.len(), "t");
            let want: Vec<Run> = runs()
                .into_iter()
                .filter_map(|r| {
                    let range = b.journal().carry_range(r.range.clone(), v0).ok()?;
                    (!range.is_empty()).then_some(Run { range, ..r })
                })
                .collect();
            b.apply(Update {
                layer: "late",
                version: v0,
                span: 0..text.len(),
                runs: runs(),
            })
            .unwrap();
            assert_eq!(b.runs("late", 0..b.len()), want, "{edits:?}");
        }
    }

    #[test]
    fn diff_edit_backs_off_to_char_boundaries() {
        let e = diff_edit("aéb".as_bytes(), "aèb".as_bytes());
        assert_eq!((e.range, e.new_len), (1..3, 2));
        let e = diff_edit(b"abc", b"abc");
        assert_eq!((e.range, e.new_len), (3..3, 0));
        let e = diff_edit(b"abc", b"abXYc");
        assert_eq!((e.range, e.new_len), (2..2, 2));
        let e = diff_edit(b"aXa", b"a");
        assert_eq!((e.range, e.new_len), (1..3, 0));
    }

    /// Two lines swapped (`<A-j>`) keep their runs, each at its line's new
    /// place, and so does an answer to the text before the swap that
    /// lands after it; a run around the swap stretches over it, once.
    #[test]
    fn a_move_carries_the_runs_of_the_text_it_moved() {
        let run = |range: Range<usize>, style| Run {
            range,
            style,
            tag: 0,
        };
        let styles = |b: &Buffer| -> Vec<(Range<usize>, u32)> {
            b.runs("syntax", 0..100)
                .into_iter()
                .map(|r| (r.range, r.style))
                .collect()
        };
        let mut b = Buffer::new("t", "x\naaa\nbb\ny");
        let v = b.version();
        let before = vec![run(2..5, 1), run(6..8, 2), run(9..10, 3)];
        b.set_layer("syntax", before.clone());
        let swap = |b: &mut Buffer| {
            b.replace_moving(
                2..8,
                "bb\naaa",
                &[Move { from: 2..5, to: 5 }, Move { from: 6..8, to: 2 }],
            );
        };
        swap(&mut b);
        assert_eq!(b.text(), "x\nbb\naaa\ny");
        let after = vec![(2..4, 2), (5..8, 1), (9..10, 3)];
        assert_eq!(styles(&b), after, "each line's run went with it");
        // The parser's answer to the text before: the same, carried.
        b.apply(Update {
            layer: "syntax",
            version: v,
            span: 0..10,
            runs: before,
        })
        .unwrap();
        assert_eq!(styles(&b), after, "a late answer moves with the lines");
        // An answer that read only one of the lines: its span grows over
        // the swap, and the other line, which it never read, keeps the
        // runs the layer carried with it.
        let mut e = Buffer::new("t", "x\naaa\nbb\ny");
        let v = e.version();
        e.set_layer("syntax", vec![run(2..5, 1), run(6..8, 2)]);
        swap(&mut e);
        e.apply(Update {
            layer: "syntax",
            version: v,
            span: 6..8,
            runs: vec![run(6..8, 5)],
        })
        .unwrap();
        assert_eq!(
            styles(&e),
            vec![(2..4, 5), (5..8, 1)],
            "the line it read takes its answer, the other keeps its runs"
        );
        // A move whose text is not what it says is left out: the runs go
        // as a plain replacement's do, none on the wrong text.
        let mut c = Buffer::new("t", "aaa\nbb");
        c.set_layer("syntax", vec![run(0..3, 1)]);
        c.replace_moving(0..6, "bb\nccc", &[Move { from: 0..3, to: 3 }]);
        assert!(styles(&c).is_empty(), "{:?}", styles(&c));
        // A run around the edit (a string the lines are in) covers the
        // new text whole, not once more inside it.
        let mut d = Buffer::new("t", "\"aaa\nbb\"");
        d.set_layer("syntax", vec![run(0..8, 7)]);
        d.replace_moving(
            1..7,
            "bb\naaa",
            &[Move { from: 1..4, to: 4 }, Move { from: 5..7, to: 1 }],
        );
        assert_eq!(styles(&d), vec![(0..8, 7)]);
    }

    /// A late answer is spliced inside its span only: a move elsewhere
    /// since it was asked for keeps the layer's runs as they are (no run
    /// twice, none out of order), and two cursors' moves, one batch,
    /// keep each line's runs, an answer that read one block landing over
    /// that block alone.
    #[test]
    fn a_late_answer_keeps_to_its_span_across_moves() {
        let run = |range: Range<usize>, style| Run {
            range,
            style,
            tag: 0,
        };
        let styles = |b: &Buffer| -> Vec<(Range<usize>, u32)> {
            let runs: Vec<(Range<usize>, u32)> = b
                .runs("syntax", 0..100)
                .into_iter()
                .map(|r| (r.range, r.style))
                .collect();
            assert!(
                runs.windows(2).all(|w| w[0].0.end <= w[1].0.start),
                "ascending, apart: {runs:?}"
            );
            runs
        };
        // Typed on line 1, then line 3 moved before the answer came.
        let mut b = Buffer::new("t", "x\naaa\nbb\ny");
        let v = b.version();
        b.set_layer("syntax", vec![run(0..1, 9), run(2..5, 1), run(6..8, 2)]);
        b.replace_moving(
            2..8,
            "bb\naaa",
            &[Move { from: 2..5, to: 5 }, Move { from: 6..8, to: 2 }],
        );
        b.apply(Update {
            layer: "syntax",
            version: v,
            span: 0..1,
            runs: vec![run(0..1, 7)],
        })
        .unwrap();
        assert_eq!(styles(&b), vec![(0..1, 7), (2..4, 2), (5..8, 1)]);
        // Two cursors, each swapping its line with the next.
        let mut c = Buffer::new("t", "aa\nb\ncc\nd");
        let v = c.version();
        c.set_layer(
            "syntax",
            vec![run(0..2, 1), run(3..4, 2), run(5..7, 3), run(8..9, 4)],
        );
        c.replace_many_moving(&[
            (
                0..4,
                "b\naa",
                &[Move { from: 0..2, to: 2 }, Move { from: 3..4, to: 0 }][..],
            ),
            (
                5..9,
                "d\ncc",
                &[Move { from: 5..7, to: 7 }, Move { from: 8..9, to: 5 }][..],
            ),
        ]);
        assert_eq!(c.text(), "b\naa\nd\ncc");
        let moved = vec![(0..1, 2), (2..4, 1), (5..6, 4), (7..9, 3)];
        assert_eq!(styles(&c), moved, "each line's run went with it");
        c.apply(Update {
            layer: "syntax",
            version: v,
            span: 0..4,
            runs: vec![run(0..2, 5), run(3..4, 6)],
        })
        .unwrap();
        assert_eq!(
            styles(&c),
            vec![(0..1, 6), (2..4, 5), (5..6, 4), (7..9, 3)],
            "the answer for the first block lands there alone"
        );
    }

    #[test]
    fn replace_journals_and_shifts_layers() {
        let mut b = Buffer::new("t", "hello world");
        let v = b.version();
        b.set_layer(
            "syntax",
            vec![
                Run {
                    range: 0..5,
                    style: 1,
                    tag: 0,
                },
                Run {
                    range: 6..11,
                    style: 2,
                    tag: 0,
                },
            ],
        );
        b.replace(5..5, ",");
        assert_eq!(b.text(), "hello, world");
        assert_eq!(b.runs("syntax", 0..100)[1].range, 7..12);
        // A provider that read the old version can still submit.
        let up = Update {
            layer: "syntax",
            version: v,
            span: 0..11,
            runs: vec![Run {
                range: 6..11,
                style: 9,
                tag: 0,
            }],
        };
        b.apply(up).unwrap();
        let runs = b.runs("syntax", 0..100);
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].range.clone(), runs[0].style), (7..12, 9));
        // An edit inside a run is carried by it: the colour stays over
        // what was typed until the producer answers.
        b.replace(8..9, "X");
        assert_eq!(b.runs("syntax", 0..100)[0].range, 7..12);
        b.replace(9..9, "yz");
        assert_eq!(b.runs("syntax", 0..100)[0].range, 7..14);
        b.replace(8..12, "");
        assert_eq!(b.runs("syntax", 0..100)[0].range, 7..10);
        // Text at its edges is not its.
        b.replace(7..7, "<");
        b.replace(11..11, ">");
        assert_eq!(b.runs("syntax", 0..100)[0].range, 8..11);
        // Over an edge, the part outside stays; swallowed, it goes.
        b.replace(6..9, "");
        assert_eq!(b.runs("syntax", 0..100)[0].range, 6..8);
        b.replace(5..9, "");
        assert!(b.runs("syntax", 0..100).is_empty());
    }

    /// A late answer — computed at a version the text moved past — is
    /// carried the way the layer's own runs are: its run over the edit
    /// stretches rather than going, so the token keeps its colour until
    /// the answer for the new text lands.
    #[test]
    fn a_late_update_is_carried_over_an_edit_inside_its_run() {
        let mut b = Buffer::new("t", "let s = \"hello\";");
        let v = b.version();
        let up = |runs: Vec<Run>| Update {
            layer: "syntax",
            version: v,
            span: 0..16,
            runs,
        };
        let string = Run {
            range: 8..15,
            style: 4,
            tag: 0,
        };
        b.apply(up(vec![string.clone()])).unwrap();
        // Typed inside the string after the answer was computed.
        b.replace(11..11, "XY");
        assert_eq!(b.runs("syntax", 0..100)[0].range, 8..17);
        b.apply(up(vec![string])).unwrap();
        assert_eq!(b.runs("syntax", 0..100)[0].range, 8..17);
    }

    #[test]
    fn long_combining_sequences_cross_the_initial_window_in_both_directions() {
        let cluster = format!("e{}", "\u{301}".repeat(512));
        let b = Buffer::new("long", &format!("a{cluster}z"));
        assert_eq!(b.next_char(1), 1 + cluster.len());
        assert_eq!(b.prev_char(1 + cluster.len()), 1);
        assert_eq!(b.floor_char(870), 1);
        let emoji = format!("👩{}\u{200d}💻", "\u{301}".repeat(512));
        let b = Buffer::new("long", &format!("{emoji}z"));
        assert_eq!(b.prev_char(emoji.len()), 0);
        assert_eq!(b.floor_char(emoji.len() - 4), 0);
    }

    #[test]
    fn flag_boundaries_do_not_restart_at_a_window_edge() {
        for n in [31, 32, 33, 64] {
            let prefix = "🇫🇷".repeat(n);
            let b = Buffer::new("t", &format!("{prefix}🇬🇧🇺🇸"));
            let start = prefix.len();
            assert_eq!(b.prev_char(start + 8), start);
            assert_eq!(b.next_char(start), start + 8);
            assert_eq!(b.floor_char(start + 4), start);
        }
    }

    #[test]
    fn flag_pairing_tracks_separate_runs_and_edits() {
        let mut b = Buffer::new(
            "flags",
            &format!("{}-{}", "🇫🇷".repeat(500), "🇬🇧".repeat(500)),
        );
        for start in [0, 4001] {
            for i in 0..500 {
                let at = start + i * 8;
                assert_eq!(b.prev_char(at + 8), at);
                assert_eq!(b.next_char(at), at + 8);
            }
        }
        b.replace(4000..4001, "🇺");
        assert_eq!(b.floor_char(7004), 7000);
        assert_eq!(b.next_char(7000), 7008);
    }

    #[test]
    fn stepping_is_by_grapheme_cluster() {
        // A flag (two regional indicators), a letter with a combining
        // mark, a family emoji joined with ZWJ, then plain ASCII.
        let b = Buffer::new("t", "🇺🇸e\u{301}👨\u{200d}👩\u{200d}👧x");
        let flag = "🇺🇸".len();
        let e = "e\u{301}".len();
        let fam = "👨\u{200d}👩\u{200d}👧".len();
        assert_eq!(b.next_char(0), flag);
        assert_eq!(b.next_char(flag), flag + e);
        assert_eq!(b.next_char(flag + e), flag + e + fam);
        assert_eq!(b.next_char(flag + e + fam), b.len());
        assert_eq!(b.prev_char(b.len()), flag + e + fam);
        assert_eq!(b.prev_char(flag + e + fam), flag + e);
        assert_eq!(b.prev_char(flag + e), flag);
        assert_eq!(b.prev_char(flag), 0);
        // Inside a cluster floors to its start; a byte inside a char too;
        // a boundary, the end included, is its own floor.
        assert_eq!(b.floor_char(b.len()), b.len());
        assert_eq!(b.floor_char(flag), flag);
        assert_eq!(b.floor_char(4), 0);
        assert_eq!(b.floor_char(1), 0);
        assert_eq!(b.floor_char(flag + 1), flag);
        // A line's terminator is one step, `\r\n` included.
        let b = Buffer::new("t", "a\nb");
        assert_eq!(b.next_char(0), 1);
        assert_eq!(b.next_char(1), 2);
        assert_eq!(b.prev_char(2), 1);
        assert_eq!(b.prev_char(1), 0);
        let b = Buffer::new("t", "a\r\nb");
        assert_eq!(b.next_char(1), 3);
        assert_eq!(b.prev_char(3), 1);
        assert_eq!(b.floor_char(2), 1);
        assert_eq!(b.next_char(3), 4);
    }

    #[test]
    fn next_char_matches_graphemes_from_every_byte() {
        let text = "abc\r\ndef\nλe\u{301}x🇺🇸 yz\r";
        let b = Buffer::new("t", text);
        for (start, cluster) in text.grapheme_indices(true) {
            let end = start + cluster.len();
            for at in start..end {
                assert_eq!(b.next_char(at), end, "byte {at}");
            }
        }
        assert_eq!(b.next_char(b.len()), b.len());
    }

    #[test]
    fn char_stepping() {
        let b = Buffer::new("t", "aé😀b");
        assert_eq!(b.next_char(0), 1);
        assert_eq!(b.next_char(1), 3);
        assert_eq!(b.next_char(3), 7);
        assert_eq!(b.prev_char(7), 3);
        assert_eq!(b.floor_char(5), 3);
        assert_eq!(b.char_at(3), Some('😀'));
    }
}

#[cfg(test)]
mod line_now_tests {
    use super::*;

    fn buf() -> Buffer {
        Buffer::new("t", "../\nsub/\na.txt\nb.txt")
    }

    /// `cc` (exactly the line's bytes taken, then typed again) and
    /// typing at either edge keep a line's identity; a line opened
    /// above or below is its own; `dd` ends it — whichever newline it
    /// takes, the one after a line that was last when the listing
    /// opened and has a pasted line below it now, or the one before a
    /// last line — and an insertion where it was, an undo among them,
    /// does not bring it back; a neighbour deleted leaves it.
    #[test]
    fn a_line_is_itself_through_edits_until_deleted() {
        let mut b = buf();
        let v = b.version();
        let a = b.line_range(2);
        let last = b.line_range(3);
        assert_eq!((a.clone(), last.clone()), (9..14, 15..20));
        // cc: the content goes, then "renamed" is typed a char at a time.
        b.replace(9..14, "");
        for (i, c) in "renamed".char_indices() {
            b.replace(9 + i..9 + i, &c.to_string());
        }
        assert_eq!(b.text(), "../\nsub/\nrenamed\nb.txt");
        assert_eq!(b.line_now(a.clone(), v), Some(2));
        assert_eq!(b.line_now(last.clone(), v), Some(3));
        // Then dd on the last line: the retyped line stays.
        b.replace(16..22, "");
        assert_eq!(b.text(), "../\nsub/\nrenamed");
        assert_eq!(b.line_now(a.clone(), v), Some(2));
        assert_eq!(b.line_now(last.clone(), v), None);
        // A line opened above, one below, text at both edges.
        let mut b = buf();
        b.replace(9..9, "new\n");
        b.replace(18..18, "\nbelow");
        b.replace(13..13, "X");
        b.replace(19..19, "Y");
        assert_eq!(b.text(), "../\nsub/\nnew\nXa.txtY\nbelow\nb.txt");
        assert_eq!(b.line_now(a.clone(), v), Some(3));
        assert_eq!(b.line_now(last.clone(), v), Some(5));
        // dd on a.txt: gone; the same text typed back where it was is
        // not it; b.txt is still b.txt, and cc on it after that too.
        let mut b = buf();
        b.replace(9..15, "");
        assert_eq!(b.line_now(a.clone(), v), None);
        assert_eq!(b.line_now(last.clone(), v), Some(2));
        b.replace(9..9, "a.txt\n");
        assert_eq!(b.line_now(a.clone(), v), None);
        assert_eq!(b.line_now(last.clone(), v), Some(3));
        b.replace(15..20, "");
        b.replace(15..15, "z");
        assert_eq!(b.text(), "../\nsub/\na.txt\nz");
        assert_eq!(b.line_now(last.clone(), v), Some(3));
        // dd on the last line (the newline before it goes): gone; cc on
        // it, and `o` below it, keep it.
        let mut b = buf();
        b.replace(14..20, "");
        assert_eq!(b.line_now(last.clone(), v), None);
        assert_eq!(b.line_now(a.clone(), v), Some(2));
        let mut b = buf();
        b.replace(15..20, "");
        b.replace(15..15, "z");
        b.replace(16..16, "\nunder");
        assert_eq!(b.line_now(last.clone(), v), Some(3));
        // A line pasted below the last line, then dd on the last line —
        // which takes the newline after it now: gone, and the pasted
        // line is not it.
        let mut b = buf();
        b.replace(20..20, "\nc.txt");
        b.replace(15..21, "");
        assert_eq!(b.text(), "../\nsub/\na.txt\nc.txt");
        assert_eq!(b.line_now(last.clone(), v), None);
        assert_eq!(b.line_now(a.clone(), v), Some(2));
        // cc leaving the line empty keeps it (empty, so a tracker calls
        // it gone) until something is typed; dd on it then ends it.
        let mut b = buf();
        b.replace(9..14, "");
        assert_eq!(b.line_now(a.clone(), v), Some(2));
        b.replace(9..10, "");
        assert_eq!(b.line_now(a.clone(), v), None);
    }

    /// A small deterministic generator for the property below.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// Random edits — insertions with and without newlines, deletions
    /// within and across lines, replacements, whole lines cut — over a
    /// tracked buffer, against what holds whatever the edit:
    ///   - a line no edit touched (none of its bytes or its newline
    ///     removed, nothing inserted inside it) is where its bytes are,
    ///     as they were: checked against a model that tags every byte
    ///     with the line it came from, which knows nothing of biases;
    ///   - the lines still there keep their order (two may share a
    ///     line, joined);
    ///   - an insertion alone deletes nothing;
    ///   - the carry is a fold: carried to a version between and on
    ///     from there, a line lands where the carry from its origin
    ///     lands it — what lets the runtime carry lines on frame by
    ///     frame instead of from the start each time;
    ///   - `line_starts` agrees with `line_of` and `line_range`.
    #[test]
    fn identity_holds_under_random_edits() {
        for seed in 1..=300u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let n = 3 + rng.below(10);
            let lines: Vec<String> = (0..n)
                .map(|i| {
                    let len = rng.below(6);
                    (0..len)
                        .map(|j| (b'a' + ((i + j) % 26) as u8) as char)
                        .collect()
                })
                .collect();
            let mut b = Buffer::new("t", &lines.join("\n"));
            let v0 = b.version();
            let origins: Vec<Range<usize>> = (0..n).map(|ln| b.line_range(ln)).collect();
            // The model: each byte's line at v0 (its newline included),
            // `None` for a byte typed since; and which lines an edit
            // has touched.
            let mut cells: Vec<Option<usize>> = Vec::new();
            for (ln, l) in lines.iter().enumerate() {
                cells.extend(std::iter::repeat_n(Some(ln), l.len()));
                if ln + 1 < n {
                    cells.push(Some(ln));
                }
            }
            let mut touched = vec![false; n];
            // And whose text an insertion beside it changed.
            let mut typed = vec![false; n];
            let mut mid: Option<(Version, Vec<Option<Range<usize>>>)> = None;
            for step in 0..24 {
                let len = b.len();
                let (range, text): (Range<usize>, String) = match rng.below(6) {
                    0 => {
                        let at = rng.below(len + 1);
                        (at..at, "xy".into())
                    }
                    1 => {
                        let at = rng.below(len + 1);
                        (at..at, "\nq".into())
                    }
                    2 => {
                        let a = rng.below(len + 1);
                        let e = (a + rng.below(4)).min(len);
                        (a..e, String::new())
                    }
                    3 => {
                        let ln = rng.below(b.line_count());
                        let r = b.line_range(ln);
                        if ln + 1 < b.line_count() {
                            (r.start..r.end + 1, String::new())
                        } else {
                            (r.start.saturating_sub(1)..r.end, String::new())
                        }
                    }
                    4 => {
                        let a = rng.below(len + 1);
                        let e = (a + rng.below(3)).min(len);
                        (a..e, "Z".into())
                    }
                    _ => {
                        let ln = rng.below(b.line_count());
                        let r = b.line_range(ln);
                        (r, "re".into())
                    }
                };
                let range = range.start.min(len)..range.end.min(len);
                if range.is_empty() && text.is_empty() {
                    continue;
                }
                // The model's edit.
                for ln in cells[range.clone()].iter().flatten() {
                    touched[*ln] = true;
                }
                // The lines either side of the edit have their text
                // changed by it — joined to a neighbour, typed into at
                // an edge — and one with the edit inside it is touched.
                let before = range.start.checked_sub(1).and_then(|i| cells[i]);
                let after = cells.get(range.end).copied().flatten();
                if let Some(ln) = before
                    && !text.is_empty()
                    && before == after
                {
                    touched[ln] = true;
                }
                for c in [before, after].into_iter().flatten() {
                    typed[c] = true;
                }
                cells.splice(range.clone(), std::iter::repeat_n(None, text.len()));
                let insertion = range.is_empty();
                let before: Vec<Option<usize>> =
                    origins.iter().map(|r| b.line_now(r.clone(), v0)).collect();
                let v = b.replace(range, &text);
                assert_eq!(b.text().len(), cells.len(), "seed {seed} step {step}");
                let now: Vec<Option<usize>> =
                    origins.iter().map(|r| b.line_now(r.clone(), v0)).collect();
                // Order kept; an insertion deletes nothing.
                let mut last = 0;
                for (i, ln) in now.iter().enumerate() {
                    if let Some(ln) = ln {
                        assert!(*ln >= last, "seed {seed} step {step}: out of order {now:?}");
                        last = *ln;
                    }
                    if insertion && before[i].is_some() {
                        assert!(
                            ln.is_some(),
                            "seed {seed} step {step}: an insertion deleted line {i}"
                        );
                    }
                }
                // Untouched lines are where their bytes are, as they were.
                let mut newlines = 0;
                let mut first: Vec<Option<usize>> = vec![None; n];
                for (i, c) in cells.iter().enumerate() {
                    if let Some(ln) = c
                        && first[*ln].is_none()
                    {
                        first[*ln] = Some(newlines);
                    }
                    if b.byte_at(i) == Some(b'\n') {
                        newlines += 1;
                    }
                }
                for ln in 0..n {
                    // An empty line typed at grows over what is typed,
                    // a newline among it (`cc`, then a name and `<CR>`):
                    // the model, which knows only its newline, has it
                    // below; and an empty last line has no byte of its
                    // own in the model at all.
                    if touched[ln] || (lines[ln].is_empty() && (typed[ln] || ln + 1 == n)) {
                        continue;
                    }
                    assert_eq!(
                        now[ln],
                        first[ln],
                        "seed {seed} step {step}: untouched line {ln} of {:?}",
                        b.text()
                    );
                    if !typed[ln] {
                        assert_eq!(b.line_text(now[ln].unwrap()), lines[ln]);
                    }
                }
                // The carry folds.
                if let Some((mv, at_mid)) = &mid {
                    for (i, r) in origins.iter().enumerate() {
                        let stepwise = at_mid[i]
                            .clone()
                            .and_then(|r| b.line_carried(r, *mv, v))
                            .map(|r| b.line_of(r.start));
                        assert_eq!(
                            stepwise, now[i],
                            "seed {seed} step {step}: the fold, line {i}"
                        );
                        let _ = r;
                    }
                }
                if step % 5 == 2 {
                    mid = Some((
                        v,
                        origins
                            .iter()
                            .map(|r| b.line_carried(r.clone(), v0, v))
                            .collect(),
                    ));
                }
                // The bulk line index agrees with the one-at-a-time one.
                let starts = b.line_starts();
                assert_eq!(starts.len(), b.line_count());
                for ln in 0..b.line_count() {
                    assert_eq!(b.line_range_in(&starts, ln), b.line_range(ln));
                }
                for off in 0..=b.len() {
                    assert_eq!(
                        Buffer::line_at(&starts, off),
                        b.line_of(off),
                        "offset {off}"
                    );
                }
            }
        }
    }
}
