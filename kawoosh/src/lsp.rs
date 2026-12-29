//! The lsp system's app side (milestone 6): documents synced from the
//! buffer's version, diagnostics as a layer with their messages, `gd`,
//! `K` into a pane, and the server's half of completion — asked and
//! answered here, sessions, sources and ranking in `completion.rs`
//! (docs/design/completion.md); `<C-x>` in insert mode puts the
//! candidates in a picker to browse — kind, signature, documentation
//! as the preview (`picker.lua`'s `candidates` source) — `<CR>` there
//! taking one. `grn` renames (the prompt filled with `lsp rename WORD`),
//! `grr` lists references as a live multibuffer `]q` walks (`lists.lua`), `gra`
//! puts the code actions in a picker — searched by title, each one's
//! edit as a diff in the preview (`picker.lua`'s `actions` source) —
//! `grf` formats, `grt`
//! is the type definition, `<C-e>` the diagnostic under the caret in a
//! pane and `]d` `[d` the next and previous one. A server's edits — a
//! rename's, an action's, its own `workspace/applyEdit` — land through
//! `Editor::apply_edits`, one undo node per file.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kawoosh_doc::{Buffer, BufferId, Diagnostic, Update, Version};
use kawoosh_editor::{ArgKind, Args, Mode, Prompt, Selection, Spec, ViewId};
use kawoosh_lua::{ActionSnap, CandidateSnap};
use kawoosh_systems::io::ProcCmd;
use kawoosh_systems::lsp::{
    Caps, Cmd, CodeAction, DIAG_LAYER, Event, Location, Lsp, ServerDef, SyncText, TextEdit,
    WorkspaceEdit, offsets_of_positions,
};
use kawoosh_systems::{Alarm, WakeHandle};
use std::rc::Rc;

use crate::installers::{Attempt, Transfer};
use crate::lsp_installs::ProcessTask;
use crate::notify::{Level, Note, Show};
use crate::suggestions::Suggestion;

/// How long a buffer's text must have been still, in insert mode,
/// before a diagnostics answer for it lands. A server answers each
/// keystroke of a half-typed line with a syntax error on every line
/// after it, and the messages reflowed on every key; held until the
/// typing pauses or insert mode ends, they land once.
pub const DIAG_QUIET: Duration = Duration::from_millis(600);

/// The lines of context a code action's diff keeps around a change,
/// and the most lines it shows in all.
const DIFF_CONTEXT: usize = 2;
const DIFF_MAX_LINES: usize = 2000;

pub const REFERENCES_BUFFER: &str = "*references*";

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::layout::{Content, Place};

/// A Save As can change the URI without editing the text.
struct SentDocument {
    path: PathBuf,
    version: Version,
}

/// The source of an action stays the same from the key through the
/// server round trip to the picker. Save As can move it without an edit.
struct ActionRequest {
    token: u64,
    buffer: BufferId,
    version: Version,
    path: Option<PathBuf>,
}

impl ActionRequest {
    fn matches(&self, b: &Buffer) -> bool {
        b.version() == self.version && b.path == self.path
    }
}

/// A command can be missing in one workspace and fail to initialize in another.
struct ServerFailure {
    generation: u64,
    missing: bool,
}

pub(crate) enum ServerInstall<'a> {
    Available(&'a ServerDef, String),
    Update(&'a ServerDef, &'a crate::lsp_installs::PackageUpdate),
    Running(&'a Attempt),
}

pub struct LspState {
    pub lsp: Lsp,
    sent: HashMap<BufferId, SentDocument>,
    /// When each buffer's text was last sent after its open — when it
    /// last moved, as far as the server knows.
    moved: HashMap<BufferId, Instant>,
    /// The newest diagnostics answer per buffer still being typed in,
    /// kept until the text has been still for [`DIAG_QUIET`] or insert
    /// mode ends; the alarm brings the frame that applies it.
    pub held: HashMap<BufferId, (Update, Vec<Diagnostic>)>,
    /// The quiet period: [`DIAG_QUIET`], but for a test, which waits by
    /// a longer one so that a loaded machine's stall is not a pause.
    pub quiet: Duration,
    /// A plugin's newest word on a buffer being typed in, by buffer and
    /// publisher, held as a server's is (lists.md Decision 7): worked
    /// out against the text it was said of, carried by the journal to
    /// the text it lands on.
    pub plugin_held: HashMap<(BufferId, String), (Update, Vec<Diagnostic>)>,
    /// The focused buffer, its version last seen, and when it last moved
    /// under the keyboard — none since it was focused: whether it is
    /// being typed in, for a buffer no server is sent.
    typed: Option<(BufferId, Version, Option<Instant>)>,
    alarm: Alarm,
    /// The commands off until a restart, and why: not found (None), or
    /// what befell them (`did not start: …`, `stopped: …`), said after
    /// "the LANGUAGE server".
    said_unavailable: HashMap<String, Option<String>>,
    unavailable_roots: HashMap<(String, PathBuf), ServerFailure>,
    /// The commands a `:lsp restart` is waiting on the shell's PATH for,
    /// by how many restarts: no document is sent them meanwhile, which
    /// would start one on the PATH before.
    restarting: HashMap<String, usize>,
    /// Each server: its root, its command, the buffers it holds and the
    /// files `load_all` sent it.
    pub status: Vec<(PathBuf, String, usize, usize)>,
    /// The table the pool runs: `scripting.servers` with each language's
    /// `lsp.LANGUAGE` settings over it, a language switched off left out
    /// (docs/design/lsp-rules.md) — what "is it served" reads.
    pub defs: Vec<ServerDef>,
    /// The settings version `defs` was made at; `None` when the base
    /// table or the languages moved since.
    pub(crate) rules_seen: Option<u64>,
    /// The servers holding each buffer, by command, as the pool last
    /// said (`Event::Holders`): a linter beside the language's own is
    /// one to ask.
    pub(crate) holders: HashMap<BufferId, Vec<String>>,
    /// `lsp.languages` as last sent (`sync_lsp_order`).
    pub(crate) order: std::collections::BTreeMap<String, Vec<String>>,
    /// The `lsp.NAME` tables that are no server's, said once each.
    pub(crate) said_strays: HashSet<String>,
    /// The rules plugins defined (`kawoosh.lsp.rule`): name, what it
    /// does, its default (docs/design/lsp-rules.md Decision 6).
    pub(crate) plugin_rules: Vec<(String, String, kawoosh_editor::Setting)>,
    /// Each served language's server as Lua was last told
    /// (`Runtime::set_lsp_names`).
    pub(crate) names_told: HashMap<String, String>,
    /// Every server's name as Lua was last told: what no rule may take.
    pub(crate) servers_told: std::collections::BTreeSet<String>,
    /// What each server said, all of it (`:lsp logs`).
    pub logs: crate::lsp_logs::ServerLogs,
    /// What each language's server said it does.
    pub caps: HashMap<String, Caps>,
    /// The code actions on offer, in the picker's order, and the
    /// buffer they were asked for — where an action's command runs —
    /// at the version they were requested against. Taken once.
    pub actions: Vec<CodeAction>,
    actions_for: Option<ActionRequest>,
    /// The pane the keyboard was in when the candidates pane took it.
    pub(crate) candidates_from: Option<crate::layout::PaneId>,
    /// Each buffer's inlay hints — a byte and its label, padded — at the
    /// version they were answered for; carried through edits after.
    hints: HashMap<BufferId, (Version, Vec<(usize, String)>)>,
    /// The version each buffer's hints were last asked for.
    hints_asked: HashMap<BufferId, Version>,
    /// The buffer the last hover was asked of: whose server a symbol the
    /// hover names is looked up with (the hover's text is no document
    /// a server holds).
    hover_from: Option<BufferId>,
    /// Symbol lookups the engine made itself (`gd`, `K` in the hover),
    /// by token, and what to do with the symbol found.
    symbol_asks: HashMap<u64, (String, HoverThen)>,
    next_ask: u64,
    /// Buffers the server is to be sent though no pane shows them: a
    /// rename's edits in files it loaded, and what a server held before
    /// a restart or a rule took it away.
    also_sync: HashSet<BufferId>,
    /// Buffers `:lsp detach` took from their servers: sent nothing, and
    /// asked of no server, until `:lsp attach`.
    pub(crate) detached: HashSet<BufferId>,
    /// `kawoosh lsp`: this program and the verb, which `:lsp install`
    /// runs; a test points it at the `kawoosh` binary.
    pub cli: Vec<String>,
}

/// What a symbol the hover names is looked up for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoverThen {
    /// Go to it (`gd` in the hover).
    Go,
    /// Go to it and show its own hover (`K` in the hover).
    Hover,
}

/// What a request of a buffer `:lsp detach` took from its servers says.
pub(crate) const DETACHED: &str = "the buffer is detached from its language servers (:lsp attach)";

/// The engine's own symbol lookups count down from here, so they never
/// meet a Lua job's token.
const ENGINE_TOKENS: u64 = u64::MAX / 2;

impl LspState {
    pub fn new(wake: WakeHandle) -> Self {
        Self {
            lsp: Lsp::spawn(wake.named("lsp")),
            sent: HashMap::new(),
            moved: HashMap::new(),
            held: HashMap::new(),
            quiet: DIAG_QUIET,
            plugin_held: HashMap::new(),
            typed: None,
            alarm: Alarm::latest(wake.named("lsp alarm")),
            said_unavailable: HashMap::new(),
            unavailable_roots: HashMap::new(),
            restarting: HashMap::new(),
            status: Vec::new(),
            defs: Vec::new(),
            rules_seen: None,
            order: Default::default(),
            holders: HashMap::new(),
            said_strays: HashSet::new(),
            plugin_rules: Vec::new(),
            names_told: HashMap::new(),
            servers_told: Default::default(),
            logs: Default::default(),
            caps: HashMap::new(),
            actions: Vec::new(),
            actions_for: None,
            candidates_from: None,
            hints: HashMap::new(),
            hints_asked: HashMap::new(),
            hover_from: None,
            symbol_asks: HashMap::new(),
            next_ask: ENGINE_TOKENS,
            also_sync: HashSet::new(),
            detached: HashSet::new(),
            cli: vec![
                std::env::current_exe()
                    .map(|e| e.display().to_string())
                    .unwrap_or_else(|_| "kawoosh".into()),
                "lsp".into(),
            ],
        }
    }
}

impl LspState {
    /// Whether the buffer is being typed in: insert mode, and its text
    /// moved within [`DIAG_QUIET`]. A diagnostics answer for it waits;
    /// leaving insert mode lands it at once.
    fn typing(&self, id: BufferId, mode: Mode) -> bool {
        mode == Mode::Insert
            && self
                .moved
                .get(&id)
                .is_some_and(|t| t.elapsed() < self.quiet)
    }
}

/// The identifier under the caret: `(its start, its text)`, the word
/// before when the caret sits just past one.
fn word_at(buf: &Buffer, caret: usize) -> (usize, String) {
    let ln = buf.line_of(caret);
    let ls = buf.line_start(ln);
    let line = buf.line_text(ln);
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let col = (caret - ls).min(line.len());
    let mut start = col;
    while start > 0 && line[..start].chars().next_back().is_some_and(is_ident) {
        start -= line[..start].chars().next_back().unwrap().len_utf8();
    }
    let mut end = col;
    while let Some(c) = line[end..].chars().next().filter(|c| is_ident(*c)) {
        end += c.len_utf8();
    }
    (ls + start, line[start..end].to_string())
}

impl Kawoosh {
    /// Sends changed documents, applies what came back.
    /// Registers a language server — `kawoosh.lsp.server` from Lua, a
    /// test's scripted one — replacing the language's earlier one, and
    /// tells the pool, the language's settings over it
    /// (`sync_lsp_rules`).
    pub fn add_lsp_server(&mut self, def: ServerDef) {
        self.scripting
            .servers
            .retain(|d| d.language != def.language);
        self.scripting.servers.push(def);
        self.lsp.rules_seen = None;
        self.sync_lsp_rules();
    }

    pub(crate) fn sync_lsp(&mut self) {
        self.sync_lsp_rules();
        self.sync_lsp_installs();
        self.drain_lsp_installs();
        for ev in self.lsp.lsp.drain() {
            self.perf.drained.push(ev.kind());
            match ev {
                Event::Diagnostics {
                    buffer,
                    update,
                    diagnostics,
                } => {
                    // Said before the close reached the server.
                    if self.lsp.detached.contains(&buffer) {
                        continue;
                    }
                    if self.lsp.typing(buffer, self.pane_mode()) {
                        self.lsp.held.insert(buffer, (update, diagnostics));
                        self.lsp.alarm.set(self.lsp.moved[&buffer] + self.lsp.quiet);
                    } else {
                        // A word held while typing is older than this one:
                        // landing after it, it would put the stale back.
                        self.lsp.held.remove(&buffer);
                        self.apply_diagnostics(buffer, update, diagnostics);
                    }
                }
                Event::FileDiagnostics { path, diagnostics } => {
                    // A buffer on the file after all — opened since the
                    // server looked — is sent to it and hears again.
                    if self.ed.buffer_at(&path).is_none() {
                        self.ed.diagnostics.set_file(path, None, diagnostics);
                    }
                }
                Event::Definition {
                    path,
                    line,
                    character,
                } => {
                    self.note_location(&path, Some(line as usize + 1), "definition", "");
                    self.open_in_editor(&path, Some(line as usize + 1), None);
                    if let Some(v) = self.focused_view() {
                        let buf = self.ed.buffer_of(v);
                        let text = buf.text();
                        let off = kawoosh_systems::lsp::offset_of_position(&text, line, character);
                        self.ed.views[v].sels =
                            kawoosh_editor::Selections::single(Selection::point(off));
                    }
                }
                Event::Hover { text, .. } => {
                    if text.trim().is_empty() {
                        self.ed.message = "no hover information".into();
                    } else {
                        // Read in, as markdown: the fences are the
                        // language's, highlighted; `q` goes back.
                        self.show_in_pane_as(
                            "*hover*",
                            &text,
                            Some("markdown"),
                            true,
                            Place::Under,
                        );
                    }
                }
                Event::Completion {
                    buffer,
                    version,
                    offset,
                    items,
                    incomplete,
                } => self.completion_lsp_answered(buffer, version, offset, items, incomplete),
                Event::Resolved {
                    token,
                    detail,
                    documentation,
                } => self.completion_resolved(token, detail, documentation),
                Event::SignatureHelp {
                    buffer,
                    version,
                    offset,
                    help,
                } => self.signature_answered(buffer, version, offset, help),
                Event::Capabilities { languages, caps } => {
                    for l in languages {
                        self.lsp.caps.insert(l, caps.clone());
                    }
                }
                Event::WorkspaceEdit {
                    request,
                    title,
                    edit,
                } => {
                    let applied = self.apply_workspace_edit(&title, edit);
                    if let Some((server, id)) = request {
                        self.lsp.lsp.send(Cmd::WorkspaceEditResult {
                            server,
                            id,
                            failure: (!applied).then(|| self.ed.message.clone()),
                        });
                    }
                }
                // A list plugin's to make (lists.md Decision 3); the
                // plain one when none took it.
                Event::Locations { title, items } => {
                    if items.is_empty() || !self.places_to_lua(&title, &items) {
                        self.show_locations(&title, items);
                    }
                }
                Event::CodeActions { token, actions } => self.offer_actions(token, actions),
                Event::Runnables { token, result } => self.compile_runnables(token, result),
                // The pool's copy and the span disagreed: the whole next.
                Event::SyncLost { buffer } => {
                    self.lsp.sent.remove(&buffer);
                }
                Event::Symbols { token, result } => {
                    if self.completion.asked_symbols(token) {
                        self.completion_symbols(token, result);
                    } else if let Some((name, then)) = self.lsp.symbol_asks.remove(&token) {
                        self.hover_symbol_found(&name, then, result);
                    } else if let Some(rt) = &self.scripting.rt {
                        rt.symbols_answered(token, result);
                    }
                }
                Event::InlayHints {
                    buffer,
                    version,
                    hints,
                } => {
                    let Some(b) = self
                        .ed
                        .buffers
                        .get(buffer)
                        .filter(|b| b.version() == version)
                    else {
                        continue;
                    };
                    let text = b.text();
                    let offsets = offsets_of_positions(
                        &text,
                        &hints
                            .iter()
                            .map(|h| (h.line, h.character))
                            .collect::<Vec<_>>(),
                    );
                    let placed = hints
                        .into_iter()
                        .zip(offsets)
                        .map(|(h, at)| {
                            let label = format!(
                                "{}{}{}",
                                if h.pad_left { " " } else { "" },
                                h.label,
                                if h.pad_right { " " } else { "" }
                            );
                            (at, label)
                        })
                        .collect();
                    self.lsp.hints.insert(buffer, (version, placed));
                }
                Event::Formatted { request, result } => self.lsp_formatted(request, result),
                Event::Failed { what, message } => {
                    let what = what.rsplit('/').next().unwrap_or(what);
                    self.ed.message = format!("{what}: {message}");
                }
                Event::Unavailable {
                    language,
                    command,
                    why,
                    root,
                } => {
                    let why = why.map(|w| match &root {
                        Some(r) => format!("did not start in {}: {w}", home_short(r)),
                        None => format!("did not start: {w}"),
                    });
                    self.lsp_off(language, command, why, root.as_deref());
                }
                Event::Exited {
                    language,
                    command,
                    buffers,
                    why,
                    again,
                    root,
                } => {
                    for id in buffers {
                        if self.ed.buffers.get(id).is_some() {
                            self.lsp_forget_buffer(id, false);
                        }
                    }
                    if again {
                        let text =
                            format!("`{command}` {why} in {}; started again", home_short(&root));
                        self.notify_with(
                            Note::new(Level::Warn, text)
                                .source(language)
                                .show(Show::Corner),
                        );
                    } else {
                        let why = format!(
                            "stopped in {}: {why}, {} exits in {} minutes",
                            home_short(&root),
                            kawoosh_systems::lsp::CRASHES,
                            kawoosh_systems::lsp::CRASH_WINDOW.as_secs() / 60
                        );
                        self.lsp_off(language, command, Some(why), Some(&root));
                    }
                }
                Event::Restarted { commands } => {
                    for c in commands {
                        if let Some(n) = self.lsp.restarting.get_mut(&c) {
                            *n -= 1;
                            if *n == 0 {
                                self.lsp.restarting.remove(&c);
                            }
                        }
                    }
                }
                Event::Status(s) => {
                    // A command missing in another project may be
                    // supplied by this root's environment.
                    for (root, command, _, _) in &s {
                        self.lsp
                            .unavailable_roots
                            .remove(&(command.clone(), root.clone()));
                    }
                    self.lsp.status = s;
                }
                Event::Holders { buffer, commands } => {
                    if !self.lsp.detached.contains(&buffer) {
                        self.lsp.holders.insert(buffer, commands);
                    }
                }
                // A server's word: a corner line, whatever its type —
                // logged at it — or, a log message, the log's alone.
                // A server speaks often and of itself; a toast is for
                // what the user must answer (lsp-servers.md Decision 4).
                Event::Message {
                    server,
                    root,
                    instance,
                    kind,
                    text,
                    log,
                } => {
                    self.lsp.logs.push(&server, &root, instance, kind, &text);
                    let note = Note::new(Level::from_lsp(kind), text)
                        .source(server)
                        .show(if log { Show::Log } else { Show::Corner });
                    self.notify_with(note);
                }
                Event::Progress {
                    server,
                    token,
                    title,
                    message,
                    percentage,
                    done,
                } => {
                    self.notes.progress(
                        &server,
                        &token,
                        title,
                        message,
                        percentage,
                        done,
                        Instant::now(),
                    );
                }
            }
        }
        // Held answers land once the typing paused or insert mode ended;
        // one still being typed in waits for the next alarm.
        let mode = self.pane_mode();
        let quiet: Vec<BufferId> = self
            .lsp
            .held
            .keys()
            .copied()
            .filter(|id| !self.lsp.typing(*id, mode))
            .collect();
        for id in quiet {
            let (update, diagnostics) = self.lsp.held.remove(&id).unwrap();
            self.apply_diagnostics(id, update, diagnostics);
        }
        // And a plugin's, by the same measure.
        self.note_typed();
        let quiet: Vec<(BufferId, String)> = self
            .lsp
            .plugin_held
            .keys()
            .filter(|(id, _)| !self.plugin_waits(*id, mode))
            .cloned()
            .collect();
        for key in quiet {
            let (update, list) = self.lsp.plugin_held.remove(&key).unwrap();
            self.ed
                .publish_diagnostics(key.0, Some(&key.1), update, list);
        }
        if let Some((id, _, Some(at))) = self.lsp.typed
            && self.lsp.plugin_held.keys().any(|(b, _)| *b == id)
        {
            self.lsp.alarm.set(at + self.lsp.quiet);
        }
        // A file's kept diagnostics to the buffer opened on it.
        self.ed.adopt_file_diagnostics();
        self.push_documents();
        if !self.lsp.unavailable_roots.is_empty()
            && self.transfer_policy("lsp.install") == crate::suggestions::Policy::Auto
        {
            for pane in self.layout.visible_panes() {
                if let Some(def) = self.managed_server_offer(pane) {
                    self.auto_install_server(def.clone());
                }
            }
        }
        self.ask_inlay_hints(mode);
        self.sync_lsp_logs();
    }

    /// Plugin `from`'s word on buffer `id` held, when the keyboard is
    /// typing in it, to land as a server's held word does — once the
    /// typing pauses or insert mode ends — in place of any it held
    /// before; or, not typing, its held one dropped, the word newer.
    /// Whether it was held.
    pub(crate) fn hold_plugin_diagnostics(
        &mut self,
        id: BufferId,
        from: &str,
        list: &mut Vec<kawoosh_doc::diagnostic::Placed>,
    ) -> bool {
        self.note_typed();
        let key = (id, from.to_string());
        if !self.plugin_waits(id, self.pane_mode()) {
            self.lsp.plugin_held.remove(&key);
            return false;
        }
        let Some(held) = self.ed.placed_update(id, std::mem::take(list)) else {
            return false;
        };
        self.lsp.plugin_held.insert(key, held);
        let since = match self.lsp.typed {
            Some((b, _, Some(at))) if b == id => at,
            _ => self
                .lsp
                .moved
                .get(&id)
                .copied()
                .unwrap_or_else(Instant::now),
        };
        self.lsp.alarm.set(since + self.lsp.quiet);
        true
    }

    /// Whether a plugin's word on buffer `id` waits: in insert mode, its
    /// text moved within [`DIAG_QUIET`] — as its server last heard, or
    /// under the keyboard, for a buffer no server is sent.
    fn plugin_waits(&self, id: BufferId, mode: Mode) -> bool {
        mode == Mode::Insert
            && (self.lsp.typing(id, mode)
                || self.lsp.typed.is_some_and(|(b, _, at)| {
                    b == id && at.is_some_and(|t| t.elapsed() < self.lsp.quiet)
                }))
    }

    /// The focused buffer's version looked at: moved since it was last
    /// seen, it moved now.
    fn note_typed(&mut self) {
        let Some(v) = self.focused_view() else {
            return;
        };
        let id = self.ed.views[v].buffer;
        let Some(version) = self.ed.buffers.get(id).map(|b| b.version()) else {
            return;
        };
        match &mut self.lsp.typed {
            Some((b, seen, at)) if *b == id => {
                if *seen != version {
                    *seen = version;
                    *at = Some(Instant::now());
                }
            }
            slot => *slot = Some((id, version, None)),
        }
    }

    /// With inlay hints on for its language (`lsp.LANGUAGE.inlay_hints`,
    /// else `lsp.inlay_hints`): every shown buffer a server that does
    /// hints holds, asked again for the whole text when its version
    /// moved and it is not being typed in (the hints of the version
    /// before are carried meanwhile).
    fn ask_inlay_hints(&mut self, mode: Mode) {
        if !self.lsp.hints.is_empty() || !self.lsp.hints_asked.is_empty() {
            let off: Vec<BufferId> = self
                .lsp
                .hints
                .keys()
                .chain(self.lsp.hints_asked.keys())
                .copied()
                .filter(|id| {
                    self.ed
                        .buffers
                        .get(*id)
                        .is_none_or(|b| !self.lsp_hints_on(&b.language))
                })
                .collect();
            for id in off {
                self.lsp.hints.remove(&id);
                self.lsp.hints_asked.remove(&id);
            }
        }
        // Only documents already sent to a server can receive hints.
        // Do this after retiring hints whose settings have changed.
        if self.lsp.sent.is_empty() {
            return;
        }
        for id in self.ed.views.values().map(|v| v.buffer) {
            let Some(b) = self.ed.buffers.get(id) else {
                continue;
            };
            let version = b.version();
            if b.private
                || self.lsp.sent.get(&id).map(|doc| doc.version) != Some(version)
                || self.lsp.hints_asked.get(&id) == Some(&version)
                || self.lsp.typing(id, mode)
                || !self.caps_of(id).inlay_hint
                || !self.lsp_hints_on(&b.language)
            {
                continue;
            }
            self.lsp.hints_asked.insert(id, version);
            let end = b.len();
            self.lsp.lsp.send(Cmd::InlayHints {
                buffer: id,
                version,
                start: 0,
                end,
            });
        }
    }

    /// Buffer `id`'s inlay hints now, byte and label, sorted — the last
    /// answer carried through the edits since; none while
    /// `lsp.inlay_hints` is off.
    pub(crate) fn inlay_hints_of(&self, id: BufferId) -> Vec<(usize, String)> {
        let Some((at, hints)) = self.lsp.hints.get(&id) else {
            return Vec::new();
        };
        let Some(b) = self.ed.buffers.get(id) else {
            return Vec::new();
        };
        if b.version() == *at {
            return hints.clone();
        }
        let journal = b.journal();
        hints
            .iter()
            .filter_map(|(o, l)| {
                let o = journal
                    .transform_offset(*o, *at, kawoosh_doc::Bias::Right)
                    .ok()?;
                Some((o, l.clone()))
            })
            .collect()
    }

    /// `gd` / `K` in the hover pane: the word under the caret looked up
    /// as a workspace symbol of the server the hover came from.
    fn hover_symbol(&mut self, then: HoverThen) {
        let Some(v) = self.focused_view() else {
            return;
        };
        let buf = self.ed.buffer_of(v);
        let head = self.ed.views[v].sels.primary().head;
        let (a, b) = kawoosh_editor::motions::word_at(buf, head);
        let name = buf.slice(a..b);
        if name.trim().is_empty() {
            self.ed.message = "no word under the caret".into();
            return;
        }
        let Some(from) = self
            .lsp
            .hover_from
            .filter(|b| self.ed.buffers.contains_key(*b))
        else {
            self.ed.message = "the hover's buffer is gone".into();
            return;
        };
        self.lsp.next_ask += 1;
        let token = self.lsp.next_ask;
        self.lsp.symbol_asks.insert(token, (name.clone(), then));
        self.ed.message = format!("looking up {name}…");
        self.ask_symbols(token, from, true, name, "lsp");
    }

    /// A symbol the hover named, found — or not: the exact name, a type
    /// before anything else of the name, opened in the pane the hover
    /// came from; with `Hover`, its own hover asked for there.
    fn hover_symbol_found(
        &mut self,
        name: &str,
        then: HoverThen,
        result: Result<Vec<kawoosh_systems::lsp::Symbol>, String>,
    ) {
        let symbols = match result {
            Ok(s) => s,
            Err(e) => {
                self.ed.message = format!("{name}: {e}");
                return;
            }
        };
        // Kinds a hover names most: a type, then a function, then any.
        let rank = |k: u64| match k {
            5 | 10 | 11 | 23 | 26 => 0,
            6 | 9 | 12 => 1,
            _ => 2,
        };
        let Some(s) = symbols
            .iter()
            .filter(|s| s.name == name)
            .min_by_key(|s| rank(s.kind))
        else {
            self.ed.message = format!("no symbol {name} in the workspace");
            return;
        };
        let (path, line, col) = (
            s.path.clone(),
            s.line as usize + 1,
            s.character as usize + 1,
        );
        // The pane the hover was opened from, if it is still there.
        let pane = self.layout.focused();
        if let Some(back) = self.layout.came_from(pane)
            && self.layout.visible_panes().contains(&back)
        {
            self.layout.focus(back);
        }
        self.note_location(&path, Some(line), "hover", "");
        self.open_in_editor(&path, Some(line), Some(col));
        if then == HoverThen::Hover
            && let Some((_, buffer, offset)) = self.lsp_at_attached_caret()
        {
            self.lsp.hover_from = Some(buffer);
            self.positional_cmd(Cmd::Hover { buffer, offset });
        }
    }

    /// `kawoosh.lsp.symbols`: the symbols of `buffer`, or the
    /// workspace's matching `query`, answered to Lua's `token`; a buffer
    /// no server that lists them holds is answered at once — or, for a
    /// buffer's own (`source` `auto` or `syntax`), by its grammar's
    /// outline (docs/design/marks.md Decision 1).
    pub(crate) fn ask_symbols(
        &mut self,
        token: u64,
        buffer: BufferId,
        workspace: bool,
        query: String,
        source: &str,
    ) {
        let Some(b) = self.ed.buffers.get(buffer) else {
            return;
        };
        let language = b.language.to_string();
        let caps = self.caps_of(buffer);
        let why = if b.private {
            Some("a private buffer is not sent to a server".to_string())
        } else if self.lsp.detached.contains(&buffer) {
            Some(DETACHED.to_string())
        } else if !self.lsp_serves_buffer(buffer) {
            Some(self.lsp_absent(&language))
        } else if workspace && !caps.workspace_symbol || !workspace && !caps.document_symbol {
            Some(format!("the {language} server does not list symbols"))
        } else {
            None
        };
        if !workspace && (source == "syntax" || source == "auto" && why.is_some()) {
            self.pending_jobs += 1;
            self.ts
                .outline(kawoosh_systems::ts::OutlineJob { token, buffer });
            return;
        }
        if let Some(why) = why {
            if let Some(rt) = &self.scripting.rt {
                rt.symbols_answered(token, Err(why));
            }
            return;
        }
        let cmd = if workspace {
            Cmd::WorkspaceSymbols {
                buffer,
                query,
                token,
            }
        } else {
            Cmd::DocumentSymbols { buffer, token }
        };
        self.positional_cmd(cmd);
    }

    /// The servers' word on `buffer`, in place of their last; a plugin's
    /// beside it kept (`Editor::publish_diagnostics`).
    fn apply_diagnostics(&mut self, buffer: BufferId, update: Update, list: Vec<Diagnostic>) {
        self.ed.publish_diagnostics(buffer, None, update, list);
    }

    /// Sends every shown buffer whose text moved since the server last
    /// saw it. Once per frame, and before a positional request
    /// (`positional_cmd`), so the position is in the text the server
    /// has.
    fn push_documents(&mut self) {
        // Only a language with a server to send to: the first sync is the
        // whole text, a copy of the buffer — five milliseconds on a
        // ten-megabyte file — and a language nobody serves (or whose
        // server is not installed) paid it for nothing; after it, the
        // span the journal says moved (lsp-rules.md Decision 8). Not marked sent,
        // so a server registered later gets the buffer at once — and one
        // being restarted, once it is (`lsp_restart`).
        // What a pane shows, what the server was sent before (it holds
        // it open, so it hears of every change), and what an edit from
        // the server touched in a buffer no pane shows.
        self.lsp
            .also_sync
            .retain(|id| self.ed.buffers.contains_key(*id));
        self.lsp
            .detached
            .retain(|id| self.ed.buffers.contains_key(*id));
        let mut shown: Vec<BufferId> = self.ed.views.values().map(|v| v.buffer).collect();
        // Every file a multibuffer holds, on screen or not: its excerpts
        // have their diagnostics, and a rename sees what they are.
        shown.extend(self.ed.multis.values().flat_map(|m| m.sources()));
        // An unsaved text no pane shows — a `:%s` through a multibuffer
        // reaches files never on screen — is the server's too: its next
        // rename is worked out against the text, not the disk.
        shown.extend(
            self.ed
                .buffers
                .iter()
                .filter(|(_, b)| b.modified && b.path.is_some())
                .map(|(id, _)| id),
        );
        shown.extend(self.lsp.sent.keys().copied());
        shown.extend(self.lsp.also_sync.iter().copied());
        shown.sort();
        shown.dedup();
        for id in shown {
            if let Some(sent) = self.lsp.sent.get(&id)
                && let Some(b) = self.ed.buffers.get(id)
                && b.path.as_ref() != Some(&sent.path)
            {
                self.lsp_forget_buffer(id, true);
            }
            let Some(b) = self.ed.buffers.get(id) else {
                continue;
            };
            let Some(path) = b.path.as_ref() else {
                continue;
            };
            // A private buffer's text never leaves the process
            // (docs/design/secrets.md Decision 1).
            // A file still opening has no text to tell yet: it is sent
            // once it lands.
            if b.private
                || crate::help::is_page(path)
                || b.ensure_loaded().is_err()
                || self.lsp.detached.contains(&id)
                || !self.lsp_syncs(&b.language)
                || self
                    .lsp
                    .sent
                    .get(&id)
                    .is_some_and(|doc| doc.version == b.version())
            {
                continue;
            }
            // A change, not the open: the open's diagnostics land at once.
            let before = self
                .lsp
                .sent
                .insert(
                    id,
                    SentDocument {
                        path: path.clone(),
                        version: b.version(),
                    },
                )
                .map(|doc| doc.version);
            if before.is_some() {
                self.lsp.moved.insert(id, Instant::now());
                if self.lsp.held.contains_key(&id) {
                    self.lsp.alarm.set(Instant::now() + self.lsp.quiet);
                }
            }
            // What changed since it was sent, as the journal has it: the
            // span's bytes, not the buffer's (lsp-rules.md Decision 8) —
            // the whole the first time, or past what the journal keeps.
            let span = before
                .and_then(|from| Some((from, b.journal().changed_since(from, b.len()).ok()??)));
            let text = match span {
                Some((from, c)) => SyncText::Span {
                    from,
                    start: c.start,
                    old_end: c.old_end,
                    text: b.slice(c.start..c.new_end),
                },
                None => SyncText::Whole(b.text()),
            };
            self.lsp.lsp.send(Cmd::Sync {
                buffer: id,
                path: path.clone(),
                language: b.language.to_string(),
                version: b.version(),
                text,
            });
        }
    }

    /// `:lsp restart [LANGUAGE]`: the language's server — bare, every
    /// one running and every one an open buffer's language asks for (a
    /// server not found or given up on among them), not the whole table
    /// — stopped, and a command that was not found forgotten; once
    /// the shell gave its PATH again (`Event::Restarted`) the documents
    /// start them again: a server installed from a terminal pane after
    /// the "not found" is found. Each buffer they held is sent whole
    /// again then, its diagnostics cleared until the new server's land.
    fn lsp_restart(&mut self, language: Option<&str>) {
        // Bare: what runs, and what the open buffers' languages want.
        let running: HashSet<&str> = self.lsp.status.iter().map(|s| s.1.as_str()).collect();
        let open: HashSet<&str> = self.ed.buffers.values().map(|b| &*b.language).collect();
        let mut commands: Vec<String> = self
            .lsp
            .defs
            .iter()
            .filter(|d| match language {
                Some(l) => d.serves(l),
                None => running.contains(d.command.as_str()) || open.iter().any(|l| d.serves(l)),
            })
            .map(|d| d.command.clone())
            .collect();
        commands.sort();
        commands.dedup();
        if commands.is_empty() {
            self.ed.message = match language {
                Some(l) => format!("no language server for {l}"),
                None => "lsp: no server runs or is wanted here".into(),
            };
            return;
        }
        self.ed.message = format!("lsp: restarting {}", commands.join(", "));
        self.lsp_restart_commands(commands);
    }

    /// The servers on `commands` stopped and started again once the
    /// shell gave its PATH (`Event::Restarted`): every language on them
    /// forgotten as sent, so its buffers go to the new ones whole.
    pub(crate) fn lsp_restart_commands(&mut self, commands: Vec<String>) {
        // Every language on those commands: two share a server.
        let languages: HashSet<String> = self
            .lsp
            .defs
            .iter()
            .filter(|d| commands.contains(&d.command))
            .flat_map(|d| d.served())
            .cloned()
            .collect();
        self.lsp_forget_languages(&languages, false);
        self.lsp
            .said_unavailable
            .retain(|c, _| !commands.contains(c));
        self.lsp
            .unavailable_roots
            .retain(|(c, _), _| !commands.contains(c));
        for c in &commands {
            *self.lsp.restarting.entry(c.clone()).or_default() += 1;
        }
        self.lsp.lsp.send(Cmd::Restart { commands });
    }

    /// The buffers of `languages` as if no server had seen them: not
    /// sent, their diagnostics and hints cleared until a server's land,
    /// what the servers said they do forgotten. `close` tells the server
    /// holding each — one that goes on for other languages; a server
    /// being stopped needs no telling.
    pub(crate) fn lsp_forget_languages(&mut self, languages: &HashSet<String>, close: bool) {
        let held: Vec<BufferId> = self
            .ed
            .buffers
            .iter()
            .filter(|(_, b)| languages.contains(&*b.language))
            .map(|(id, _)| id)
            .collect();
        for id in held {
            self.lsp_forget_buffer(id, close);
        }
        self.lsp.caps.retain(|l, _| !languages.contains(l));
    }

    /// Buffer `id` as if no server had seen it — its diagnostics and
    /// hints gone — and sent again when one serves it, shown or not, as
    /// it was before; told closed first when `close`.
    fn lsp_forget_buffer(&mut self, id: BufferId, close: bool) {
        if self.lsp.sent.contains_key(&id) {
            self.lsp.also_sync.insert(id);
        }
        if close {
            self.lsp_close_buffer(id);
        }
        self.lsp.sent.remove(&id);
        self.lsp.moved.remove(&id);
        self.lsp.held.remove(&id);
        self.lsp.hints.remove(&id);
        self.lsp.hints_asked.remove(&id);
        self.lsp.holders.remove(&id);
        let b = &self.ed.buffers[id];
        let clear = Update {
            layer: DIAG_LAYER,
            version: b.version(),
            span: 0..b.len(),
            runs: Vec::new(),
        };
        self.apply_diagnostics(id, clear, Vec::new());
        // Its server's answer will not come; the completion goes on
        // with the rest — a server found missing as a word is typed
        // ended the session under the keys.
        self.completion.lsp_gone(id);
        self.signature_lsp_gone(id);
    }

    /// `:lsp detach`: the caret's file taken from its servers — told
    /// closed, its diagnostics and hints dropped — and sent nothing nor
    /// asked of them until `:lsp attach`; the rest of its language's
    /// buffers stay served, and its highlighting is the grammar's
    /// (lsp-rules.md Decision 13). In a multibuffer, the excerpt's file.
    fn lsp_detach(&mut self) {
        let Some((_, id, _)) = self.caret_in_file() else {
            return;
        };
        let Some(name) = self.lsp_file_name(id) else {
            self.ed.message = "lsp detach: no file here, nothing a server is sent".into();
            return;
        };
        if !self.lsp.detached.insert(id) {
            self.ed.message = format!("{name} is detached already (:lsp attach)");
            return;
        }
        self.lsp_forget_buffer(id, true);
        // What forgetting keeps to send again is not to be sent.
        self.lsp.also_sync.remove(&id);
        self.ed.message = format!("{name} detached from its language servers");
    }

    /// Buffer `id`'s file name, when it has a file.
    fn lsp_file_name(&self, id: BufferId) -> Option<String> {
        let path = self.ed.buffers[id].path.as_ref()?;
        Some(kawoosh_systems::fs::basename(path).unwrap_or_default())
    }

    /// `:lsp attach`: a buffer `:lsp detach` took sent to its servers
    /// again, as one just opened.
    fn lsp_attach(&mut self) {
        let Some((_, id, _)) = self.caret_in_file() else {
            return;
        };
        let name = self.lsp_file_name(id).unwrap_or_default();
        let language = self.ed.buffers[id].language.to_string();
        if !self.lsp.detached.remove(&id) {
            self.ed.message = format!("{name} is not detached");
            return;
        }
        self.lsp.also_sync.insert(id);
        self.ed.message = if self.lsp_syncs(&language) {
            format!("{name} attached to its language servers")
        } else {
            format!("{name} attached; {}", self.lsp_absent(&language))
        };
    }

    /// The server `language` names — its `lsp.NAME`, else the one
    /// serving it — or the caret buffer's, said wrong in the message
    /// under `verb`.
    fn lsp_def_for(&mut self, verb: &str, language: Option<&str>) -> Option<ServerDef> {
        let language = match language {
            Some(l) => l.to_string(),
            None => match self.lsp_at_caret() {
                Some((_, b, _)) => self.ed.buffers[b].language.to_string(),
                None => {
                    self.ed.message = format!("lsp {verb}: which language?");
                    return None;
                }
            },
        };
        let def = self
            .lsp
            .defs
            .iter()
            .find(|d| d.language == language)
            .or_else(|| self.lsp.defs.iter().find(|d| d.serves(&language)))
            .cloned();
        if def.is_none() {
            self.ed.message = format!("lsp {verb}: no language server for {language}");
        }
        def
    }

    /// Run the same package CLI or shell recipe as the status line.
    /// Only the explicit command can select a project-supplied recipe.
    fn lsp_install(&mut self, language: Option<&str>) {
        let (language, version) = match language {
            Some(target) => {
                let (name, version) = crate::lsp_cli::install_target(target, |name| {
                    crate::lsp_cli::def_of(&self.lsp.defs, name).is_ok()
                });
                (Some(name), version)
            }
            None => (None, None),
        };
        let Some(def) = self.lsp_def_for("install", language) else {
            return;
        };
        if self.server_install_running(&def.command) {
            return;
        }
        let target = match version {
            Some(v) => format!("{}@{v}", def.language),
            None => def.language.clone(),
        };
        let cmd = if let Some(p) = &def.package {
            if version.is_none() && self.add_server_role(&def, p) {
                return;
            }
            let spec = serde_json::to_string(p).unwrap_or_default();
            // With --spec the name is for display only, but the CLI
            // still parses @VERSION. Keep literal @s out of that field.
            let mut display = def.language.replace('@', "-");
            if let Some(v) = version {
                display.push('@');
                display.push_str(v);
            }
            ProcCmd::Argv(self.lsp_cli(&["install", "--spec", &spec, &display]))
        } else if version.is_some() {
            self.ed.message = format!("lsp install: cannot pin a version for `{}`", def.command);
            return;
        } else if !def.install.is_empty() {
            return self.start_shell_install(
                ProcessTask::Install(def.command, def.package),
                def.install,
                def.install_interactive,
                format!("lsp install {target}"),
            );
        } else {
            self.ed.message = format!(
                "lsp install: kawoosh has no install command for `{}`; install it yourself, or set lsp.{}.install to one",
                def.command, def.language
            );
            return;
        };
        self.start_install_process(
            ProcessTask::Install(def.command, def.package),
            cmd,
            format!("lsp install {target}"),
        );
    }

    /// `:lsp update [LANGUAGE]`: every server kawoosh installed asked of
    /// its manager again, or update just `LANGUAGE` to its advertised
    /// release if known. Restart affected servers on success.
    fn lsp_update(&mut self, language: Option<&str>) {
        if let Some(language) = language {
            let Some(def) = self.lsp_def_for("update", Some(language)) else {
                return;
            };
            let Some(package) = &def.package else {
                self.ed.message =
                    format!("lsp update: `{}` is not one kawoosh installs", def.command);
                return;
            };
            let version = self
                .lsp_installs
                .server_offer(&def.command, package)
                .map(|u| u.to.clone());
            self.queue_server_update(&def, package, version);
            return;
        }
        let root = self.lsp_installs.root.as_ref();
        let commands: Vec<_> = self
            .lsp
            .defs
            .iter()
            .filter(|d| {
                root.is_some_and(|r| kawoosh_systems::servers::find_in(r, &d.command).is_some())
            })
            .map(|d| d.command.clone())
            .collect();
        if self.lsp_installs.updating().is_some()
            || commands.iter().any(|c| self.server_install_running(c))
        {
            self.ed.message = "lsp update: a server install or update is already running".into();
            return;
        }
        self.start_install_process(
            ProcessTask::Update(commands),
            ProcCmd::Argv(self.lsp_cli(&["update"])),
            "lsp update".into(),
        );
    }

    /// `kawoosh lsp ARGS…`, by the program this is.
    fn lsp_cli(&self, args: &[&str]) -> Vec<String> {
        let mut argv = self.lsp.cli.clone();
        argv.extend(args.iter().map(|a| a.to_string()));
        argv
    }

    /// How `d` installs, for `:lsp servers` and the "not found": its
    /// package, else its line; `None` for no way known.
    fn install_way(d: &ServerDef) -> Option<String> {
        match (&d.package, d.install.as_str()) {
            (Some(p), _) => Some(p.describe()),
            (None, "") => None,
            (None, line) if d.install_interactive => Some(format!("{line} (interactive terminal)")),
            (None, line) => Some(line.to_string()),
        }
    }

    /// `:lsp servers`: every server there is to run — each one's name,
    /// whether it runs, is off, was installed by kawoosh, is found on
    /// the PATH or missing, its command and languages — and how a
    /// missing one installs (lsp-servers.md Decision 2, lsp-installs.md).
    fn lsp_servers_text(&self) -> String {
        let running: HashSet<&str> = self
            .lsp
            .status
            .iter()
            .map(|(_, cmd, _, _)| cmd.as_str())
            .collect();
        let root = kawoosh_systems::servers::root();
        let rows: Vec<(String, &'static str, &ServerDef)> = self
            .lsp
            .defs
            .iter()
            .map(|d| {
                let state = if running.contains(d.command.as_str()) {
                    "running"
                } else if let Some(why) = self.lsp.said_unavailable.get(&d.command) {
                    if why.is_some() { "off" } else { "missing" }
                } else if root
                    .as_ref()
                    .is_some_and(|r| kawoosh_systems::servers::find_in(r, &d.command).is_some())
                {
                    "kawoosh"
                } else {
                    match kawoosh_systems::io::on_path(&d.command) {
                        Some(true) => "path",
                        Some(false) => "missing",
                        None => "",
                    }
                };
                (format!("lsp.{}", d.language), state, d)
            })
            .collect();
        let w = rows.iter().map(|(n, ..)| n.len()).max().unwrap_or(0);
        let mut out = String::from(
            "every language server kawoosh runs, by its settings' name — `kawoosh` \
             installed by kawoosh, `path` found on the PATH; :lsp install LANGUAGE \
             installs a missing one, :lsp update updates kawoosh's\n\n",
        );
        for (name, state, d) in &rows {
            let mut line = format!("{name:<w$}  {state:<7}  {}", d.command);
            for a in &d.args {
                line.push(' ');
                line.push_str(a);
            }
            // One kawoosh installed: at its version, and the newer one a
            // check found (lsp-installs.md Decision 6).
            if let (Some(root), Some(p)) = (&root, &d.package)
                && let Some(r) = kawoosh_systems::servers::installed(root, p)
            {
                if let Some(v) = &r.version {
                    line += &format!("  {v}");
                }
                if let Some(new) = r.update() {
                    line += &format!(" → {new} (:lsp update {})", d.language);
                }
            }
            out += line.trim_end();
            out += &format!("\n{:<w$}           {}\n", "", d.served().join(" "));
            if *state == "missing" {
                let how = Self::install_way(d).unwrap_or_else(|| "none known".into());
                out += &format!("{:<w$}           install: {how}\n", "");
            }
        }
        out
    }

    /// `command` off until `:lsp restart`, said once: not found (`why`
    /// None), or what befell it in the project at `root` — with how to
    /// keep it off there, when that project is no place for it. Not
    /// while `command` is being restarted: that word is from before the
    /// restart was asked for — a start tried while `lsp.ensure_installed`
    /// was still installing it, drained in the frame the install ended —
    /// and the restart tries again. The pool's events come in order, so
    /// a failure of the new start lands after its `Restarted`.
    fn lsp_off(
        &mut self,
        language: String,
        command: String,
        why: Option<String>,
        root: Option<&Path>,
    ) {
        if let Some(root) = root {
            self.lsp.unavailable_roots.insert(
                (command.clone(), root.to_path_buf()),
                ServerFailure {
                    generation: self.io.environments.generation(),
                    missing: why.is_none(),
                },
            );
        }
        if self.lsp.said_unavailable.contains_key(&command)
            || self.lsp.restarting.contains_key(&command)
        {
            return;
        }
        let install = self.lsp.defs.iter().find(|d| {
            d.command == command && d.language == language && Self::install_way(d).is_some()
        });
        // Conditional and secondary servers can fail beside the primary
        // one. Keep their manual hint unless the user suppressed it.
        let show = if why.is_none()
            && install.is_some_and(|d| {
                match Suggestion::Server(&d.language).identity().policy(self) {
                    crate::suggestions::Policy::Never => true,
                    crate::suggestions::Policy::Ask => false,
                    crate::suggestions::Policy::Auto => {
                        self.server_install_running(&command)
                            || self.layout.visible_panes().into_iter().any(|pane| {
                                self.managed_server_offer(pane)
                                    .is_some_and(|def| def.language == d.language)
                            })
                    }
                }
            }) {
            Show::Log
        } else {
            Show::Corner
        };
        let text = match (&why, root) {
            (None, _) if install.is_some() => {
                format!("`{command}` not found; lsp off. :lsp install {language}")
            }
            (None, _) => format!("`{command}` not found; lsp off. Installed since? :lsp restart"),
            (Some(why), None) => format!("`{command}` {why} (:lsp restart once fixed)"),
            (Some(why), Some(root)) => {
                let file = root
                    .join(crate::settings::PROJECT_DIR)
                    .join(crate::settings::SETTINGS_FILE);
                format!(
                    "`{command}` {why}. :lsp restart once fixed; to leave it off in that \
                     project, `lsp = {{ {language} = {{ enabled = false }} }}` in {}",
                    home_short(&file)
                )
            }
        };
        // A corner line, as the server's own word is: the log and
        // `:lsp servers` keep it (lsp-servers.md Decision 4).
        self.notify_with(Note::new(Level::Warn, text).source(language).show(show));
        self.lsp.said_unavailable.insert(command, why);
    }

    /// Buffer `id` was written: the servers holding it told
    /// (`textDocument/didSave`, lsp-rules.md Decision 9), after the text
    /// as written — a format on save changed it — so a server reading it
    /// with the save reads what is on disk. A buffer no server was sent
    /// (a private one, a language nobody serves) is nobody's news.
    pub(crate) fn lsp_saved(&mut self, id: BufferId) {
        if !self.lsp.sent.contains_key(&id) {
            return;
        }
        self.push_documents();
        if self.lsp.sent.contains_key(&id) {
            self.lsp.lsp.send(Cmd::Saved { buffer: id });
        }
    }

    /// Tells the server holding buffer `id` it closed, and forgets it
    /// was sent: a buffer made private.
    pub(crate) fn lsp_close_buffer(&mut self, id: BufferId) {
        if self.lsp.sent.remove(&id).is_some() {
            self.lsp.lsp.send(Cmd::Close { buffer: id });
        }
    }

    /// `text` in a read-only buffer named `name`, in a split (or the pane
    /// already showing it), with the keys: a pane made is focused, and
    /// `q` there closes it back to where they came from.
    pub fn show_in_pane(&mut self, name: &str, text: &str) {
        self.show_in_pane_as(name, text, None, true, Place::Column);
    }

    /// `show_in_pane`, with the buffer read as `language` and, with
    /// `focus`, the keyboard in the pane; at `place` when it is not on
    /// show — a column of its own for a text that is a subject of its
    /// own (`*messages*`, `*compile*`), under the focused pane for the
    /// caret's (`*hover*`, `*diagnostic*`; pane-placement.md).
    pub fn show_in_pane_as(
        &mut self,
        name: &str,
        text: &str,
        language: Option<&str>,
        focus: bool,
        place: Place,
    ) {
        let existing = self
            .ed
            .buffers
            .iter()
            .find(|(_, b)| b.name == name)
            .map(|(id, _)| id);
        let id = match existing {
            Some(id) => {
                self.ed.buffers[id].set_text(text);
                id
            }
            None => {
                let mut b = Buffer::new(name, text);
                b.read_only = true;
                self.ed.add_buffer(b)
            }
        };
        self.ed.buffers[id].mark_saved();
        if let Some(l) = language {
            self.ed.buffers[id].language = l.into();
        }
        self.show_buffer_in_pane(id, focus, place);
    }

    /// Buffer `id` on show: the pane showing it already, its caret back
    /// at the top, else one made at `place`; the keyboard there with
    /// `focus`.
    pub(crate) fn show_buffer_in_pane(&mut self, id: BufferId, focus: bool, place: Place) {
        let shown = self
            .layout
            .visible_panes()
            .into_iter()
            .find(|p| matches!(self.view_of(*p), Some(v) if self.ed.views[v].buffer == id));
        match shown {
            Some(p) => {
                if let Some(v) = self.view_of(p) {
                    self.ed.views[v].sels = Default::default();
                    self.ed.views[v].top = 0;
                }
                if focus {
                    self.layout.focus(p);
                }
            }
            None => {
                let v = self.ed.add_view(id);
                let from = self.layout.focused();
                self.layout.open(Content::Editor(v), place);
                // The keyboard goes to the pane unless it is only to be
                // glanced at.
                if !focus {
                    self.layout.focus(from);
                }
            }
        }
    }

    fn lsp_at_caret(&self) -> Option<(ViewId, BufferId, usize)> {
        let v = self.focused_view()?;
        let view = &self.ed.views[v];
        Some((v, view.buffer, view.sels.primary().head))
    }

    /// [`Kawoosh::lsp_at_caret`] in a buffer its servers may be asked
    /// of: one `:lsp detach` took says so instead.
    fn lsp_at_attached_caret(&mut self) -> Option<(ViewId, BufferId, usize)> {
        let at = self.lsp_at_caret()?;
        if self.lsp.detached.contains(&at.1) {
            self.ed.message = DETACHED.into();
            return None;
        }
        Some(at)
    }

    fn lsp_failed_at(&self, command: &str, path: &Path) -> bool {
        self.lsp_failure_at(command, path).is_some()
    }

    /// The nearest failed workspace in the current environment, unless
    /// a live instance serves a more specific root.
    fn lsp_failure_at(&self, command: &str, path: &Path) -> Option<&ServerFailure> {
        let under = |root: &Path| {
            kawoosh_systems::fs::relative(path, root)
                .is_some_and(|rel| rel.components().next() != Some(std::path::Component::ParentDir))
        };
        let ((_, failed_root), failure) = self
            .lsp
            .unavailable_roots
            .iter()
            .filter(|((c, root), failure)| {
                c == command
                    && failure.generation == self.io.environments.generation()
                    && under(root)
            })
            .max_by_key(|((_, root), _)| root.as_os_str().len())?;
        // A nested workspace can have a live instance of the same
        // command while its enclosing project still cannot start one.
        let live = self.lsp.status.iter().any(|(root, c, _, _)| {
            c == command && under(root) && root.as_os_str().len() >= failed_root.as_os_str().len()
        });
        (!live).then_some(failure)
    }

    pub(crate) fn server_install_running(&self, command: &str) -> bool {
        self.lsp_installs.server_running(command).is_some()
    }

    pub(crate) fn server_transfer(&self) -> Option<Transfer> {
        let (suggestion, run, title) = match self.lsp_install_status()? {
            ServerInstall::Running(attempt) => return Some(attempt.transfer()),
            ServerInstall::Update(def, versions) => (
                Suggestion::ServerUpdate(&def.language, &versions.to),
                format!("lsp update {}", def.language),
                format!("Update {} {} → {}", def.command, versions.from, versions.to),
            ),
            ServerInstall::Available(def, how) => (
                Suggestion::Server(&def.language),
                format!("lsp install {}", def.language),
                format!("Install {} via {how}", def.command),
            ),
        };
        suggestion
            .offer("LSP", format!("{title} · :{run}"), run)
            .transfer(self)
    }

    fn managed_server_offer(&self, pane: crate::layout::PaneId) -> Option<&ServerDef> {
        let view = self.view_of(pane)?;
        match self.server_offer(self.ed.views[view].buffer)? {
            ServerInstall::Available(def, _) if def.package.is_some() => Some(def),
            _ => None,
        }
    }

    /// Offer the file's primary server only after the pool reports it
    /// missing. Drawing the status line never probes PATH or the disk.
    pub(crate) fn lsp_install_status(&self) -> Option<ServerInstall<'_>> {
        let lsp = &self.lsp;
        if let Some(attempt) = self.lsp_installs.updating() {
            return Some(ServerInstall::Running(attempt));
        }
        if lsp.unavailable_roots.is_empty() && self.lsp_installs.idle() {
            return None;
        }
        let focused = self
            .focused_view()
            .and_then(|v| self.server_offer(self.ed.views[v].buffer));
        if matches!(focused, Some(ServerInstall::Running(_))) {
            return focused;
        }
        self.lsp_installs
            .running_server_install()
            .map(ServerInstall::Running)
            .or(focused)
    }

    fn server_offer(&self, id: BufferId) -> Option<ServerInstall<'_>> {
        let lsp = &self.lsp;
        if lsp.detached.contains(&id) {
            return None;
        }
        let b = &self.ed.buffers[id];
        let path = b.path.as_deref()?;
        if b.private
            || b.ensure_loaded().is_err()
            || crate::help::is_page(path)
            || kawoosh_systems::fs::domain_of(path).is_some()
        {
            return None;
        }
        let def = ServerDef::for_language(&lsp.defs, &b.language, &lsp.order)
            .find(|d| d.when.is_empty())?;
        if let Some(attempt) = self.lsp_installs.server_running(&def.command) {
            return Some(ServerInstall::Running(attempt));
        }
        // A project's install line can be an arbitrary shell command.
        // Leave project-supplied recipes to an explicit :lsp install.
        if self.project_server_recipe(&def.language) {
            return None;
        }
        if let Some(package) = &def.package
            && let Some(versions) = self.lsp_installs.server_offer(&def.command, package)
        {
            return Some(ServerInstall::Update(def, versions));
        }
        if !self.lsp_failure_at(&def.command, path)?.missing
            || lsp.restarting.contains_key(&def.command)
        {
            return None;
        }
        Some(ServerInstall::Available(def, Self::install_way(def)?))
    }

    fn lsp_serves_at(&self, language: &str, path: &Path) -> bool {
        // A server beside the language's (`when`, lsp-installs.md
        // Decision 7) runs only where its files are, so it is not one to
        // count on.
        self.lsp.defs.iter().any(|d| {
            d.when.is_empty()
                && d.serves(language)
                && !self.lsp.restarting.contains_key(&d.command)
                && !self.lsp_failed_at(&d.command, path)
        })
    }

    pub(crate) fn lsp_serves_buffer(&self, buffer: BufferId) -> bool {
        let b = &self.ed.buffers[buffer];
        self.lsp_serves_at(&b.language, b.path.as_deref().unwrap_or(&self.cwd))
    }

    /// Whether anyone answers for `buffer`: its language served, or a
    /// server beside (eslint) that holds it, the language's own down or
    /// not — none for a buffer `:lsp detach` took from them.
    pub(crate) fn lsp_answers(&self, buffer: BufferId) -> bool {
        if self.lsp.detached.contains(&buffer) {
            return false;
        }
        let path = self.ed.buffers[buffer].path.as_deref().unwrap_or(&self.cwd);
        let held = self
            .lsp
            .holders
            .get(&buffer)
            .is_some_and(|commands| commands.iter().any(|c| !self.lsp_failed_at(c, path)));
        held || self.lsp_serves_buffer(buffer)
    }

    /// Whether a buffer of `language` is sent: any server for it — one
    /// beside the language's own (`when`) too, which the pool runs where
    /// its files are — not found missing and not being restarted.
    pub(crate) fn lsp_syncs(&self, language: &str) -> bool {
        self.lsp
            .defs
            .iter()
            .any(|d| d.serves(language) && !self.lsp.restarting.contains_key(&d.command))
    }

    /// Why `language` has no server to ask, when [`Kawoosh::lsp_serves_buffer`]
    /// says it has none: restarting, did not start, or none at all.
    pub(crate) fn lsp_absent(&self, language: &str) -> String {
        self.lsp_down(language)
            .unwrap_or_else(|| format!("no language server for {language}"))
    }

    /// Why `language`'s server is not there to ask, when it has one:
    /// restarting, or it did not start.
    pub(crate) fn lsp_down(&self, language: &str) -> Option<String> {
        let defs = || {
            self.lsp
                .defs
                .iter()
                .filter(|d| d.when.is_empty() && d.serves(language))
        };
        if defs().any(|d| self.lsp.restarting.contains_key(&d.command)) {
            return Some(format!("the {language} server is restarting"));
        }
        defs().find_map(|d| {
            Some(match self.lsp.said_unavailable.get(&d.command)? {
                Some(why) => format!("the {language} server {why}"),
                None => format!("the {language} server `{}` is not found", d.command),
            })
        })
    }

    /// What a language's server says it does; a server that has not
    /// answered `initialize` yet is taken to do everything.
    pub(crate) fn caps_of(&self, buffer: BufferId) -> Caps {
        let language = &self.ed.buffers[buffer].language;
        self.lsp
            .caps
            .get(language.as_ref())
            .cloned()
            .unwrap_or(Caps {
                rename: true,
                references: true,
                code_action: true,
                format: true,
                type_definition: true,
                implementation: true,
                declaration: true,
                document_symbol: true,
                workspace_symbol: true,
                inlay_hint: true,
                definition: true,
                hover: true,
                completion: true,
                resolve: false,
                signature: true,
                signature_triggers: Vec::new(),
                signature_retriggers: Vec::new(),
                commands: Vec::new(),
                pull: false,
                // Asked only of a server that said so: an answer it
                // does not give would leave nothing to wait for.
                runnables: false,
                workspace_pull: false,
                incremental: false,
                save: None,
                triggers: Vec::new(),
            })
    }

    /// A request that needs a server that does `what`: sent, or the
    /// message says which is missing.
    /// Buffer `id` formatted by its server, with its own indent — its
    /// language's, its `.editorconfig`'s — as the options; or why not.
    /// The answer comes as `Event::Formatted`.
    /// A deferred formatter fallback keeps the options captured when
    /// the format was requested, even after another project's settings load.
    pub(crate) fn lsp_format_buffer_with(
        &mut self,
        id: BufferId,
        tab_size: usize,
        insert_spaces: bool,
        then: crate::format::Then,
    ) -> Result<(), String> {
        let language = self.ed.buffers[id].language.to_string();
        if self.lsp.detached.contains(&id) {
            return Err(DETACHED.into());
        }
        if !self.lsp_answers(id) {
            return Err(self.lsp_absent(&language));
        }
        if !self.caps_of(id).format {
            return Err(format!("the {language} server does not do formatting"));
        }
        let cmd = Cmd::Format {
            request: self.register_lsp_format(id, then),
            tab_size,
            insert_spaces,
        };
        self.positional_cmd(cmd);
        Ok(())
    }

    fn lsp_request(
        &mut self,
        what: &str,
        does: impl Fn(&Caps) -> bool,
        make: impl Fn(BufferId, usize) -> Cmd,
    ) {
        let Some((_, buffer, offset)) = self.lsp_at_caret() else {
            return;
        };
        let language = self.ed.buffers[buffer].language.to_string();
        if self.lsp.detached.contains(&buffer) {
            self.ed.message = DETACHED.into();
            return;
        }
        if !self.lsp_answers(buffer) {
            self.ed.message = self.lsp_absent(&language);
            return;
        }
        if !does(&self.caps_of(buffer)) {
            self.ed.message = format!("the {language} server does not do {what}");
            return;
        }
        self.positional_cmd(make(buffer, offset));
    }

    /// `(name, edits)`: a server's edits into the buffers they name —
    /// loaded when not open — each file one undo node. Says how many,
    /// and how many landed in buffers no pane shows, which `:w` has yet
    /// to reach.
    pub(crate) fn apply_workspace_edit(&mut self, title: &str, edit: WorkspaceEdit) -> bool {
        use kawoosh_systems::lsp::EditBase;
        // A later target may still be opening or have changed since the
        // server answered. Resolve every file before mutating any of them.
        let mut prepared = Vec::new();
        let mut seen = HashSet::new();
        for file in edit {
            let Some(id) = self.buffer_for(&file.path) else {
                self.ed.message = format!("{title}: cannot open {}", file.path.display());
                return false;
            };
            let b = &self.ed.buffers[id];
            if let Err(why) = b.ensure_loaded() {
                self.ed.message = format!("{title}: {} {why}", file.path.display());
                return false;
            }
            if b.read_only || self.ed.is_multi(id) || !seen.insert(id) {
                self.ed.message = format!("{title}: cannot edit {}", file.path.display());
                return false;
            }
            let current = match file.expected {
                Some(EditBase::Open(buffer, version)) => id == buffer && version == b.version(),
                Some(EditBase::Unopened) => !b.modified && b.version() == Version::INITIAL,
                Some(EditBase::Preloaded(text)) => {
                    b.len() == text.len() && b.tree().eq_bytes_at(0, text.as_bytes())
                }
                None => true,
            };
            if !current {
                self.ed.message = format!("{title}: document changed since the edit was requested");
                return false;
            }
            let resolved = resolve_edits(b, &file.edits);
            if resolved.len() != file.edits.len() || file.edits.iter().any(|e| e.start > e.end) {
                self.ed.message = format!(
                    "{title}: invalid or overlapping edits in {}",
                    file.path.display()
                );
                return false;
            }
            if !resolved.is_empty() {
                prepared.push((id, resolved));
            }
        }
        let shown: HashSet<BufferId> = self.ed.views.values().map(|v| v.buffer).collect();
        // What a multibuffer holds: seen there when on screen, and its
        // `:w` writes them.
        let held: HashSet<BufferId> = self.ed.multis.values().flat_map(|m| m.sources()).collect();
        let (mut files, mut edits, mut hidden, mut in_multi) = (0, 0, 0, 0);
        for (id, resolved) in prepared {
            // Made where the text differs: TypeScript's `Remove
            // unnecessary 'await'` rewrites the whole call, and a caret
            // inside it went to its start, the view after it.
            if self.ed.apply_edits_diffed_at(id, &resolved).is_none() {
                self.ed.message = format!("{title}: could not apply edits");
                return false;
            }
            // The server hears of it though no pane shows it.
            self.lsp.also_sync.insert(id);
            files += 1;
            edits += resolved.len();
            if !shown.contains(&id) {
                hidden += 1;
                if held.contains(&id) {
                    in_multi += 1;
                }
            }
        }
        self.ed.message = if files == 0 {
            format!("{title}: nothing to change")
        } else {
            let mut m = format!(
                "{title}: {edits} edit{} in {files} file{}",
                plural(edits),
                plural(files)
            );
            if hidden > 0 && in_multi > 0 {
                m.push_str(&format!(
                    " ({hidden} not shown, unsaved; {in_multi} in a multibuffer, whose :w writes {})",
                    if in_multi == 1 { "it" } else { "them" }
                ));
            } else if hidden > 0 {
                m.push_str(&format!(" ({hidden} not shown, unsaved)"));
            }
            m
        };
        true
    }

    /// The places a request listed, as a locations buffer beside the
    /// code — `path:line:col: the line` — that `<CR>` opens and `]q`
    /// `[q` walk, as a compile's output is.
    fn show_locations(&mut self, title: &str, items: Vec<Location>) {
        if items.is_empty() {
            self.ed.message = format!("no {title}");
            return;
        }
        let mut lines_of: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let mut out = String::new();
        for it in &items {
            let lines = lines_of.entry(it.path.clone()).or_insert_with(|| {
                match self.ed.buffer_at(&it.path) {
                    Some(id) => self.ed.buffers[id].text(),
                    None => kawoosh_systems::fs::read(&it.path).unwrap_or_default(),
                }
                .lines()
                .map(str::to_string)
                .collect()
            });
            let text = lines.get(it.line as usize).map(|l| l.trim()).unwrap_or("");
            out.push_str(&format!(
                "{}:{}:{}: {text}\n",
                kawoosh_systems::fs::display(&it.path),
                it.line + 1,
                it.character + 1
            ));
        }
        let name = format!("*{title}*");
        self.show_in_pane(&name, &out);
        let buffer = self
            .ed
            .buffers
            .iter()
            .find(|(_, b)| b.name == name)
            .map(|(id, _)| id);
        self.locations = crate::compile::Locations {
            buffer,
            ..Default::default()
        };
        let n = items.len();
        self.ed.message = format!("{n} {title} — <CR> opens one, ]q walks them");
    }

    /// The code actions a server offered, as a picker (`picker.lua`'s
    /// `actions` source): a row per action with its kind, searched by
    /// title, what taking it does as the preview — its edit as a diff,
    /// the command it runs — and `⏎` taking one (`lsp action N`).
    fn offer_actions(&mut self, token: u64, actions: Vec<CodeAction>) {
        let Some(request) = &self.lsp.actions_for else {
            return;
        };
        if request.token != token {
            return; // A newer request owns the picker.
        }
        let Some(b) = self.ed.buffers.get(request.buffer) else {
            return;
        };
        if !request.matches(b) {
            self.ed.message = "the text moved since the actions were requested; ask again".into();
            return;
        }
        if actions.is_empty() {
            self.ed.message = "no code actions here".into();
            return;
        }
        let Some(rt) = self.scripting.rt.clone() else {
            self.ed.message = "the code actions picker needs lua".into();
            return;
        };
        let snap: Vec<ActionSnap> = actions
            .iter()
            .enumerate()
            .map(|(i, a)| ActionSnap {
                index: i + 1,
                title: a.title.clone(),
                kind: a.kind.clone().unwrap_or_default(),
                preview: self.action_preview(a),
            })
            .collect();
        rt.set_actions(Some(Rc::new(snap)));
        self.lsp.actions = actions;
        self.run_lua_source("actions", "kawoosh.picker.open(\"actions\")");
    }

    /// What taking `action` does, as lines: each file's edit as a
    /// unified diff against the text as it stands (the buffer's, else
    /// the file's), then the command it runs on the server.
    fn action_preview(&self, action: &CodeAction) -> Vec<String> {
        let mut out = Vec::new();
        for file in action.edit.iter().flatten() {
            let (path, list) = (&file.path, &file.edits);
            let old = match self.ed.buffer_at(path) {
                Some(id) => self.ed.buffers[id].text(),
                None => kawoosh_systems::fs::read(path).unwrap_or_default(),
            };
            let resolved = resolve_edits_in(&old, list);
            if resolved.is_empty() {
                continue;
            }
            let name = kawoosh_systems::fs::relative(path, &self.cwd)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| kawoosh_systems::fs::abbreviate_home(path));
            out.push(format!("--- {name}"));
            out.push(format!("+++ {name}"));
            out.extend(edit_diff(&old, &resolved));
        }
        if let Some((command, arguments)) = &action.command {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(format!("runs `{command}` on the server"));
            for a in arguments {
                out.push(format!("  {a}"));
            }
        }
        if out.is_empty() {
            out.push("changes nothing here".into());
        }
        if out.len() > DIFF_MAX_LINES {
            let more = out.len() - DIFF_MAX_LINES;
            out.truncate(DIFF_MAX_LINES);
            out.push(format!("… {more} more lines"));
        }
        out
    }

    /// Nothing on offer: the actions, and the picker's rows of them.
    fn clear_actions(&mut self) {
        self.lsp.actions.clear();
        if let Some(rt) = &self.scripting.rt {
            rt.set_actions(None);
        }
    }

    /// Action `n` (from 1) of the ones on offer: its edit applied, its
    /// command run on the server. An offer is taken once, against the
    /// text it was made for — its edits are positions in that text — so
    /// a second take, or one after the text moved, asks again.
    fn run_action(&mut self, n: usize) {
        let Some(action) = n
            .checked_sub(1)
            .and_then(|i| self.lsp.actions.get(i))
            .cloned()
        else {
            self.ed.message = "no such action".into();
            return;
        };
        self.clear_actions();
        let Some(request) = self.lsp.actions_for.take() else {
            return;
        };
        let buffer = request.buffer;
        match self.ed.buffers.get(buffer) {
            Some(b) if request.matches(b) => {}
            Some(_) => {
                self.ed.message = "the text moved since the actions were offered; ask again".into();
                return;
            }
            None => {
                self.ed.message = "the buffer the actions were for is gone".into();
                return;
            }
        }
        if let Some(edit) = action.edit
            && !self.apply_workspace_edit(&action.title, edit)
        {
            return;
        }
        if let Some((command, arguments)) = action.command {
            // The server runs it in the workspace of the buffer the
            // actions were asked for, whatever has the keys now.
            self.positional_cmd(Cmd::Execute {
                buffer,
                command,
                arguments,
            });
        }
    }

    /// The diagnostics at the caret (or over the selection): `(start,
    /// end, severity, message)` — what a code action request sends. The
    /// servers' alone: a plugin's diagnostic is nothing a server can fix.
    fn diagnostics_at(
        &self,
        buffer: BufferId,
        range: Range<usize>,
    ) -> Vec<(usize, usize, Diagnostic)> {
        self.diagnostics_here(buffer, range)
            .into_iter()
            .filter(|(_, d)| d.from.is_none())
            .map(|(r, d)| (r.start, r.end, d))
            .collect()
    }

    /// The diagnostics of `buffer` over `range` (at an offset, those
    /// that hold it), each with its range.
    fn diagnostics_here(
        &self,
        buffer: BufferId,
        range: Range<usize>,
    ) -> Vec<(Range<usize>, Diagnostic)> {
        let b = &self.ed.buffers[buffer];
        b.runs(DIAG_LAYER, range.start..range.end.max(range.start + 1))
            .into_iter()
            .map(|r| {
                let d = self
                    .ed
                    .diagnostics
                    .get(buffer, r.tag)
                    .cloned()
                    .unwrap_or_default();
                (r.range, d)
            })
            .collect()
    }

    /// The buffer and offset the caret stands for: a multibuffer's the
    /// file's under it (docs/design/lists.md Decision 4).
    fn caret_in_file(&self) -> Option<(ViewId, BufferId, usize)> {
        let (v, buffer, caret) = self.lsp_at_caret()?;
        match self.ed.multi_at(buffer, caret) {
            Some((src, at)) => Some((v, src, at)),
            None => Some((v, buffer, caret)),
        }
    }

    /// `<C-e>`: every diagnostic under the caret, whole, in a pane —
    /// each headed by its severity and where it came from (`error
    /// ts(2322)`), in a multibuffer the excerpt's file's.
    fn show_diagnostic(&mut self) {
        let Some((_, buffer, caret)) = self.caret_in_file() else {
            return;
        };
        let here = self.diagnostics_here(buffer, caret..caret);
        if here.is_empty() {
            self.ed.message = "no diagnostic under the caret".into();
            return;
        }
        let text = here
            .iter()
            .map(|(_, d)| {
                let origin = d.origin();
                let head = if origin.is_empty() {
                    d.level().to_string()
                } else {
                    format!("{}  {origin}", d.level())
                };
                format!("{head}\n{}", d.message)
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        self.show_in_pane_as(
            "*diagnostic*",
            &format!("{text}\n"),
            None,
            true,
            Place::Under,
        );
    }

    /// `]d` / `[d`: the caret to the next or previous diagnostic's start.
    fn diagnostic_step(&mut self, forward: bool) {
        let Some((v, buffer, caret)) = self.lsp_at_caret() else {
            return;
        };
        // In a multibuffer, the diagnostics its excerpts show (lists.md
        // Decision 4).
        if self.ed.is_multi(buffer) {
            let shown = self.ed.multi_runs(buffer, DIAG_LAYER);
            let target = if forward {
                shown.iter().find(|p| p.0.start > caret)
            } else {
                shown.iter().rev().find(|p| p.0.start < caret)
            };
            match target {
                Some((at, src, run)) => {
                    self.ed.views[v].sels =
                        kawoosh_editor::Selections::single(Selection::point(at.start));
                    if let Some(d) = self.ed.diagnostics.get(*src, run.tag) {
                        self.ed.message = d.first_line().to_string();
                    }
                }
                None => {
                    self.ed.message = if shown.is_empty() {
                        "no diagnostics".into()
                    } else if forward {
                        "no diagnostic after the caret".into()
                    } else {
                        "no diagnostic before the caret".into()
                    };
                }
            }
            return;
        }
        let b = &self.ed.buffers[buffer];
        let mut starts: Vec<usize> = b
            .runs(DIAG_LAYER, 0..b.len())
            .into_iter()
            .map(|r| r.range.start)
            .collect();
        starts.sort_unstable();
        starts.dedup();
        let target = if forward {
            starts.iter().find(|s| **s > caret).copied()
        } else {
            starts.iter().rev().find(|s| **s < caret).copied()
        };
        match target {
            Some(off) => {
                self.ed.views[v].sels = kawoosh_editor::Selections::single(Selection::point(off));
                let here = self.diagnostics_here(buffer, off..off);
                if let Some((_, d)) = here.first() {
                    self.ed.message = d.first_line().to_string();
                }
            }
            None => {
                self.ed.message = if starts.is_empty() {
                    "no diagnostics".into()
                } else if forward {
                    "no diagnostic after the caret".into()
                } else {
                    "no diagnostic before the caret".into()
                };
            }
        }
    }

    /// `grn` bare: the prompt filled with `lsp rename WORD`, the
    /// word under the caret, so the new name is typed over it.
    fn rename_prompt(&mut self) {
        let Some((v, buffer, caret)) = self.lsp_at_caret() else {
            return;
        };
        let (_, word) = word_at(&self.ed.buffers[buffer], caret);
        if word.is_empty() {
            self.ed.message = "no symbol under the caret".into();
            return;
        }
        let pv = self.ed.open_prompt(v, Prompt::Command);
        self.ed.set_field_text(pv, &format!("lsp rename {word}"));
    }

    /// `<C-x>` in insert mode: the completion's candidates as a picker
    /// (`picker.lua`'s `candidates` source) — a row per candidate with
    /// its kind and detail, the query the word typed so far, the
    /// cursor's signature and documentation as the preview — and `⏎`
    /// there takes one (`lsp accept N`). The keys come back to the
    /// text, in insert mode, when the picker closes.
    fn open_candidates(&mut self) {
        let Some((typed, items, at)) = self.completion_list() else {
            self.ed.message = "no candidates".into();
            return;
        };
        // What a server filled in already — the popup's docs of the
        // selection — is the candidate's own; the rest the preview asks
        // for (`kawoosh.lsp.resolve`).
        let snap: Vec<CandidateSnap> = items
            .iter()
            .enumerate()
            .map(|(i, (answer, at))| {
                let it = &answer[*at as usize];
                let filled = it.information();
                CandidateSnap {
                    index: i + 1,
                    insert: it.text().to_string(),
                    label: it.label.clone(),
                    kind: it.kind.to_string(),
                    detail: filled.detail.unwrap_or_default(),
                    documentation: filled.documentation.unwrap_or_default(),
                }
            })
            .collect();
        self.completion.picked = items;
        let Some(rt) = self.scripting.rt.clone() else {
            self.ed.message = "the candidates picker needs lua".into();
            return;
        };
        rt.set_candidates(Some(Rc::new(snap)), at + 1);
        self.lsp.candidates_from = Some(self.layout.focused());
        let query = typed.replace('\\', "\\\\").replace('"', "\\\"");
        self.run_lua_source(
            "candidates",
            &format!("kawoosh.picker.open(\"candidates\", {{ query = \"{query}\" }})"),
        );
    }

    /// The picker holds a snapshot separate from the live ranking. Its
    /// numbers must stop working as soon as the snapshot is withdrawn.
    pub(crate) fn retire_candidate_picker(&mut self) {
        if self.completion.picked.is_empty() {
            return;
        }
        self.completion.picked.clear();
        self.lsp.candidates_from = None;
        if let Some(rt) = &self.scripting.rt {
            rt.set_candidates(None, 0);
            // Only close this picker. Another one may have replaced it.
            if let Err(e) = rt.load_source(
                "completion",
                r#"
                local p = kawoosh.picker.state()
                if p and p.source == "candidates" then kawoosh.picker.close() end
            "#,
            ) {
                log::warn!("closing completion picker: {e}");
            }
        }
    }

    /// `lsp accept N`: candidate N (of the picker's list) into the
    /// buffer being completed, the word typed so far replaced by it,
    /// and the completion done with. The view is the one the picker
    /// was opened from, else any on the buffer.
    fn accept_candidate(&mut self, n: usize) {
        let Some(rt) = self.scripting.rt.clone() else {
            return;
        };
        let Some((items, at)) = self.completion.picked.get(n.wrapping_sub(1)).cloned() else {
            self.ed.message = format!("no candidate {n}");
            return;
        };
        rt.set_candidates(None, 0);
        self.completion.picked.clear();
        let from = self
            .lsp
            .candidates_from
            .take()
            .and_then(|p| self.view_of(p));
        self.completion_take(&items[at as usize], from);
    }

    /// A request about the caret: the document goes first, so the
    /// server answers for the text under the caret and not for the text
    /// of the last frame — a completion asked at the keystroke would
    /// otherwise be answered for the position before the key, with the
    /// candidates of the wrong word, until the next key asked again.
    pub(crate) fn positional_cmd(&mut self, cmd: Cmd) {
        self.push_documents();
        self.lsp.lsp.send(cmd);
    }

    /// `:lsp`: each server, its root and how many documents it holds.
    fn lsp_status_line(&self) -> String {
        if self.lsp.status.is_empty() {
            return "lsp: no servers".into();
        }
        self.lsp
            .status
            .iter()
            .map(|(root, cmd, n, loaded)| {
                format!(
                    "{cmd} @ {} ({n} docs{})",
                    kawoosh_systems::fs::basename(root).unwrap_or_default(),
                    if *loaded > 0 {
                        format!(", {loaded} loaded")
                    } else {
                        String::new()
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("   ")
    }

    /// `:lsp info`, and a click on the title bar's servers: each server
    /// with its root, how many documents it holds and which open
    /// buffers they are, then what it said last (the log's lines from
    /// it, newest last).
    fn lsp_info_text(&self) -> String {
        if self.lsp.status.is_empty() {
            return "no language servers running\n".into();
        }
        let mut out = String::new();
        for (root, cmd, n, loaded) in &self.lsp.status {
            out += &format!(
                "{cmd}\n  root  {}\n  docs  {n}\n",
                kawoosh_systems::fs::abbreviate_home(root)
            );
            if *loaded > 0 {
                out += &format!("  loaded  {loaded}\n");
            }
            let defs: Vec<&ServerDef> =
                self.lsp.defs.iter().filter(|d| &d.command == cmd).collect();
            let languages: Vec<_> = defs
                .iter()
                .flat_map(|d| d.served())
                .map(String::as_str)
                .collect();
            out += &format!("  serves  {}\n", languages.join(" "));
            // Each definition's rules that are set, and where.
            for d in &defs {
                let rules = self.lsp_rules_said(&d.language);
                if !rules.is_empty() {
                    out += &format!("  lsp.{}  {}\n", d.language, rules.join(" "));
                }
            }
            let mut open: Vec<String> = self
                .ed
                .buffers
                .iter()
                .filter(|(_, b)| languages.contains(&&*b.language))
                .filter_map(|(id, b)| {
                    let p = kawoosh_systems::fs::relative(b.path.as_ref()?, root)?;
                    let detached = if self.lsp.detached.contains(&id) {
                        "  (detached)"
                    } else {
                        ""
                    };
                    Some(format!("{}{detached}", p.display()))
                })
                .collect();
            open.sort();
            for p in open {
                out += &format!("        {p}\n");
            }
            // The tail of what this instance said — the one running, not
            // one before a restart there; `:lsp logs` has the rest.
            let said: Vec<&crate::lsp_logs::Said> =
                self.lsp.logs.current(cmd, root).rev().take(20).collect();
            if !said.is_empty() {
                out += "  said  (all of it: :lsp logs)\n";
                for e in said.into_iter().rev() {
                    for (i, line) in e.text.lines().enumerate() {
                        out += if i == 0 { "        " } else { "          " };
                        out += line;
                        out += "\n";
                    }
                }
            }
            out += "\n";
        }
        out
    }

    /// The mode of the focused editor pane's own view — what the LSP's
    /// typing and completion are about — normal while a prompt or a
    /// field has the keys, whatever mode that field is in.
    pub(crate) fn pane_mode(&self) -> Mode {
        if self.ed.prompt_view().is_some() {
            return Mode::Normal;
        }
        self.focused_view()
            .map(|v| self.ed.mode(v))
            .unwrap_or(Mode::Normal)
    }
}

/// The LSP commands: the positional ones need a server up.
pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("lsp definition")
                .when(&["lsp"])
                .doc("go to the definition under the caret"),
            |k, _| {
                if let Some((_, buffer, offset)) = k.lsp_at_attached_caret() {
                    k.positional_cmd(Cmd::Definition { buffer, offset });
                }
            },
        ),
        cmd(
            Spec::new("lsp hover")
                .when(&["lsp"])
                .doc("what the server says of the symbol under the caret"),
            |k, _| {
                if let Some((_, buffer, offset)) = k.lsp_at_attached_caret() {
                    k.lsp.hover_from = Some(buffer);
                    k.positional_cmd(Cmd::Hover { buffer, offset });
                }
            },
        ),
        cmd(
            Spec::new("lsp hover definition")
                .when(&["buffer:*hover*"])
                .doc("in the hover: go to the symbol under the caret, looked up in the workspace"),
            |k, _| k.hover_symbol(HoverThen::Go),
        ),
        cmd(
            Spec::new("lsp hover again")
                .when(&["buffer:*hover*"])
                .doc("in the hover: the hover of the symbol under the caret, from where it is defined"),
            |k, _| k.hover_symbol(HoverThen::Hover),
        ),
        cmd(
            Spec::new("lsp complete")
                .doc("a completion at the caret, from every source, whatever `completion.trigger` says but `off`"),
            |k, _| k.completion_ask(),
        ),
        cmd(
            Spec::new("lsp candidates")
                .doc("the completion's candidates as a picker: kind, signature, documentation"),
            |k, _| k.open_candidates(),
        ),
        cmd(
            Spec::new("lsp accept")
                .args(Args::new(&[ArgKind::Text]))
                .doc("candidate N of the picker's list into the buffer being completed"),
            |k, ctx| match ctx.args.first().and_then(|a| a.parse().ok()) {
                Some(n) => k.accept_candidate(n),
                None => k.ed.message = "accept which? (lsp accept N)".into(),
            },
        ),
        cmd(
            Spec::new("lsp rename")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("rename the symbol under the caret to NAME; bare, the prompt filled with the name to edit"),
            |k, ctx| {
                if ctx.args.is_empty() {
                    k.rename_prompt();
                    return;
                }
                let new_name = ctx.args.join(" ");
                k.lsp_request("rename", |c| c.rename, move |buffer, offset| Cmd::Rename {
                    buffer,
                    offset,
                    new_name: new_name.clone(),
                });
            },
        ),
        cmd(
            Spec::new("lsp references").doc("the places the symbol under the caret is used, as a list"),
            |k, _| {
                k.lsp_request("references", |c| c.references, |buffer, offset| Cmd::References {
                    buffer,
                    offset,
                })
            },
        ),
        cmd(
            Spec::new("lsp type definition").doc("go to the type of the symbol under the caret"),
            |k, _| {
                k.lsp_request("type definition", |c| c.type_definition, |buffer, offset| {
                    Cmd::TypeDefinition { buffer, offset }
                })
            },
        ),
        cmd(
            Spec::new("lsp implementation")
                .doc("go to where the symbol under the caret is implemented; several are a list"),
            |k, _| {
                k.lsp_request("implementation", |c| c.implementation, |buffer, offset| {
                    Cmd::Implementation { buffer, offset }
                })
            },
        ),
        cmd(
            Spec::new("lsp declaration").doc("go to where the symbol under the caret is declared"),
            |k, _| {
                k.lsp_request("declaration", |c| c.declaration, |buffer, offset| {
                    Cmd::Declaration { buffer, offset }
                })
            },
        ),
        cmd(
            Spec::new("lsp hints")
                .doc("inlay hints — types, parameter names — on or off for the session (`lsp.inlay_hints`)"),
            |k, _| {
                let on = k.ed.settings.bool("lsp.inlay_hints") != Some(true);
                k.ed.settings.set(
                    kawoosh_editor::settings::Layer::Session,
                    "lsp.inlay_hints",
                    kawoosh_editor::Setting::Bool(on),
                );
                k.ed.message = format!("inlay hints {}", if on { "on" } else { "off" });
            },
        ),
        cmd(
            Spec::new("lsp diagnostics")
                .doc("the servers' diagnostics shown or hidden for the session, the servers running on (`lsp.diagnostics`); `:lsp toggle diagnostics` for one server"),
            |k, _| {
                let on = k.ed.settings.bool("lsp.diagnostics") == Some(false);
                k.ed.settings.set(
                    kawoosh_editor::settings::Layer::Session,
                    "lsp.diagnostics",
                    kawoosh_editor::Setting::Bool(on),
                );
                k.ed.message = format!("lsp diagnostics {}", if on { "shown" } else { "hidden" });
            },
        ),
        cmd(
            Spec::new("lsp action")
                .args(Args::new(&[ArgKind::Text]))
                .doc("the code actions at the caret (or over the selection) in a picker; `lsp action N` runs the Nth offered"),
            |k, ctx| {
                if let Some(n) = ctx.args.first().and_then(|a| a.parse::<usize>().ok()) {
                    k.run_action(n);
                    return;
                }
                let Some((v, buffer, _)) = k.lsp_at_caret() else {
                    return;
                };
                let sel = k.ed.views[v].sels.primary();
                let range = sel.anchor.min(sel.head)..sel.anchor.max(sel.head);
                let diagnostics = k.diagnostics_at(buffer, range.clone());
                k.clear_actions();
                k.lsp.next_ask += 1;
                let token = k.lsp.next_ask;
                let b = &k.ed.buffers[buffer];
                k.lsp.actions_for = Some(ActionRequest {
                    token,
                    buffer,
                    version: b.version(),
                    path: b.path.clone(),
                });
                k.lsp_request("code actions", |c| c.code_action, move |buffer, _| Cmd::CodeAction {
                    token,
                    buffer,
                    start: range.start,
                    end: range.end,
                    diagnostics: diagnostics.clone(),
                });
            },
        ),
        cmd(
            Spec::new("lsp format").doc("format the buffer through its server"),
            |k, _| {
                // The buffer's own indent — its language's, its
                // `.editorconfig`'s — as the server's options.
                let Some((_, id, _)) = k.lsp_at_caret() else { return };
                if let Err(e) = k.lsp_format_buffer_with(id, k.ed.shiftwidth_in(id), k.ed.expandtab_in(id), crate::format::Then::Apply) {
                    k.ed.message = e;
                }
            },
        ),
        cmd(
            Spec::new("lsp diagnostic").doc("the diagnostic under the caret, in a pane"),
            |k, _| k.show_diagnostic(),
        ),
        cmd(
            Spec::new("lsp diagnostic next").doc("the caret to the next diagnostic"),
            |k, _| k.diagnostic_step(true),
        ),
        cmd(
            Spec::new("lsp diagnostic prev").doc("the caret to the previous diagnostic"),
            |k, _| k.diagnostic_step(false),
        ),
        cmd(
            Spec::new("lsp").doc("the servers running, and what they hold"),
            |k, _| k.ed.message = k.lsp_status_line(),
        ),
        cmd(
            Spec::new("lsp restart")
                .args(Args::new(&[ArgKind::Language]))
                .doc("stop the language's server — bare, every one running or wanted by an open file — and start it again; one not found is looked for again, on the shell's PATH as it is now"),
            |k, ctx| {
                let language = ctx.args.first().cloned();
                k.lsp_restart(language.as_deref());
            },
        ),
        cmd(
            Spec::new("lsp install")
                .args(Args::new(&[ArgKind::Language]))
                .doc("install and start the server of the caret's language or LANGUAGE in the background. See :lsp logs install for output"),
            |k, ctx| {
                let language = ctx.args.first().cloned();
                k.lsp_install(language.as_deref());
            },
        ),
        cmd(
            Spec::new("lsp update")
                .args(Args::new(&[ArgKind::Language]))
                .doc("update all managed servers or LANGUAGE in the background. See :lsp logs install for output"),
            |k, ctx| {
                let language = ctx.args.first().cloned();
                k.lsp_update(language.as_deref());
            },
        ),
        cmd(
            Spec::new("lsp detach")
                .doc("the caret's file taken from its language servers — its diagnostics and hints gone, nothing sent or asked — until `:lsp attach`; highlighting stays"),
            |k, _| k.lsp_detach(),
        ),
        cmd(
            Spec::new("lsp attach").doc("a file `:lsp detach` took sent to its language servers again"),
            |k, _| k.lsp_attach(),
        ),
        cmd(
            Spec::new("lsp servers")
                .doc("every language server there is to run, in a pane: running, off, found or missing, and how to install a missing one"),
            |k, _| {
                let text = k.lsp_servers_text();
                k.show_in_pane("*lsp servers*", &text);
            },
        ),
        cmd(
            Spec::new("lsp info")
                .alias(&["lspinfo"])
                .doc("the servers in a pane: each one's root, documents and what it said last"),
            |k, _| {
                let text = k.lsp_info_text();
                k.show_in_pane("*lsp*", &text);
            },
        ),
    ]
}

/// A server's edits as byte ranges in the buffer as it is, ascending,
/// one overlapping an earlier one dropped.
pub(crate) fn resolve_edits(buf: &Buffer, edits: &[TextEdit]) -> Vec<(Range<usize>, String)> {
    resolve_edits_in(&buf.text(), edits)
}

/// [`resolve_edits`] against `text`.
fn resolve_edits_in(text: &str, edits: &[TextEdit]) -> Vec<(Range<usize>, String)> {
    let at = offsets_of_positions(
        text,
        &edits
            .iter()
            .flat_map(|e| [e.start, e.end])
            .collect::<Vec<_>>(),
    );
    let mut out: Vec<(Range<usize>, String)> = edits
        .iter()
        .zip(at.chunks(2))
        .map(|(e, at)| (at[0]..at[1].max(at[0]), e.text.clone()))
        .collect();
    out.sort_by_key(|(r, _)| (r.start, r.end));
    let mut last_end = 0;
    out.retain(|(r, _)| {
        let ok = r.start >= last_end;
        if ok {
            last_end = r.end;
        }
        ok
    });
    out
}

/// `edits` (sorted, disjoint byte ranges of `old`) as the hunks of a
/// unified diff — `@@ -a,b +c,d @@`, then the lines — each with
/// [`DIFF_CONTEXT`] lines around it, edits that near each other in one.
fn edit_diff(old: &str, edits: &[(Range<usize>, String)]) -> Vec<String> {
    // Where each line starts, and one past the end.
    let mut starts = vec![0];
    starts.extend(old.match_indices('\n').map(|(i, _)| i + 1));
    if *starts.last().unwrap() < old.len() {
        starts.push(old.len());
    }
    let lines = starts.len() - 1;
    let line_of = |off: usize| starts.partition_point(|s| *s <= off).saturating_sub(1);
    // Edits grouped by their lines with the context about them: the
    // first line, the last, and which edits.
    let mut groups: Vec<(usize, usize, Range<usize>)> = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let first = line_of(e.0.start).min(lines.saturating_sub(1));
        let last = line_of(e.0.end.saturating_sub(1).max(e.0.start)).max(first);
        let lo = first.saturating_sub(DIFF_CONTEXT);
        let hi = (last + DIFF_CONTEXT).min(lines.saturating_sub(1));
        match groups.last_mut() {
            Some(g) if lo <= g.1 + 1 => {
                g.1 = g.1.max(hi);
                g.2.end = i + 1;
            }
            _ => groups.push((lo, hi, i..i + 1)),
        }
    }
    let mut out = Vec::new();
    let mut shift: isize = 0;
    for (lo, hi, group) in groups {
        let from = starts[lo];
        let to = starts.get(hi + 1).copied().unwrap_or(old.len()).max(from);
        let mut new = String::new();
        let mut at = from;
        for (r, text) in &edits[group] {
            new.push_str(&old[at..r.start.max(at)]);
            new.push_str(text);
            at = r.end.max(at);
        }
        new.push_str(&old[at.min(to)..to]);
        let a: Vec<&str> = old[from..to].lines().collect();
        let b: Vec<&str> = new.lines().collect();
        let mut ops = line_ops(&a, &b);
        // The context the group took, trimmed to what the change
        // leaves about it.
        let lead = ops.iter().take_while(|(o, _)| *o == ' ').count();
        let trail = ops.iter().rev().take_while(|(o, _)| *o == ' ').count();
        if lead == ops.len() {
            continue;
        }
        ops.truncate(ops.len() - trail.saturating_sub(DIFF_CONTEXT));
        let skip = lead.saturating_sub(DIFF_CONTEXT);
        ops.drain(..skip);
        let count = |side: char| ops.iter().filter(|(o, _)| *o == ' ' || *o == side).count();
        let old_start = lo + skip;
        out.push(format!(
            "@@ -{},{} +{},{} @@",
            old_start + 1,
            count('-'),
            (old_start as isize + shift).max(0) + 1,
            count('+')
        ));
        out.extend(ops.iter().map(|(o, l)| format!("{o}{l}")));
        shift += b.len() as isize - a.len() as isize;
    }
    out
}

/// `a` into `b` line by line: `' '` kept, `'-'` gone, `'+'` added —
/// by their longest common run, removals before additions in a change.
/// A group past what a table should hold is replaced whole.
fn line_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(char, &'a str)> {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > 1 << 20 {
        let mut out: Vec<(char, &str)> = a.iter().map(|l| ('-', *l)).collect();
        out.extend(b.iter().map(|l| ('+', *l)));
        return out;
    }
    // `lcs[i][j]`: the longest common run of `a[i..]` and `b[j..]`.
    let mut lcs = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[at(i, j)] = if a[i] == b[j] {
                lcs[at(i + 1, j + 1)] + 1
            } else {
                lcs[at(i + 1, j)].max(lcs[at(i, j + 1)])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::with_capacity(n + m));
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push((' ', a[i]));
            (i, j) = (i + 1, j + 1);
        } else if i < n && (j == m || lcs[at(i + 1, j)] >= lcs[at(i, j + 1)]) {
            out.push(('-', a[i]));
            i += 1;
        } else {
            out.push(('+', b[j]));
            j += 1;
        }
    }
    out
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// A path for a line, the home as `~`.
fn home_short(path: &Path) -> String {
    kawoosh_systems::fs::abbreviate_home(path)
}

#[cfg(test)]
mod tests {
    use super::edit_diff;

    #[test]
    fn auto_keeps_manual_hints_for_servers_outside_the_primary_offer() {
        use kawoosh_editor::{Layer, Setting};
        use kawoosh_systems::servers::{Manager, Package};
        for (conditional, project, dismissed, hint) in [
            (false, false, false, false),
            (true, false, false, true),
            (false, true, false, true),
            (true, false, true, false),
        ] {
            let mut app = super::Kawoosh::new("demo", "");
            let id = app.ed.views[app.focused_view().unwrap()].buffer;
            let root = app.cwd.clone();
            app.ed.buffers[id].path = Some(root.join("file.demo"));
            app.ed.buffers[id].language = "demo".into();
            app.ed
                .settings
                .set(Layer::User, "lsp.install", Setting::Str("auto".into()));
            if project {
                app.ed.settings.set(
                    Layer::Project,
                    "lsp.demo.install.npm",
                    Setting::Str("demo-ls".into()),
                );
            }
            if dismissed {
                app.dismiss_download(super::Suggestion::Server("demo").identity().key);
            }
            app.lsp.defs = vec![super::ServerDef {
                language: "demo".into(),
                command: "demo-ls".into(),
                package: Some(Package::new(Manager::Npm, &["demo-ls"], &[])),
                when: if conditional {
                    vec!["demo.json".into()]
                } else {
                    vec![]
                },
                ..Default::default()
            }];
            app.lsp_off("demo".into(), "demo-ls".into(), None, Some(&root));
            assert_eq!(
                app.notes
                    .shown
                    .iter()
                    .any(|n| n.text.contains(":lsp install demo")),
                hint
            );
        }
    }

    #[test]
    fn lsp_install_offer_uses_the_selected_server_and_nearest_workspace() {
        let mut app = super::Kawoosh::new("main.tsx", "");
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        let root = app.cwd.join("project");
        let inner = root.join("subproject");
        app.ed.buffers[id].path = Some(inner.join("main.tsx"));
        app.ed.buffers[id].language = "tsx".into();
        let server = super::ServerDef {
            language: "custom".into(),
            command: "custom-ls".into(),
            install: "install-custom".into(),
            ..Default::default()
        };
        app.lsp.defs.push(server.clone());
        app.lsp
            .order
            .insert("tsx".into(), vec![server.command.clone()]);
        let fail = |app: &mut super::Kawoosh, path: &std::path::Path, why| {
            app.lsp_off(
                server.language.clone(),
                server.command.clone(),
                why,
                Some(path),
            );
        };
        fail(&mut app, &root, None);
        assert!(
            matches!(app.lsp_install_status(), Some(super::ServerInstall::Available(def, _)) if def.language == "custom")
        );
        fail(&mut app, &inner, Some("refused initialization".into()));
        assert!(app.lsp_install_status().is_none());
        fail(&mut app, &inner, None);
        assert!(app.lsp_install_status().is_some());
        app.lsp.status.push((inner, server.command, 1, 0));
        assert!(app.lsp_install_status().is_none());
    }

    #[test]
    fn following_the_bar_counts_the_width_of_a_preceding_hint() {
        use kawoosh_editor::{Layer, Setting};
        let mut app = super::Kawoosh::new("sample.txt", "abcdef");
        app.ed
            .settings
            .set(Layer::Session, "lsp.inlay_hints", Setting::Bool(true));
        let mut d = crate::harness::Harness::new(260., 200.);
        d.frame(&mut app);
        let id = app.ed.views[app.focused_view().unwrap()].buffer;
        let hint = "very wide hint ".repeat(4);
        app.lsp
            .hints
            .insert(id, (app.ed.buffers[id].version(), vec![(1, hint.clone())]));
        d.keys(&mut app, "A");
        let nodes = d.core.nodes();
        assert!(
            nodes
                .iter()
                .any(|n| n.text.as_deref() == Some(hint.as_str()))
        );
        let column = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("lines"))
            .unwrap()
            .rect;
        let tail = nodes
            .iter()
            .find(|n| n.text.as_deref() == Some("bcdef"))
            .unwrap();
        let bar = nodes
            .iter()
            .find(|n| n.parent == tail.parent && n.float && n.rect.w == 2.)
            .unwrap()
            .rect;
        assert!(
            bar.x >= column.x && bar.x + bar.w <= column.x + column.w,
            "{bar:?} in {column:?}"
        );
    }

    #[test]
    fn a_workspace_edit_waits_for_every_target_to_be_editable() {
        use kawoosh_systems::lsp::{DocumentEdit, TextEdit};
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        for file in [&a, &b] {
            std::fs::write(file, "foo").unwrap();
        }
        let mut app = super::Kawoosh::from_file(&a);
        let first = app.ed.views[app.focused_view().unwrap()].buffer;
        let second = app.open_on_io_thread(&app.resolve(&b), 3);
        let rename = |path| DocumentEdit {
            path,
            expected: None,
            edits: vec![TextEdit {
                start: (0, 0),
                end: (0, 3),
                text: "bar".into(),
            }],
        };
        let batch = vec![rename(a), rename(b)];
        assert!(!app.apply_workspace_edit("rename", batch.clone()));
        assert_eq!(app.ed.buffers[first].text(), "foo");
        app.wait_for_open();
        app.ed.buffers[second].read_only = true;
        assert!(!app.apply_workspace_edit("rename", batch.clone()));
        assert_eq!(app.ed.buffers[first].text(), "foo");
        app.ed.buffers[second].read_only = false;
        let mut batch = batch;
        batch[1].expected = Some(kawoosh_systems::lsp::EditBase::Preloaded("old".into()));
        assert!(!app.apply_workspace_edit("rename", batch.clone()));
        assert_eq!(app.ed.buffers[first].text(), "foo");
        batch[1].expected = Some(kawoosh_systems::lsp::EditBase::Preloaded("foo".into()));
        assert!(app.apply_workspace_edit("rename", batch));
        assert_eq!(app.ed.buffers[first].text(), "bar");
        assert_eq!(app.ed.buffers[second].text(), "bar");
    }

    #[test]
    fn an_edit_is_a_diff_with_context_and_far_edits_are_hunks_of_their_own() {
        let old: String = (1..=12).map(|i| format!("l{i}\n")).collect();
        let at = |s: &str| old.find(s).unwrap();
        // A line added after l2, and l10 gone: two hunks, the second's
        // new side one line further on.
        let edits = vec![
            (at("l3")..at("l3"), "new\n".to_string()),
            (at("l10")..at("l11"), String::new()),
        ];
        assert_eq!(
            edit_diff(&old, &edits),
            [
                "@@ -1,4 +1,5 @@",
                " l1",
                " l2",
                "+new",
                " l3",
                " l4",
                "@@ -8,5 +9,4 @@",
                " l8",
                " l9",
                "-l10",
                " l11",
                " l12",
            ]
        );
        // Near each other, one hunk; the last line without a newline.
        let old = "a\nb\nc";
        let edits = vec![(0..1, "A".to_string()), (4..5, "C".to_string())];
        assert_eq!(
            edit_diff(old, &edits),
            ["@@ -1,3 +1,3 @@", "-a", "+A", " b", "-c", "+C"]
        );
    }
}
