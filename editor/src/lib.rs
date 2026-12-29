//! `editor`: the modal engine. Buffers from `doc`, views onto them with
//! selection sets, a mode, a command registry and a keymap tree (mvp.md
//! Decision 4; kui.md D5). No UI types: the shell feeds it key strokes and
//! text, reads its state to draw, and drains its [`Effect`]s.

pub mod command;
pub mod commands;
pub mod conflicts;
pub mod diagnostics;
pub mod disk;
pub mod editorconfig;
mod edits;
pub mod host;
pub mod hunks;
pub mod keymap;
pub mod masks;
pub mod motions;
pub mod multi;
pub mod repeat;
pub mod replace;
pub mod search;
pub mod selection;
pub mod settings;
pub mod tool_catalog;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

pub use command::{
    ArgKind, Args, BufFacts, CharArg, Command, Cond, Ctx, Facts, FnCommand, Form, Invocation, Kind,
    MotionKind, Registry, Spec, fact_words,
};
pub use conflicts::{Conflict, Take};
pub use hunks::{Base, Blame, BlameRow, LineHunk, Sign};
pub use kawoosh_doc::Hunk;
use kawoosh_doc::{Buffer, BufferId, Version};
pub use keymap::{Binding, KeyStroke, Keymap, Lookup, Mode};
pub use multi::{Excerpt, Grow, Multi, MultiLine, Part};
pub use repeat::Step;
pub use selection::{Selection, Selections};
pub use settings::{Decl, Layer, Scope, Setting, SettingKind, Settings};

use slotmap::{SlotMap, new_key_type};

new_key_type! {
    /// A view: one window's cursor and scroll onto a buffer. Views
    /// outlive panes (mvp.md Decision 5).
    pub struct ViewId;
}

/// The place a buffer's own maps live in: `buffer#ID`, its handle
/// as Lua has it (docs/design/local-maps.md).
pub fn buffer_scope(id: BufferId) -> String {
    format!("buffer#{}", slotmap::Key::data(&id).as_ffi())
}

impl ViewId {
    /// The id as one integer, for a message that crosses a crate that
    /// cannot name the type (a thread's answer through the io channel);
    /// [`ViewId::from_ffi`] is the way back.
    pub fn to_ffi(self) -> u64 {
        slotmap::Key::data(&self).as_ffi()
    }

    pub fn from_ffi(v: u64) -> Self {
        <Self as From<slotmap::KeyData>>::from(slotmap::KeyData::from_ffi(v))
    }
}

#[derive(Clone, Debug)]
pub struct View {
    pub buffer: BufferId,
    pub sels: Selections,
    /// The edit that explicitly placed these carets, as opposed to a
    /// background edit or another view moving their offsets.
    pub placed_by_edit: Option<(BufferId, Version)>,
    /// First visible line; the shell keeps it in range of the caret.
    pub top: usize,
    /// Horizontal scroll, logical px, for a line wider than the pane; the
    /// shell keeps it in range of the caret and clamps it to the content.
    pub left: f32,
    /// Visible rows, written by the shell each frame, read by paging.
    pub rows: usize,
    /// The lines kept above and below the caret as the shell last drew
    /// the view — its pane's `scrolloff`, which may be its own
    /// (pane-settings.md) — read by `H` `M` `L`; `None` until drawn.
    pub scrolloff: Option<usize>,
    /// The caret as the shell last drew the view, written each frame:
    /// the view follows its caret when it moved since, and not when the
    /// pane changed size under it.
    pub drawn_caret: Option<(BufferId, usize)>,
    /// The column `j`/`k` aim for, in chars, across short lines.
    pub goal_col: Option<usize>,
    /// The mode is the view's, not the editor's (Zed's model): a
    /// buffer pane sits in normal mode while a field beside it takes
    /// typing in insert mode, and two panes on one buffer can differ.
    pub mode: Mode,
    // Corrections to a concealed paste belong to the same Insert
    // change. A suffix without its opening command cannot be replayed.
    private_insert: bool,
    pub visual_linewise: bool,
    /// A bare v or V has the same offsets as a successful one-character
    /// selection. Keep it bare across unsuccessful motions and prefixes.
    pub visual_bare: bool,
    /// The selections a snippet's field made (completion.md Decision
    /// 7): while they are the view's exactly, insert mode's typing goes
    /// over them. Any other selection in insert mode — one an undo put
    /// back, a drag's — is typed at its caret, as ever.
    pub fill: Option<Selections>,
    // Logical insertion sites can coincide or land between the scalars
    // of a grapheme while it is being composed. Only show snapped carets.
    change_sites: Option<ChangeSites>,
}

#[derive(Clone, Debug)]
struct ChangeSites {
    buffer: BufferId,
    version: Version,
    collapsed: Selections,
    sites: Selections,
    // Each stream starts at its own byte, even when adjacent input
    // combines into one grapheme in the displayed buffer.
    starts: Vec<usize>,
}

impl View {
    /// A visual operator stays armed only while it still covers exactly
    /// the same text after a change in a different view.
    fn check_visual_span(&mut self, buf: &Buffer, expected: Option<Vec<std::ops::Range<usize>>>) {
        if !expected.is_some_and(|ranges| {
            self.sels
                .iter()
                .map(|s| commands::visual_span(buf, s, self.visual_linewise))
                .eq(ranges)
        }) {
            self.mode = Mode::Normal;
            self.visual_linewise = false;
            self.visual_bare = false;
            self.place_selections(Selections::single(Selection::point(
                self.sels.primary().head,
            )));
        }
    }

    /// Explicit caret placement supersedes coincident insertion sites.
    pub fn place_selections(&mut self, sels: Selections) {
        self.change_sites = None;
        self.sels = sels;
        self.goal_col = None;
    }

    pub fn new(buffer: BufferId) -> Self {
        Self {
            buffer,
            sels: Selections::default(),
            placed_by_edit: None,
            top: 0,
            left: 0.0,
            rows: 24,
            scrolloff: None,
            drawn_caret: None,
            goal_col: None,
            mode: Mode::Normal,
            private_insert: false,
            visual_linewise: false,
            visual_bare: false,
            fill: None,
            change_sites: None,
        }
    }
}

/// The state a command began from: the piece-tree root (O(1),
/// structurally shared) and the selections then.
#[derive(Clone, Debug)]
struct Checkpoint {
    // Sync can infer the new text without knowing which copy changed.
    ambiguous: bool,
    root: text_buffer::Buffer,
    sels: Selections,
}

/// One state of a buffer in its undo tree (mvp.md: undo is retained
/// roots, so a state is a root and a branch costs nothing to keep).
#[derive(Clone, Debug)]
struct Node {
    /// Ordered offsets from the parent. Roots alone cannot distinguish
    /// identical occurrences or the unchanged space between edits.
    edits: Option<Rc<[kawoosh_doc::Edit]>>,
    root: text_buffer::Buffer,
    /// The selections to put back on arriving: where the text was left
    /// when this state was last stepped or edited away from.
    sels: Selections,
    parent: Option<usize>,
    /// The child last stepped to or made from here: where redo goes.
    child: Option<usize>,
    /// The state's place in time, over the whole tree: `g-` and `g+`
    /// walk by it.
    seq: u64,
    /// When the change that made it was made; `None` for the original.
    at: Option<Instant>,
}

/// A buffer's undo tree. `nodes` is in the order made, so a parent is
/// before its children and the root is first; a pruned tree keeps that.
#[derive(Default, Debug)]
struct History {
    nodes: Vec<Node>,
    /// The node the text is at.
    current: usize,
    next_seq: u64,
    /// The checkpoint taken when the current command (or insert session)
    /// began, and the version then; a node if the version moved.
    open: Option<(Checkpoint, Version)>,
}

/// How many states a buffer's undo tree keeps: past it, the root and
/// every branch not under the text now go, oldest first.
const HISTORY_MAX: usize = 1000;

impl History {
    /// The child of `node` on the way to `current`, if `current` is
    /// under it.
    fn towards_current(&self, node: usize) -> Option<usize> {
        let mut n = self.current;
        while let Some(p) = self.nodes[n].parent {
            if p == node {
                return Some(n);
            }
            n = p;
        }
        None
    }

    /// Past the cap: the root goes, with every branch off it that the
    /// text now is not under, and the child on the way to the text
    /// becomes the root — until the tree fits, or the text is at the
    /// root.
    fn prune(&mut self) {
        while self.nodes.len() > HISTORY_MAX {
            let Some(keep) = self.towards_current(0) else {
                return;
            };
            // A parent is before its children, so one pass says what
            // is under `keep`.
            let mut under = vec![false; self.nodes.len()];
            let mut index = vec![usize::MAX; self.nodes.len()];
            let mut kept = Vec::with_capacity(self.nodes.len() - 1);
            for (i, n) in self.nodes.iter().enumerate() {
                under[i] = i == keep || n.parent.is_some_and(|p| under[p]);
                if under[i] {
                    index[i] = kept.len();
                    let mut n = n.clone();
                    n.parent = n.parent.filter(|_| i != keep).map(|p| index[p]);
                    kept.push(n);
                }
            }
            for n in &mut kept {
                n.child = n.child.filter(|c| under[*c]).map(|c| index[c]);
            }
            self.current = index[self.current];
            self.nodes = kept;
        }
    }

    /// The edits a sibling view must cross on a trip between branches.
    /// Older drafts only have roots, so each missing edge
    /// falls back to a diff of that particular parent and child.
    fn path_edits(
        &self,
        up: &[usize],
        down: &[usize],
        meet: usize,
    ) -> (kawoosh_doc::Journal, bool) {
        let mut path = kawoosh_doc::Journal::new();
        let mut exact = true;
        let mut walk = |i: usize, reverse: bool| {
            let node = &self.nodes[i];
            if let Some(edits) = &node.edits {
                if reverse {
                    for e in edits.iter().rev() {
                        path.record(kawoosh_doc::Edit {
                            range: e.range.start..e.range.start + e.new_len,
                            new_len: e.removed(),
                        });
                    }
                } else {
                    for e in edits.iter() {
                        path.record(e.clone());
                    }
                }
            } else {
                exact = false;
                let parent = &self.nodes[node.parent.expect("edge has a parent")].root;
                path.record(if reverse {
                    kawoosh_doc::diff_trees(&node.root, parent)
                } else {
                    kawoosh_doc::diff_trees(parent, &node.root)
                });
            }
        };
        for &i in up.iter().take_while(|&&i| i != meet) {
            walk(i, true);
        }
        for &i in down.iter().rev().skip_while(|&&i| i != meet).skip(1) {
            walk(i, false);
        }
        (path, exact)
    }

    /// Whether the open checkpoint has typing past it at `version`.
    fn pending(&self, version: Version) -> bool {
        self.open.as_ref().is_some_and(|(_, v0)| *v0 != version)
    }

    /// The node with the greatest seq under `seq`, or the least over it.
    fn by_seq(&self, seq: u64, older: bool) -> Option<usize> {
        if older {
            self.nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.seq < seq)
                .max_by_key(|(_, n)| n.seq)
                .map(|(i, _)| i)
        } else {
            self.nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.seq > seq)
                .min_by_key(|(_, n)| n.seq)
                .map(|(i, _)| i)
        }
    }
}

/// One state of a buffer's undo tree with its text, as
/// [`Editor::history_states`] hands it out and
/// [`Editor::set_history_states`] takes it back: a draft's history.
#[derive(Clone, Debug)]
pub struct HistoryState {
    /// Exact parent-to-child changes where available.
    pub edits: Option<Rc<[kawoosh_doc::Edit]>>,
    pub root: text_buffer::Buffer,
    pub sels: Selections,
    pub parent: Option<usize>,
    pub child: Option<usize>,
    pub seq: u64,
    pub at: Option<Instant>,
}

/// One state of a buffer's undo tree, as [`Editor::history`] lists
/// them: what the text was at one point, what made it so from its
/// parent, and where it sits in the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    /// The change that made this state from its parent; `None` for the
    /// root — the text as opened, or, past a thousand changes, the
    /// oldest kept.
    pub change: Option<Change>,
    /// The parent's index in the list; `None` for the root.
    pub parent: Option<usize>,
    /// The state's place in time over the whole tree, the root 0.
    pub seq: u64,
    /// When the change was made; `None` for the root.
    pub at: Option<Instant>,
    /// This is the text now.
    pub current: bool,
    /// This is the text on disk, or what the buffer was filled with:
    /// stepping to it leaves the buffer clean.
    pub saved: bool,
    /// This is insert mode's typing in progress — a state once the
    /// mode ends, and what `u` takes back until then.
    pub pending: bool,
}

/// One change between two states of the history, read as one edit —
/// the span between the two texts' common prefix and suffix
/// (`diff_trees`) — with the text it put in and took out, clipped for a
/// row ([`Change::SNIPPET`] chars, a newline as `⏎`, a tab as `⇥`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The line the change starts on, from 1, in the text before it.
    pub line: usize,
    /// Bytes taken out and put in.
    pub removed: usize,
    pub inserted: usize,
    pub removed_text: String,
    pub inserted_text: String,
}

impl Change {
    /// How many chars of each side's text a change carries.
    pub const SNIPPET: usize = 40;

    fn between(old: &text_buffer::Buffer, new: &text_buffer::Buffer) -> Self {
        let edit = kawoosh_doc::diff_trees(old, new);
        let removed = edit.removed();
        let inserted = edit.new_len;
        Self {
            line: old.line_of_offset(edit.range.start) + 1,
            removed,
            inserted,
            removed_text: snippet(old, edit.range.clone()),
            inserted_text: snippet(new, edit.range.start..edit.range.start + inserted),
        }
    }
}

/// The first [`Change::SNIPPET`] chars of `range`, one line, `…` when
/// there was more. Reads at most what a snippet can hold, so a
/// thousand-line paste costs a row a few bytes.
fn snippet(text: &text_buffer::Buffer, range: Range<usize>) -> String {
    let end = range.end.min(range.start + Change::SNIPPET * 4);
    let bytes = text.collect_range(range.start..end);
    let mut out = String::new();
    let text = String::from_utf8_lossy(&bytes);
    let mut chars = text.chars();
    for c in chars.by_ref().take(Change::SNIPPET) {
        out.push(match c {
            '\n' => '⏎',
            '\t' => '⇥',
            c if c.is_control() => ' ',
            c => c,
        });
    }
    if chars.next().is_some() || end < range.end {
        out.push('…');
    }
    out
}

/// The forms `path copy` puts on the clipboard, each with its doc.
pub const PATH_FORMS: [(&str, &str); 6] = [
    (
        "relative",
        "copy the file's path from the working directory (`<leader>yp`)",
    ),
    ("absolute", "copy the file's absolute path (`<leader>yP`)"),
    (
        "dir",
        "copy the file's directory from the working directory (`<leader>yd`)",
    ),
    (
        "dir absolute",
        "copy the file's absolute directory (`<leader>yD`)",
    ),
    ("name", "copy the file's name (`<leader>yn`)"),
    (
        "stem",
        "copy the file's name without its extension (`<leader>yN`)",
    ),
];

/// `path` in a [`PATH_FORMS`] form, relative ones to `cwd`: under it,
/// the rest of the path (`.` for `cwd` itself), else the path whole, as
/// vim's `%:.` does.
pub fn path_form(cwd: &Path, path: &Path, form: &str) -> Result<String, String> {
    use kawoosh_doc::paths::{domain_of, file_name, relative};
    let abs = if kawoosh_doc::paths::is_absolute(path) {
        path.to_path_buf()
    } else {
        kawoosh_doc::paths::join(cwd, path)
    };
    // Under the working directory as spelled, else as the disk resolves
    // both — the editor's `/tmp/x` is the process's `/private/tmp/x`; a
    // host's only as spelled, this disk knowing nothing of it.
    let resolved = |p: &Path| {
        domain_of(p)
            .is_none()
            .then(|| p.canonicalize().ok())
            .flatten()
    };
    let rel = |p: &Path| {
        relative(p, cwd)
            .or_else(|| relative(&resolved(p)?, &resolved(cwd)?))
            .unwrap_or_else(|| p.to_path_buf())
    };
    // A host's root is its own (`box:/x`'s directory is `box:/`).
    let dir = kawoosh_doc::paths::parent(&abs).unwrap_or_else(|| abs.clone());
    let out = match form {
        "relative" => rel(&abs),
        "absolute" => abs.clone(),
        "dir" => rel(&dir),
        "dir absolute" => dir,
        "name" => file_name(&abs).map(PathBuf::from).unwrap_or_default(),
        "stem" => file_name(&abs)
            .and_then(|n| Path::new(n).file_stem())
            .map(PathBuf::from)
            .unwrap_or_default(),
        other => return Err(format!("no path form {other}")),
    };
    Ok(out.display().to_string())
}

/// What a save that waits on its format does once written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterWrite {
    Nothing,
    /// `:wq`.
    Quit,
    /// `:wqa`.
    QuitAll,
}

/// What the engine asks the shell to do — things only the shell can.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// `:q`: the pane, or the app from the last one — the shell
    /// decides, and decides what unsaved changes mean: kept for the
    /// next launch when it has a store for them, refused when it has
    /// not. `force` is the `!`: the changes are discarded either way.
    Quit {
        force: bool,
    },
    /// `:qa`: the app, whatever is open; `force` as for `Quit`.
    QuitAll {
        force: bool,
    },
    SetClipboard(String),
    SetClipboardSecret(String),
    /// `path copy file`: the files themselves onto the system clipboard,
    /// as a file manager's Copy puts them (kui F247), asked from buffer
    /// `from`. The shell checks they are here and on this machine.
    CopyFiles {
        paths: Vec<PathBuf>,
        from: String,
    },
    RequestPaste,
    /// A moment made the register's head by the engine (`[p` `]p`):
    /// attended again, as the memory pane's recall is, not a yank.
    Recalled,
    /// A pattern for the shell's selection builder, even an empty one.
    BuildPattern {
        view: ViewId,
        line: String,
        private: bool,
        concealed: bool,
    },
    /// Remember only whether replay is blocked, never the private line.
    CommandReplayBlocked,
    /// A line submitted at a prompt: the shell remembers it as a
    /// `command` or `search` moment (memory.md Decision 2), so `<Up>`
    /// walks it after a restart.
    PromptLine {
        kind: Prompt,
        line: String,
    },
    /// Open `path` in the view (a new buffer, or an existing one).
    Open(PathBuf),
    /// `path copy FORM` with the keys in a pane the engine has no view
    /// of — a plugin's (`:image`, `:hex`, `:du`): the shell asks the
    /// pane what it shows and copies that.
    PanePathCopy(String),
    /// A failed initial read succeeded on retry. Recover its draft
    /// just as on the first successful open.
    OpenRetried(BufferId),
    /// A file was written, so the shell can tell the systems.
    Wrote(BufferId),
    /// `:w` found the buffer's file changed on disk since it was read
    /// and did not write: the shell asks what to do.
    DiskConflict(BufferId),
    /// A save refused for permission — the file itself may not be
    /// written, nor anything made beside it: the shell offers to write it
    /// as an administrator (docs/design/disk.md Decision 5).
    WriteRefused(BufferId),
    /// A search moved in a buffer too big to count its matches on the
    /// frame: the shell counts them on a thread (`search::count` over a
    /// snapshot) and puts the number in the message when it has it.
    CountMatches(BufferId),
    /// A search read its frame's budget of text without a match
    /// (`search::FRAME_BUDGET`): the shell walks on from `at` on a thread
    /// — to the end, then round from the start — and moves the primary
    /// selection when it lands, if it is still where it was (`head`) and
    /// the text and pattern are still these (`Editor::search_landed`).
    SearchContinue {
        buffer: BufferId,
        view: ViewId,
        head: usize,
        at: usize,
        forward: bool,
        wrapped: bool,
    },
    /// A hooked buffer (`Buffer::hook`) was `:w`ritten: the shell hands
    /// its text to the handler.
    Write(BufferId),
    /// A save of buffers whose `format_on_save` is on
    /// (docs/design/formatters.md Decision 4): the shell formats each,
    /// writes it with [`Editor::write_now`] — formatted or, on a failure,
    /// as it is — and then does `after` once every write has landed.
    FormatThenWrite {
        format: bool,
        writes: disk::Written,
        after: AfterWrite,
    },
    /// A command the engine has no body for — declared by the shell
    /// (splits, tabs, terminals, Lua), or unknown — with everything it
    /// would run with.
    Shell {
        name: String,
        ctx: Ctx,
    },
}

/// How many lines a prompt's history keeps.
pub const HISTORY_CAP: usize = 200;
/// The name of the resident pane view's field ([`Editor::pane_view`]).
pub const PANE_FIELD: &str = "pane";

/// What the command line is prompting for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prompt {
    Command,
    /// A pattern previewed by the shell without changing the real selections.
    Build,
    Search {
        backwards: bool,
    },
    /// A pattern for the selections (docs/design/selections.md).
    Select {
        how: Select,
    },
    /// The pattern `ga`'s lines line up on, asked for by `<CR>` where
    /// its character would be (`align ask`).
    Align,
}

/// What a `select` prompt's pattern does to the selections
/// (docs/design/selections.md Decision 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Select {
    /// The matches inside every selection become the selections.
    Within,
    /// Every selection split on the matches.
    Split,
    /// The selections that match kept; after `!`, those that do not.
    Keep,
}

impl Prompt {
    /// The field's name: `cmdline`, `search`.
    pub fn field_name(self) -> &'static str {
        match self {
            Prompt::Command => "cmdline",
            Prompt::Search { .. } => "search",
            Prompt::Select { .. } | Prompt::Build => "select",
            Prompt::Align => "align",
        }
    }

    /// The character the prompt is opened with.
    pub fn sigil(self) -> &'static str {
        match self {
            Prompt::Command => ":",
            Prompt::Build => "Pattern  ",
            Prompt::Search { backwards: false } => "/",
            Prompt::Search { backwards: true } => "?",
            Prompt::Select {
                how: Select::Within,
            } => "select ",
            Prompt::Select { how: Select::Split } => "split ",
            Prompt::Select { how: Select::Keep } => "keep ",
            Prompt::Align => "align on ",
        }
    }
}

/// A one-line buffer with the keyboard on it — the command line, a
/// search, a pane's query — and a view on it, so that every input is
/// the editor (Zed's model): insert mode to type, `<Esc>` to normal
/// mode for motions and operators over the line, the registers and
/// undo the buffer's. Not listed among the buffers, not kept by a
/// session, no history row; a newline typed or pasted is a space — but
/// in a field of lines ([`Editor::open_field_lines`]), a diagram's label
/// edited where it is drawn, whose `<CR>` breaks the line as a buffer's.
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub buffer: BufferId,
    /// Lines, not one: a newline is kept.
    pub lines: bool,
}

/// The prompt while it is open: its field, what it is for, the view it
/// was opened over — what `execute` runs on, what the search moves —
/// and the state its keys keep.
#[derive(Clone, Debug)]
struct PromptState {
    field: ViewId,
    /// Remain masked across edits, including undo and history navigation.
    concealed: bool,
    kind: Prompt,
    from: ViewId,
    /// Where a search prompt opened, for the preview and `<Esc>`.
    origin: Option<SearchOrigin>,
    /// Paint this pattern while typing without changing the search for `n`.
    search_preview: Option<SearchPreview>,
    /// A history walk in progress: the index the field shows, and the
    /// line typed before the walk began, which is the prefix the walk
    /// keeps to and what `<Down>` past the newest puts back.
    walk: Option<(usize, String)>,
    /// The key being handled is a step of the walk, so the walk
    /// survives it; any other key ends the walk.
    walking: bool,
    /// The field's version the preview last ran at.
    seen: Version,
    /// The command line's `:s`, worked out as `<CR>` would run it, for
    /// the view it is over to draw (docs/design/substitute.md).
    substitute: Option<SubstituteLive>,
    /// Where the view the prompt is over was scrolled from — its top
    /// and its sideways scroll — when the preview took it to a `:s`'s
    /// first match: put back on the next key, `<Esc>` and `<CR>`.
    scrolled_from: Option<(ViewId, usize, f32)>,
}

/// A `:s` on the command line: its plan over the view the prompt is
/// over, whether the replacement is begun, and the text's version the
/// plan's ranges are of.
#[derive(Clone, Debug)]
struct SubstituteLive {
    plan: commands::SubstitutePlan,
    replacing: bool,
    version: Version,
    /// What `<CR>` would change, counted on the key that made the line.
    tally: commands::SubstituteTally,
}

/// How many substitutions the command line counts before it says
/// "N+" — and the time it spends at most, a key's share: a `:%s` over a
/// big file is not counted whole on every key.
const SUBSTITUTE_COUNT_CAP: usize = 10_000;
const SUBSTITUTE_COUNT_BUDGET: std::time::Duration = std::time::Duration::from_millis(8);

/// What a `:s` being typed would do in some lines of the view it is
/// over: each match and what replaces it, ascending — the replacement
/// empty, and not to be drawn, until `replacing` (its delimiter typed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubstitutePreview {
    pub edits: Vec<(Range<usize>, String)>,
    pub replacing: bool,
}

#[derive(Clone, Debug)]
struct SearchPreview {
    search: search::Search,
    /// The selection's line count or why the preview didn't move.
    status: Option<String>,
}

/// What the search prompt was opened over. Each preview starts here
/// and `<Esc>` puts it all back, including dismissed highlights.
#[derive(Clone, Debug)]
struct SearchOrigin {
    view: ViewId,
    sels: Selections,
    top: usize,
    left: f32,
    search: Option<search::Search>,
    search_hl: bool,
    /// `V`'s, which a `select` prompt's preview leaves.
    linewise: bool,
}

/// Where a moment's text came from, when one yank or delete of one
/// range took it: the buffer, its version before the edit, and the
/// bytes there (the text as the moment has it, a last line's newline
/// moved after it). What a plugin needs to know which of a buffer's
/// lines were taken — the file manager's entries pasted into another
/// listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterOrigin {
    pub buffer: BufferId,
    pub version: Version,
    pub range: Range<usize>,
}

/// How a moment's text came to hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Took {
    Yank,
    Delete,
    Change,
    /// Pasted in from the system clipboard.
    Clipboard,
    /// On the system clipboard when kawoosh looked (`adopt_clipboard`),
    /// put by nothing yet: the register's for `p`, and never written to
    /// disk — a password copied elsewhere is not kept for having been
    /// there when the window came to the front.
    Seen,
}

impl Took {
    pub fn word(self) -> &'static str {
        match self {
            Took::Yank => "yank",
            Took::Delete => "delete",
            Took::Change => "change",
            Took::Clipboard => "clipboard",
            Took::Seen => "seen",
        }
    }
}

/// One piece of text that passed through the user's hands — yanked,
/// deleted, changed away, pasted in from the clipboard: the text,
/// whether it was whole lines, how it came, where from when the engine
/// knows (`origin`), the name of the buffer it came from, and when.
#[derive(Clone, Debug)]
pub struct Moment {
    pub text: String,
    pub linewise: bool,
    pub took: Took,
    pub origin: Option<RegisterOrigin>,
    pub from: String,
    pub at: Instant,
    /// Private or masked text stays out of the store and Lua. An explicit
    /// yank marks its clipboard copy concealed. It can be put repeatedly and is
    /// forgotten `secrets.forget_secs` after it was last taken or put;
    /// its text zeroed when it goes.
    pub secret: bool,
}

impl Moment {
    /// The text as a list shows it: a secret's is `•`, so the memory
    /// pane and a message never draw it.
    pub fn shown(&self) -> &str {
        if self.secret {
            "•••••• (a secret)"
        } else {
            &self.text
        }
    }
}

impl Drop for Moment {
    fn drop(&mut self) {
        if self.secret {
            text_buffer::wipe_string(&mut self.text);
        }
    }
}

/// How many moments the memory keeps; past it, the oldest go.
pub const MEMORY_MAX: usize = 100;

/// What a yank lit up, for the shell to wash for a moment: the ranges
/// taken, in the buffer's text as of `version` — an edit since ends it.
#[derive(Clone, Debug)]
pub struct Flash {
    pub buffer: BufferId,
    pub version: Version,
    pub ranges: Vec<Range<usize>>,
    pub at: Instant,
}

/// The destination of a put, retained while cycling through memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutPlacement {
    Before,
    After,
    AfterVisual,
    /// An empty replacement advances the walk without creating an undo node.
    ReplaceLines {
        changed: bool,
    },
}

/// A put, as `[p` `]p` find it: where it went and what the buffer's
/// version was after it, the selections before it and how it was made
/// (after or before, how many times), and the walk — the memory's
/// moments by id, newest first, as they stood at the first put, and
/// the place in it of the text now put. Recalling a moment reorders the
/// memory; the walk holds still.
#[derive(Clone, Debug)]
pub struct LastPut {
    pub view: ViewId,
    pub buffer: BufferId,
    pub version: Version,
    pub before: Selections,
    pub placement: PutPlacement,
    pub count: usize,
    pub order: Vec<u64>,
    pub at: usize,
}

/// The working memory: every moment, oldest first, at most
/// [`MEMORY_MAX`]. The `"` register is its head — `p` puts the newest
/// moment — and a moment recalled ([`Memory::recall`]) is the newest
/// from then on, so anything that passed through the hands can be put
/// again, and a plugin reading the register (`kawoosh.buf.register`)
/// reads a recalled moment's origin as it would a fresh yank's. A text
/// taken again while it is the head is not remembered twice: the head
/// takes the newer origin.
#[derive(Default, Debug)]
pub struct Memory {
    moments: Vec<Moment>,
    /// Each moment's id, beside it: what a walk through the moments
    /// (`[p` `]p`) holds on to while one is recalled and the order
    /// moves under it.
    ids: Vec<u64>,
    next_id: u64,
    /// Bumped whenever the moments change: what a snapshot of them is
    /// good for.
    pub version: u64,
    /// The head was a secret, and it went — its time up, or forgotten
    /// in the memory pane — with nothing taken since: `p` says so rather
    /// than putting the text the secret had covered, which nobody asked
    /// for.
    spent: bool,
}

impl Memory {
    /// The newest moment: the `"` register.
    pub fn head(&self) -> Option<&Moment> {
        self.moments.last()
    }

    /// Every moment, oldest first.
    pub fn moments(&self) -> &[Moment] {
        &self.moments
    }

    pub fn len(&self) -> usize {
        self.moments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.moments.is_empty()
    }

    /// The id of moment `i` (an index of `moments`).
    pub fn id(&self, i: usize) -> Option<u64> {
        self.ids.get(i).copied()
    }

    /// Where the moment with `id` is now, if it is still held.
    pub fn position(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|&x| x == id)
    }

    /// A moment taken: the head from now on.
    pub fn remember(&mut self, m: Moment) {
        self.version += 1;
        self.spent = false;
        self.next_id += 1;
        if let Some(head) = self.moments.last_mut()
            && head.text == m.text
            && head.linewise == m.linewise
        {
            *head = m;
            return;
        }
        self.moments.push(m);
        self.ids.push(self.next_id);
        if self.moments.len() > MEMORY_MAX {
            self.moments.remove(0);
            self.ids.remove(0);
        }
    }

    /// Moment `i` (an index of `moments`) made the head, to be put
    /// next; false for none.
    pub fn recall(&mut self, i: usize) -> bool {
        if i >= self.moments.len() {
            return false;
        }
        if i + 1 != self.moments.len() {
            let m = self.moments.remove(i);
            self.moments.push(m);
            let id = self.ids.remove(i);
            self.ids.push(id);
        }
        self.version += 1;
        self.spent = false;
        true
    }

    /// Moment `i` forgotten; false for none.
    pub fn forget(&mut self, i: usize) -> bool {
        if i >= self.moments.len() {
            return false;
        }
        if i + 1 == self.moments.len() && self.moments[i].secret {
            self.spent = true;
        }
        self.moments.remove(i);
        self.ids.remove(i);
        self.version += 1;
        true
    }

    /// Every secret taken before `before` forgotten, for
    /// `secrets.forget_secs`; whether any was.
    pub fn forget_secrets(&mut self, before: Instant) -> bool {
        let n = self.moments.len();
        let keep: Vec<bool> = self
            .moments
            .iter()
            .map(|m| !m.secret || m.at >= before)
            .collect();
        if keep.last() == Some(&false) {
            self.spent = true;
        }
        let mut k = keep.iter();
        self.moments.retain(|_| *k.next().unwrap());
        let mut k = keep.iter();
        self.ids.retain(|_| *k.next().unwrap());
        let gone = self.moments.len() != n;
        if gone {
            self.version += 1;
        }
        gone
    }

    /// Whether the head was a secret that went, nothing taken since.
    pub fn spent(&self) -> bool {
        self.spent
    }

    /// Moment `i` made a secret from here on: put into a private buffer,
    /// a text is one (docs/design/secrets.md Decision 2) — masked in a
    /// list, never on the clipboard again, forgotten on the timer.
    pub fn make_secret(&mut self, i: usize) {
        if let Some(m) = self.moments.get_mut(i)
            && !m.secret
        {
            m.secret = true;
            m.at = Instant::now();
            self.version += 1;
        }
    }

    /// Moment `i` put: a secret in use is kept another
    /// `secrets.forget_secs` from now (docs/design/secrets.md Decision 7).
    pub fn used(&mut self, i: usize) {
        if let Some(m) = self.moments.get_mut(i)
            && m.secret
        {
            m.at = Instant::now();
        }
    }

    /// When the oldest secret was last taken or put, if one is held:
    /// what the timer that forgets it counts from.
    pub fn oldest_secret(&self) -> Option<Instant> {
        self.moments.iter().filter(|m| m.secret).map(|m| m.at).min()
    }
}

/// What a buffer's own files say of it (docs/design/editorconfig.md):
/// the `.editorconfig` resolved for the path it had when the shell
/// looked, and its formatter's word on its indent (formatters.md
/// Decision 6) — the settings they make, a source each, the
/// formatter's last so over the file's.
#[derive(Clone, Debug, Default)]
pub struct Local {
    pub path: PathBuf,
    pub editorconfig: editorconfig::Resolved,
    pub tool: Option<(String, Setting)>,
    /// A declarative formatter config's preferred line width.
    pub width: Option<(String, Setting)>,
    pub sources: Vec<(String, Setting)>,
}

impl Local {
    pub fn new(path: PathBuf, editorconfig: editorconfig::Resolved) -> Self {
        let mut l = Self {
            path,
            editorconfig,
            tool: None,
            width: None,
            sources: Vec::new(),
        };
        l.rebuild();
        l
    }

    /// The formatter's word, and the sources again.
    pub fn set_tool(&mut self, tool: Option<(String, Setting)>) {
        if self.tool != tool {
            self.tool = tool;
            self.rebuild();
        }
    }

    pub fn set_width(&mut self, width: Option<(String, Setting)>) {
        if self.width != width {
            self.width = width;
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        self.sources = self.editorconfig.settings();
        self.sources.extend(self.width.clone());
        self.sources.extend(self.tool.clone());
    }
}

pub struct Editor {
    pub buffers: SlotMap<BufferId, Buffer>,
    pub views: SlotMap<ViewId, View>,
    history: HashMap<BufferId, History>,
    pub keymap: Keymap,
    /// Every command's spec, and its body when the engine runs it
    /// ([`command`]).
    pub commands: Registry,
    /// What passed through the hands, the `"` register its head.
    pub memory: Memory,
    /// Set by a command that passes its key on ([`Editor::pass`]).
    passed: bool,
    /// Keys of a multi-key sequence so far.
    pub pending: Vec<String>,
    /// The pane or field where the current key sequence started.
    input_view: Option<ViewId>,
    /// An Insert prefix belongs to the view where it began.
    insert_prefix: Option<ViewId>,
    /// A count typed before a command, e.g. `3` of `3j`.
    pub count: Option<usize>,
    /// An operator waiting for its motion, with the count typed before it.
    pub pending_op: Option<(&'static str, usize)>,
    missed_visual_object: Option<ViewId>,
    /// The register `"` named for the next command: `_`, the black
    /// hole, whose text is dropped — no register, no clipboard — or
    /// `"`, the one there always is.
    pub pending_register: Option<char>,
    /// The count typed before `"`, while its register is named: the
    /// next command's count is it times the one typed after (`2"_3x`
    /// takes six).
    pub register_count: Option<usize>,
    /// A command waiting for its character argument.
    pub(crate) awaiting_char: Option<(Binding, Option<usize>)>,
    /// The last `f` / `t`: the character, whether forward, whether
    /// till — what `;` repeats, across lines.
    pub last_find: Option<(char, bool, bool)>,
    /// The last put (`p`, `P`), while nothing has edited its buffer
    /// since: what `[p` `]p` replace with the text before or after it
    /// in the memory.
    pub last_put: Option<LastPut>,
    /// A surround under way: the ranges `gsa` collected and waits for
    /// a character to wrap in, the pair `gsr` is about to swap out.
    pub(crate) surround: commands::Surround,
    /// Every field, by its view ([`Field`]).
    fields: HashMap<ViewId, Field>,
    prompt: Option<PromptState>,
    /// The working directory a command's `Path` argument is resolved
    /// against (`ArgKind::Path`); the shell keeps it in step with its own.
    pub cwd: PathBuf,
    /// What was entered at the `:` prompt, oldest first, no repeats:
    /// `<Up>` / `<Down>` at the prompt walk it, from the newest line
    /// starting with what is typed. The shell keeps it with the session.
    pub cmd_history: Vec<String>,
    /// Private submissions supersede the replay target without entering history.
    pub last_command_private: bool,
    /// The same for `/` and `?`.
    pub search_history: Vec<String>,
    /// The pattern `/`, `?` and `*` left, compiled: what `n` walks from
    /// the cursor and what the view paints in the visible lines
    /// (`search::hits_in`). Set through [`Editor::set_search`].
    pub search: Option<search::Search>,
    /// Whether the view paints the search's matches: a search turns it
    /// on, `<Esc>` in normal mode turns it off (vim's `:noh`); the
    /// pattern stays for `n`.
    pub search_hl: bool,
    search_tab: Option<u64>,
    tab_searches: HashMap<u64, (Option<search::Search>, bool, Vec<String>)>,
    /// Something the hand asked for failed — a search that found
    /// nothing — and the shell may ring for it (`editor.bell`, roadmap
    /// step 29); the shell takes it each frame.
    pub bell: bool,
    /// Heads where a motion or text object failed. A successful empty
    /// object (e.g. `ci"` on `""`) must still enter Insert.
    pub(crate) missed: Vec<usize>,
    /// The buffers the focused tab counts as its own while
    /// `buffers.scope` is `tab` (roadmap step 30) — a file under the
    /// tab's directory, or one shown in the tab — kept by the shell;
    /// none when every buffer is every tab's.
    pub tab_buffers: Option<std::collections::HashSet<BufferId>>,
    /// The last yank's ranges, while the shell washes them.
    pub flash: Option<Flash>,
    pub message: String,
    pub effects: Vec<Effect>,
    /// What commands and the shell read — `tabstop`, `expandtab`,
    /// `scrolloff`, and whatever a file or a plugin adds — as a tree of
    /// data with a layer per source ([`settings`]).
    pub settings: Settings,
    /// The settings version the keymap last took its leader from.
    settings_applied: u64,
    /// What a buffer's own files say of it, by buffer — its
    /// `.editorconfig` resolved — kept by the shell, which reads the
    /// files (docs/design/editorconfig.md); read through
    /// [`Editor::scope_of`].
    pub locals: HashMap<BufferId, Local>,
    /// The command stream: the last change for `.`, and the macros
    /// ([`repeat`]).
    pub repeat: repeat::Recorder,
    /// Whether a command made an undo node since the step began
    /// (`settle_checkpoint`): what makes the steps so far a change.
    edited: bool,
    /// Counts every move through an undo history — an undo, a redo, a
    /// seek, a multibuffer's — so what follows a buffer's edits (a live
    /// snippet, completion.md Decision 7) knows its text was put back,
    /// not typed.
    pub history_moves: u64,
    /// What is said to be wrong where ([`diagnostics`]): each buffer's
    /// list its layer's runs index, and the files no buffer holds.
    pub diagnostics: diagnostics::Diagnostics,
    /// What each buffer is read against, and the hunks between them
    /// ([`hunks`], docs/design/vcs.md): the file as the index has it,
    /// a revision's, whatever was given.
    pub bases: HashMap<BufferId, Base>,
    /// The blame column of each buffer that has one on
    /// ([`hunks::Blame`]), shared so a publish copies nothing.
    pub blames: HashMap<BufferId, Rc<Blame>>,
    /// The multibuffers, by their buffer ([`multi`]).
    pub multis: HashMap<BufferId, Multi>,
    /// Local saves the host is writing from immutable snapshots.
    pub writing: HashMap<BufferId, std::path::PathBuf>,
    pub background_writes: bool,
    /// Buffers opened only for a multibuffer, hidden until a pane takes one.
    pub borrowed: std::collections::HashSet<BufferId>,
    /// Each buffer's masks as the shell worked them out, at the version
    /// they are for (docs/design/secrets.md Decision 3): what Lua reads
    /// a buffer through (`kawoosh.buf.shown_lines`), so a picker's
    /// preview hides what the pane hides. A buffer with none is absent.
    pub masks: HashMap<BufferId, (Version, Vec<Range<usize>>)>,
    /// Borrowed buffers no multibuffer holds any more, for the shell to
    /// close ([`Editor::take_released`]).
    released: Vec<BufferId>,
    /// The move being made is a jump however short (docs/design/jumps.md
    /// Decision 2): set by a command whose spec says `jump`, and by the
    /// shell where it lands a place itself; the shell's look takes it.
    pub jumping: bool,
    /// What says a line's indentation from its syntax (the shell's,
    /// over its trees; docs/design/indent.md Decision 3); with none,
    /// or no answer, the bracket rule.
    pub indenter: Option<Box<dyn Indenter>>,
    /// What finds the text objects a buffer's syntax has — `af`, `ic`,
    /// `]f` (docs/design/nodes.md Decision 9): the shell's, over the
    /// same trees as the indenter.
    pub syntax_objects: Option<Box<dyn SyntaxObjects>>,
    /// The selections an operator waits on are a syntax text object's:
    /// each that has its lines to itself is taken linewise (`daf` takes
    /// a function's lines whole). Read and cleared by the operator.
    object_lines: bool,
}

/// A syntax text object as one match of a grammar's text-object query
/// found it: its around (`af`) and its inside (`if`), each where the
/// match had one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyntaxObject {
    pub around: Option<std::ops::Range<usize>>,
    pub inside: Option<std::ops::Range<usize>>,
}

/// The text objects a buffer's syntax says (docs/design/nodes.md
/// Decision 9), asked by `af` `if` `ac` … and `]f` `[f`; which one a
/// key takes is the engine's choice.
pub trait SyntaxObjects {
    /// Buffer `id`'s objects named `object` (`function`, `class`) with
    /// a part over `within`, one a match, in no order. The error is why
    /// there are none to ask for: no grammar, no text-object query.
    fn find(
        &mut self,
        id: BufferId,
        buf: &Buffer,
        object: &str,
        within: std::ops::Range<usize>,
    ) -> Result<Vec<SyntaxObject>, String>;

    /// [`Self::partner`] over a tree already of `buf`'s current text:
    /// no catch-up or parse, for a motion with a text scan to fall back on.
    fn fresh_partner(
        &mut self,
        _id: BufferId,
        _buf: &Buffer,
        _at: usize,
    ) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
        None
    }

    /// `%`: the bracket, keyword or tag over byte `at` and the one to go
    /// to, each its bytes. `None` where `at` is on none of them, or there
    /// is no tree to read.
    fn partner(
        &mut self,
        _id: BufferId,
        _buf: &Buffer,
        _at: usize,
    ) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
        None
    }

    /// The language of the injection holding byte `at` — a
    /// `<script>`'s javascript, a fence's rust — the innermost known;
    /// `None` where there is none, or no tree to read: the buffer's
    /// own language, then (docs/design/comments.md Decision 4).
    fn language_at(&mut self, _id: BufferId, _buf: &Buffer, _at: usize) -> Option<String> {
        None
    }
}

/// One level of a buffer's indentation: `text` (a tab, or `width`
/// spaces), `width` columns of it, a tab `tabstop` wide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndentUnit {
    pub text: String,
    pub width: usize,
    pub tabstop: usize,
}

/// The indentation a buffer's syntax says (docs/design/indent.md
/// Decision 3), asked by `<CR>`, `o`, `O` and `=`. `None` is no answer:
/// no grammar, no indent query — the engine's bracket rule stands.
/// A language's comment tokens as the settings say
/// ([`Editor::comment_tokens_in`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentTokens {
    /// The line token, without its trailing space: `//`, `#`, `--`.
    pub line: Option<String>,
    /// The block pair: `/*` and `*/`.
    pub block: Option<(String, String)>,
}

pub trait Indenter {
    /// The indent for a line break inserted at byte `at` of `buf`, the
    /// new line holding what was after it.
    fn new_line(
        &mut self,
        id: BufferId,
        buf: &Buffer,
        at: usize,
        unit: &IndentUnit,
    ) -> Option<String>;

    /// Independent breaks on one source line, one answer per distinct
    /// offset. A syntax provider can share its query across the line.
    fn new_lines(
        &mut self,
        id: BufferId,
        buf: &Buffer,
        offsets: &[usize],
        unit: &IndentUnit,
    ) -> Option<Vec<Option<String>>> {
        Some(
            offsets
                .iter()
                .map(|&at| self.new_line(id, buf, at, unit))
                .collect(),
        )
    }

    /// The indent each of `lines` should have, top down, each against
    /// the ones above as they will be; `None` in it for a line to keep.
    fn lines(
        &mut self,
        id: BufferId,
        buf: &Buffer,
        lines: std::ops::Range<usize>,
        unit: &IndentUnit,
    ) -> Option<Vec<Option<String>>>;
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        let mut ed = Self {
            buffers: SlotMap::with_key(),
            views: SlotMap::with_key(),
            history: HashMap::new(),
            keymap: Keymap::new(),
            commands: Registry::default(),
            memory: Memory::default(),
            pending: Vec::new(),
            input_view: None,
            insert_prefix: None,
            count: None,
            pending_op: None,
            missed_visual_object: None,
            pending_register: None,
            register_count: None,
            awaiting_char: None,
            last_find: None,
            last_put: None,
            surround: Default::default(),
            passed: false,
            fields: HashMap::new(),
            prompt: None,
            cwd: std::env::current_dir().unwrap_or_default(),
            cmd_history: Vec::new(),
            last_command_private: false,
            search_history: Vec::new(),
            search: None,
            search_hl: true,
            search_tab: None,
            tab_searches: HashMap::new(),
            bell: false,
            missed: Vec::new(),
            tab_buffers: None,
            flash: None,
            message: String::new(),
            effects: Vec::new(),
            settings: Settings::new(),
            settings_applied: 0,
            locals: HashMap::new(),
            repeat: Default::default(),
            edited: false,
            history_moves: 0,
            diagnostics: Default::default(),
            bases: HashMap::new(),
            blames: HashMap::new(),
            multis: HashMap::new(),
            writing: HashMap::new(),
            background_writes: false,
            borrowed: Default::default(),
            masks: HashMap::new(),
            released: Vec::new(),
            jumping: false,
            indenter: None,
            syntax_objects: None,
            object_lines: false,
        };
        commands::install(&mut ed);
        commands::default_keymap(&mut ed.keymap);
        ed
    }

    // ------------------------------------------------------------ buffers and views

    pub fn add_buffer(&mut self, buf: Buffer) -> BufferId {
        let id = self.buffers.insert(buf);
        self.history.insert(id, History::default());
        id
    }

    pub fn remove_buffer(&mut self, id: BufferId) {
        self.release_diagnostics(id);
        self.buffers.remove(id);
        self.history.remove(&id);
        self.masks.remove(&id);
        self.locals.remove(&id);
        self.bases.remove(&id);
        self.blames.remove(&id);
        self.forget_multi(id);
        // Its own maps go with it, as vim's `<buffer>` maps do.
        self.keymap.drop_scope(&buffer_scope(id));
    }

    pub fn add_view(&mut self, buffer: BufferId) -> ViewId {
        self.views.insert(View::new(buffer))
    }

    pub fn buffer_of(&self, view: ViewId) -> &Buffer {
        &self.buffers[self.views[view].buffer]
    }

    pub fn buffer_of_mut(&mut self, view: ViewId) -> &mut Buffer {
        let id = self.views[view].buffer;
        &mut self.buffers[id]
    }

    /// The mode `view` is in; a view that is gone is in normal mode.
    pub fn mode(&self, view: ViewId) -> Mode {
        self.views.get(view).map(|v| v.mode).unwrap_or(Mode::Normal)
    }

    pub fn set_mode(&mut self, view: ViewId, mode: Mode) {
        if let Some(v) = self.views.get_mut(view) {
            v.mode = mode;
            v.change_sites = None;
            v.visual_bare = false;
            if mode != Mode::Visual {
                v.visual_linewise = false;
            }
            // A field's selections are typed over only in the insert
            // mode they were made in.
            if mode != Mode::Insert {
                v.fill = None;
            }
        }
    }

    /// Cancel an unfinished command when a mouse action changes the
    /// selection set without passing through the normal key handler.
    pub fn cancel_pending_input(&mut self, view: ViewId) {
        if let Some(v) = self.views.get_mut(view) {
            v.change_sites = None;
        }
        self.pending.clear();
        self.insert_prefix = None;
        self.awaiting_char = None;
        self.surround = Default::default();
        self.drop_pending(view);
    }

    /// A command can replace or close a pane without a keyboard event
    /// (for example, over the control socket). Retire its input while
    /// a search prompt can still restore the original view and buffer.
    pub fn abandon_input(&mut self, view: ViewId) {
        let typing = self.input_view == Some(view) && self.mode(view) == Mode::Insert;
        self.clear_view_input(view);
        // Only the pane owning input may finish this buffer's typing.
        // Closing an inactive split must leave its sibling's group open.
        if typing {
            self.settle_checkpoint(self.views[view].buffer);
            self.restart_change(view);
        }
    }

    fn clear_view_input(&mut self, view: ViewId) {
        if self.prompt_from() == Some(view) {
            self.cancel_prompt();
        } else if self.input_view != Some(view) {
            return;
        }
        self.input_view = None;
        self.cancel_pending_input(view);
        if self.mode(view) != Mode::Insert {
            self.restart_change(view);
        }
    }

    /// A background jump may land partway through another navigation
    /// command. Only a bare normal-mode prefix can follow that jump.
    pub fn take_normal_prefix(&mut self, view: ViewId, keys: &[&str]) -> Option<String> {
        if self.input_view == Some(view)
            && self.mode(view) == Mode::Normal
            && self.prompt.is_none()
            && self.pending_op.is_none()
            && self.pending_register.is_none()
            && self.count.is_none()
            && let [key] = self.pending.as_slice()
            && keys.contains(&key.as_str())
        {
            return self.pending.pop();
        }
        None
    }

    /// Resume a prefix without replaying a key against a new local map.
    pub fn resume_normal_prefix(&mut self, view: ViewId, key: String) {
        if self.mode(view) == Mode::Normal
            && self.prompt.is_none()
            && self.pending.is_empty()
            && matches!(
                self.lookup_keys(view, Mode::Normal, std::slice::from_ref(&key)),
                Lookup::Prefix
            )
        {
            self.input_view = Some(view);
            self.pending.push(key);
        }
    }

    /// `view` back in normal mode as `<Esc>` brings it, before it shows
    /// another buffer: a typing session, a visual selection and a
    /// waiting operator are the buffer's they began in. A step of its
    /// own, so the insert's undo entry closes on that buffer and `.`
    /// and a macro being recorded end the change there. A caller that
    /// wants insert in the buffer it opened asks for it after.
    pub fn leave_for_another_buffer(&mut self, view: ViewId) {
        // Settle inside the normal-mode step so dot captures the insert.
        self.clear_view_input(view);
        if matches!(self.mode(view), Mode::Normal | Mode::Pane) && self.pending_op.is_none()
            || self.is_field(view)
        {
            return;
        }
        let step = Step::Command {
            name: "normal".into(),
            args: Vec::new(),
            count: None,
            arg_char: None,
        };
        self.step_begin(view);
        self.run(view, "normal", &[], None);
        self.step_end(view, step);
    }

    // ------------------------------------------------------------ fields

    /// Opens a field named `name` holding `text`, in insert mode with
    /// the caret at the end, and hands its view back ([`Field`]).
    pub fn open_field(&mut self, name: &str, text: &str) -> ViewId {
        self.open_field_as(name, &text.replace('\n', " "), false)
    }

    /// [`Self::open_field`] of lines: its newlines kept, `<CR>` a line
    /// break, `j` `k` up and down it.
    pub fn open_field_lines(&mut self, name: &str, text: &str) -> ViewId {
        self.open_field_as(name, text, true)
    }

    fn open_field_as(&mut self, name: &str, text: &str, lines: bool) -> ViewId {
        let buffer = self.add_buffer(Buffer::new(format!("*{name}*"), text));
        let view = self.add_view(buffer);
        let v = &mut self.views[view];
        v.mode = Mode::Insert;
        v.sels = Selections::single(Selection::point(text.len()));
        self.fields.insert(
            view,
            Field {
                name: name.to_string(),
                buffer,
                lines,
            },
        );
        view
    }

    /// Closes a field: its view and buffer go; the prompt with it, if
    /// it was the prompt's.
    pub fn close_field(&mut self, view: ViewId) {
        let Some(f) = self.fields.remove(&view) else {
            return;
        };
        if self.prompt.as_ref().is_some_and(|p| p.field == view) {
            self.prompt = None;
        }
        self.views.remove(view);
        self.remove_buffer(f.buffer);
    }

    pub fn is_field(&self, view: ViewId) -> bool {
        self.fields.contains_key(&view)
    }

    /// Whether `view` is a field of one line: a newline typed or pasted
    /// into it is a space.
    pub fn is_line_field(&self, view: ViewId) -> bool {
        self.fields.get(&view).is_some_and(|f| !f.lines)
    }

    /// The buffers that are not fields — the ones `:ls` lists, `:bn`
    /// walks, a session keeps — in the order made.
    pub fn listed_buffers(&self) -> Vec<BufferId> {
        self.buffers
            .keys()
            .filter(|id| !self.is_field_buffer(*id) && !self.borrowed.contains(id))
            .collect()
    }

    /// Some view on a listed buffer — a fallback for a key from a pane
    /// that has none.
    pub fn any_view(&self) -> Option<ViewId> {
        self.views.keys().find(|v| !self.is_field(*v))
    }

    /// The resident pane view: the view a pane without one of its own
    /// — the memory pane, the undo pane, a Lua view — takes its keys
    /// on, in [`Mode::Pane`], and opens the prompt over, so a command
    /// from such a pane has a view to be run on when no editor pane
    /// is open at all. A field named `pane`, made once: unlisted, no
    /// history, nobody's moment.
    pub fn pane_view(&mut self) -> ViewId {
        let v = match self.find_field(PANE_FIELD) {
            Some(v) => v,
            None => self.open_field(PANE_FIELD, ""),
        };
        self.set_mode(v, Mode::Pane);
        v
    }

    /// Whether `view` is the resident pane view.
    pub fn is_pane_view(&self, view: ViewId) -> bool {
        self.field_name(view) == Some(PANE_FIELD)
    }

    pub fn field_name(&self, view: ViewId) -> Option<&str> {
        self.fields.get(&view).map(|f| f.name.as_str())
    }

    /// The field named `name`, if one is open.
    pub fn find_field(&self, name: &str) -> Option<ViewId> {
        self.fields
            .iter()
            .find(|(_, f)| f.name == name)
            .map(|(v, _)| *v)
    }

    /// Every field, by its view.
    pub fn fields(&self) -> impl Iterator<Item = (ViewId, &Field)> {
        self.fields.iter().map(|(v, f)| (*v, f))
    }

    /// Whether `id` is a field's buffer — not one to list, keep, or
    /// write a history row for.
    pub fn is_field_buffer(&self, id: BufferId) -> bool {
        self.fields.values().any(|f| f.buffer == id)
    }

    /// The field's text: its one line, or its lines.
    pub fn field_text(&self, view: ViewId) -> Option<String> {
        let f = self.fields.get(&view)?;
        Some(self.buffers.get(f.buffer)?.text())
    }

    /// Replaces the field's text whole, the caret at the end, in insert
    /// mode — a history walk, a completion taken.
    pub fn set_field_text(&mut self, view: ViewId, text: &str) {
        let Some(f) = self.fields.get(&view) else {
            return;
        };
        let text = if f.lines {
            text.to_string()
        } else {
            text.replace('\n', " ")
        };
        let buf = &mut self.buffers[f.buffer];
        let len = buf.len();
        buf.replace(0..len, &text);
        let v = &mut self.views[view];
        v.mode = Mode::Insert;
        v.sels = Selections::single(Selection::point(text.len()));
    }

    // ------------------------------------------------------------ the prompt

    /// Opens the command line (`:`) or a search (`/`, `?`) over `view`:
    /// a field the keys go to until `<CR>` submits or `<Esc>` in normal
    /// mode cancels. A prompt already open is cancelled first. What a
    /// search's view shows now is remembered, for the preview to move
    /// from and `<Esc>` to put back.
    pub fn open_prompt(&mut self, view: ViewId, kind: Prompt) -> ViewId {
        // `:` typed in the prompt's own normal mode opens a new prompt
        // over the view the old one was over, not over its field.
        let view = match &self.prompt {
            Some(p) if p.field == view => p.from,
            _ => view,
        };
        if self.prompt.is_some() {
            self.cancel_prompt();
        }
        let origin = match kind {
            Prompt::Search { .. } | Prompt::Select { .. } => {
                self.views.get(view).map(|v| SearchOrigin {
                    view,
                    sels: v.sels.clone(),
                    top: v.top,
                    left: v.left,
                    search: self.search.clone(),
                    search_hl: self.search_hl,
                    linewise: v.visual_linewise,
                })
            }
            Prompt::Command | Prompt::Align | Prompt::Build => None,
        };
        let field = self.open_field(kind.field_name(), "");
        let private = self
            .views
            .get(view)
            .is_some_and(|v| self.buffers[v.buffer].private);
        let buf = &mut self.buffers[self.fields[&field].buffer];
        buf.private = private;
        let seen = buf.version();
        self.prompt = Some(PromptState {
            field,
            concealed: false,
            kind,
            from: view,
            origin,
            search_preview: None,
            walk: None,
            walking: false,
            seen,
            substitute: None,
            scrolled_from: None,
        });
        field
    }

    /// Opens the search prompt over `view`: `/` forward, `?` back.
    pub fn open_search(&mut self, view: ViewId, backwards: bool) {
        self.open_prompt(view, Prompt::Search { backwards });
    }

    /// The prompt's field, while one is open.
    pub fn prompt_view(&self) -> Option<ViewId> {
        self.prompt.as_ref().map(|p| p.field)
    }

    pub fn prompt_concealed(&self) -> bool {
        self.prompt.as_ref().is_some_and(|p| p.concealed)
    }

    pub fn conceal_prompt(&mut self) {
        if let Some(field) = self.prompt_view() {
            self.conceal_field(self.views[field].buffer);
        }
    }

    fn conceal_field(&mut self, id: BufferId) {
        self.buffers[id].private = true;
        if let Some(p) = &mut self.prompt
            && self.views[p.field].buffer == id
        {
            p.concealed = true;
            p.substitute = None;
            self.unscroll_prompt();
        }
    }

    pub fn prompt_kind(&self) -> Option<Prompt> {
        self.prompt.as_ref().map(|p| p.kind)
    }

    /// The view the prompt was opened over.
    pub fn prompt_from(&self) -> Option<ViewId> {
        self.prompt.as_ref().map(|p| p.from)
    }

    /// The prompt's line as it reads now.
    pub fn prompt_text(&self) -> Option<String> {
        self.field_text(self.prompt_view()?)
    }

    /// Where the prompt's caret is, as a byte of its line: the primary
    /// selection's head.
    pub fn prompt_caret(&self) -> Option<usize> {
        let v = self.views.get(self.prompt_view()?)?;
        Some(v.sels.primary().head)
    }

    /// Puts `line` on the prompt, the caret at its end, previewed as a
    /// line typed is (`kawoosh.cmdline("%s/a/b/g")` shows what it will
    /// do).
    pub fn set_prompt_text(&mut self, line: &str) {
        if let Some(v) = self.prompt_view() {
            self.set_field_text(v, line);
            self.after_prompt_key(v);
        }
    }

    /// `<CR>`: the prompt closes and its line runs — an ex line on the
    /// view the prompt was opened over; a search from where that view
    /// was when the prompt opened, not from the preview's match, so the
    /// first match from there is the one the preview showed.
    pub fn submit_prompt(&mut self) {
        self.unscroll_prompt();
        let Some(p) = self.prompt.take() else {
            return;
        };
        let line = self.field_text(p.field).unwrap_or_default();
        // A field stays private across corrections, including an invalid
        // builder pattern reopened by the shell.
        let private = self.buffer_of(p.field).private
            || self
                .views
                .get(p.from)
                .is_some_and(|v| self.buffers[v.buffer].private);
        self.close_field(p.field);
        // Another window may have changed the persisted flag.
        if matches!(p.kind, Prompt::Command) && !line.trim().is_empty() {
            self.last_command_private = private;
            if private {
                self.effects.push(Effect::CommandReplayBlocked);
            }
        }
        if !private {
            self.remember(p.kind, &line);
        }
        if !private && !line.trim().is_empty() {
            self.effects.push(Effect::PromptLine {
                kind: p.kind,
                line: line.clone(),
            });
        }
        let view = p.from;
        match p.kind {
            Prompt::Command => {
                self.execute_line(
                    view,
                    &line,
                    Some(command::Submission {
                        field: p.field,
                        private,
                        concealed: p.concealed,
                    }),
                );
            }
            Prompt::Search { backwards } => {
                if let Some(origin) = &p.origin {
                    self.restore_origin(origin);
                }
                if !self.views.contains_key(view) {
                    return;
                }
                if let Some(preview) = p.search_preview.filter(|p| p.search.is(&line, true)) {
                    self.search = Some(preview.search);
                } else if !line.is_empty()
                    && let Err(e) = self.set_search(&line, true)
                {
                    self.message = if private {
                        "invalid private search pattern".into()
                    } else {
                        e
                    };
                    return;
                }
                if private
                    && !line.is_empty()
                    && let Some(search) = &mut self.search
                {
                    search.secret = true;
                }
                let cmd = if backwards {
                    "search prev"
                } else {
                    "search next"
                };
                self.run(view, cmd, &[], None);
            }
            // From the selections as they were when the prompt opened,
            // not the preview's.
            Prompt::Select { how } => {
                if let Some(origin) = &p.origin {
                    self.restore_origin(origin);
                }
                if self.views.contains_key(view) && !line.is_empty() {
                    commands::select_by(self, view, how, &line, private);
                }
            }
            Prompt::Build => self.effects.push(Effect::BuildPattern {
                view,
                line,
                private,
                concealed: p.concealed,
            }),
            // On the regions `align` collected, with the `*` or count
            // typed before `<CR>` put before the pattern; an empty line
            // aligns nothing and lets them go.
            Prompt::Align => {
                if !self.views.contains_key(view) || line.is_empty() {
                    self.surround.align = None;
                    return;
                }
                let line = match self.surround.align.as_ref().map(|a| a.which.trim()) {
                    Some(which) if !which.is_empty() => format!("{which} {line}"),
                    _ => line,
                };
                let inv = self.commands.resolve("align on", &[line]);
                self.invoke(
                    view,
                    inv,
                    None,
                    None,
                    None,
                    Some(command::Submission {
                        field: p.field,
                        private,
                        concealed: p.concealed,
                    }),
                );
            }
        }
    }

    /// Leaves the prompt with nothing done — `<Esc>` in normal mode,
    /// `<BS>` on an empty line, or the shell's click elsewhere — the
    /// view and the search as they were when a search prompt opened.
    pub fn cancel_prompt(&mut self) {
        self.unscroll_prompt();
        let Some(p) = self.prompt.take() else {
            return;
        };
        self.close_field(p.field);
        if p.kind == Prompt::Align {
            self.surround.align = None;
        }
        if let Some(origin) = p.origin {
            self.restore_origin(&origin);
            self.search = origin.search;
            self.search_hl = origin.search_hl;
        }
    }

    /// `<BS>` at the prompt: the character before the caret, or, on an
    /// empty line, the prompt itself.
    pub fn prompt_backspace(&mut self, view: ViewId) {
        if self.field_text(view).is_some_and(|t| t.is_empty()) {
            self.cancel_prompt();
        } else {
            self.run(view, "delete char back", &[], None);
        }
    }

    /// The history the prompt in force walks.
    fn history_mut(&mut self, kind: Prompt) -> &mut Vec<String> {
        match kind {
            Prompt::Command => &mut self.cmd_history,
            Prompt::Search { .. } | Prompt::Select { .. } | Prompt::Align | Prompt::Build => {
                &mut self.search_history
            }
        }
    }

    /// Remembers `line` as the newest entry, once.
    fn remember(&mut self, kind: Prompt, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        let h = self.history_mut(kind);
        h.retain(|l| l != line);
        h.push(line.to_string());
        if h.len() > HISTORY_CAP {
            h.remove(0);
        }
    }

    /// `<Up>` / `<Down>` at the prompt: the next older (or newer) line
    /// starting with what was typed before the walk began; past the
    /// newest, what was typed comes back.
    pub fn walk_history(&mut self, older: bool) {
        let Some(p) = self.prompt.clone() else {
            return;
        };
        let typed_now = self.field_text(p.field).unwrap_or_default();
        let (at, typed) = p
            .walk
            .clone()
            .unwrap_or_else(|| (self.history_mut(p.kind).len(), typed_now));
        let h = self.history_mut(p.kind);
        let found = if older {
            (0..at).rev().find(|&i| h[i].starts_with(&typed))
        } else {
            ((at + 1)..h.len()).find(|&i| h[i].starts_with(&typed))
        };
        let (line, walk) = match found {
            Some(i) => (Some(h[i].clone()), Some((i, typed))),
            None if !older => (Some(typed), None),
            None => (None, p.walk.clone()),
        };
        if let Some(line) = line {
            self.set_field_text(p.field, &line);
        }
        if let Some(p) = &mut self.prompt {
            p.walk = walk;
            p.walking = true;
        }
    }

    /// After a key or text on the prompt's field: a key that was not a
    /// step of the history walk ends it, and a line that changed is
    /// previewed (a search).
    fn after_prompt_key(&mut self, view: ViewId) {
        let Some(p) = &mut self.prompt else {
            return;
        };
        if p.field != view {
            return;
        }
        if !p.walking {
            p.walk = None;
        }
        p.walking = false;
        let version = self
            .fields
            .get(&view)
            .and_then(|f| self.buffers.get(f.buffer))
            .map(|b| b.version());
        if let Some(version) = version
            && version != self.prompt.as_ref().unwrap().seen
        {
            self.prompt.as_mut().unwrap().seen = version;
            self.preview_search();
            self.preview_select();
            self.preview_substitute();
        }
    }

    /// The command line as it reads now, worked out if it is a `:s`
    /// whose pattern compiles: kept for the view to draw what `<CR>`
    /// would do ([`Editor::substitute_preview`]). Nothing is applied —
    /// the text, the carets, the search and the undo history are left
    /// as they are, so a prompt left with `<Esc>` has nothing to put
    /// back (docs/design/substitute.md Decision 1).
    fn preview_substitute(&mut self) {
        let Some(p) = self.prompt.as_ref() else {
            return;
        };
        if p.kind != Prompt::Command || p.concealed {
            return;
        }
        let (field, from) = (p.field, p.from);
        self.unscroll_prompt();
        let line = self.field_text(field).unwrap_or_default();
        let line = line.trim().trim_start_matches(':');
        let live = commands::parse_substitute_typed(line)
            .filter(|_| self.views.contains_key(from))
            .and_then(|(args, replacing)| {
                let plan = commands::SubstitutePlan::new(self, from, &args).ok()?;
                let id = self.views[from].buffer;
                let buf = &self.buffers[id];
                let tally = plan.tally(
                    buf.tree(),
                    SUBSTITUTE_COUNT_CAP,
                    SUBSTITUTE_COUNT_BUDGET,
                    |m, t| {
                        !self.is_multi(id)
                            || self
                                .multi_refuses(id, &[(m.clone(), &String::from_utf8_lossy(t))])
                                .is_none()
                    },
                );
                Some(SubstituteLive {
                    plan,
                    replacing,
                    version: buf.version(),
                    tally,
                })
            });
        let first = live.as_ref().and_then(|l| l.tally.first.clone());
        if let Some(p) = &mut self.prompt {
            p.substitute = live;
        }
        // No match in sight: the view to the first in the range, its
        // line in the middle, as a far jump puts it — the caret left
        // where it is, so the range stays the one typed.
        let Some(first) = first else {
            return;
        };
        let (top, rows) = (self.views[from].top, self.views[from].rows);
        if rows == 0 {
            return;
        }
        let buf = &self.buffers[self.views[from].buffer];
        let count = buf.line_count();
        let shown = buf.line_start(top.min(count))..if top + rows < count {
            buf.line_start(top + rows)
        } else {
            buf.len()
        };
        if self
            .substitute_preview(from, shown)
            .is_some_and(|p| !p.edits.is_empty())
        {
            return;
        }
        let line = buf.line_of(first.start);
        let to = line
            .saturating_sub(rows / 2)
            .min(count.saturating_sub(rows));
        let v = &mut self.views[from];
        let left = v.left;
        v.top = to;
        v.left = 0.0;
        if let Some(p) = &mut self.prompt {
            p.scrolled_from = Some((from, top, left));
        }
    }

    /// The view the `:s` preview scrolled to its first match, back where
    /// it was.
    fn unscroll_prompt(&mut self) {
        let Some((view, top, left)) = self.prompt.as_mut().and_then(|p| p.scrolled_from.take())
        else {
            return;
        };
        if let Some(v) = self.views.get_mut(view) {
            v.top = top;
            v.left = left;
        }
    }

    /// What the `:s` on the command line would change, as far as it was
    /// counted, while one is there.
    pub fn substitute_tally(&self) -> Option<&commands::SubstituteTally> {
        Some(&self.prompt.as_ref()?.substitute.as_ref()?.tally)
    }

    /// Whether the command line is previewing a `:s` over `view`: the
    /// view's scroll is the preview's then, not its caret's to follow.
    pub fn substitute_previewing(&self, view: ViewId) -> bool {
        self.prompt
            .as_ref()
            .is_some_and(|p| p.from == view && p.substitute.is_some())
    }

    /// What the `:s` on the command line would do in `window` of `view`
    /// — whole lines, the ones a pane draws — while it is over `view`
    /// and its pattern compiles; worked out on each call, so a frame
    /// pays for the lines it draws, as the search's hits are found. In a
    /// multibuffer a match outside the excerpts is left out, as `:s`
    /// leaves it.
    pub fn substitute_preview(
        &self,
        view: ViewId,
        window: Range<usize>,
    ) -> Option<SubstitutePreview> {
        let p = self.prompt.as_ref().filter(|p| p.from == view)?;
        let live = p.substitute.as_ref()?;
        let id = self.views.get(view)?.buffer;
        let buf = self
            .buffers
            .get(id)
            .filter(|b| b.version() == live.version)?;
        let (found, _) = live.plan.edits(buf.tree(), Some(window));
        let mut edits: Vec<(Range<usize>, String)> = found
            .into_iter()
            .map(|(r, bytes)| (r, String::from_utf8_lossy(&bytes).into_owned()))
            .collect();
        if self.is_multi(id) {
            edits.retain(|(r, t)| self.multi_refuses(id, &[(r.clone(), t.as_str())]).is_none());
        }
        Some(SubstitutePreview {
            edits,
            replacing: live.replacing,
        })
    }

    /// The buffer already open at `path`, if any.
    pub fn buffer_at(&self, path: &std::path::Path) -> Option<BufferId> {
        self.buffers
            .iter()
            .find(|(_, b)| b.path.as_deref() == Some(path))
            .map(|(id, _)| id)
    }

    /// The tree's `tabstop`, no buffer's: a buffer's is
    /// [`Editor::tabstop_in`].
    pub fn tabstop(&self) -> usize {
        self.settings
            .int("tabstop")
            .filter(|n| *n > 0)
            .map(|n| n as usize)
            .unwrap_or(4)
    }

    /// The tree's `expandtab`; a buffer's is [`Editor::expandtab_in`].
    pub fn expandtab(&self) -> bool {
        self.settings.bool("expandtab").unwrap_or(true)
    }

    /// Where buffer `id`'s settings are read: its language and its own
    /// sources — the `.editorconfig`'s, while they are for the path it
    /// has (a `:w other` has moved it until the shell looks again).
    pub fn scope_of(&self, id: BufferId) -> Scope<'_> {
        let Some(b) = self.buffers.get(id) else {
            return Scope::default();
        };
        let local = self
            .locals
            .get(&id)
            .filter(|l| b.path.as_deref() == Some(l.path.as_path()))
            .map(|l| l.sources.as_slice())
            .unwrap_or(&[]);
        Scope {
            language: &b.language,
            local,
            pane: None,
        }
    }

    /// The value at `path` for buffer `id` (`Settings::scoped`).
    pub fn setting_in(&self, id: BufferId, path: &str) -> Option<&Setting> {
        self.settings.scoped(path, self.scope_of(id))
    }

    /// The columns a tab takes in buffer `id`.
    pub fn tabstop_in(&self, id: BufferId) -> usize {
        self.setting_in(id, "tabstop")
            .and_then(Setting::as_int)
            .filter(|n| *n > 0)
            .map(|n| n as usize)
            .unwrap_or(4)
    }

    /// Whether an indent in buffer `id` is spaces.
    pub fn expandtab_in(&self, id: BufferId) -> bool {
        self.setting_in(id, "expandtab")
            .and_then(Setting::as_bool)
            .unwrap_or(true)
    }

    /// The columns an indent takes in buffer `id`: `shiftwidth`, or the
    /// tab's width when it is 0.
    pub fn shiftwidth_in(&self, id: BufferId) -> usize {
        match self.setting_in(id, "shiftwidth").and_then(Setting::as_int) {
            Some(n) if n > 0 => n as usize,
            _ => self.tabstop_in(id),
        }
    }

    /// One indent in buffer `id`: a tab, or `shiftwidth` spaces.
    pub fn indent_unit_in(&self, id: BufferId) -> String {
        if self.expandtab_in(id) {
            " ".repeat(self.shiftwidth_in(id))
        } else {
            "\t".into()
        }
    }

    /// The comment tokens of buffer `id` as its scope says
    /// (docs/design/comments.md Decision 3): the line token
    /// (`comment`, `//`) and the block pair (`comment_block`,
    /// `{ "/*", "*/" }`), each when the language has one. An empty
    /// string set is none: `language.x.comment = ""` takes a token away.
    pub fn comment_tokens_in(&self, id: BufferId) -> CommentTokens {
        let line = self
            .setting_in(id, "comment")
            .and_then(Setting::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let block = self
            .setting_in(id, "comment_block")
            .and_then(Setting::as_list)
            .and_then(|l| match l {
                [a, b] => Some((a.as_str()?.trim(), b.as_str()?.trim())),
                _ => None,
            })
            .filter(|(a, b)| !a.is_empty() && !b.is_empty())
            .map(|(a, b)| (a.to_string(), b.to_string()));
        CommentTokens { line, block }
    }

    /// [`Editor::comment_tokens_in`] for the layer at byte `at`: the
    /// injected language's tokens where the syntax says `at` is in one
    /// and that language has any — a `<script>`'s `//` in an HTML file
    /// — else the buffer's own (a JSDoc comment's lines are the
    /// JavaScript's). The language the tokens are for comes with them.
    pub fn comment_tokens_at(&mut self, id: BufferId, at: usize) -> (String, CommentTokens) {
        let mut objects = self.syntax_objects.take();
        let layer = objects
            .as_mut()
            .and_then(|o| o.language_at(id, &self.buffers[id], at));
        self.syntax_objects = objects;
        let own = |ed: &Self| {
            (
                ed.buffers[id].language.to_string(),
                ed.comment_tokens_in(id),
            )
        };
        let Some(layer) = layer else {
            return own(self);
        };
        if layer == *self.buffers[id].language {
            return own(self);
        }
        let scope_of = self.scope_of(id);
        let scope = crate::settings::Scope {
            language: &layer,
            local: scope_of.local,
            pane: None,
        };
        let read = |path: &str| self.settings.scoped(path, scope);
        let line = read("comment")
            .and_then(Setting::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let block = read("comment_block")
            .and_then(Setting::as_list)
            .and_then(|l| match l {
                [a, b] => Some((a.as_str()?.trim(), b.as_str()?.trim())),
                _ => None,
            })
            .filter(|(a, b)| !a.is_empty() && !b.is_empty())
            .map(|(a, b)| (a.to_string(), b.to_string()));
        if line.is_none() && block.is_none() {
            return own(self);
        }
        (layer, CommentTokens { line, block })
    }

    /// What `<Tab>` puts at screen column `col` of buffer `id`: a tab,
    /// or under `expandtab` the spaces to the next `shiftwidth` stop.
    pub fn tab_from(&self, id: BufferId, col: usize) -> String {
        if !self.expandtab_in(id) {
            return "\t".into();
        }
        let w = self.shiftwidth_in(id);
        " ".repeat(w - col % w)
    }

    /// Buffer `id`'s indent level as the indenter reads it.
    pub fn indent_unit(&self, id: BufferId) -> IndentUnit {
        IndentUnit {
            text: self.indent_unit_in(id),
            width: self.shiftwidth_in(id),
            tabstop: self.tabstop_in(id),
        }
    }

    /// What the keymap derives from the settings — the leader — applied
    /// once per change, before a key is looked up.
    pub fn sync_settings(&mut self) {
        let v = self.settings.version();
        if v == self.settings_applied {
            return;
        }
        self.settings_applied = v;
        if let Some(l) = self.settings.str("leader")
            && let Err(e) = self.keymap.set_leader(l)
        {
            self.message = e;
        }
    }

    // ------------------------------------------------------------ commands

    /// Adds a command: its spec to the registry, its body to run here.
    pub fn command(&mut self, cmd: impl Command<Editor> + 'static) {
        self.commands.add(cmd);
    }

    /// A command out of a spec and a closure.
    pub fn register_spec(&mut self, spec: Spec, run: impl Fn(&mut Editor, &Ctx) + 'static) {
        self.commands.add(FnCommand::new(spec, run));
    }

    pub fn register(&mut self, name: &str, run: impl Fn(&mut Editor, &Ctx) + 'static) {
        self.register_spec(Spec::new(name), run);
    }

    /// A command with its arguments declared: a `Path` among them
    /// reaches `run` resolved, and the command line completes each.
    pub fn register_with_args(
        &mut self,
        name: &str,
        args: Args,
        run: impl Fn(&mut Editor, &Ctx) + 'static,
    ) {
        self.register_spec(Spec::new(name).args(args), run);
    }

    /// Declares a command the shell runs: its spec is known here —
    /// resolved, completed and checked like any other — and running it
    /// is [`Effect::Shell`]. A declaration never replaces a command
    /// that has a body.
    pub fn declare(&mut self, spec: Spec) {
        self.commands.declare(spec);
    }

    /// Command `name` declared or added before taken away again (a
    /// plugin's rule's switch gone with the rule); whether it was there.
    pub fn undeclare(&mut self, name: &str) -> bool {
        self.commands.remove(name)
    }

    pub fn register_kind(
        &mut self,
        name: &str,
        kind: Kind,
        run: impl Fn(&mut Editor, &Ctx) + 'static,
    ) {
        self.register_spec(Spec::new(name).kind(kind), run);
    }

    /// The spec of command `name` (its own name, not an alias).
    pub fn spec(&self, name: &str) -> Option<&Spec> {
        self.commands.spec(name)
    }

    /// The arguments command `name` declares, if it is known.
    pub fn command_args(&self, name: &str) -> Option<&Args> {
        self.commands.spec(name).map(|s| &s.args)
    }

    /// `args` with every `Path` the command declares made absolute
    /// against the working directory (`~`, `..`; `kawoosh_doc::paths`),
    /// `%` first made the view's file (vim's: `%` the path, `%:h` its
    /// directory, `%:t` its name, and the rest of the argument after —
    /// `%:h/other.rs`). An error is the message: `%` where there is no
    /// file.
    pub fn resolve_args(
        &self,
        view: ViewId,
        name: &str,
        args: &[String],
    ) -> Result<Vec<String>, String> {
        let Some(spec) = self.command_args(name) else {
            return Ok(args.to_vec());
        };
        args.iter()
            .enumerate()
            .map(|(i, a)| match spec.kind_at(i) {
                Some(ArgKind::Path) => {
                    let a = self.context_path(view, a)?;
                    let path = kawoosh_doc::paths::expand(Path::new(&a), &self.cwd);
                    // Win32 can silently strip a trailing space and use
                    // another file. A host's path keeps its own spelling.
                    if cfg!(windows)
                        && a.ends_with(' ')
                        && kawoosh_doc::paths::domain_of(&path).is_none()
                    {
                        return Err("a local Windows path cannot end in a trailing space".into());
                    }
                    Ok(path.display().to_string())
                }
                _ => Ok(a.clone()),
            })
            .collect()
    }

    /// What `%` names on `view`: its buffer's file, or the file a
    /// scratch stands for (`Buffer::about`).
    pub fn percent_path(&self, view: ViewId) -> Result<std::path::PathBuf, String> {
        self.views
            .get(view)
            .and_then(|v| self.buffers.get(v.buffer))
            .and_then(|b| b.path.clone().or_else(|| b.about.clone()))
            .ok_or_else(|| "no file for %".to_string())
    }

    /// A shell command line with `%` — the view's file, `%:h` its
    /// directory, `%:t` its name — put in, each quoted for the shell;
    /// `%%` is a `%`. What `:!CMD` runs.
    pub fn expand_percent(&self, view: ViewId, line: &str) -> Result<String, String> {
        Self::expand_percent_from(self.percent_path(view).ok().as_deref(), line, None)
    }

    /// [`Self::expand_percent`] with `%` naming `file` (none: "no file
    /// for %" when there is one), a path under `base` written from it —
    /// what a compile running in `base` is given (compile.md Decision
    /// 7): `e2e/login.spec.ts`, not the whole path; `.` for `base`.
    pub fn expand_percent_from(
        file: Option<&Path>,
        line: &str,
        base: Option<&Path>,
    ) -> Result<String, String> {
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(at) = rest.find('%') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            if let Some(r) = rest.strip_prefix('%') {
                out.push('%');
                rest = r;
                continue;
            }
            let path = file
                .map(Path::to_path_buf)
                .ok_or_else(|| "no file for %".to_string())?;
            let (path, r) = if let Some(r) = rest.strip_prefix(":h") {
                (kawoosh_doc::paths::parent(&path).unwrap_or(path), r)
            } else if let Some(r) = rest.strip_prefix(":t") {
                (
                    kawoosh_doc::paths::file_name(&path)
                        .map(std::path::PathBuf::from)
                        .unwrap_or(path),
                    r,
                )
            } else {
                (path, rest)
            };
            let p = match base.and_then(|b| path.strip_prefix(b).ok()) {
                Some(rel) if rel.as_os_str().is_empty() => ".".to_string(),
                // The program of a command (`% --help`, `make && %`): a
                // bare name the shell would look for on the PATH, so it
                // is the file beside, `./NAME`.
                Some(rel) if rel.components().count() == 1 && at_program(&out) => {
                    format!("./{}", rel.display())
                }
                Some(rel) => rel.display().to_string(),
                None => path.display().to_string(),
            };
            out.push('\'');
            out.push_str(&p.replace('\'', "'\\''"));
            out.push('\'');
            rest = r;
        }
        out.push_str(rest);
        Ok(out)
    }

    /// A path argument's `%` — the view's file — with a modifier and
    /// the rest of the argument; any other argument as it is.
    fn context_path(&self, view: ViewId, arg: &str) -> Result<String, String> {
        if !arg.starts_with('%') {
            return Ok(arg.to_string());
        }
        Ok(Self::percent_of(&self.percent_path(view)?, arg))
    }

    /// Path argument `arg`'s `%` as `file`: `%` the path, `%:h` its
    /// directory, `%:t` its name, the rest of the argument after; an
    /// argument with no `%` as it is.
    pub fn percent_of(file: &std::path::Path, arg: &str) -> String {
        let Some(rest) = arg.strip_prefix('%') else {
            return arg.to_string();
        };
        let path = file.to_path_buf();
        let (path, rest) = if let Some(r) = rest.strip_prefix(":h") {
            (
                kawoosh_doc::paths::parent(&path)
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(path.clone()),
                r,
            )
        } else if let Some(r) = rest.strip_prefix(":t") {
            (
                kawoosh_doc::paths::file_name(&path)
                    .map(std::path::PathBuf::from)
                    .unwrap_or(path.clone()),
                r,
            )
        } else {
            (path, rest)
        };
        format!("{}{rest}", path.display())
    }

    pub fn register_with_char(&mut self, name: &str, run: impl Fn(&mut Editor, &Ctx) + 'static) {
        self.register_kind_char(name, Kind::Other, run);
    }

    /// [`Editor::register_with_char`] for a command the character names
    /// something with, which reads the key ([`Spec::takes_key`]).
    pub fn register_with_key(&mut self, name: &str, run: impl Fn(&mut Editor, &Ctx) + 'static) {
        self.register_spec(Spec::new(name).takes_key(), run);
    }

    pub fn register_kind_char(
        &mut self,
        name: &str,
        kind: Kind,
        run: impl Fn(&mut Editor, &Ctx) + 'static,
    ) {
        self.register_spec(Spec::new(name).kind(kind).takes_char(), run);
    }

    /// [`Editor::register_kind_char`] reading the key ([`Spec::takes_key`]).
    pub fn register_kind_key(
        &mut self,
        name: &str,
        kind: Kind,
        run: impl Fn(&mut Editor, &Ctx) + 'static,
    ) {
        self.register_spec(Spec::new(name).kind(kind).takes_key(), run);
    }

    /// A motion over every head: `f(buf, head, count) -> new head`.
    pub fn motion(
        &mut self,
        name: &str,
        kind: MotionKind,
        f: impl Fn(&Buffer, usize, usize) -> usize + 'static,
    ) {
        self.register_kind(name, Kind::Motion(kind), move |ed, ctx| {
            let extend = ed.mode(ctx.view) == Mode::Visual || ed.pending_op.is_some();
            let id = ed.views[ctx.view].buffer;
            let buf = &ed.buffers[id];
            let v = &mut ed.views[ctx.view];
            v.sels
                .map(|s| s.with_head(f(buf, s.head, ctx.count.max(1)).min(buf.len()), extend));
            v.goal_col = None;
        });
    }

    /// Every top-level command name, sorted.
    pub fn command_names(&self) -> Vec<&str> {
        self.commands.names()
    }

    pub fn has_command(&self, name: &str) -> bool {
        self.commands.contains(name)
    }

    // ------------------------------------------------------------ facts

    /// Says that `fact` holds, or no longer does — the shell's word on
    /// what it has (`store`, `lsp`, `terminal`), a plugin's on its own.
    pub fn fact(&mut self, fact: &str, on: bool) {
        if on {
            self.commands.facts.insert(fact.to_string());
        } else {
            self.commands.facts.remove(fact);
        }
    }

    /// What a `when` is answered from on `view` ([`command::Facts`]).
    pub fn facts(&self, view: Option<ViewId>) -> command::Facts<'_> {
        let buffer = view
            .and_then(|v| self.views.get(v))
            .map(|v| (v.buffer, &self.buffers[v.buffer]))
            .map(|(id, b)| command::BufFacts {
                id: slotmap::Key::data(&id).as_ffi(),
                name: b.name.as_str(),
                language: &b.language,
                modified: b.modified,
                file: b.path.is_some(),
                read_only: b.read_only,
            });
        command::Facts {
            published: Some(&self.commands.facts),
            visual: view.is_some_and(|v| self.mode(v) == Mode::Visual),
            buffer,
            field: view.and_then(|v| self.field_name(v)),
            prompt: view.is_some() && view == self.prompt_view(),
        }
    }

    /// Whether `fact` holds on `view`.
    pub fn holds(&self, view: Option<ViewId>, fact: &str) -> bool {
        self.facts(view).holds(fact)
    }

    /// The places with maps of their own that `view` is in, the
    /// innermost first (docs/design/local-maps.md): each local scope
    /// whose fact holds on it. On a field — the command line over a
    /// pane, a view's query — only what the view itself answers counts
    /// (its field, `prompt`, its buffer): a pane's own facts are the
    /// pane's, not the line's opened over it. The resident pane view is
    /// the pane's keys, and has them all.
    pub fn key_scopes(&self, view: ViewId) -> Vec<String> {
        let mut facts = self.facts(Some(view));
        if self.is_field(view) && !self.is_pane_view(view) {
            facts.published = None;
        }
        self.keymap.scopes_holding(|s| facts.holds(s))
    }

    /// The buffer a `buffer#ID` place is, while it is open.
    fn scope_buffer(&self, scope: &str) -> Option<&Buffer> {
        let ffi: u64 = scope.strip_prefix("buffer#")?.parse().ok()?;
        let id = BufferId::from(slotmap::KeyData::from_ffi(ffi));
        self.buffers.get(id)
    }

    /// A place as a listing names it: one buffer by its buffer's name
    /// (`buffer notes.md`) rather than its handle, every other place as
    /// its fact (`language:dir`).
    pub fn place_name(&self, scope: &str) -> String {
        match self.scope_buffer(scope).filter(|b| !b.name.is_empty()) {
            Some(b) => format!("buffer {}", b.name),
            None => scope.to_string(),
        }
    }

    /// A place in words, as the help says it: `the buffer notes.md`,
    /// `a dir buffer`, `the picker pane`.
    pub fn place_words(&self, scope: &str) -> String {
        match self.scope_buffer(scope).filter(|b| !b.name.is_empty()) {
            Some(b) => format!("the buffer {}", b.name),
            None if scope.starts_with("buffer#") => "one buffer".into(),
            None => command::fact_words(scope).unwrap_or_else(|| scope.to_string()),
        }
    }

    /// `keys` in `mode` as they resolve on `view`: its places' maps,
    /// then the global one ([`Keymap::lookup_in`]), a last ctrl chord
    /// read bare when nothing matched (`<C-w><C-v>` is `<C-w>v`).
    pub fn lookup_keys(&self, view: ViewId, mode: Mode, keys: &[String]) -> Lookup {
        self.lookup_scoped(view, &self.key_scopes(view), mode, keys)
    }

    fn lookup_scoped(
        &self,
        view: ViewId,
        scopes: &[String],
        mode: Mode,
        keys: &[String],
    ) -> Lookup {
        Keymap::lenient(keys, |keys| {
            let hit = self.keymap.lookup_active_in(scopes, mode, keys, &|bs| {
                self.pick_binding(view, bs).is_ok()
            });
            let mut bindings = match hit {
                // A command can have a reason to refuse the completed
                // chord. Keep its prefix only if no active mapping won.
                // A binding disabled by its own condition stays absent.
                Lookup::None
                    if mode == Mode::Normal && self.command_prefix(view, scopes, mode, keys) =>
                {
                    return Lookup::Prefix;
                }
                Lookup::None => return Lookup::None,
                Lookup::Prefix => Vec::new(),
                Lookup::Exact(bs) => bs,
            };
            self.resolve_fallback(view, scopes, mode, keys, &mut bindings);
            if bindings.is_empty() {
                Lookup::Prefix
            } else {
                Lookup::Exact(bindings)
            }
        })
    }

    fn resolve_fallback(
        &self,
        view: ViewId,
        scopes: &[String],
        mode: Mode,
        keys: &[String],
        bindings: &mut Vec<Binding>,
    ) {
        // Static lookup cannot tell whether a literal override or a
        // longer mapping is enabled. Re-resolve the candidates
        // for both dispatch and which-key.
        if let Some(fallback) = self.keymap.active_fallback(scopes, mode, keys, &|bs| {
            self.pick_binding(view, bs).is_ok()
        }) {
            *bindings = fallback;
        }
    }

    /// Whether longer bindings lie beneath `keys` in `mode` on `view`,
    /// its places' or the global ones.
    pub fn keys_deeper(&self, view: ViewId, mode: Mode, keys: &[String]) -> bool {
        self.keymap.deeper_in(&self.key_scopes(view), mode, keys)
    }

    /// Whether a longer binding can actually run in the current view.
    pub fn active_keys_deeper(&self, view: ViewId, mode: Mode, keys: &[String]) -> bool {
        self.keymap
            .active_deeper(&self.key_scopes(view), mode, keys, &|bs| {
                self.pick_binding(view, bs).is_ok()
            })
    }

    // A disabled command can still finish a chord and explain its refusal.
    // A binding disabled by its own condition does not own that chord.
    fn command_prefix(&self, view: ViewId, scopes: &[String], mode: Mode, keys: &[String]) -> bool {
        self.keymap
            .active_deeper(scopes, mode, keys, &|bs| !self.gated_off(view, bs))
    }

    /// What can follow `prefix` in `mode` on `view` — its places' keys
    /// with the global ones, a key's bindings the innermost first: the
    /// which-key's rows.
    pub fn next_keys(
        &self,
        view: ViewId,
        mode: Mode,
        prefix: &[String],
    ) -> Vec<(String, Vec<Binding>)> {
        let scopes = self.key_scopes(view);
        self.keymap.next_keys_with(&scopes, mode, prefix, |keys| {
            let hit = self.lookup_scoped(view, &scopes, mode, keys);
            // Active continuations have already won in lookup_scoped.
            // An unavailable descendant must leave an inherited key visible.
            if let Lookup::Exact(bs) = &hit
                && self.gated_off(view, bs)
            {
                Lookup::None
            } else {
                hit
            }
        })
    }

    /// Whether command `name` can run on `view` now: every condition of
    /// its `when` holds. The error is the reason, for the message.
    pub fn can(&self, view: Option<ViewId>, name: &str) -> Result<(), String> {
        match self.commands.spec(name) {
            Some(spec) => spec.check(&self.facts(view)),
            None => Ok(()),
        }
    }

    /// The binding of `bs` (newest first) to run on `view`: the first
    /// whose own `when` holds and whose command can run. None of them
    /// is the newest one's reason.
    pub fn pick_binding<'b>(&self, view: ViewId, bs: &'b [Binding]) -> Result<&'b Binding, String> {
        let mut first = None;
        for b in bs {
            match self.binding_runs(view, b) {
                Ok(()) => return Ok(b),
                Err(reason) => first.get_or_insert(reason),
            };
        }
        Err(first.unwrap_or_else(|| "nothing bound".into()))
    }

    /// Whether binding `b` can run on `view`: its own `when` holds and
    /// its command can run; else why not.
    fn binding_runs(&self, view: ViewId, b: &Binding) -> Result<(), String> {
        let facts = self.facts(Some(view));
        match b.when.iter().find(|c| facts.holds(&c.fact) != c.holds) {
            Some(c) => Err(command::unmet(&b.line(), c)),
            None => {
                let name = self.commands.resolve(&b.command, &b.args).name;
                self.can(Some(view), &name)
            }
        }
    }

    /// Whether every binding of `bs` is gated off on `view` by its own
    /// `when`: the key is not bound here at all — a picker's key in
    /// another pane — as good as unbound, where a binding whose command
    /// cannot run has a reason worth saying.
    pub fn gated_off(&self, view: ViewId, bs: &[Binding]) -> bool {
        if bs.iter().any(|b| b.when.is_empty()) {
            return false;
        }
        let facts = self.facts(Some(view));
        bs.iter()
            .all(|b| b.when.iter().any(|c| facts.holds(&c.fact) != c.holds))
    }

    /// A command running for a key says the key is not its here
    /// (`kawoosh.pass()`): the binding under this one gets it, and a
    /// key that types, with none left, types. What it did before it
    /// said so stays done; a command that passes should do nothing.
    pub fn pass(&mut self) {
        self.passed = true;
    }

    /// A mouse gesture as vim spells it — `<2-LeftMouse>`, a double
    /// click — resolved in the view's mode like a key: the binding
    /// [`Editor::pick_binding`] chooses runs, and the answer is whether
    /// one did. Nothing bound, or nothing whose `when` holds, is not an
    /// error: the caller does what the gesture does unbound.
    pub fn mouse(&mut self, view: ViewId, notation: &str) -> bool {
        let mode = self.mode(view);
        let scopes = self.key_scopes(view);
        let Lookup::Exact(bs) = self
            .keymap
            .lookup_in(&scopes, mode, &[notation.to_string()])
        else {
            return false;
        };
        match self.pick_binding(view, &bs) {
            Ok(b) => {
                let b = b.clone();
                self.run_step(view, &b.command, &b.args, None);
                true
            }
            Err(_) => false,
        }
    }

    /// Runs the bindings of `bs` that can run here, newest first, until
    /// one takes the key — a command that passes ([`Editor::pass`])
    /// hands it to the next — or says why none can run. True when one
    /// took it; false when none could, or every one passed. `text` is
    /// what the live key produced, passed to the command in [`Ctx`].
    pub fn run_bindings(
        &mut self,
        view: ViewId,
        bs: &[Binding],
        count: Option<usize>,
        text: Option<&str>,
    ) -> bool {
        let mut first = None;
        let mut ran = false;
        for b in bs {
            if let Err(reason) = self.binding_runs(view, b) {
                first.get_or_insert(reason);
                continue;
            }
            ran = true;
            let b = b.clone();
            self.run_step_with_text(view, &b.command, &b.args, count, text);
            if !std::mem::take(&mut self.passed) {
                return true;
            }
        }
        if !ran {
            self.pending_op = None;
            self.message = first.unwrap_or_else(|| "nothing bound".into());
        }
        false
    }

    /// [`Editor::run`] as a step of the stream: what `.` and a macro
    /// keep ([`repeat`]).
    fn run_step(&mut self, view: ViewId, name: &str, args: &[String], count: Option<usize>) {
        self.run_step_with_text(view, name, args, count, None);
    }

    fn run_step_with_text(
        &mut self,
        view: ViewId,
        name: &str,
        args: &[String],
        count: Option<usize>,
        text: Option<&str>,
    ) {
        self.passed = false;
        self.step_begin(view);
        self.run_with(view, name, args, count, None, text);
        // A command that passed the key on is not a step: the binding
        // that takes it is.
        if self.passed {
            return;
        }
        self.step_end(
            view,
            Step::Command {
                name: name.to_string(),
                args: args.to_vec(),
                count,
                arg_char: None,
            },
        );
    }

    /// Runs a command by name (an alias, with `!` or `?`, with its
    /// subcommand among `args` — [`Registry::resolve`]) with `args` on
    /// `view`, with an undo checkpoint around it; a path among the
    /// arguments is resolved first, a form the command has no word for
    /// or a condition it needs is refused with the reason as the
    /// message. A command without a body here — declared, or unknown —
    /// is the shell's ([`Effect::Shell`]).
    pub fn run(&mut self, view: ViewId, name: &str, args: &[String], count: Option<usize>) {
        self.run_with(view, name, args, count, None, None);
    }

    /// [`Editor::run`] with the character a `takes_char` command asked
    /// for: how the key after `f` or `r` runs it, and how a replayed
    /// step does.
    fn run_with(
        &mut self,
        view: ViewId,
        name: &str,
        args: &[String],
        count: Option<usize>,
        arg_char: Option<char>,
        text: Option<&str>,
    ) {
        let inv = self.commands.resolve(name, args);
        self.invoke(view, inv, count, arg_char, text, None);
    }

    fn invoke(
        &mut self,
        view: ViewId,
        inv: Invocation,
        count: Option<usize>,
        arg_char: Option<char>,
        text: Option<&str>,
        submission: Option<command::Submission>,
    ) {
        let naming = inv.name == "register";
        self.run_resolved(view, inv, count, arg_char, text, submission);
        // A plugin may wrap a typing command. Only retire sites when
        // the command moved away from the resulting insertion points.
        if self.views.contains_key(view) && self.live_sites(view).is_none() {
            self.views[view].change_sites = None;
        }
        // A named register lasts the command it was named for: through
        // an operator's motion and a `f`'s character, gone after.
        if !naming && self.pending_op.is_none() && self.awaiting_char.is_none() {
            self.pending_register = None;
        }
    }

    fn run_resolved(
        &mut self,
        view: ViewId,
        inv: Invocation,
        count: Option<usize>,
        arg_char: Option<char>,
        text: Option<&str>,
        submission: Option<command::Submission>,
    ) {
        if let Some(spec) = self.commands.spec(&inv.name)
            && !spec.takes(inv.form)
        {
            self.pending_op = None;
            self.message = format!("{} takes no {}", inv.name, inv.form.marker());
            return;
        }
        if let Err(reason) = self.can(Some(view), &inv.name) {
            self.pending_op = None;
            self.message = reason;
            return;
        }
        let args = match self.resolve_args(view, &inv.name, &inv.args) {
            Ok(a) => a,
            Err(reason) => {
                self.pending_op = None;
                self.message = reason;
                return;
            }
        };
        let kind = self
            .commands
            .spec(&inv.name)
            .map(|s| s.kind)
            .unwrap_or_default();
        // After an initial Visual miss, `d` could belong to the failed
        // selection or start a fresh `dd` or `diw`. Keep operator lookup
        // for the latter, but let a plain motion move without editing.
        // A register, like a count, is part of the following command.
        if inv.name != "register" && self.missed_visual_object.take() == Some(view) {
            match (self.pending_op, kind) {
                (None, Kind::Operator) => {
                    self.missed_visual_object = Some(view);
                    self.message =
                        "selection failed · repeat the operator or choose a text object".into();
                }
                (Some((op, _)), Kind::Motion(_)) => {
                    self.pending_op = None;
                    self.message = format!("selection failed · {op} cancelled");
                }
                _ => {}
            }
        }
        // A jump's move, not an operator's range: `dG` is an edit.
        if self.pending_op.is_none() && self.commands.spec(&inv.name).is_some_and(|s| s.jump) {
            self.jumping = true;
        }
        // A count before the operator is the motion's, multiplied
        // with the motion's own as vim's is: `2dw` is `d2w`, `2d3w`
        // six words. (`2dd` is the operator's own doubling.) A text
        // object's the same: `2daf` is `d2af`.
        let count = match (kind, self.pending_op) {
            (Kind::Motion(_) | Kind::TextObject, Some((_, n))) if n > 0 => {
                Some(count.unwrap_or(1).max(1) * n)
            }
            _ => count,
        };
        let ctx = Ctx {
            view,
            submission,
            count: count.unwrap_or(1).max(1),
            has_count: count.is_some(),
            form: inv.form,
            args,
            arg_char,
            text: text.map(str::to_string),
        };
        let Some(cmd) = self.commands.body(&inv.name) else {
            self.pending_op = None;
            // A word with subcommands and no command of its own — `tab`,
            // `delete to` — asks which.
            if self.commands.spec(&inv.name).is_none() {
                let subs = self.commands.subcommands(&inv.name);
                if !subs.is_empty() {
                    self.message = format!("{} what? ({})", inv.name, subs.join(", "));
                    return;
                }
            }
            self.effects.push(Effect::Shell {
                name: inv.name,
                ctx,
            });
            return;
        };
        // Absolute placement supersedes a hidden offset even when Home
        // lands on the displayed caret. invoke() retires sites on movement,
        // so a blocked relative motion can safely keep the original sites.
        if matches!(inv.name.as_str(), "line start" | "line end insert") {
            self.views[view].change_sites = None;
        }
        self.run_cmd(&cmd, kind, ctx);
    }

    fn run_cmd(&mut self, cmd: &Rc<dyn Command<Editor>>, kind: Kind, ctx: Ctx) {
        if !self.views.contains_key(ctx.view) {
            return;
        }
        self.open_checkpoint(ctx.view);
        let op_before = self.pending_op;
        self.missed.clear();
        cmd.run(self, &ctx);
        if let Some(v) = self.views.get_mut(ctx.view)
            && v.visual_bare
            && v.sels.iter().any(|s| !s.is_empty())
        {
            v.visual_bare = false;
        }
        // An operator waiting on a motion: the motion just extended every
        // selection, so apply the operator now (mvp.md D4: operators
        // compose with the selection set, not with "the cursor").
        if let Some((op, _)) = op_before
            && self.pending_op == op_before
        {
            match kind {
                Kind::Motion(_) | Kind::TextObject => {
                    self.pending_op = None;
                    self.finish_operator(ctx.view, op, kind);
                }
                Kind::Operator => {}
                Kind::Other => self.pending_op = None,
            }
        }
        if self.views.contains_key(ctx.view) {
            self.close_checkpoint(ctx.view);
        }
    }

    /// Apply the operator to successful heads only. A failed head
    /// contributes neither a line to the register nor an insertion
    /// point to a change. Otherwise keep it through the edit.
    fn finish_operator(&mut self, view: ViewId, op: &str, kind: Kind) {
        let id = self.views[view].buffer;
        let buf = &self.buffers[id];
        let version = buf.version();
        let lines = std::mem::take(&mut self.object_lines);
        let sels = &mut self.views[view].sels;
        let primary = sels.primary();
        let mut skipped = Vec::new();
        if !self.missed.is_empty() {
            // Selection normalization may have merged a miss into a hit.
            self.missed.sort_unstable();
            let mut active = Selections {
                items: Vec::new(),
                primary: 0,
            };
            for &s in sels.iter() {
                if s.is_empty() && self.missed.binary_search(&s.head).is_ok() {
                    skipped.push(s);
                } else {
                    if s == primary {
                        active.primary = active.len();
                    }
                    active.items.push(s);
                }
            }
            if active.is_empty() {
                return;
            }
            *sels = active;
        }
        let ranges = match kind {
            Kind::Motion(kind) => sels
                .iter()
                .map(|s| commands::op_range(buf, s, kind, 1))
                .collect(),
            Kind::TextObject => commands::object_ranges(self, view, lines),
            _ => unreachable!(),
        };
        commands::apply_operator(self, view, op, ranges);
        if op != "change" && !skipped.is_empty() {
            let buf = &self.buffers[id];
            let sels = &mut self.views[view].sels;
            for s in skipped {
                if let Ok(at) =
                    buf.journal()
                        .transform_offset(s.head, version, kawoosh_doc::Bias::Right)
                {
                    if s == primary {
                        sels.primary = sels.len();
                    }
                    sels.items.push(Selection::point(buf.floor_char(at)));
                }
            }
            sels.normalize();
        }
    }

    // ------------------------------------------------------------ the stream

    /// The register `q` is recording into, for the status line.
    pub fn recording(&self) -> Option<char> {
        self.repeat.recording()
    }

    /// A pointer selection can end Insert without a key to close the
    /// typing transaction and start a new repeatable change.
    pub fn finish_pointer_insert(&mut self, view: ViewId) {
        self.run_step(view, "normal", &[], None);
        self.restart_change(view);
    }

    /// Discard motions abandoned by a jump or a mouse selection.
    /// Capture the final selection when the next command starts.
    pub fn restart_change(&mut self, view: ViewId) {
        self.repeat.current.clear();
        self.repeat.current_view = Some(view);
    }

    fn step_begin(&mut self, view: ViewId) {
        self.repeat.cycled = false;
        self.edited = false;
        if let Some(v) = self.views.get_mut(view)
            && v.mode != Mode::Insert
        {
            v.private_insert = false;
        }
        // Editing elsewhere must neither borrow a restored shape nor
        // leave it missing on return. A cancelled prompt can also
        // leave a Visual selection with no steps.
        if (self.repeat.current_view != Some(view) || self.repeat.current.is_empty())
            && !self.is_field(view)
        {
            if self.mode(view) == Mode::Visual
                || matches!(self.repeat.current.first(), Some(Step::Visual(_)))
            {
                self.restart_change(view);
                if self.mode(view) == Mode::Visual {
                    let visual = repeat::Visual::capture(self.buffer_of(view), &self.views[view]);
                    self.repeat.current.push(Step::Visual(visual));
                }
            } else {
                self.repeat.current_view = Some(view);
            }
        }
    }

    /// A step done on `view`: into the macro being recorded, and into
    /// the change under way — complete, and `.`'s if it edited, once
    /// nothing is left open on the view ([`repeat`]).
    fn step_end(&mut self, view: ViewId, step: Step) {
        // A pane's own field is typed into, not edited.
        if self.is_field(view) && self.prompt.as_ref().map(|p| p.field) != Some(view) {
            return;
        }
        if self
            .prompt_view()
            .is_some_and(|field| self.buffer_of(field).private)
        {
            self.repeat.private_step();
            return;
        }
        // A command step is kept resolved — `insert line start` as one
        // name, an alias by what it names, the form's marker on it —
        // whatever the binding spelled.
        let (step, resolved) = match step {
            Step::Command {
                name,
                args,
                count,
                arg_char,
            } => {
                let inv = self.commands.resolve(&name, &args);
                let step = Step::Command {
                    name: format!("{}{}", inv.name, inv.form.marker()),
                    args: inv.args,
                    count,
                    arg_char,
                };
                (step, Some(inv.name))
            }
            text => (text, None),
        };
        let resolved = resolved.as_deref();
        // A clipboard request has no edit of its own. Its eventual reply
        // records the text or put exactly once, if it is still wanted.
        if resolved == Some("paste clipboard") {
            return;
        }
        // `q` is never in what it records; nothing inside a replay is,
        // the step that started it having been.
        if self.repeat.depth == 0 && resolved != Some("macro record") {
            self.repeat.record(&step);
        }
        // A history walk records the replacement itself for dot. The
        // command to walk belongs only to a macro.
        if self.repeat.cycled || matches!(resolved, Some("put older" | "put newer")) {
            self.repeat.current.clear();
            return;
        }
        if self.views.get(view).is_some_and(|v| v.private_insert) {
            self.repeat.current.clear();
            return;
        }
        // `.` is the engine's own edits: what the shell runs is not one,
        // and `.` and `@` are made of steps rather than being one.
        let own = matches!(resolved, Some("repeat" | "macro record" | "macro play"));
        let shell = resolved.is_some_and(|n| self.commands.body(n).is_none());
        let open = |ed: &Self| {
            ed.pending_op.is_some()
                || ed.pending_register.is_some()
                || ed.awaiting_char.is_some()
                || ed.surround.ranges.is_some()
                || ed.surround.from.is_some()
                || ed.prompt.is_some()
                || matches!(ed.mode(view), Mode::Insert | Mode::Visual)
        };
        if own || shell {
            // A shell's command ends what `"` or an operator began
            // (`"_<C-o>`): those steps are no change's.
            if shell && !own && !open(self) {
                self.repeat.current.clear();
            }
            return;
        }
        repeat::push(&mut self.repeat.current, step);
        if open(self) {
            return;
        }
        if self.edited {
            self.repeat.last_change = std::mem::take(&mut self.repeat.current);
        } else {
            self.repeat.current.clear();
        }
    }

    /// Runs `steps` on `view` as the keys would have — one to the
    /// prompt while it is open — with the stream tracked as for keys,
    /// so `.` after a macro is the macro's last change. Replays nest
    /// to [`repeat::DEPTH`] and the outermost has [`repeat::BUDGET`]
    /// steps in all: a macro that plays itself ends there, since no
    /// step here fails the way vim's motions do.
    pub fn replay(&mut self, view: ViewId, steps: &[Step]) {
        if self.repeat.depth >= repeat::DEPTH {
            self.message = format!("replay {} deep, stopped", repeat::DEPTH);
            return;
        }
        if self.repeat.depth == 0 {
            self.repeat.budget = repeat::BUDGET;
        }
        self.repeat.depth += 1;
        for step in steps {
            if self.repeat.budget == 0 {
                self.message = format!("replay past {} steps, stopped", repeat::BUDGET);
                break;
            }
            self.repeat.budget -= 1;
            let view = match self.prompt_view() {
                Some(p) if !self.is_field(view) => p,
                _ => view,
            };
            if !self.views.contains_key(view) {
                break;
            }
            self.step_begin(view);
            match step {
                Step::Visual(visual) => {
                    let v = &mut self.views[view];
                    if !visual.apply(&self.buffers[v.buffer], v) {
                        self.message = "cannot repeat with a different number of carets".into();
                        break;
                    }
                    self.set_mode(view, Mode::Visual);
                }
                Step::Text(t) => {
                    if self.mode(view) == Mode::Insert {
                        self.insert_text(view, t);
                    }
                }
                Step::Command {
                    name,
                    args,
                    count,
                    arg_char,
                } => {
                    // The step carries the character its command asked
                    // for; the asking is not left waiting on a key.
                    if arg_char.is_some() {
                        self.awaiting_char = None;
                    }
                    self.run_with(view, name, args, *count, *arg_char, None);
                }
            }
            self.after_prompt_key(view);
            self.step_end(view, step.clone());
        }
        self.repeat.depth -= 1;
    }

    /// `.`: the last change again, on the selections as they are. A
    /// count replaces the change's — the first command's that had one,
    /// else the first command's — and is the change's from then on.
    pub fn repeat_change(&mut self, view: ViewId, count: Option<usize>) {
        let mut steps = self.repeat.last_change.clone();
        if steps.is_empty() {
            self.message = "nothing to repeat".into();
            return;
        }
        if let Some(n) = count {
            let counted = |s: &Step| matches!(s, Step::Command { count: Some(_), .. });
            // Not the naming of a register, which takes no count.
            let command = |s: &Step| matches!(s, Step::Command { name, .. } if name != "register");
            let at = steps
                .iter()
                .position(counted)
                .or_else(|| steps.iter().position(command));
            for (i, s) in steps.iter_mut().enumerate() {
                if let Step::Command { count, .. } = s {
                    *count = (Some(i) == at).then_some(n);
                }
            }
        }
        self.replay(view, &steps);
    }

    // ------------------------------------------------------------ undo

    /// The tree's root is the text as it is when the first command
    /// runs: what there is to come back to.
    fn open_checkpoint(&mut self, view: ViewId) {
        self.begin_checkpoint(self.views[view].buffer, Some(view));
    }

    /// Return true only to the owner of a new undo node. Nested edits
    /// join the command or typing session that already owns the node.
    fn begin_checkpoint(&mut self, id: BufferId, view: Option<ViewId>) -> bool {
        let h = self.history.entry(id).or_default();
        if h.open.is_some() {
            return false;
        }
        let buf = &self.buffers[id];
        let sels = view
            .map(|v| &self.views[v])
            .or_else(|| self.views.values().find(|v| v.buffer == id))
            .map(|v| v.sels.clone())
            .unwrap_or_default();
        if h.nodes.is_empty() {
            h.nodes.push(Node {
                edits: None,
                root: buf.text_root(),
                sels: sels.clone(),
                parent: None,
                child: None,
                seq: 0,
                at: None,
            });
            h.next_seq = 1;
            h.current = 0;
        }
        h.open = Some((
            Checkpoint {
                ambiguous: false,
                root: buf.text_root(),
                sels,
            },
            buf.version(),
        ));
        true
    }

    /// Whether these bytes were inserted together during the open editing session.
    pub fn newly_inserted(&self, id: BufferId, range: &Range<usize>) -> bool {
        let Some((_, since)) = self.history.get(&id).and_then(|h| h.open.as_ref()) else {
            return false;
        };
        let buf = &self.buffers[id];
        buf.journal()
            .changed_since(*since, buf.len())
            .ok()
            .flatten()
            .is_some_and(|c| {
                c.start == c.old_end && c.start <= range.start && range.end <= c.new_end
            })
    }

    fn close_checkpoint(&mut self, view: ViewId) {
        // Insert mode keeps one entry for the whole session of typing.
        if self.mode(view) == Mode::Insert {
            return;
        }
        self.settle_checkpoint(self.views[view].buffer);
    }

    /// The open checkpoint becomes a node if the text moved since it
    /// was taken — a child of the text's node, whatever was made from
    /// there before staying as a branch — and is dropped if not.
    fn settle_checkpoint(&mut self, id: BufferId) {
        self.settle_own(id);
        // A multibuffer's change settles with the sources it reached.
        if self.multis.contains_key(&id) {
            self.settle_multi(id);
        }
    }

    fn settle_own(&mut self, id: BufferId) {
        let Some(buf) = self.buffers.get(id) else {
            return;
        };
        let version = buf.version();
        let h = self.history.entry(id).or_default();
        let Some((cp, v0)) = h.open.take() else {
            return;
        };
        if v0 == version {
            return;
        }
        // Coming back to the parent lands where the change began, on
        // the text it began from — which an edit made outside any
        // command (a plugin's `set_text`, a reload) may have moved
        // since the node was made.
        if !h.nodes[h.current].root.same_text(&cp.root) {
            // The recorded edits no longer connect the roots on either
            // side of a checkpoint changed outside history.
            for (i, node) in h.nodes.iter_mut().enumerate() {
                if i == h.current || node.parent == Some(h.current) {
                    node.edits = None;
                }
            }
        }
        h.nodes[h.current].root = cp.root;
        h.nodes[h.current].sels = cp.sels.clone();
        let node = h.nodes.len();
        h.nodes.push(Node {
            edits: (!cp.ambiguous)
                .then(|| buf.journal().edits_since(v0).ok())
                .flatten()
                .map(|edits| edits.cloned().collect()),
            root: buf.text_root(),
            sels: cp.sels,
            parent: Some(h.current),
            child: None,
            seq: h.next_seq,
            at: Some(Instant::now()),
        });
        h.next_seq += 1;
        h.nodes[h.current].child = Some(node);
        h.current = node;
        h.prune();
        self.edited = true;
    }

    /// What each selection of `view` covers, as an operator in visual
    /// mode takes it: the head's character included, whole lines under
    /// `V`.
    pub fn selection_ranges(&self, view: ViewId) -> Vec<Range<usize>> {
        commands::sel_ranges(self, view)
    }

    /// Buffer `id`'s text made `text` by the edits that change only the
    /// lines that differ (`kawoosh_doc::line_diff`), applied as
    /// [`Editor::apply_edits`] applies — one undo node, every caret
    /// carried — so a caret on a line left alone stays: a formatter's
    /// answer (docs/design/formatters.md Decision 3). With `version`,
    /// only while the buffer is still at it. The edits made, or why not.
    pub fn replace_diffed(
        &mut self,
        id: BufferId,
        text: &str,
        version: Option<Version>,
    ) -> Result<usize, String> {
        let Some(b) = self.buffers.get(id) else {
            return Err("no such buffer".into());
        };
        if version.is_some_and(|v| v != b.version()) {
            return Err("the text moved since".into());
        }
        if b.read_only {
            return Err("read-only".into());
        }
        let edits = kawoosh_doc::line_diff::line_edits(&b.text(), text);
        if edits.is_empty() {
            return Ok(0);
        }
        let n = edits.len();
        if self.apply_edits(id, &edits) {
            Ok(n)
        } else {
            Err(std::mem::take(&mut self.message))
        }
    }

    /// Back to the parent state; false at the root.
    pub fn undo(&mut self, view: ViewId) -> bool {
        let id = self.views[view].buffer;
        if self.is_multi(id) {
            return self.multi_undo(view, true);
        }
        self.settle_checkpoint(id);
        let h = self.history.entry(id).or_default();
        let Some(target) = h.nodes.get(h.current).and_then(|n| n.parent) else {
            return false;
        };
        self.go_to(view, target)
    }

    /// Forward to the child last stepped to or made; false at a leaf.
    pub fn redo(&mut self, view: ViewId) -> bool {
        let id = self.views[view].buffer;
        if self.is_multi(id) {
            return self.multi_undo(view, false);
        }
        self.settle_checkpoint(id);
        let h = self.history.entry(id).or_default();
        let Some(target) = h.nodes.get(h.current).and_then(|n| n.child) else {
            return false;
        };
        self.go_to(view, target)
    }

    /// To the state made just before (or after) the one the text is
    /// at, in time over the whole tree — vim's `g-` and `g+`, which
    /// reach a branch `u` cannot. False at the ends.
    pub fn undo_by_time(&mut self, view: ViewId, older: bool) -> bool {
        let id = self.views[view].buffer;
        if self.is_multi(id) {
            return self.multi_undo(view, older);
        }
        self.settle_checkpoint(id);
        let h = self.history.entry(id).or_default();
        let Some(seq) = h.nodes.get(h.current).map(|n| n.seq) else {
            return false;
        };
        let Some(target) = h.by_seq(seq, older) else {
            return false;
        };
        self.go_to(view, target)
    }

    /// Puts node `target` in the buffer: the selections of the state
    /// left are kept for coming back, the redo pointers along the way
    /// are turned to point down the path taken — so `<C-r>` retraces
    /// it — and the text is restored once, as one journaled edit.
    /// `restore` says whether this is the saved text: undone back to it,
    /// the buffer is clean again.
    fn go_to(&mut self, view: ViewId, target: usize) -> bool {
        let id = self.views[view].buffer;
        let done = self.go_to_in(id, Some(view), target);
        self.sync_multis();
        done
    }

    /// Only a direct undo has an invoking view. During excerpt undo
    /// all source views are siblings, with their own current selections.
    fn go_to_in(&mut self, id: BufferId, view: Option<ViewId>, target: usize) -> bool {
        let h = self.history.entry(id).or_default();
        if target == h.current || target >= h.nodes.len() {
            return false;
        }
        // The path up from the text's node and down to the target
        // meet at their common ancestor.
        let ancestors = |h: &History, mut n: usize| -> Vec<usize> {
            let mut path = vec![n];
            while let Some(p) = h.nodes[n].parent {
                path.push(p);
                n = p;
            }
            path
        };
        let up = ancestors(h, h.current);
        let down = ancestors(h, target);
        let meet = up.iter().find(|n| down.contains(n)).copied();
        let from = h.current;
        if let Some(view) = view {
            h.nodes[from].sels = self.views[view].sels.clone();
        }
        for w in up
            .iter()
            .take_while(|n| Some(**n) != meet)
            .zip(up.iter().skip(1))
        {
            h.nodes[*w.1].child = Some(*w.0);
        }
        for w in down
            .iter()
            .take_while(|n| Some(**n) != meet)
            .zip(down.iter().skip(1))
        {
            h.nodes[*w.1].child = Some(*w.0);
        }
        h.current = target;
        self.history_moves += 1;
        let root = h.nodes[target].root.clone();
        let sels = h.nodes[target].sels.clone();
        let buf = &mut self.buffers[id];
        let path = self
            .views
            .iter()
            .any(|(key, v)| Some(key) != view && v.buffer == id)
            .then(|| {
                if let Some(meet) = meet
                    && h.nodes[from].root.same_text(buf.tree())
                {
                    h.path_edits(&up, &down, meet)
                } else {
                    let mut path = kawoosh_doc::Journal::new();
                    path.record(kawoosh_doc::diff_trees(buf.tree(), &root));
                    (path, false)
                }
            });
        let mut visual = Vec::new();
        if let Some((path, exact)) = path {
            let index = edits::OrderedChanges::index(&path);
            for (key, v) in self
                .views
                .iter_mut()
                .filter(|(key, v)| Some(*key) != view && v.buffer == id)
            {
                if v.mode == Mode::Visual {
                    // A diff of repeated words cannot prove which word
                    // survived. Only exact edges may keep a live operator.
                    let expected = if exact {
                        v.sels
                            .iter()
                            .map(|s| index.span(commands::visual_span(buf, s, v.visual_linewise)))
                            .collect::<Option<Vec<_>>>()
                    } else {
                        None
                    };
                    visual.push((key, expected));
                }
                v.sels.map(|s| s.map_offsets(|at| index.carry(at)));
                v.goal_col = None;
                v.drawn_caret = None;
            }
        }
        buf.restore(root);
        if let Some(view) = view {
            let v = &mut self.views[view];
            v.sels = sels;
            v.placed_by_edit = Some((id, buf.version()));
        }
        for v in self.views.values_mut().filter(|v| v.buffer == id) {
            v.sels.snap_to(buf);
            // What an undo puts back is no field to type over.
            v.fill = None;
        }
        // Joining a line or composing a grapheme just outside the old
        // range can widen a visual operator even without an overlap.
        for (key, expected) in visual {
            let sibling = &mut self.views[key];
            sibling.check_visual_span(buf, expected);
            if sibling.mode == Mode::Visual {
                // The exact undo path proved this range survived. Jump
                // capture must use it, not infer an offset from a common
                // prefix that may contain several copies of the same word.
                sibling.placed_by_edit = Some((id, buf.version()));
            }
        }
        true
    }

    /// The buffer's undo tree as its states, in the order made (a
    /// parent before its children, the root first) — then, while insert
    /// mode is typing, the typing as one more, a child of the text's
    /// node. Every row past the root carries the change from its
    /// parent. It walks every root, so a panel reads it once per change
    /// ([`Editor::history_key`] says when), not once a frame.
    pub fn history(&self, buffer: BufferId) -> Vec<HistoryRow> {
        let Some(buf) = self.buffers.get(buffer) else {
            return Vec::new();
        };
        let Some(h) = self.history.get(&buffer) else {
            return Vec::new();
        };
        let pending = h.pending(buf.version());
        let now = buf.tree();
        let mut rows: Vec<HistoryRow> = h
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| HistoryRow {
                change: n.parent.map(|p| Change::between(&h.nodes[p].root, &n.root)),
                parent: n.parent,
                seq: n.seq,
                at: n.at,
                current: i == h.current && !pending,
                saved: buf.is_saved_text(&n.root),
                pending: false,
            })
            .collect();
        if pending && let Some(parent) = h.nodes.get(h.current) {
            rows.push(HistoryRow {
                change: Some(Change::between(&parent.root, now)),
                parent: Some(h.current),
                seq: h.next_seq,
                at: None,
                current: true,
                saved: buf.is_saved_text(now),
                pending: true,
            });
        }
        rows
    }

    /// Undo sequence numbers on the current branch, newest first.
    /// A draft edit is still present if its sequence is on this branch.
    pub fn active_history(&self, buffer: BufferId) -> impl Iterator<Item = u64> + '_ {
        let history = self.history.get(&buffer);
        let mut next = history.map(|h| h.current);
        let pending = history.and_then(|h| {
            h.pending(self.buffers.get(buffer)?.version())
                .then_some(h.next_seq)
        });
        pending.into_iter().chain(std::iter::from_fn(move || {
            let node = history?.nodes.get(next?)?;
            next = node.parent;
            Some(node.seq)
        }))
    }

    /// What [`Editor::history`] would be read at: the states kept, the
    /// one the text is at, and whether typing is in progress — with
    /// the buffer's version, enough to know the rows are still the ones.
    pub fn history_key(&self, buffer: BufferId) -> (usize, usize, bool) {
        let Some(h) = self.history.get(&buffer) else {
            return (0, 0, false);
        };
        let version = self.buffers.get(buffer).map(|b| b.version());
        let pending = version.is_some_and(|v| h.pending(v));
        (h.nodes.len(), h.current, pending)
    }

    /// Row `index`'s change as lines ([`Hunk::between`] the parent's
    /// text and the row's). `None` for the root.
    pub fn history_hunk(&self, buffer: BufferId, index: usize) -> Option<Hunk> {
        let (old, new) = self.history_texts(buffer, index)?;
        Some(Hunk::between(&old, &new))
    }

    /// The two texts row `index` of [`Editor::history`] lies between —
    /// its parent's and its own (the typing in progress's: the text
    /// now) — shared pieces, no copy: what a hunk of it is masked by
    /// as a whole (docs/design/secrets.md Decision 9).
    pub fn history_texts(
        &self,
        buffer: BufferId,
        index: usize,
    ) -> Option<(text_buffer::Buffer, text_buffer::Buffer)> {
        let buf = self.buffers.get(buffer)?;
        let h = self.history.get(&buffer)?;
        let (old, new) = if let Some(n) = h.nodes.get(index) {
            (&h.nodes[n.parent?].root, &n.root)
        } else if index == h.nodes.len() && h.pending(buf.version()) {
            (&h.nodes.get(h.current)?.root, buf.tree())
        } else {
            return None;
        };
        Some((old.clone(), new.clone()))
    }

    /// Steps the view's buffer to row `index` of [`Editor::history`] and
    /// says whether it moved. Typing in progress is settled first, into
    /// a node, so the indexes are the list's; in insert mode the
    /// checkpoint is opened again after, so what is typed next is its
    /// own state.
    pub fn history_seek(&mut self, view: ViewId, index: usize) -> bool {
        let id = self.views[view].buffer;
        if self.is_multi(id) {
            self.message = "a multibuffer's history is its files'".into();
            return false;
        }
        self.settle_checkpoint(id);
        let moved = self.go_to(view, index);
        if self.mode(view) == Mode::Insert {
            self.open_checkpoint(view);
        }
        moved
    }

    /// The buffer's undo tree as data, for a draft to keep: every state
    /// in the order made (a parent before its children, the root
    /// first), and which one the text is at. Typing in progress is one
    /// more state, a child of the text's node and the current one, so
    /// a draft written mid-insert can be undone to before it.
    /// [`Editor::set_history_states`] puts it back.
    pub fn history_states(&self, id: BufferId) -> (Vec<HistoryState>, usize) {
        let Some(h) = self.history.get(&id) else {
            return (Vec::new(), 0);
        };
        let Some(buf) = self.buffers.get(id) else {
            return (Vec::new(), 0);
        };
        let mut states: Vec<HistoryState> = h
            .nodes
            .iter()
            .map(|n| HistoryState {
                edits: n.edits.clone(),
                root: n.root.clone(),
                sels: n.sels.clone(),
                parent: n.parent,
                child: n.child,
                seq: n.seq,
                at: n.at,
            })
            .collect();
        let mut current = h.current;
        // Typing in progress, or an edit made outside any command that
        // no settle has written into the node yet: the text is not the
        // current state's, so it becomes one more, as `settle_checkpoint`
        // would make it — the parent's text what the change began from.
        let began = match &h.open {
            Some((cp, v0)) if buf.version() != *v0 => Some((cp.root.clone(), cp.sels.clone())),
            _ => states
                .get(current)
                .filter(|s| !s.root.same_text(buf.tree()))
                .map(|s| (s.root.clone(), s.sels.clone())),
        };
        if let Some((root, sels)) = began
            && !states.is_empty()
        {
            let node = states.len();
            if !states[current].root.same_text(&root) {
                for (i, state) in states.iter_mut().enumerate() {
                    if i == current || state.parent == Some(current) {
                        state.edits = None;
                    }
                }
            }
            states[current].root = root;
            states[current].sels = sels.clone();
            states[current].child = Some(node);
            states.push(HistoryState {
                edits: h
                    .open
                    .as_ref()
                    .filter(|(cp, _)| !cp.ambiguous)
                    .and_then(|(_, v)| buf.journal().edits_since(*v).ok())
                    .map(|edits| edits.cloned().collect()),
                root: buf.text_root(),
                sels,
                parent: Some(current),
                child: None,
                seq: h.next_seq,
                at: Some(Instant::now()),
            });
            current = node;
        }
        (states, current)
    }

    /// Replaces buffer `id`'s undo tree with `states` — in the order
    /// made, parents before children — the text at `current`: a
    /// restored draft's history. The buffer's text is left as it is;
    /// the caller has put it at `current`'s already. Nothing is
    /// installed from an empty or ill-formed list (a parent past its
    /// child, `current` out of range).
    pub fn set_history_states(&mut self, id: BufferId, states: Vec<HistoryState>, current: usize) {
        if states.is_empty()
            || current >= states.len()
            || states.iter().enumerate().any(|(i, s)| {
                s.parent.is_some_and(|p| p >= i) || s.child.is_some_and(|c| c >= states.len())
            })
        {
            return;
        }
        let next_seq = states.iter().map(|s| s.seq + 1).max().unwrap_or(1);
        let h = self.history.entry(id).or_default();
        h.open = None;
        h.nodes = states
            .into_iter()
            .map(|s| Node {
                edits: s.edits,
                root: s.root,
                sels: s.sels,
                parent: s.parent,
                child: s.child,
                seq: s.seq,
                at: s.at,
            })
            .collect();
        h.current = current;
        h.next_seq = next_seq;
        h.prune();
    }

    /// Forgets buffer `id`'s undo tree: the text as it is becomes the
    /// root, with nothing to go back to. What a discard does after
    /// reverting the text, so the history does not outlive the changes
    /// it was of.
    pub fn clear_history(&mut self, id: BufferId) {
        self.history.remove(&id);
    }

    // ------------------------------------------------------------ dispatch

    // A pane can resume Insert with a key or a text commit. Reopen
    // its undo group without leaving or re-entering the mode.
    fn focus_input(&mut self, view: ViewId) {
        if self.input_view == Some(view) || self.prompt_view().is_some() {
            return;
        }
        if let Some(old) = self.input_view
            && self.views.contains_key(old)
        {
            self.abandon_input(old);
        }
        self.input_view = Some(view);
        if self.mode(view) == Mode::Insert {
            self.open_checkpoint(view);
            if !self.is_field(view) {
                // Dot needs an Insert step for the resumed text, even
                // though the pane itself never left Insert.
                self.restart_change(view);
                self.repeat.current.push(Step::Command {
                    name: "insert".into(),
                    args: Vec::new(),
                    count: None,
                    arg_char: None,
                });
            }
        }
    }

    /// A key on `view`: true when a binding or the prompt took it,
    /// false when nothing was bound. While the prompt is open it has
    /// the keyboard: a key sent to any other view goes to the prompt's
    /// field — the shell sends keys to the pane it focuses, and the
    /// prompt is not a pane.
    pub fn key(&mut self, view: ViewId, stroke: KeyStroke) -> bool {
        self.focus_input(view);
        let view = match self.prompt_view() {
            Some(p) if !self.is_field(view) => p,
            _ => view,
        };
        let taken = self.key_on(view, stroke);
        self.after_prompt_key(view);
        taken
    }

    /// A pending character takes precedence over any advertised binding.
    pub fn awaiting_char(&self) -> bool {
        self.awaiting_char.is_some()
    }

    /// True while the next key is a command's character argument read
    /// as what the layout typed (`r`, `f`, `t`, [`CharArg::Typed`]):
    /// text, which the platform's input method may compose, not a key.
    pub fn awaiting_typed_char(&self) -> bool {
        self.awaiting_char.as_ref().is_some_and(|(binding, _)| {
            let name = self.commands.resolve(&binding.command, &binding.args).name;
            self.commands
                .spec(&name)
                .is_none_or(|s| s.char_arg == CharArg::Typed)
        })
    }

    /// Makes the next key the character argument of `command` — how a
    /// command that needs one more character than its binding gave it
    /// (`gsr`'s second pair, `gsa`'s pair after its motion) asks.
    pub(crate) fn await_char(&mut self, command: &str) {
        self.awaiting_char = Some((
            Binding {
                command: command.to_string(),
                args: Vec::new(),
                when: Vec::new(),
                scope: None,
            },
            None,
        ));
    }

    fn key_on(&mut self, view: ViewId, stroke: KeyStroke) -> bool {
        self.sync_settings();
        let prefix = self.insert_prefix.take();
        let continuing = prefix == Some(view) && self.mode(view) == Mode::Insert;
        if !continuing && (prefix.is_some() || self.mode(view) == Mode::Insert) {
            self.pending.clear();
        }
        if !self.views.contains_key(view) {
            return false;
        }
        if let Some((binding, count)) = self.awaiting_char.take() {
            if stroke.code == "escape" {
                self.drop_pending(view);
                self.surround = Default::default();
                return true;
            }
            // `<CR>` where `align` waits for its character asks for a
            // pattern instead: a step of the change, so `.` asks again
            // with the same line; the `*` or count typed before it
            // goes along.
            if stroke.code == "enter" && binding.command == "align on" {
                self.step_begin(view);
                self.run(view, "align ask", &binding.args, None);
                self.step_end(
                    view,
                    Step::Command {
                        name: "align ask".into(),
                        args: binding.args,
                        count: None,
                        arg_char: None,
                    },
                );
                return true;
            }
            // `<CR>` and `<Tab>` for `r` are a line break and a tab
            // (`r<CR>` splits the line); no other waiting command has a
            // use for them.
            let resolved = self.commands.resolve(&binding.command, &binding.args).name;
            let replace = resolved == "replace char";
            let named = match stroke.code.as_str() {
                "enter" if replace => Some('\n'),
                "tab" if replace => Some('\t'),
                _ => None,
            };
            let typed = stroke.text.as_deref().and_then(|t| t.chars().next());
            let key = {
                let mut it = stroke.code.chars();
                match (it.next(), it.next()) {
                    (Some(c), None) => Some(c),
                    _ => None,
                }
            };
            // The key's code or the layout's character, as the command
            // reads it (`CharArg`); each the other's fallback.
            let by_key = self
                .commands
                .spec(&resolved)
                .is_some_and(|s| s.char_arg == CharArg::Key);
            let c = if by_key {
                key.or(typed)
            } else {
                typed.or(named).or(key)
            };
            let Some(c) = c else {
                return true;
            };
            // `*` or a count where `align` waits for its character:
            // every occurrence, the Nth — easy-align's `ga*=`, `ga2=` —
            // kept as the command's argument while the character is
            // still to come. A literal `*` or digit goes through the
            // pattern prompt (`<CR>\*<CR>`).
            if binding.command == "align on" && (c == '*' || c.is_ascii_digit()) {
                let mut binding = binding;
                let mut which = binding.args.pop().unwrap_or_default();
                if c == '*' || which == "*" {
                    which = c.to_string();
                } else {
                    which.push(c);
                }
                binding.args = vec![which];
                self.awaiting_char = Some((binding, count));
                return true;
            }
            self.step_begin(view);
            self.run_with(view, &binding.command, &binding.args, count, Some(c), None);
            self.step_end(
                view,
                Step::Command {
                    name: binding.command,
                    args: binding.args,
                    count,
                    arg_char: Some(c),
                },
            );
            return true;
        }

        match self.mode(view) {
            Mode::Insert => {
                if continuing && stroke.code == "escape" {
                    self.pending.clear();
                    return true;
                }
                let scopes = self.key_scopes(view);
                self.pending.push(stroke.notation());
                let active = |bs: &[Binding]| self.pick_binding(view, bs).is_ok();
                let lookup =
                    self.keymap
                        .lookup_active_in(&scopes, Mode::Insert, &self.pending, &active);
                // Only a nonprinting key starts a sequence. Once it has
                // started, even a printable key belongs to the sequence.
                let types = stroke.text.is_some() && !stroke.ctrl && !stroke.sup;
                // An inactive exact map cannot hide a longer command
                // that owns its chord but needs to explain why it refuses.
                if (continuing || !types)
                    && (matches!(lookup, Lookup::Prefix)
                        || !matches!(&lookup, Lookup::Exact(bs) if active(bs))
                            && self.command_prefix(view, &scopes, Mode::Insert, &self.pending))
                {
                    self.insert_prefix = Some(view);
                    return true;
                }
                self.pending.clear();
                if let Lookup::Exact(bs) = lookup {
                    let plain = !continuing && types && !stroke.alt;
                    // A key that types, whose every binding is gated off
                    // here, types: `:` bound for one field is a colon
                    // in every other, `(` for a plugin's buffers is a
                    // paren in the prompt.
                    // A chord whose every binding is gated off here is
                    // unbound here: nothing said.
                    let unbound = plain || self.gated_off(view, &bs);
                    if !(unbound && self.pick_binding(view, &bs).is_err())
                        && (self.run_bindings(view, &bs, None, stroke.text.as_deref()) || !plain)
                    {
                        return true;
                    }
                }
                if continuing {
                    return true;
                }
                // A chord types nothing — but a Mac's Option that
                // composes, whose press carries what it typed beside the
                // chord (kui F195): ⌥- an en dash, ⌥⇧- an em dash, once
                // no binding took the chord above.
                if let Some(t) = &stroke.text
                    && !stroke.ctrl
                    && !stroke.sup
                {
                    let t = t.clone();
                    self.step_begin(view);
                    self.insert_text(view, &t);
                    self.step_end(view, Step::Text(t));
                    return true;
                }
                return false;
            }
            Mode::Normal | Mode::Visual | Mode::OperatorPending | Mode::Pane => {}
        }

        // A count: digits before a command (`0` alone is a motion). A
        // digit under any chord is a binding's, not a count's — ⌘2 is
        // the second column (2026-09-22), as `<C-2>` was already — and
        // so is a first digit a binding that can run here takes, since a
        // plugin binds one only where it means something else: the
        // launcher's `1` is the first pin (roadmap step 29).
        let digit_bound = || {
            let mode = if self.pending_op.is_some() {
                Mode::OperatorPending
            } else {
                self.mode(view)
            };
            match self.lookup_keys(view, mode, std::slice::from_ref(&stroke.notation())) {
                Lookup::Exact(bs) => self.pick_binding(view, &bs).is_ok(),
                _ => false,
            }
        };
        if stroke.code.len() == 1
            && stroke.code.as_bytes()[0].is_ascii_digit()
            && self.pending.is_empty()
            && !stroke.ctrl
            && !stroke.alt
            && !stroke.sup
            && (self.count.is_some() || stroke.code != "0")
            && (self.count.is_some() || !digit_bound())
        {
            let d = (stroke.code.as_bytes()[0] - b'0') as usize;
            self.count = Some(
                self.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d)
                    .min(1_000_000),
            );
            return true;
        }

        self.pending.push(stroke.notation());
        let lookup_mode = if self.pending_op.is_some() {
            Mode::OperatorPending
        } else {
            self.mode(view)
        };
        // Visual and operator-pending sequences fall through to normal
        // mode's; a pane's only for what every pane shares with it.
        let falls_through = match lookup_mode {
            Mode::Normal => false,
            Mode::Pane => self.keymap.shared_from_pane(&self.pending),
            _ => true,
        };
        // The view's places are asked before the global map, in the
        // key's mode and in the one it falls through to alike.
        let scopes = self.key_scopes(view);
        // After active fallthrough, a disabled command still owns its
        // chord. A binding whose own condition fails does not.
        let command_prefix = |mode| self.command_prefix(view, &scopes, mode, &self.pending);
        let lookup = match self.lookup_scoped(view, &scopes, lookup_mode, &self.pending) {
            Lookup::None if falls_through => {
                self.lookup_scoped(view, &scopes, Mode::Normal, &self.pending)
            }
            l => l,
        };
        match lookup {
            Lookup::Prefix => true,
            Lookup::None if command_prefix(lookup_mode) => true,
            Lookup::None => {
                self.pending.clear();
                self.drop_pending(view);
                false
            }
            Lookup::Exact(mut bs) => {
                // A binding that cannot run here does not shadow the
                // longer ones beneath it: the sequence stays open for
                // them (`,` keeps the primary selection off a listing,
                // and in one is the sort prefix, `,s`). Where the
                // sequence falls through, normal mode's longer ones
                // count too: the launcher's bare `g`, gated off outside
                // it, had hidden `gg` from visual mode.
                let mut picked = self.pick_binding(view, &bs).cloned();
                if picked.is_err() {
                    // Resolve Normal once. A runnable exact mapping shadows
                    // its descendants even when reached by fallthrough.
                    let under = if falls_through {
                        match self.lookup_scoped(view, &scopes, Mode::Normal, &self.pending) {
                            Lookup::Prefix => return true,
                            Lookup::Exact(u) => {
                                let result = self.pick_binding(view, &u).cloned();
                                if result.is_err() && command_prefix(Mode::Normal) {
                                    return true;
                                }
                                Some((u, result))
                            }
                            Lookup::None => None,
                        }
                    } else {
                        None
                    };
                    let gated = self.gated_off(view, &bs);
                    // Keep a disabled chord for its refusal message only if
                    // a live inherited key hasn't already claimed the stroke.
                    if !(gated && matches!(under, Some((_, Ok(_))))) && command_prefix(lookup_mode)
                    {
                        return true;
                    }
                    if gated {
                        let Some((u, result)) = under.filter(|(u, _)| !self.gated_off(view, u))
                        else {
                            self.pending.clear();
                            self.drop_pending(view);
                            return false;
                        };
                        bs = u;
                        picked = result;
                    }
                }
                self.pending.clear();
                let b = match picked {
                    Ok(b) => b,
                    Err(reason) => {
                        self.drop_pending(view);
                        self.message = reason;
                        return true;
                    }
                };
                let name = self.commands.resolve(&b.command, &b.args).name;
                // A count before `"` is the command's after it: `3"_dd`
                // is `"_3dd`, and `2"_3x` is `"_6x`.
                let before = self
                    .register_count
                    .take()
                    .filter(|_| self.pending_register.is_some());
                let count = match name.as_str() {
                    "register" => {
                        self.register_count = times(before, self.count.take());
                        None
                    }
                    _ => times(before, self.count.take()),
                };
                if self.commands.spec(&name).is_some_and(|c| c.takes_char) {
                    self.awaiting_char = Some((b, count));
                    return true;
                }
                // The picked one and, when it passes, the ones under it.
                let at = bs.iter().position(|x| *x == b).unwrap_or(0);
                self.run_bindings(view, &bs[at..], count, stroke.text.as_deref());
                true
            }
        }
    }

    /// A sequence given up on: its count, operator and register go,
    /// and in normal mode the steps recorded for them with them, so the
    /// next change is not `.`'s with a register it never named.
    fn drop_pending(&mut self, view: ViewId) {
        self.missed_visual_object = None;
        let named = self.pending_op.take().is_some() | self.pending_register.take().is_some();
        self.count = None;
        self.register_count = None;
        if named && self.mode(view) == Mode::Normal {
            self.repeat.current.clear();
        }
    }

    /// A committed character can finish a pending command just as a key
    /// would. Otherwise insert the commit at every selection in insert mode.
    pub fn text(&mut self, view: ViewId, text: &str) {
        self.focus_input(view);
        if self.insert_prefix.take().is_some() {
            self.pending.clear();
        }
        if self.awaiting_typed_char() && !text.is_empty() {
            let mut stroke = KeyStroke::plain("");
            stroke.text = Some(text.to_owned());
            self.key(view, stroke);
            return;
        }
        let view = match self.prompt_view() {
            Some(p) if !self.is_field(view) => p,
            _ => view,
        };
        if self.mode(view) == Mode::Insert {
            self.step_begin(view);
            self.insert_text(view, text);
            self.step_end(view, Step::Text(text.to_string()));
        }
        self.after_prompt_key(view);
    }

    /// Text the user asked copied that no range of a buffer held — a
    /// path (`path copy`, `kawoosh.copy`): the register's newest, as a
    /// yank's, and on the system clipboard. `from` is the buffer it was
    /// asked from, for the memory pane.
    pub fn copy_text(&mut self, text: String, from: &str) {
        if text.is_empty() {
            return;
        }
        self.remember_copy(text.clone(), from);
        self.effects.push(Effect::SetClipboard(text));
    }

    /// Text copied made the register's newest, as a yank's, without
    /// the clipboard: what `copy_text` remembers, and the paths of
    /// files the shell put on the clipboard as files.
    pub fn remember_copy(&mut self, text: String, from: &str) {
        self.memory.remember(Moment {
            text: text.clone(),
            linewise: false,
            took: Took::Yank,
            origin: None,
            from: from.to_string(),
            at: Instant::now(),
            secret: false,
        });
    }

    /// The view's file in the form `path copy` names: `relative` to the
    /// working directory (vim's `%:.` — absolute when outside it),
    /// `absolute`, its directory the same two ways (`dir`, `dir
    /// absolute`; the working directory itself is `.`), its `name`, or
    /// its `stem` (the name without its last extension).
    pub fn path_form(&self, view: ViewId, form: &str) -> Result<String, String> {
        let path = self.percent_path(view)?;
        path_form(&self.cwd, &path, form)
    }

    /// A text on the system clipboard that did not come from here —
    /// copied in another program, or from a terminal's selection — made
    /// the register's newest, so `p` puts it; false when it is already
    /// the newest (what `y` put there).
    pub fn adopt_clipboard(&mut self, text: &str) -> bool {
        if text.is_empty() || self.memory.head().is_some_and(|m| m.text == text) {
            return false;
        }
        self.memory.remember(Moment {
            text: text.to_string(),
            linewise: text.ends_with('\n'),
            took: Took::Seen,
            origin: None,
            from: "clipboard".into(),
            at: Instant::now(),
            secret: false,
        });
        true
    }

    /// The clipboard's answer to `paste clipboard`: typed in insert
    /// mode, put after the caret otherwise.
    pub fn paste_text(&mut self, view: ViewId, text: &str) {
        self.paste_text_marked(view, text, false);
    }

    /// `paste_text` of a text the pasteboard marked a secret (a
    /// password manager's copy): put as a secret, never written, and
    /// forgotten on the timer (docs/design/secrets.md).
    pub fn paste_text_marked(&mut self, view: ViewId, text: &str, secret: bool) {
        if text.is_empty() {
            return;
        }
        self.focus_input(view);
        let view = match self.prompt_view() {
            Some(p) if !self.is_field(view) => p,
            _ => view,
        };
        if secret {
            self.repeat.private_step();
            if self.is_field(view) {
                self.conceal_field(self.views[view].buffer);
            }
        }
        match self.mode(view) {
            // A concealed paste is a text commit, but must never become
            // a plaintext macro or dot step, even in an ordinary buffer.
            Mode::Insert if secret => {
                if self.insert_prefix.take().is_some() {
                    self.pending.clear();
                }
                self.step_begin(view);
                if !self.is_field(view) {
                    self.views[view].private_insert = true;
                }
                self.insert_text(view, text);
                self.after_prompt_key(view);
            }
            Mode::Insert => self.text(view, text),
            _ => {
                // Put into a private buffer, it is a secret from the
                // start: never written, forgotten on the timer.
                let secret = secret || self.buffers[self.views[view].buffer].private;
                self.memory.remember(Moment {
                    text: text.to_string(),
                    linewise: text.ends_with('\n'),
                    took: Took::Clipboard,
                    origin: None,
                    from: "clipboard".into(),
                    at: Instant::now(),
                    secret,
                });
                let command = if self.mode(view) == Mode::Visual && self.views[view].visual_linewise
                {
                    "paste over keep"
                } else {
                    "paste after"
                };
                self.run_step(view, command, &[], None);
            }
        }
    }

    /// The view as it was when the search prompt opened, if it is still
    /// there.
    fn restore_origin(&mut self, origin: &SearchOrigin) {
        let Some(v) = self.views.get_mut(origin.view) else {
            return;
        };
        let buf = &self.buffers[v.buffer];
        v.sels = origin.sels.clone();
        v.sels.snap_to(buf);
        v.top = origin.top;
        v.left = origin.left;
        v.visual_linewise = origin.linewise;
    }

    /// A `select` prompt as it reads now, previewed: the selections back
    /// as they were when it opened, and then what `<CR>` will make of
    /// them — unless the pattern does not compile yet or makes no
    /// selection, which leaves them as they were and says nothing.
    fn preview_select(&mut self) {
        let Some(p) = self.prompt.as_ref() else {
            return;
        };
        let (Some(origin), Prompt::Select { how }, field) = (p.origin.clone(), p.kind, p.field)
        else {
            return;
        };
        if !self.views.contains_key(origin.view) {
            return;
        }
        self.restore_origin(&origin);
        let line = self.field_text(field).unwrap_or_default();
        if line.is_empty() {
            return;
        }
        let said = std::mem::take(&mut self.message);
        commands::select_by(self, origin.view, how, &line, self.buffer_of(field).private);
        self.message = said;
    }

    /// A valid preview paints even when the committed search is hidden.
    pub fn visible_search(&self) -> Option<&search::Search> {
        self.prompt
            .as_ref()
            .and_then(|p| p.search_preview.as_ref())
            .map(|p| &p.search)
            .or_else(|| self.search.as_ref().filter(|_| self.search_hl))
    }

    pub fn search_preview_status(&self) -> Option<&str> {
        let preview = self.prompt.as_ref()?.search_preview.as_ref()?;
        preview.status.as_deref()
    }

    /// Try the same motion as Enter from every original selection.
    /// Incomplete patterns, misses and exhausted scans leave them where
    /// the prompt opened. Match counts and history wait for Enter.
    fn preview_search(&mut self) {
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        let (Some(origin), Prompt::Search { backwards }, field) =
            (p.origin.clone(), p.kind, p.field)
        else {
            return;
        };
        let view = origin.view;
        p.search_preview = None;
        if !self.views.contains_key(view) {
            return;
        }
        self.restore_origin(&origin);
        let line = self.field_text(field).unwrap_or_default();
        let compiled = if line.is_empty() {
            None
        } else if origin.search.as_ref().is_some_and(|s| s.is(&line, true)) {
            origin.search
        } else {
            search::Search::new(&line, true).ok()
        };
        let Some(mut compiled) = compiled else {
            return;
        };
        compiled.secret |= self.buffer_of(field).private || self.buffer_of(view).private;
        use commands::SearchOutcome;
        let outcome = commands::search_heads(
            self,
            view,
            &compiled,
            !backwards,
            commands::SearchMove::Preview,
        );
        let status = match outcome {
            SearchOutcome::Incomplete => Some("Preview incomplete · Enter searches farther".into()),
            SearchOutcome::NotFound => Some("No match".into()),
            SearchOutcome::Found if self.mode(view) == Mode::Visual => {
                // Normalized selections are in document order. Count each
                // line once, including the line under the far endpoint.
                let buf = self.buffer_of(view);
                let mut next = 0;
                let mut total = 0;
                for s in self.views[view].sels.iter() {
                    let start = buf.line_of(s.start()).max(next);
                    next = buf.line_of(s.end()) + 1;
                    total += next - start;
                }
                let unit = if total == 1 { "line" } else { "lines" };
                Some(format!("{total} {unit} selected"))
            }
            SearchOutcome::Found => None,
        };
        self.prompt.as_mut().unwrap().search_preview = Some(SearchPreview {
            search: compiled,
            status,
        });
    }

    /// Selects the tab's Find pattern, highlights and prompt history.
    /// Stable IDs keep these attached through tab reordering; closed
    /// tabs are forgotten. The shell's active tab applies in the dock too.
    pub fn sync_search_tab(&mut self, tab: u64, alive: &[u64]) {
        if self.search_tab != Some(tab) {
            if let Some(previous) = self.search_tab {
                if matches!(self.prompt_kind(), Some(Prompt::Search { .. })) {
                    self.cancel_prompt();
                }
                self.tab_searches.insert(
                    previous,
                    (
                        self.search.take(),
                        self.search_hl,
                        std::mem::take(&mut self.search_history),
                    ),
                );
                let (search, highlight, history) =
                    self.tab_searches
                        .remove(&tab)
                        .unwrap_or((None, true, Vec::new()));
                self.search = search;
                self.search_hl = highlight;
                self.search_history = history;
            }
            self.search_tab = Some(tab);
        }
        self.tab_searches.retain(|id, _| alive.contains(id));
    }

    /// Makes `pattern` the search `n` and `N` walk and the view paints,
    /// either case matching when `ignore_case` — the prompt's; `*` and
    /// `:s` match the case they are given. A bad one is refused with the
    /// message to show and the old stands. The same search again keeps
    /// its count.
    pub fn set_search(&mut self, pattern: &str, ignore_case: bool) -> Result<(), String> {
        if self
            .search
            .as_ref()
            .is_some_and(|s| s.is(pattern, ignore_case))
        {
            self.search_hl = true;
            return Ok(());
        }
        self.search = Some(search::Search::new(pattern, ignore_case)?);
        self.search_hl = true;
        Ok(())
    }

    /// A search the shell finished on a thread (`Effect::SearchContinue`)
    /// lands: the primary selection of `view` moves to `hit`, or the
    /// message says there was none — if the search is still this one
    /// (the pattern, the text at `version`) and the selection still
    /// where the walk left (`head`); otherwise nothing, since something
    /// newer has happened. Says whether it landed.
    #[allow(clippy::too_many_arguments)]
    pub fn search_landed(
        &mut self,
        buffer: BufferId,
        version: Version,
        pattern: &str,
        ignore_case: bool,
        view: ViewId,
        head: usize,
        hit: Option<(std::ops::Range<usize>, bool)>,
    ) -> bool {
        if self
            .prompt
            .as_ref()
            .is_some_and(|p| p.from == view && p.origin.is_some())
        {
            return false;
        }
        let current = self
            .search
            .as_ref()
            .is_some_and(|s| s.is(pattern, ignore_case))
            && self
                .buffers
                .get(buffer)
                .is_some_and(|b| b.version() == version)
            && self
                .views
                .get(view)
                .is_some_and(|v| v.buffer == buffer && v.sels.primary().head == head);
        if !current {
            return false;
        }
        match hit {
            Some((r, wrapped)) => {
                let ext = self.mode(view) == Mode::Visual;
                let primary = self.views[view].sels.primary();
                self.views[view].sels.map(|s| {
                    if s == primary {
                        s.with_head(
                            if ext {
                                self.buffers[buffer].floor_char(r.start)
                            } else {
                                r.start
                            },
                            ext,
                        )
                    } else {
                        s
                    }
                });
                self.message = commands::search_message(self, buffer, wrapped);
            }
            None => {
                // A secret pattern (`*` on a masked value) said as a
                // stand-in, as the frame's own "not found" says it.
                let shown = self.search.as_ref().map_or(pattern, |s| s.shown());
                self.message = format!("not found: {shown}");
                self.bell = true;
            }
        }
        true
    }

    /// Runs an ex-style line: `w path`, `q!`, `42`, `e file`, or any
    /// registered command by name with its arguments.
    pub fn execute(&mut self, view: ViewId, line: &str) {
        self.execute_line(view, line, None);
    }

    fn execute_line(&mut self, view: ViewId, line: &str, submission: Option<command::Submission>) {
        // A completed name may end in spaces. Preserve them through
        // dispatch so saving cannot overwrite a shorter neighbour.
        let line = line.trim_start().trim_start_matches(':');
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(n) = trimmed.parse::<usize>() {
            self.run(view, "goto line", &[], Some(n));
            return;
        }
        // `[range]s/pat/rep/[flags]`: the one ex line whose parts are not
        // split on whitespace, taken apart here and run as `substitute`
        // with them as its arguments.
        if let Some(args) = commands::parse_substitute(trimmed) {
            let inv = self.commands.resolve("substitute", &args);
            self.invoke(view, inv, None, None, None, submission);
            return;
        }
        // `'<,'>` before any other command: the selections, which every
        // command acts on already (what `:` from visual mode puts).
        // The range alone is nothing to run.
        // A shell line after it is vim's filter of the lines, which is
        // not built: refused rather than run as a `:!` with no input.
        let line = match line.strip_prefix("'<,'>") {
            Some(rest) if rest.trim().is_empty() => return,
            Some(rest) if rest.trim_start().starts_with('!') => {
                self.message = "'<,'>! (lines through a command) is not built".into();
                return;
            }
            Some(rest) => rest.trim_start(),
            None => line,
        };
        // `:!CMD`: the rest a shell line, whole, as vim's.
        if let Some(cmd) = line.strip_prefix('!') {
            let inv = self.commands.resolve("shell", &[cmd.trim().to_string()]);
            self.invoke(view, inv, None, None, None, submission);
            return;
        }
        // The name ends at whitespace or at a marker: `q!`, `e!foo`
        // and `e! foo` alike name `e` with `!`; `history clear!` carries
        // its marker on the subcommand's word, resolved with it.
        let split = line
            .find(|c: char| c.is_whitespace() || c == '!' || c == '?')
            .unwrap_or(line.len());
        let (name, rest) = line.split_at(split);
        let (name, rest) = match rest.chars().next() {
            Some(m @ ('!' | '?')) if !name.is_empty() => (format!("{name}{m}"), &rest[1..]),
            _ => (name.to_string(), rest),
        };
        let words: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
        let mut inv = self.commands.resolve(&name, &words);
        let installer = matches!(
            inv.name.as_str(),
            "format install"
                | "format update"
                | "lsp install"
                | "lsp update"
                | "grammar install"
                | "grammar update"
                | "grammar build"
                | "grammar remove"
        );
        if !inv.args.is_empty()
            && (installer
                || self.command_args(&inv.name).is_some_and(Args::single_name)
                || matches!(inv.name.as_str(), "compile" | "compile here"))
        {
            // Skip the subcommands, then take the name from the original
            // line so even consecutive spaces survive.
            let mut value = rest.trim_start();
            for word in &words[..words.len() - inv.args.len()] {
                value = value[word.len()..].trim_start();
            }
            if installer {
                value = value.trim_end();
            }
            inv.args = vec![value.to_string()];
        }
        self.invoke(view, inv, None, None, None, submission);
    }

    // ------------------------------------------------------------ editing primitives

    /// Insert mode's typing over a snippet's field (completion.md
    /// Decision 7): while the view's selections are the ones the field
    /// made ([`View::fill`]), each with text in it is erased, its caret
    /// where the text was, as a key that types, a line break, a paste
    /// or a delete does before (or in place of) what it does. Only
    /// those: a selection an undo put back, or a drag's, is no field.
    /// False when nothing was erased.
    pub fn erase_selected(&mut self, view: ViewId) -> bool {
        let Some(v) = self.views.get_mut(view) else {
            return false;
        };
        let fill = v.fill.take();
        if v.mode != Mode::Insert
            || fill.as_ref() != Some(&v.sels)
            || v.sels.iter().all(Selection::is_empty)
        {
            return false;
        }
        let v = &self.views[view];
        let edits = v
            .sels
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| (i, s.range(), String::new()))
            .collect();
        // Adjacent mirrors collapse to one visible caret on erasure.
        // Carry the distinct insertion sites through that edit.
        self.begin_typing_sites(view);
        self.edit_typing(view, edits, |start, _| Selection::point(start));
        true
    }

    pub fn insert_text(&mut self, view: ViewId, text: &str) {
        if text.is_empty() {
            return;
        }
        self.erase_selected(view);
        self.begin_typing_sites(view);
        let mut text = text.to_string();
        if self.is_line_field(view) {
            text = text.replace('\n', " ");
        }
        // A tab is `<Tab>`'s: each caret's own run to the next stop,
        // from where the carets before it on its line leave it.
        let id = self.views[view].buffer;
        let (buf, ts) = (&self.buffers[id], self.tabstop_in(id));
        let mut cols = motions::EditCols::default();
        let edits = self
            .typing_sites(view)
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let text = if text == "\t" {
                    let col = cols.at(buf, s.head, ts);
                    let tab = self.tab_from(id, col);
                    cols.put(buf, s.head..s.head, col, &tab, ts);
                    tab
                } else {
                    text.clone()
                };
                (i, s.head..s.head, text)
            })
            .collect();
        self.edit_typing(view, edits, |start, len| Selection::point(start + len));
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }
}

/// Two counts as one, vim's way: multiplied, either alone when the
/// other was not typed.
fn times(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_mul(b).min(1_000_000)),
        (a, b) => a.or(b),
    }
}

/// Whether a shell line goes on from `before` with its program: at the
/// start, or after `|`, `;`, `&&`, `||`, `(`.
fn at_program(before: &str) -> bool {
    let b = before.trim_end();
    b.is_empty() || b.ends_with(['|', ';', '&', '('])
}

#[cfg(test)]
mod tests {
    use super::{Editor, path_form};
    use std::path::{Path, PathBuf};

    /// `%` as a command's program, written from its own directory, is
    /// the file beside (`./tool`), not a name looked for on the PATH;
    /// as an argument, or under a directory, as it is.
    #[test]
    fn percent_as_the_program_is_the_file_beside() {
        let file = Path::new("/p/bin/tool");
        let e = |line: &str, base: &str| {
            Editor::expand_percent_from(Some(file), line, Some(Path::new(base))).unwrap()
        };
        assert_eq!(e("%", "/p/bin"), "'./tool'");
        assert_eq!(e("% --help", "/p/bin"), "'./tool' --help");
        assert_eq!(e("make && %", "/p/bin"), "make && './tool'");
        assert_eq!(e("echo % | %", "/p/bin"), "echo 'tool' | './tool'");
        assert_eq!(e("%", "/p"), "'bin/tool'");
        assert_eq!(e("%:h", "/p/bin"), "'.'");
        assert_eq!(
            Editor::expand_percent_from(Some(file), "%", None).unwrap(),
            "'/p/bin/tool'"
        );
    }

    #[test]
    fn path_forms_are_vims() {
        // A local path as the platform spells it: `/p/k` is not absolute
        // on Windows, `C:\p\k` is. A host's (`box:/x`) is the same on both.
        let native = |s: &str| {
            if !cfg!(windows) || s.contains(':') {
                return s.to_string();
            }
            let s = s.replace('/', "\\");
            match s.starts_with('\\') {
                true => format!("C:{s}"),
                false => s,
            }
        };
        let cwd = PathBuf::from(native("/p/k"));
        let f = |p: &str, form: &str| path_form(&cwd, Path::new(&native(p)), form).unwrap();
        assert_eq!(f("/p/k/src/main.rs", "relative"), native("src/main.rs"));
        assert_eq!(f("src/main.rs", "absolute"), native("/p/k/src/main.rs"));
        assert_eq!(f("/p/k/src/main.rs", "dir"), "src");
        assert_eq!(f("/p/k/a.rs", "dir"), ".");
        assert_eq!(f("/p/k/src/main.rs", "dir absolute"), native("/p/k/src"));
        assert_eq!(f("/p/k/src/main.rs", "name"), "main.rs");
        assert_eq!(f("/p/k/src/lib.test.rs", "stem"), "lib.test");
        // Outside the working directory, relative is the path whole.
        assert_eq!(f("/etc/hosts", "relative"), native("/etc/hosts"));
        assert_eq!(f("/etc/hosts", "dir"), native("/etc"));
        assert!(path_form(&cwd, Path::new("/a"), "nope").is_err());
        // On a host: its root is its own, and it is never under a local
        // working directory.
        assert_eq!(f("box:/x.rs", "dir"), "box:/");
        assert_eq!(f("box:/x.rs", "name"), "x.rs");
        assert_eq!(f("box:/src/x.rs", "relative"), "box:/src/x.rs");
        let remote = Path::new("box:/home/me");
        assert_eq!(
            path_form(remote, Path::new("box:/home/me/src/x.rs"), "relative").unwrap(),
            "src/x.rs"
        );
        // Joined and cut on the host's `/` on every platform.
        let g = |p: &str, form: &str| path_form(remote, Path::new(p), form).unwrap();
        assert_eq!(g("src/x.rs", "absolute"), "box:/home/me/src/x.rs");
        assert_eq!(g("src/x.rs", "dir absolute"), "box:/home/me/src");
        assert_eq!(g("box:/home/me/src/x.rs", "dir"), "src");
    }
}
