//! Completion (docs/design/completion.md, round 1: Decisions 1–6): when
//! it asks, how it shows, what it offers. The words are GLOSSARY.md's.
//!
//! **When** (`completion.trigger`, read through the pane's scope as
//! every setting is): `typing` asks as a word starts, on the server's
//! trigger characters and on a path's `/`; `endline_only` the same
//! where the caret has nothing after it on its line; `manual` only on
//! `lsp complete` (`<C-Space>`); `off` never, and draws nothing.
//!
//! **What**: a [`Session`] lives for one [`Anchor`] — the buffer, the
//! word's start, the version it began at — until the caret leaves the
//! word. Every source in `completion.sources` is asked and its
//! [`Answer`] kept beside the others, shared (`Rc<[Item]>`), never
//! copied: `lsp` (one request in flight, asked again as the word grows
//! while the server says its list is incomplete), `path` (the directory
//! before the caret, listed on the io thread), `buffer_words` and
//! `buffer_symbols` (an index per open buffer at its version, built off
//! the frame — an io job, the syntax thread's outline — and read as it
//! stands, a stale one until the fresh one lands), `workspace_symbols`
//! (opt-in: asked from three typed characters, debounced). An answer
//! for an anchor that is gone is dropped as it lands.
//!
//! **Ranked** (Decision 5): the picker's matcher first (`fuzzy.rs`, a
//! word's start scoring more, the trailing letters not counted against
//! it), then the source's place in the list, nearness (the same buffer
//! by lines away, then the files attended lately, then the other open
//! buffers), frecency (accepted candidates per workspace, in the state
//! db, halving every week), the memory's signals (a recent text, a
//! search), the source's own order. A longer word rescans only the
//! survivors; the top `completion.max_items` are sorted, the rest
//! counted.
//!
//! **Shown** (Decision 2): worked out each frame from `completion.ghost`
//! and whether the caret is at its line's end and the selected
//! candidate continues the word — a ghost, a borrowed suffix, or
//! nothing. `completion.popup` is read and, with no popup built yet
//! (round 2), anything but `never` is `never`.
//!
//! **Keys** (Decision 3): the `completion` fact holds while one is on
//! show, and the maps local to it are the keymap's commands —
//! `completion accept` (`<Tab>` `<C-y>`), `completion next` / `prev`
//! (`<C-n>` `<C-p>`), `completion close` (`<C-e>`). `<CR>` and the
//! arrows are a newline and a move.

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use kawoosh_doc::{Buffer, BufferId, Version};
use kawoosh_editor::{KeyStroke, Mode, Setting, Spec, ViewId};
use kawoosh_lua::fuzzy::Single;
use kawoosh_systems::io::IoMsg;
use kawoosh_systems::lsp::{Cmd, CompletionItem, Symbol, completion_kind_name, symbol_kind_name};
use kawoosh_systems::ts::{OutlineAnswer, OutlineJob};
use kawoosh_systems::{Alarm, WakeHandle, words};

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};

/// The fact that holds while a completion is on show: its keys' place
/// (docs/design/local-maps.md).
pub const FACT: &str = "completion";
/// The fact that holds while the information panel is on show: its
/// scroll keys' place.
pub const DOCS_FACT: &str = "completion_docs";

/// How long the workspace's symbols wait for the typing to pause.
const WORKSPACE_DEBOUNCE: Duration = Duration::from_millis(150);
/// The typed characters before the workspace's symbols are asked.
const WORKSPACE_MIN: usize = 3;
/// How long a text yanked or pasted counts as recent.
const RECENT_TEXT: Duration = Duration::from_secs(10 * 60);
/// How many of the searches count.
const RECENT_SEARCHES: usize = 20;
/// How often the files attended lately are read again from the ring.
const ATTENDED_EVERY: Duration = Duration::from_secs(5);
/// How many of the ring's rows say what was attended lately, of the
/// workspace's, and how many are read to find them.
const ATTENDED_ROWS: usize = 40;
const RECENT_ROWS: usize = 400;
/// Frecency halves in a week.
const FRECENCY_HALF_LIFE: f64 = 7.0 * 86_400.0;
/// The outline asks' tokens count up from here, apart from every other
/// asker's.
const ASK_BASE: u64 = 0x00C0_0000_0000_0000;

/// `completion.trigger`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Typing,
    EndlineOnly,
    Manual,
    Off,
}

/// `completion.ghost`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhostAxis {
    Always,
    Endline,
    Never,
}

/// `completion.popup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupAxis {
    Always,
    Fallback,
    Never,
}

/// A source of candidates (`completion.sources`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Lsp,
    Path,
    Snippets,
    BufferSymbols,
    BufferWords,
    WorkspaceSymbols,
}

impl Source {
    pub const ALL: [Source; 6] = [
        Source::Lsp,
        Source::Path,
        Source::Snippets,
        Source::BufferSymbols,
        Source::BufferWords,
        Source::WorkspaceSymbols,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Source::Lsp => "lsp",
            Source::Path => "path",
            Source::Snippets => "snippets",
            Source::BufferSymbols => "buffer_symbols",
            Source::BufferWords => "buffer_words",
            Source::WorkspaceSymbols => "workspace_symbols",
        }
    }

    pub fn parse(s: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|x| x.name() == s)
    }

    /// Whether its candidates are offered for a word not begun: a
    /// server's after its trigger, a directory's entries after `/` —
    /// not every word of every buffer.
    fn offers_empty(self) -> bool {
        matches!(self, Source::Lsp | Source::Path)
    }
}

/// The completion settings as a pane reads them.
#[derive(Clone, Debug)]
pub struct Config {
    pub trigger: Trigger,
    pub ghost: GhostAxis,
    pub popup: PopupAxis,
    pub sources: Vec<Source>,
    pub fuzzy: bool,
    pub max_items: usize,
    pub min_length: usize,
}

impl Config {
    fn rank(&self, s: Source) -> Option<u8> {
        self.sources.iter().position(|x| *x == s).map(|i| i as u8)
    }
}

/// One thing a source offers for the word.
#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    /// What accepting puts in place of the word, when not the label.
    pub insert: Option<Rc<str>>,
    pub kind: &'static str,
    pub detail: Option<String>,
    /// Shared: a user's snippet's is its plain text, one for every
    /// candidate its prefixes make.
    pub documentation: Option<Rc<str>>,
    /// The lines it is on in its buffer, ascending (words, symbols):
    /// how near it is.
    pub lines: Box<[u32]>,
    /// How to ask its server for what it left out
    /// (`completionItem/resolve`), where it left the documentation out.
    pub resolve: Option<kawoosh_systems::lsp::Resolve>,
    /// What its server filled in once asked: kept on the item, so a
    /// candidate walked back to is not asked again (Decision 6).
    /// Only resolved server candidates need storage for these two strings.
    pub filled: RefCell<Option<Box<Filled>>>,
    /// A snippet's body, expanded where it is accepted (Decision 7);
    /// `insert` is its plain text.
    pub snippet: Option<Rc<str>>,
    /// Its lines put as they are, not indented as the line they go into
    /// (LSP's `insertTextMode` `asIs`).
    pub as_is: bool,
    /// How many bytes before the word it replaces too: a server's edit
    /// that starts before the word and puts something else there
    /// (TypeScript's `?.x` over a `.`). Matched by its label, never a
    /// ghost.
    pub reach: usize,
    /// Text after the request caret that must still match on acceptance.
    pub suffix: Option<Rc<str>>,
}

/// A candidate by its answer's items and its place in them: what its
/// server fills in kept on the one item, wherever it is listed.
pub(crate) type Listed = (Rc<[Item]>, u32);

/// A candidate's detail and documentation as `completionItem/resolve`
/// filled them in.
#[derive(Clone, Debug, Default)]
pub struct Filled {
    pub detail: Option<String>,
    pub documentation: Option<String>,
}

impl Item {
    /// Both the popup and picker must consume the same request suffix.
    fn edit_end(&self, buf: &Buffer, caret: usize) -> Option<usize> {
        let Some(suffix) = self.suffix.as_deref() else {
            return Some(caret);
        };
        buf.tree()
            .eq_bytes_at(caret, suffix.as_bytes())
            .then_some(caret + suffix.len())
    }

    /// The text it puts.
    pub fn text(&self) -> &str {
        self.insert.as_deref().unwrap_or(&self.label)
    }

    /// The popup and picker prefer the server's later answer, field by field.
    pub(crate) fn information(&self) -> Filled {
        let filled = self.filled.borrow();
        let resolved = filled.as_deref();
        Filled {
            detail: resolved
                .and_then(|f| f.detail.as_ref())
                .or(self.detail.as_ref())
                .cloned(),
            documentation: resolved
                .and_then(|f| f.documentation.as_deref())
                .or(self.documentation.as_deref())
                .map(str::to_owned),
        }
    }

    /// A function's candidate as `completion.callable = "name"` puts
    /// it: its name, no brackets, no fields — whatever the server's
    /// snippet or text had after it.
    fn callable_name(&mut self) {
        if !crate::signature::callable_kind(self.kind) {
            return;
        }
        let Some(name) = crate::signature::call_name(self.text()) else {
            return;
        };
        let name: Rc<str> = Rc::from(name);
        self.insert = (*name != *self.label).then_some(name);
        self.snippet = None;
        self.as_is = false;
    }

    /// Whether accepting it with `completion.callable = "args"` puts
    /// its brackets and asks for its parameters: a function's whose
    /// text has none and whose server sent no snippet with them.
    fn called(&self) -> bool {
        crate::signature::callable_kind(self.kind)
            && !self.text().contains('(')
            && self.snippet.as_ref().is_none_or(|b| !b.contains('('))
    }

    /// A server's candidate, its edit made the word's as every other
    /// source's text is (`lined_up`): `edit` is where the edit starts
    /// against the word's start, and the text between.
    fn of_lsp(mut it: CompletionItem, edit: Option<(std::cmp::Ordering, &str)>) -> Item {
        let reach = edit.map_or(0, |(at, word)| lined_up(&mut it, at, word));
        let insert = (it.insert != it.label).then(|| Rc::from(it.insert));
        let snippet = it.snippet.map(Rc::from);
        Item {
            label: it.label,
            insert,
            kind: it.kind.map(completion_kind_name).unwrap_or("text"),
            detail: it.detail,
            documentation: it.documentation.map(Rc::from),
            lines: Box::new([]),
            resolve: it.resolve,
            filled: RefCell::new(None),
            snippet,
            as_is: it.as_is,
            reach,
            suffix: None,
        }
    }
}

/// The byte `units` UTF-16 code units into `s`, if it is not past it.
fn utf16_byte(s: &str, units: usize) -> Option<usize> {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= units {
            return (n == units).then_some(i);
        }
        n += c.len_utf16();
    }
    (n == units).then_some(s.len())
}

/// A server's edit that does not start where the word does, made one
/// that does: one starting inside the word puts its head again; one
/// starting before it (at `?.` for `?.requestAdapter`, TypeScript's)
/// drops what it would put again there. What it puts there that is not
/// there already is its reach, returned: the bytes before the word it
/// replaces too.
fn lined_up(it: &mut CompletionItem, at: std::cmp::Ordering, word: &str) -> usize {
    use std::cmp::Ordering;
    match at {
        Ordering::Equal => 0,
        // `word` is the word's head, before the edit.
        Ordering::Greater => {
            it.insert.insert_str(0, word);
            if let Some(body) = &mut it.snippet {
                body.insert_str(0, &crate::signature::escape(word));
            }
            0
        }
        // `word` is what is between the edit's start and the word's.
        Ordering::Less => {
            let again = it.insert.starts_with(word)
                && it
                    .snippet
                    .as_ref()
                    .is_none_or(|b| b.starts_with(&crate::signature::escape(word)));
            if !again {
                return word.len();
            }
            it.insert.drain(..word.len());
            if let Some(body) = &mut it.snippet {
                body.drain(..crate::signature::escape(word).len());
            }
            0
        }
    }
}

/// One source's answer for a session, shared with whatever else holds
/// it (an index's words), and whose buffer it is about.
#[derive(Clone)]
pub struct Answer {
    pub source: Source,
    pub buffer: Option<BufferId>,
    pub items: Rc<[Item]>,
}

/// Where a completion is about (GLOSSARY.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub buffer: BufferId,
    pub start: usize,
    pub version: Version,
}

/// What may be in the word being completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordKind {
    /// An identifier: letters, digits, `_`.
    Ident,
    /// A path's last segment: anything but a separator or what ends a
    /// path in text.
    Path,
    /// A snippet's choice field (Decision 7): its text, whatever is in
    /// it on its line. `fresh` until it is typed in: every option
    /// offered, in its order, before any narrows them.
    Choice { fresh: bool },
}

impl WordKind {
    fn allows(self, c: char) -> bool {
        match self {
            WordKind::Ident => words::is_word_char(c),
            WordKind::Path => !ends_path(c) && c != '/',
            WordKind::Choice { .. } => c != '\n' && c != '\r',
        }
    }
}

/// What ends a path written in text, before it and after.
fn ends_path(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '=' | ',' | ';'
        )
}

/// The rank of one candidate, compared field by field: the match, the
/// source's place, nearness, frecency, the signals, the source's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    tier: Reverse<i32>,
    source: u8,
    near: u8,
    frecency: Reverse<u16>,
    signals: Reverse<u8>,
    order: u32,
    answer: u16,
}

#[derive(Clone, Copy, Debug)]
struct Ranked {
    key: Key,
    answer: u16,
    item: u32,
    /// Its text starts with the word and goes past it: a ghost can
    /// show it.
    continues: bool,
}

struct LspAsk {
    offset: usize,
    start: usize,
    snapshot: kawoosh_doc::Snapshot,
}

/// A source's ask in flight or answered, per session.
#[derive(Default)]
struct Asks {
    // A worker may be answering an earlier session in a different pane.
    words: bool,
    symbols: bool,
    /// The server asked at this offset and version, not answered yet.
    lsp: Option<LspAsk>,
    /// The server said its list was incomplete: a longer word asks
    /// again.
    lsp_incomplete: bool,
    /// The answer's place in `answers`, once there is one.
    lsp_at: Option<usize>,
    /// The workspace's symbols: when they are due, and once asked.
    workspace_due: Option<Instant>,
    workspace_asked: bool,
}

/// A completion for one anchor.
pub struct Session {
    pub serial: u64,
    pub anchor: Anchor,
    pub view: ViewId,
    word: WordKind,
    /// The directory a path completion lists.
    dir: Option<PathBuf>,
    pub typed: String,
    /// Asked for with `lsp complete`, not by typing.
    pub manual: bool,
    /// `completion close`: kept so typing on in the word does not ask
    /// again, showing nothing.
    pub closed: bool,
    /// The buffer's version and length, and the caret, after the last
    /// key followed: a version this does not know is an edit
    /// elsewhere, a caret moved with none a move off the word.
    seen: (Version, usize, usize),
    caret_line: u32,
    pub answers: Vec<Answer>,
    ranking: Vec<Ranked>,
    /// How many of `ranking`'s first are sorted.
    sorted: usize,
    selected: Option<usize>,
    /// The user moved the selection (`completion next` / `prev`): kept
    /// by identity through a re-rank, where the best is chosen afresh
    /// until then.
    chosen: bool,
    /// The popup is being walked: since `completion next` / `prev`, until
    /// the word is typed in again — the information panel is the
    /// candidate's documentation meanwhile, not a signature (Decision 10).
    pub walking: bool,
    asks: Asks,
    /// Counts every change to the ranking and the selection: what the
    /// popup's rows were built at.
    changes: u64,
    /// The popup's first row on show, the selection kept in view, and
    /// how many rows it shows (`completion.max_items` as last ranked).
    top: usize,
    window: usize,
    /// The popup came up for this word in a `fallback` look: it stays
    /// while the word is typed on and walked, rather than giving way to
    /// a ghost under the user's keys.
    popup_up: Cell<bool>,
    /// The popup's rows as last built, at `changes`: built for the rows on
    /// show alone, once a change (Decision 6).
    rows: RefCell<Option<(u64, Rc<Popup>)>>,
    /// The documentation: the selected candidate's, asked after
    /// `completion.docs` ms, kept on the item.
    pub docs: Docs,
    /// The resolves in flight, by token: the candidate each was asked
    /// for — its answer's items and its place in them — which its
    /// answer fills whatever is selected when it lands.
    resolving: HashMap<u64, (Rc<[Item]>, u32)>,
}

/// The information panel's state for a session (Decision 10's first
/// half): which candidate it is about, when it is due, what it shows.
#[derive(Default)]
pub struct Docs {
    /// The selection the timer runs for, by where it came from and what
    /// it puts: an answer landing in place of its source's earlier one
    /// is the same candidate still.
    pub about: Option<(Source, String)>,
    /// `completion docs` asked for the panel: each selection walked to
    /// shows its own at once, until asked away.
    pub pinned: bool,
    /// When the panel is due for it; none once shown or when
    /// `completion.docs` is `false`.
    pub due: Option<Instant>,
    /// Shown: past its delay, or asked for with `completion docs`.
    pub shown: bool,
    /// The resolve in flight: its token.
    pub asking: Option<u64>,
    /// How far the panel is scrolled, in lines (`<C-f>` / `<C-b>`).
    pub scroll: usize,
    /// The panel as built for the selection: its text masked once, as
    /// it landed, not each frame.
    pub panel: Option<Rc<crate::completion_view::Panel>>,
}

/// One of the popup's rows on show.
pub struct Row {
    /// The icon of its kind (`icons::kind_icon`).
    pub icon: String,
    pub label: String,
    /// The label's bytes the typed word matched, lit as a picker's.
    pub lit: Vec<usize>,
    /// Its detail, one line, faint at the right; masked words drawn as
    /// `•`.
    pub detail: Option<String>,
    pub selected: bool,
}

/// The popup's rows on show and where they stand among the candidates.
pub struct Popup {
    pub rows: Vec<Row>,
    /// The first's place among the candidates, and how many there are.
    pub top: usize,
    pub count: usize,
    /// Its width as first drawn: the rows measured once a build.
    pub width: Cell<Option<f32>>,
}

impl Session {
    /// What the user selected with `completion next` / `prev`, by what
    /// it puts: kept through a re-rank.
    fn chosen_text(&self) -> Option<String> {
        self.chosen
            .then(|| self.selected_item().map(|i| i.text().to_string()))
            .flatten()
    }

    /// The selected candidate, if one continues the word.
    fn selected_item(&self) -> Option<&Item> {
        let r = self.ranking.get(self.selected?)?;
        Some(&self.answers[r.answer as usize].items[r.item as usize])
    }

    /// The candidates in rank order, every one sorted, each by its
    /// answer and its place in it — for the candidates picker.
    fn ranked(&mut self) -> Vec<Listed> {
        self.sort_all();
        self.ranking
            .iter()
            .map(|r| (self.answers[r.answer as usize].items.clone(), r.item))
            .collect()
    }

    fn sort_top(&mut self, k: usize) {
        self.changes += 1;
        self.top = 0;
        self.window = k.max(1);
        let k = k.min(self.ranking.len());
        if k == 0 {
            self.sorted = 0;
            return;
        }
        if k < self.ranking.len() {
            self.ranking.select_nth_unstable_by_key(k - 1, |r| r.key);
        }
        self.ranking[..k].sort_unstable_by_key(|r| r.key);
        self.sorted = k;
    }

    fn sort_all(&mut self) {
        if self.sorted < self.ranking.len() {
            self.ranking.sort_unstable_by_key(|r| r.key);
            self.sorted = self.ranking.len();
        }
    }

    /// Whether the selection may be any candidate, not only one a ghost
    /// can show: where a popup may come, and always for a choice field's
    /// options, which are a popup's whatever the look.
    fn walks_all(&self, config: &Config) -> bool {
        config.popup != PopupAxis::Never || matches!(self.word, WordKind::Choice { .. })
    }

    /// The best candidate: the first, where a popup may show it
    /// (`all`); in a ghost-only look the best that continues the word,
    /// sorting past the top when none of it does.
    fn reselect(&mut self, all: bool) {
        self.changes += 1;
        if all {
            self.selected = (!self.ranking.is_empty()).then_some(0);
            return;
        }
        self.selected = self.ranking[..self.sorted]
            .iter()
            .position(|r| r.continues)
            .or_else(|| {
                if self.sorted == self.ranking.len() {
                    return None;
                }
                self.sort_all();
                self.ranking.iter().position(|r| r.continues)
            });
    }

    /// The candidate putting `text` selected again after a re-rank — an
    /// answer or an index landed between two keys — where it is still
    /// one the look can show (`all`: any, else one that continues the
    /// word); the best, where it is gone.
    fn reselect_keeping(&mut self, text: Option<&str>, all: bool) {
        let find = |s: &Session| {
            let t = text?;
            s.ranking.iter().position(|r| {
                (all || r.continues)
                    && s.answers[r.answer as usize].items[r.item as usize].text() == t
            })
        };
        match find(self) {
            Some(i) if i < self.sorted => self.selected = Some(i),
            // Past the sorted top: all of it sorted, so a walk from it
            // goes on in order.
            Some(_) => {
                self.sort_all();
                self.selected = find(self);
            }
            None => self.reselect(all),
        }
        self.changes += 1;
        self.keep_in_view(self.window);
    }

    /// The next (or previous) candidate, round: every one beside the
    /// popup (`all`), else the next a ghost can show.
    fn step(&mut self, forward: bool, all: bool) {
        let Some(at) = self.selected else {
            return;
        };
        self.chosen = true;
        self.walking = true;
        self.changes += 1;
        self.sort_all();
        let n = self.ranking.len();
        for i in 1..n {
            let j = if forward {
                (at + i) % n
            } else {
                (at + n - i) % n
            };
            if all || self.ranking[j].continues {
                self.selected = Some(j);
                return;
            }
        }
    }

    /// The popup's window moved to hold the selection, `rows` tall:
    /// up to it, or down to it.
    fn keep_in_view(&mut self, rows: usize) {
        let Some(sel) = self.selected else {
            self.top = 0;
            return;
        };
        let rows = rows.max(1);
        self.window = rows;
        if sel < self.top {
            self.top = sel;
        } else if sel >= self.top + rows {
            self.top = sel + 1 - rows;
        }
    }
}

/// Every accepted candidate per workspace, decaying (Decision 5):
/// loaded from the state db the first time a workspace ranks, written
/// through as one is accepted.
#[derive(Default)]
struct Frecency {
    /// The workspace the scores are of.
    workspace: Option<String>,
    scores: HashMap<String, (f64, i64)>,
    /// The workspace whose rows were asked of the state db, read or not.
    asked: Option<String>,
}

impl Frecency {
    fn value(&self, text: &str, now: i64) -> f64 {
        self.scores
            .get(text)
            .map(|(s, at)| s * 0.5f64.powf((now - at).max(0) as f64 / FRECENCY_HALF_LIFE))
            .unwrap_or(0.0)
    }

    /// The state db's rows for the workspace, landed: under what was
    /// accepted since they were asked for.
    fn load(&mut self, workspace: String, rows: Vec<(String, f64, i64)>) {
        if self.workspace.as_deref() != Some(workspace.as_str()) {
            self.scores.clear();
        }
        for (text, score, at) in rows {
            match self.scores.get_mut(&text) {
                Some((s, now)) => {
                    *s += score * 0.5f64.powf((*now - at).max(0) as f64 / FRECENCY_HALF_LIFE)
                }
                None => {
                    self.scores.insert(text, (score, at));
                }
            }
        }
        self.workspace = Some(workspace);
    }

    /// One more acceptance of `text` now: its new score.
    fn bump(&mut self, text: &str, now: i64) -> f64 {
        let s = self.value(text, now) + 1.0;
        self.scores.insert(text.to_string(), (s, now));
        s
    }
}

/// The memory's signals (Decision 5), read once per change of what
/// they are read from.
#[derive(Default)]
struct Signals {
    memory_version: Option<u64>,
    texts_read: Option<Instant>,
    /// The words of the texts yanked or pasted lately.
    texts: HashSet<String>,
    /// The search history as last read: its length and its newest
    /// entry, which both move with a search once it is at its cap.
    searches_seen: Option<(usize, Option<String>)>,
    /// The words of the last searches.
    searched: HashSet<String>,
    attended_read: Option<Instant>,
    /// The ring asked of the state db and not landed yet.
    attended_asked: bool,
    /// The buffers of the files attended and edited lately.
    attended: HashSet<BufferId>,
}

/// A buffer's words, wiped when the last holder lets them go: they
/// may be a private buffer's (secrets.md Decision 1).
fn wipe_items(mut items: Rc<[Item]>) {
    if let Some(items) = Rc::get_mut(&mut items) {
        for it in items.iter_mut() {
            text_buffer::wipe_string(&mut it.label);
            if let Some(s) = it.insert.as_mut().and_then(Rc::get_mut) {
                text_buffer::wipe_string(s);
            }
        }
    }
}

/// What a buffer's masks were worked out under (`index_masks`): the
/// secrets' generation and the settings' version.
type MaskKey = (u64, u64);

/// What completion keeps between keys.
pub struct State {
    pub session: Option<Session>,
    next_serial: u64,
    /// Each buffer's words at a version and under its masks' key
    /// (`index_masks`), every length.
    words: HashMap<BufferId, (Version, MaskKey, Rc<[Item]>)>,
    words_asked: HashMap<BufferId, (Version, MaskKey)>,
    /// No source may offer a word while its masks are being read.
    masks_pending: HashSet<BufferId>,
    masks_seen: Option<MaskKey>,
    /// Each buffer's words inside its masks: never a candidate.
    pub(crate) masked: HashMap<BufferId, Masked>,
    /// How many word indexes were asked for: a test's count.
    pub indexed: usize,
    /// Accepted candidates not written yet — `(workspace, text, score,
    /// at)` — for the memory's next flush.
    pending_accepts: Vec<(String, String, f64, i64)>,
    /// Each buffer's outline names at the version of the tree.
    symbols: HashMap<BufferId, (Version, MaskKey, Rc<[Item]>)>,
    symbol_asks: HashMap<u64, (BufferId, Version)>,
    next_ask: u64,
    /// The workspace symbols asked, by token: the session's serial.
    workspace_asks: HashMap<u64, u64>,
    frecency: Frecency,
    signals: Signals,
    alarm: Alarm,
    /// Unknown words in `completion.sources`, said once each.
    said_unknown: HashSet<String>,
    /// The resolves asked, counted: each one's token.
    next_resolve: u64,
    /// How many resolves were asked: a test's count.
    pub resolves: usize,
    /// The user's snippets' generation the live session's answer was
    /// made at: a change since offers again.
    snippets_seen: u64,
    /// The candidates picker's list, by its `index` less one: each one's
    /// answer and place in it, so what its server fills in is kept on
    /// the item the popup shows too.
    pub(crate) picked: Vec<Listed>,
    /// `kawoosh.lsp.resolve` asks waiting on a resolve, by its token:
    /// the Lua tokens its answer goes to.
    lua_resolves: HashMap<u64, Vec<u64>>,
}

impl State {
    pub fn new(wake: WakeHandle) -> Self {
        State {
            session: None,
            next_serial: 0,
            words: HashMap::new(),
            words_asked: HashMap::new(),
            masks_pending: HashSet::new(),
            masks_seen: None,
            masked: HashMap::new(),
            indexed: 0,
            pending_accepts: Vec::new(),
            symbols: HashMap::new(),
            symbol_asks: HashMap::new(),
            next_ask: 0,
            workspace_asks: HashMap::new(),
            frecency: Frecency::default(),
            signals: Signals::default(),
            alarm: Alarm::latest(wake.named("completion")),
            said_unknown: HashSet::new(),
            next_resolve: 0,
            resolves: 0,
            snippets_seen: 0,
            picked: Vec::new(),
            lua_resolves: HashMap::new(),
        }
    }

    /// Whether `token` is an outline completion asked for.
    pub fn asked_outline(&self, token: u64) -> bool {
        self.symbol_asks.contains_key(&token)
    }

    /// Whether `token` is a workspace symbols ask of completion's.
    pub fn asked_symbols(&self, token: u64) -> bool {
        self.workspace_asks.contains_key(&token)
    }

    /// The servers no longer hold buffer `id`: a request in flight for
    /// it is not waited on.
    pub fn lsp_gone(&mut self, id: BufferId) {
        if let Some(s) = self.session.as_mut().filter(|s| s.anchor.buffer == id) {
            s.asks.lsp = None;
            s.asks.lsp_incomplete = false;
        }
    }

    fn wants_words(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.asks.words && !s.closed)
    }

    /// The live session's selected candidate's text, for a test.
    pub fn selected_text(&self) -> Option<&str> {
        self.session.as_ref()?.selected_item().map(Item::text)
    }

    /// The live session's candidates' texts, best first, for a test.
    pub fn candidates(&self) -> Vec<String> {
        self.candidates_from().into_iter().map(|(t, _)| t).collect()
    }

    /// The live session's candidates with where each came from, best
    /// first, for a test: `(text, source)`.
    pub fn candidates_from(&self) -> Vec<(String, &'static str)> {
        let Some(s) = &self.session else {
            return Vec::new();
        };
        let mut ranking = s.ranking.clone();
        ranking.sort_unstable_by_key(|r| r.key);
        ranking
            .iter()
            .map(|r| {
                let a = &s.answers[r.answer as usize];
                (a.items[r.item as usize].text().to_string(), a.source.name())
            })
            .collect()
    }
}

/// A ghost to draw: a borrowed suffix of the selected candidate's text,
/// its answer held by a count, not a copy.
pub struct Ghost {
    items: Rc<[Item]>,
    item: usize,
    from: usize,
}

impl Ghost {
    /// Its rest up to its line's end: a snippet's further lines are not
    /// drawn after the caret.
    pub fn text(&self) -> &str {
        let rest = &self.items[self.item].text()[self.from..];
        rest.split(['\n', '\r']).next().unwrap_or("")
    }
}

/// What a pane draws of the completion this frame (Decision 6): a
/// small value — a ghost (a borrowed suffix), the popup, both, none.
pub struct Display {
    pub ghost: Option<Ghost>,
    pub popup: bool,
}

/// `text` with every word inside a mask of an open buffer (secrets.md
/// Decision 3) drawn as `•`: a server's detail, a candidate's
/// documentation, never a masked text on the screen.
pub(crate) fn mask_words(masked: &HashMap<BufferId, Masked>, text: &str) -> String {
    if masked.values().all(|m| m.0.is_empty()) {
        return text.to_string();
    }
    mask_words_by(text, |w| is_masked(masked, w))
}

/// `text` with every word `hidden` says is a secret's drawn as `•`.
pub(crate) fn mask_words_by(text: &str, hidden: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() && hidden(word) {
            out.extend(std::iter::repeat_n('•', word.chars().count()));
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if words::is_word_char(c) {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// What ranking reads beside the session.
struct RankCtx<'a> {
    config: &'a Config,
    frecency: &'a Frecency,
    signals: &'a Signals,
    /// Every open buffer's masked words: never a candidate.
    masked: &'a HashMap<BufferId, Masked>,
    now: i64,
}

/// A buffer's words inside its masks (secrets.md Decision 3), wiped
/// when they go.
#[derive(Default)]
pub(crate) struct Masked(HashSet<String>);

impl Masked {
    fn contains(&self, text: &str) -> bool {
        self.0.contains(text)
    }
}

impl Drop for Masked {
    fn drop(&mut self) {
        for mut w in std::mem::take(&mut self.0) {
            text_buffer::wipe_string(&mut w);
        }
    }
}

/// Whether `text` is inside a mask of any open buffer.
fn is_masked(masked: &HashMap<BufferId, Masked>, text: &str) -> bool {
    masked.values().any(|m| m.contains(text))
}

/// Whether `text`, or any word in it, is inside a mask of an open
/// buffer: a label that quotes a secret (a server's string literal) as
/// much as one that is it.
pub(crate) fn holds_masked(masked: &HashMap<BufferId, Masked>, text: &str) -> bool {
    if masked.values().all(|m| m.0.is_empty()) {
        return false;
    }
    is_masked(masked, text)
        || text
            .split(|c: char| !words::is_word_char(c))
            .any(|w| !w.is_empty() && is_masked(masked, w))
}

/// `text` against the typed word: its tier (higher is better) and
/// whether it continues the word; None when it does not match.
fn score(
    matcher: &mut Option<Single>,
    typed: &str,
    text: &str,
    fuzzy: bool,
) -> Option<(i32, bool)> {
    if text == typed {
        return None;
    }
    let continues = text.len() > typed.len() && text.starts_with(typed);
    if typed.is_empty() {
        return Some((0, continues));
    }
    if !fuzzy {
        let mut t = text.chars();
        let prefix = typed.chars().all(|c| {
            t.next()
                .is_some_and(|h| h.to_lowercase().eq(c.to_lowercase()))
        });
        return prefix.then_some((0, continues));
    }
    let m = matcher.get_or_insert_with(|| Single::new(typed));
    let s = m.score(text)?;
    let tier = if s.is_infinite() {
        i32::MAX
    } else {
        (s * 10.0).round() as i32
    };
    Some((tier, continues))
}

/// The bucket of a candidate's nearness: the same buffer by how many
/// lines away (a power of two each), then the files attended lately,
/// then the other open buffers; a source with no buffer is near.
fn near(answer: &Answer, item: &Item, anchor: BufferId, caret_line: u32, s: &Signals) -> u8 {
    let Some(b) = answer.buffer else {
        return 0;
    };
    if b != anchor {
        return if s.attended.contains(&b) { 40 } else { 41 };
    }
    let lines = &item.lines;
    let d = match lines.binary_search(&caret_line) {
        Ok(_) => 0,
        Err(i) => {
            let after = lines.get(i).map(|l| l - caret_line);
            let before = i.checked_sub(1).map(|j| caret_line - lines[j]);
            after
                .into_iter()
                .chain(before)
                .min()
                .unwrap_or(u32::MAX - 1)
        }
    };
    (32 - (d + 1).leading_zeros()) as u8
}

impl Session {
    /// The rank of `answers[a].items[i]`, if it matches the word.
    fn rank_one(
        &self,
        matcher: &mut Option<Single>,
        ctx: &RankCtx,
        a: usize,
        i: usize,
    ) -> Option<Ranked> {
        let answer = &self.answers[a];
        let item = &answer.items[i];
        let choice = matches!(self.word, WordKind::Choice { .. });
        if self.typed.is_empty() && !answer.source.offers_empty() && !choice {
            return None;
        }
        let text = item.text();
        match answer.source {
            // Indexed at every length: the session's shortest here.
            Source::BufferWords if text.chars().count() < ctx.config.min_length => return None,
            // A hidden entry for a word that starts with `.`.
            Source::Path if text.starts_with('.') && !self.typed.starts_with('.') => return None,
            _ => {}
        }
        // Neither what it puts nor what it shows holds a masked word.
        if holds_masked(ctx.masked, text)
            || (item.label != text && holds_masked(ctx.masked, &item.label))
        {
            return None;
        }
        // A choice field's options, before it is typed in: all, in order.
        if let WordKind::Choice { fresh } = self.word
            && (fresh || self.typed.is_empty())
        {
            let key = Key {
                tier: Reverse(0),
                source: 0,
                near: 0,
                frecency: Reverse(0),
                signals: Reverse(0),
                order: i as u32,
                answer: a as u16,
            };
            return Some(Ranked {
                key,
                answer: a as u16,
                item: i as u32,
                continues: false,
            });
        }
        // A snippet is matched by its label, what the user knows it by
        // (`tfn` for a test function), and offered when the label is all
        // typed; a ghost still shows only a text that continues the word.
        let (tier, continues) = match &item.snippet {
            // Its text is not the word's: by what it shows.
            _ if item.reach > 0 => (
                score(matcher, &self.typed, &item.label, ctx.config.fuzzy)?.0,
                false,
            ),
            None => score(matcher, &self.typed, text, ctx.config.fuzzy)?,
            Some(_) if text == self.typed => return None,
            Some(_) => {
                let tier = match item.label == self.typed {
                    true => i32::MAX,
                    false => score(matcher, &self.typed, &item.label, ctx.config.fuzzy)?.0,
                };
                let continues = text.len() > self.typed.len() && text.starts_with(&self.typed);
                (tier, continues)
            }
        };
        let source = ctx.config.rank(answer.source).unwrap_or(u8::MAX);
        let frecency = (ctx.frecency.value(text, ctx.now) * 4.0)
            .round()
            .min(u16::MAX as f64) as u16;
        let signals =
            ctx.signals.texts.contains(text) as u8 + ctx.signals.searched.contains(text) as u8;
        Some(Ranked {
            key: Key {
                tier: Reverse(tier),
                source,
                near: near(
                    answer,
                    item,
                    self.anchor.buffer,
                    self.caret_line,
                    ctx.signals,
                ),
                frecency: Reverse(frecency),
                signals: Reverse(signals),
                order: i as u32,
                answer: a as u16,
            },
            answer: a as u16,
            item: i as u32,
            continues,
        })
    }

    /// Every answer scored again — the word shrank, or changed.
    fn rescan_all(&mut self, ctx: &RankCtx) {
        let mut matcher = None;
        let mut out = Vec::new();
        for a in 0..self.answers.len() {
            for i in 0..self.answers[a].items.len() {
                if let Some(r) = self.rank_one(&mut matcher, ctx, a, i) {
                    out.push(r);
                }
            }
        }
        self.ranking = out;
        self.dedup();
        self.sort_top(ctx.config.max_items);
        self.reselect(self.walks_all(ctx.config));
    }

    /// The survivors alone scored again: a longer word only drops
    /// matches.
    fn rescan_survivors(&mut self, ctx: &RankCtx) {
        let mut matcher = None;
        let old = std::mem::take(&mut self.ranking);
        self.ranking = old
            .into_iter()
            .filter_map(|r| self.rank_one(&mut matcher, ctx, r.answer as usize, r.item as usize))
            .collect();
        self.sort_top(ctx.config.max_items);
        self.reselect(self.walks_all(ctx.config));
    }

    /// Answer `a` scored and merged in, in place of what it had.
    fn rescan_answer(&mut self, ctx: &RankCtx, a: usize) {
        let mut matcher = None;
        self.ranking.retain(|r| r.answer as usize != a);
        for i in 0..self.answers[a].items.len() {
            if let Some(r) = self.rank_one(&mut matcher, ctx, a, i) {
                self.ranking.push(r);
            }
        }
        self.dedup();
        self.sort_top(ctx.config.max_items);
        self.reselect(self.walks_all(ctx.config));
    }

    /// One candidate per text: the best-ranked of those that put the
    /// same — the server's over the buffer's word.
    fn dedup(&mut self) {
        let mut best: HashMap<&str, usize> = HashMap::with_capacity(self.ranking.len());
        let mut drop = vec![false; self.ranking.len()];
        for (j, r) in self.ranking.iter().enumerate() {
            let text = self.answers[r.answer as usize].items[r.item as usize].text();
            match best.get(text) {
                Some(&k) if self.ranking[k].key <= r.key => drop[j] = true,
                Some(&k) => {
                    drop[k] = true;
                    best.insert(text, j);
                }
                None => {
                    best.insert(text, j);
                }
            }
        }
        let mut j = 0;
        self.ranking.retain(|_| {
            j += 1;
            !drop[j - 1]
        });
    }
}

/// The directory a path before the caret names, and where its last
/// segment starts in `line` (the text of the caret's line up to it):
/// a token that starts with `/`, `./`, `../` or `~/` and has a `/` in
/// it. A lone `/` or `//` — division, a comment — names one only when
/// asked for.
fn path_context(line: &str, asked: bool) -> Option<(String, usize)> {
    let token_start = line
        .char_indices()
        .rev()
        .find(|(_, c)| ends_path(*c))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let token = &line[token_start..];
    let cut = token.rfind('/')? + 1;
    let dir = &token[..cut];
    let pathlike = dir.starts_with('/')
        || dir.starts_with("./")
        || dir.starts_with("../")
        || dir.starts_with("~/");
    if !pathlike || (!asked && (dir == "/" || dir.starts_with("//"))) {
        return None;
    }
    Some((dir.to_string(), token_start + cut))
}

/// The start of the identifier the caret ends, in the caret's line up
/// to it.
pub(crate) fn ident_start(line: &str) -> usize {
    line.char_indices()
        .rev()
        .find(|(_, c)| !words::is_word_char(*c))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0)
}

/// Whether the caret at `caret` has nothing after it on its line.
fn at_line_end(buf: &Buffer, caret: usize) -> bool {
    caret >= buf.line_range(buf.line_of(caret)).end
}

/// A kind of the protocol's or an outline's, as one of the kinds' names.
fn outline_kind(kind: &str) -> &'static str {
    match kind {
        "function" => "function",
        "method" => "method",
        "class" => "class",
        "struct" => "struct",
        "enum" => "enum",
        "interface" | "trait" => "interface",
        "module" | "namespace" | "mod" => "module",
        "constant" | "const" => "constant",
        "variable" | "let" | "static" => "variable",
        "field" | "property" => "field",
        "type" => "type",
        "macro" => "macro",
        "constructor" => "constructor",
        _ => "symbol",
    }
}

impl Kawoosh {
    /// Buffer `id` no source any more — gone, or private now (secrets.md
    /// Decision 1): its indexes dropped and their words wiped, its
    /// answers out of the live session, which ends when it was the
    /// buffer's.
    pub(crate) fn completion_forget_buffer(&mut self, id: BufferId) {
        self.completion.masked.remove(&id);
        self.drop_completion_indexes(id);
    }

    /// Keep the words already known to be hidden until a fresh index
    /// replaces them. Another buffer can still offer the same text.
    pub(crate) fn completion_masks_changed(&mut self, id: BufferId) {
        self.drop_completion_indexes(id);
        if self.completion.session.is_some() {
            self.completion_refresh_indexes();
        }
    }

    fn drop_completion_indexes(&mut self, id: BufferId) {
        let c = &mut self.completion;
        c.words_asked.remove(&id);
        let unblocked = c.masks_pending.remove(&id) && c.masks_pending.is_empty();
        c.symbol_asks.retain(|_, (b, _)| *b != id);
        let mut dropped: Vec<Rc<[Item]>> = Vec::new();
        dropped.extend(c.words.remove(&id).map(|(_, _, items)| items));
        dropped.extend(c.symbols.remove(&id).map(|(_, _, items)| items));
        let mut rank = unblocked;
        if let Some(s) = c.session.as_mut() {
            if s.anchor.buffer == id {
                c.session = None;
            } else if s.answers.iter().any(|a| a.buffer == Some(id)) {
                // Answers are indexed by place in the ranking: a fresh
                // ranking over the answers left.
                let (keep, gone): (Vec<Answer>, Vec<Answer>) =
                    s.answers.drain(..).partition(|a| a.buffer != Some(id));
                s.answers = keep;
                s.asks.lsp_at = s.answers.iter().position(|a| a.source == Source::Lsp);
                s.ranking.clear();
                s.sorted = 0;
                s.selected = None;
                dropped.extend(gone.into_iter().map(|a| a.items));
                rank = true;
            }
        }
        if !dropped.is_empty()
            || c.session.is_none()
            || self.ed.buffers.get(id).is_some_and(|b| b.private)
        {
            self.retire_candidate_picker();
        }
        for items in dropped {
            wipe_items(items);
        }
        if rank {
            self.completion_rank(None);
        }
    }

    /// The completion setting `key` as the pane showing `view` reads it.
    pub(crate) fn completion_value(&self, view: ViewId, key: &str) -> Option<Setting> {
        match self.pane_of_view(view) {
            Some(p) => self.pane_value(p, key),
            None => self
                .ed
                .setting_in(self.ed.views.get(view)?.buffer, key)
                .cloned(),
        }
    }

    pub(crate) fn completion_word(&self, view: ViewId, key: &str) -> Option<String> {
        self.completion_value(view, key)
            .and_then(|v| v.as_str().map(str::to_string))
    }

    /// `completion.ghost` for `view`.
    fn completion_ghost_axis(&self, view: ViewId) -> GhostAxis {
        match self.completion_word(view, "completion.ghost").as_deref() {
            Some("always") => GhostAxis::Always,
            Some("never") => GhostAxis::Never,
            _ => GhostAxis::Endline,
        }
    }

    /// `completion.trigger` for `view`.
    pub fn completion_trigger(&self, view: ViewId) -> Trigger {
        match self.completion_word(view, "completion.trigger").as_deref() {
            Some("endline_only") => Trigger::EndlineOnly,
            Some("manual") => Trigger::Manual,
            Some("off") => Trigger::Off,
            _ => Trigger::Typing,
        }
    }

    /// Every completion setting as `view`'s pane reads it.
    pub(crate) fn completion_config(&mut self, view: ViewId) -> Config {
        let popup = match self.completion_word(view, "completion.popup").as_deref() {
            Some("always") => PopupAxis::Always,
            Some("never") => PopupAxis::Never,
            _ => PopupAxis::Fallback,
        };
        let mut sources = Vec::new();
        if let Some(Setting::List(l)) = self.completion_value(view, "completion.sources") {
            for s in l.iter().filter_map(Setting::as_str) {
                match Source::parse(s) {
                    Some(src) if !sources.contains(&src) => sources.push(src),
                    Some(_) => {}
                    None => {
                        if self.completion.said_unknown.insert(s.to_string()) {
                            log::warn!(
                                "completion.sources: no source {s:?} (lsp, path, snippets, buffer_symbols, buffer_words, workspace_symbols)"
                            );
                        }
                    }
                }
            }
        }
        let int = |k: &str, d: i64| {
            self.completion_value(view, k)
                .and_then(|v| v.as_int())
                .unwrap_or(d)
                .max(1) as usize
        };
        Config {
            trigger: self.completion_trigger(view),
            ghost: self.completion_ghost_axis(view),
            popup,
            sources,
            fuzzy: self
                .completion_value(view, "completion.fuzzy")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            max_items: int("completion.max_items", 10),
            min_length: int("completion.words.min_length", 3),
        }
    }

    // --------------------------------------------------------- following

    /// After an insert-mode key: keep the session in step with the word,
    /// or ask for one as `completion.trigger` says — only for a key
    /// typed into the text (`was_insert`), not the `i` that opened
    /// insert mode.
    pub(crate) fn completion_after_key(&mut self, stroke: &KeyStroke, was_insert: bool) {
        self.sync_snippet();
        // The key that opened the candidates picker took the keys
        // there: the session is what the picker lists, and stays until
        // it picks or closes.
        if self.lsp.candidates_from.is_some() && self.focused_view().is_none() {
            return;
        }
        if self.pane_mode() != Mode::Insert {
            self.completion.session = None;
            return;
        }
        self.completion_follow();
        let Some(v) = self.focused_view() else {
            return;
        };
        let trigger = self.completion_trigger(v);
        if !matches!(trigger, Trigger::Typing | Trigger::EndlineOnly) {
            return;
        }
        let text = stroke.text.as_deref().unwrap_or("");
        if !was_insert
            || stroke.ctrl
            || stroke.alt
            || text.is_empty()
            || self.completion.session.is_some()
        {
            return;
        }
        let buffer = self.ed.views[v].buffer;
        let caret = self.ed.views[v].sels.primary().head;
        if trigger == Trigger::EndlineOnly && !at_line_end(&self.ed.buffers[buffer], caret) {
            return;
        }
        let triggers = self
            .lsp
            .caps
            .get(self.ed.buffers[buffer].language.as_ref())
            .map(|c| c.triggers.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| vec![".".into(), ":".into()]);
        let server_trigger = triggers.iter().any(|t| t == text);
        let word = text.chars().all(words::is_word_char);
        if word || server_trigger || text == "/" {
            self.completion_start(v, false, server_trigger);
        }
    }

    /// The live session after a key: the word as it now stands, or the
    /// session ended when the caret left it, the view lost the keys or
    /// the buffer changed elsewhere.
    fn completion_follow(&mut self) {
        let Some(s) = &self.completion.session else {
            return;
        };
        let view = s.view;
        let alive = self.focused_view() == Some(view)
            && self
                .ed
                .views
                .get(view)
                .is_some_and(|v| v.buffer == s.anchor.buffer);
        if !alive {
            self.completion.session = None;
            return;
        }
        let buf = &self.ed.buffers[s.anchor.buffer];
        let caret = self.ed.views[view].sels.primary().head;
        // The word's start carried through the edits since the last key:
        // another caret's typing above it moves it.
        let start = if buf.version() == s.seen.0 {
            Some(s.anchor.start)
        } else {
            buf.journal()
                .transform_offset(s.anchor.start, s.seen.0, kawoosh_doc::Bias::Left)
                .ok()
        };
        let Some(start) = start else {
            self.completion.session = None;
            return;
        };
        let typed = (caret >= start
            && buf.line_of(caret) == s.caret_line as usize
            && buf.line_of(start) == s.caret_line as usize)
            .then(|| buf.slice(start..caret))
            .filter(|t| t.chars().all(|c| s.word.allows(c)));
        // An edit elsewhere: the text grew or shrank by other than the
        // word did — at each caret, when there are several, each typing
        // as the primary one does. A move with no edit — an arrow,
        // `<Home>` — leaves the word, even to its start.
        let carets = self.ed.views[view].sels.len() as isize;
        let edited = buf.version() != s.seen.0;
        let elsewhere = typed.as_ref().is_some_and(|t| {
            let grew = buf.len() as isize - s.seen.1 as isize;
            let word = t.len() as isize - s.typed.len() as isize;
            edited && grew != word && grew != word * carets
        }) || (!edited && caret != s.seen.2);
        let (Some(typed), false) = (typed.clone(), elsewhere) else {
            self.completion.session = None;
            return;
        };
        let (version, len) = (buf.version(), buf.len());
        let config = self.completion_config(view);
        let s = self.completion.session.as_mut().unwrap();
        s.seen = (version, len, caret);
        s.anchor.start = start;
        if typed == s.typed {
            return;
        }
        // A path's first `.` brings its hidden entries in: all of it
        // scored again, not the survivors.
        let hidden = s.word == WordKind::Path && s.typed.is_empty() && typed.starts_with('.');
        // A choice typed in narrows its options from all of them.
        let fresh = matches!(s.word, WordKind::Choice { fresh: true });
        if fresh {
            s.word = WordKind::Choice { fresh: false };
        }
        let longer = typed.starts_with(&s.typed) && !hidden && !fresh;
        s.typed = typed;
        s.walking = false;
        if s.closed {
            return;
        }
        let now = kawoosh_systems::store::now();
        let State {
            session,
            frecency,
            signals,
            masked,
            masks_pending,
            ..
        } = &mut self.completion;
        let s = session.as_mut().unwrap();
        let ctx = RankCtx {
            config: &config,
            frecency,
            signals,
            masked,
            now,
        };
        if masks_pending.is_empty() {
            if longer {
                s.rescan_survivors(&ctx);
            } else {
                s.rescan_all(&ctx);
            }
        }
        // The server's list was not the whole: asked again for the
        // longer word, one request in flight.
        // A choice field's options are all it offers: it asks nothing.
        let asks = !matches!(s.word, WordKind::Choice { .. });
        let again = asks && s.asks.lsp_incomplete && s.asks.lsp.is_none();
        let workspace = asks
            && config.sources.contains(&Source::WorkspaceSymbols)
            && !s.asks.workspace_asked
            && s.typed.chars().count() >= WORKSPACE_MIN;
        if workspace {
            let due = Instant::now() + WORKSPACE_DEBOUNCE;
            s.asks.workspace_due = Some(due);
            self.completion.alarm.set(due);
        }
        if again {
            self.completion_ask_lsp();
        }
    }

    /// Per frame: a session whose buffer moved by no key it followed
    /// ends — a server's edit, a reload — and the workspace's symbols
    /// are asked once the typing paused.
    pub(crate) fn sync_completion(&mut self) {
        self.sync_snippet();
        self.completion_frecency_due();
        self.completion_snippets_follow();
        // A buffer private since it answered — a multibuffer showing a
        // private file's lines now — is no source (secrets.md Decision 1).
        let gone: Vec<BufferId> = self
            .completion
            .session
            .iter()
            .flat_map(|s| s.answers.iter().filter_map(|a| a.buffer))
            .filter(|b| self.ed.buffers.get(*b).is_none_or(|b| b.private))
            .collect();
        for b in gone {
            self.completion_forget_buffer(b);
        }
        let Some(s) = &self.completion.session else {
            return;
        };
        let moved = self
            .ed
            .buffers
            .get(s.anchor.buffer)
            .is_none_or(|b| b.version() != s.seen.0);
        if moved {
            self.completion.session = None;
            return;
        }
        if s.asks.workspace_due.is_some_and(|d| Instant::now() >= d) {
            self.completion_ask_workspace();
        }
        if self.completion.masks_seen != Some(self.index_mask_key()) {
            self.completion_refresh_indexes();
        }
        self.completion_docs_follow();
    }

    // ---------------------------------------------------------- starting

    /// A session at the caret of `view`: the word before it (a path's
    /// last segment where a path is), each source asked. `manual` for
    /// `lsp complete`; `server_trigger` when the key typed is one of the
    /// server's trigger characters.
    pub(crate) fn completion_start(&mut self, view: ViewId, manual: bool, server_trigger: bool) {
        self.completion.session = None;
        let config = self.completion_config(view);
        if config.trigger == Trigger::Off {
            if manual {
                self.ed.message = "completion is off here (completion.trigger)".into();
            }
            return;
        }
        let buffer = self.ed.views[view].buffer;
        let buf = &self.ed.buffers[buffer];
        let caret = buf.floor_char(self.ed.views[view].sels.primary().head);
        let ln = buf.line_of(caret);
        let ls = buf.line_start(ln);
        let before = buf.slice(ls..caret);
        let path = config
            .sources
            .contains(&Source::Path)
            .then(|| path_context(&before, manual))
            .flatten();
        let (word, start, dir) = match &path {
            Some((dir, at)) => (WordKind::Path, ls + at, Some(dir.clone())),
            None => (WordKind::Ident, ls + ident_start(&before), None),
        };
        let typed = buf.slice(start..caret);
        // No word begun and nothing to ask about it: a `/` that is no
        // path's, a key that is no server's trigger.
        if word == WordKind::Ident && typed.is_empty() && !manual && !server_trigger {
            return;
        }
        let anchor = Anchor {
            buffer,
            start,
            version: buf.version(),
        };
        self.completion.next_serial += 1;
        let symbols = word == WordKind::Ident && config.sources.contains(&Source::BufferSymbols);
        let words = word == WordKind::Ident && config.sources.contains(&Source::BufferWords);
        let session = Session {
            serial: self.completion.next_serial,
            anchor,
            view,
            word,
            dir: None,
            typed,
            manual,
            closed: false,
            seen: (buf.version(), buf.len(), caret),
            caret_line: ln as u32,
            answers: Vec::new(),
            ranking: Vec::new(),
            sorted: 0,
            selected: None,
            chosen: false,
            walking: false,
            asks: Asks {
                words,
                symbols,
                ..Asks::default()
            },
            changes: 0,
            top: 0,
            window: 10,
            popup_up: Cell::new(false),
            rows: RefCell::new(None),
            docs: Docs::default(),
            resolving: HashMap::new(),
        };
        self.completion.session = Some(session);
        self.completion_note_signals();
        let lsp = config.sources.contains(&Source::Lsp)
            && (word == WordKind::Ident || server_trigger || manual)
            && !self.ed.buffers[buffer].private
            && self.lsp_answers(buffer);
        if lsp {
            self.completion_ask_lsp();
        }
        if let Some(dir) = dir {
            self.completion_ask_path(&dir);
        }
        if word == WordKind::Ident {
            // The indexes as they stand, at once; each brought to its
            // buffer's version after, landing in place of its own.
            let mut local: Vec<Answer> = Vec::new();
            let key = self.index_mask_key();
            if symbols {
                local.extend(
                    self.completion
                        .symbols
                        .iter()
                        .filter(|(_, (_, k, _))| *k == key)
                        .map(|(b, (_, _, items))| Answer {
                            source: Source::BufferSymbols,
                            buffer: Some(*b),
                            items: items.clone(),
                        }),
                );
            }
            if words {
                local.extend(
                    self.completion
                        .words
                        .iter()
                        .filter(|(_, (_, k, _))| *k == key)
                        .map(|(b, (_, _, items))| Answer {
                            source: Source::BufferWords,
                            buffer: Some(*b),
                            items: items.clone(),
                        }),
                );
            }
            // The user's snippets, as they stand; a language asked for
            // the first time has its files read, landing in place.
            if config.sources.contains(&Source::Snippets) {
                local.extend(self.completion_user_snippets(buffer));
            }
            // A buffer gone private since it was indexed is no source
            // (secrets.md Decision 1).
            local.retain(|a| {
                a.buffer
                    .is_none_or(|b| self.ed.buffers.get(b).is_some_and(|b| !b.private))
            });
            let s = self.completion.session.as_mut().unwrap();
            s.answers.extend(local);
            let workspace = config.sources.contains(&Source::WorkspaceSymbols)
                && s.typed.chars().count() >= WORKSPACE_MIN;
            if workspace {
                let due = Instant::now() + WORKSPACE_DEBOUNCE;
                s.asks.workspace_due = Some(due);
                self.completion.alarm.set(due);
            }
        }
        self.completion_refresh_indexes();
        if manual
            && let Some(s) = &self.completion.session
            && s.ranking.is_empty()
            && s.asks.lsp.is_none()
            && path.is_none()
        {
            self.ed.message = "no candidates".into();
        }
    }

    /// The session ranked again: every answer, or answer `a` alone.
    fn completion_rank(&mut self, a: Option<usize>) {
        let keep = self
            .completion
            .session
            .as_ref()
            .and_then(Session::chosen_text);
        self.completion_rank_keeping(a, keep);
    }

    /// The session ranked again, `keep` — what the user selected,
    /// read before the answers moved under the ranking's indexes —
    /// selected again where it still is.
    fn completion_rank_keeping(&mut self, a: Option<usize>, keep: Option<String>) {
        let Some(view) = self.completion.session.as_ref().map(|s| s.view) else {
            return;
        };
        if !self.ed.views.contains_key(view) {
            return;
        }
        let config = self.completion_config(view);
        let now = kawoosh_systems::store::now();
        let State {
            session,
            frecency,
            signals,
            masked,
            masks_pending,
            ..
        } = &mut self.completion;
        let Some(s) = session.as_mut() else {
            return;
        };
        if s.closed {
            return;
        }
        if !masks_pending.is_empty() {
            s.ranking.clear();
            s.selected = None;
            s.sorted = 0;
            s.top = 0;
            return;
        }
        let selected = keep;
        let ctx = RankCtx {
            config: &config,
            frecency,
            signals,
            masked,
            now,
        };
        match a {
            Some(a) => s.rescan_answer(&ctx, a),
            None => s.rescan_all(&ctx),
        }
        // A landing re-ranks under the user: what they selected stays
        // selected.
        if let Some(t) = &selected {
            s.reselect_keeping(Some(t), config.popup != PopupAxis::Never);
        }
    }

    /// An answer for the live session: in place of the source's earlier
    /// one about the same buffer, else beside the others.
    fn completion_answer(&mut self, answer: Answer) {
        self.merge_answer(answer, false);
    }

    fn merge_answer(&mut self, answer: Answer, masks_changed: bool) {
        let Some(s) = self.completion.session.as_mut() else {
            return;
        };
        // Read before the answer is swapped: the ranking's indexes are
        // into the answer it replaces, which may have had more items.
        let keep = s.chosen_text();
        let at = s
            .answers
            .iter()
            .position(|a| a.source == answer.source && a.buffer == answer.buffer);
        let a = match at {
            Some(i) => {
                s.answers[i] = answer;
                i
            }
            None => {
                s.answers.push(answer);
                s.answers.len() - 1
            }
        };
        if s.answers[a].source == Source::Lsp {
            s.asks.lsp_at = Some(a);
        }
        if at.is_some() {
            // Nothing reads the old indexes from here: the selection
            // among them is gone until the rescan picks one.
            s.ranking.retain(|r| r.answer as usize != a);
            s.sorted = s.sorted.min(s.ranking.len());
            s.selected = None;
        }
        // A new mask can disqualify a candidate from any other source.
        self.completion_rank_keeping((!masks_changed).then_some(a), keep);
    }

    // ----------------------------------------------------------- sources

    /// The user's snippets for a buffer's language and `all`'s, as one
    /// answer (Decision 8), its language marked asked for: the loader
    /// reads its files at the next frame.
    fn completion_user_snippets(&mut self, buffer: BufferId) -> Option<Answer> {
        let lang = self.ed.buffers.get(buffer)?.language.to_string();
        let names = crate::user_snippets::names_for(&self.languages, &lang);
        let mut store = self.user_snippets.borrow_mut();
        store.want(&lang);
        self.completion.snippets_seen = store.generation;
        let items = store.items(&lang, &names);
        (!items.is_empty()).then_some(Answer {
            source: Source::Snippets,
            buffer: None,
            items,
        })
    }

    /// Per frame: the languages asked for told to the loader, and the
    /// live session offered the user's snippets again when they changed
    /// — a file read, a watched one edited, `kawoosh.snippets.add`.
    fn completion_snippets_follow(&mut self) {
        let pending = self.user_snippets.borrow_mut().take_pending();
        if !pending.is_empty()
            && let Some(rt) = self.scripting.rt.clone()
        {
            rt.publish(&self.ed, self.focused_view());
            for lang in &pending {
                let names = match lang.as_str() {
                    crate::user_snippets::ALL => vec![lang.clone()],
                    _ => crate::user_snippets::names_for(&self.languages, lang),
                };
                rt.snippets_want(lang, &names);
            }
            self.drain_lua();
        }
        let generation = self.user_snippets.borrow().generation;
        if generation == self.completion.snippets_seen {
            return;
        }
        self.completion.snippets_seen = generation;
        let Some(s) = &self.completion.session else {
            return;
        };
        if s.word != WordKind::Ident || s.closed {
            return;
        }
        let (view, buffer) = (s.view, s.anchor.buffer);
        if !self
            .completion_config(view)
            .sources
            .contains(&Source::Snippets)
        {
            return;
        }
        let answer = self.completion_user_snippets(buffer).unwrap_or(Answer {
            source: Source::Snippets,
            buffer: None,
            items: Rc::from(Vec::new()),
        });
        self.completion_answer(answer);
    }

    /// The server asked about the caret, one request in flight.
    fn completion_ask_lsp(&mut self) {
        let Some(s) = &self.completion.session else {
            return;
        };
        let v = s.view;
        let buffer = s.anchor.buffer;
        let offset = self.ed.views[v].sels.primary().head;
        let version = self.ed.buffers[buffer].version();
        let ask = LspAsk {
            offset,
            start: s.anchor.start,
            snapshot: self.ed.buffers[buffer].snapshot(),
        };
        self.completion.session.as_mut().unwrap().asks.lsp = Some(ask);
        self.positional_cmd(Cmd::Completion {
            buffer,
            offset,
            version,
        });
    }

    /// A server's answer: the live session's when it is the one asked —
    /// the same buffer, offset and version — else dropped.
    pub(crate) fn completion_lsp_answered(
        &mut self,
        buffer: BufferId,
        version: Version,
        offset: usize,
        items: Vec<CompletionItem>,
        incomplete: bool,
    ) {
        let Some(s) = self.completion.session.as_mut() else {
            return;
        };
        if s.anchor.buffer != buffer
            || s.asks
                .lsp
                .as_ref()
                .is_none_or(|a| (a.offset, a.snapshot.version) != (offset, version))
        {
            return;
        }
        let ask = s.asks.lsp.take().unwrap();
        s.asks.lsp_incomplete = incomplete;
        let (view, start) = (s.view, ask.start);
        let name_only = !self.callable_args(view);
        // Both UTF-16 endpoints refer to the request snapshot. Typing
        // while it was in flight can move the word and the trailing text.
        let line = ask.snapshot.text.line_of_offset(offset);
        let range = ask
            .snapshot
            .text
            .get_line_range(line)
            .unwrap_or(offset..offset);
        let ls = range.start;
        let head = ask.snapshot.slice(ls..offset);
        let units = head.encode_utf16().count();
        let mut tails = HashMap::<usize, Rc<str>>::new();
        let edit = |it: &CompletionItem| {
            let (l, col) = it.edit_start?;
            let at = ls + utf16_byte(&head, col as usize)?;
            let here = l as usize == line && (ls..=offset).contains(&start);
            here.then(|| match at.cmp(&start) {
                std::cmp::Ordering::Less => (std::cmp::Ordering::Less, &head[at - ls..start - ls]),
                o => (o, &head[start - ls..at - ls]),
            })
        };
        let items: Rc<[Item]> = items
            .into_iter()
            .map(|it| {
                let at = edit(&it);
                let suffix = it.edit_end.and_then(|(l, col)| {
                    let n = (col as usize).checked_sub(units)?;
                    if at.is_none() || l as usize != line || n == 0 {
                        return None;
                    }
                    if let Some(tail) = tails.get(&n) {
                        return Some(tail.clone());
                    }
                    // At most three UTF-8 bytes per UTF-16 code unit.
                    let tail = ask
                        .snapshot
                        .slice(offset..range.end.min(offset.saturating_add(n.saturating_mul(3))));
                    let end = utf16_byte(&tail, n)?;
                    let tail: Rc<str> = Rc::from(&tail[..end]);
                    tails.insert(n, tail.clone());
                    Some(tail)
                });
                let mut item = Item::of_lsp(it, at);
                item.suffix = suffix;
                item
            })
            .map(|mut it| {
                if name_only {
                    it.callable_name();
                }
                it
            })
            .collect();
        self.completion_answer(Answer {
            source: Source::Lsp,
            buffer: None,
            items,
        });
        // The word grew past the offset asked while the answer was on
        // its way, and the list was not the whole: asked again.
        let caret = self
            .completion
            .session
            .as_ref()
            .map(|s| self.ed.views[s.view].sels.primary().head);
        if incomplete && caret.is_some_and(|c| c != offset) {
            self.completion_ask_lsp();
        }
    }

    /// The directory `dir` (as typed: `./`, `../src/`, `~/`, `/etc/`)
    /// listed for the session, relative to the buffer's file's directory
    /// — the working directory's for a scratch — on the io thread, a
    /// host's over its connection.
    fn completion_ask_path(&mut self, dir: &str) {
        let Some(s) = &self.completion.session else {
            return;
        };
        let b = &self.ed.buffers[s.anchor.buffer];
        let base = b
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.cwd.clone());
        let path = kawoosh_doc::paths::expand(Path::new(dir), &base);
        let serial = s.serial;
        self.completion.session.as_mut().unwrap().dir = Some(path.clone());
        if self.jobs_inline {
            let entries = kawoosh_systems::fs::list(&path).ok();
            self.completion_listed(serial, path, entries);
            return;
        }
        self.pending_jobs += 1;
        self.io
            .run("completion list", move || IoMsg::CompletionListed {
                token: serial,
                entries: kawoosh_systems::fs::list(&path).ok(),
                dir: path,
            });
    }

    /// A directory listed for session `serial`: its entries as
    /// candidates, directories first with a `/`, a hidden one only for
    /// a word that starts with `.`.
    pub fn completion_listed(
        &mut self,
        serial: u64,
        dir: PathBuf,
        entries: Option<Vec<kawoosh_systems::fs::Entry>>,
    ) {
        let Some(s) = &self.completion.session else {
            return;
        };
        if s.serial != serial || s.dir.as_deref() != Some(dir.as_path()) {
            return;
        }
        // Hidden entries too: a word that starts with `.` is offered
        // them when it is ranked.
        let items: Rc<[Item]> = entries
            .unwrap_or_default()
            .into_iter()
            .map(|e| Item {
                label: if e.is_dir {
                    format!("{}/", e.name)
                } else {
                    e.name
                },
                insert: None,
                kind: if e.is_dir { "folder" } else { "file" },
                detail: None,
                documentation: None,
                lines: Box::new([]),
                resolve: None,
                filled: RefCell::new(None),
                snippet: None,
                as_is: false,
                reach: 0,
                suffix: None,
            })
            .collect();
        self.completion_answer(Answer {
            source: Source::Path,
            buffer: None,
            items,
        });
    }

    /// Masks apply to every source, even when buffer words are off.
    /// Refresh when a session starts or a rule changes without an edit.
    fn completion_refresh_indexes(&mut self) {
        self.completion.masks_seen = Some(self.index_mask_key());
        self.completion_index_words();
        if !self.completion.masks_pending.is_empty() {
            self.retire_candidate_picker();
        }
        self.completion_rank(None);
        if self
            .completion
            .session
            .as_ref()
            .is_some_and(|s| s.asks.symbols && !s.closed)
        {
            self.completion_index_symbols();
        }
    }

    /// Every open buffer's words brought to its version, off the frame:
    /// an io job per buffer whose index is older — its text or its
    /// masks moved — and not asked for as it now is. A private buffer
    /// is never read; a word inside a mask is kept out (secrets.md
    /// Decision 3). One index a buffer, every length: each session
    /// reads it at its own shortest.
    fn completion_index_words(&mut self) {
        let words = self.completion.wants_words();
        self.completion.masks_pending.clear();
        let ids: Vec<BufferId> = self.ed.buffers.keys().collect();
        let buffers = &self.ed.buffers;
        self.completion
            .words
            .retain(|b, _| buffers.contains_key(*b));
        self.completion
            .words_asked
            .retain(|b, _| buffers.contains_key(*b));
        self.completion
            .masked
            .retain(|b, _| buffers.contains_key(*b));
        for id in ids {
            let b = &self.ed.buffers[id];
            if b.private || self.ed.is_field_buffer(id) {
                if let Some((_, _, items)) = self.completion.words.remove(&id) {
                    wipe_items(items);
                }
                self.completion.masked.remove(&id);
                continue;
            }
            let v = b.version();
            let (masks, key) = self.index_masks(id);
            if !words
                && masks.is_empty()
                && self
                    .completion
                    .masked
                    .get(&id)
                    .is_none_or(|m| m.0.is_empty())
            {
                continue;
            }
            let fresh = self
                .completion
                .words
                .get(&id)
                .is_some_and(|(iv, k, _)| *iv == v && *k == key);
            if fresh {
                continue;
            }
            if !masks.is_empty() {
                self.completion.masks_pending.insert(id);
            }
            if self.completion.words_asked.get(&id) == Some(&(v, key)) {
                continue;
            }
            self.completion.words_asked.insert(id, (v, key));
            self.completion.indexed += 1;
            let snapshot = self.ed.buffers[id].snapshot();
            if self.jobs_inline {
                let index = words::index(id, &snapshot, &masks);
                self.completion_words_indexed(index, key);
                continue;
            }
            self.pending_jobs += 1;
            self.io
                .run("completion words", move || IoMsg::CompletionWords {
                    index: words::index(id, &snapshot, &masks),
                    masks: key,
                });
        }
    }

    /// A buffer's words indexed: kept, its masked words beside them,
    /// and merged into the live session in place of the buffer's older
    /// ones — re-ranked, the selection kept.
    pub fn completion_words_indexed(&mut self, index: words::Index, key: MaskKey) {
        let id = index.buffer;
        // Jobs run independently. An older answer must never replace
        // newer masks, even when only the mask rules changed.
        let revision = (index.version, key);
        let asked = self.completion.words_asked.get(&id).copied();
        if asked == Some(revision) {
            self.completion.words_asked.remove(&id);
        }
        let masks_moved = key != self.index_mask_key();
        let stale = masks_moved
            || asked.is_some_and(|newest| newest != revision)
            || self
                .completion
                .words
                .get(&id)
                .is_some_and(|(v, _, _)| *v > index.version);
        if self.ed.buffers.get(id).is_none_or(|b| b.private) || stale {
            for mut word in index.words {
                text_buffer::wipe_string(&mut word.text);
            }
            for mut word in index.masked {
                text_buffer::wipe_string(&mut word);
            }
            // Settings can change while the job runs. Retry only if
            // this was the latest ask and the session still needs it.
            if masks_moved && asked == Some(revision) && self.completion.session.is_some() {
                self.completion_refresh_indexes();
            }
            return;
        }
        let masked = Masked(index.masked.into_iter().collect());
        let unblocked =
            self.completion.masks_pending.remove(&id) && self.completion.masks_pending.is_empty();
        let masks_changed = unblocked
            || self
                .completion
                .masked
                .get(&id)
                .map_or(!masked.0.is_empty(), |old| old.0 != masked.0);
        self.completion.masked.insert(id, masked);
        if masks_changed {
            self.retire_candidate_picker();
            if let Some(s) = &mut self.completion.session {
                // A panel can quote a masked word even if the selection stayed.
                s.docs = Docs {
                    pinned: s.docs.pinned,
                    ..Docs::default()
                };
            }
        }
        let items: Rc<[Item]> = index
            .words
            .into_iter()
            .map(|w| Item {
                label: w.text,
                insert: None,
                kind: "word",
                detail: None,
                documentation: None,
                lines: w.lines,
                resolve: None,
                filled: RefCell::new(None),
                snippet: None,
                as_is: false,
                reach: 0,
                suffix: None,
            })
            .collect();
        if let Some((_, _, old)) = self
            .completion
            .words
            .insert(id, (index.version, key, items.clone()))
        {
            wipe_items(old);
        }
        if self.completion.wants_words() {
            self.merge_answer(
                Answer {
                    source: Source::BufferWords,
                    buffer: Some(id),
                    items,
                },
                masks_changed,
            );
        } else if masks_changed {
            self.completion_rank(None);
        }
    }

    /// Every buffer the syntax thread holds a tree of, its outline asked
    /// at the tree's version where the one kept is older.
    fn completion_index_symbols(&mut self) {
        let key = self.index_mask_key();
        let sent: Vec<(BufferId, Version)> = self.ts_sent.iter().map(|(b, v)| (*b, *v)).collect();
        self.completion
            .symbols
            .retain(|b, _| self.ed.buffers.contains_key(*b));
        for (id, version) in sent {
            let Some(b) = self.ed.buffers.get(id) else {
                continue;
            };
            if b.private {
                self.completion.symbols.remove(&id);
                continue;
            }
            let fresh = self
                .completion
                .symbols
                .get(&id)
                .is_some_and(|(v, k, _)| *v == version && *k == key);
            let asking = self
                .completion
                .symbol_asks
                .values()
                .any(|(b, v)| *b == id && *v == version);
            if fresh || asking {
                continue;
            }
            let token = ASK_BASE + self.completion.next_ask;
            self.completion.next_ask += 1;
            self.completion.symbol_asks.insert(token, (id, version));
            self.pending_jobs += 1;
            self.ts.outline(OutlineJob { token, buffer: id });
        }
    }

    /// An outline completion asked for: its names, once each with the
    /// lines they are defined on, as the buffer's symbols.
    pub(crate) fn completion_outline(&mut self, a: OutlineAnswer) {
        self.pending_jobs = self.pending_jobs.saturating_sub(1);
        let Some((id, version)) = self.completion.symbol_asks.remove(&a.token) else {
            return;
        };
        if self.ed.buffers.get(id).is_none_or(|b| b.private) {
            return;
        }
        // Names and masks are byte ranges. Carry a late answer to the
        // live text before testing overlap, including a partially masked
        // name. If the journal cannot place it, keep it out.
        let version = a.version.unwrap_or(version);
        let (masks, key) = self.index_masks(id);
        let buf = &self.ed.buffers[id];
        let inside = |name: &std::ops::Range<usize>| {
            if masks.is_empty() {
                return false;
            }
            let Ok(range) = buf.journal().transform_range(name.clone(), version) else {
                return true;
            };
            let next = masks.partition_point(|m| m.end <= range.start);
            masks.get(next).is_some_and(|m| m.start < range.end)
        };
        // Group by borrowed name before building the shared slice. Keep
        // the first definition's order, kind and detail. A repeated name
        // grows one line list instead of copying it on every occurrence.
        struct Group {
            first: usize,
            lines: Vec<u32>,
        }
        let mut outline = a.result.unwrap_or_default();
        let mut group_by_name = HashMap::<&str, usize>::with_capacity(outline.len());
        let mut groups: Vec<Group> = Vec::with_capacity(outline.len());
        for (i, o) in outline.iter().enumerate() {
            if inside(&o.name_range) {
                continue;
            }
            match group_by_name.entry(&o.name) {
                Entry::Occupied(entry) => {
                    groups[*entry.get()].lines.push(o.line);
                }
                Entry::Vacant(entry) => {
                    entry.insert(groups.len());
                    groups.push(Group {
                        first: i,
                        lines: vec![o.line],
                    });
                }
            }
        }
        drop(group_by_name);
        let items: Rc<[Item]> = groups
            .into_iter()
            .map(|Group { first, mut lines }| {
                let o = &mut outline[first];
                lines.sort_unstable();
                lines.dedup();
                Item {
                    label: std::mem::take(&mut o.name),
                    insert: None,
                    kind: outline_kind(&o.kind),
                    detail: o.detail.take().or(Some(std::mem::take(&mut o.kind))),
                    documentation: None,
                    lines: lines.into_boxed_slice(),
                    resolve: None,
                    filled: RefCell::new(None),
                    snippet: None,
                    as_is: false,
                    reach: 0,
                    suffix: None,
                }
            })
            .collect();
        self.completion
            .symbols
            .insert(id, (version, key, items.clone()));
        let live = self
            .completion
            .session
            .as_ref()
            .is_some_and(|s| s.asks.symbols && !s.closed);
        if live {
            self.completion_answer(Answer {
                source: Source::BufferSymbols,
                buffer: Some(id),
                items,
            });
        }
    }

    /// The workspace's symbols for the word (opt-in), once per session.
    fn completion_ask_workspace(&mut self) {
        let Some(s) = self.completion.session.as_mut() else {
            return;
        };
        s.asks.workspace_due = None;
        if s.asks.workspace_asked || s.closed || matches!(s.word, WordKind::Choice { .. }) {
            return;
        }
        s.asks.workspace_asked = true;
        let (buffer, query, serial) = (s.anchor.buffer, s.typed.clone(), s.serial);
        if self.ed.buffers[buffer].private
            || !self.lsp_answers(buffer)
            || !self.caps_of(buffer).workspace_symbol
        {
            return;
        }
        self.completion.next_ask += 1;
        let token = ASK_BASE + self.completion.next_ask;
        self.completion.workspace_asks.insert(token, serial);
        self.positional_cmd(Cmd::WorkspaceSymbols {
            buffer,
            query,
            token,
        });
    }

    /// The workspace's symbols, for the session that asked — dropped
    /// when it is gone.
    pub(crate) fn completion_symbols(&mut self, token: u64, result: Result<Vec<Symbol>, String>) {
        let Some(serial) = self.completion.workspace_asks.remove(&token) else {
            return;
        };
        if self.completion.session.as_ref().map(|s| s.serial) != Some(serial) {
            return;
        }
        let mut seen = HashSet::new();
        let items: Rc<[Item]> = result
            .unwrap_or_default()
            .into_iter()
            .filter(|s| seen.insert(s.name.clone()))
            .map(|s| Item {
                kind: s
                    .kind_name
                    .as_deref()
                    .map(outline_kind)
                    .unwrap_or_else(|| symbol_kind_name(s.kind)),
                detail: s.container.or(s.detail),
                label: s.name,
                insert: None,
                documentation: None,
                lines: Box::new([]),
                resolve: None,
                filled: RefCell::new(None),
                snippet: None,
                as_is: false,
                reach: 0,
                suffix: None,
            })
            .collect();
        self.completion_answer(Answer {
            source: Source::WorkspaceSymbols,
            buffer: None,
            items,
        });
    }

    // ------------------------------------------------------ the signals

    /// The memory's signals brought up to date, where what they are read
    /// from changed: the texts of the last minutes and the searches,
    /// none of a private buffer's; the files attended lately, read from
    /// the ring every few seconds at most.
    fn completion_note_signals(&mut self) {
        let sig = &mut self.completion.signals;
        let mem = &self.ed.memory;
        let stale = sig
            .texts_read
            .is_none_or(|t| t.elapsed() > Duration::from_secs(30));
        if sig.memory_version != Some(mem.version) || stale {
            sig.memory_version = Some(mem.version);
            sig.texts_read = Some(Instant::now());
            sig.texts.clear();
            for m in mem.moments().iter().rev() {
                if m.secret || m.at.elapsed() > RECENT_TEXT {
                    continue;
                }
                // The first 64 KiB, cut where a character starts.
                let mut end = m.text.len().min(64 << 10);
                while !m.text.is_char_boundary(end) {
                    end -= 1;
                }
                for w in words::words_of(&m.text[..end], 3) {
                    sig.texts.insert(w.text);
                }
            }
        }
        let searches = &self.ed.search_history;
        let seen = (searches.len(), searches.last().cloned());
        if sig.searches_seen.as_ref() != Some(&seen) {
            sig.searches_seen = Some(seen);
            sig.searched.clear();
            for s in searches.iter().rev().take(RECENT_SEARCHES) {
                for w in words::words_of(s, 1) {
                    sig.searched.insert(w.text);
                }
            }
        }
        let due = !sig.attended_asked
            && sig
                .attended_read
                .is_none_or(|t| t.elapsed() > ATTENDED_EVERY);
        if due {
            self.completion_read_store(None, true);
        }
    }

    /// The state db read for completion off the key path: a workspace's
    /// accepted candidates, the ring's newest rows, or both — on an io
    /// job over a read-only connection of its own; at once in a test
    /// (`jobs_inline`) or for a store with no file.
    fn completion_read_store(&mut self, accepts: Option<String>, recent: bool) {
        let Some(store) = self.store.clone() else {
            return;
        };
        if let Some(ws) = &accepts {
            self.completion.frecency.asked = Some(ws.clone());
        }
        if recent {
            self.completion.signals.attended_asked = true;
        }
        let workspace = accepts.clone().unwrap_or_default();
        let read = move |s: &kawoosh_systems::store::Store| {
            (
                accepts.as_deref().map(|ws| s.completion_accepts(ws)),
                recent.then(|| s.recent(RECENT_ROWS)),
            )
        };
        match self.store_path.clone().filter(|_| !self.jobs_inline) {
            Some(path) => {
                self.pending_jobs += 1;
                self.io.run("completion store", move || {
                    let (accepts, recent) =
                        match kawoosh_systems::store::Store::open_read_only(&path) {
                            Ok(s) => read(&s),
                            Err(e) => {
                                log::warn!("state db: completion: {e}");
                                (None, None)
                            }
                        };
                    IoMsg::CompletionStore {
                        workspace,
                        accepts,
                        recent,
                    }
                });
            }
            None => {
                let (accepts, recent) = read(&store);
                self.completion_store_read(workspace, accepts, recent);
            }
        }
    }

    /// What the state db said: the workspace's frecency, the files
    /// attended lately (the ring's rows with the ones not flushed yet);
    /// the live session ranked again with them, its selection kept.
    pub(crate) fn completion_store_read(
        &mut self,
        workspace: String,
        accepts: Option<Vec<(String, f64, i64)>>,
        recent: Option<Vec<kawoosh_systems::store::RingRow>>,
    ) {
        if let Some(rows) = accepts
            && self.completion.frecency.asked.as_deref() == Some(workspace.as_str())
        {
            self.completion.frecency.load(workspace, rows);
        }
        if let Some(rows) = recent {
            let ws = self.moments.workspace().to_string();
            let mut ring = self.moments.pending_ring();
            ring.reverse();
            let attended: HashSet<BufferId> = ring
                .iter()
                .chain(rows.iter())
                .filter(|r| r.key.workspace == ws && r.key.kind != "text")
                .take(ATTENDED_ROWS)
                .filter_map(|r| self.buffer_of_subject(&r.key))
                .collect();
            let sig = &mut self.completion.signals;
            sig.attended = attended;
            sig.attended_read = Some(Instant::now());
            sig.attended_asked = false;
        }
        if self.completion.session.is_some() {
            self.completion_rank(None);
        }
    }

    /// The workspace's frecency asked for once the workspace is known
    /// and not yet read: from the frame, not at a key.
    fn completion_frecency_due(&mut self) {
        if self.store.is_none() {
            return;
        }
        let ws = self.moments.workspace();
        if self.completion.frecency.asked.as_deref() != Some(ws) {
            let ws = ws.to_string();
            self.completion_read_store(Some(ws), false);
        }
    }

    /// `text` accepted in `buffer`: once more in the workspace's
    /// frecency now, written with the memory's next flush. Not from a
    /// private buffer, nor a masked word.
    fn completion_remember(&mut self, buffer: BufferId, text: &str) {
        if self.ed.buffers.get(buffer).is_none_or(|b| b.private)
            || is_masked(&self.completion.masked, text)
        {
            return;
        }
        let ws = self.moments.workspace().to_string();
        if self.completion.frecency.workspace.as_deref() != Some(ws.as_str()) {
            self.completion.frecency.workspace = Some(ws.clone());
        }
        let now = kawoosh_systems::store::now();
        let score = self.completion.frecency.bump(text, now);
        if self.store.is_some() {
            self.completion
                .pending_accepts
                .push((ws, text.to_string(), score, now));
            self.moments.note_pending();
        }
    }

    /// The accepted candidates since the last flush into the state db,
    /// in one transaction; kept for the next when it was busy.
    pub(crate) fn flush_completion_accepts(&mut self, store: &kawoosh_systems::store::Store) {
        if self.completion.pending_accepts.is_empty() {
            return;
        }
        match store.set_completion_accepts(&self.completion.pending_accepts) {
            Ok(()) => self.completion.pending_accepts.clear(),
            Err(e) => log::warn!("state db: completion: {e}"),
        }
    }

    // ----------------------------------------------------------- showing

    /// What `view` draws of the completion this frame (Decision 2):
    /// the selected candidate's rest as a ghost where `completion.ghost`
    /// allows it — `endline` only with nothing after the caret — and it
    /// continues the word; the popup where `completion.popup` says —
    /// `always`, or in a `fallback` look wherever no ghost is drawn (a
    /// fuzzy-only match, mid-line, the ghost off), and then for the rest
    /// of the word. Nothing is allocated: the ghost borrows its answer.
    pub(crate) fn completion_display(&self, view: ViewId) -> Option<Display> {
        let s = self.completion.session.as_ref()?;
        if s.view != view || s.closed || self.focused_view() != Some(view) {
            return None;
        }
        if self.pane_mode() != Mode::Insert {
            return None;
        }
        let r = s.ranking.get(s.selected?)?;
        let caret = self.ed.views[view].sels.primary().head;
        if caret != s.anchor.start + s.typed.len() {
            return None;
        }
        // A choice field's options are a popup whatever the look says
        // (Decision 7): no ghost could offer them.
        if matches!(s.word, WordKind::Choice { .. }) {
            return Some(Display {
                ghost: None,
                popup: true,
            });
        }
        let at_end = at_line_end(&self.ed.buffers[s.anchor.buffer], caret);
        let ghost_ok = r.continues
            && match self.completion_ghost_axis(view) {
                GhostAxis::Never => false,
                GhostAxis::Endline => at_end,
                GhostAxis::Always => true,
            };
        let axis = self.completion_popup_axis(view);
        let popup = match axis {
            PopupAxis::Always => true,
            PopupAxis::Never => false,
            PopupAxis::Fallback => s.popup_up.get() || !ghost_ok,
        };
        if popup && axis == PopupAxis::Fallback {
            s.popup_up.set(true);
        }
        // A fallback's popup is in place of the ghost, not beside it.
        let ghost = (ghost_ok && !(popup && axis == PopupAxis::Fallback)).then(|| Ghost {
            items: s.answers[r.answer as usize].items.clone(),
            item: r.item as usize,
            from: s.typed.len(),
        });
        Some(Display { ghost, popup })
    }

    /// The ghost `view` draws this frame, if any.
    pub(crate) fn completion_ghost(&self, view: ViewId) -> Option<Ghost> {
        self.completion_display(view).and_then(|d| d.ghost)
    }

    /// `completion.popup` for `view`.
    fn completion_popup_axis(&self, view: ViewId) -> PopupAxis {
        match self.completion_word(view, "completion.popup").as_deref() {
            Some("always") => PopupAxis::Always,
            Some("never") => PopupAxis::Never,
            _ => PopupAxis::Fallback,
        }
    }

    /// The ghost the focused pane would draw, as text: for a test.
    pub fn completion_ghost_text(&self) -> Option<String> {
        let v = self.focused_view()?;
        self.completion_ghost(v).map(|g| g.text().to_string())
    }

    /// Whether the focused pane shows the popup this frame: for a test.
    pub fn completion_popup_on(&self) -> bool {
        self.focused_view()
            .and_then(|v| self.completion_display(v))
            .is_some_and(|d| d.popup)
    }

    /// The popup's rows for `view`, built for the rows on show alone
    /// and again only once the ranking or the selection changed
    /// (Decision 6): each its kind's icon, its label with the typed
    /// word's letters lit, its detail. None where no popup is drawn.
    pub(crate) fn completion_popup(&mut self, view: ViewId) -> Option<Rc<Popup>> {
        if !self.completion_display(view)?.popup {
            return None;
        }
        let s = self.completion.session.as_ref()?;
        if let Some((g, p)) = &*s.rows.borrow()
            && *g == s.changes
        {
            return Some(p.clone());
        }
        let max = self.completion_max_items(view);
        let end = (s.top + max).min(s.sorted.max(s.selected.map_or(0, |i| i + 1)));
        let end = end.min(s.ranking.len());
        let fuzzy = self
            .completion_value(view, "completion.fuzzy")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let mut matcher = (fuzzy && !s.typed.is_empty()).then(|| Single::new(&s.typed));
        // Masked as the panel is: what the rules mask in the buffer
        // being completed, and any word inside a mask of an open buffer.
        let (path, language) = self
            .ed
            .buffers
            .get(s.anchor.buffer)
            .map(|b| (b.path.clone(), b.language.to_string()))
            .unwrap_or_default();
        self.sync_secret_rules();
        let s = self.completion.session.as_ref()?;
        let rules = &self.secrets.rules;
        let masked = &self.completion.masked;
        let mask = |t: &str| mask_words(masked, &rules.mask_text(path.as_deref(), &language, t));
        let rows = s.ranking[s.top.min(end)..end]
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let item = &s.answers[r.answer as usize].items[r.item as usize];
                let lit = match matcher.as_mut() {
                    Some(m) => m.positions(&item.label).unwrap_or_default(),
                    // By the word's beginning: its letters.
                    None => item
                        .label
                        .char_indices()
                        .take(s.typed.chars().count())
                        .map(|(b, _)| b)
                        .collect(),
                };
                let detail = item
                    .detail
                    .as_deref()
                    .and_then(|d| d.lines().map(str::trim).find(|l| !l.is_empty()))
                    .map(mask);
                let label = mask(&item.label);
                // A label masked is no longer the text the match lit.
                let lit = if label == item.label { lit } else { Vec::new() };
                Row {
                    icon: crate::icons::kind_icon(item.kind),
                    label,
                    lit,
                    detail,
                    selected: s.selected == Some(s.top + i),
                }
            })
            .collect();
        let p = Rc::new(Popup {
            rows,
            top: s.top,
            count: s.ranking.len(),
            width: Cell::new(None),
        });
        *s.rows.borrow_mut() = Some((s.changes, p.clone()));
        Some(p)
    }

    /// `completion.max_items` for `view`.
    fn completion_max_items(&self, view: ViewId) -> usize {
        self.completion_value(view, "completion.max_items")
            .and_then(|v| v.as_int())
            .unwrap_or(10)
            .max(1) as usize
    }

    /// Whether a completion is on show where the keys are: the
    /// `completion` fact, its keys' place. A ghost or a popup the pane
    /// did not draw (a rendered markdown row draws neither) is not on
    /// show.
    pub(crate) fn completion_on_show(&self) -> bool {
        let Some(d) = self.focused_view().and_then(|v| self.completion_display(v)) else {
            return false;
        };
        (self.ghost_shown && d.ghost.is_some()) || (self.popup_shown && d.popup)
    }

    /// The fact said as it stands, before a key is looked up.
    pub(crate) fn sync_completion_fact(&mut self) {
        let snippet = self.snippet_on();
        self.ed.fact(crate::snippet::FACT, snippet);
        let on = self.completion_on_show();
        self.ed.fact(FACT, on);
        let signature = self.signature_on_show();
        self.ed.fact(crate::signature::FACT, signature);
        let docs = self.docs_fact();
        self.ed.fact(DOCS_FACT, docs);
    }

    /// The `completion_docs` fact: the panel's scroll keys, whichever it
    /// holds, while it is on show with a completion or alone.
    pub(crate) fn docs_fact(&self) -> bool {
        (self.completion_on_show() || self.signature_on_show()) && self.panel_on_show()
    }

    // ------------------------------------------------------- the panel

    /// `completion.docs` for `view`: how long a selection waits before
    /// its documentation shows, none for `false` (`completion docs`
    /// alone shows it).
    fn completion_docs_delay(&self, view: ViewId) -> Option<Duration> {
        match self.completion_value(view, "completion.docs") {
            Some(Setting::Bool(false)) => None,
            Some(v) => Some(Duration::from_millis(
                v.as_int().unwrap_or(200).max(0) as u64
            )),
            None => Some(Duration::from_millis(200)),
        }
    }

    /// The selected candidate, by where it came from and what it puts.
    fn completion_selected_id(&self) -> Option<(Source, &str)> {
        let s = self.completion.session.as_ref()?;
        let r = s.ranking.get(s.selected?)?;
        let a = &s.answers[r.answer as usize];
        Some((a.source, a.items[r.item as usize].text()))
    }

    /// Once a frame: the panel follows the selection — a new one waits
    /// `completion.docs` ms (none once `completion docs` pinned it),
    /// then shows what its candidate has, asking its server for the rest
    /// (`completionItem/resolve`) for it alone.
    fn completion_docs_follow(&mut self) {
        let Some(view) = self.completion.session.as_ref().map(|s| s.view) else {
            return;
        };
        // Only a selection on show — a ghost or the popup — has a panel
        // to follow it: with neither, nothing is asked of the server.
        let on = self
            .completion_display(view)
            .is_some_and(|d| d.ghost.is_some() || d.popup);
        let same = {
            let s = self.completion.session.as_ref().unwrap();
            let id = on.then(|| self.completion_selected_id()).flatten();
            match (&s.docs.about, id) {
                (Some((src, t)), Some((src2, t2))) => *src == src2 && t == t2,
                (None, None) => true,
                _ => false,
            }
        };
        let now = Instant::now();
        if !same {
            let id = on
                .then(|| self.completion_selected_id())
                .flatten()
                .map(|(src, t)| (src, t.to_string()));
            let delay = self.completion_docs_delay(view);
            let s = self.completion.session.as_mut().unwrap();
            // Pinned for the word: kept through a frame with nothing on
            // show (a landing between keys), until asked away.
            let pinned = s.docs.pinned;
            let due = if pinned {
                Some(now)
            } else {
                delay.map(|d| now + d)
            };
            s.docs = Docs {
                due: id.as_ref().and(due),
                about: id,
                pinned,
                ..Docs::default()
            };
            if let Some(due) = s.docs.due {
                self.completion.alarm.set(due);
            }
        }
        let s = self.completion.session.as_mut().unwrap();
        if s.docs.due.is_some_and(|d| now >= d) {
            s.docs.due = None;
            self.completion_docs_show();
        }
    }

    /// The panel shown for the selection: what its candidate has — the
    /// server's documentation sent with it, or filled in before — else
    /// its server asked for it, once.
    fn completion_docs_show(&mut self) {
        let Some((src, text)) = self
            .completion_selected_id()
            .map(|(s, t)| (s, t.to_string()))
        else {
            return;
        };
        let s = self.completion.session.as_mut().unwrap();
        s.docs.about = Some((src, text));
        s.docs.due = None;
        s.docs.shown = true;
        let r = s.ranking[s.selected.unwrap()];
        let item = &s.answers[r.answer as usize].items[r.item as usize];
        let ask = item
            .resolve
            .clone()
            .filter(|_| item.filled.borrow().is_none() && item.documentation.is_none());
        match ask {
            Some(resolve) => {
                // Asked already — before a walk away and back — and not
                // answered yet: its answer shows it.
                let items = s.answers[r.answer as usize].items.clone();
                let pending = s
                    .resolving
                    .iter()
                    .find(|(_, (i, at))| Rc::ptr_eq(i, &items) && *at == r.item)
                    .map(|(t, _)| *t);
                if let Some(t) = pending {
                    s.docs.asking = Some(t);
                    return;
                }
                self.completion.next_resolve += 1;
                let token = self.completion.next_resolve;
                self.completion.resolves += 1;
                let s = self.completion.session.as_mut().unwrap();
                s.docs.asking = Some(token);
                s.resolving.insert(token, (items, r.item));
                let buffer = s.anchor.buffer;
                self.positional_cmd(Cmd::Resolve {
                    buffer,
                    token,
                    resolve,
                });
            }
            None => self.completion_build_panel(),
        }
    }

    /// A candidate filled in by its server: kept on the item it was
    /// asked for — whatever is selected when the answer lands, a key
    /// having moved the selection in the frame it arrives — and the
    /// panel built when that item is the one on show.
    pub fn completion_resolved(
        &mut self,
        token: u64,
        detail: Option<String>,
        documentation: Option<String>,
    ) {
        // The picker's asks are answered whatever became of the session.
        if let Some(asks) = self.completion.lua_resolves.remove(&token)
            && let Some(rt) = self.scripting.rt.clone()
        {
            let (d, doc) = (detail.as_deref(), documentation.as_deref());
            for t in asks {
                rt.candidate_resolved(t, Ok((d, doc)));
            }
            self.drain_lua();
        }
        let Some(s) = self.completion.session.as_mut() else {
            return;
        };
        let Some((items, at)) = s.resolving.remove(&token) else {
            return;
        };
        if let Some(item) = items.get(at as usize) {
            *item.filled.borrow_mut() = Some(Box::new(Filled {
                detail,
                documentation,
            }));
        }
        if s.docs.asking == Some(token) {
            s.docs.asking = None;
        }
        let on_it = s.selected.and_then(|i| s.ranking.get(i)).is_some_and(|r| {
            Rc::ptr_eq(&s.answers[r.answer as usize].items, &items) && r.item == at
        });
        if on_it && s.docs.shown {
            self.completion_build_panel();
        }
    }

    /// The panel's text for the selection, built once as it lands: its
    /// detail over its documentation, the fences of a code block left
    /// out, and every text masked — what the rules mask in the buffer
    /// being completed, and any word inside a mask of an open buffer
    /// (secrets.md Decision 9) — so no frame draws a secret.
    fn completion_build_panel(&mut self) {
        let Some(s) = self.completion.session.as_ref() else {
            return;
        };
        let Some(r) = s.selected.and_then(|i| s.ranking.get(i)) else {
            return;
        };
        let item = &s.answers[r.answer as usize].items[r.item as usize];
        let Filled {
            detail,
            documentation: docs,
        } = item.information();
        let buffer = s.anchor.buffer;
        let body: String = docs
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim_start().starts_with("```"))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        let head = detail
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty());
        // A detail alone is the row's already: no panel for it.
        if body.is_empty() {
            self.completion.session.as_mut().unwrap().docs.panel = None;
            return;
        }
        let (path, language) = self
            .ed
            .buffers
            .get(buffer)
            .map(|b| (b.path.clone(), b.language.to_string()))
            .unwrap_or_default();
        let mask = |k: &mut Kawoosh, t: &str| {
            let t = k.mask_text(path.as_deref(), &language, t);
            mask_words(&k.completion.masked, &t)
        };
        let head = head.map(|h| mask(self, &h));
        let body = mask(self, &body);
        let s = self.completion.session.as_mut().unwrap();
        s.docs.panel = Some(Rc::new(crate::completion_view::Panel {
            head,
            lit: None,
            of: None,
            body,
            scroll: Cell::new(0),
            room: Cell::new(0),
            placed_h: Cell::new(None),
        }));
    }

    /// The panel `view` draws this frame: the selection's, once shown.
    pub(crate) fn completion_panel(
        &self,
        view: ViewId,
    ) -> Option<Rc<crate::completion_view::Panel>> {
        let d = self.completion_display(view)?;
        if d.ghost.is_none() && !d.popup {
            return None;
        }
        let s = self.completion.session.as_ref()?;
        if !s.docs.shown {
            return None;
        }
        s.docs.panel.clone()
    }

    /// Whether the information panel is on show where the keys are —
    /// the documentation or a signature — drawn last frame: the
    /// `completion_docs` fact, its scroll keys' place.
    pub(crate) fn panel_on_show(&self) -> bool {
        self.panel_shown
            && self
                .focused_view()
                .is_some_and(|v| self.info_panel(v).is_some())
    }

    /// The panel's text as drawn, for a test: its head and its body —
    /// the documentation's, or a signature's.
    pub fn completion_panel_text(&self) -> Option<(Option<String>, String)> {
        let v = self.focused_view()?;
        self.info_panel(v)
            .map(|(p, _)| (p.head.clone(), p.body.clone()))
    }

    /// `completion docs`: the panel for the selection now, whatever
    /// `completion.docs` says; again, put away.
    fn completion_docs(&mut self) {
        let Some(s) = self.completion.session.as_mut() else {
            self.ed.message = "no completion".into();
            return;
        };
        if s.docs.shown {
            s.docs.shown = false;
            s.docs.pinned = false;
            s.docs.due = None;
            return;
        }
        s.docs.pinned = true;
        self.completion_docs_show();
    }

    /// `completion docs down` / `up`: the panel scrolled half its height.
    fn completion_docs_scroll(&mut self, down: bool) {
        let Some((p, _)) = self.focused_view().and_then(|v| self.info_panel(v)) else {
            return;
        };
        let step = (crate::completion_view::PANEL_LINES / 2.0) as usize;
        let at = p.scroll.get();
        p.scroll.set(if down {
            (at + step).min(p.room.get())
        } else {
            at.saturating_sub(step)
        });
    }

    // -------------------------------------------------------------- keys

    /// `completion accept`: the selected candidate into the text — its
    /// rest typed in where it continues the word (at every caret), the
    /// word replaced by it where it matched otherwise (a fuzzy match,
    /// another case).
    fn completion_accept(&mut self) {
        let Some(s) = &self.completion.session else {
            self.ed.message = "no completion".into();
            return;
        };
        let (view, buffer, word, start) = (s.view, s.anchor.buffer, s.word, s.anchor.start);
        let on_show = self
            .completion_display(view)
            .is_some_and(|d| d.ghost.is_some() || d.popup);
        if !on_show {
            self.ed.message = "no candidate to accept".into();
            return;
        }
        let s = self.completion.session.as_ref().unwrap();
        let Some(r) = s.selected.and_then(|i| s.ranking.get(i)).copied() else {
            self.ed.message = "no candidate to accept".into();
            return;
        };
        let item = &s.answers[r.answer as usize].items[r.item as usize];
        let text = item.text().to_string();
        // Before the word too, where its server's edit starts there.
        let start = start - item.reach;
        let call = item.called() && self.callable_args(view);
        // A call's brackets are put after its name, not a snippet's.
        let (snippet, as_is) = match call {
            true => (None, false),
            false => (item.snippet.clone(), item.as_is),
        };
        let typed_len = s.typed.len();
        let caret = self.ed.views[view].sels.primary().head;
        let has_suffix = item.suffix.is_some();
        let Some(end) = item.edit_end(&self.ed.buffers[buffer], caret) else {
            self.ed.message = "completion text changed".into();
            self.completion.session = None;
            return;
        };
        self.completion.session = None;
        if let WordKind::Choice { .. } = word {
            self.snippet_choose(&text);
            return;
        }
        if let Some(body) = snippet {
            // In place of the word typed: at every caret where it
            // continues the word, else at the primary one.
            let sels = &self.ed.views[view].sels;
            let ranges: Vec<std::ops::Range<usize>> = if r.continues {
                // Each caret's own word, measured there: another caret's
                // may be shorter (`self.ba` beside `xyzba`).
                let buf = &self.ed.buffers[buffer];
                let primary = sels.primary().head;
                let mut words: Vec<std::ops::Range<usize>> = sels
                    .iter()
                    .map(|s| {
                        let h = s.head;
                        if h == primary {
                            return start..end.max(start);
                        }
                        let ls = buf.line_start(buf.line_of(h));
                        ls + ident_start(&buf.slice(ls..h))..h
                    })
                    .collect();
                words.sort_by_key(|r| (r.start, r.end));
                words
            } else {
                std::iter::once(start..end.max(start)).collect()
            };
            if self.snippet_accept(view, buffer, &ranges, &body, as_is) {
                self.completion_remember(buffer, &text);
            }
            return;
        }
        if has_suffix {
            if !self.replace_completion(view, start, end, &text, r.continues.then_some(typed_len)) {
                return;
            }
        } else if r.continues {
            self.ed.insert_text(view, &text[typed_len..]);
        } else {
            let caret = self.ed.views[view].sels.primary().head;
            self.ed
                .apply_edits(buffer, &[(start..caret.max(start), text.clone())]);
        }
        self.completion_remember(buffer, &text);
        self.follow_caret = true;
        if call {
            self.signature_call(view, buffer, r.continues);
        }
        // A directory asks again, for what is in it.
        if word == WordKind::Path && text.ends_with('/') {
            self.completion_start(view, false, false);
        }
    }

    /// `completion next` / `prev`: beside the popup every candidate, in
    /// the ghost-only look the next a ghost can show.
    fn completion_step(&mut self, forward: bool) {
        let Some(view) = self.completion.session.as_ref().map(|s| s.view) else {
            self.ed.message = "no completion".into();
            return;
        };
        let display = self.completion_display(view);
        let axis = self.completion_popup_axis(view);
        let max = self.completion_max_items(view);
        // In a fallback look the popup is the way to what a ghost cannot
        // show: a walk from the ghost onto a fuzzy-only match brings it.
        let all = display.as_ref().is_some_and(|d| d.popup) || axis != PopupAxis::Never;
        let s = self.completion.session.as_mut().unwrap();
        s.step(forward, all);
        s.keep_in_view(max);
    }

    /// `completion close`: nothing shown, and nothing asked again by
    /// typing on in the word.
    fn completion_close(&mut self) {
        if let Some(s) = self.completion.session.as_mut() {
            s.closed = true;
            s.ranking.clear();
            s.sorted = 0;
            s.selected = None;
            s.changes += 1;
            s.docs = Docs::default();
        }
    }

    /// `lsp complete`: a session asked for at the caret, whatever
    /// `completion.trigger` says but `off`.
    pub(crate) fn completion_ask(&mut self) {
        if self.pane_mode() != Mode::Insert {
            return;
        }
        if let Some(v) = self.focused_view() {
            self.completion_start(v, true, false);
        }
    }

    // ------------------------------------------------- the candidates picker

    /// The live session's candidates in rank order, with the typed word
    /// and the selected one's place among them — the candidates
    /// picker's list, each by its answer and its place in it. None with
    /// nothing to list.
    pub(crate) fn completion_list(&mut self) -> Option<(String, Vec<Listed>, usize)> {
        let s = self.completion.session.as_mut()?;
        if s.closed {
            return None;
        }
        let selected = s.selected_item().map(|i| i.text().to_string());
        let typed = s.typed.clone();
        let items = s.ranked();
        if items.is_empty() {
            return None;
        }
        let at = selected
            .and_then(|t| items.iter().position(|(a, i)| a[*i as usize].text() == t))
            .unwrap_or(0);
        Some((typed, items, at))
    }

    /// `kawoosh.lsp.resolve(N, fn)`: the picker's candidate N as its
    /// server fills it in — what it has at once, else its server asked
    /// (`completionItem/resolve`), once however many wait on it.
    pub(crate) fn resolve_candidate(&mut self, lua_token: u64, n: usize) {
        let Some(rt) = self.scripting.rt.clone() else {
            return;
        };
        let Some((items, at)) = self.completion.picked.get(n.wrapping_sub(1)).cloned() else {
            rt.candidate_resolved(lua_token, Err(format!("no candidate {n}")));
            return;
        };
        let item = &items[at as usize];
        let ask = item
            .resolve
            .clone()
            .filter(|_| item.filled.borrow().is_none() && item.documentation.is_none());
        let (Some(resolve), Some(s)) = (ask, self.completion.session.as_mut()) else {
            let Filled {
                detail,
                documentation: docs,
            } = item.information();
            rt.candidate_resolved(lua_token, Ok((detail.as_deref(), docs.as_deref())));
            return;
        };
        // Asked already — by the popup, or the picker before — its
        // answer answers this too.
        let pending = s
            .resolving
            .iter()
            .find(|(_, (i, a))| Rc::ptr_eq(i, &items) && *a == at)
            .map(|(t, _)| *t);
        if let Some(t) = pending {
            self.completion
                .lua_resolves
                .entry(t)
                .or_default()
                .push(lua_token);
            return;
        }
        let buffer = s.anchor.buffer;
        self.completion.next_resolve += 1;
        let token = self.completion.next_resolve;
        self.completion.resolves += 1;
        let s = self.completion.session.as_mut().unwrap();
        s.resolving.insert(token, (items, at));
        self.completion.lua_resolves.insert(token, vec![lua_token]);
        self.positional_cmd(Cmd::Resolve {
            buffer,
            token,
            resolve,
        });
    }

    /// A server range past the caret applies only to the primary word.
    /// Secondary carets still get the continuation they would normally take.
    fn replace_completion(
        &mut self,
        view: ViewId,
        start: usize,
        end: usize,
        text: &str,
        continued: Option<usize>,
    ) -> bool {
        // The LSP range can end between a base and a combining mark.
        // Apply the exact scalar range and only then align the caret.
        let buffer = self.ed.views[view].buffer;
        let sels = &self.ed.views[view].sels;
        let primary = sels.primary;
        let mut edits = vec![(start..end, text.to_owned())];
        if let Some(n) = continued {
            for (i, s) in sels.iter().enumerate() {
                if i != primary {
                    edits.push((s.head..s.head, text[n..].to_owned()));
                }
            }
        }
        let Some(starts) = self.ed.apply_edits_at(buffer, &edits) else {
            return false;
        };
        let buf = &self.ed.buffers[buffer];
        let at = starts[0] + text.len();
        let at = if buf.floor_char(at) == at {
            at
        } else {
            buf.next_char(at)
        };
        let sels = &mut self.ed.views[view].sels;
        sels.items[sels.primary] = kawoosh_editor::Selection::point(at);
        sels.normalize();
        true
    }

    /// Use the exact ranked item the picker displayed. Another source
    /// offering the same text can have a different replacement range.
    pub(crate) fn completion_take(&mut self, taken: &Item, view: Option<ViewId>) -> bool {
        let text = taken.text();
        let Some(s) = self.completion.session.take() else {
            self.ed.message = "the completion is gone".into();
            return false;
        };
        let (buffer, start) = (s.anchor.buffer, s.anchor.start);
        let target = view
            .filter(|v| self.ed.views.get(*v).is_some_and(|v| v.buffer == buffer))
            .or_else(|| {
                self.ed
                    .views
                    .iter()
                    .find(|(_, v)| v.buffer == buffer)
                    .map(|(k, _)| k)
            });
        let Some(v) = target else {
            self.ed.message = "the buffer being completed is not on show".into();
            return false;
        };
        let caret = self.ed.views[v].sels.primary().head;
        if let WordKind::Choice { .. } = s.word {
            self.snippet_choose(text);
            return true;
        }
        let Some(start) = start.checked_sub(taken.reach) else {
            return false;
        };
        let Some(end) = taken.edit_end(&self.ed.buffers[buffer], caret) else {
            self.ed.message = "completion text changed".into();
            return false;
        };
        let call = taken.called() && self.callable_args(v);
        if !call && let Some(body) = &taken.snippet {
            let as_is = taken.as_is;
            let put =
                self.snippet_accept(v, buffer, std::slice::from_ref(&(start..end)), body, as_is);
            if put {
                self.completion_remember(buffer, text);
            }
            return put;
        }
        if taken.suffix.is_some() {
            if !self.replace_completion(v, start, end, text, None) {
                return false;
            }
        } else {
            self.ed
                .apply_edits(buffer, &[(start..end, text.to_string())]);
        }
        self.completion_remember(buffer, text);
        self.follow_caret = true;
        if call {
            self.signature_call(v, buffer, false);
        }
        true
    }

    /// A choice field's options offered at `field` in `view`: a session
    /// of its own, its popup up at once (Decision 7).
    pub(crate) fn completion_choices(
        &mut self,
        view: ViewId,
        field: std::ops::Range<usize>,
        options: &[String],
    ) {
        self.completion.session = None;
        let Some(buffer) = self.ed.views.get(view).map(|v| v.buffer) else {
            return;
        };
        let buf = &self.ed.buffers[buffer];
        let items: Rc<[Item]> = options
            .iter()
            .map(|o| Item {
                label: o.clone(),
                insert: None,
                kind: "value",
                detail: None,
                documentation: None,
                lines: Box::new([]),
                resolve: None,
                filled: RefCell::new(None),
                snippet: None,
                as_is: false,
                reach: 0,
                suffix: None,
            })
            .collect();
        let caret = self.ed.views[view].sels.primary().head;
        self.completion.next_serial += 1;
        self.completion.session = Some(Session {
            serial: self.completion.next_serial,
            anchor: Anchor {
                buffer,
                start: field.start,
                version: buf.version(),
            },
            view,
            word: WordKind::Choice { fresh: true },
            dir: None,
            typed: buf.slice(field.clone()),
            manual: true,
            closed: false,
            seen: (buf.version(), buf.len(), caret),
            caret_line: buf.line_of(field.start) as u32,
            answers: vec![Answer {
                source: Source::Snippets,
                buffer: None,
                items,
            }],
            ranking: Vec::new(),
            sorted: 0,
            selected: None,
            chosen: false,
            walking: false,
            asks: Asks::default(),
            changes: 0,
            top: 0,
            window: 10,
            popup_up: Cell::new(true),
            rows: RefCell::new(None),
            docs: Docs::default(),
            resolving: HashMap::new(),
        });
        self.completion_refresh_indexes();
    }
}

/// The completion's commands; their keys are local to the `completion`
/// fact (editor/src/commands.rs).
pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("completion accept")
                .when(&[FACT])
                .doc("the completion's candidate into the text"),
            |k, _| k.completion_accept(),
        ),
        cmd(
            Spec::new("completion next")
                .when(&[FACT])
                .doc("the completion's next candidate"),
            |k, _| k.completion_step(true),
        ),
        cmd(
            Spec::new("completion prev")
                .when(&[FACT])
                .doc("the completion's previous candidate"),
            |k, _| k.completion_step(false),
        ),
        cmd(
            Spec::new("completion close")
                .when(&[FACT])
                .doc("the completion closed; typing on in the word asks nothing"),
            |k, _| k.completion_close(),
        ),
        cmd(
            Spec::new("completion docs").when(&[FACT]).doc(
                "the selected candidate's documentation beside the completion now; again, put away",
            ),
            |k, _| k.completion_docs(),
        ),
        cmd(
            Spec::new("completion docs down")
                .when(&[DOCS_FACT])
                .doc("the completion's documentation scrolled down half its height"),
            |k, _| k.completion_docs_scroll(true),
        ),
        cmd(
            Spec::new("completion docs up")
                .when(&[DOCS_FACT])
                .doc("the completion's documentation scrolled up half its height"),
            |k, _| k.completion_docs_scroll(false),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_edit_is_lined_up_with_the_word() {
        use std::cmp::Ordering;
        let item = |insert: &str, snippet: Option<&str>| CompletionItem {
            label: "x".into(),
            insert: insert.into(),
            snippet: snippet.map(str::to_string),
            as_is: false,
            edit_start: None,
            edit_end: None,
            kind: None,
            detail: None,
            documentation: None,
            resolve: None,
        };
        // Over the `?.` typed, putting it again: put once.
        let mut it = item("?.requestAdapter", None);
        assert_eq!(lined_up(&mut it, Ordering::Less, "?."), 0);
        assert_eq!(it.insert, "requestAdapter");
        let mut it = item("$x(a)", Some("\\$x(${1:a})"));
        assert_eq!(lined_up(&mut it, Ordering::Less, "$"), 0);
        assert_eq!(
            (&*it.insert, it.snippet.as_deref()),
            ("x(a)", Some("x(${1:a})"))
        );
        // `?.` over a `.`: the `.` replaced too.
        let mut it = item("?.x", None);
        assert_eq!(lined_up(&mut it, Ordering::Less, "."), 1);
        assert_eq!(it.insert, "?.x");
        // Inside the word: its head put again.
        let mut it = item("bar()", Some("bar($0)"));
        assert_eq!(lined_up(&mut it, Ordering::Greater, "$foo_"), 0);
        assert_eq!(
            (&*it.insert, it.snippet.as_deref()),
            ("$foo_bar()", Some("\\$foo_bar($0)"))
        );
        // A column inside a character, or past the text, is no place.
        assert_eq!(utf16_byte("a😀b", 3), Some(5));
        assert_eq!(utf16_byte("a😀b", 2), None);
        assert_eq!(utf16_byte("ab", 2), Some(2));
        assert_eq!(utf16_byte("ab", 3), None);
    }

    #[test]
    fn a_path_before_the_caret_names_its_directory() {
        assert_eq!(
            path_context("let p = \"./src/ma", false),
            Some(("./src/".into(), 15))
        );
        assert_eq!(path_context("see ../", false), Some(("../".into(), 7)));
        assert_eq!(path_context("~/pro", false), Some(("~/".into(), 2)));
        assert_eq!(
            path_context("~/projects/k", false),
            Some(("~/projects/".into(), 11))
        );
        assert_eq!(path_context("/etc/ho", false), Some(("/etc/".into(), 5)));
        // Division and a comment ask nothing unless asked for.
        assert_eq!(path_context("a = b /", false), None);
        assert_eq!(path_context("// note", false), None);
        assert_eq!(path_context("a = b /", true), Some(("/".into(), 7)));
        // A relative path not marked as one is a word with a slash.
        assert_eq!(path_context("src/ma", false), None);
    }

    #[test]
    fn nearness_buckets_by_powers_of_two_of_lines() {
        let s = Signals::default();
        let b = BufferId::default();
        let item = |lines: &[u32]| Item {
            label: "x".into(),
            insert: None,
            kind: "word",
            detail: None,
            documentation: None,
            lines: lines.into(),
            resolve: None,
            filled: RefCell::new(None),
            snippet: None,
            as_is: false,
            reach: 0,
            suffix: None,
        };
        let a = Answer {
            source: Source::BufferWords,
            buffer: Some(b),
            items: Rc::new([]),
        };
        assert_eq!(near(&a, &item(&[10]), b, 10, &s), 1);
        assert_eq!(near(&a, &item(&[3, 12]), b, 10, &s), 2);
        assert_eq!(near(&a, &item(&[100]), b, 10, &s), 7);
        assert!(near(&a, &item(&[11]), b, 10, &s) < near(&a, &item(&[30]), b, 10, &s));
    }

    #[test]
    fn the_match_ranks_first_then_the_source_then_frecency() {
        let config = Config {
            trigger: Trigger::Typing,
            ghost: GhostAxis::Endline,
            popup: PopupAxis::Fallback,
            sources: vec![Source::Lsp, Source::BufferWords],
            fuzzy: true,
            max_items: 2,
            min_length: 3,
        };
        let item = |t: &str| Item {
            label: t.into(),
            insert: None,
            kind: "word",
            detail: None,
            documentation: None,
            lines: Box::new([]),
            resolve: None,
            filled: RefCell::new(None),
            snippet: None,
            as_is: false,
            reach: 0,
            suffix: None,
        };
        let mut s = Session {
            serial: 1,
            anchor: Anchor {
                buffer: BufferId::default(),
                start: 0,
                version: Version::INITIAL,
            },
            view: ViewId::default(),
            word: WordKind::Ident,
            dir: None,
            typed: "he".into(),
            manual: false,
            closed: false,
            seen: (Version::INITIAL, 0, 0),
            caret_line: 0,
            answers: vec![
                Answer {
                    source: Source::BufferWords,
                    buffer: None,
                    items: vec![item("hello"), item("thermal"), item("help")].into(),
                },
                Answer {
                    source: Source::Lsp,
                    buffer: None,
                    items: vec![item("helium"), item("help")].into(),
                },
            ],
            ranking: Vec::new(),
            sorted: 0,
            selected: None,
            chosen: false,
            walking: false,
            asks: Asks::default(),
            changes: 0,
            top: 0,
            window: 10,
            popup_up: Cell::new(false),
            rows: RefCell::new(None),
            docs: Docs::default(),
            resolving: HashMap::new(),
        };
        let mut frecency = Frecency::default();
        let signals = Signals::default();
        fn ctx<'a>(config: &'a Config, f: &'a Frecency, signals: &'a Signals) -> RankCtx<'a> {
            RankCtx {
                config,
                frecency: f,
                signals,
                masked: Box::leak(Box::default()),
                now: 1000,
            }
        }
        s.rescan_all(&ctx(&config, &frecency, &signals));
        let texts = |s: &mut Session| -> Vec<String> {
            s.ranked()
                .iter()
                .map(|(a, i)| a[*i as usize].text().to_string())
                .collect()
        };
        // The server's `help` over the buffer's, once; a word's start
        // over its middle.
        assert_eq!(texts(&mut s), ["helium", "help", "hello", "thermal"]);
        frecency.bump("hello", 1000);
        s.rescan_all(&ctx(&config, &frecency, &signals));
        assert_eq!(texts(&mut s), ["helium", "help", "hello", "thermal"]);
        frecency.bump("help", 1000);
        s.rescan_all(&ctx(&config, &frecency, &signals));
        assert_eq!(texts(&mut s), ["help", "helium", "hello", "thermal"]);
        // A longer word keeps the survivors alone.
        s.typed = "hell".into();
        s.rescan_survivors(&ctx(&config, &frecency, &signals));
        assert_eq!(texts(&mut s), ["hello"]);
        assert_eq!(s.selected_item().map(Item::text), Some("hello"));
        // `completion.fuzzy = false`: by the word's beginning alone,
        // case aside.
        let prefix = Config {
            fuzzy: false,
            popup: PopupAxis::Never,
            ..config.clone()
        };
        s.typed = "HE".into();
        s.rescan_all(&ctx(&prefix, &frecency, &signals));
        assert_eq!(texts(&mut s), ["help", "helium", "hello"]);
        assert!(
            s.selected_item().is_none(),
            "the ghost-only look: none continues `HE` as typed"
        );
        // Where a popup may show, the first is selected, a ghost or not.
        let popup = Config {
            popup: PopupAxis::Fallback,
            ..prefix.clone()
        };
        s.rescan_all(&ctx(&popup, &frecency, &signals));
        assert_eq!(s.selected_item().map(Item::text), Some("help"));
    }
}
