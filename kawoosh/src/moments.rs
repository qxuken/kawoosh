//! The memory as data (docs/design/memory.md): a row per subject the
//! attention passed through — a file, a scratch, a command line, a
//! search, a text — with the weak signals that came with it (visits,
//! dwell, edits, yanks) and a bounded ring of the recent transitions,
//! kept in the store. The store is the truth: RAM holds what happened
//! since the last flush as a delta per subject (Decision 3), and a
//! flush is one upsert per delta whose counters are increments, so two
//! windows on one `state.db` add their halves. Nothing here ever
//! writes a row whole.
//!
//! What counts (Decision 7): a *visit* when the keyboard lands on a
//! subject other than the one it last attended — a pane focused onto a
//! buffer it was not showing, not the keyboard coming back from a
//! picker or the dock to the file it left (one within a second of the
//! last to the same subject is the same visit), and each visit is a
//! ring row; an *edit* per undo state made in the focused buffer; a
//! *yank* per text taken from a buffer (a recall is not one); *dwell*
//! per frame while the window has the keyboard and a key or a click
//! came within `memory.idle_secs`.
//!
//! Round four (memory.md's build order): a *location* row per
//! `path:line` jumped to — `]q` `[q`, `<CR>` on a `path:line`, a
//! server's definition — with where it came from and the line that
//! named it; a *tool* row per `:tool NAME` and per `kawoosh.compile`,
//! with the command; and a terminal pane's dwell to its tool's row
//! when it is a tool's.
//!
//! Cadence: the histories' — written once the memory has been still
//! for [`QUIET`], or every [`LAG`] while it keeps changing; the session
//! save flushes. A text moment is flushed at once (round two).
//!
//! Limits (Decision 4): rows per kind ([`cap_for`]), the whole store
//! under `memory.max_mb`, rows untouched for `memory.keep_days` gone at
//! the first frame of a launch; past a cap the lowest [`score`] goes
//! first, never a *held* row — pinned, a mark, its subject open in a buffer,
//! a history with unsaved text hanging off it. A `file` or `scratch`
//! row's history goes with it (Decision 6).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use kawoosh_doc::BufferId;
use kawoosh_editor::Layer;
use kawoosh_systems::store::{
    MomentDelta, MomentKey, MomentQuery, MomentRow, PendingMoments, RingRow, fold_pending,
    history_key_of, merge_meta, now,
};
use kawoosh_systems::{Alarm, WakeHandle};

use crate::app::Kawoosh;
use crate::notify::Level;

/// How long the memory is still before a flush.
pub const QUIET: Duration = crate::history::QUIET;
/// A memory that keeps changing is flushed this often anyway.
pub const LAG: Duration = crate::history::LAG;
/// The ring's size: the last transitions kept (Decision 1).
pub const RECENT_MAX: usize = 1000;
/// Two visits to one subject within this are one visit.
pub const SAME_VISIT: Duration = Duration::from_secs(1);
/// A text over this is remembered for the session and not written.
pub const TEXT_MAX: usize = 1 << 20;
/// A command or search line over this is not remembered.
pub const LINE_MAX: usize = 4 << 10;
/// Dwell counted per visit in the score, at most (minutes).
pub const DWELL_CAP_MIN: f64 = 60.0;

pub const KEEP_DAYS: &str = "memory.keep_days";
pub const TEXT_KEEP_DAYS: &str = "memory.text.keep_days";
pub const TEXT_MAX_MB: &str = "memory.text.max_mb";
pub const MAX_MB: &str = "memory.max_mb";
pub const IDLE_SECS: &str = "memory.idle_secs";
/// The keys the histories had; read when the memory's are not set.
pub const LEGACY_KEEP_DAYS: &str = "history.keep_days";
pub const LEGACY_MAX_MB: &str = "history.max_mb";

/// Days a kind's rows are kept at most, whatever `memory.keep_days`
/// says: a run is stale in a month (Decision 4's table); the rest have
/// no cap of their own.
pub fn keep_days_for(kind: &str) -> Option<u64> {
    match kind {
        "tool" | "location" => Some(30),
        _ => None,
    }
}

/// How much of a location's line is kept as its message.
pub const MESSAGE_MAX: usize = 200;

/// Rows a kind may hold (Decision 4's table).
pub fn cap_for(kind: &str) -> usize {
    match kind {
        "text" => 100,
        "file" => 5000,
        "scratch" => usize::MAX,
        // The user's explicit choices are held until forgotten.
        crate::languages::SYNTAX_KIND | crate::suggestions::KIND => usize::MAX,
        "command" => 500,
        "search" => 200,
        _ => 500,
    }
}

/// The engine's score, for eviction: the signals, halved every week
/// since the row was last attended (Decision 4). Not the picker's
/// ranking, which is Lua's (Decision 8).
pub fn score(r: &MomentRow, now: i64) -> f64 {
    let dwell_min = (r.dwell_ms as f64 / 60_000.0).min(DWELL_CAP_MIN);
    let signals = r.visits as f64 + 3.0 * r.edits as f64 + 2.0 * r.yanks as f64 + dwell_min;
    let days = (now - r.last_at).max(0) as f64 / 86_400.0;
    signals * 0.5f64.powf(days / 7.0)
}

/// Where `memory pin move` takes a pin: steps up or down its
/// workspace's pins, or a place among them from 1 — past the end, the
/// last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinPlace {
    Up(usize),
    Down(usize),
    At(usize),
}

struct PendingReplay {
    submitted: u64,
    // Only public, persistable commands have a fingerprint.
    digest: Option<String>,
}

fn command_digest(line: &str) -> String {
    blake3::hash(line.as_bytes()).to_hex().to_string()
}

impl PinPlace {
    /// `up`, `down`, `first`, `last` or a number, the steps a count.
    pub fn parse(word: &str, count: usize) -> Option<Self> {
        match word {
            "up" => Some(Self::Up(count)),
            "down" => Some(Self::Down(count)),
            "first" => Some(Self::At(1)),
            "last" => Some(Self::At(usize::MAX)),
            n => n.parse().ok().filter(|&n| n > 0).map(Self::At),
        }
    }
}

/// The app's side: the deltas, the pending ring rows, what the frame
/// before saw, the flush alarm.
pub struct Moments {
    /// The deltas and the pending ring rows, shared with the Lua
    /// runtime once one is attached (`adopt_pending`) so its reads
    /// fold them in.
    pending: Rc<RefCell<PendingMoments>>,
    /// The last visit made: to dedupe one within [`SAME_VISIT`].
    last_visit: Option<(MomentKey, Instant)>,
    pending_replay: Option<PendingReplay>,
    /// The subject the keyboard last attended, with the buffer it was
    /// in: the next visit is to another subject.
    attended: Option<(BufferId, MomentKey)>,
    /// `histories.changed` as of the last eviction: a history saved
    /// since is weight the store cap has not seen.
    evicted_at: u64,
    /// Warn once while drafts alone exceed the store cap.
    drafts_over_cap: bool,
    /// The histories' bytes as last summed, with `histories.changed`
    /// then: summing them reads every history, and nothing saved
    /// since means the sum stands.
    histories_bytes: Option<(u64, usize)>,
    /// Each buffer's undo states as last counted.
    states_seen: HashMap<BufferId, usize>,
    /// `Editor::memory`'s version as last seen: a new head is a yank.
    memory_seen: u64,
    /// The head's hash and time as last seen: a head that moved is a
    /// text attended — new, taken again (the time moves), or recalled.
    head_seen: Option<(String, Instant)>,
    /// The workspace the moments are made under, by the cwd and whether
    /// it is a host's looked through (`memory.hosts`).
    workspace: ((std::path::PathBuf, bool), String),
    /// When dwell was last counted to, and whether the window had the
    /// keyboard then: dwell is the time between two counts the window
    /// had it at both, so it needs no frames in between.
    last_tick: Instant,
    focused_at_tick: bool,
    /// When a key or a click last came: the idle guard.
    pub last_input: Instant,
    /// When the deltas first changed since the last flush.
    dirty_since: Option<Instant>,
    /// When something happened to them last — dwell, which is time
    /// passing, is no happening.
    changed_at: Instant,
    /// Something happened since the last flush: a flush is due once it
    /// has been [`QUIET`]. Dwell alone waits for one, or for [`LAG`].
    eventful: bool,
    /// Bumped when the store's rows moved (a flush, a forget, an
    /// eviction): the pane and the Lua cache read again only then.
    pub changed: u64,
    /// Rows the caps took this session, for the `:memory` pane's head:
    /// eviction says so there and in the log, never in the corner.
    pub evicted: usize,
    swept: bool,
    alarm: Alarm,
    /// [`QUIET`], settable by a test.
    pub quiet: Duration,
    /// Whether the window has the keyboard, as kui last said.
    pub window_focused: bool,
}

impl Moments {
    pub fn new(wake: WakeHandle) -> Self {
        let now = Instant::now();
        Self {
            pending: Rc::new(RefCell::new(PendingMoments::default())),
            last_visit: None,
            pending_replay: None,
            attended: None,
            states_seen: HashMap::new(),
            memory_seen: 0,
            evicted_at: 0,
            drafts_over_cap: false,
            histories_bytes: None,
            head_seen: None,
            workspace: ((std::path::PathBuf::new(), false), String::new()),
            last_tick: now,
            focused_at_tick: true,
            last_input: now,
            dirty_since: None,
            changed_at: now,
            eventful: false,
            changed: 0,
            evicted: 0,
            swept: false,
            alarm: Alarm::latest(wake),
            quiet: QUIET,
            window_focused: true,
        }
    }

    /// The deltas not yet flushed, for a test or the perf tab.
    pub fn pending(&self) -> usize {
        self.pending.borrow().deltas.len()
    }

    /// The ring rows not yet flushed.
    pub fn pending_ring(&self) -> Vec<RingRow> {
        self.pending.borrow().ring.clone()
    }

    /// Takes the runtime's shared pending as this memory's, what was
    /// pending so far moved into it: from then on Lua reads the same
    /// deltas the flush writes.
    pub fn adopt_pending(&mut self, shared: Rc<RefCell<PendingMoments>>) {
        let mine = std::mem::take(&mut *self.pending.borrow_mut());
        {
            let mut p = shared.borrow_mut();
            for (k, d) in mine.deltas {
                p.deltas.insert(k, d);
            }
            p.ring.extend(mine.ring);
        }
        self.pending = shared;
    }

    /// The workspace moments are made under.
    pub fn workspace(&self) -> &str {
        &self.workspace.1
    }

    /// Something happened to a subject: its delta, changed in place.
    fn delta(&mut self, key: MomentKey) -> std::cell::RefMut<'_, MomentDelta> {
        self.changed_at = Instant::now();
        self.eventful = true;
        self.pending_delta(key)
    }

    /// Time spent on a subject: its delta grows, and no flush is asked
    /// for. Were dwell a happening, the frame a flush's alarm brings
    /// would add dwell, which would arm the alarm again — a frame a
    /// second for as long as the idle guard allows.
    fn dwell(&mut self, key: MomentKey, ms: i64) {
        self.pending_delta(key).dwell_ms += ms;
    }

    /// A subject's delta, the deltas marked unflushed.
    fn pending_delta(&mut self, key: MomentKey) -> std::cell::RefMut<'_, MomentDelta> {
        let at = now();
        self.dirty_since.get_or_insert(Instant::now());
        std::cell::RefMut::map(self.pending.borrow_mut(), |p| {
            let d = p.deltas.entry(key).or_insert_with(|| MomentDelta {
                first_at: at,
                last_at: at,
                ..Default::default()
            });
            d.last_at = at;
            d
        })
    }

    /// Something of the shell's own to write with the next flush (an
    /// accepted completion): the flush is asked for as for a happening.
    pub(crate) fn note_pending(&mut self) {
        self.changed_at = Instant::now();
        self.eventful = true;
        self.dirty_since.get_or_insert(Instant::now());
    }

    /// A subject attended: a visit and a ring row, unless the last
    /// visit was to it within [`SAME_VISIT`].
    pub fn visit(&mut self, key: MomentKey) {
        let at = Instant::now();
        if let Some((k, t)) = &self.last_visit
            && *k == key
            && at.duration_since(*t) < SAME_VISIT
        {
            return;
        }
        self.last_visit = Some((key.clone(), at));
        self.pending.borrow_mut().ring.push(RingRow {
            at: now(),
            key: key.clone(),
        });
        self.delta(key).visits += 1;
    }

    /// As if [`SAME_VISIT`] had passed since the last visit: a test's
    /// clock, so the next visit to it counts without a second's sleep.
    pub fn expire_visit(&mut self) {
        if let Some((_, t)) = &mut self.last_visit {
            *t = t.checked_sub(SAME_VISIT).unwrap_or(*t);
        }
    }

    /// The meta pending for `key`, not yet flushed.
    pub fn pending_meta(&self, key: &MomentKey) -> Option<String> {
        self.pending.borrow().deltas.get(key)?.meta.clone()
    }

    /// A subject known, with nothing counted: its row exists after the
    /// next flush.
    pub fn touch(&mut self, key: MomentKey) {
        self.delta(key);
    }

    /// `patch`'s keys over the subject's pending meta (the flush merges
    /// them over the row's the same way).
    pub(crate) fn set_meta(&mut self, key: MomentKey, patch: String) {
        let mut d = self.delta(key);
        d.meta = Some(match &d.meta {
            Some(m) => merge_meta(m, &patch),
            None => patch,
        });
    }

    /// Signals a plugin adds (`kawoosh.remember`), and what a kind
    /// carries besides.
    pub fn add(
        &mut self,
        key: MomentKey,
        visits: i64,
        edits: i64,
        yanks: i64,
        dwell_ms: i64,
        meta: Option<String>,
    ) {
        if visits > 0 {
            self.pending.borrow_mut().ring.push(RingRow {
                at: now(),
                key: key.clone(),
            });
        }
        {
            let mut d = self.delta(key.clone());
            d.visits += visits;
            d.edits += edits;
            d.yanks += yanks;
            d.dwell_ms += dwell_ms;
        }
        if let Some(m) = meta {
            self.set_meta(key, m);
        }
    }

    /// A text taken (round two): its row, flushed at once by the tick.
    pub fn text(&mut self, key: MomentKey, bytes: Vec<u8>, meta: String) {
        let mut d = self.delta(key);
        d.text = Some(bytes);
        d.meta = Some(meta);
    }

    /// The pending deltas and ring rows forgotten for `key` — after a
    /// forget, so a flush does not bring the row back.
    fn drop_pending(&mut self, key: &MomentKey) {
        let mut p = self.pending.borrow_mut();
        p.deltas.remove(key);
        p.ring.retain(|r| r.key != *key);
    }
}

/// A text's moment key: its bytes' hash, under no workspace — a yank
/// is a yank anywhere.
pub fn text_key(text: &str) -> MomentKey {
    MomentKey::new("text", &blake3::hash(text.as_bytes()).to_hex(), "")
}

/// A text row's meta: how it came and where from.
fn text_meta(m: &kawoosh_editor::Moment) -> String {
    serde_json::json!({
        "took": m.took.word(),
        "linewise": m.linewise,
        "from": m.from,
    })
    .to_string()
}

fn took_of(word: &str) -> kawoosh_editor::Took {
    use kawoosh_editor::Took;
    match word {
        "delete" => Took::Delete,
        "change" => Took::Change,
        "clipboard" => Took::Clipboard,
        _ => Took::Yank,
    }
}

/// The repositories whose root is a workspace when no `.kawoosh` says.
const REPOSITORY_MARKERS: [&str; 3] = [".git", ".jj", ".hg"];

/// Decision 2's workspace column: the outermost directory at or above
/// `dir` with a `.kawoosh` in it; else the nearest that is a
/// repository's root (docs/design/workspaces.md Decision 4), so a
/// project without a `.kawoosh` has pins of its own; else nothing, as
/// on a host, whose directories are not looked through for it here —
/// [`Kawoosh::workspace_of`] looks through those `memory.hosts` names.
pub fn workspace_of(dir: &Path) -> String {
    if kawoosh_systems::fs::domain_of(dir).is_some() {
        return String::new();
    }
    dir.ancestors()
        .filter(|d| d.join(crate::settings::PROJECT_DIR).is_dir())
        .last()
        .or_else(|| {
            dir.ancestors()
                .find(|d| REPOSITORY_MARKERS.iter().any(|m| d.join(m).exists()))
        })
        .map(|d| d.display().to_string())
        .unwrap_or_default()
}

/// [`workspace_of`] on a host, asked of it: a stat per marker per
/// directory up to its root, each held for a moment (`fs::new_moment`).
/// A domain not connected answers none, and so has no workspace yet.
pub fn host_workspace_of(dir: &Path) -> String {
    use kawoosh_systems::fs;
    let mut chain = Vec::new();
    let mut at = Some(dir.to_path_buf());
    while let Some(d) = at {
        // `box:~`'s parent is not on the host: the walk stops there.
        at = fs::parent(&d).filter(|p| fs::domain_of(p).is_some());
        chain.push(d);
    }
    let has = |d: &Path, m: &str, dir: bool| {
        let p = fs::join(d, Path::new(m));
        if dir { fs::is_dir(&p) } else { fs::exists(&p) }
    };
    // The chain runs up from `dir`: its outermost is its last.
    chain
        .iter()
        .rev()
        .find(|d| has(d, crate::settings::PROJECT_DIR, true))
        .or_else(|| {
            chain
                .iter()
                .find(|d| REPOSITORY_MARKERS.iter().any(|m| has(d, m, false)))
        })
        .map(|d| d.display().to_string())
        .unwrap_or_default()
}

/// The domains whose directories are looked through for a workspace
/// (`memory.hosts`), as here: a WSL distro's projects, an ssh host's.
pub const HOSTS: &str = "memory.hosts";

impl Kawoosh {
    /// Whether `dir` is on a host `memory.hosts` names, connected — so
    /// asking it where its project is can be answered.
    fn looks_through(&self, dir: &Path) -> bool {
        let Some((name, _)) = kawoosh_systems::fs::domain_of(dir) else {
            return false;
        };
        let named = match self.ed.settings.get(HOSTS) {
            Some(kawoosh_editor::Setting::List(l)) => l.iter().any(|x| x.as_str() == Some(name)),
            _ => false,
        };
        named && kawoosh_doc::fs::remote(dir).is_some_and(|r| r.is_ok())
    }

    /// The workspace `dir` is in ([`workspace_of`]), a host's looked
    /// through when `memory.hosts` names it (docs/design/workspaces.md
    /// Decision 15).
    pub(crate) fn workspace_of(&self, dir: &Path) -> String {
        if self.looks_through(dir) {
            host_workspace_of(dir)
        } else {
            workspace_of(dir)
        }
    }

    /// The moment key a buffer is the subject of: its file, or its
    /// scratch number once it has one. Buffers with neither — a
    /// `*messages*`, a scratch nobody typed in — are nobody's moment.
    pub(crate) fn subject_of(&self, id: BufferId) -> Option<MomentKey> {
        let b = self.ed.buffers.get(id)?;
        // A private buffer is nobody's moment (docs/design/secrets.md).
        if self.ed.is_field_buffer(id) || b.private {
            return None;
        }
        let ws = self.moments.workspace.1.clone();
        if let Some(p) = &b.path {
            return Some(MomentKey::new(
                "file",
                &self.resolve(p).display().to_string(),
                &ws,
            ));
        }
        let n = self.histories.scratch_of(id)?;
        Some(MomentKey::new(
            "scratch",
            &crate::history::scratch_key(n),
            &ws,
        ))
    }

    /// The buffer a moment's subject is open in, if any.
    pub(crate) fn buffer_of_subject(&self, key: &MomentKey) -> Option<BufferId> {
        match key.kind.as_str() {
            "file" => self.ed.buffer_at(Path::new(&key.subject)),
            "scratch" => {
                let n: u64 = key.subject.strip_prefix("scratch:")?.parse().ok()?;
                self.ed
                    .buffers
                    .keys()
                    .find(|id| self.histories.scratch_of(*id) == Some(n))
            }
            _ => None,
        }
    }

    /// The workspace the memory files moments under, as the working
    /// directory says now.
    /// A host's is asked again when it comes to be looked through — its
    /// domain connected, or named in `memory.hosts` — or stops being.
    pub(crate) fn note_workspace(&mut self) {
        let looked = self.looks_through(&self.cwd);
        let (seen, was) = &self.moments.workspace.0;
        if *seen != self.cwd || *was != looked {
            let ws = self.workspace_of(&self.cwd);
            self.moments.workspace = ((self.cwd.clone(), looked), ws);
        }
    }

    /// Once a frame, after the histories: the signals of the frame,
    /// and a flush when the memory has been still for [`QUIET`].
    pub fn sync_moments(&mut self, force: bool) {
        let now = Instant::now();
        self.note_workspace();
        // The focused pane's buffer: a visit when its subject is not
        // the one the keyboard last attended — a pane onto another
        // file, not the keyboard back from a picker, the dock or the
        // memory pane to the file it left.
        let focused = self.layout.focused();
        let current = self.view_of(focused).map(|v| self.ed.views[v].buffer);
        let subject = current.and_then(|b| self.subject_of(b).map(|k| (b, k)));
        if let Some((b, key)) = subject
            && self.moments.attended.as_ref().map(|(_, k)| k) != Some(&key)
        {
            // Leaving a file: its caret line is the row's meta.
            if let Some((old, old_key)) = self.moments.attended.take()
                && old_key.kind == "file"
                && let Some(meta) = self.line_meta(old)
            {
                self.moments.set_meta(old_key, meta);
            }
            self.moments.attended = Some((b, key.clone()));
            let meta = (key.kind == "file").then(|| self.line_meta(b)).flatten();
            self.moments.visit(key.clone());
            if let Some(meta) = meta {
                self.moments.set_meta(key, meta);
            }
        }
        // Edits: the focused buffer's undo states since last counted
        // (the root, made with the first edit, is not one).
        if let Some(b) = current {
            let states = self.ed.history_key(b).0;
            let seen = self.moments.states_seen.insert(b, states).unwrap_or(states);
            let made = states.saturating_sub(seen.max(1));
            if states > seen
                && made > 0
                && let Some(key) = self.subject_of(b)
            {
                self.moments.delta(key).edits += made as i64;
            }
        }
        // The working memory moved: a new head is a text attended
        // (a `text` row, its bytes written once, at once) and a yank
        // of the buffer it came from. A text that may not be written
        // — over [`TEXT_MAX`], or `memory.text.max_mb` at 0 — has no
        // row at all: not its hash, not where it came from (Decision
        // 4's "nothing I copied is on disk"); one the store knows
        // already is attended again.
        if self.ed.memory.version != self.moments.memory_seen {
            self.moments.memory_seen = self.ed.memory.version;
            let head = self.ed.memory.head().cloned();
            let seen = head.as_ref().map(|m| (text_key(&m.text).subject, m.at));
            // A secret is nobody's moment — not its hash, not a yank of
            // the buffer it came from (docs/design/secrets.md) — and the
            // head it covered for a moment is not attended again when
            // it goes.
            let secret = head.as_ref().is_some_and(|m| m.secret);
            if !secret && seen != self.moments.head_seen {
                self.moments.head_seen = seen;
                if let Some(m) = &head {
                    if let Some(o) = &m.origin
                        && let Some(key) = self.subject_of(o.buffer)
                    {
                        self.moments.delta(key).yanks += 1;
                    }
                    let key = text_key(&m.text);
                    let known = self
                        .store
                        .as_ref()
                        .is_some_and(|s| s.moment(&key).is_some());
                    // What the clipboard held when kawoosh looked is not
                    // written until something puts it (`Took::Seen`).
                    let write = self.max_bytes(TEXT_MAX_MB, None).is_some()
                        && m.text.len() <= TEXT_MAX
                        && m.took != kawoosh_editor::Took::Seen;
                    if known {
                        self.moments.visit(key);
                    } else if write {
                        self.moments.visit(key.clone());
                        self.moments
                            .text(key, m.text.as_bytes().to_vec(), text_meta(m));
                    }
                }
            }
        }
        self.count_dwell();
        if self.store.is_none() {
            return;
        }
        if !self.moments.swept {
            self.moments.swept = true;
            self.age_moments();
        }
        let Some(since) = self.moments.dirty_since else {
            return;
        };
        let text_pending = self
            .moments
            .pending
            .borrow()
            .deltas
            .values()
            .any(|d| d.text.is_some());
        let eventful = self.moments.eventful;
        let quiet = eventful && now.duration_since(self.moments.changed_at) >= self.moments.quiet;
        let lagging = now.duration_since(since) >= LAG;
        if force || quiet || lagging || text_pending {
            self.flush_moments();
        } else if eventful {
            self.moments
                .alarm
                .set(self.moments.changed_at + self.moments.quiet);
        }
    }

    /// Dwell since it was last counted: while the window has the
    /// keyboard and it was used within `memory.idle_secs` — to the
    /// focused buffer's subject, or to a terminal pane's tool when it
    /// is a tool's. Counted from the time, not the frames: an idle
    /// window draws none, and the interval up to the idle guard's end
    /// is counted whenever the next count comes (a frame, a flush).
    /// Losing or gaining the keyboard brings a frame, so an interval
    /// the window had it at both ends had it throughout.
    fn count_dwell(&mut self) {
        let now = Instant::now();
        let since = std::mem::replace(&mut self.moments.last_tick, now);
        let focused_now = self.moments.window_focused;
        let was = std::mem::replace(&mut self.moments.focused_at_tick, focused_now);
        if !(was && focused_now) {
            return;
        }
        let idle = self
            .ed
            .settings
            .int(IDLE_SECS)
            .filter(|s| *s > 0)
            .map(|s| Duration::from_secs(s as u64))
            .unwrap_or(Duration::from_secs(60));
        let until = now.min(self.moments.last_input + idle);
        let ms = until.saturating_duration_since(since).as_millis() as i64;
        if ms == 0 {
            return;
        }
        let pane = self.layout.focused();
        let key = self
            .view_of(pane)
            .map(|v| self.ed.views[v].buffer)
            .and_then(|b| self.subject_of(b))
            .or_else(|| self.tool_of_pane(pane));
        if let Some(key) = key {
            self.moments.dwell(key, ms);
        }
    }

    /// The caret line of buffer `id` as a file row's meta, from the
    /// view showing it or where it was left.
    fn line_meta(&self, id: BufferId) -> Option<String> {
        let b = self.ed.buffers.get(id)?;
        let head = self
            .ed
            .views
            .values()
            .find(|v| v.buffer == id)
            .map(|v| v.sels.primary().head)
            .or_else(|| self.last_pos.get(&id).map(|(s, _, _)| s.primary().head))?;
        Some(format!("{{\"line\":{}}}", b.line_of(head)))
    }

    /// The deltas and the ring into the store, whole or nothing; kept
    /// for the next tick when the store was busy. Then the caps.
    pub fn flush_moments(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.flush_replay_state();
        // The completions accepted since, in one transaction of their
        // own (completion.md, the round-1 review): never a write per key.
        self.flush_completion_accepts(&store);
        // The dwell up to now, which no frame may have counted.
        self.count_dwell();
        if self.moments.pending.borrow().deltas.is_empty()
            && self.moments.pending.borrow().ring.is_empty()
        {
            self.moments.dirty_since = self.moments.pending_replay.as_ref().map(|_| Instant::now());
            self.moments.eventful = false;
            return;
        }
        // A file row's meta is its caret line as of now, for the open
        // ones; a text over the cap is not written.
        let keys: Vec<MomentKey> = self
            .moments
            .pending
            .borrow()
            .deltas
            .keys()
            .cloned()
            .collect();
        for k in keys {
            if k.kind == "file"
                && let Some(id) = self.buffer_of_subject(&k)
                && let Some(meta) = self.line_meta(id)
            {
                self.moments.set_meta(k, meta);
            }
        }
        let (deltas, ring): (Vec<(MomentKey, MomentDelta)>, Vec<RingRow>) = {
            let p = self.moments.pending.borrow();
            (
                p.deltas
                    .iter()
                    .map(|(k, d)| (k.clone(), d.clone()))
                    .collect(),
                p.ring.clone(),
            )
        };
        let texts = deltas.iter().any(|(_, d)| d.text.is_some());
        match store.flush_moments(&deltas, &ring, RECENT_MAX) {
            Ok(made) => {
                // Cleared only now, after the upsert returned: nothing
                // is dropped and nothing doubled.
                let mut p = self.moments.pending.borrow_mut();
                p.deltas.clear();
                p.ring.clear();
                drop(p);
                self.moments.dirty_since =
                    self.moments.pending_replay.as_ref().map(|_| Instant::now());
                self.moments.eventful = false;
                self.moments.changed += 1;
                // The caps are looked at when something could have
                // crossed one: a row made, a text written, a history
                // saved since the last look. A flush of dwell and
                // visits to rows the store has crosses none, and the
                // look costs reading every row and weighing every
                // history — ten milliseconds a second on a store of
                // ten megabytes (Decision 4).
                if made > 0 || texts || self.histories.changed != self.moments.evicted_at {
                    self.evict_moments();
                }
            }
            Err(e) => {
                log::debug!("memory: flush kept for later: {e}");
                self.moments.alarm.set(Instant::now() + self.moments.quiet);
            }
        }
    }

    /// Days a row may go unattended; `None` for never. The histories'
    /// key is read when the memory's is not set (Decision 6).
    fn keep_days(&self, key: &'static str, legacy: Option<&'static str>) -> Option<u64> {
        let v = match legacy {
            Some(old)
                if self
                    .ed
                    .settings
                    .source_of(key)
                    .is_none_or(|(l, _)| l == Layer::Default)
                    && self.ed.settings.int(old).is_some() =>
            {
                self.ed.settings.int(old)
            }
            _ => self.ed.settings.int(key),
        };
        match v {
            Some(d) if d > 0 => Some(d as u64),
            _ => None,
        }
    }

    /// The most the store may weigh; `None` for no cap.
    fn max_bytes(&self, key: &'static str, legacy: Option<&'static str>) -> Option<usize> {
        let v = match legacy {
            Some(old)
                if self
                    .ed
                    .settings
                    .source_of(key)
                    .is_none_or(|(l, _)| l == Layer::Default)
                    && self.ed.settings.int(old).is_some() =>
            {
                self.ed.settings.int(old)
            }
            _ => self.ed.settings.int(key),
        };
        match v {
            Some(mb) if mb > 0 => Some(mb as usize * (1 << 20)),
            _ => None,
        }
    }

    /// Rows unattended for `memory.keep_days` (texts, `memory.text.keep_days`)
    /// go at the first frame of a launch — a hidden buffer holding one
    /// with it; a row on show, pinned or with unsaved text stays.
    pub(crate) fn age_moments(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let days = self.keep_days(KEEP_DAYS, Some(LEGACY_KEEP_DAYS));
        let text_days = self.keep_days(TEXT_KEEP_DAYS, None);
        let t = now();
        let (mut dropped, mut texts) = (0, 0);
        for r in store.moments(&MomentQuery::default()) {
            let text = r.key.kind == "text";
            let limit = if text {
                text_days
            } else {
                match (days, keep_days_for(&r.key.kind)) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            };
            let Some(d) = limit else { continue };
            if r.last_at >= t - (d * 86_400) as i64 {
                continue;
            }
            if self.forget_moment_row(&r, true) {
                if text {
                    texts += 1;
                } else {
                    dropped += 1;
                }
            }
        }
        let mut said = Vec::new();
        if dropped > 0 {
            said.push(format!(
                "{dropped} moment{} unattended for {} days ({KEEP_DAYS})",
                if dropped == 1 { "" } else { "s" },
                days.unwrap_or(0)
            ));
        }
        if texts > 0 {
            said.push(format!(
                "{texts} text{} unattended for {} days ({TEXT_KEEP_DAYS})",
                if texts == 1 { "" } else { "s" },
                text_days.unwrap_or(0)
            ));
        }
        if !said.is_empty() {
            self.notify(Level::Info, format!("forgotten: {}", said.join("; ")));
        }
        self.evict_moments();
    }

    /// Past a kind's rows, past `memory.text.max_mb` for the texts, or
    /// past `memory.max_mb` for the store as a whole (the histories
    /// counted), the lowest-scored unheld rows go first.
    pub fn evict_moments(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.moments.evicted_at = self.histories.changed;
        // The caps by their sums first — a count a kind off the index,
        // the texts' bytes, the store's — and the rows read and scored
        // only when one is over: a look that finds nothing over, the
        // usual one, costs a few index reads, not every row and every
        // history's weight (Decision 4).
        let kinds_over = store
            .kind_counts()
            .iter()
            .any(|(kind, n)| *n > cap_for(kind));
        let texts_over = self
            .max_bytes(TEXT_MAX_MB, None)
            .is_some_and(|cap| store.text_bytes() > cap);
        let store_over = self
            .max_bytes(MAX_MB, Some(LEGACY_MAX_MB))
            .is_some_and(|cap| store.moments_bytes() + self.histories_bytes(&store) > cap);
        if !store_over {
            self.moments.drafts_over_cap = false;
        }
        if !kinds_over && !texts_over && !store_over {
            return;
        }
        let t = now();
        let mut rows = store.moments(&MomentQuery::default());
        if rows.is_empty() {
            return;
        }
        // Lowest score first; among equals the longest unattended.
        rows.sort_by(|a, b| {
            score(a, t)
                .partial_cmp(&score(b, t))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.last_at.cmp(&b.last_at))
        });
        let mut evicted = 0;
        // Per kind.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for r in &rows {
            *counts.entry(r.key.kind.clone()).or_default() += 1;
        }
        let mut gone: Vec<usize> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let n = counts[&r.key.kind];
            if n <= cap_for(&r.key.kind) {
                continue;
            }
            if self.forget_moment_row(r, false) {
                *counts.get_mut(&r.key.kind).unwrap() -= 1;
                gone.push(i);
                evicted += 1;
            }
        }
        // The texts' bytes.
        if let Some(cap) = self.max_bytes(TEXT_MAX_MB, None) {
            let mut total = store.text_bytes();
            for (i, r) in rows.iter().enumerate() {
                if total <= cap {
                    break;
                }
                if r.key.kind != "text" || gone.contains(&i) {
                    continue;
                }
                if self.forget_moment_row(r, false) {
                    total = total.saturating_sub(r.text_len.unwrap_or(0));
                    gone.push(i);
                    evicted += 1;
                }
            }
        }
        // The store as a whole.
        if let Some(cap) = self.max_bytes(MAX_MB, Some(LEGACY_MAX_MB)) {
            let mut total = store.moments_bytes() + self.histories_bytes(&store);
            let mut sizes = HashMap::new();
            let mut drafts = 0;
            for h in store.history_rows() {
                if !h.clean {
                    drafts += h.bytes;
                }
                sizes.insert(h.key, h.bytes);
            }
            if drafts > cap && !self.moments.drafts_over_cap {
                self.notify(
                    Level::Warn,
                    format!("Unsaved drafts exceed {MAX_MB}. All drafts kept. Review them with :memory files."),
                );
            }
            self.moments.drafts_over_cap = drafts > cap;
            for (i, r) in rows.iter().enumerate() {
                if total <= cap {
                    break;
                }
                if gone.contains(&i) {
                    continue;
                }
                let weight = r.text_len.unwrap_or(0)
                    + r.meta.len()
                    + r.key.subject.len()
                    + history_key_of(&r.key)
                        .and_then(|k| sizes.get(&k).copied())
                        .unwrap_or(0);
                if self.forget_moment_row(r, false) {
                    total = total.saturating_sub(weight);
                    gone.push(i);
                    evicted += 1;
                }
            }
        }
        if evicted > 0 {
            self.moments.changed += 1;
            self.moments.evicted += evicted;
            self.notify(
                Level::Debug,
                format!(
                    "{evicted} moment{} evicted: the memory was over its caps ({MAX_MB})",
                    if evicted == 1 { "" } else { "s" }
                ),
            );
        }
    }

    /// The histories' bytes: summed again only once a history was
    /// saved or dropped since the last sum.
    fn histories_bytes(&mut self, store: &kawoosh_systems::store::Store) -> usize {
        let stamp = self.histories.changed;
        match self.moments.histories_bytes {
            Some((at, bytes)) if at == stamp => bytes,
            _ => {
                let bytes = store.histories_bytes();
                self.moments.histories_bytes = Some((stamp, bytes));
                bytes
            }
        }
    }

    /// One row forgotten unless it is held: its ring rows and its
    /// history with it, and a hidden buffer holding a saved file
    /// closed when `close_hidden`. True when it went.
    fn forget_moment_row(&mut self, r: &MomentRow, close_hidden: bool) -> bool {
        let Some(store) = self.store.clone() else {
            return false;
        };
        // Pinned, a mark (docs/design/marks.md Decision 5) and a
        // language `:syntax` gave a file or a kind: held — but not a
        // file gone from this machine (a project deleted), which ages
        // out as any row.
        if r.pinned > 0
            || r.key.kind == crate::marks::KIND
            || r.key.kind == crate::suggestions::KIND
            || r.key.kind == crate::languages::SYNTAX_KIND && !crate::languages::syntax_gone(&r.key)
        {
            return false;
        }
        // The register's text is held.
        if r.key.kind == "text"
            && self
                .ed
                .memory
                .head()
                .is_some_and(|m| text_key(&m.text).subject == r.key.subject)
        {
            return false;
        }
        // Close a hidden, clean buffer only if the sweep actually
        // removed its row. Another window may have a draft there.
        let buffer = self.buffer_of_subject(&r.key);
        if let Some(id) = buffer
            && (!close_hidden || self.buffer_shown(id) || self.ed.buffers[id].modified)
        {
            return false;
        }
        match store.evict_moment(&r.key) {
            Ok(false) => false,
            Ok(true) => {
                if let Some(id) = buffer {
                    self.ed.remove_buffer(id);
                    self.histories.forget(id);
                }
                self.moments.drop_pending(&r.key);
                self.histories.changed += 1;
                self.moments.changed += 1;
                true
            }
            Err(e) => {
                log::warn!("memory {}: {e}", r.key.subject);
                false
            }
        }
    }

    /// `x` in the pane, `:memory forget`, `kawoosh.forget`: the row
    /// goes whatever holds it — a buffer holding its draft is reverted,
    /// as `:history drop` did. Says why not.
    pub(crate) fn forget_moment(&mut self, key: &MomentKey) -> Result<String, String> {
        let dismissal = key.kind == crate::suggestions::KIND && key.workspace.is_empty();
        let store = self.store.clone();
        if store.is_none() && !dismissal {
            return Err("no store".into());
        }
        let known = store.as_ref().is_some_and(|s| s.moment(key).is_some())
            || self.moments.pending.borrow().deltas.contains_key(key);
        if !known {
            return Err(format!("no {} moment {}", key.kind, key.subject));
        }
        let mut reverted = false;
        if let Some(id) = self.buffer_of_subject(key)
            && self.histories.has_row(id)
        {
            self.discard(id);
            reverted = true;
        }
        if key.kind == "text" {
            self.forget_text_moment(key);
        }
        if key.kind == crate::marks::KIND {
            self.marks.drop(&key.subject);
        }
        if let Some(store) = store {
            store
                .forget_moment(key)
                .map_err(|e| format!("{}: {e}", key.subject))?;
        }
        if dismissal && self.dismissed_downloads.remove(&key.subject) {
            self.lsp_installs.reconsider_updates();
        }
        self.moments.drop_pending(key);
        self.moments.changed += 1;
        self.histories.changed += 1;
        Ok(if reverted {
            format!("{} forgotten, its buffer reverted", key.subject)
        } else {
            format!("{} forgotten", key.subject)
        })
    }

    /// A text moment forgotten from the working memory too.
    fn forget_text_moment(&mut self, key: &MomentKey) {
        let at = self
            .ed
            .memory
            .moments()
            .iter()
            .position(|m| text_key(&m.text).subject == key.subject);
        if let Some(i) = at {
            self.ed.memory.forget(i);
        }
        self.settle_memory();
    }

    /// The working memory as it stands taken as seen: what moved it
    /// was not a text taken — a forget, a recall, the seed at launch —
    /// so the next tick counts no yank for it.
    pub(crate) fn settle_memory(&mut self) {
        self.moments.memory_seen = self.ed.memory.version;
        self.moments.head_seen = self
            .ed
            .memory
            .head()
            .map(|m| (text_key(&m.text).subject, m.at));
    }

    /// A text recalled to the register (the pane's `y` and `⏎`,
    /// `kawoosh.recall`): the text attended again, its origin's yanks
    /// left alone.
    pub(crate) fn note_recall(&mut self) {
        if let Some(m) = self.ed.memory.head() {
            let key = text_key(&m.text);
            let known = self
                .store
                .as_ref()
                .is_some_and(|s| s.moment(&key).is_some());
            if known {
                self.moments.visit(key);
            }
        }
        self.settle_memory();
    }

    /// At the store's open: the working memory seeded with the `text`
    /// rows, oldest first, so the register's past survives a restart.
    /// Bounded by what the store holds (a hundred rows under
    /// `memory.text.max_mb`), which is what the memory held in RAM
    /// before.
    pub(crate) fn seed_texts(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        if !self.ed.memory.is_empty() {
            return;
        }
        let rows = store.moments(&MomentQuery {
            kind: Some("text"),
            limit: kawoosh_editor::MEMORY_MAX,
            ..Default::default()
        });
        let t = now();
        for r in rows.into_iter().rev() {
            let Some(bytes) = store.moment_text(&r.key) else {
                continue;
            };
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            let meta: serde_json::Value = serde_json::from_str(&r.meta).unwrap_or_default();
            let age = Duration::from_secs((t - r.last_at).max(0) as u64);
            self.ed.memory.remember(kawoosh_editor::Moment {
                text,
                linewise: meta
                    .get("linewise")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                took: took_of(meta.get("took").and_then(|v| v.as_str()).unwrap_or("yank")),
                origin: None,
                from: meta
                    .get("from")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                at: Instant::now().checked_sub(age).unwrap_or_else(Instant::now),
                secret: false,
            });
        }
        self.settle_memory();
    }

    /// `:memory clear[!]`: every moment, ring row and history goes and
    /// the db is vacuumed; a buffer holding a draft keeps it unless `!`,
    /// which reverts it.
    pub(crate) fn clear_moments(&mut self, bang: bool) {
        let Some(store) = self.store.clone() else {
            return;
        };
        // The store is the truth: what is pending goes in first, so
        // a draft written a moment ago is a row to keep or revert.
        self.flush_moments();
        let (mut gone, mut kept) = (0, 0);
        let rows = store.moments(&MomentQuery::default());
        for r in &rows {
            match self.buffer_of_subject(&r.key) {
                Some(id) if self.histories.has_row(id) && self.ed.buffers[id].modified => {
                    if bang {
                        self.discard(id);
                    } else {
                        kept += 1;
                        continue;
                    }
                }
                _ => {}
            }
            if store.forget_moment(&r.key).is_ok() {
                self.moments.drop_pending(&r.key);
                gone += 1;
            }
        }
        if kept == 0 {
            let _ = store.clear_moments();
            let mut p = self.moments.pending.borrow_mut();
            p.deltas.clear();
            p.ring.clear();
        }
        self.load_dismissals();
        if let Err(e) = store.vacuum() {
            log::warn!("vacuum: {e}");
        }
        self.moments.changed += 1;
        self.histories.changed += 1;
        self.ed.message = match kept {
            0 => format!(
                "{gone} moment{} forgotten, db vacuumed",
                if gone == 1 { "" } else { "s" }
            ),
            _ => format!(
                "{gone} moment{} forgotten, {kept} with unsaved changes kept \
                 (:memory clear! reverts them), db vacuumed",
                if gone == 1 { "" } else { "s" }
            ),
        };
    }

    pub(crate) fn dismissal_rows(&self) -> Result<Vec<MomentRow>, String> {
        let query = crate::suggestions::dismissals();
        let mut rows = self
            .store
            .as_ref()
            .map(|store| store.try_moments(&query))
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        fold_pending(&mut rows, &self.moments.pending.borrow(), &query);
        Ok(rows)
    }

    /// Refresh other windows' changes without losing unflushed choices
    /// or interpreting a failed read as a reset.
    pub(crate) fn load_dismissals(&mut self) {
        let Ok(rows) = self.dismissal_rows() else {
            return;
        };
        let keys = rows.into_iter().map(|row| row.key.subject).collect();
        if self.dismissed_downloads != keys {
            self.dismissed_downloads = keys;
            self.moments.changed += 1;
            self.lsp_installs.reconsider_updates();
        }
    }

    /// The rows a query names, with what is pending folded in for the
    /// subjects that have a delta — so a file opened a moment ago is
    /// listed before the flush.
    pub(crate) fn moment_rows(&self, q: &MomentQuery<'_>) -> Vec<MomentRow> {
        let mut rows = self
            .store
            .as_ref()
            .map(|s| s.moments(q))
            .unwrap_or_default();
        fold_pending(&mut rows, &self.moments.pending.borrow(), q);
        rows
    }

    /// The ring, newest first, the pending rows first; under
    /// `workspace`, the rows made there and the texts (a text is under
    /// none).
    pub(crate) fn recent_rows(&self, limit: usize, workspace: Option<&str>) -> Vec<RingRow> {
        let mut out: Vec<RingRow> = self
            .moments
            .pending
            .borrow()
            .ring
            .iter()
            .rev()
            .cloned()
            .collect();
        if let Some(store) = &self.store {
            out.extend(store.recent(if workspace.is_some() {
                RECENT_MAX
            } else {
                limit
            }));
        }
        if let Some(ws) = workspace {
            out.retain(|r| r.key.workspace == ws || r.key.kind == "text");
        }
        if limit > 0 {
            out.truncate(limit);
        }
        out
    }

    /// A moment key from a kind and a subject as Lua or a command line
    /// spells it: a file's path resolved against the cwd, under the
    /// current workspace (a text and a syntax under none; a syntax's
    /// path resolved, its `*.EXT` as it is).
    pub(crate) fn moment_key(&self, kind: &str, subject: &str) -> MomentKey {
        match kind {
            crate::languages::SYNTAX_KIND => {
                let subject =
                    if subject.contains(std::path::MAIN_SEPARATOR) || subject.contains('/') {
                        self.resolve(Path::new(subject)).display().to_string()
                    } else {
                        subject.to_string()
                    };
                MomentKey::new(kind, &subject, "")
            }
            "file" => MomentKey::new(
                kind,
                &self.resolve(Path::new(subject)).display().to_string(),
                self.moments.workspace(),
            ),
            "text" | crate::suggestions::KIND => MomentKey::new(kind, subject, ""),
            _ => MomentKey::new(kind, subject, self.moments.workspace()),
        }
    }

    /// The user's word on a row (memory.md Decision 5): pinned, with
    /// the next ordinal — exempt from eviction, first in the picker,
    /// listed by `:memory pins` in this order — or unpinned. A subject
    /// with no row yet gets one first.
    pub(crate) fn pin_moment(&mut self, key: &MomentKey, on: bool) -> Result<String, String> {
        let Some(store) = self.store.clone() else {
            return Err("no store: pins need one".into());
        };
        if store.moment(key).is_none() {
            if !on {
                return Err(format!("no {} moment {}", key.kind, key.subject));
            }
            self.moments.touch(key.clone());
            self.flush_moments();
            if store.moment(key).is_none() {
                return Err(format!("{}: could not be remembered", key.subject));
            }
        }
        let ordinal = if on {
            store
                .moments(&MomentQuery {
                    pinned: true,
                    ..Default::default()
                })
                .iter()
                .map(|r| r.pinned)
                .max()
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        store
            .set_pinned(key, ordinal)
            .map_err(|e| format!("{}: {e}", key.subject))?;
        self.moments.changed += 1;
        Ok(if on {
            format!("{} pinned #{ordinal}", key.subject)
        } else {
            format!("{} unpinned", key.subject)
        })
    }

    /// A pin moved among its workspace's pins: the ordinals they hold
    /// dealt out again in the new order, so another workspace's pins
    /// keep theirs and `<A-N>` opens the one now Nth.
    pub(crate) fn move_pin(&mut self, key: &MomentKey, to: PinPlace) -> Result<String, String> {
        let Some(store) = self.store.clone() else {
            return Err("no store: pins need one".into());
        };
        let mut pins = self.pins_in(Some(&key.workspace));
        let Some(from) = pins.iter().position(|r| r.key == *key) else {
            return Err(format!("{} is not pinned", key.subject));
        };
        let ordinals: Vec<i64> = pins.iter().map(|r| r.pinned).collect();
        let place = match to {
            PinPlace::Up(n) => from.saturating_sub(n),
            PinPlace::Down(n) => from.saturating_add(n),
            PinPlace::At(n) => n.saturating_sub(1),
        }
        .min(pins.len() - 1);
        let row = pins.remove(from);
        pins.insert(place, row);
        let changed: Vec<(&MomentKey, i64)> = pins
            .iter()
            .zip(ordinals)
            .filter(|(r, o)| r.pinned != *o)
            .map(|(r, o)| (&r.key, o))
            .collect();
        store
            .set_pins(&changed)
            .map_err(|e| format!("{}: {e}", key.subject))?;
        self.moments.changed += 1;
        Ok(format!(
            "{} pin {} of {}",
            key.subject,
            place + 1,
            pins.len()
        ))
    }

    /// The workspace's pins, in pin order (Decision 5: harpoon is
    /// per project).
    pub(crate) fn pins(&self) -> Vec<MomentRow> {
        self.pins_in(Some(self.moments.workspace()))
    }

    /// The pins made under `workspace`, every workspace's for none, in
    /// pin order.
    pub(crate) fn pins_in(&self, workspace: Option<&str>) -> Vec<MomentRow> {
        self.store
            .as_ref()
            .map(|s| {
                s.moments(&MomentQuery {
                    pinned: true,
                    workspace,
                    ..Default::default()
                })
            })
            .unwrap_or_default()
    }

    pub(crate) fn remember_replay_state(&mut self, line: Option<&str>) {
        let Some(store) = &self.store else { return };
        let submitted = match self.store_path.as_deref() {
            Some(path) => match store.reserve_replay_order(path) {
                Ok(n) => n,
                Err(e) => {
                    log::warn!("replay order: {e}");
                    self.moments.pending_replay = None;
                    if let Err(e) = kawoosh_systems::store::Store::block_unordered_replay(path) {
                        log::warn!("replay block: {e}");
                        // Neither sidecar can be written. Invalidate a committed
                        // public token if SQLite itself is still available.
                        let _ = store.set("prompt", "replay-token", "");
                    }
                    return;
                }
            },
            None => store
                .replay_token()
                .unwrap_or_default()
                .order
                .saturating_add(1),
        };
        self.moments.pending_replay = Some(PendingReplay {
            submitted,
            digest: line.filter(|s| s.len() <= LINE_MAX).map(command_digest),
        });
        self.flush_replay_state();
    }

    fn flush_replay_state(&mut self) {
        if let Some(store) = &self.store
            && let Some(p) = &self.moments.pending_replay
        {
            if store
                .set_command_replay(p.submitted, p.digest.as_deref())
                .is_ok()
            {
                self.moments.pending_replay = None;
            } else {
                self.moments.dirty_since.get_or_insert(Instant::now());
                self.moments.alarm.set(Instant::now() + LAG);
            }
        }
    }

    /// A line submitted at the `:` or `/` prompt: a `command` or
    /// `search` row, one visit — what `<Up>` walks. A line past
    /// [`LINE_MAX`] is not remembered.
    pub(crate) fn remember_prompt_line(&mut self, kind: kawoosh_editor::Prompt, line: &str) {
        if line.len() > LINE_MAX {
            return;
        }
        let kind = match kind {
            kawoosh_editor::Prompt::Command => "command",
            kawoosh_editor::Prompt::Search { .. }
            | kawoosh_editor::Prompt::Select { .. }
            | kawoosh_editor::Prompt::Build
            | kawoosh_editor::Prompt::Align => "search",
        };
        let ws = self.moments.workspace.1.clone();
        self.moments.visit(MomentKey::new(kind, line, &ws));
    }

    /// At the store's open: the prompt histories seeded from the
    /// `command` and `search` rows, oldest first, so `<Up>` walks them
    /// as it walked the session's. The ring says the order within a
    /// second (a row's `last_at` cannot); what is older than the ring
    /// follows by `last_at`.
    pub(crate) fn seed_prompt_histories(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let seed_replay = self.ed.cmd_history.is_empty();
        let ring = store.recent(RECENT_MAX);
        for kind in ["command", "search"] {
            let cap = kawoosh_editor::HISTORY_CAP;
            let mut lines: Vec<String> = Vec::new();
            for r in ring.iter().filter(|r| r.key.kind == kind) {
                if !lines.contains(&r.key.subject) {
                    lines.push(r.key.subject.clone());
                }
            }
            for r in store.moments(&MomentQuery {
                kind: Some(kind),
                limit: cap,
                ..Default::default()
            }) {
                if !lines.contains(&r.key.subject) {
                    lines.push(r.key.subject);
                }
            }
            lines.truncate(cap);
            lines.reverse();
            let h = if kind == "command" {
                &mut self.ed.cmd_history
            } else {
                &mut self.ed.search_history
            };
            // What this run already typed stays newest.
            let typed = std::mem::take(h);
            lines.retain(|l| !typed.contains(l));
            lines.extend(typed);
            *h = lines;
        }
        // The marker is synchronous, history is batched. After a crash
        // or an out-of-order flush, never authorize a different command.
        if seed_replay {
            let token = store.replay_token();
            let committed = token.as_ref().map_or(0, |t| t.order);
            // A later command can be waiting for the SQLite writer. A
            // stale public token must not authorize replay in a new window.
            let unresolved = self.store_path.as_deref().is_some_and(|path| {
                kawoosh_systems::store::Store::latest_replay_order(path)
                    .map_or(true, |latest| latest > committed)
            });
            self.ed.last_command_private = unresolved
                || match token {
                    Some(token) => {
                        let history = &mut self.ed.cmd_history;
                        let latest = token.digest.and_then(|digest| {
                            history.iter().rposition(|s| command_digest(s) == digest)
                        });
                        if let Some(i) = latest {
                            let line = history.remove(i);
                            history.push(line);
                        }
                        latest.is_none()
                    }
                    None => store.get("prompt", "replay-blocked").as_deref() == Some("1"),
                };
        }
    }

    /// A key or a click: the idle guard's clock.
    pub(crate) fn note_input(&mut self) {
        self.moments.last_input = Instant::now();
    }

    /// The tool a terminal pane runs, as a moment key, if it is one's.
    fn tool_of_pane(&self, pane: crate::layout::PaneId) -> Option<MomentKey> {
        let t = self.term_of(pane)?;
        let name = self.terms.spawned.get(&t)?.tool.clone()?;
        Some(MomentKey::new("tool", &name, self.moments.workspace()))
    }

    /// A location jumped to (round four): a `location` row for
    /// `path:line`, visited, with where the jump came from (`from`: a
    /// listing's name, `definition`) and the line that named it.
    pub(crate) fn note_location(
        &mut self,
        path: &Path,
        line: Option<usize>,
        from: &str,
        message: &str,
    ) {
        let path = self.resolve(path).display().to_string();
        let subject = match line {
            Some(l) => format!("{path}:{l}"),
            None => path,
        };
        let key = MomentKey::new("location", &subject, self.moments.workspace());
        let message: String = message.trim().chars().take(MESSAGE_MAX).collect();
        self.moments.visit(key.clone());
        self.moments.set_meta(
            key,
            serde_json::json!({ "from": from, "message": message }).to_string(),
        );
    }

    /// A tool run or focused (round four): `:tool NAME`, a compile.
    pub(crate) fn note_tool(&mut self, name: &str, meta: serde_json::Value) {
        let key = MomentKey::new("tool", name, self.moments.workspace());
        self.moments.visit(key.clone());
        self.moments.set_meta(key, meta.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_score_halves_weekly_and_caps_dwell() {
        let row = |visits, edits, yanks, dwell_ms, days_ago: i64| MomentRow {
            key: MomentKey::new("file", "/x", ""),
            first_at: 0,
            last_at: 1_000_000 - days_ago * 86_400,
            visits,
            dwell_ms,
            edits,
            yanks,
            pinned: 0,
            meta: "{}".into(),
            text_len: None,
            text_head: None,
        };
        let t = 1_000_000;
        assert_eq!(score(&row(1, 0, 0, 0, 0), t), 1.0);
        assert_eq!(score(&row(1, 1, 1, 60_000, 0), t), 7.0);
        assert!((score(&row(100, 0, 0, 0, 7), t) - 50.0).abs() < 1e-9);
        // Sixty minutes of dwell count; a night's do not count more.
        assert_eq!(score(&row(0, 0, 0, 600 * 60_000, 0), t), 60.0);
        // A hundred visits a month ago score under seven today.
        assert!(score(&row(100, 0, 0, 0, 30), t) < score(&row(7, 0, 0, 0, 0), t));
    }

    #[test]
    fn caps_by_kind() {
        assert_eq!(cap_for("text"), 100);
        assert_eq!(cap_for("file"), 5000);
        assert_eq!(cap_for("dir.rename"), 500);
        assert_eq!(cap_for("scratch"), usize::MAX);
    }
}
