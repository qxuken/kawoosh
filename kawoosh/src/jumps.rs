//! Jumps (docs/design/jumps.md): the tab's trail of places left, fed by
//! what happened to the caret rather than by who moved it. After every
//! input event and once a frame the focused editor pane's caret is
//! looked at against where it was last seen there ([`Kawoosh::sync_jumps`]);
//! the place left goes on the list when the move was big — another
//! buffer, a screen or more away — or declared a jump
//! (`Editor::jumping`, Decision 2). `<C-o>` goes back along it, `<C-i>`
//! forward, into the pane each place was left in while it is still in
//! the tab (Decision 3), browser order (Decision 4).
//!
//! A place is carried through its buffer's journal when it is used, and
//! keeps its path, line and column besides: a closed file opens again,
//! a journal that no longer reaches back falls to the line.

mod selection;

use selection::Snapshot;
use std::collections::HashMap;
use std::path::PathBuf;

use kawoosh_doc::{Bias, Buffer, BufferId, Version};
use kawoosh_editor::{Editor, Mode, Selection, Selections, Spec, ViewId, motions};

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::layout::{Content, Place};

/// How many places a list keeps, the oldest dropped past it (vim's).
pub const MAX: usize = 100;

/// A place left. Lines and columns from 0, the column in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump {
    /// The pane's view it was left in.
    pub view: Option<ViewId>,
    pub buffer: Option<BufferId>,
    pub path: Option<PathBuf>,
    /// The caret's byte at `version`; with no version (a session's),
    /// the line and column are the place.
    pub offset: usize,
    pub version: Option<Version>,
    pub line: usize,
    pub col: usize,
    // Only while the original buffer is open. Never part of JumpData.
    snapshot: Option<Snapshot>,
    original: bool,
}

impl Jump {
    pub fn selections(&self) -> Option<&Selections> {
        self.snapshot.as_ref()?.selections()
    }

    pub fn selection_count(&self) -> usize {
        self.snapshot.as_ref().map_or(1, Snapshot::count)
    }

    pub fn visual(&self) -> bool {
        self.snapshot.as_ref().is_some_and(Snapshot::visual)
    }

    pub fn linewise(&self) -> bool {
        self.snapshot.as_ref().is_some_and(Snapshot::linewise)
    }

    pub fn stale(&self) -> bool {
        self.snapshot.as_ref().is_some_and(Snapshot::stale)
    }

    pub(crate) fn rebuild_message(&self) -> String {
        let n = self.selection_count();
        let mut message = format!(
            "Location only · rebuild {n} selection{}",
            if n == 1 { "" } else { "s" }
        );
        if let Some(i) = self.snapshot.as_ref().and_then(Snapshot::conflict) {
            message.push_str(&format!(" · check #{i}"));
        }
        message
    }

    fn live(&self, ed: &Editor) -> bool {
        self.original
            && self
                .buffer
                .and_then(|id| ed.buffers.get(id))
                .is_some_and(|b| !b.private && b.loading().is_none())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpKey {
    Active(usize),
    Present,
    Alternate(usize),
}

/// A tab's list: oldest first, and the entry it is at while going back
/// — `list.len()` at the present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Jumps {
    pub list: Vec<Jump>,
    pub at: usize,
    /// After deleting the current stop, `at` is the next forward stop.
    pub(crate) gap: bool,
    // Both routes start with list[..shared]. Only the active route
    // participates in back/forward, Lua and session persistence.
    shared: usize,
    alternate: Vec<Jump>,
}

impl Jumps {
    pub fn has_fork(&self) -> bool {
        !self.alternate.is_empty()
    }

    fn entry(&self, key: JumpKey) -> Option<&Jump> {
        match key {
            JumpKey::Active(i) => self.list.get(i),
            JumpKey::Alternate(i) => self.alternate.get(i),
            JumpKey::Present => None,
        }
    }

    fn remove(&mut self, i: usize) {
        self.list.remove(i);
        if i < self.at {
            self.at -= 1;
        }
        self.gap &= self.at < self.list.len();
        if i < self.shared {
            self.shared -= 1;
        }
    }

    fn settle(&mut self, ed: &Editor) {
        self.alternate.retain(|j| j.live(ed));
        for j in self.list.iter_mut().chain(&mut self.alternate) {
            settle(ed, j);
        }
    }

    // One budget for both routes. Age out shared places first, then
    // the oldest alternate, before shortening the active trail.
    fn trim(&mut self) {
        while self.list.len() + self.alternate.len() > MAX {
            if self.at == 0 && !self.has_fork() {
                self.list.pop();
            } else if self.has_fork() && (self.shared == 0 || self.at == 0) {
                self.alternate.remove(0);
            } else {
                self.remove(0);
            }
        }
    }

    fn push(&mut self, ed: &Editor, j: Jump) {
        self.settle(ed);
        let split = self.at + usize::from(!self.gap);
        self.gap = false;
        if split < self.list.len() {
            self.shared = split;
            self.alternate = self.list.split_off(self.shared);
            self.alternate.retain(|e| e.live(ed));
        }
        // Revisiting the junction updates the shared stop in place.
        let junction = self.shared == self.list.len()
            && self.list.last().is_some_and(|e| same_place(ed, e, &j));
        for i in (0..self.list.len()).rev() {
            if !alive(ed, &self.list[i])
                || (same_place(ed, &self.list[i], &j)
                    && (!self.has_fork() || i >= self.shared || junction))
            {
                self.remove(i);
            }
        }
        self.list.push(j);
        if junction {
            self.shared = self.list.len();
        }
        self.at = self.list.len();
        self.trim();
    }

    /// Insert the live tip while keeping the chosen index stable
    /// through deduplication. Shared stops belong to both routes.
    fn append_tip(&mut self, ed: &Editor, here: Jump, at: usize) {
        self.at = at;
        let start = if self.has_fork() { self.shared } else { 0 };
        for i in (start..self.list.len()).rev() {
            if same_place(ed, &self.list[i], &here) {
                self.remove(i);
            }
        }
        self.list.push(here);
    }

    /// If the user edited or chose new ranges after returning to a
    /// stop, use their latest set.
    fn remember(&mut self, ed: &Editor, here: Jump) {
        if self.at == self.list.len() {
            self.append_tip(ed, here, self.at);
        } else if !self.gap {
            let current = &mut self.list[self.at];
            if current.view == here.view
                && current.buffer == here.buffer
                && (here.snapshot.is_some() || current.snapshot.is_some() && !current.stale())
            {
                *current = here;
            }
        }
    }

    /// The shared prefix stays in place, so an interior stop can be
    /// resumed with both its predecessors and its successors intact.
    fn switch(&mut self, ed: &Editor, index: usize) {
        let mut leaving = self.list.split_off(self.shared);
        leaving.retain(|j| j.live(ed));
        self.list.append(&mut self.alternate);
        self.alternate = leaving;
        self.at = self.shared + index;
        self.gap = false;
    }
}

/// Where the look last saw a pane's caret.
#[derive(Clone, Debug)]
struct Seen {
    buffer: BufferId,
    path: Option<PathBuf>,
    head: usize,
    line: usize,
    col: usize,
    version: Version,
    snapshot: Option<Snapshot>,
}

impl Seen {
    fn jump(&self, view: ViewId) -> Jump {
        Jump {
            view: Some(view),
            buffer: Some(self.buffer),
            path: self.path.clone(),
            offset: self.head,
            version: Some(self.version),
            line: self.line,
            col: self.col,
            snapshot: self.snapshot.clone(),
            original: true,
        }
    }
}

/// The look's memory: each pane's caret as last seen while it had the
/// keyboard — kept while it has not, so a pane moved under a picker is
/// judged from where it was when the picker opened.
#[derive(Default)]
pub struct Look {
    seen: HashMap<ViewId, Seen>,
    /// The list as last handed to Lua.
    published: Option<Jumps>,
    /// A place gone to in a buffer still arriving from the io thread,
    /// the pane it was gone to in and the buffer: the caret is put
    /// there when the text lands.
    landing: Option<(ViewId, BufferId, Landing)>,
}

/// Where a caret goes once its buffer's text lands: a jump's place, or
/// a line a link named (0-based) at a column (characters, 0-based),
/// else at its first non-blank.
#[derive(Clone, Debug)]
enum Landing {
    Jump(Jump),
    Line(usize, Option<usize>),
}

/// The column (characters) of byte `at` on its line.
fn col_of(b: &Buffer, at: usize) -> usize {
    b.char_count(b.line_start(b.line_of(at))..at)
}

/// `j` carried to its buffer's version now, while the buffer is open
/// and loaded: through the journal, or from its line when the journal
/// no longer reaches back. A place whose buffer closed, or that a
/// session brought back, takes the buffer open on its file again.
fn settle(ed: &Editor, j: &mut Jump) {
    if !j.buffer.is_some_and(|id| ed.buffers.contains_key(id)) {
        j.original = false;
        if let Some(snapshot) = &mut j.snapshot {
            snapshot.invalidate();
        }
        let Some(id) = j.path.as_deref().and_then(|p| ed.buffer_at(p)) else {
            return;
        };
        j.buffer = Some(id);
        j.version = None;
    }
    let Some(b) = j.buffer.and_then(|id| ed.buffers.get(id)) else {
        return;
    };
    if b.private {
        j.snapshot = None;
    }
    if b.loading().is_some() || j.version == Some(b.version()) {
        return;
    }
    if let (Some(snapshot), Some(from)) = (&mut j.snapshot, j.version) {
        snapshot.carry(b, from);
    }
    let carried = j.selections().map(|sels| sels.primary().head).or_else(|| {
        j.version
            .and_then(|v| b.journal().transform_offset(j.offset, v, Bias::Left).ok())
    });
    let at = match carried {
        Some(at) => at.min(b.len()),
        None => {
            let ln = j.line.min(b.line_count().saturating_sub(1));
            motions::offset_at(b, ln, j.col)
        }
    };
    let at = b.floor_char(at);
    j.offset = at;
    j.version = Some(b.version());
    j.line = b.line_of(at);
    j.col = col_of(b, at);
}

/// Whether `j` can still be gone to: its buffer open, or a file — open
/// in another buffer, or still on disk. A file on a host is not asked
/// after: a stat there is a round trip, and `<C-o>` must not wait.
fn alive(ed: &Editor, j: &Jump) -> bool {
    if j.buffer.is_some_and(|id| ed.buffers.contains_key(id)) {
        return true;
    }
    j.path.as_deref().is_some_and(|p| {
        ed.buffer_at(p).is_some() || kawoosh_systems::fs::domain_of(p).is_some() || p.exists()
    })
}

/// Whether two places are one: one line and column of one text — the
/// same open buffer, or the same file — left in one pane. Not the line
/// alone, as vim's: `<A-u>` climbs nodes along one line.
fn same_place(ed: &Editor, a: &Jump, b: &Jump) -> bool {
    if a.view != b.view {
        return false;
    }
    let open = |j: &Jump| j.buffer.filter(|id| ed.buffers.contains_key(*id));
    let same = match (open(a), open(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a.path.is_some() && a.path == b.path,
    };
    same && a.line == b.line && a.col == b.col
}

impl Kawoosh {
    /// The caret of `v` as the look sees it; none while its buffer is
    /// still arriving.
    fn seen_now(&self, v: ViewId) -> Option<Seen> {
        let view = self.ed.views.get(v)?;
        let b = self.ed.buffers.get(view.buffer)?;
        if b.loading().is_some() {
            return None;
        }
        let head = view.sels.primary().head.min(b.len());
        let visual = view.mode == Mode::Visual;
        let lines = visual && view.visual_linewise;
        Some(Seen {
            buffer: view.buffer,
            path: b.path.clone(),
            head,
            line: b.line_of(head),
            col: col_of(b, head),
            version: b.version(),
            snapshot: if b.private {
                None
            } else {
                self.jump_look
                    .seen
                    .get(&v)
                    .filter(|old| old.buffer == view.buffer && old.version == b.version())
                    .and_then(|old| old.snapshot.as_ref())
                    .filter(|snapshot| snapshot.matches(&view.sels, visual, lines))
                    .cloned()
                    .or_else(|| Snapshot::capture(&view.sels, visual, lines, b))
            },
        })
    }

    /// The list of the tab (or the dock) the keyboard is in.
    pub fn jumps(&self) -> &Jumps {
        &self.layout.focused_home().jumps
    }

    /// After every input event and once a frame (Decision 1): the
    /// focused pane's caret against where it was last seen there; the
    /// place left goes on the list when the move was big or declared.
    /// A step that edited the text carried the caret, and while the
    /// prompt is open its preview does: neither is a move.
    pub(crate) fn sync_jumps(&mut self) {
        self.land_jump();
        let declared = std::mem::take(&mut self.ed.jumping);
        let views = &self.ed.views;
        self.jump_look.seen.retain(|v, _| views.contains_key(*v));
        let Some(v) = self.focused_view() else {
            return;
        };
        let Some(now) = self.seen_now(v) else {
            return;
        };
        // While the prompt is open the pane is only first seen: its
        // move is judged when the prompt closes.
        if self.ed.prompt_view().is_some() {
            self.jump_look.seen.entry(v).or_insert(now);
            return;
        }
        let Some(old) = self.jump_look.seen.insert(v, now.clone()) else {
            return;
        };
        let other = old.buffer != now.buffer;
        if !other && (old.head == now.head || old.version != now.version) {
            return;
        }
        let rows = self.ed.views[v].rows.max(1);
        let far = old.line.abs_diff(now.line) >= rows;
        // A declared jump at any distance, along its line too.
        if other || far || declared {
            self.push_jump(old.jump(v));
        }
    }

    fn push_jump(&mut self, j: Jump) {
        self.layout.focused_home_mut().jumps.push(&self.ed, j);
    }

    /// `jump back` (`<C-o>`), COUNT places; from the present, the
    /// present goes on the list first, so `<C-i>` comes back to it.
    pub(crate) fn jump_back(&mut self, n: usize) {
        self.sync_jumps();
        let here = self
            .focused_view()
            .and_then(|v| self.seen_now(v).map(|s| s.jump(v)));
        let ed = &self.ed;
        let js = &mut self.layout.focused_home_mut().jumps;
        js.settle(ed);
        if let Some(h) = &here {
            js.remember(ed, h.clone());
            js.trim();
        }
        let from = js.at;
        self.jump_step(from, n, false, here.as_ref());
    }

    /// `jump forward` (`<C-i>`), COUNT places.
    pub(crate) fn jump_forward(&mut self, n: usize) {
        self.sync_jumps();
        let here = self
            .focused_view()
            .and_then(|v| self.seen_now(v).map(|s| s.jump(v)));
        let ed = &self.ed;
        let js = &mut self.layout.focused_home_mut().jumps;
        js.settle(ed);
        if js.at < js.list.len()
            && let Some(h) = &here
        {
            js.remember(ed, h.clone());
        }
        let from = js.at;
        self.jump_step(from, n, true, here.as_ref());
    }

    /// `n` entries on from `from`, the dead stepped over, and one at
    /// the caret's own place; gone to.
    fn jump_step(&mut self, from: usize, n: usize, forward: bool, here: Option<&Jump>) {
        let ed = &self.ed;
        let js = &mut self.layout.focused_home_mut().jumps;
        let mut i = from;
        let mut gap = forward && js.gap;
        let mut previous = here;
        let mut left = n.max(1);
        let target = loop {
            let next = if std::mem::take(&mut gap) {
                Some(i)
            } else if forward {
                i.checked_add(1).filter(|&k| k < js.list.len())
            } else {
                i.checked_sub(1).filter(|&k| k < js.list.len())
            };
            let Some(k) = next else {
                break None;
            };
            i = k;
            let e = &js.list[k];
            if !alive(ed, e) || previous.is_some_and(|h| same_place(ed, e, h)) {
                continue;
            }
            previous = Some(e);
            left -= 1;
            if left == 0 {
                break Some(k);
            }
        };
        let Some(k) = target else {
            self.ed.message = if js.list.is_empty() {
                "no jumps".into()
            } else if forward {
                "at the newest jump".into()
            } else {
                "at the oldest jump".into()
            };
            return;
        };
        js.gap = false;
        js.at = k;
        let j = js.list[k].clone();
        self.go_jump(&j);
    }

    /// Goes to `j` (Decision 3): into the pane it was left in while it
    /// is still in the tab — switched back to the buffer when it shows
    /// another — else the focused editor pane, or one opened. The move
    /// is the list's own, so the look is told where the caret is now.
    pub(crate) fn go_jump(&mut self, j: &Jump) -> bool {
        let open = j.buffer.filter(|id| self.ed.buffers.contains_key(*id));
        let id = match (open, &j.path) {
            (Some(id), _) => id,
            (None, Some(p)) => match self.buffer_for(&p.clone()) {
                Some(id) => id,
                None => return false,
            },
            (None, None) => return false,
        };
        let mut panes = Vec::new();
        self.layout.focused_home().panes(&mut panes);
        let pane = j
            .view
            .and_then(|v| panes.iter().copied().find(|p| self.view_of(*p) == Some(v)));
        let v = match pane {
            Some(p) => {
                self.layout.focus(p);
                self.view_of(p)
            }
            None => {
                self.focused_view()
                    .or_else(|| {
                        let p = self.memory_back_pane().filter(|p| panes.contains(p))?;
                        self.layout.focus(p);
                        self.view_of(p)
                    })
                    .or_else(|| {
                        let p = panes.iter().copied().find(|p| {
                            matches!(self.layout.content(*p), Some(Content::Editor(_)))
                        })?;
                        self.layout.focus(p);
                        self.view_of(p)
                    })
            }
        };
        let v = match v {
            Some(v) => v,
            None => {
                let v = self.ed.add_view(id);
                self.layout.open(Content::Editor(v), Place::Column);
                v
            }
        };
        // A mouse jump can leave Insert in this very buffer. Finish
        // its undo entry before restoring the destination's mode.
        self.ed.cancel_pending_input(v);
        if self.ed.mode(v) == Mode::Insert {
            self.ed.leave_for_another_buffer(v);
        }
        self.show_buffer(v, id);
        self.ed.jumping = false;
        let mut j = j.clone();
        if open.is_none() {
            j.version = None;
        }
        j.buffer = Some(id);
        if self.ed.buffers[id].loading().is_some() {
            self.jump_look.landing = Some((v, id, Landing::Jump(j)));
        } else {
            self.jump_look.landing = None;
            self.place_jump(v, &j);
        }
        true
    }

    /// The caret of `v` at `j` in its buffer, and the look told so.
    fn place_jump(&mut self, v: ViewId, j: &Jump) {
        let Some(b) = j.buffer.and_then(|id| self.ed.buffers.get(id)) else {
            return;
        };
        let at = if j.version == Some(b.version()) {
            j.offset.min(b.len())
        } else {
            let ln = j.line.min(b.line_count().saturating_sub(1));
            motions::offset_at(b, ln, j.col)
        };
        let at = b.floor_char(at);
        let restored = j
            .selections()
            .filter(|_| !b.private && j.version == Some(b.version()));
        let visual = restored.is_some() && j.visual();
        self.ed
            .set_mode(v, if visual { Mode::Visual } else { Mode::Normal });
        let view = &mut self.ed.views[v];
        view.visual_linewise = visual && j.linewise();
        view.sels = restored
            .cloned()
            .unwrap_or_else(|| Selections::single(Selection::point(at)));
        if j.stale() {
            self.ed.message = j.rebuild_message();
        }
        view.goal_col = None;
        if let Some(s) = self.seen_now(v) {
            self.jump_look.seen.insert(v, s);
        }
    }

    /// The caret of `v` on `line` (0-based) at `col` (characters,
    /// 0-based), else at its first non-blank: a link's place (a
    /// terminal's `path:line:col`). In a buffer still arriving, once it
    /// lands.
    pub(crate) fn place_at_line(&mut self, v: ViewId, line: usize, col: Option<usize>) {
        let id = self.ed.views[v].buffer;
        if self.ed.buffers[id].loading().is_some() {
            self.jump_look.landing = Some((v, id, Landing::Line(line, col)));
        } else {
            self.place_line(v, line, col);
        }
    }

    fn place_line(&mut self, v: ViewId, line: usize, col: Option<usize>) {
        let buf = self.ed.buffer_of(v);
        let ln = line.min(buf.line_count().saturating_sub(1));
        let off = match col {
            Some(c) => motions::offset_at(buf, ln, c),
            None => motions::first_nonblank(buf, ln),
        };
        self.ed.views[v].sels = Selections::single(Selection::point(off));
        self.ed.views[v].goal_col = None;
    }

    /// The place gone to while its buffer was arriving, once it has:
    /// the caret put there while the pane still shows it — and, for a
    /// jump's, the look told, so the text landing is no move of its own.
    fn land_jump(&mut self) {
        let Some((v, id, _)) = &self.jump_look.landing else {
            return;
        };
        let b = self
            .ed
            .views
            .get(*v)
            .filter(|view| view.buffer == *id)
            .and_then(|view| self.ed.buffers.get(view.buffer));
        match b {
            Some(b) if b.loading().is_some() => {}
            Some(_) => match self.jump_look.landing.take() {
                Some((v, _, Landing::Jump(j))) => self.place_jump(v, &j),
                // The look has not seen the buffer while it arrived:
                // its next sync takes the link's move as the jump it is.
                Some((v, _, Landing::Line(line, col))) => self.place_line(v, line, col),
                None => {}
            },
            None => self.jump_look.landing = None,
        }
    }
}

impl Kawoosh {
    /// Private buffers keep their ordinary positions only. Dropping a
    /// buffer ends the lifetime of every selection made in that buffer.
    pub(crate) fn forget_jump_ranges(&mut self, id: BufferId) {
        for tab in self
            .layout
            .tabs
            .iter_mut()
            .chain(&mut self.layout.dock)
            .chain(&mut self.layout.closed_tabs)
        {
            let js = &mut tab.jumps;
            js.alternate.retain(|j| j.buffer != Some(id));
            for j in &mut js.list {
                if j.buffer == Some(id) {
                    j.snapshot = None;
                    j.original = false;
                }
            }
        }
        for seen in self.jump_look.seen.values_mut().filter(|s| s.buffer == id) {
            seen.snapshot = None;
        }
        self.jump_look.published = None;
    }

    /// Show both tips before their common source. The current location
    /// is a preview only until we actually leave it.
    pub(crate) fn jump_rows(&mut self) -> Vec<crate::memory::Row> {
        let here = self
            .memory_jump_back()
            .and_then(|v| self.seen_now(v).map(|s| s.jump(v)));
        let ed = &self.ed;
        let js = &mut self.layout.focused_home_mut().jumps;
        js.settle(ed);
        if js.at < js.list.len()
            && ed.prompt_view().is_none()
            && let Some(h) = &here
        {
            js.remember(ed, h.clone());
        }
        let mut rows = Vec::new();
        if js.has_fork()
            && js.at == js.list.len()
            && let Some(j) = here.filter(|j| j.live(ed))
        {
            rows.push((JumpKey::Present, j));
        }
        for i in (0..=js.list.len()).rev() {
            if i == js.shared {
                rows.extend(
                    js.alternate
                        .iter()
                        .enumerate()
                        .rev()
                        .map(|(k, j)| (JumpKey::Alternate(k), j.clone())),
                );
            }
            if i > 0 {
                rows.push((JumpKey::Active(i - 1), js.list[i - 1].clone()));
            }
        }
        rows.into_iter()
            .map(|(key, jump)| {
                let text = jump
                    .buffer
                    .filter(|id| {
                        self.ed
                            .buffers
                            .get(*id)
                            .is_some_and(|b| jump.line < b.line_count())
                    })
                    .map(|id| self.shown_line(id, jump.line))
                    .unwrap_or_default();
                crate::memory::Row::Jump { key, jump, text }
            })
            .collect()
    }

    /// Keyboard and mouse must act on the same stop that was previewed,
    /// even if another pane edited the buffer between paint and Enter.
    fn check_jump(&mut self, key: JumpKey, shown: &Jump) -> bool {
        let js = &mut self.layout.focused_home_mut().jumps;
        js.settle(&self.ed);
        if js.entry(key) == Some(shown) {
            true
        } else {
            self.ed.message = "Jump changed · check the preview again".into();
            false
        }
    }

    pub(crate) fn drop_jump(&mut self, key: JumpKey, shown: &Jump) {
        if !self.check_jump(key, shown) {
            return;
        }
        let js = &mut self.layout.focused_home_mut().jumps;
        match key {
            JumpKey::Active(i) => {
                if i == js.at {
                    js.gap = true;
                }
                js.remove(i);
            }
            JumpKey::Alternate(i) => {
                js.alternate.remove(i);
            }
            JumpKey::Present => return,
        }
        self.ed.message = "jump dropped".into();
    }

    pub(crate) fn jump_to_entry(&mut self, key: JumpKey, shown: &Jump, back: Option<ViewId>) {
        if key == JumpKey::Present {
            if let Some(p) = self.memory_back_pane() {
                self.layout.focus(p);
            }
            return;
        }
        if !self.check_jump(key, shown) || !alive(&self.ed, shown) {
            return;
        }
        let here = back.and_then(|v| self.seen_now(v).map(|s| s.jump(v)));
        let ed = &self.ed;
        let js = &mut self.layout.focused_home_mut().jumps;
        match key {
            JumpKey::Active(i) => {
                if js.at == js.list.len()
                    && let Some(h) = here.filter(|h| !same_place(ed, h, shown))
                {
                    js.append_tip(ed, h, i);
                } else {
                    js.at = i;
                }
                js.gap = false;
            }
            JumpKey::Alternate(i) => {
                if let Some(h) = here {
                    js.remember(ed, h);
                }
                js.switch(ed, i);
            }
            JumpKey::Present => return,
        }
        js.trim();
        self.go_jump(shown);
    }

    /// The focused tab's list to Lua (`kawoosh.memory { jumps = true }`),
    /// when it changed since it was last published.
    pub(crate) fn publish_jumps(&mut self) {
        let Some(rt) = self.scripting.rt.clone() else {
            return;
        };
        if self.jump_look.published.as_ref() == Some(self.jumps()) {
            return;
        }
        let js = self.jumps().clone();
        let snap: Vec<kawoosh_lua::JumpSnap> = js
            .list
            .iter()
            .enumerate()
            .rev()
            .map(|(i, j)| kawoosh_lua::JumpSnap {
                path: j.path.as_ref().map(|p| p.display().to_string()),
                line: j.line + 1,
                col: j.col + 1,
                buffer: j
                    .buffer
                    .filter(|id| self.ed.buffers.contains_key(*id))
                    .map(kawoosh_lua::handle_of),
                current: !js.gap && i == js.at,
            })
            .collect();
        rt.set_jumps(std::rc::Rc::new(snap));
        self.jump_look.published = Some(js);
    }
}

/// A session's list as a tab's again: the places by their paths, each
/// in the pane `view_of` finds by its ordinal.
pub(crate) fn restore(
    data: &[crate::session::JumpData],
    at: Option<usize>,
    view_of: impl Fn(usize) -> Option<ViewId>,
) -> Jumps {
    let list: Vec<Jump> = data
        .iter()
        .take(MAX)
        .map(|d| Jump {
            view: d.pane.and_then(&view_of),
            buffer: None,
            path: Some(d.path.clone()),
            offset: 0,
            version: None,
            line: d.line,
            col: d.col,
            snapshot: None,
            original: false,
        })
        .collect();
    let at = at.filter(|a| *a < list.len()).unwrap_or(list.len());
    Jumps {
        list,
        at,
        ..Jumps::default()
    }
}

impl Kawoosh {
    /// Tab `t`'s list as a session keeps it (Decision 5): a file's
    /// places, where they are now, each with its pane's ordinal among
    /// `panes` (the ones the session keeps); a scratch's go.
    pub(crate) fn jumps_data(
        &self,
        t: &crate::layout::Tab,
        panes: &[crate::layout::PaneId],
    ) -> (Vec<crate::session::JumpData>, Option<usize>) {
        let mut out = Vec::new();
        let mut at = None;
        for (i, j) in t.jumps.list.iter().enumerate() {
            if !t.jumps.gap && i == t.jumps.at {
                at = Some(out.len());
            }
            let Some(path) = &j.path else {
                continue;
            };
            let mut j = j.clone();
            settle(&self.ed, &mut j);
            let pane = j
                .view
                .and_then(|v| panes.iter().position(|p| self.view_of(*p) == Some(v)));
            out.push(crate::session::JumpData {
                path: self.resolve(path),
                line: j.line,
                col: j.col,
                pane,
            });
        }
        (out, at)
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("jump back").doc("back along the tab's jumps, COUNT places (`<C-o>`)"),
            |k, ctx| k.jump_back(ctx.count),
        ),
        cmd(
            Spec::new("jump forward").doc("forward along the tab's jumps, COUNT places (`<C-i>`)"),
            |k, ctx| k.jump_forward(ctx.count),
        ),
    ]
}
