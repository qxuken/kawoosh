//! The memory as a pane of its own (`:memory`, `<leader>mm`), beside
//! the buffer the way the undo tree is, with kinds (memory.md Decision
//! 10): **texts** — every moment the engine remembers
//! (`Editor::memory`: what was yanked, deleted, changed away, or pasted
//! in from the clipboard), newest at the top, with how it came, the
//! buffer it came from and when, and under the rows the cursor's
//! moment as lines; **files** — every file and scratch attended, with
//! its signals (visits, dwell, edits, yanks), whether a draft hangs off
//! it and how big, and under the rows the cursor's row against the
//! disk as a diff (what the `:history` pane was); **recent** — the ring,
//! one row per transition, newest at the top, so a morning reads as a
//! list; **commands**, **searches**, **pins**, **all**. `<Tab>` cycles
//! them; `:memory files` opens on one. `/` filters the view: a field
//! of the editor's in the pane (`memory/q`, the fact `field:memory/q`
//! while it has the keys) whose line narrows the rows as it is typed,
//! fzy's scoring over each row's text — a text's first line and where
//! it came from, a file's name and path, a command's line, a
//! location's line — best first; `<CR>` there takes the cursor's row
//! (`list open`), `<Esc>` twice hands the keys back with the filter
//! kept, `<Esc>` in the pane clears it, and so does closing the pane
//! (`memory filter [QUERY]`, `memory filter clear`). The views list
//! under a scope, `memory.scope` (memory.md Decision 11): the
//! workspace's — the rows made under the focused tab's project root
//! (Decision 2), or outside any when there is none — or every
//! workspace's; `<C-a>` flips it for the session, `:memory global` and
//! `:memory workspace` open the pane on one. **all** is every kind
//! under the scope. The texts are under no workspace and the jumps are
//! the tab's, so those two views are the same under either.
//!
//! The `"` register is the texts' head, so that view is the register's
//! past: anything that passed through the hands can be put again, and
//! a moment put again is the register from then on — a plugin that
//! reads the register's origin (the file manager, adopting a pasted
//! line) reads a recalled moment's as it would a fresh yank's.
//!
//! `⏎` or a click puts the cursor's text in the editor pane the
//! keyboard came from (after the caret, as `p` does), opens a file at
//! the line it was left, restores a scratch, puts a command line on the
//! prompt; `y` recalls a text — the register, without putting it; `o`
//! goes to where it came from (a text's bytes carried through the
//! buffer's edits since, `line_carried`; a file's line); `x` forgets
//! it — a draft's buffer reverted, as `:history drop` did; `m` pins
//! or unpins, `<A-k>` `<A-j>` move a pin up or down the pins; `q`
//! closes the pane, `<Esc>` hands the keyboard to an
//! editor pane.
//!
//! Every size is `devtab::Tab`'s, as the undo pane's are.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kawoosh_doc::{Buffer, BufferId, Hunk};
use kawoosh_editor::{ArgKind, Args, Editor, Selection, Selections, Spec, Took, ViewId};
use kawoosh_systems::store::{MomentKey, MomentQuery, MomentRow, RingRow, history_key_of, now};
use kui_native::{Color, NodeSpec, Sizing, Span, Ui, widgets};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::devtab::Tab;
use crate::diff;
use crate::history::{Base, History, MAX_TEXT, fingerprint};
use crate::jumps::{Jump, JumpKey, Jumps};
use crate::layout::{Content, PaneId, Place};
use crate::moments::PinPlace;
use crate::msg::Msg;
use crate::rows;
use crate::undo::PANEL_SHARE;

/// How many of a moment's lines the pane shows under the rows.
const LINES_SHOWN: usize = 200;
/// How many rows a view lists at most.
const ROWS_MAX: usize = 2000;

/// A kind filter is applied before the All view's row limit. Only the
/// remaining words are fuzzy, so a file named "dismissed" cannot appear.
const DISMISSED_FILTER: &str = "kind:dismissed";

fn dismissal_search(query: &str) -> Option<&str> {
    let rest = query.trim_start().strip_prefix(DISMISSED_FILTER)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim_start())
}

/// The filter field's name: the fact `field:memory/q` while it has
/// the keys.
pub const FILTER_FIELD: &str = "memory/q";

/// Whose rows the pane lists (`memory.scope`): the workspace's — the
/// rows made under the focused tab's project (Decision 2) — or every
/// workspace's. The texts are under none and the jumps are the tab's,
/// so neither view moves with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Workspace,
    Global,
}

impl Scope {
    pub const SETTING: &str = "memory.scope";
    pub const ALL: [Scope; 2] = [Scope::Workspace, Scope::Global];

    pub fn name(self) -> &'static str {
        match self {
            Scope::Workspace => "workspace",
            Scope::Global => "global",
        }
    }

    pub fn parse(s: &str) -> Option<Scope> {
        Scope::ALL.into_iter().find(|v| v.name() == s)
    }

    fn flip(self) -> Scope {
        match self {
            Scope::Workspace => Scope::Global,
            Scope::Global => Scope::Workspace,
        }
    }
}

/// What the rows were built at: the memory's version, the store's
/// changes, the histories', the view, the workspace the scope asked
/// for (none for every one's — a tab in another project is another
/// list) and the filter's line.
type Built = (
    u64,
    u64,
    u64,
    View,
    Option<String>,
    Option<kawoosh_doc::Version>,
);

/// The pane's views (Decision 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Texts,
    Files,
    Recent,
    Jumps,
    Commands,
    Searches,
    Pins,
    Marks,
    All,
}

impl View {
    pub const ALL: [View; 9] = [
        View::Texts,
        View::Files,
        View::Recent,
        View::Jumps,
        View::Commands,
        View::Searches,
        View::Pins,
        View::Marks,
        View::All,
    ];

    pub fn name(self) -> &'static str {
        match self {
            View::Texts => "texts",
            View::Files => "files",
            View::Recent => "recent",
            View::Jumps => "jumps",
            View::Commands => "commands",
            View::Searches => "searches",
            View::Pins => "pins",
            View::Marks => "marks",
            View::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<View> {
        View::ALL.into_iter().find(|v| v.name() == s)
    }

    fn next(self) -> View {
        let i = View::ALL.iter().position(|v| *v == self).unwrap_or(0);
        View::ALL[(i + 1) % View::ALL.len()]
    }

    fn prev(self) -> View {
        let i = View::ALL.iter().position(|v| *v == self).unwrap_or(0);
        View::ALL[(i + View::ALL.len() - 1) % View::ALL.len()]
    }
}

/// Where a file or scratch row's history stands (what the histories
/// pane called a state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// A buffer holds it and a pane shows the buffer.
    OnShow,
    /// A buffer holds it, no pane shows it.
    Hidden,
    /// A buffer holds it, saved: the row is its history.
    Saved,
    /// A file row whose file is not on disk.
    FileGone,
    /// A file draft nobody opened this launch.
    NotOpened,
    /// A saved file's history, waiting for the file to be opened.
    History,
    /// A scratch no session restored.
    NotRestored,
    /// A file attended before, with no history in the store.
    Remembered,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::OnShow => "on show",
            State::Hidden => "hidden",
            State::Saved => "saved",
            State::FileGone => "file gone",
            State::NotOpened => "not opened",
            State::History => "history",
            State::NotRestored => "not restored",
            State::Remembered => "remembered",
        }
    }
}

/// One row of the pane.
#[derive(Clone, Debug)]
pub enum Row {
    /// A text of the working memory: its index in `Memory::moments`.
    Text(usize),
    /// A subject row, with what the app knows around it.
    Moment {
        row: MomentRow,
        /// A file's name, a scratch's name, the line itself.
        label: String,
        /// The buffer holding the subject, while open.
        holder: Option<BufferId>,
        state: Option<State>,
        /// The history row's size, when there is one, and whether it
        /// is a draft (unsaved text) rather than history alone.
        draft: Option<(usize, bool)>,
    },
    /// A transition of the ring.
    Recent(RingRow),
    /// A place on the tab's active or alternate route, with its line's
    /// text while its buffer is open.
    Jump {
        key: JumpKey,
        jump: Jump,
        text: String,
    },
}

impl Row {
    /// The moment key a row stands for, if it is a subject's.
    pub fn key(&self) -> Option<&MomentKey> {
        match self {
            Row::Moment { row, .. } => Some(&row.key),
            Row::Recent(r) => Some(&r.key),
            Row::Text(_) | Row::Jump { .. } => None,
        }
    }

    pub fn state(&self) -> Option<State> {
        match self {
            Row::Moment { state, .. } => *state,
            _ => None,
        }
    }
}

/// Whether the disk still holds what a file row was taken from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    /// Not a file: a scratch is against nothing.
    None,
    Same,
    Moved,
    Gone,
    /// Past twice the draft cap: not read to compare.
    TooBig,
    /// The row carries no fingerprint (its meta could not be read).
    Unknown,
}

impl Disk {
    pub fn name(self) -> &'static str {
        match self {
            Disk::None => "against nothing",
            Disk::Same => "disk as loaded",
            Disk::Moved => "disk changed since",
            Disk::Gone => "file gone",
            Disk::TooBig => "disk too big to compare",
            Disk::Unknown => "disk not compared",
        }
    }
}

/// The cursor's file row inspected, read once.
#[derive(Clone, Debug)]
pub struct Inspect {
    pub name: String,
    pub language: String,
    pub states: usize,
    pub current: usize,
    pub disk: Disk,
    /// The disk's (or nothing's) lines against the draft's.
    pub hunk: Option<Hunk>,
    /// The draft's size in lines.
    pub lines: usize,
}

/// What the pane keeps between frames.
pub struct MemoryPanel {
    pub view: View,
    /// The panel's own cursor: an index of `rows`, 0 the top (newest).
    pub cursor: usize,
    /// The editor pane the keyboard came from: where a put goes.
    pub back: Option<ViewId>,
    /// The filter's field (`memory/q`), open while a filter is set.
    pub filter: Option<ViewId>,
    /// Whether the field has the keys.
    pub filtering: bool,
    /// The All view is limited to dismissed offers before fuzzy matching.
    dismissed: bool,
    /// How many rows the view has before the filter.
    pub all: usize,
    reveal: bool,
    /// Rows on show, as the last frame drew them.
    page: usize,
    rows: Vec<Row>,
    built: Option<Built>,
    /// The cursor's file row inspected: its subject, the stamp it was
    /// read at, and the reading.
    inspect: Option<(String, u64, Option<Inspect>)>,
}

impl Default for MemoryPanel {
    fn default() -> Self {
        Self {
            view: View::Texts,
            cursor: 0,
            back: None,
            filter: None,
            filtering: false,
            dismissed: false,
            all: 0,
            reveal: false,
            page: 0,
            rows: Vec::new(),
            built: None,
            inspect: None,
        }
    }
}

impl crate::listing::Listing for MemoryPanel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn cursor(&self) -> usize {
        self.cursor
    }
    fn set_cursor(&mut self, i: usize) {
        self.cursor = i;
        self.reveal = true;
    }
    fn page(&self) -> usize {
        self.page
    }
    fn top_is_zero(&self) -> bool {
        true
    }
}

impl MemoryPanel {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The field with the keys, if the filter has them.
    pub fn filter_focused(&self) -> Option<ViewId> {
        self.filter.filter(|_| self.filtering)
    }

    pub fn inspect(&self) -> Option<&Inspect> {
        self.inspect.as_ref().and_then(|(_, _, i)| i.as_ref())
    }
}

/// Where a text's origin stands now.
enum Origin {
    Unknown,
    Closed,
    Gone,
    At(BufferId, usize),
}

pub use kawoosh_systems::store::meta_line;

/// `12 visits · 40 min · 3 edits · 2 yanks`, the parts that are not zero.
pub fn signals(r: &MomentRow) -> String {
    let mut parts = Vec::new();
    if r.visits > 0 {
        parts.push(format!(
            "{} visit{}",
            r.visits,
            if r.visits == 1 { "" } else { "s" }
        ));
    }
    if r.dwell_ms >= 60_000 {
        parts.push(format!("{} min", r.dwell_ms / 60_000));
    } else if r.dwell_ms > 0 {
        parts.push(format!("{} s", r.dwell_ms / 1000));
    }
    if r.edits > 0 {
        parts.push(format!(
            "{} edit{}",
            r.edits,
            if r.edits == 1 { "" } else { "s" }
        ));
    }
    if r.yanks > 0 {
        parts.push(format!(
            "{} yank{}",
            r.yanks,
            if r.yanks == 1 { "" } else { "s" }
        ));
    }
    parts.join(" · ")
}

impl Kawoosh {
    /// `:memory [VIEW]`: the pane in a split beside the focused pane on
    /// the view, or focused when on show, or — focused already, on the
    /// same view — closed: a toggle, as the undo pane is. The editor
    /// pane the keyboard leaves is where a put goes.
    pub(crate) fn toggle_memory_panel(&mut self, view: Option<View>) {
        if let Some(v) = self.focused_view() {
            self.memory_pane.back = Some(v);
        }
        let shown = self
            .layout
            .visible_panes()
            .into_iter()
            .find(|p| self.layout.content(*p) == Some(Content::Memory));
        match shown {
            Some(p)
                if self.layout.focused() == p
                    && view.is_none_or(|v| v == self.memory_pane.view) =>
            {
                self.close_memory_panel(p)
            }
            Some(p) => {
                self.layout.focus(p);
                if let Some(v) = view {
                    self.set_view(v);
                }
            }
            None => {
                // The register's past is the session's: a column of its
                // own (pane-placement.md Decision 2).
                let pane = self.layout.open(Content::Memory, Place::Column);
                self.layout.set_share(pane, PANEL_SHARE);
                self.set_view(view.unwrap_or(self.memory_pane.view));
            }
        }
    }

    /// `list view` (`<Tab>`): the next view.
    pub(crate) fn memory_next_view(&mut self) {
        self.set_view(self.memory_pane.view.next());
    }

    pub(crate) fn memory_prev_view(&mut self) {
        self.set_view(self.memory_pane.view.prev());
    }

    /// The editor pane a `pane back` goes to.
    pub(crate) fn memory_back_pane(&self) -> Option<PaneId> {
        self.memory_target().map(|(p, _)| p)
    }

    /// The live tip belongs to the editor's tab or dock. Memory's
    /// window-wide `back` can point across that boundary, so fall back
    /// to the home's own focus history. A dock with only tools can host
    /// the tab's list even while Memory itself has the keyboard.
    pub(crate) fn memory_jump_pane(&self) -> Option<PaneId> {
        let editor = |home: &crate::layout::Tab| {
            if self.view_of(home.focused).is_some() {
                return Some(home.focused);
            }
            let mut panes = Vec::new();
            home.panes(&mut panes);
            if let Some(v) = self.memory_pane.back
                && let Some(p) = panes.iter().find(|p| self.view_of(**p) == Some(v))
            {
                return Some(*p);
            }
            home.recent
                .iter()
                .rev()
                .copied()
                .filter(|p| panes.contains(p))
                .chain(panes.iter().copied())
                .find(|p| self.view_of(*p).is_some())
        };
        editor(self.layout.focused_home()).or_else(|| {
            if self.layout.in_the_dock() && self.in_memory_pane() {
                editor(self.layout.tab())
            } else {
                None
            }
        })
    }

    pub(crate) fn memory_jump_back(&self) -> Option<ViewId> {
        self.view_of(self.memory_jump_pane()?)
    }

    fn memory_jumps_in_dock(&self) -> bool {
        self.layout.in_the_dock()
            && self
                .memory_jump_pane()
                .is_none_or(|p| self.layout.in_dock(p))
    }

    fn memory_jumps(&self) -> &Jumps {
        if self.memory_jumps_in_dock() {
            self.jumps()
        } else {
            &self.layout.tab().jumps
        }
    }

    pub(crate) fn memory_jumps_mut(&mut self) -> (&Editor, &mut Jumps) {
        let home = if self.memory_jumps_in_dock() {
            self.layout.focused_home_mut()
        } else {
            self.layout.tab_mut()
        };
        (&self.ed, &mut home.jumps)
    }

    fn set_view(&mut self, view: View) {
        if view != View::All && self.memory_pane.dismissed {
            self.memory_filter_clear();
        }
        self.memory_pane.view = view;
        self.memory_pane.cursor = 0;
        self.memory_pane.reveal = true;
        self.sync_memory_rows();
    }

    /// The dismissal filter selects global rows without changing the
    /// session's scope for ordinary views.
    pub fn memory_scope(&self) -> Scope {
        if self.memory_pane.dismissed {
            Scope::Global
        } else {
            self.configured_memory_scope()
        }
    }

    fn configured_memory_scope(&self) -> Scope {
        self.ed
            .settings
            .str(Scope::SETTING)
            .and_then(Scope::parse)
            .unwrap_or(Scope::Workspace)
    }

    /// Ordinary queries and their cache key use the configured scope.
    /// The dismissal query has its own workspace and filter key.
    fn scope_workspace(&self) -> Option<String> {
        match self.configured_memory_scope() {
            Scope::Workspace => Some(self.moments.workspace().to_string()),
            Scope::Global => None,
        }
    }

    /// `memory scope [workspace|global]` (`<C-a>` in the pane): the
    /// scope set for the session — flipped when none is named — as the
    /// buffers picker's `<C-a>` flips `buffers.scope`. The cursor stays
    /// on its row where the row stays.
    pub(crate) fn set_memory_scope(&mut self, scope: Option<Scope>) {
        let scope = scope.unwrap_or_else(|| self.memory_scope().flip());
        if self.memory_pane.dismissed && scope == Scope::Workspace {
            self.memory_filter_clear();
        }
        self.ed.settings.set(
            kawoosh_editor::Layer::Session,
            Scope::SETTING,
            kawoosh_editor::Setting::Str(scope.name().into()),
        );
        self.memory_pane.reveal = true;
        self.sync_memory_rows();
        self.ed.message = match scope {
            Scope::Workspace => "memory: this workspace's".into(),
            Scope::Global => "memory: every workspace's".into(),
        };
    }

    /// `:memory global`, `:memory workspace`: the pane on show and
    /// focused, under the scope — never closed, as a bare `:memory` on
    /// a focused pane is.
    fn show_memory_scope(&mut self, scope: Scope) {
        if self.layout.focused_content() != Some(Content::Memory) {
            self.toggle_memory_panel(None);
        }
        self.set_memory_scope(Some(scope));
    }

    fn close_memory_panel(&mut self, pane: PaneId) {
        if !self.close_pane_at(pane) {
            self.ed.message = "cannot close the last pane".into();
        }
    }

    /// Settings opens Memory with the keys on the list so x restores
    /// just the selected item. Repeated requests keep the pane open.
    fn show_dismissed(&mut self) {
        self.load_dismissals();
        self.memory_filter_clear();
        self.memory_filter(Some(DISMISSED_FILTER), false);
        self.memory_filter_done();
        if self.in_memory_pane() {
            self.set_view(View::All);
        } else {
            self.toggle_memory_panel(Some(View::All));
        }
    }

    /// The filter's line as typed, empty for none.
    pub fn memory_filter_text(&self) -> String {
        self.memory_pane
            .filter
            .and_then(|f| self.ed.field_text(f))
            .unwrap_or_default()
    }

    /// `memory filter [QUERY]` (`/` in the pane): the field opened,
    /// filled with QUERY when given, and the keys on it.
    pub(crate) fn memory_filter(&mut self, query: Option<&str>, private: bool) {
        let f = match self.memory_pane.filter {
            Some(f) if self.ed.views.contains_key(f) => f,
            _ => {
                let f = self.ed.open_field(FILTER_FIELD, "");
                self.memory_pane.filter = Some(f);
                f
            }
        };
        if let Some(q) = query {
            self.reset_paste_field(f);
            let id = self.ed.views[f].buffer;
            self.ed.buffers[id].private |= private;
            self.ed.set_field_text(f, q);
        }
        self.ed.set_mode(f, kawoosh_editor::Mode::Insert);
        self.memory_pane.filtering = true;
        self.memory_pane.cursor = 0;
        self.memory_pane.reveal = true;
    }

    /// The keys back from the field to the pane, the filter kept.
    pub(crate) fn memory_filter_done(&mut self) {
        self.memory_pane.filtering = false;
        // An empty line is no filter.
        if self.memory_filter_text().is_empty() {
            self.memory_filter_clear();
        }
    }

    /// `memory filter clear` (`<Esc>` in the pane): the field closed,
    /// the rows whole.
    pub(crate) fn memory_filter_clear(&mut self) {
        if let Some(f) = self.memory_pane.filter.take() {
            self.ed.close_field(f);
            self.memory_pane.built = None;
        }
        self.memory_pane.filtering = false;
        self.memory_pane.dismissed = false;
        self.memory_pane.reveal = true;
    }

    /// What a row is matched on: the words a filter can reach.
    fn row_search_text(&self, r: &Row) -> String {
        match r {
            Row::Text(t) => self
                .ed
                .memory
                .moments()
                .get(*t)
                .map(|m| {
                    format!(
                        "{} {} {}",
                        m.shown().lines().next().unwrap_or(""),
                        m.took.word(),
                        m.from
                    )
                })
                .unwrap_or_default(),
            Row::Moment { row, label, .. } => {
                let meta: serde_json::Value = serde_json::from_str(&row.meta).unwrap_or_default();
                let extra = ["message", "cmd", "from", "language"]
                    .iter()
                    .filter_map(|k| meta.get(k).and_then(|v| v.as_str()))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{label} {} {} {extra}", row.key.subject, row.key.kind)
            }
            Row::Recent(r) => format!("{} {}", r.key.subject, r.key.kind),
            Row::Jump { key, jump, text } => format!(
                "{} {} {text} {}",
                jump.path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                jump.line + 1,
                if matches!(key, JumpKey::Alternate(_)) {
                    "alternate"
                } else if self.memory_jumps().has_fork() {
                    "active"
                } else {
                    ""
                }
            ),
        }
    }

    /// `rows` narrowed to the filter's matches, best first; every row
    /// when there is no filter.
    fn filter_rows(&self, rows: Vec<Row>, q: &str) -> Vec<Row> {
        if q.trim().is_empty() {
            return rows;
        }
        let texts: Vec<String> = rows.iter().map(|r| self.row_search_text(r)).collect();
        let hits =
            kawoosh_lua::fuzzy::fuzzy(q.trim(), texts.iter().map(String::as_str), rows.len());
        let mut rows: Vec<Option<Row>> = rows.into_iter().map(Some).collect();
        hits.into_iter()
            .filter_map(|h| rows[h.index].take())
            .collect()
    }

    /// The editor pane a put goes to: the one the keyboard
    /// came from while it is on show, else any editor pane on show.
    fn memory_target(&self) -> Option<(PaneId, ViewId)> {
        let panes = self.layout.visible_panes();
        if let Some(v) = self.memory_pane.back
            && let Some(p) = panes.iter().find(|p| self.view_of(**p) == Some(v))
        {
            return Some((*p, v));
        }
        panes
            .into_iter()
            .find_map(|p| self.view_of(p).map(|v| (p, v)))
    }

    // ------------------------------------------------------------ rows

    /// The rows, built again when the memory, the store or the
    /// histories moved, or the view changed; the holders' states read
    /// every time, since a pane opening or closing changes them.
    pub(crate) fn sync_memory_rows(&mut self) {
        // A filter's field closed from under the pane (`:memory clear`
        // of fields is not a thing, but a view going away is) is none.
        if let Some(f) = self.memory_pane.filter
            && !self.ed.views.contains_key(f)
        {
            self.memory_pane.filter = None;
            self.memory_pane.filtering = false;
        }
        let filter = self
            .memory_pane
            .filter
            .map(|f| self.ed.buffers[self.ed.views[f].buffer].version());
        let stamp = (
            self.ed.memory.version,
            self.moments.changed,
            self.histories.changed,
            self.memory_pane.view,
            self.scope_workspace(),
            filter,
        );
        // The jumps are the tab's, moving with no stamp: read each time.
        if self.memory_pane.built.as_ref() != Some(&stamp) || self.memory_pane.view == View::Jumps {
            let filter_moved = self
                .memory_pane
                .built
                .as_ref()
                .is_some_and(|(_, _, _, _, _, f)| *f != filter);
            let cursor_key = self
                .memory_pane
                .rows
                .get(self.memory_pane.cursor)
                .and_then(|r| r.key().cloned());
            let query = self.memory_filter_text();
            let (rows, search, dismissed) = if self.memory_pane.view == View::All
                && let Some(search) = dismissal_search(&query)
            {
                let rows = self.moment_rows(&crate::suggestions::dismissals());
                (self.moment_rows_of(rows), search, true)
            } else {
                (
                    self.build_rows(self.memory_pane.view),
                    query.as_str(),
                    false,
                )
            };
            self.memory_pane.dismissed = dismissed;
            self.memory_pane.all = rows.len();
            self.memory_pane.rows = self.filter_rows(rows, search);
            self.memory_pane.built = Some(stamp);
            if filter_moved {
                // The best match first as the line is typed.
                self.memory_pane.cursor = 0;
                self.memory_pane.reveal = true;
            }
            let n = self.memory_pane.rows.len();
            // The cursor stays on its row where the row stayed.
            self.memory_pane.cursor = cursor_key
                .and_then(|k| {
                    self.memory_pane
                        .rows
                        .iter()
                        .position(|r| r.key() == Some(&k))
                })
                .unwrap_or(self.memory_pane.cursor)
                .min(n.saturating_sub(1));
        }
        let mut rows = std::mem::take(&mut self.memory_pane.rows);
        for r in &mut rows {
            if let Row::Moment {
                row,
                holder,
                state,
                draft,
                label,
            } = r
                && matches!(row.key.kind.as_str(), "file" | "scratch")
            {
                *holder = self.buffer_of_subject(&row.key);
                *state = Some(match *holder {
                    Some(id) if !self.ed.buffers[id].modified => State::Saved,
                    Some(id) if self.buffer_shown(id) => State::OnShow,
                    Some(_) => State::Hidden,
                    None => match (row.key.kind.as_str(), draft) {
                        ("file", _) if !Path::new(&row.key.subject).exists() => State::FileGone,
                        ("file", Some((_, false))) => State::History,
                        ("file", Some((_, true))) => State::NotOpened,
                        ("file", None) => State::Remembered,
                        (_, Some(_)) => State::NotRestored,
                        _ => State::Remembered,
                    },
                });
                if let Some(id) = *holder
                    && row.key.kind == "scratch"
                {
                    *label = self.ed.buffers[id].name.clone();
                }
            }
        }
        self.memory_pane.rows = rows;
        self.sync_memory_inspect();
    }

    fn build_rows(&mut self, view: View) -> Vec<Row> {
        // Under `memory.scope`: this workspace's rows, or every one's.
        let ws = self.scope_workspace();
        let ws = ws.as_deref();
        let of = |k: &Self, kind: &str| {
            k.moment_rows(&MomentQuery {
                kind: Some(kind),
                workspace: ws,
                limit: ROWS_MAX,
                ..Default::default()
            })
        };
        match view {
            View::Texts => (0..self.ed.memory.len()).rev().map(Row::Text).collect(),
            View::Recent => self
                .recent_rows(ROWS_MAX, ws)
                .into_iter()
                .map(Row::Recent)
                .collect(),
            View::Jumps => self.jump_rows(),
            View::Files => {
                let mut rows = of(self, "file");
                rows.extend(of(self, "scratch"));
                rows.sort_by_key(|r| std::cmp::Reverse(r.last_at));
                self.moment_rows_of(rows)
            }
            View::Commands => {
                let rows = of(self, "command");
                self.moment_rows_of(rows)
            }
            // `/`'s searches and the project's (search.md), newest first.
            View::Searches => {
                let mut rows = of(self, "search");
                rows.extend(of(self, "search.project"));
                rows.sort_by_key(|r| std::cmp::Reverse(r.last_at));
                self.moment_rows_of(rows)
            }
            View::Pins => {
                let rows = self.pins_in(ws);
                self.moment_rows_of(rows)
            }
            // The marks (docs/design/marks.md), by letter.
            View::Marks => {
                let mut rows = of(self, crate::marks::KIND);
                rows.sort_by(|a, b| a.key.subject.cmp(&b.key.subject));
                self.moment_rows_of(rows)
            }
            // Texts and syntax choices belong to every workspace.
            // Dismissals appear only in the global view. Outside a
            // project they share the empty workspace with local rows.
            View::All => {
                let mut rows = self.moment_rows(&MomentQuery {
                    workspace: ws,
                    limit: if ws == Some("") {
                        ROWS_MAX + self.dismissed_downloads.len()
                    } else {
                        ROWS_MAX
                    },
                    ..Default::default()
                });
                if ws == Some("") {
                    rows.retain(|row| row.key.kind != crate::suggestions::KIND);
                    rows.truncate(ROWS_MAX);
                } else if ws.is_some() {
                    for kind in ["text", crate::languages::SYNTAX_KIND] {
                        rows.extend(self.moment_rows(&MomentQuery {
                            kind: Some(kind),
                            workspace: Some(""),
                            limit: ROWS_MAX,
                            ..Default::default()
                        }));
                    }
                    rows.sort_by_key(|r| std::cmp::Reverse(r.last_at));
                    rows.truncate(ROWS_MAX);
                }
                self.moment_rows_of(rows)
            }
        }
    }

    /// Subject rows dressed: their labels and their histories' sizes.
    fn moment_rows_of(&self, rows: Vec<MomentRow>) -> Vec<Row> {
        let histories: std::collections::HashMap<String, (usize, bool)> = self
            .store
            .as_ref()
            .map(|s| {
                s.history_rows()
                    .into_iter()
                    .map(|h| (h.key, (h.bytes, !h.clean)))
                    .collect()
            })
            .unwrap_or_default();
        rows.into_iter()
            .map(|row| {
                let label = match row.key.kind.as_str() {
                    "file" => kawoosh_systems::fs::basename(Path::new(&row.key.subject))
                        .unwrap_or_else(|| row.key.subject.clone()),
                    "text" => row.text_head.clone().unwrap_or_default(),
                    crate::suggestions::KIND => crate::suggestions::label(&row.key.subject),
                    // A file by its name, a kind (`*.EXT`) as it is.
                    crate::languages::SYNTAX_KIND => {
                        kawoosh_systems::fs::basename(Path::new(&row.key.subject))
                            .unwrap_or_else(|| row.key.subject.clone())
                    }
                    // A mark: `name:line` (its letter is in the kind's
                    // column, its line's text after).
                    "mark" => crate::marks::Record::from_meta(&row.meta)
                        .map(|r| {
                            let name = kawoosh_systems::fs::basename(Path::new(&r.path))
                                .unwrap_or_default();
                            format!("{name}:{}", r.line + 1)
                        })
                        .unwrap_or_else(|| row.key.subject.clone()),
                    // `path:line` as `name:line`, the path under it.
                    "location" => {
                        let (p, l) = row
                            .key
                            .subject
                            .rsplit_once(':')
                            .filter(|(_, l)| l.parse::<usize>().is_ok())
                            .unwrap_or((row.key.subject.as_str(), ""));
                        let name = kawoosh_systems::fs::basename(Path::new(p))
                            .unwrap_or_else(|| p.to_string());
                        if l.is_empty() {
                            name
                        } else {
                            format!("{name}:{l}")
                        }
                    }
                    _ => row.key.subject.clone(),
                };
                let draft = history_key_of(&row.key).and_then(|k| histories.get(&k).copied());
                Row::Moment {
                    row,
                    label,
                    holder: None,
                    state: None,
                    draft,
                }
            })
            .collect()
    }

    /// The cursor's file or scratch row read, once per row and change:
    /// what a held buffer has now against what it was loaded from, or
    /// the row's text against the disk (or nothing, for a scratch).
    pub(crate) fn sync_memory_inspect(&mut self) {
        let Some(Row::Moment {
            row, holder, draft, ..
        }) = self.memory_pane.rows.get(self.memory_pane.cursor).cloned()
        else {
            self.memory_pane.inspect = None;
            return;
        };
        if !matches!(row.key.kind.as_str(), "file" | "scratch") {
            self.memory_pane.inspect = None;
            return;
        }
        let stamp = match holder {
            Some(id) => self.histories.changed ^ (self.ed.buffers[id].version().get() << 32),
            None => self.histories.changed,
        };
        if self
            .memory_pane
            .inspect
            .as_ref()
            .is_some_and(|(k, s, _)| *k == row.key.subject && *s == stamp)
        {
            return;
        }
        let path = (row.key.kind == "file").then(|| PathBuf::from(&row.key.subject));
        let inspect = match holder {
            Some(id) => {
                let b = &self.ed.buffers[id];
                let (states, current, _) = self.ed.history_key(id);
                let disk = match &path {
                    Some(p) => disk_state(p, Some(fingerprint(b.saved_text()))),
                    None => Disk::None,
                };
                Some(Inspect {
                    name: b.name.clone(),
                    language: b.language.to_string(),
                    states,
                    current,
                    disk,
                    hunk: b.modified.then(|| Hunk::between(b.saved_text(), b.tree())),
                    lines: b.line_count(),
                })
            }
            None if draft.is_some() => {
                let key = history_key_of(&row.key).unwrap_or_default();
                self.read_history(&key).map(|History { text, meta, .. }| {
                    let draft = text_buffer::Buffer::from_bytes(text);
                    let (disk, against) = match &path {
                        Some(p) => match read_disk(p) {
                            Read::Text(t) => (
                                match &meta.base {
                                    Some(base) if fingerprint(&t) == *base => Disk::Same,
                                    Some(_) => Disk::Moved,
                                    None => Disk::Unknown,
                                },
                                t,
                            ),
                            Read::Gone => (Disk::Gone, text_buffer::Buffer::new()),
                            Read::TooBig => (Disk::TooBig, text_buffer::Buffer::new()),
                        },
                        None => (Disk::None, text_buffer::Buffer::new()),
                    };
                    let name = if meta.name.is_empty() {
                        row.key.subject.clone()
                    } else {
                        meta.name.clone()
                    };
                    let (hunk, lines) = if meta.clean {
                        (None, against.line_count())
                    } else {
                        (Some(Hunk::between(&against, &draft)), draft.line_count())
                    };
                    Inspect {
                        name,
                        language: meta.language.clone(),
                        states: meta.nodes.len(),
                        current: meta.current,
                        disk,
                        hunk,
                        lines,
                    }
                })
            }
            None => None,
        };
        if let Some(i) = &inspect
            && row.key.kind == "scratch"
            && let Some(Row::Moment { label, .. }) =
                self.memory_pane.rows.get_mut(self.memory_pane.cursor)
        {
            *label = i.name.clone();
        }
        self.memory_pane.inspect = Some((row.key.subject, stamp, inspect));
    }

    // ------------------------------------------------------------ actions

    /// Text `i` recalled — the `"` register — and put after the caret
    /// of the editor pane the keyboard came from, which takes the
    /// keyboard.
    fn put_text(&mut self, i: usize) {
        if !self.ed.memory.recall(i) {
            return;
        }
        self.note_recall();
        self.memory_pane.cursor = 0;
        let Some((pane, view)) = self.memory_target() else {
            self.ed.message = "no editor pane to put it in".into();
            return;
        };
        self.layout.focus(pane);
        self.ed.run(view, "paste after", &[], None);
        self.follow_caret = true;
    }

    /// Text `i` recalled: the register, nothing put.
    fn recall_text(&mut self, i: usize) {
        if !self.ed.memory.recall(i) {
            return;
        }
        self.note_recall();
        self.memory_pane.cursor = 0;
        let head = self
            .ed
            .memory
            .head()
            .map(|m| preview(m.shown()))
            .unwrap_or_default();
        self.ed.message = format!("recalled: {head}");
    }

    /// Where text `i` came from, as of now.
    fn origin_of(&self, i: usize) -> Origin {
        let Some(m) = self.ed.memory.moments().get(i) else {
            return Origin::Unknown;
        };
        let Some(o) = &m.origin else {
            return Origin::Unknown;
        };
        let Some(b) = self.ed.buffers.get(o.buffer) else {
            return Origin::Closed;
        };
        match b.line_carried(o.range.clone(), o.version, b.version()) {
            Some(r) if !r.is_empty() => Origin::At(o.buffer, r.start),
            _ => Origin::Gone,
        }
    }

    /// The editor pane the keyboard came from shows where text `i`
    /// came from, the caret on it.
    fn goto_text_origin(&mut self, i: usize) {
        let from = self
            .ed
            .memory
            .moments()
            .get(i)
            .map(|m| m.from.clone())
            .unwrap_or_default();
        match self.origin_of(i) {
            Origin::Unknown => self.ed.message = format!("{from}: where it came from is not known"),
            Origin::Closed => self.ed.message = format!("{from} is not open"),
            Origin::Gone => self.ed.message = format!("its text is gone from {from}"),
            Origin::At(id, at) => {
                let Some((pane, view)) = self.memory_target() else {
                    self.ed.message = "no editor pane to show it in".into();
                    return;
                };
                self.layout.focus(pane);
                self.show_buffer(view, id);
                let len = self.ed.buffers[id].len();
                self.ed.views[view].sels = Selections::single(Selection::point(at.min(len)));
                self.follow_caret = true;
            }
        }
    }

    /// A subject opened: a file at the line it was left (the buffer
    /// that holds it shown, else opened — which claims its history), a
    /// scratch restored from its row, a command line put on the prompt.
    /// The keyboard goes with it.
    fn open_subject(&mut self, key: &MomentKey, meta: &str) {
        match key.kind.as_str() {
            crate::domains::MEMORY_KIND => self.domain_tab(&key.subject),
            crate::suggestions::KIND => {
                self.ed.message = "Press x to restore this suggestion".into();
            }
            "file" | "scratch" => {
                let id = match self.buffer_of_subject(key) {
                    Some(id) => Some(id),
                    None if key.kind == "file" => self.buffer_for(Path::new(&key.subject)),
                    None => key
                        .subject
                        .strip_prefix("scratch:")
                        .and_then(|n| n.parse().ok())
                        .and_then(|n| self.scratch_buffer(n)),
                };
                let Some(id) = id else {
                    self.ed.message = format!("{}: cannot open", key.subject);
                    return;
                };
                let line = (key.kind == "file").then(|| meta_line(meta));
                match self.memory_target() {
                    Some((p, v)) => {
                        self.layout.focus(p);
                        self.show_buffer(v, id);
                        if let Some(line) = line
                            && line > 0
                        {
                            let b = &self.ed.buffers[id];
                            let at = b.line_start(line.min(b.line_count().saturating_sub(1)));
                            self.ed.views[v].sels = Selections::single(Selection::point(at));
                        }
                    }
                    None => {
                        let v = self.ed.add_view(id);
                        self.layout.open(Content::Editor(v), Place::Column);
                    }
                }
                self.follow_caret = true;
            }
            "command" => {
                if let Some((p, _)) = self.memory_target() {
                    self.layout.focus(p);
                }
                self.open_cmdline();
                if let Some(pv) = self.ed.prompt_view() {
                    self.ed.set_field_text(pv, &key.subject);
                }
            }
            "search" => {
                let Some((p, v)) = self.memory_target() else {
                    return;
                };
                self.layout.focus(p);
                self.ed.run(v, "search", &[], None);
                if let Some(pv) = self.ed.prompt_view() {
                    self.ed.set_field_text(pv, &key.subject);
                }
            }
            // A `path:line`: the file at the line, in the editor pane
            // the keyboard came from.
            "location" => {
                let (path, line) = match key.subject.rsplit_once(':') {
                    Some((p, l)) if l.parse::<usize>().is_ok() => (p, l.parse().ok()),
                    _ => (key.subject.as_str(), None),
                };
                let path = PathBuf::from(path);
                if let Some((p, _)) = self.memory_target() {
                    self.layout.focus(p);
                }
                self.open_in_editor(&path, line, None);
                self.follow_caret = true;
            }
            // A syntax: its file opened, read as it says; a kind's
            // said, as there is no one file to open.
            crate::languages::SYNTAX_KIND => {
                let language = serde_json::from_str::<serde_json::Value>(meta)
                    .ok()
                    .and_then(|m| Some(m.get("language")?.as_str()?.to_string()))
                    .unwrap_or_default();
                if key.subject.starts_with("*.") || !Path::new(&key.subject).is_absolute() {
                    self.ed.message = format!("{} reads as {language}", key.subject);
                } else {
                    if let Some((p, _)) = self.memory_target() {
                        self.layout.focus(p);
                    }
                    self.open_in_editor(&PathBuf::from(&key.subject), None, None);
                }
            }
            // A mark: gone to as `` ` `` goes, found again first.
            "mark" => {
                if let Some((p, _)) = self.memory_target() {
                    self.layout.focus(p);
                }
                self.open_mark(&key.subject);
                self.follow_caret = true;
            }
            // A tool: run or focused again, as `:tool NAME`; the
            // compile with the command it ran.
            "tool" => {
                if key.subject == "compile" {
                    let meta = serde_json::from_str::<serde_json::Value>(meta).ok();
                    let field = |k: &str| {
                        meta.as_ref()
                            .and_then(|m| m.get(k)?.as_str().map(str::to_string))
                    };
                    let steps =
                        crate::compile::steps_of_json(meta.as_ref().and_then(|m| m.get("steps")));
                    match (field("cmd"), field("cwd")) {
                        // A chain, as it ran (compile.md Decision 22).
                        _ if !steps.is_empty() => self.compile_steps(steps, None),
                        (Some(c), Some(cwd)) => self.compile_in(&c, PathBuf::from(cwd)),
                        (Some(c), None) => self.compile(&c),
                        (None, _) => {
                            self.ed.message = "the compile's command is not remembered".into()
                        }
                    }
                } else {
                    let name = key.subject.clone();
                    self.tool(&name);
                }
            }
            // A plugin's own kind: its opener, from the pane the memory
            // pane came from (`kawoosh.on_memory_open`).
            _ => {
                if let Some((p, _)) = self.memory_target() {
                    self.layout.focus(p);
                }
                let taken = self.scripting.rt.clone().is_some_and(|rt| {
                    rt.publish(&self.ed, self.focused_view());
                    rt.memory_open_hook(&key.kind, &key.subject, meta)
                });
                if taken {
                    self.drain_lua();
                } else {
                    self.ed.message =
                        format!("{}: a {} moment, nothing to open", key.subject, key.kind)
                }
            }
        }
    }

    /// Jump actions must use the place that was previewed. Rebuilding the
    /// routes before taking a row could give its index to another place.
    fn memory_action_row(&mut self) -> Option<Row> {
        if self.memory_pane.view != View::Jumps {
            self.sync_memory_rows();
        }
        self.memory_pane.rows.get(self.memory_pane.cursor).cloned()
    }

    fn memory_jump_tab(&mut self) {
        if self.memory_pane.view != View::Jumps {
            return;
        }
        // A key typed just before Ctrl-T may have changed the query
        // since the last frame. Otherwise validate the painted stop.
        if let Some(v) = self.memory_pane.filter_focused()
            && self.memory_pane.built.as_ref().and_then(|stamp| stamp.5)
                != Some(self.ed.buffer_of(v).version())
        {
            self.sync_memory_rows();
        }
        let Some(Row::Jump {
            key: JumpKey::Alternate(i),
            jump,
            ..
        }) = self.memory_action_row()
        else {
            self.ed.message = "Choose an alternate jump to open in a new tab".into();
            return;
        };
        if self.memory_pane.filtering {
            self.memory_filter_done();
        }
        self.jump_tab(i, &jump);
    }

    /// `x` on the cursor's row.
    fn forget_row(&mut self) {
        let Some(row) = self.memory_action_row() else {
            return;
        };
        let i = self.memory_pane.cursor;
        match row {
            Row::Text(t) => {
                // The store's row and the working memory's together
                // (`forget_moment` takes both, and settles the memory
                // so the text now at the head is not counted as taken
                // again); without a store the memory's alone.
                let key = self
                    .ed
                    .memory
                    .moments()
                    .get(t)
                    .map(|m| crate::moments::text_key(&m.text));
                match key {
                    Some(key) if self.store.is_some() => {
                        let _ = self.forget_moment(&key);
                    }
                    _ => {
                        self.ed.memory.forget(t);
                        self.settle_memory();
                    }
                }
            }
            Row::Moment { row, .. } => {
                self.ed.message = match self.forget_moment(&row.key) {
                    Ok(m) | Err(m) => m,
                };
            }
            Row::Recent(_) => {
                self.ed.message = "a transition is the ring's: forget its subject in files".into();
            }
            Row::Jump {
                key: JumpKey::Present,
                ..
            } => {
                self.ed.message = "the current position cannot be dropped".into();
            }
            Row::Jump { key, jump, .. } => self.drop_jump(key, &jump),
        }
        self.sync_memory_rows();
        self.memory_pane.cursor = i.min(self.memory_pane.rows.len().saturating_sub(1));
        self.memory_pane.reveal = true;
    }

    /// `⏎` on the cursor's row.
    pub(crate) fn open_memory_row(&mut self) {
        let Some(row) = self.memory_action_row() else {
            return;
        };
        match row {
            Row::Text(t) => self.put_text(t),
            Row::Moment { row, .. } => self.open_subject(&row.key, &row.meta),
            Row::Recent(r) => {
                let meta = self
                    .store
                    .as_ref()
                    .and_then(|s| s.moment(&r.key))
                    .map(|m| m.meta)
                    .unwrap_or_default();
                self.open_subject(&r.key, &meta);
            }
            Row::Jump { key, jump, .. } => {
                let back = self.memory_jump_back();
                self.jump_to_entry(key, &jump, back);
            }
        }
    }

    /// `memory recall` in the pane: the cursor's text made the register
    /// without putting it; `memory origin`: where the cursor's row came
    /// from — a text's, carried through the edits since; a file's
    /// line; a transition's subject.
    fn memory_recall_cursor(&mut self) {
        self.sync_memory_rows();
        let cursor = self.memory_pane.cursor;
        match self.memory_pane.rows.get(cursor) {
            Some(Row::Text(t)) => self.recall_text(*t),
            Some(_) => self.ed.message = "recall is for a text row (`⏎` opens this one)".into(),
            None => {}
        }
    }

    fn memory_origin_cursor(&mut self) {
        match self.memory_action_row() {
            Some(Row::Text(t)) => self.goto_text_origin(t),
            Some(Row::Moment { row, .. }) => self.open_subject(&row.key, &row.meta),
            Some(Row::Recent(_) | Row::Jump { .. }) => self.open_memory_row(),
            None => {}
        }
    }

    /// Whether the keyboard is on the memory pane.
    fn in_memory_pane(&self) -> bool {
        self.layout.focused_content() == Some(Content::Memory)
    }

    /// The moment a row stands for: none for a jump, the tab's.
    fn memory_row_key(&self, i: usize) -> Option<MomentKey> {
        match self.memory_pane.rows.get(i)? {
            Row::Jump { .. } => None,
            Row::Moment { row, .. } => Some(row.key.clone()),
            Row::Recent(r) => Some(r.key.clone()),
            Row::Text(t) => {
                let m = self.ed.memory.moments().get(*t)?;
                Some(crate::moments::text_key(&m.text))
            }
        }
    }

    /// `m` on a row: pinned, or unpinned.
    fn pin_row(&mut self, i: usize) {
        if matches!(self.memory_pane.rows.get(i), Some(Row::Jump { .. })) {
            self.ed.message = "a jump is the tab's, not the memory's to pin".into();
            return;
        }
        let Some(key) = self.memory_row_key(i) else {
            return;
        };
        let on = self
            .store
            .as_ref()
            .and_then(|s| s.moment(&key))
            .is_none_or(|m| m.pinned == 0);
        self.ed.message = match self.pin_moment(&key, on) {
            Ok(m) | Err(m) => m,
        };
        self.sync_memory_rows();
    }

    /// `memory pin move`: the cursor's row in the pane, else the
    /// focused buffer's file, moved among the workspace's pins — the
    /// cursor going with it.
    fn move_pin_here(&mut self, to: PinPlace) {
        let key = if self.in_memory_pane() {
            self.sync_memory_rows();
            self.memory_row_key(self.memory_pane.cursor)
        } else {
            self.focused_view()
                .and_then(|v| self.subject_of(self.ed.views[v].buffer))
        };
        let Some(key) = key else {
            self.ed.message = "nothing pinned here to move".into();
            return;
        };
        self.ed.message = match self.move_pin(&key, to) {
            Ok(m) | Err(m) => m,
        };
        if self.in_memory_pane() {
            self.sync_memory_rows();
            if let Some(i) = self
                .memory_pane
                .rows
                .iter()
                .position(|r| matches!(r, Row::Moment { row, .. } if row.key == key))
            {
                self.memory_pane.cursor = i;
                self.memory_pane.reveal = true;
            }
        }
    }

    /// `memory pin`: the focused buffer's file pinned, or unpinned
    /// when it is; `memory pin N` opens the Nth pin.
    fn pin_current(&mut self) {
        let Some(v) = self.focused_view() else {
            self.ed.message = "no buffer to pin".into();
            return;
        };
        let id = self.ed.views[v].buffer;
        let Some(key) = self.subject_of(id) else {
            self.ed.message = "this buffer has no file to pin".into();
            return;
        };
        let on = self
            .store
            .as_ref()
            .and_then(|s| s.moment(&key))
            .is_none_or(|m| m.pinned == 0);
        self.ed.message = match self.pin_moment(&key, on) {
            Ok(m) | Err(m) => m,
        };
    }

    /// The Nth pin opened, the keyboard with it.
    fn open_pin(&mut self, n: usize) {
        let pins = self.pins();
        match pins.get(n.saturating_sub(1)) {
            Some(r) => {
                let (key, meta) = (r.key.clone(), r.meta.clone());
                // `<A-N>` from an editor pane opens the pin *in that
                // pane*: the keyboard says where the file goes. `back`
                // is otherwise the pane the memory pane was opened
                // from, and reading it here sent every pin to whichever
                // pane that was, however long ago (2026-09-22). From
                // the memory pane itself there is no view to take, so
                // `back` stands and the row opens where it came from.
                // From the launcher, the new pane is the one.
                if let Some(v) = self.focused_view().or_else(|| self.claim_launcher()) {
                    self.memory_pane.back = Some(v);
                }
                self.open_subject(&key, &meta);
            }
            None => self.ed.message = format!("no pin #{n} ({} pinned)", pins.len()),
        }
    }

    /// A view chip clicked: the pane takes the keyboard and shows it.
    pub(crate) fn on_memory_view(&mut self, pane: PaneId, view: &str) {
        if let Some(v) = self.focused_view() {
            self.memory_pane.back = Some(v);
        }
        self.layout.focus(pane);
        if let Some(view) = View::parse(view) {
            self.set_view(view);
        }
    }

    /// A scope chip clicked: the pane takes the keyboard and narrows.
    pub(crate) fn on_memory_scope(&mut self, pane: PaneId, scope: &str) {
        self.layout.focus(pane);
        if let Some(scope) = Scope::parse(scope) {
            self.set_memory_scope(Some(scope));
        }
    }

    /// The filter clicked: the pane takes the keyboard, the filter its.
    pub(crate) fn on_memory_filter(&mut self, pane: PaneId) {
        self.layout.focus(pane);
        self.memory_filter(None, false);
    }

    /// Open jumps while the history that supplied the row still has
    /// focus. The list itself may be across the dock boundary.
    pub(crate) fn on_memory_row(&mut self, pane: PaneId, row: usize) {
        if self.memory_pane.view == View::Jumps {
            // Discard an incremental search before saving the route
            // we are leaving, even when the same pane gets focus back.
            self.ed.cancel_prompt();
            if let Some(v) = self.focused_view() {
                self.ed.cancel_pending_input(v);
                if self.ed.mode(v) != kawoosh_editor::Mode::Insert {
                    self.ed.restart_change(v);
                }
            }
        } else {
            self.layout.focus(pane);
        }
        self.memory_pane.filtering = false;
        self.memory_pane.cursor = row;
        self.open_memory_row();
    }

    // ------------------------------------------------------------ render

    pub(crate) fn render_memory(&mut self, ui: &mut Ui<'_>, pane: PaneId, focused: bool) {
        if !focused && let Some(v) = self.focused_view() {
            self.memory_pane.back = Some(v);
        }
        self.sync_memory_rows();
        let tm = Tab::of(&ui.metrics(), &self.chrome, self.face.line_height);
        let pal = self.pal;
        let font = self.face;
        let (cell_w, _) = self.cell;
        let style = move || rows::mono(font, &pal);
        let dim = move || style().color(pal.dim);
        let small = move |c: Color| tm.small(c);
        let col = move |cells: f32| tm.cell(cells, cell_w);
        let view = self.memory_pane.view;
        let legend = self.legend_full(pane);
        let rows = std::mem::take(&mut self.memory_pane.rows);
        let n = rows.len();
        let cursor = self.memory_pane.cursor.min(n.saturating_sub(1));
        self.memory_pane.cursor = cursor;
        // A switch swaps the routes under the browsing cursor. When
        // the editor has focus, point at the actual landing instead.
        let cursor = if !focused && view == View::Jumps {
            let js = self.memory_jumps();
            rows.iter()
                .position(|r| {
                    matches!(r, Row::Jump { key, .. }
                if *key == JumpKey::Present || (!js.gap && *key == JumpKey::Active(js.at)))
                })
                .unwrap_or(n)
        } else {
            cursor
        };
        let preview_jump = match rows.get(cursor) {
            Some(Row::Jump { jump, .. }) if focused => Some(jump),
            _ => None,
        };
        let alternate = matches!(
            rows.get(cursor),
            Some(Row::Jump {
                key: JumpKey::Alternate(_),
                ..
            })
        );
        let has_preview = preview_jump.is_some_and(|j| {
            j.buffer
                .and_then(|id| self.ed.buffers.get(id))
                .is_some_and(|b| {
                    !b.private && j.version == Some(b.version()) && b.loading().is_none()
                })
        });
        let reveal = std::mem::take(&mut self.memory_pane.reveal);
        let inspect = self.memory_pane.inspect().cloned();
        let now_i = Instant::now();
        let now_s = now();
        let texts: Vec<(Took, bool, String, String, Duration)> = self
            .ed
            .memory
            .moments()
            .iter()
            .map(|m| {
                (
                    m.took,
                    m.linewise,
                    m.shown().to_string(),
                    m.from.clone(),
                    now_i.saturating_duration_since(m.at),
                )
            })
            .collect();
        let origin = match rows.get(cursor) {
            Some(Row::Text(t)) => match self.origin_of(*t) {
                Origin::Unknown => "where from is not known",
                Origin::Closed => "its buffer is closed",
                Origin::Gone => "its text is gone from there",
                Origin::At(..) => "still there (o)",
            },
            _ => "",
        };
        let js = self.memory_jumps();
        let jumps_at = js.at;
        let gap = js.gap;
        let fork = js.has_fork();
        let has_store = self.store.is_some();
        let pending = self.moments.pending();
        let evicted = self.moments.evicted;
        let tag = Msg::Memory { pane };
        // With a filter: `12 of 138 texts`.
        let filter = self.memory_pane.filter;
        // The filter has the keys only while the pane has them.
        let filtering = self.memory_pane.filtering && focused;
        let dismissed = self.memory_pane.dismissed;
        let all = self.memory_pane.all;
        let count = |what: String| -> String {
            if filter.is_some() && all != n {
                format!("{n} of {all} {what}")
            } else {
                format!("{n} {what}")
            }
        };
        // Whose rows a scoped view lists (`memory.scope`).
        let scope = self.memory_scope();
        let scope_note = match scope {
            Scope::Global => " · every workspace".to_string(),
            Scope::Workspace => match self.moments.workspace() {
                "" => " · outside any workspace".to_string(),
                ws => format!(" · in {}", kawoosh_systems::fs::display(Path::new(ws))),
            },
        };
        let head = match view {
            View::All if dismissed && all == 0 => "No dismissed suggestions".into(),
            View::All if dismissed => count(if all == 1 {
                "dismissed suggestion".into()
            } else {
                "dismissed suggestions".into()
            }),
            View::Texts => count(format!(
                "text{}",
                if n == 1 && filter.is_none() { "" } else { "s" }
            )),
            View::Recent => {
                count(format!(
                    "transition{}",
                    if n == 1 && filter.is_none() { "" } else { "s" }
                )) + &scope_note
            }
            View::Jumps => {
                let mut s = count(format!(
                    "jump{}",
                    if n == 1 && filter.is_none() { "" } else { "s" }
                ));
                s.push_str(if self.memory_jumps_in_dock() {
                    " · dock"
                } else {
                    " · this tab's"
                });
                if fork {
                    if filtering {
                        s = "↑/↓ preview · Enter resume · Ctrl-C clear".into();
                    } else if focused && filter.is_some() {
                        s = "j/k preview · Enter resume · Esc clear".into();
                    } else if focused {
                        s = "j/k preview · Enter resume · Esc stay".into();
                    } else {
                        s.push_str(" · 1 fork");
                    }
                    if focused && alternate {
                        s.insert_str(0, "Ctrl-T new tab · ");
                    }
                }
                if js.at < js.list.len() {
                    let back = js.list.len() - usize::from(!gap) - js.at;
                    if back > 0 {
                        s.push_str(&format!(" · {back} back"));
                    }
                }
                s
            }
            v => {
                let drafts = rows
                    .iter()
                    .filter(|r| {
                        matches!(
                            r,
                            Row::Moment {
                                draft: Some((_, true)),
                                ..
                            }
                        )
                    })
                    .count();
                let mut s = count(v.name().to_string());
                s.push_str(&scope_note);
                if drafts > 0 {
                    s.push_str(&format!(
                        " · {drafts} draft{}",
                        if drafts == 1 { "" } else { "s" }
                    ));
                }
                if !has_store {
                    s.push_str(" · no store: kept for the session");
                } else if pending > 0 {
                    s.push_str(&format!(" · {pending} pending"));
                }
                if evicted > 0 {
                    s.push_str(&format!(" · {evicted} evicted"));
                }
                s
            }
        };
        let sink = ui.with_keyed(
            "memory",
            NodeSpec::column()
                .fill()
                .clip()
                .on_key(tag.clone())
                .on_click(tag.clone())
                // Keep the buttons inside this clickable pane accessible.
                .role(kui_native::Role::Group)
                // The pane's title bar shows where the keys are; kui's
                // ring around a focused sink (kui C93) would say it twice.
                .focus_ring(Color::TRANSPARENT)
                // A press on a chip or a row acts and leaves the keys on
                // the pane, where a press on a Tab stop inside a sink
                // takes them (kui C135); each focuses the pane itself.
                .keep_focus()
                .label("memory"),
            |ui| {
                let theme = ui.theme();
                ui.with(tm.strip(&pal).on_click(tag.clone()), |ui| {
                    // The scope first, apart from the views: whose rows,
                    // spelt as the settings pane spells its layers
                    // (`@workspace` `@global`), on chips, the one on
                    // filled with the accent and a click on either its
                    // `<C-a>`. Two more words after the views read as
                    // two more views.
                    ui.with(
                        NodeSpec::row()
                            .gap(tm.gap)
                            .cross_align(kui_native::Align::Center),
                        |ui| {
                            for s in Scope::ALL {
                                let on = s == scope;
                                let key = format!("scope {}", s.name());
                                ui.text_in_keyed(
                                    &key,
                                    NodeSpec::row()
                                        .pad_xy(tm.cell_gap, 1.0)
                                        .radius(4.0)
                                        .bg(if on { theme.accent } else { pal.panel })
                                        .hover_bg(if on { theme.accent_hover } else { pal.hover })
                                        .on_click(Msg::MemoryScope {
                                            pane,
                                            scope: s.name().into(),
                                        })
                                        .cursor(kui_native::CursorShape::Pointer)
                                        .label(key.as_str()),
                                    &format!("@{}", s.name()),
                                    small(if on { theme.on_accent } else { pal.dim }),
                                );
                            }
                        },
                    );
                    ui.leaf(NodeSpec::row().grow_width());
                    for v in View::ALL {
                        let on = v == view;
                        ui.text_in_keyed(
                            v.name(),
                            NodeSpec::row()
                                .pad_xy(4.0, 0.0)
                                .on_click(Msg::MemoryView {
                                    pane,
                                    view: v.name().into(),
                                })
                                .cursor(kui_native::CursorShape::Pointer)
                                .label(v.name()),
                            v.name(),
                            small(if on { pal.accent } else { pal.faint }),
                        );
                    }
                });
                // The count and its notes on a line of their own, cut
                // with an ellipsis: in the strip, a long one (a
                // workspace's path, `40 evicted`) wrapped the views
                // onto other rows, so they moved from view to view.
                ui.with_keyed("head", tm.caption(&pal).on_click(tag.clone()), |ui| {
                    ui.text_in(
                        NodeSpec::row().grow_width().clip(),
                        &head,
                        small(pal.dim).ellipsis(),
                    );
                });
                // The filter's line, while one is set: `/` and the
                // field, the caret on it while it has the keys.
                if let Some(f) = filter {
                    ui.with(
                        tm.still_line(&pal, 0)
                            .bg(if filtering { pal.strip } else { Color::TRANSPARENT })
                            .on_click(Msg::MemoryFilter { pane }),
                        |ui| {
                            ui.with(col(2.0).main_align(kui_native::Align::Start), |ui| {
                                ui.text("/", rows::mono(self.face, &pal).color(pal.command))
                            });
                            if self.ed.buffer_of(f).private {
                                ui.text("••••••••", rows::mono(self.face, &pal).color(pal.command));
                            } else {
                                self.field_line(ui, f, filtering, None, self.face);
                            }
                        },
                    );
                }
                ui.with(tm.still_line(&pal, 0), |ui| match view {
                    View::Texts => {
                        ui.with(col(9.0).main_align(kui_native::Align::Start), |ui| {
                            ui.text("took", small(pal.faint))
                        });
                        ui.text_in(tm.rest(), "text", small(pal.faint));
                        ui.with(col(14.0).main_align(kui_native::Align::Start), |ui| {
                            ui.text("from", small(pal.faint))
                        });
                        ui.text_in(col(8.0), "when", small(pal.faint));
                    }
                    View::Recent => {
                        ui.with(col(9.0).main_align(kui_native::Align::Start), |ui| {
                            ui.text("kind", small(pal.faint))
                        });
                        ui.text_in(tm.rest(), "subject", small(pal.faint));
                        ui.text_in(col(8.0), "when", small(pal.faint));
                    }
                    View::Jumps => {
                        ui.with(col(9.0).main_align(kui_native::Align::Start), |ui| {
                            ui.text(if fork { "route" } else { "steps" }, small(pal.faint))
                        });
                        ui.with(col(9.0).main_align(kui_native::Align::Center), |ui| {
                            ui.text("selections", small(pal.faint));
                        });
                        ui.text_in(tm.rest(), "place", small(pal.faint));
                    }
                    View::All if dismissed => {
                        ui.text_in(tm.rest(), "suggestion", small(pal.faint));
                        ui.text_in(col(8.0), "when", small(pal.faint));
                        ui.leaf(col(9.0));
                    }
                    _ => {
                        ui.with(col(9.0).main_align(kui_native::Align::Start), |ui| {
                            ui.text(if view == View::Files { "state" } else { "kind" }, small(pal.faint))
                        });
                        ui.text_in(tm.rest(), "subject", small(pal.faint));
                        ui.with(col(22.0).main_align(kui_native::Align::Start), |ui| {
                            ui.text("signals", small(pal.faint))
                        });
                        ui.text_in(col(8.0), "when", small(pal.faint));
                    }
                });
                // The cursor's row into view when it moved — before the
                // list is built, so the frame that scrolls slices its
                // rows by the offset it scrolls to (the geometry a view
                // reads carries a `set_scroll` made in the same build)
                // rather than a frame late.
                self.memory_pane.page = widgets::rows_in_view(ui, "rows", tm.line_h);
                if reveal && n > 0 {
                    widgets::reveal_row(ui, "rows", cursor, tm.line_h);
                }
                widgets::uniform_list(
                    ui,
                    "rows",
                    NodeSpec::column()
                        .grow_width()
                        .height(Sizing::Grow(if view == View::Jumps && !has_preview { 1.0 } else { 3.0 })),
                    n,
                    tm.line_h,
                    |ui, d| {
                        let i = d;
                        let r = &rows[i];
                        let mut line = tm.line(&pal, d);
                        if i == cursor {
                            line = line.bg(if focused {
                                pal.select
                            } else {
                                pal.select.with_alpha(0.4)
                            });
                        } else if (i == 0 && view == View::Texts)
                            || r.state() == Some(State::OnShow)
                            || matches!(r, Row::Jump { key, .. } if *key == JumpKey::Present || (!gap && *key == JumpKey::Active(jumps_at)))
                        {
                            // The register's text, a buffer on show.
                            line = line.bg(pal.strip);
                        }
                        if dismissed {
                            line = line.role(kui_native::Role::Group);
                        }
                        let payload = Msg::MemoryRow { pane, row: i };
                        let label = match r {
                            Row::Text(t) => format!("moment {}", t + 1),
                            Row::Moment { row, .. } => {
                                format!("memory {} {}", row.key.kind, row.key.subject)
                            }
                            Row::Recent(rr) => format!("recent {} {} {}", rr.at, rr.key.kind, rr.key.subject),
                            Row::Jump { key, .. } => match key {
                                JumpKey::Active(i) => format!("jump {i}"),
                                JumpKey::Present => "jump present".into(),
                                JumpKey::Alternate(i) => format!("jump alternate {i}"),
                            },
                        };
                        ui.with_keyed(
                            &label,
                            line.on_click(payload)
                                .cursor(kui_native::CursorShape::Pointer)
                                .label(label.as_str()),
                            |ui| match r {
                                Row::Text(t) => {
                                    let (took, _, text, from, age) = &texts[*t];
                                    let lines =
                                        text.matches('\n').count() + usize::from(!text.ends_with('\n'));
                                    ui.with(col(9.0).main_align(kui_native::Align::Start), |ui| {
                                        let color = match took {
                                            Took::Yank => pal.insert,
                                            Took::Delete | Took::Change => pal.danger,
                                            Took::Clipboard | Took::Seen => pal.dim,
                                        };
                                        ui.text(took.word(), small(color));
                                    });
                                    ui.with(tm.rest(), |ui| {
                                        ui.text(&preview(text), style().color(pal.fg));
                                        if lines > 1 {
                                            ui.text(
                                                &format!(
                                                    "+{} line{}",
                                                    lines - 1,
                                                    if lines == 2 { "" } else { "s" }
                                                ),
                                                small(pal.faint),
                                            );
                                        }
                                    });
                                    ui.text_in(
                                        col(14.0).main_align(kui_native::Align::Start),
                                        from,
                                        dim(),
                                    );
                                    ui.text_in(
                                        col(8.0),
                                        &crate::settings::ago(*age),
                                        style().color(pal.faint),
                                    );
                                }
                                Row::Moment { row, label, .. } if dismissed => {
                                    ui.text_in(tm.rest(), label, style().ellipsis());
                                    let age = Duration::from_secs((now_s - row.last_at).max(0) as u64);
                                    ui.text_in(col(8.0), &crate::settings::ago(age), small(pal.dim));
                                    ui.text_in_keyed(
                                        "restore",
                                        col(9.0).height(tm.line_h - 2.).center()
                                            .radius(4.).bg(pal.strip).border(1., pal.border)
                                            .hover_bg(pal.hover)
                                            .role(kui_native::Role::Button)
                                            .label(format!("Restore {label}"))
                                            .cursor(kui_native::CursorShape::Pointer)
                                            .on_click(Msg::RestoreOffer { key: row.key.subject.clone() }),
                                        "Restore", small(pal.fg).nowrap(),
                                    );
                                }
                                Row::Moment {
                                    row,
                                    label,
                                    holder,
                                    state,
                                    draft,
                                } => {
                                    ui.with(col(9.0).main_align(kui_native::Align::Start), |ui| {
                                        match state {
                                            Some(s) if view == View::Files => {
                                                let color = match s {
                                                    State::OnShow | State::Hidden => pal.insert,
                                                    State::Saved
                                                    | State::History
                                                    | State::NotOpened
                                                    | State::Remembered => pal.dim,
                                                    State::FileGone | State::NotRestored => pal.danger,
                                                };
                                                ui.text(s.name(), small(color));
                                            }
                                            _ if row.key.kind == crate::marks::KIND => {
                                                let letter = row.key.subject.chars().next().unwrap_or('?');
                                                ui.text(&format!("mark {letter}"), small(pal.accent));
                                            }
                                            _ => ui.text(&row.key.kind, small(pal.dim)),
                                        }
                                    });
                                    ui.with(tm.rest(), |ui| {
                                        let color = if row.pinned > 0 {
                                            pal.accent
                                        } else if holder.is_some() {
                                            pal.fg
                                        } else {
                                            pal.dim
                                        };
                                        ui.text(label, style().color(color));
                                        match row.key.kind.as_str() {
                                            "file" => ui.text(&row.key.subject, small(pal.faint)),
                                            // The language it reads as;
                                            // a file's path after.
                                            crate::languages::SYNTAX_KIND => {
                                                let meta: serde_json::Value =
                                                    serde_json::from_str(&row.meta).unwrap_or_default();
                                                let l = meta.get("language").and_then(|v| v.as_str()).unwrap_or("");
                                                let said = if row.key.subject.starts_with("*.") || row.key.subject == *label {
                                                    format!("as {l}")
                                                } else {
                                                    format!("as {l} · {}", row.key.subject)
                                                };
                                                ui.text(&said, small(pal.faint));
                                            }
                                            // A location's line as it was
                                            // named; a tool's command.
                                            "location" | "tool" => {
                                                let meta: serde_json::Value =
                                                    serde_json::from_str(&row.meta).unwrap_or_default();
                                                let field = if row.key.kind == "tool" { "cmd" } else { "message" };
                                                if let Some(m) = meta.get(field).and_then(|v| v.as_str())
                                                    && !m.is_empty()
                                                {
                                                    ui.text(m, small(pal.faint));
                                                }
                                            }
                                            _ => {}
                                        }
                                    });
                                    // A dismissal has no usage signals. Give that space
                                    // to the version or server name on narrow panes.
                                    if row.key.kind != crate::suggestions::KIND {
                                        ui.with(col(22.0).main_align(kui_native::Align::Start), |ui| {
                                            // A mark has no signals: its line
                                            // as it reads now in their place.
                                            if row.key.kind == crate::marks::KIND {
                                                if let Some(r) = crate::marks::Record::from_meta(&row.meta) {
                                                    ui.text(r.text.trim(), small(pal.faint));
                                                }
                                                return;
                                            }
                                            let mut s = signals(row);
                                            if let Some((bytes, is_draft)) = draft {
                                                if !s.is_empty() {
                                                    s.push_str(" · ");
                                                }
                                                s.push_str(&format!(
                                                    "{} {}",
                                                    if *is_draft { "draft" } else { "history" },
                                                    crate::perf::bytes(*bytes as u64)
                                                ));
                                            }
                                            ui.text(&s, small(pal.faint));
                                        });
                                    }
                                    ui.with(col(8.0), |ui| {
                                        let age = Duration::from_secs((now_s - row.last_at).max(0) as u64);
                                        ui.text(&crate::settings::ago(age), style().color(pal.faint));
                                    });
                                }
                                Row::Recent(rr) => {
                                    ui.text_in(
                                        col(9.0).main_align(kui_native::Align::Start),
                                        &rr.key.kind,
                                        small(pal.dim),
                                    );
                                    ui.with(tm.rest(), |ui| {
                                        let label = if rr.key.kind == "file" {
                                            kawoosh_systems::fs::basename(Path::new(&rr.key.subject))
                                                .unwrap_or_else(|| rr.key.subject.clone())
                                        } else {
                                            rr.key.subject.clone()
                                        };
                                        ui.text(&label, style().color(pal.fg));
                                        if rr.key.kind == "file" {
                                            ui.text(&rr.key.subject, small(pal.faint));
                                        }
                                    });
                                    ui.with(col(8.0), |ui| {
                                        let age = Duration::from_secs((now_s - rr.at).max(0) as u64);
                                        ui.text(&crate::settings::ago(age), style().color(pal.faint));
                                    });
                                }
                                Row::Jump { key, jump, text } => {
                                    let (steps, color) = jump_steps(*key, jumps_at, gap);
                                    let selected = focused && i == cursor;
                                    let steps = if selected { format!("• {steps}") } else { steps };
                                    ui.text_in(
                                        col(9.0).main_align(kui_native::Align::Start),
                                        &steps,
                                        small(if selected { pal.fg } else { color.pick(&pal) }),
                                    );
                                    let count = jump.selection_count();
                                    let (label, color) = if jump.stale() {
                                        (format!("{count} !"), pal.command)
                                    } else {
                                        (count.to_string(), if count > 1 { pal.accent } else { pal.dim })
                                    };
                                    ui.with(col(9.0).main_align(kui_native::Align::Center), |ui| {
                                        ui.text(&label, style().color(color));
                                    });
                                    ui.with(tm.rest(), |ui| {
                                        ui.text(&jump_label(jump), style().color(pal.fg));
                                        ui.text_in(tm.rest(), text.trim(), small(if selected { pal.fg } else { pal.dim }).ellipsis());
                                    });
                                }
                            },
                        );
                    },
                );
                // The detail: a text's lines, a file's draft against
                // the disk, a subject's facts.
                ui.with(tm.strip(&pal).main_align(kui_native::Align::SpaceBetween), |ui| {
                    let head = match rows.get(cursor) {
                        Some(Row::Text(t)) => {
                            let (took, linewise, text, from, age) = &texts[*t];
                            let lines =
                                text.matches('\n').count() + usize::from(!text.ends_with('\n'));
                            format!(
                                "{} from {from} · {lines} line{}{} · {} · {} · {origin}",
                                took.word(),
                                if lines == 1 { "" } else { "s" },
                                if *linewise { ", whole" } else { "" },
                                crate::perf::bytes(text.len() as u64),
                                crate::settings::ago(*age),
                            )
                        }
                        Some(Row::Moment { row, label, .. }) => match &inspect {
                            Some(i) => format!(
                                "{label} · {} · {} state{} · {}",
                                i.disk.name(),
                                i.states,
                                if i.states == 1 { "" } else { "s" },
                                i.hunk
                                    .as_ref()
                                    .map(diff::summary)
                                    .unwrap_or_else(|| "nothing unsaved".into())
                            ),
                            None if row.key.kind == crate::suggestions::KIND => format!(
                                "{label} · dismissed {}",
                                crate::settings::ago(Duration::from_secs(
                                    (now_s - row.last_at).max(0) as u64
                                )),
                            ),
                            None => format!(
                                "{} {} · first {} · {}",
                                row.key.kind,
                                label,
                                crate::settings::ago(Duration::from_secs(
                                    (now_s - row.first_at).max(0) as u64
                                )),
                                signals(row)
                            ),
                        },
                        Some(Row::Recent(rr)) => format!("{} {}", rr.key.kind, rr.key.subject),
                        Some(Row::Jump { jump, .. }) => {
                            jump_detail(jump, jump.buffer.and_then(|id| self.ed.buffers.get(id)))
                        }
                        None if dismissed && all > 0 => "No matching suggestions".into(),
                        None if dismissed => "Dismissed suggestions will appear here".into(),
                        None if view == View::Jumps && n > 0 => String::new(),
                        None if view == View::Jumps && all > 0 => "no matching jumps".into(),
                        None if view == View::Jumps => {
                            "no jumps in this tab yet: a move of a screen or more, another file, gg G n % 'a gd".into()
                        }
                        None => match view {
                            View::Texts => {
                                "nothing remembered yet: a yank, a delete, a paste from the clipboard"
                                    .into()
                            }
                            _ => "nothing remembered yet".into(),
                        },
                    };
                    let current = rows.get(cursor);
                    let stale = matches!(current, Some(Row::Jump { jump, .. }) if jump.stale());
                    ui.text(&head, small(if stale { pal.command } else { pal.dim }));
                    let jump_keys: &[(&[&str], &str)] = &[
                        (&["j", "k"], "preview"),
                        (&["<CR>"], "resume"),
                        (&["<Esc>"], if filter.is_some() { "clear" } else { "stay" }),
                        (&["q"], "close"),
                        (&["x"], "drop"),
                        (&["<C-t>"], "new tab"),
                    ];
                    let filter_keys: &[(&[&str], &str)] = &[
                        (&["<Up>", "<Down>"], "preview"),
                        (&["<CR>"], if view == View::Jumps { "resume" } else { "open" }),
                        (&["<C-c>"], "clear"),
                        (&["<C-t>"], "new tab"),
                    ];
                    let keys: &[(&[&str], &str)] = if filtering {
                        if alternate { filter_keys } else { &filter_keys[..3] }
                    } else if dismissed {
                        &[
                            (&["j", "k"], "move"),
                            (&["x"], "restore"),
                            (&["<Esc>"], "clear"),
                            (&["q"], "close"),
                        ]
                    } else if view == View::Jumps {
                        if matches!(current, Some(Row::Jump { key: JumpKey::Present, .. })) {
                            &jump_keys[..4]
                        } else if alternate {
                            jump_keys
                        } else {
                            &jump_keys[..5]
                        }
                    } else {
                        &[
                            (&["<CR>"], "open"),
                            (&["y"], "recall"),
                            (&["o"], "origin"),
                            (&["x"], "forget"),
                            (&["<Tab>"], "view"),
                            (&["q"], "close"),
                        ]
                    };
                    crate::legends::legend(
                        ui,
                        &self.icons.borrow(),
                        &self.legends,
                        pane,
                        legend,
                        keys,
                        &crate::legends::LegendStyle {
                            keys: crate::icons::KeyStyle::new(small(pal.dim), pal.border),
                            words: small(pal.faint),
                            hover: pal.hover,
                        },
                    );
                });
                if view == View::Jumps {
                    if let Some(jump) = preview_jump {
                        if let Some(path) = &jump.path {
                            ui.text_in(
                                tm.still_line(&pal, 0),
                                &path.display().to_string(),
                                tm.small(pal.dim).ellipsis(),
                            );
                        }
                        if has_preview {
                            self.jump_preview(ui, tm, jump, reveal);
                        }
                    }
                    return;
                }
                let diff_style = tm.diff(&pal, style());
                ui.with_keyed(
                    "detail",
                    NodeSpec::column()
                        .grow_width()
                        .height(Sizing::Grow(2.0))
                        .scroll_y()
                        .clip(),
                    |ui| match rows.get(cursor) {
                        Some(Row::Text(t)) => {
                            let text = &texts[*t].2;
                            let shown: Vec<&str> = text.lines().take(LINES_SHOWN).collect();
                            for (k, l) in shown.iter().enumerate() {
                                ui.with(tm.still_line(&pal, k), |ui| {
                                    ui.text_in(tm.rest(), &l.replace('\t', "    "), style());
                                });
                            }
                            let all = text.lines().count();
                            if all > shown.len() {
                                ui.text_in(
                                    tm.still_line(&pal, shown.len()),
                                    &format!("… {} more", all - shown.len()),
                                    small(pal.faint),
                                );
                            }
                        }
                        Some(Row::Moment { row, draft, .. }) => {
                            let mut facts: Vec<(&str, String)> = vec![
                                ("subject", row.key.subject.clone()),
                                ("kind", row.key.kind.clone()),
                            ];
                            if !row.key.workspace.is_empty() {
                                facts.push(("workspace", row.key.workspace.clone()));
                            }
                            if let Some(i) = &inspect {
                                facts.push(("name", i.name.clone()));
                                facts.push(("language", i.language.clone()));
                                facts.push((
                                    "size",
                                    format!(
                                        "{} in the store · {} line{}",
                                        crate::perf::bytes(draft.map_or(0, |d| d.0) as u64),
                                        i.lines,
                                        if i.lines == 1 { "" } else { "s" }
                                    ),
                                ));
                                facts.push(("history", format!("{} states, at {}", i.states, i.current)));
                                facts.push(("disk", i.disk.name().to_string()));
                            }
                            if row.key.kind == crate::suggestions::KIND {
                                facts.push(("restore", "Press x to show this suggestion again".into()));
                            } else {
                                facts.push(("signals", signals(row)));
                            }
                            if row.key.kind == "file" {
                                facts.push(("line", (meta_line(&row.meta) + 1).to_string()));
                            }
                            if row.pinned > 0 {
                                facts.push(("pinned", format!("#{}", row.pinned)));
                            }
                            for (k, (name, value)) in facts.iter().enumerate() {
                                ui.with(tm.still_line(&pal, k), |ui| {
                                    ui.text_in(col(9.0), name, dim());
                                    ui.text_in(tm.rest(), value, style());
                                });
                            }
                            if let Some(h) = inspect.as_ref().and_then(|i| i.hunk.as_ref()) {
                                diff::rows(ui, diff::lines_of(h), &diff_style);
                            }
                        }
                        _ => {}
                    },
                );
            },
        );
        self.memory_pane.rows = rows;
        if focused {
            self.focus_sink(ui, sink);
        }
    }

    /// Read-only excerpts from the live buffer. One row per selection
    /// (both ends of a multi-line selection), or the neighbourhood
    /// of a location. A stale set never draws a selection highlight.
    fn jump_preview(&mut self, ui: &mut Ui<'_>, tm: Tab, jump: &Jump, reveal: bool) {
        let pal = self.pal;
        let style = rows::mono(self.face, &pal);
        let Some(id) = jump.buffer else { return };
        let buf = &self.ed.buffers[id];
        let sels = jump.selections();
        let first = jump.line.saturating_sub(2);
        let end = (jump.line + 3).min(buf.line_count());
        let n = sels.map_or(end.saturating_sub(first), Selections::len);
        let primary = sels.map_or(jump.line - first, |s| s.primary);
        if reveal {
            widgets::reveal_row(ui, "preview", primary, tm.line_h);
        }
        // Mask a long line just once when several carets share it.
        let mut previous = None;
        widgets::uniform_list(
            ui,
            "preview",
            NodeSpec::column()
                .grow_width()
                .height(Sizing::Grow(2.0))
                .label("jump preview"),
            n,
            tm.line_h,
            |ui, i| {
                let buf = &self.ed.buffers[id];
                let sel = sels.map(|s| s.items[i]);
                let (line, last) = sel.map_or((first + i, first + i), |s| {
                    (buf.line_of(s.start()), buf.line_of(s.end()))
                });
                let number = if line == last {
                    (line + 1).to_string()
                } else {
                    format!("{}–{}", line + 1, last + 1)
                };
                let number = if i == primary {
                    format!("• {number}")
                } else {
                    number
                };
                ui.with(tm.still_line(&pal, i), |ui| {
                    let color = if i == primary { pal.accent } else { pal.dim };
                    ui.text_in(tm.cell(7.0, self.cell.0), &number, tm.small(color));
                    // Give each endpoint its own clipped cell so a long
                    // first line cannot push the last one off screen.
                    for ln in [Some(line), (line != last).then_some(last)]
                        .into_iter()
                        .flatten()
                    {
                        if ln != line {
                            ui.text("…", tm.small(pal.dim));
                        }
                        if previous.as_ref().is_none_or(|(line, _, _)| *line != ln) {
                            let text = self.shown_line(id, ln);
                            let buf = &self.ed.buffers[id];
                            let source = buf.line_range(ln);
                            // Masking and lossy decoding can change byte offsets.
                            let exact = source.len() == text.len() && buf.slice_cow(source) == text;
                            previous = Some((ln, text, exact));
                        }
                        let (_, text, exact) = previous.as_ref().unwrap();
                        let buf = &self.ed.buffers[id];
                        let mark = sel
                            .map(|s| preview_range(buf, s, ln, jump.visual(), jump.linewise()))
                            .filter(|r| *exact && text.get(r.clone()).is_some());
                        ui.with(tm.rest(), |ui| {
                            if let Some(r) = mark {
                                let before = preview_tail(
                                    &text[..r.start],
                                    if line == last { 16 } else { 5 },
                                );
                                let mut selected = if ln == line {
                                    preview_head(&text[r.clone()])
                                } else {
                                    preview_tail(&text[r.clone()], 6)
                                };
                                if jump.visual()
                                    && !jump.linewise()
                                    && ln == last
                                    && sel.is_some_and(|s| {
                                        kawoosh_editor::commands::visual_span(buf, &s, false).end
                                            > buf.line_range(ln).end
                                    })
                                {
                                    selected.push('↵');
                                }
                                let after = preview_head(&text[r.end..]);
                                let lit = if selected.is_empty() {
                                    "│"
                                } else {
                                    &selected
                                };
                                ui.rich_text(
                                    &[
                                        Span::new(&before),
                                        Span::new(lit).bg(pal.select).bold(),
                                        Span::new(&after),
                                    ],
                                    style,
                                );
                            } else {
                                ui.text(
                                    &preview_head(text),
                                    style.color(if i == primary { pal.fg } else { pal.dim }),
                                );
                            }
                        });
                    }
                });
            },
        );
    }
}

fn jump_detail(jump: &Jump, buf: Option<&Buffer>) -> String {
    if jump.stale() {
        return jump.rebuild_message();
    }
    let n = jump.selection_count();
    let noun = if jump.linewise() {
        "linewise selection"
    } else if jump.visual() {
        "characterwise selection"
    } else if jump
        .selections()
        .is_none_or(|s| s.iter().all(Selection::is_empty))
    {
        "caret"
    } else {
        "selection"
    };
    let count = format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
    if let (Some(buf), Some(sels)) = (buf, jump.selections())
        && jump.version == Some(buf.version())
    {
        let anchor = sels.primary().anchor;
        let line = buf.line_of(anchor);
        if line != jump.line || anchor != sels.primary().head {
            let col = buf.char_count(buf.line_start(line)..anchor);
            return format!(
                "{count} · {}:{} → {}:{}",
                line + 1,
                col + 1,
                jump.line + 1,
                jump.col + 1
            );
        }
    }
    format!("{count} · line {}, column {}", jump.line + 1, jump.col + 1)
}

/// Keep the endpoint in view on long lines without splitting a grapheme.
fn preview_tail(text: &str, keep: usize) -> String {
    match text.grapheme_indices(true).rev().nth(keep - 1) {
        Some((i, _)) if i > 0 => format!("…{}", text[i..].replace('\t', "    ")),
        _ => text.replace('\t', "    "),
    }
}

fn preview_head(text: &str) -> String {
    match text.grapheme_indices(true).nth(120) {
        Some((i, _)) => format!("{}…", text[..i].replace('\t', "    ")),
        None => text.replace('\t', "    "),
    }
}

/// The portion of a selection on an endpoint line, in that line's bytes.
/// Visual mode includes the character under the far endpoint.
fn preview_range(
    buf: &Buffer,
    sel: Selection,
    ln: usize,
    visual: bool,
    linewise: bool,
) -> std::ops::Range<usize> {
    let line = buf.line_range(ln);
    if linewise {
        return 0..line.len();
    }
    let end = if visual {
        kawoosh_editor::commands::visual_span(buf, &sel, false).end
    } else {
        sel.end()
    };
    sel.start().saturating_sub(line.start)..end.min(line.end) - line.start
}

/// A jump as a row names it: `name:line`, or `line N` of a buffer with
/// no file.
fn jump_label(j: &Jump) -> String {
    match j.path.as_deref().and_then(kawoosh_systems::fs::basename) {
        Some(name) => format!("{name}:{}", j.line + 1),
        None => format!("line {}", j.line + 1),
    }
}

/// The colour a jump's steps are drawn in.
#[derive(Clone, Copy)]
enum StepColor {
    Here,
    Back,
    Ahead,
    Alternate,
}

impl StepColor {
    fn pick(self, pal: &crate::palette::Pal) -> Color {
        match self {
            StepColor::Here => pal.accent,
            StepColor::Back => pal.dim,
            StepColor::Ahead => pal.faint,
            StepColor::Alternate => pal.insert,
        }
    }
}

/// How far entry `i` is from where the list is: `‹ 2` two `<C-o>`
/// back, `› 1` one `<C-i>` ahead, `here` the entry it is at. From the
/// present, the newest entry is one back.
fn jump_steps(key: JumpKey, at: usize, gap: bool) -> (String, StepColor) {
    let i = match key {
        JumpKey::Active(i) => i,
        JumpKey::Present => return ("here".into(), StepColor::Here),
        JumpKey::Alternate(_) => return ("alternate".into(), StepColor::Alternate),
    };
    if gap && i >= at {
        return (format!("› {}", i + 1 - at), StepColor::Ahead);
    }
    match i.cmp(&at) {
        std::cmp::Ordering::Less => (format!("‹ {}", at - i), StepColor::Back),
        std::cmp::Ordering::Equal => ("here".into(), StepColor::Here),
        std::cmp::Ordering::Greater => (format!("› {}", i - at), StepColor::Ahead),
    }
}

/// A moment's first line, as a row shows it.
fn preview(text: &str) -> String {
    let first = text.lines().next().unwrap_or("");
    let first = first.replace('\t', "    ");
    if first.is_empty() && !text.is_empty() {
        "⏎".into()
    } else {
        first
    }
}

enum Read {
    Text(text_buffer::Buffer),
    Gone,
    TooBig,
}

/// The file's text for a compare, if it is there and not past twice
/// the draft cap.
fn read_disk(path: &Path) -> Read {
    match kawoosh_systems::fs::stat(path) {
        Ok(s) if s.size as usize > 2 * MAX_TEXT => Read::TooBig,
        Ok(_) => match kawoosh_doc::Buffer::from_file(path) {
            Ok(b) => Read::Text(b.text_root()),
            Err(_) => Read::Gone,
        },
        Err(_) => Read::Gone,
    }
}

/// Whether the disk holds the text `base` fingerprints.
fn disk_state(path: &Path, base: Option<Base>) -> Disk {
    let Some(base) = base else {
        return Disk::Unknown;
    };
    match read_disk(path) {
        Read::Text(t) if fingerprint(&t) == base => Disk::Same,
        Read::Text(_) => Disk::Moved,
        Read::Gone => Disk::Gone,
        Read::TooBig => Disk::TooBig,
    }
}

/// The subject a `:memory forget` names: a scratch by its number, a
/// path resolved against the cwd, or a kind's subject as written.
fn key_of_arg(k: &Kawoosh, arg: &str, kind: Option<&str>) -> MomentKey {
    let ws = k.moments.workspace().to_string();
    match kind {
        Some(crate::suggestions::KIND) => MomentKey::new(crate::suggestions::KIND, arg, ""),
        Some(kind) => MomentKey::new(kind, arg, &ws),
        None if arg.starts_with("scratch:") => MomentKey::new("scratch", arg, &ws),
        None => MomentKey::new(
            "file",
            &k.resolve(Path::new(arg)).display().to_string(),
            &ws,
        ),
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    let mut v = vec![
        cmd(
            Spec::new("memory")
                .args(Args::new(&[ArgKind::Text]))
                .doc("the memory pane: texts, files, recent, jumps (the tab's), commands, searches, pins, marks, all (every kind), under `memory.scope`"),
            |k, ctx| match ctx.args.first().map(String::as_str) {
                Some(name) => match View::parse(name) {
                    Some(v) => k.toggle_memory_panel(Some(v)),
                    None => {
                        k.ed.message = format!(
                            "no memory view {name} (texts, files, recent, jumps, commands, searches, pins, marks, all)"
                        )
                    }
                },
                None => k.toggle_memory_panel(None),
            },
        ),
        cmd(
            Spec::new("memory dismissed").doc("review dismissed suggestions and restore them individually"),
            |k, _| k.show_dismissed(),
        ),
        cmd(
            Spec::new("memory files")
                .alias(&["oldfiles", "ol", "bro", "browse"])
                .doc("the files and scratches attended, with their drafts"),
            |k, _| k.toggle_memory_panel(Some(View::Files)),
        ),
        cmd(
            Spec::new("memory recent").doc("the ring: what was attended, in order, newest first"),
            |k, _| k.toggle_memory_panel(Some(View::Recent)),
        ),
        cmd(
            Spec::new("memory jumps")
                .alias(&["jumps", "ju"])
                .doc("preview the tab's jumps and alternate route, with selections"),
            |k, _| k.toggle_memory_panel(Some(View::Jumps)),
        ),
        cmd(
            Spec::new("memory jumps tab")
                .when(&["memory"])
                .doc("open the selected alternate jump route in a new tab"),
            |k, _| k.memory_jump_tab(),
        ),
        cmd(
            Spec::new("memory forget")
                .args(Args::new(&[ArgKind::Text, ArgKind::Text]))
                .doc("forget SUBJECT (a path, scratch:N, or a KIND's subject), its draft with it; bare in the pane, the cursor's row"),
            |k, ctx| match ctx.args.first() {
                Some(arg) => {
                    let key = key_of_arg(k, arg, ctx.args.get(1).map(String::as_str));
                    k.ed.message = match k.forget_moment(&key) {
                        Ok(m) | Err(m) => m,
                    };
                }
                None if k.in_memory_pane() => k.forget_row(),
                None => k.ed.message = "forget what? (:memory forget SUBJECT [KIND])".into(),
            },
        ),
        cmd(
            Spec::new("memory pin")
                .args(Args::new(&[ArgKind::Text]))
                .doc("pin the buffer's file (again: unpin), or the cursor's row in the pane; N opens the Nth pin"),
            |k, ctx| {
                let n = ctx
                    .has_count
                    .then_some(ctx.count)
                    .or_else(|| ctx.args.first().and_then(|a| a.parse().ok()));
                match n {
                    Some(n) => k.open_pin(n),
                    None if k.in_memory_pane() => {
                        k.sync_memory_rows();
                        k.pin_row(k.memory_pane.cursor);
                    }
                    None => k.pin_current(),
                }
            },
        ),
        cmd(
            Spec::new("memory pin move")
                .args(Args::new(&[ArgKind::Text]))
                .doc("move the cursor's pin in the pane, else the buffer's file's, among the workspace's pins: `up`, `down` (a count steps), `first`, `last`, or to N"),
            |k, ctx| {
                let word = ctx.args.first().map(String::as_str).unwrap_or("");
                match PinPlace::parse(word, ctx.count.max(1)) {
                    Some(to) => k.move_pin_here(to),
                    None => {
                        k.ed.message =
                            "move the pin where? (:memory pin move up|down|first|last|N)".into()
                    }
                }
            },
        ),
        cmd(
            Spec::new("memory scope")
                .args(Args::new(&[ArgKind::Text]))
                .doc("the pane's rows this workspace's or every one's (`workspace`, `global`, or as the pane spells them, `@global`; bare flips) for the session"),
            |k, ctx| match ctx.args.first().map(String::as_str) {
                None => k.set_memory_scope(None),
                // The word as the pane's strip draws it, `@global`, too.
                Some(name) => match Scope::parse(name.strip_prefix('@').unwrap_or(name)) {
                    Some(s) => k.set_memory_scope(Some(s)),
                    None => k.ed.message = format!("no memory scope {name} (workspace, global)"),
                },
            },
        ),
        cmd(
            Spec::new("memory recall")
                .when(&["memory"])
                .doc("the pane's cursor text made the register, without putting it"),
            |k, _| k.memory_recall_cursor(),
        ),
        cmd(
            Spec::new("memory filter")
                .args(Args::rest(&[ArgKind::Text]))
                .when(&["memory"])
                .doc("filter the pane's rows by QUERY, typed live in a field (`/`); best match first"),
            |k, ctx| {
                let q = ctx.args.join(" ");
                k.memory_filter((!q.is_empty()).then_some(q.as_str()), ctx.submission.is_some_and(|s| s.private));
            },
        ),
        cmd(
            Spec::new("memory filter done")
                .when(&["field:memory/q"])
                .doc("the keys back to the pane, the filter kept, and the cursor's row taken"),
            |k, _| {
                k.memory_filter_done();
                k.sync_memory_rows();
                k.open_memory_row();
            },
        ),
        cmd(
            Spec::new("memory filter clear")
                .when(&["memory"])
                .doc("the filter cleared, every row back"),
            |k, _| k.memory_filter_clear(),
        ),
        cmd(
            Spec::new("memory origin")
                .when(&["memory"])
                .doc("go to where the pane's cursor row came from"),
            |k, _| k.memory_origin_cursor(),
        ),
        cmd(
            Spec::new("memory clear")
                .bang("revert the buffers holding drafts too")
                .when(&["store"])
                .doc("forget every moment and every history, and vacuum the db"),
            |k, ctx| k.clear_moments(ctx.bang()),
        ),
    ];
    for view in [
        View::Texts,
        View::Commands,
        View::Searches,
        View::Pins,
        View::All,
    ] {
        v.push(cmd(
            Spec::new(&format!("memory {}", view.name())).doc("the memory pane on this view"),
            move |k, _| k.toggle_memory_panel(Some(view)),
        ));
    }
    for scope in Scope::ALL {
        v.push(cmd(
            Spec::new(&format!("memory {}", scope.name())).doc(match scope {
                Scope::Workspace => "the memory pane on this workspace's rows",
                Scope::Global => "the memory pane on every workspace's rows",
            }),
            move |k, _| k.show_memory_scope(scope),
        ));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_preview_excerpts_bound_both_sides_at_whole_graphemes() {
        let long = "e\u{301}".repeat(20_000);
        assert_eq!(preview_head(&long), format!("{}…", "e\u{301}".repeat(120)));
        assert_eq!(preview_tail(&long, 6), format!("…{}", "e\u{301}".repeat(6)));
    }

    #[test]
    fn preview_highlights_the_visual_end_grapheme_in_either_direction() {
        let buf = Buffer::new("preview", "a\n xλ!\n");
        let forward = Selection::new(3, 4);
        let backward = Selection::new(4, 3);
        for selection in [forward, backward] {
            assert_eq!(preview_range(&buf, selection, 1, true, false), 1..4);
            assert_eq!(preview_range(&buf, selection, 1, false, false), 1..2);
            assert_eq!(preview_range(&buf, selection, 1, true, true), 0..5);
        }
        assert_eq!(
            preview_range(&buf, Selection::point(4), 1, true, false),
            2..4
        );
    }

    #[test]
    fn preview_highlights_both_ends_across_a_line_break() {
        let buf = Buffer::new("preview", "a\r\n 25\r\nother");
        for selection in [Selection::new(9, 4), Selection::new(4, 9)] {
            assert_eq!(preview_range(&buf, selection, 1, true, false), 1..3);
            assert_eq!(preview_range(&buf, selection, 2, true, false), 0..2);
            assert_eq!(preview_range(&buf, selection, 2, false, false), 0..1);
            assert_eq!(preview_range(&buf, selection, 2, true, true), 0..5);
        }
    }
}
