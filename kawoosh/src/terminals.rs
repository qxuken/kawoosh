//! Terminal panes (milestone 4): the `term` facade behind each pane, keys
//! encoded to bytes, the escape to normal mode's keys, scrollback into a buffer, and
//! the locations pattern table that turns `src/main.rs:42` under the
//! pointer into an open file (mvp.md Decisions 3, 3b, 5c).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kawoosh_doc::Buffer;
use kawoosh_editor::keymap::{LEADER, parse_notation, stroke_of};
use kawoosh_editor::{ArgKind, Args, Editor, KeyStroke, Lookup, Mode, Selection, Spec};
use kawoosh_systems::io::PtyOutput;
use kawoosh_term::{TermSize, Terminal, encode_key, encode_super_key};
use kui_native::{CellSelection, Core, Drag, DragPhase, Key, KeyPress};

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::layout::{Content, PaneId, Place};
use crate::links::Target;

pub type TermId = u64;

/// The parsing a frame does of the terminals' output, at most. A flood
/// of output takes this of every frame and leaves the rest to the next,
/// the window drawing and its keys heard between (a `^C` among them);
/// the reader waits meanwhile ([`PTY_HELD`]). What a frame at 120 Hz
/// has left after drawing a full-window grid: measured with a 512 MB
/// `cat` on a 237×109 grid, 6 ms kept every frame in its refresh and
/// 8 ms made every other one miss it — fewer frames, and less parsed.
///
/// [`PTY_HELD`]: kawoosh_systems::io::PTY_HELD
const PTY_BUDGET: Duration = Duration::from_millis(6);

/// The output parsed at a go, each terminal with some in turn: a
/// fraction of a millisecond, so the budget is kept to near it.
const PTY_CHUNK: usize = 64 * 1024;

/// A terminal's output on its way to its screen: what its pty's reader
/// holds, and what the frame took of it and has not yet parsed.
pub struct Flow {
    output: PtyOutput,
    taken: Vec<u8>,
    /// How far into `taken` was parsed.
    at: usize,
}

/// A link's cells on a terminal's screen: a row and its columns, for
/// each row it is on.
pub(crate) type LinkCells = Vec<(usize, std::ops::Range<usize>)>;

/// A link on a terminal's screen ([`Kawoosh::term_link`]).
struct TermLink {
    target: Target,
    /// The screen rows it covers and their columns: more than one when
    /// a long line wrapped it.
    rows: LinkCells,
    /// The address a program printed with it (OSC 8), where the text
    /// need not be it.
    uri: Option<String>,
    /// Where a relative path is looked for.
    bases: Vec<PathBuf>,
}

/// A port on a host's loopback for one terminal's way back to this
/// window (`-R`): from the high range, different for each terminal —
/// two sessions asking the master for one port would lose the second's.
fn remote_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.write_u32(std::process::id());
    20_000 + (h.finish() % 40_000) as u16
}

/// A terminal spawned as one step among the process's spawns
/// (`kawoosh_systems::spawn`): its pty opened and its shell started with
/// no language server or job started in between, which would take the
/// pty's sides with it — and the window would wait in here on a shell
/// that had started long since.
fn in_a_pty<T>(spawn: impl FnOnce() -> T) -> T {
    let _held = kawoosh_systems::spawn::lock();
    spawn()
}

#[derive(Default)]
pub struct Terminals {
    /// Grid ownership outlasts focus changes between frames.
    pub(crate) grids: HashMap<TermId, Key>,
    /// Esc consumed by a shortcut or selection owns its repeats until key-up.
    esc_consumed: bool,
    /// Geometry only. A live kui selection could be copied without clipboard marks.
    pub(crate) private_selection: Option<(TermId, CellSelection)>,
    /// Grid drags omit the click count, so remember the initial press
    /// and the complete word or line it selected, even across reversals.
    pub(crate) press_clicks: u8,
    drag_unit: Option<CellSelection>,
    pub map: HashMap<TermId, Terminal>,
    /// Each terminal's output from its pty, while the pty is read.
    flows: HashMap<TermId, Flow>,
    /// The terminals with output to parse: its reader said so, or a
    /// frame's budget left some. In order, for each to have its turn.
    pub flowing: BTreeSet<TermId>,
    /// Terminals whose pty closed while their output was still to
    /// parse: closed once it is, the output on screen before the close.
    closing: HashSet<TermId>,
    /// The bell's sound, registered with kui the first time one rings.
    bell_sound: Option<kui_native::SoundId>,
    /// When the bell was last heard: at most one in [`BELL_GAP`].
    bell_at: Option<std::time::Instant>,
    next: TermId,
    /// The presses the ptys were sent under kitty's keyboard protocol and
    /// have not seen come up: a release is the program's only when its
    /// press was (terminal-keys.md Decision 5) — the escape's, a kept
    /// chord's, never.
    pub held: Vec<KeyPress>,
    /// Raw set by hand (`terminal raw`, `<C-\>r`), for the foreground
    /// process group in front when it was set: it holds while that
    /// program is in front — the shell's through an `ls` — and the next
    /// program is `terminal.raw`'s to say (terminal-keys.md Decision 2).
    pub raw: HashMap<TermId, (Option<i32>, bool)>,
    /// The keys typed since `terminal.escape` in a terminal pane
    /// (terminal-keys.md Decision 1): normal mode's, looked up as they
    /// come, the which-key open on them. None while the pty has them.
    pub escape: Option<Vec<String>>,
    /// The wheel's fraction of a line carried per terminal.
    pub carry: HashMap<TermId, f32>,
    /// Focused terminal, first visible history row, and when to offer copy mode.
    pub(crate) copy_pause: Option<(TermId, usize, f64)>,
    pub(crate) used_copy_mode: bool,
    pub(crate) copy_hint: Option<kawoosh_editor::ViewId>,
    /// The scrollback buffers open, each with the terminal it stands in
    /// for: `q` in one goes back to it (`scrollback close`).
    pub scrollbacks: HashMap<kawoosh_doc::BufferId, Scrollback>,
    /// What each terminal was started for — a session starts a shell
    /// again, and a tool that says `restore`, but not `:term CMD`.
    pub spawned: HashMap<TermId, Spawned>,
    /// Terminals a session brought back, their panes made and their
    /// processes not yet: started on the next frame, once the command
    /// socket is up and `$EDITOR` can reach this window.
    pub pending: Vec<(TermId, Pending)>,
    environment_pending: Vec<EnvironmentPending>,
    /// Kept terminals whose process ended (a `:!CMD`'s, [`Spawned::keep`]),
    /// with how it did: the pane stays, its output there to read, and
    /// every key is normal mode's — `r` runs the line again, `q` closes.
    pub done: HashMap<TermId, Option<kawoosh_term::Exit>>,
    /// Recordings playing, each in its terminal of no process
    /// (`term_cast`), which is [`Terminals::done`]'s too.
    pub replays: HashMap<TermId, crate::term_cast::Replay>,
}

/// The live terminal can change directories while its output is frozen.
pub struct Scrollback {
    pub terminal: TermId,
    pub cwd: Option<PathBuf>,
}

/// What a terminal was started for: a command (none for the shell),
/// and the tool it is, if one.
#[derive(Clone, Debug, Default)]
pub struct Spawned {
    /// Concealed arguments must not appear in titles or be retained for rerun.
    pub private: bool,
    pub cmd: Option<String>,
    pub tool: Option<String>,
    /// A `:!CMD`'s: the directory its line ran in. Its pane outlives
    /// the process ([`Terminals::done`]), for `r` to run it there again.
    pub keep: Option<PathBuf>,
    /// A kept one's program and arguments, run with no shell between
    /// ([`Kawoosh::spawn_bang_argv`]): what `r` runs again.
    pub argv: Option<Vec<String>>,
    /// On successful exit, refresh probes or restart the installed server.
    pub(crate) install: Option<crate::lsp_installs::ProcessTask>,
    /// A shell's, when it is not `terminal.shell`'s: the one
    /// `:terminal shell NAME` named, started again as that one.
    pub shell: Option<String>,
}

/// A terminal to start: in `cwd`, the tool's command or the shell —
/// `shell`, or `terminal.shell`'s.
#[derive(Clone, Debug)]
pub struct Pending {
    pub cwd: PathBuf,
    pub tool: Option<String>,
    pub shell: Option<String>,
}

struct EnvironmentPending {
    id: TermId,
    instance: kawoosh_term::Instance,
    cwd: PathBuf,
    shell: Option<String>,
    cmd: Option<String>,
    argv: Option<Vec<String>>,
    input: PendingInput,
    recording: Option<(PathBuf, bool)>,
    answer: std::sync::mpsc::Receiver<kawoosh_systems::project_env::Environment>,
}

/// Keep early keystrokes bounded while a provider is preparing a process.
const PENDING_INPUT_LIMIT: usize = 64 * 1024;

#[derive(Default)]
struct PendingInput(Vec<u8>);

impl Drop for PendingInput {
    fn drop(&mut self) {
        text_buffer::wipe(&mut self.0);
    }
}

impl Terminals {
    pub(crate) fn selection_for(&self, id: TermId) -> Option<CellSelection> {
        self.private_selection
            .filter(|(owner, _)| *owner == id)
            .map(|(_, s)| s)
    }

    // Use kui's grid math synchronously, then disarm native Copy before
    // returning control to the window.
    pub(crate) fn take_selection(&mut self, id: TermId, core: &mut Core) {
        self.private_selection = core.cell_selection().map(|s| (id, s));
        core.clear_selection();
    }

    // During reconnect the finished screen can still live in the map,
    // but all input already belongs to the pending launch.
    pub(crate) fn input_instance(&self, id: TermId) -> Option<kawoosh_term::Instance> {
        self.environment_pending
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.instance)
            .or_else(|| self.map.get(&id).map(Terminal::instance))
    }

    pub(crate) fn preparing(&self, id: TermId) -> bool {
        self.environment_pending.iter().any(|p| p.id == id)
    }

    /// The launch directory remains available before a process exists.
    pub(crate) fn cwd(&self, id: TermId) -> Option<PathBuf> {
        self.environment_pending
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.cwd.clone())
            .or_else(|| self.map.get(&id).and_then(|t| t.cwd()))
            .or_else(|| {
                self.pending
                    .iter()
                    .find(|(t, _)| *t == id)
                    .map(|(_, p)| p.cwd.clone())
            })
    }

    pub(crate) fn record_after_environment(
        &mut self,
        id: TermId,
        path: PathBuf,
        private: bool,
    ) -> bool {
        if let Some(p) = self.environment_pending.iter_mut().find(|p| p.id == id) {
            p.recording = Some((path, private));
            true
        } else {
            false
        }
    }

    pub(crate) fn pending_recording(&self, id: TermId) -> bool {
        self.environment_pending
            .iter()
            .any(|p| p.id == id && p.recording.is_some())
    }

    pub(crate) fn cancel_pending_recording(&mut self, id: TermId) -> bool {
        self.environment_pending
            .iter_mut()
            .find(|p| p.id == id)
            .is_some_and(|p| p.recording.take().is_some())
    }

    pub fn add(&mut self, t: Terminal) -> TermId {
        let id = self.reserve();
        self.map.insert(id, t);
        id
    }

    /// A number for a terminal to come.
    pub fn reserve(&mut self) -> TermId {
        self.next += 1;
        self.next
    }

    /// Terminal `id` gone: its screen, and its output — the reader, if
    /// it still reads, let go.
    pub fn forget(&mut self, id: TermId) {
        if self.selection_for(id).is_some() {
            self.private_selection = None;
        }
        self.environment_pending.retain(|p| p.id != id);
        self.map.remove(&id);
        self.flows.remove(&id);
        self.flowing.remove(&id);
        self.closing.remove(&id);
        self.replays.remove(&id);
    }
}

/// Where a terminal's view goes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TermScroll {
    /// Pages into history (positive) or back toward the bottom.
    Page(i32),
    Top,
    Bottom,
}

/// The shortest time between two bells heard: a program that prints a
/// stream of BELs is one chime, not a buzz.
pub const BELL_GAP: std::time::Duration = std::time::Duration::from_millis(250);

impl Kawoosh {
    // Spawn errors can include the executable and arguments. Sanitize
    // them before the command or the deferred launch publishes a message.
    fn private_spawn_error(&mut self) {
        text_buffer::wipe_string(&mut self.ed.message);
        self.ed.message = "cannot spawn a terminal for a private command".into();
    }

    pub(crate) fn open_command_terminal(&mut self, id: Option<TermId>, private: bool) {
        let Some(id) = id else {
            if private {
                self.private_spawn_error();
            }
            return;
        };
        if private {
            let spawned = self.terms.spawned.entry(id).or_default();
            spawned.private = true;
            for mut line in [spawned.cmd.take(), spawned.shell.take()]
                .into_iter()
                .flatten()
            {
                text_buffer::wipe_string(&mut line);
            }
        }
        self.fill_or_open(self.terminal_place(), Content::Terminal(id));
    }

    /// The bells of the frame (roadmap step 29): a BEL from any
    /// terminal, and the editor's own when `editor.bell` is on (off by
    /// default — a search that finds nothing). `terminal.bell` says what a
    /// terminal's does: `sound` (the default) a short chime, `visual`
    /// none, `off` nothing at all. Unless off, a terminal not on screen
    /// marks its tab, i3's urgent workspace, until the tab is visited.
    pub(crate) fn ring_bells(&mut self, ui: &mut kui_native::Ui<'_>) {
        let rang: Vec<TermId> = self
            .terms
            .map
            .iter_mut()
            .filter_map(|(id, t)| std::mem::take(&mut t.bell).then_some(*id))
            .collect();
        let editor =
            std::mem::take(&mut self.ed.bell) && self.ed.settings.bool("editor.bell") == Some(true);
        let active = self.layout.tab;
        if let Some(t) = self.layout.tabs.get_mut(active) {
            t.bell = false;
        }
        if rang.is_empty() && !editor {
            return;
        }
        let how = self
            .ed
            .settings
            .str("terminal.bell")
            .unwrap_or("sound")
            .to_string();
        let mut sound = editor;
        if how != "off" && !rang.is_empty() {
            sound |= how == "sound";
            let shown = self.layout.visible_panes();
            for id in &rang {
                let Some(pane) = self
                    .layout
                    .panes
                    .iter()
                    .find(|(_, c)| matches!(c, Content::Terminal(t) if t == id))
                    .map(|(p, _)| *p)
                else {
                    continue;
                };
                if shown.contains(&pane) {
                    continue;
                }
                for (i, tab) in self.layout.tabs.iter_mut().enumerate() {
                    let mut ps = Vec::new();
                    tab.panes(&mut ps);
                    if i != active && ps.contains(&pane) {
                        tab.bell = true;
                    }
                }
            }
        }
        let now = std::time::Instant::now();
        if !sound || self.terms.bell_at.is_some_and(|t| now - t < BELL_GAP) {
            return;
        }
        self.terms.bell_at = Some(now);
        let id = *self.terms.bell_sound.get_or_insert_with(|| {
            ui.core()
                .add_sound(kui_native::audio::blip(44_100, 988.0, 120.0, 0.25))
        });
        ui.play(id, kui_native::PlayOptions::default());
    }

    /// Spawns a shell (or `cmd`) sized for a pane, with the `$EDITOR`
    /// handoff in its environment (Decision 3b).
    pub fn spawn_terminal(&mut self, cmd: Option<&str>, cwd: Option<&Path>) -> Option<TermId> {
        self.spawn_terminal_as(None, None, cmd, cwd)
    }

    /// `:terminal shell NAME`'s: a terminal whose own process is the
    /// shell `name`, whatever `terminal.shell` and `$SHELL` say — no
    /// shell of theirs between, as `:terminal NAME` would run it. Kept
    /// by a session as that shell.
    pub fn spawn_shell(&mut self, name: &str, cwd: Option<&Path>) -> Option<TermId> {
        let t = self.spawn_terminal_as(None, Some(name), None, cwd)?;
        self.terms.spawned.entry(t).or_default().shell = Some(name.to_string());
        Some(t)
    }

    /// The directory of what is in front: a terminal's, where its shell
    /// is; a Lua view's, what its `here` says (`:du`'s directory); a
    /// listing's, the directory it lists; a file's, the one it is in;
    /// else the working directory. Where `:terminal here` starts.
    pub(crate) fn here_dir(&self) -> PathBuf {
        if let Some(d) = self.term_of_focused().and_then(|t| self.terms.cwd(t)) {
            return d;
        }
        let focused = self.layout.focused();
        if let Some(Content::Lua(name)) = self.layout.content(focused)
            && let Some(d) = self
                .scripting
                .rt
                .as_ref()
                .and_then(|rt| rt.view_here(&name, focused))
        {
            return d;
        }
        let from_buffer = self.focused_view().and_then(|v| {
            let b = self.ed.buffer_of(v);
            // A listing is named for the directory it lists (`dir.lua`'s
            // `PREFIX`); it is no file, so `%` there stays refused.
            let listed = (b.language.as_ref() == "dir")
                .then(|| b.name.strip_prefix("dir: "))
                .flatten()
                .map(PathBuf::from);
            listed.or_else(|| {
                b.path
                    .as_deref()
                    .or(b.about.as_deref())
                    .and_then(kawoosh_systems::fs::parent)
            })
        });
        from_buffer.unwrap_or_else(|| self.cwd.clone())
    }

    /// [`Self::here_dir`] as the disk has it: a directory that is gone —
    /// deleted, or a new file's not made yet — is the closest parent
    /// that is there, said in a note, so `<C-w>.` `<C-w>/` `<C-w>u` open
    /// somewhere rather than nowhere (dir.md Decision 4). A host's path
    /// is taken as it is: asking would wait on the host.
    pub(crate) fn here_dir_there(&mut self) -> PathBuf {
        let want = self.here_dir();
        if kawoosh_doc::paths::domain_of(&want).is_some() {
            return want;
        }
        let mut at = want.clone();
        while !kawoosh_systems::fs::is_dir(&at) {
            match kawoosh_systems::fs::parent(&at) {
                Some(p) if p != at => at = p,
                _ => return want,
            }
        }
        if at != want {
            let home = kawoosh_systems::fs::abbreviate_home;
            self.notify(
                crate::notify::Level::Info,
                format!("{} is not there: {} instead", home(&want), home(&at)),
            );
        }
        at
    }

    /// `:!CMD`'s terminal: `cmd` in `cwd`, kept when it ends
    /// ([`Spawned::keep`]).
    pub fn spawn_bang(&mut self, cmd: &str, cwd: &Path) -> Option<TermId> {
        let t = self.spawn_terminal(Some(cmd), Some(cwd))?;
        self.terms.spawned.entry(t).or_default().keep = Some(cwd.to_path_buf());
        Some(t)
    }

    pub(crate) fn private_terminal(&self, id: TermId) -> bool {
        self.terms.spawned.get(&id).is_some_and(|s| s.private)
    }

    pub(crate) fn select_private_cells(
        &mut self,
        pane: PaneId,
        key: Key,
        d: Drag,
        core: &mut Core,
    ) {
        let Some(id) = self.term_of(pane).filter(|&t| self.private_terminal(t)) else {
            return;
        };
        // Kui sends End even for a stationary click. Only Move has
        // crossed the drag threshold, including while a pane slides.
        if d.phase == DragPhase::End {
            self.terms.press_clicks = 0;
            self.terms.drag_unit = None;
            return;
        }
        if d.phase == DragPhase::Start {
            self.layout.focus(pane);
            self.terms.drag_unit = None;
            if !self.mods.shift || self.terms.selection_for(id).is_none() {
                let block = self.mods.alt;
                let started = match self.terms.press_clicks {
                    0 | 1 => core.begin_cell_selection(key, d.pos, block),
                    2 => core.select_word_in_cells(key, d.pos, block).is_some(),
                    _ => core.select_line_in_cells(key, d.pos, block).is_some(),
                };
                if started {
                    self.terms.drag_unit = core.cell_selection().filter(|s| !s.is_empty());
                    self.terms.take_selection(id, core);
                }
                return;
            }
        }
        let Some(mut sel) = self.terms.selection_for(id).filter(|s| s.node == key) else {
            return;
        };
        if let Some(unit) = self.terms.drag_unit {
            let span = if self.terms.press_clicks == 2 {
                core.select_word_in_cells(key, d.pos, sel.block)
            } else {
                core.select_line_in_cells(key, d.pos, sel.block)
            };
            let Some((line, from, to)) = span else { return };
            core.clear_selection();
            let backwards = if sel.block {
                from < unit.anchor.col
            } else {
                (line, from) < (unit.anchor.line, unit.anchor.col)
            };
            sel.anchor = if backwards { unit.focus } else { unit.anchor };
            sel.focus = kui_native::CellEnd::new(line, if backwards { from } else { to });
        } else if let Some(at) = core.cell_at(key, d.pos) {
            sel.focus = at;
        }
        self.terms.private_selection = Some((id, sel));
    }

    // A click leaves an empty range. Only an actual selection in this
    // terminal should take Esc, even though kui's selection is window-wide.
    fn clear_term_selection(&mut self, id: TermId, core: &mut Core) -> bool {
        let selected =
            |s: CellSelection| !s.is_empty() && (!s.block || s.anchor.col != s.focus.col);
        if self.terms.selection_for(id).is_some_and(selected) {
            self.terms.private_selection = None;
            return true;
        }
        if let Some(sel) = core.cell_selection()
            && self.terms.grids.get(&id) == Some(&sel.node)
            && selected(sel)
        {
            return core.clear_selection();
        }
        false
    }

    pub(crate) fn copy_private_selection(&self, id: TermId, core: &mut Core) -> bool {
        let Some(sel) = self.terms.selection_for(id).filter(|s| !s.is_empty()) else {
            return false;
        };
        core.set_cell_selection(sel);
        let text = core.cell_selection_text();
        core.clear_selection();
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            core.set_clipboard_secret(text);
            return true;
        }
        false
    }

    /// What terminal `id` is called, and whether that is the line it was
    /// started with: the title its process set while it runs, else that
    /// line — a finished `:!` pane says what it ran (`git pull`), not
    /// what its process last set, nor nothing.
    fn term_name(&self, id: TermId) -> Option<(String, bool)> {
        if self.private_terminal(id) {
            return None;
        }
        let t = self.terms.map.get(&id)?;
        if !t.title.is_empty() && !self.terms.done.contains_key(&id) {
            return Some((t.title.clone(), false));
        }
        let s = self.terms.spawned.get(&id)?;
        let line = match (&s.cmd, &s.argv) {
            (Some(cmd), _) => cmd.trim().to_string(),
            // The program by its name, not the path a shell found.
            (None, Some(argv)) => argv
                .iter()
                .enumerate()
                .map(|(i, a)| match i {
                    0 => kawoosh_systems::fs::basename(Path::new(a)).unwrap_or(a.clone()),
                    _ => a.clone(),
                })
                .collect::<Vec<_>>()
                .join(" "),
            (None, None) => return None,
        };
        (!line.is_empty()).then_some((line, true))
    }

    /// Terminal `id`'s pane title: its process's title, else
    /// `terminal: LINE` for the line it was started with, else
    /// `terminal`; a replay's, `replay: FILE` and how far it is
    /// (`term_cast`); one being recorded says so.
    pub fn term_title(&self, id: TermId) -> String {
        if let Some(t) = self.cast_title(id) {
            return t;
        }
        let title = match self.term_name(id) {
            Some((line, true)) => format!("terminal: {line}"),
            Some((title, false)) => title,
            None => "terminal".into(),
        };
        if self.is_recording(id) {
            return format!("{title} · recording");
        }
        title
    }

    /// Terminal `id`'s name where its kind is said already (a tab's
    /// label, a scrollback's): its title or its line, bare.
    pub(crate) fn term_label(&self, id: TermId) -> Option<String> {
        self.term_name(id).map(|(n, _)| n)
    }

    /// [`Kawoosh::spawn_bang`] for a program and its arguments, with no
    /// shell between — whatever the user's shell quotes like — given the
    /// PATH a shell made: `:format install`'s `kawoosh format install …`.
    pub fn spawn_bang_argv(&mut self, argv: &[String], cwd: &Path) -> Option<TermId> {
        if self.io.environments.available(cwd) {
            let id = self.prepare_terminal_environment(None, None, None, Some(argv), cwd);
            let s = self.terms.spawned.entry(id).or_default();
            s.keep = Some(cwd.to_path_buf());
            s.argv = Some(argv.to_vec());
            return Some(id);
        }
        self.spawn_bang_argv_ready(None, argv, cwd, &[])
    }

    fn spawn_bang_argv_ready(
        &mut self,
        id: Option<TermId>,
        argv: &[String],
        cwd: &Path,
        project: &[(String, String)],
    ) -> Option<TermId> {
        let mut envs = vec![("TERM_PROGRAM".to_string(), "kawoosh".to_string())];
        if let Some(path) = kawoosh_systems::shell_env::path() {
            envs.push(("PATH".into(), path.to_string_lossy().into_owned()));
        }
        if project.iter().any(|(k, _)| k.eq_ignore_ascii_case("PATH")) {
            envs.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
        }
        let mut resolved = project.to_vec();
        resolved.extend(envs);
        let size = TermSize { rows: 24, cols: 80 };
        let spawned = in_a_pty(|| Terminal::spawn_argv(argv, Some(cwd), size, &resolved));
        let t = self.adopt_terminal(id, spawned, None)?;
        let s = self.terms.spawned.entry(t).or_default();
        s.keep = Some(cwd.to_path_buf());
        s.argv = Some(argv.to_vec());
        Some(t)
    }

    /// Terminal `id`'s pty closed: its process is gone. A `:!`'s stays
    /// in its pane with how it ended printed under its output, as
    /// `*compile*` ends; any other's pane closes, keeping nothing.
    pub fn term_closed(&mut self, id: TermId) {
        // The recording ends with what the program drew, not the
        // `[finished]` kawoosh writes under it.
        self.stop_recording(id);
        self.domain_term_closed(id);
        let keep = self
            .terms
            .spawned
            .get(&id)
            .is_some_and(|s| s.keep.is_some());
        if keep && let Some(t) = self.terms.map.get_mut(&id) {
            let exit = t.exit();
            let status = exit
                .as_ref()
                .map_or_else(|| "ended".to_string(), ToString::to_string);
            // Back on the main screen, the mouse and the cursor let go
            // of: what a program left set is no one's now.
            let mut tail = String::new();
            if t.is_alt_screen() {
                tail.push_str("\x1b[?1049l");
            }
            tail.push_str("\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?25l");
            tail.push_str(&format!("\x1b[0m\r\n\x1b[2m[{status}]\x1b[0m"));
            t.feed(tail.as_bytes());
            t.scroll_to_bottom();
            let ok = matches!(exit, Some(kawoosh_term::Exit::Code(0)));
            self.terms.done.insert(id, exit);
            // Kept by the pane, for `r` to install again.
            if ok && let Some(task) = self.terms.spawned.get(&id).and_then(|s| s.install.clone()) {
                self.install_process_succeeded(&task, &[]);
            }
            return;
        }
        if self.host_term_ended(id) {
            return;
        }
        if let Some(t) = self.terms.map.get_mut(&id) {
            t.is_running();
        }
        let panes: Vec<PaneId> = self
            .layout
            .all_panes()
            .into_iter()
            .filter(|p| self.term_of(*p) == Some(id))
            .collect();
        for p in panes {
            self.close_gone(p);
        }
        self.terms.forget(id);
    }

    /// Terminal `id`'s output was all read (its pty closed): closed now,
    /// or once the output still to parse is.
    pub(crate) fn pty_closed(&mut self, id: TermId) {
        if self.terms.flowing.contains(&id) {
            self.terms.closing.insert(id);
        } else {
            self.term_closed(id);
        }
    }

    /// The terminals' output parsed, each in turn a [`PTY_CHUNK`] at a
    /// time, until none is left or the frame's [`PTY_BUDGET`] is spent;
    /// what is left stays in [`Terminals::flowing`] for the next frame.
    pub(crate) fn pump_ptys(&mut self) {
        let started = Instant::now();
        let mut closed = Vec::new();
        while !self.terms.flowing.is_empty() && started.elapsed() < PTY_BUDGET {
            let ids: Vec<TermId> = self.terms.flowing.iter().copied().collect();
            for id in ids {
                let Some(flow) = self.terms.flows.get_mut(&id) else {
                    self.terms.flowing.remove(&id);
                    continue;
                };
                if flow.at == flow.taken.len() {
                    flow.taken.clear();
                    flow.at = 0;
                    if !flow.output.take(&mut flow.taken) {
                        self.terms.flowing.remove(&id);
                        if self.terms.closing.remove(&id) {
                            closed.push(id);
                        }
                        continue;
                    }
                }
                let end = (flow.at + PTY_CHUNK).min(flow.taken.len());
                if let Some(t) = self.terms.map.get_mut(&id) {
                    t.feed(&flow.taken[flow.at..end]);
                }
                flow.at = end;
            }
        }
        for id in closed {
            self.term_closed(id);
        }
    }

    /// `terminal again` (`r` in a finished `:!` pane): its line run
    /// again where it ran, in a new terminal in the same pane.
    fn term_again(&mut self) {
        let pane = self.layout.focused();
        let Some(old) = self.term_of(pane) else {
            return;
        };
        if self.replay_again(old) {
            return;
        }
        // A shell its host's connection took down (domains.md R2): the
        // host connected again, and the shell back in this pane then.
        if let Some(name) = self
            .domains
            .terminals
            .iter()
            .find(|(_, t, _)| *t == old)
            .map(|(n, _, _)| n.clone())
        {
            return self.domain_reconnect(Some(&name));
        }
        let again = match self.terms.spawned.get(&old).cloned() {
            Some(Spawned {
                install: Some(task),
                ..
            }) if self.process_task_running(&task) => {
                self.ed.message = "Installation already in progress".into();
                return;
            }
            Some(Spawned { private: true, .. }) => {
                self.ed.message = "private command cannot be repeated".into();
                return;
            }
            Some(Spawned {
                argv: Some(argv),
                keep: Some(cwd),
                ..
            }) => self.spawn_bang_argv(&argv, &cwd),
            Some(Spawned {
                cmd: Some(cmd),
                keep: Some(cwd),
                ..
            }) => self.spawn_bang(&cmd, &cwd),
            _ => {
                self.ed.message = "terminal again: only in a finished `:!` pane".into();
                return;
            }
        };
        let Some(t) = again else {
            return;
        };
        if let Some(task) = self
            .terms
            .spawned
            .get_mut(&old)
            .and_then(|s| s.install.take())
        {
            self.terms.spawned.entry(t).or_default().install = Some(task);
        }
        if let Some(c) = self.layout.panes.insert(pane, Content::Terminal(t)) {
            self.drop_content(c);
        }
    }

    /// Where `:terminal` starts one: from a terminal, where its shell
    /// is; else the working directory.
    pub(crate) fn terminal_cwd(&self) -> PathBuf {
        self.term_of(self.layout.focused())
            .and_then(|t| self.terms.cwd(t))
            .unwrap_or_else(|| self.cwd.clone())
    }

    /// [`Kawoosh::spawn_terminal`] under a number reserved for it — a
    /// session's pane, made before its process — and the shell `shell`
    /// where one is named, else `terminal.shell`'s.
    fn spawn_terminal_as(
        &mut self,
        id: Option<TermId>,
        shell: Option<&str>,
        cmd: Option<&str>,
        cwd: Option<&Path>,
    ) -> Option<TermId> {
        let cwd = cwd
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.cwd.clone());
        // Refuse disconnected domains through the normal spawn path before
        // reserving a pane or asking any environment provider to run there.
        let connected = kawoosh_systems::fs::domain_of(&cwd)
            .is_none_or(|(name, _)| kawoosh_systems::io::transport_of(name).is_some());
        if connected && self.io.environments.available(&cwd) {
            return Some(self.prepare_terminal_environment(id, shell, cmd, None, &cwd));
        }
        self.spawn_terminal_ready(id, shell, cmd, &cwd, &[])
    }

    fn prepare_terminal_environment(
        &mut self,
        id: Option<TermId>,
        shell: Option<&str>,
        cmd: Option<&str>,
        argv: Option<&[String]>,
        cwd: &Path,
    ) -> TermId {
        let id = id.unwrap_or_else(|| self.terms.reserve());
        // A project/tab change while the provider runs must not choose
        // a different local shell. Remote None remains the host's shell.
        let shell = shell.map(str::to_string).or_else(|| {
            (kawoosh_systems::fs::domain_of(cwd).is_none()).then(|| {
                self.ed
                    .settings
                    .str("terminal.shell")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        kawoosh_systems::shell_env::default_shell()
                            .map(|s| s.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| {
                        if cfg!(windows) {
                            std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())
                        } else {
                            "/bin/sh".into()
                        }
                    })
            })
        });
        let (tx, answer) = std::sync::mpsc::sync_channel(1);
        let dir = cwd.to_path_buf();
        let environments = self.io.environments.clone();
        let wake = self.wake.named("project environment");
        std::thread::spawn(move || {
            let environment = environments.resolve(&dir);
            let _ = tx.send(environment);
            wake.wake();
        });
        self.terms.environment_pending.push(EnvironmentPending {
            id,
            instance: Default::default(),
            cwd: cwd.to_path_buf(),
            shell,
            cmd: cmd.map(str::to_string),
            argv: argv.map(<[String]>::to_vec),
            input: PendingInput::default(),
            recording: None,
            answer,
        });
        self.terms.spawned.entry(id).or_default().cmd = cmd.map(str::to_string);
        id
    }

    fn spawn_terminal_ready(
        &mut self,
        id: Option<TermId>,
        shell: Option<&str>,
        cmd: Option<&str>,
        cwd: &Path,
        project: &[(String, String)],
    ) -> Option<TermId> {
        let mut envs = vec![
            ("TERM_PROGRAM".to_string(), "kawoosh".to_string()),
            (
                "TERM_PROGRAM_VERSION".to_string(),
                env!("CARGO_PKG_VERSION").to_string(),
            ),
            (
                "TERM_APPEARANCE".to_string(),
                if self.dark { "dark" } else { "light" }.to_string(),
            ),
        ];
        if let Some(sock) = &self.socket {
            envs.push(("KAWOOSH_SOCKET".into(), sock.display().to_string()));
            if let Ok(exe) = std::env::current_exe() {
                // The binary itself, for a hook that asks it something
                // (`kawoosh theme`) without it being on the PATH — on
                // Windows `kawoosh.com` beside it, which PowerShell and
                // cmd wait for and read (`bin/cli.rs`).
                let bin = crate::cli::console_exe(&exe).unwrap_or_else(|| exe.clone());
                envs.push(("KAWOOSH_BIN".into(), bin.display().to_string()));
                // One program with no arguments where there can be one
                // (`kawoosh-edit`, `app::shipped_editor`): a shell that
                // runs `$EDITOR` as a path — nushell's `config env` —
                // finds no program called `kawoosh edit --wait`.
                let shim = match &self.editor_shim {
                    Some(p) => p.display().to_string(),
                    None => format!("{} edit --wait", exe.display()),
                };
                envs.push(("EDITOR".into(), shim.clone()));
                envs.push(("VISUAL".into(), shim.clone()));
                envs.push(("GIT_EDITOR".into(), shim));
            }
        }
        // The PATH a shell made, where the window was opened outside one
        // (`shell_env`): the terminal's shell is looked up on it, and
        // starts from it.
        if let Some(path) = kawoosh_systems::shell_env::path() {
            envs.push(("PATH".into(), path.to_string_lossy().into_owned()));
        }
        let size = TermSize { rows: 24, cols: 80 };
        let cwd = cwd.to_path_buf();
        if project.iter().any(|(k, _)| k.eq_ignore_ascii_case("PATH")) {
            envs.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
        }
        let mut inherited = project.to_vec();
        inherited.extend(envs);
        let mut envs = inherited;
        let host =
            kawoosh_systems::fs::domain_of(&cwd).map(|(n, d)| (n.to_string(), d.to_path_buf()));
        let spawned = match &host {
            Some((name, dir)) => {
                let Some(launch) = self.remote_terminal_argv(name, dir, shell, cmd, size, project)
                else {
                    self.ed.message = if self.dropped_domain(Some(&cwd)).is_some() {
                        format!("{name}: disconnected (:domain reconnect {name})")
                    } else {
                        format!("{name}: not connected (:domain connect {name})")
                    };
                    return None;
                };
                // The local end runs from a local directory.
                let home = kawoosh_systems::fs::home().unwrap_or_else(std::env::temp_dir);
                let started = match launch {
                    RemoteLaunch::Argv(argv) => {
                        in_a_pty(|| Terminal::spawn_argv(&argv, Some(&home), size, &[]))
                    }
                    // A channel of the in-process client's connection.
                    RemoteLaunch::Channel(pty, child) => {
                        Terminal::spawn_on(Box::new(pty), Box::new(child), None, size)
                    }
                    RemoteLaunch::Failed(e) => Err(anyhow::anyhow!(e)),
                };
                started.map(|(mut t, r)| {
                    t.set_domain(name, cwd.clone());
                    (t, r)
                })
            }
            None => {
                let shell = shell
                    .or_else(|| self.ed.settings.str("terminal.shell"))
                    .map(str::to_string)
                    .or_else(|| {
                        kawoosh_systems::shell_env::default_shell()
                            .map(|s| s.to_string_lossy().into_owned())
                    });
                if std::env::var_os("SHELL").is_none()
                    && let Some(shell) = &shell
                {
                    envs.push(("SHELL".into(), shell.clone()));
                }
                in_a_pty(|| Terminal::spawn(shell.as_deref(), cmd, Some(&cwd), size, &envs))
            }
        };
        self.adopt_terminal(id, spawned, cmd)
    }

    /// A program in a pty with no shell in between (`Terminal::spawn_argv`)
    /// — the ssh master of a domain, whose arguments must reach it whole
    /// whatever the user's shell quotes like.
    pub(crate) fn spawn_terminal_argv(&mut self, argv: &[String], cwd: &Path) -> Option<TermId> {
        let size = TermSize { rows: 24, cols: 80 };
        let spawned = in_a_pty(|| Terminal::spawn_argv(argv, Some(cwd), size, &[]));
        self.adopt_terminal(None, spawned, None)
    }

    /// A terminal just spawned, taken in: its scrollback set, its number
    /// (`id`, or a new one), its reader on the io thread.
    fn adopt_terminal(
        &mut self,
        id: Option<TermId>,
        spawned: anyhow::Result<(Terminal, Box<dyn std::io::Read + Send>)>,
        cmd: Option<&str>,
    ) -> Option<TermId> {
        match spawned {
            Ok((mut term, reader)) => {
                term.set_scrollback(self.scrollback_setting());
                let exited = term.exit_waiter();
                let id = match id {
                    // A pane's own number: a session's, or a shell back
                    // in the pane its host's connection took it from,
                    // whose end is over.
                    Some(id) => {
                        self.terms.forget(id);
                        self.terms.done.remove(&id);
                        self.terms.map.insert(id, term);
                        id
                    }
                    None => self.terms.add(term),
                };
                self.terms.spawned.insert(
                    id,
                    Spawned {
                        cmd: cmd.map(str::to_string),
                        ..Default::default()
                    },
                );
                let output = self.io.watch_pty(id, reader, exited);
                self.terms.flows.insert(
                    id,
                    Flow {
                        output,
                        taken: Vec::new(),
                        at: 0,
                    },
                );
                Some(id)
            }
            Err(e) => {
                self.ed.message = format!("cannot spawn a terminal: {e:#}");
                None
            }
        }
    }

    /// The `ssh -t` that runs a shell (or `cmd`) on domain `name` in
    /// `dir` (docs/design/domains.md Decisions 6 and 7): the environment
    /// a local terminal gets put on the host's command line, `$EDITOR`
    /// the CLI written to the host at connect (`~/.cache/kawoosh`), which
    /// talks back to this window's socket over a port forwarded for this
    /// terminal. None when the domain is not up.
    fn remote_terminal_argv(
        &self,
        name: &str,
        dir: &Path,
        shell: Option<&str>,
        cmd: Option<&str>,
        size: TermSize,
        project: &[(String, String)],
    ) -> Option<RemoteLaunch> {
        use kawoosh_systems::io::{remote_script, shell_quote, transport_of};
        let t = transport_of(name)?;
        let mut envs = project.to_vec();
        envs.extend([
            ("TERM_PROGRAM".to_string(), "kawoosh".to_string()),
            (
                "TERM_PROGRAM_VERSION".to_string(),
                env!("CARGO_PKG_VERSION").to_string(),
            ),
            (
                "TERM_APPEARANCE".to_string(),
                if self.dark { "dark" } else { "light" }.to_string(),
            ),
            ("KAWOOSH_DOMAIN".to_string(), name.to_string()),
        ]);
        let port = remote_port();
        // The CLI's variables, set only where it was written and can run
        // — `~/.cache` may be read only, and the ssh host's CLI is bash,
        // which a busybox host (OpenWrt) has none of: the host's own
        // `$EDITOR` then, and the shell starts either way.
        let mut cli = String::new();
        if let Some(sock) = &self.socket {
            match &t {
                kawoosh_systems::io::Transport::Ssh(_) => {
                    envs.push(("KAWOOSH_PORT".into(), port.to_string()));
                }
                // In a distro the shim runs this very binary through
                // interop (W7): its path as the distro sees it, and the
                // socket's handed back to it through `WSLENV`.
                kawoosh_systems::io::Transport::Wsl(w) => {
                    let mount = w.probe.as_ref().map_or("/mnt/", |p| p.mount.as_str());
                    let exe = self
                        .cli_exe
                        .clone()
                        .or_else(|| std::env::current_exe().ok());
                    if let Some(exe) = exe
                        .map(|e| kawoosh_systems::fs::canonicalize(&e).unwrap_or(e))
                        .and_then(|e| kawoosh_systems::wsl::mounted(&e, mount))
                    {
                        envs.push(("KAWOOSH_EXE".into(), exe));
                    }
                    envs.push(("KAWOOSH_SOCKET".into(), sock.display().to_string()));
                    // Ahead of what this side's `WSLENV` passes already.
                    let wslenv = match std::env::var("WSLENV") {
                        Ok(v) if !v.is_empty() => format!("KAWOOSH_SOCKET:{v}"),
                        _ => "KAWOOSH_SOCKET".into(),
                    };
                    envs.push(("WSLENV".into(), wslenv));
                }
            }
            let runs = match &t {
                kawoosh_systems::io::Transport::Ssh(_) => " && command -v bash >/dev/null 2>&1",
                kawoosh_systems::io::Transport::Wsl(_) => "",
            };
            let shim = "\"$HOME\"/.cache/kawoosh";
            cli = format!(
                "if [ -x {shim}/kawoosh ]{runs}; then export KAWOOSH_BIN={shim}/kawoosh \
                 EDITOR={shim}/kawoosh-edit VISUAL={shim}/kawoosh-edit GIT_EDITOR={shim}/kawoosh-edit; fi\n"
            );
        }
        // The host's own shell, or the one named, found on its PATH.
        let sh = shell.map_or_else(|| "\"${SHELL:-/bin/sh}\"".to_string(), shell_quote);
        let exec = match cmd {
            Some(c) => format!("exec {sh} -lc {}", shell_quote(c)),
            None => format!("exec {sh} -l"),
        };
        let exec = format!("{cli}{exec}");
        let script = remote_script(dir, &envs, &exec, cmd.is_none());
        let forward = self
            .socket
            .as_deref()
            .filter(|_| matches!(t, kawoosh_systems::io::Transport::Ssh(_)))
            .map(|s| (port, s));
        // The in-process client: a pty channel on the domain's
        // connection, the port forwarded back on that connection too.
        if let Some(client) = t.client() {
            if let Some((port, sock)) = forward
                && let Some(to) = kawoosh_systems::ssh::Local::of_socket(sock)
                && let Err(e) = client.forward(port, to)
            {
                log::warn!("{name}: forwarding port {port} back: {e}");
            }
            let line = kawoosh_systems::io::ssh_line(&script);
            return Some(match client.pty(&line, size.cols, size.rows) {
                Ok((pty, child)) => RemoteLaunch::Channel(pty, child),
                Err(e) => RemoteLaunch::Failed(format!("{name}: {e}")),
            });
        }
        Some(RemoteLaunch::Argv(t.remote_argv(&script, true, forward)))
    }

    /// `terminal.scrollback`: the lines of history a terminal keeps.
    pub(crate) fn scrollback_setting(&self) -> usize {
        self.ed
            .settings
            .int("terminal.scrollback")
            .map_or(kawoosh_term::HISTORY, |n| n.clamp(0, 1_000_000) as usize)
    }

    /// Once a frame: the scrollback setting into every terminal (a
    /// smaller cap drops what is past it at once).
    pub(crate) fn sync_term_settings(&mut self) {
        let lines = self.scrollback_setting();
        for t in self.terms.map.values_mut() {
            t.set_scrollback(lines);
        }
    }

    /// The terminals a session brought back, started: the shell, or the
    /// tool's command, in the directory it was left in (the session's
    /// cwd when that is gone). One that will not start takes its pane
    /// with it.
    pub(crate) fn spawn_pending(&mut self) {
        for p in std::mem::take(&mut self.terms.environment_pending) {
            // The pane may have been closed, or its domain disconnected,
            // while the provider was working. Never resurrect it.
            if !self
                .layout
                .all_panes()
                .into_iter()
                .any(|q| self.term_of(q) == Some(p.id))
            {
                continue;
            }
            let project = match p.answer.try_recv() {
                Ok(project) => project,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.terms.environment_pending.push(p);
                    continue;
                }
                Err(_) => Vec::new(),
            };
            let previous = self.terms.spawned.get(&p.id).cloned();
            let spawned = match p.argv {
                Some(argv) => self.spawn_bang_argv_ready(Some(p.id), &argv, &p.cwd, &project),
                None => self.spawn_terminal_ready(
                    Some(p.id),
                    p.shell.as_deref(),
                    p.cmd.as_deref(),
                    &p.cwd,
                    &project,
                ),
            };
            if spawned.is_some() {
                if let Some(term) = self.terms.map.get_mut(&p.id) {
                    term.adopt_instance(p.instance);
                }
                self.adopt_terminal_paste(p.id);
                // Restore privacy before announcing the recording.
                if let Some(previous) = previous {
                    self.terms.spawned.insert(p.id, previous);
                }
                if let Some((path, private)) = p.recording {
                    self.start_terminal_recording(p.id, &path, private);
                }
                self.term_input(p.id, &p.input.0);
            } else {
                if previous.is_some_and(|spawned| spawned.private) {
                    self.private_spawn_error();
                }
                if let Some(pane) = self
                    .layout
                    .all_panes()
                    .into_iter()
                    .find(|q| self.term_of(*q) == Some(p.id))
                {
                    self.close_gone(pane);
                }
            }
        }
        for (id, p) in std::mem::take(&mut self.terms.pending) {
            // A shell on a host waits, its pane kept, for the domain to
            // be connected (docs/design/domains.md Decision 8).
            if let Some((d, _)) = kawoosh_systems::fs::domain_of(&p.cwd)
                && !kawoosh_doc::fs::is_registered(d)
            {
                let d = d.to_string();
                self.domains.terminals.push((d, id, p));
                continue;
            }
            let cmd = p
                .tool
                .as_ref()
                .and_then(|n| self.scripting.tools.get(n))
                .map(|d| d.cmd.clone());
            let cwd = if kawoosh_systems::fs::domain_of(&p.cwd).is_some() || p.cwd.is_dir() {
                p.cwd
            } else {
                self.cwd.clone()
            };
            // A tool no plugin registers any more is not a shell under
            // its name: the pane goes, as one that cannot spawn does.
            let spawned = if p.tool.is_some() && cmd.is_none() {
                None
            } else {
                self.spawn_terminal_as(Some(id), p.shell.as_deref(), cmd.as_deref(), Some(&cwd))
            };
            match spawned {
                Some(id) => {
                    let s = self.terms.spawned.entry(id).or_default();
                    if let Some(name) = p.tool {
                        s.tool = Some(name);
                    }
                    s.shell = p.shell;
                }
                None => {
                    let pane = self
                        .layout
                        .all_panes()
                        .into_iter()
                        .find(|q| self.term_of(*q) == Some(id));
                    if let Some(pane) = pane {
                        self.close_gone(pane);
                    }
                }
            }
        }
    }

    /// Terminal `id`'s view moved: a page up or down (`by` pages), to
    /// the top or the bottom.
    pub(crate) fn term_scroll(&mut self, id: TermId, how: TermScroll) {
        let Some(t) = self.terms.map.get_mut(&id) else {
            return;
        };
        let page = t.size().rows.saturating_sub(1).max(1) as i32;
        match how {
            TermScroll::Page(by) => t.scroll(by * page),
            TermScroll::Top => t.scroll(t.history_size() as i32),
            TermScroll::Bottom => t.scroll_to_bottom(),
        }
    }

    /// The focused terminal, or the message saying there is none.
    fn focused_term(&mut self) -> Option<TermId> {
        let t = self.term_of(self.layout.focused());
        if t.is_none() {
            self.ed.message = "not a terminal".into();
        }
        t
    }

    /// A terminal with no process, in a new split — for tests, which feed
    /// it bytes through [`Kawoosh::feed_terminal`].
    pub fn add_headless_terminal(&mut self) -> TermId {
        let t = Terminal::headless(TermSize { rows: 24, cols: 80 });
        let id = self.terms.add(t);
        self.layout.open(Content::Terminal(id), Place::Under);
        id
    }

    /// Where a bare `:terminal` and `:!` open (pane-placement.md
    /// Decision 3): a column of its own, or under the focused pane when
    /// `terminal.place` is `under`; the launcher's `<C-w>s t` is the
    /// per-pane way.
    pub(crate) fn terminal_place(&self) -> Place {
        self.ed
            .settings
            .str("terminal.place")
            .and_then(Place::parse)
            .filter(|p| *p != Place::Dock)
            .unwrap_or(Place::Column)
    }

    /// The frame's palette into every terminal, shown or not: the
    /// theme's fg and panel, the ANSI sixteen of its base
    /// (`palette::ansi`), and the base itself — what a program's colour
    /// question is answered with, and a flip of the base is what one
    /// under mode 2031 is told of (`Terminal::set_palette`).
    pub(crate) fn sync_term_palettes(&mut self) {
        let pal = kawoosh_term::Palette {
            fg: self.pal.fg.to_hex(),
            bg: self.pal.panel.to_hex(),
            ansi: self.ansi_for(self.dark),
            dark: self.dark,
        };
        for term in self.terms.map.values_mut() {
            if term.palette() != pal {
                term.set_palette(pal);
            }
        }
    }

    pub fn feed_terminal(&mut self, id: TermId, bytes: &[u8]) {
        if let Some(t) = self.terms.map.get_mut(&id) {
            t.feed(bytes);
        }
    }

    /// Whether terminal `id` is raw (terminal-keys.md Decision 2): every
    /// key but the escape and a bound ⌘ chord the program's. Set by hand
    /// for the program in front, else while one `terminal.raw` names is.
    pub(crate) fn term_raw(&self, id: TermId) -> bool {
        if self.terms.preparing(id) {
            return false;
        }
        let Some(t) = self.terms.map.get(&id) else {
            return false;
        };
        // Timed where it runs, under the status line's span (kui F215).
        let front = {
            let _span = kui_native::perf::span("term foreground");
            t.foreground()
        };
        let pgid = front.as_ref().map(|(g, _)| *g);
        if let Some((set_for, on)) = self.terms.raw.get(&id)
            && *set_for == pgid
        {
            return *on;
        }
        let Some((_, name)) = front else {
            return false;
        };
        match self.ed.settings.get("terminal.raw") {
            Some(kawoosh_editor::Setting::List(l)) => {
                l.iter().any(|x| x.as_str() == Some(name.as_str()))
            }
            _ => false,
        }
    }

    /// `terminal raw`: raw flipped for the focused terminal, for the
    /// program in front; `on` / `off` say which.
    fn toggle_raw(&mut self, arg: Option<&str>) {
        let Some(t) = self.focused_term() else {
            self.ed.message = "terminal raw: not a terminal pane".into();
            return;
        };
        let on = match arg {
            Some("on") => true,
            Some("off") => false,
            _ => !self.term_raw(t),
        };
        let pgid = self
            .terms
            .map
            .get(&t)
            .and_then(|t| t.foreground_now())
            .map(|(g, _)| g);
        self.terms.raw.insert(t, (pgid, on));
        let escape = self.term_escape_key().unwrap_or_default();
        self.ed.message = if on {
            let sup = match crate::icons::Host::HERE {
                crate::icons::Host::Mac => "⌘",
                crate::icons::Host::Windows => "win",
                crate::icons::Host::Linux => "super",
            };
            format!("raw: every key the program's but {escape} and {sup}")
        } else {
            "raw off".into()
        };
    }

    /// `terminal send KEYS`: keys in map notation typed into the focused
    /// terminal, in the legacy encoding — the way to the escape's own key
    /// (`<C-\>`, the tty's quit), which the escape never types
    /// (terminal-keys.md Decision 1, amended 2026-10-16).
    fn term_send(&mut self, keys: &str) {
        let Some(id) = self.focused_term() else {
            return;
        };
        let app_cursor_keys = !self.terms.preparing(id)
            && self.terms.map.get(&id).is_some_and(|t| t.app_cursor_keys());
        let mut bytes = Vec::new();
        for tok in parse_notation(keys) {
            let k = stroke_of(&tok);
            let text = (!k.ctrl && !k.alt && k.code.chars().count() == 1).then(|| k.code.clone());
            match encode_key(
                &k.code,
                text.as_deref(),
                k.ctrl,
                k.alt,
                k.shift,
                app_cursor_keys,
            ) {
                Some(b) => bytes.extend(b),
                None => {
                    self.ed.message = format!("terminal send: {tok} has no bytes");
                    return;
                }
            }
        }
        self.term_input(id, &bytes);
    }

    /// Input for an existing process, or for its reserved terminal while
    /// a project environment is loading. A closed pane drops its queue.
    pub(crate) fn term_input(&mut self, id: TermId, bytes: &[u8]) {
        if let Some(p) = self
            .terms
            .environment_pending
            .iter_mut()
            .find(|p| p.id == id)
        {
            if p.input.0.len().saturating_add(bytes.len()) <= PENDING_INPUT_LIMIT {
                if p.input.0.is_empty() && !bytes.is_empty() {
                    p.input.0.reserve_exact(PENDING_INPUT_LIMIT);
                }
                p.input.0.extend_from_slice(bytes);
            } else {
                self.ed.message = "terminal input: pending environment input limit reached".into();
            }
        } else if let Some(t) = self.terms.map.get_mut(&id) {
            t.scroll_to_bottom();
            if !t.input(bytes) {
                self.ed.message = "terminal input failed or queue full".into();
            }
        }
    }

    /// A paste before spawn uses the terminal's initial, unbracketed
    /// protocol; a running program keeps its own current paste mode.
    pub(crate) fn term_paste(&mut self, id: TermId, text: &str) {
        if !self.terms.preparing(id)
            && let Some(t) = self.terms.map.get_mut(&id)
        {
            t.scroll_to_bottom();
            if !t.paste(text) {
                self.ed.message = "terminal paste failed or queue full".into();
            }
        } else {
            let mut paste = text.replace('\n', "\r");
            self.term_input(id, paste.as_bytes());
            text_buffer::wipe_string(&mut paste);
        }
    }

    /// The terminal's escape (`terminal.escape`, `<C-\>` by default)
    /// as a stroke's notation; none when the setting is empty or not
    /// one key.
    pub(crate) fn term_escape_key(&self) -> Option<String> {
        let s = self.ed.settings.str("terminal.escape").unwrap_or("<C-\\>");
        match parse_notation(s).as_slice() {
            [one] if one != LEADER => Some(one.clone()),
            _ => None,
        }
    }

    /// A key in a focused terminal pane: `stroke` as the keymap reads it,
    /// `press` as kui delivered it, for kitty's keyboard protocol.
    pub(crate) fn term_key(
        &mut self,
        id: TermId,
        stroke: KeyStroke,
        press: &KeyPress,
        core: &mut Core,
    ) {
        let note = stroke.notation();
        if stroke.code == "escape" {
            if !press.repeat {
                self.terms.esc_consumed = note == "<Esc>"
                    && (self.terms.escape.take().is_some() || self.clear_term_selection(id, core));
            }
            if self.terms.esc_consumed {
                return;
            }
        }
        // The escape held down is one escape: the OS's repeats of it are
        // nothing, never a second press (terminal-keys.md Decision 1,
        // amended 2026-10-16) — read as the escape twice, a held `<C-\>`
        // typed itself, the tty's VQUIT, and the job in front dumped.
        let escape = self.term_escape_key();
        if press.repeat && escape.as_deref() == Some(note.as_str()) {
            return;
        }
        let scroll = match note.as_str() {
            "<S-PageUp>" => Some(TermScroll::Page(1)),
            "<S-PageDown>" => Some(TermScroll::Page(-1)),
            "<S-Home>" => Some(TermScroll::Top),
            "<S-End>" => Some(TermScroll::Bottom),
            _ => None,
        };
        // No process to hear them: every key is normal mode's, as after
        // the escape — `r` again, `q` closes, `<C-S-x>` copy mode.
        if self.terms.done.contains_key(&id) && !self.terms.preparing(id) {
            let keys = self.terms.escape.take().unwrap_or_default();
            let fallback = scroll.filter(|_| keys.is_empty());
            self.term_escaped(id, &stroke, keys, fallback);
            return;
        }
        if let Some(keys) = self.terms.escape.take() {
            self.term_escaped(id, &stroke, keys, None);
            return;
        }
        if escape.as_deref() == Some(note.as_str()) {
            self.terms.escape = Some(Vec::new());
            return;
        }
        // The view's own keys, where a program on the whole screen
        // keeps them: shift with the page keys moves through history —
        // and not in raw, where they are the program's too.
        let alt_screen = !self.terms.preparing(id)
            && (self.terms.map.get(&id).is_some_and(|t| t.is_alt_screen()) || self.term_raw(id));
        if let Some(how) = scroll.filter(|_| !alt_screen) {
            self.term_scroll(id, how);
            return;
        }
        // A program that pushed kitty's keyboard protocol hears the key
        // whole — an unbound ⌘ chord as super-modified (Decision 6).
        if !self.terms.preparing(id)
            && self
                .terms
                .map
                .get(&id)
                .is_some_and(|t| t.keyboard_flags() != 0)
        {
            self.term_kitty(id, press, false);
            return;
        }
        // A ⌘ chord bound to nothing is nothing to the shell, not its
        // letter: a pty has no use for ⌘ (`Kawoosh::pane_chord`) — but
        // for a Mac's line-editing keys, which a shell hears as
        // readline's (`^U` for ⌘⌫).
        if stroke.sup {
            if let Some(bytes) =
                encode_super_key(&stroke.code, stroke.ctrl, stroke.alt, stroke.shift)
            {
                self.term_input(id, bytes);
            }
            return;
        }
        // A Mac's Option that composes types what it composed (kui F195),
        // as a terminal whose Option is not Meta sends it: `–` for ⌥-,
        // not ESC and a dash. An Option `keys.option_as_alt` names is
        // Meta, and its press carries no text.
        let meta = stroke.alt && stroke.text.is_none();
        if let Some(bytes) = encode_key(
            &stroke.code,
            stroke.text.as_deref(),
            stroke.ctrl,
            meta,
            stroke.shift,
            !self.terms.preparing(id)
                && self.terms.map.get(&id).is_some_and(|t| t.app_cursor_keys()),
        ) {
            self.term_input(id, &bytes);
        }
    }

    /// A release, or a modifier key pressed alone, on terminal `id`'s
    /// pane: the program's under kitty's keyboard protocol — a release
    /// when it asked for event types and its press was sent, a modifier
    /// key when it asked for every key — and nothing's otherwise. Never
    /// while the escape is open, whose keys are kawoosh's.
    pub(crate) fn term_key_aside(&mut self, id: TermId, k: &KeyPress, up: bool) {
        if up && k.code == kui_native::KeyCode::Escape && self.terms.esc_consumed {
            self.terms.esc_consumed = false;
            return;
        }
        if self.terms.preparing(id) || self.terms.done.contains_key(&id) {
            return;
        }
        if up {
            let Some(i) = self.terms.held.iter().position(|h| h.same_key(k)) else {
                return;
            };
            self.terms.held.remove(i);
        } else if self.terms.escape.is_some() {
            return;
        }
        self.term_kitty(id, k, up);
    }

    /// `k` to terminal `id`'s program in kitty's encoding, for the flags
    /// it pushed; a press sent is held until its release comes.
    fn term_kitty(&mut self, id: TermId, k: &KeyPress, up: bool) {
        use kawoosh_term::kitty;
        let Some(t) = self.terms.map.get_mut(&id) else {
            return;
        };
        let (code, physical) = (k.code.name(), k.physical.name());
        let input = kitty::KeyInput {
            code: &code,
            physical: &physical,
            location: match k.location {
                kui_native::KeyLocation::Standard => kitty::Location::Standard,
                kui_native::KeyLocation::Left => kitty::Location::Left,
                kui_native::KeyLocation::Right => kitty::Location::Right,
                kui_native::KeyLocation::Numpad => kitty::Location::Numpad,
            },
            text: k.text.as_deref(),
            shift: k.mods.shift,
            alt: k.mods.alt,
            ctrl: k.mods.ctrl,
            sup: k.mods.super_key,
            caps_lock: k.locks.caps,
            num_lock: k.locks.num,
            action: if up {
                kitty::Action::Release
            } else if k.repeat {
                kitty::Action::Repeat
            } else {
                kitty::Action::Press
            },
        };
        if let Some(bytes) = kitty::encode(&input, t.keyboard_flags(), t.app_cursor_keys()) {
            if !up {
                t.scroll_to_bottom();
            }
            if !t.input(&bytes) {
                self.ed.message = "terminal input failed or queue full".into();
            }
        }
        if !up && !self.terms.held.iter().any(|h| h.same_key(k)) {
            self.terms.held.push(k.clone());
        }
    }

    pub(crate) fn term_end_available(&self, id: TermId, view: kawoosh_editor::ViewId) -> bool {
        if self.terms.escape.is_some()
            || self.ed.prompt_view().is_some()
            || self.notes.focus.is_some()
            || self.confirm.is_some()
            || self.term_escape_key().as_deref() == Some("<S-End>")
        {
            return false;
        }
        if !self.terms.done.contains_key(&id) || self.terms.preparing(id) {
            return self.terms.preparing(id)
                || (!self.term_raw(id)
                    && !self.terms.map.get(&id).is_some_and(|t| t.is_alt_screen()));
        }
        let keys = parse_notation("<S-End>");
        match self.ed.lookup_keys(view, Mode::Normal, &keys) {
            Lookup::None => true,
            Lookup::Prefix => !self.ed.active_keys_deeper(view, Mode::Normal, &keys),
            Lookup::Exact(bs) => {
                self.ed.gated_off(view, &bs)
                    && !self.ed.active_keys_deeper(view, Mode::Normal, &keys)
            }
        }
    }

    /// Don't advertise a key that a local map or a user override took over.
    pub(crate) fn normal_key_runs(
        &self,
        view: kawoosh_editor::ViewId,
        key: &str,
        command: &str,
    ) -> bool {
        matches!(self.ed.lookup_keys(view, Mode::Normal, &parse_notation(key)),
            Lookup::Exact(bs) if self.ed.pick_binding(view, &bs).is_ok_and(|b| b.line() == command))
    }

    /// A key after the terminal's escape (terminal-keys.md Decision 1):
    /// normal mode's keys, the sequence looked up as it grows — a
    /// binding runs, a prefix waits with the which-key open on it,
    /// anything else is said to be unbound. First after the escape,
    /// `<C-n>` is copy mode (vim's `<C-\><C-n>`), `:` the command line;
    /// `<Esc>` or the escape again lets it go, the pty hearing nothing —
    /// the key itself is `:terminal send`'s to type, on purpose.
    fn term_escaped(
        &mut self,
        id: TermId,
        stroke: &KeyStroke,
        mut keys: Vec<String>,
        fallback: Option<TermScroll>,
    ) {
        let note = stroke.notation();
        if note == "<Esc>" || self.term_escape_key().as_deref() == Some(note.as_str()) {
            return;
        }
        if keys.is_empty() {
            match note.as_str() {
                "<C-n>" => return self.scrollback_to_buffer(id),
                ":" => return self.open_cmdline(),
                _ => {}
            }
        }
        keys.push(note);
        self.ed.sync_settings();
        // The terminal pane's places (`terminal`, `exited`) and the
        // global map: another pane's local keys are not looked at
        // (local-maps.md — the launcher's `z` once answered `<C-\>z`).
        self.sync_facts();
        let v = self.focused_view().unwrap_or_else(|| self.ed.pane_view());
        match self.ed.lookup_keys(v, Mode::Normal, &keys) {
            Lookup::Exact(bs) => {
                // As in an editor pane: a binding that cannot run here
                // does not shadow the longer ones under it, and one
                // gated off here by its own `when` is as good as
                // unbound.
                let runnable = self.ed.pick_binding(v, &bs).is_ok();
                if !runnable {
                    if self.ed.active_keys_deeper(v, Mode::Normal, &keys) {
                        self.terms.escape = Some(keys);
                        return;
                    }
                    if self.ed.gated_off(v, &bs) {
                        if let Some(how) = fallback {
                            self.term_scroll(id, how);
                            return;
                        }
                        self.ed.message = format!("{}: not bound", keys.concat());
                        return;
                    }
                }
                if !self.run_bindings(&bs)
                    && runnable
                    && let Some(how) = fallback
                {
                    self.term_scroll(id, how);
                }
            }
            Lookup::Prefix
                if fallback.is_some() && !self.ed.active_keys_deeper(v, Mode::Normal, &keys) =>
            {
                if let Some(how) = fallback {
                    self.term_scroll(id, how);
                }
            }
            Lookup::Prefix => self.terms.escape = Some(keys),
            // An explicit terminal escape owns the entire chord, even
            // if all its commands are unavailable in this pane.
            Lookup::None if fallback.is_none() && self.ed.keys_deeper(v, Mode::Normal, &keys) => {
                self.terms.escape = Some(keys);
            }
            Lookup::None => {
                if let Some(how) = fallback {
                    self.term_scroll(id, how);
                } else {
                    self.ed.message = format!("{}: not bound", keys.concat());
                }
            }
        }
    }

    /// The scrollback and screen of terminal `id` as a buffer with full
    /// modal editing (Decision 3) — copy mode, wezterm's `<C-S-x>`. The
    /// buffer takes the terminal's pane, the caret lands where the
    /// terminal's cursor was, and `q` gives the pane back
    /// (`scrollback_close`), so the round trip is two keys. A terminal
    /// with no pane of its own gets a split.
    pub fn scrollback_to_buffer(&mut self, id: TermId) {
        let Some(t) = self.terms.map.get(&id) else {
            return;
        };
        let (text, runs) = t.scrollback_styled();
        // The view's top row as a line of the text: the view starts at
        // what the pane showed (roadmap step 31). A line the terminal
        // wrapped is one line of the text, so the rows are not its
        // lines: the terminal counts.
        let top_line = t.scrollback_top_line();
        // The caret at the terminal's cursor when the pane shows it, as
        // wezterm's copy mode starts; scrolled back past it, at the top
        // row shown, where the eye was.
        let caret = if t.cursor_on_screen() {
            t.scrollback_cursor()
        } else {
            (top_line, 0)
        };
        let name = format!(
            "*scrollback {}*",
            self.term_label(id).unwrap_or_else(|| id.to_string())
        );
        let mut buf = Buffer::new(name, &text);
        buf.language = "scrollback".into();
        buf.private = self.private_terminal(id);
        let bid = self.ed.add_buffer(buf);
        let v = self.ed.add_view(bid);
        // The view scrolled to the top row the pane showed, the caret on
        // its character — or, past where trailing blanks (a prompt's
        // space) were trimmed, the line's last one, as `$` lands.
        let b = &self.ed.buffers[bid];
        let last = b.line_count().saturating_sub(1);
        let r = b.line_range(caret.0.min(last));
        let at = b.slice(r.clone()).char_indices().nth(caret.1).map_or(
            if r.is_empty() {
                r.end
            } else {
                b.prev_char(r.end)
            },
            |(i, _)| r.start + i,
        );
        self.ed.views[v].sels = kawoosh_editor::Selections::single(Selection::point(at));
        self.ed.views[v].top = top_line.min(last);
        // The colours it was printed in, as a paint of their own: a
        // background as a wash at full strength, so inverse text (the
        // background's colour on the foreground's) is not the
        // background's colour on the background.
        let version = self.ed.buffers[bid].version();
        let hex = |c: u32| format!("#{:06x}", c >> 8);
        let spans = runs
            .into_iter()
            .flat_map(|r| {
                let fg = r.fg.map(|c| (r.range.clone(), hex(c)));
                let bg = r.bg.map(|c| (r.range.clone(), format!("bg:1:{}", hex(c))));
                fg.into_iter().chain(bg)
            })
            .collect();
        self.scripting.paints.entry(bid).or_default().insert(
            "terminal".into(),
            crate::scripting::Painted { version, spans },
        );
        self.terms.scrollbacks.insert(
            bid,
            Scrollback {
                terminal: id,
                cwd: t.cwd(),
            },
        );
        let pane = self
            .layout
            .all_panes()
            .into_iter()
            .find(|p| matches!(self.layout.content(*p), Some(Content::Terminal(t)) if t == id));
        match pane {
            Some(p) => {
                self.layout.panes.insert(p, Content::Editor(v));
                self.layout.focus(p);
            }
            None => {
                self.layout.open(Content::Editor(v), Place::Under);
            }
        }
        self.terms.copy_pause = None;
        if !self.terms.used_copy_mode {
            self.terms.used_copy_mode = true;
            self.sync_facts();
            if self.copy_hint_available(v) {
                self.terms.copy_hint = Some(v);
            }
        }
    }

    pub(crate) fn copy_hint_available(&self, v: kawoosh_editor::ViewId) -> bool {
        self.ed.settings.bool("whichkey").unwrap_or(true)
            && self.ed.message.is_empty()
            && self
                .ed
                .views
                .get(v)
                .and_then(|v| self.terms.scrollbacks.get(&v.buffer))
                .is_some_and(|copy| {
                    self.terms.map.contains_key(&copy.terminal)
                        && !self.terminal_visible(copy.terminal)
                })
            && self.normal_key_runs(v, "/", "search")
            && self.normal_key_runs(v, "q", "scrollback close")
    }

    fn terminal_visible(&self, t: TermId) -> bool {
        self.layout
            .panes
            .values()
            .any(|c| matches!(c, Content::Terminal(id) if *id == t))
    }

    /// A copy can be the only way back to a running shell. Deleting it
    /// releases that shell unless another copy or terminal pane owns it.
    pub(crate) fn forget_scrollback(&mut self, id: kawoosh_doc::BufferId) {
        let Some(copy) = self.terms.scrollbacks.remove(&id) else {
            return;
        };
        let t = copy.terminal;
        if !self.terminal_visible(t) && !self.terms.scrollbacks.values().any(|s| s.terminal == t) {
            self.drop_content(Content::Terminal(t));
        }
    }

    /// `q` in a scrollback buffer: the buffer goes and its terminal has
    /// the pane again. A terminal that is gone leaves the buffer as it
    /// is, an ordinary pane to `:close`.
    pub fn scrollback_close(&mut self) {
        let pane = self.layout.focused();
        let Some(v) = self.view_of(pane) else {
            return;
        };
        let bid = self.ed.views[v].buffer;
        let Some(t) = self.terms.scrollbacks.get(&bid).map(|s| s.terminal) else {
            return;
        };
        if !self.terms.map.contains_key(&t) {
            self.ed.message = "the terminal is gone".into();
            return;
        }
        // A sibling snapshot may already have returned to this shell.
        // A terminal has one owner. Closing either of two owners would
        // otherwise tear down the process under the other pane.
        if self.terminal_visible(t) {
            self.ed.message = "terminal already visible · :close to dismiss this copy".into();
            return;
        }
        self.layout.panes.insert(pane, Content::Terminal(t));
        self.drop_view(v);
        if !self.buffer_shown(bid) {
            self.drop_buffer(bid);
        }
    }

    /// The link at `(row, col)` of terminal `id`'s screen: the one a
    /// program printed there on purpose (OSC 8) first, else one found in
    /// the text of the line the row is part of — the rows a long line
    /// wrapped onto joined, so a URL across the edge is whole. A path in
    /// the text is looked for in the terminal's directory, then the
    /// working directory; a `file://` URL in it is read as a program's.
    fn term_link(&self, id: TermId, row: usize, col: usize) -> Option<TermLink> {
        let t = self.terms.map.get(&id)?;
        let bases = self.link_bases(t.cwd());
        // A `file://` address is a path on the terminal's domain, or
        // here; one on another host is said to be, not opened.
        let file = |uri: &str| match t.file_link(uri) {
            Some((path, line, col)) => Target::Path {
                path: path.display().to_string(),
                line,
                col,
                anchor: None,
            },
            None => Target::Elsewhere(uri.to_string()),
        };
        if let Some(h) = t.hyperlink_at(row, col) {
            let target = if h.uri.starts_with("file:") {
                file(&h.uri)
            } else {
                Target::Url(h.uri.clone())
            };
            return Some(TermLink {
                target,
                rows: h.rows,
                uri: Some(h.uri),
                bases,
            });
        }
        let line = t.wrapped_line(row);
        let text = &line.text;
        let at = line
            .char_at(row, col)
            .and_then(|n| text.char_indices().nth(n))
            .map_or(text.len(), |(i, _)| i);
        let link = crate::links::link_at(text, at)?;
        let first = text[..link.span.start].chars().count();
        let chars = first..first + text[link.span.clone()].chars().count();
        let target = match &text[link.span.clone()] {
            uri if uri.starts_with("file://") => file(uri),
            _ => link.target,
        };
        Some(TermLink {
            target,
            rows: line.rows_of(chars, t.size().rows as usize),
            uri: None,
            bases,
        })
    }

    /// What a ⌘-click at `(row, col)` of terminal `id`'s screen would
    /// open, for the hover to underline: the cells of a program's link
    /// (OSC 8) and its address, since its text need not be it; or of a
    /// URL, or a path that names a file or a directory there, in the
    /// text.
    pub(crate) fn location_cells(
        &self,
        id: TermId,
        row: usize,
        col: usize,
    ) -> Option<(LinkCells, Option<String>)> {
        let link = self.term_link(id, row, col)?;
        match &link.target {
            _ if link.uri.is_some() => {
                let uri = if self.private_terminal(id) {
                    None
                } else {
                    link.uri
                };
                Some((link.rows, uri))
            }
            Target::Url(_) | Target::Elsewhere(_) => Some((link.rows, None)),
            Target::Path { path, .. } => {
                crate::links::resolve(path, &link.bases).map(|_| (link.rows, None))
            }
        }
    }

    /// Opens the link at `(row, col)` of terminal `id`'s screen — a URL
    /// in the OS, a path in an editor pane at its line: `gx` across the
    /// terminal/editor boundary (Decision 5c).
    pub fn open_location_at(&mut self, id: TermId, row: usize, col: usize) -> bool {
        let Some(link) = self.term_link(id, row, col) else {
            self.ed.message = "no link under the pointer".into();
            return false;
        };
        self.follow_link(link.target, &link.bases, self.private_terminal(id))
    }

    /// Opens `path` in an editor pane — the focused one, or a split
    /// beside a terminal — and moves to `line:col` when given.
    pub fn open_in_editor(&mut self, path: &Path, line: Option<usize>, col: Option<usize>) {
        self.open_link_path(path, line, col, false);
    }

    pub(crate) fn open_link_path(
        &mut self,
        path: &Path,
        line: Option<usize>,
        col: Option<usize>,
        private: bool,
    ) {
        if !self.link_handled(path, line, col, private) {
            self.open_editor_file(path, line, col, private);
            self.mark_private_open(&self.resolve(path), private);
        }
    }

    /// Consult openers before allocating a buffer or starting a file read.
    pub(crate) fn link_handled(
        &mut self,
        path: &Path,
        line: Option<usize>,
        col: Option<usize>,
        private: bool,
    ) -> bool {
        use crate::domains::Pending;
        let resolved = self.resolve(path);
        let pending = if private {
            Pending::PrivateLink(resolved.clone(), line, col)
        } else {
            Pending::Open(resolved.clone())
        };
        self.domain_gate(&resolved, pending) || self.opened_by_plugin(path, private)
    }

    pub(crate) fn mark_private_open(&mut self, resolved: &Path, private: bool) {
        if !private {
            return;
        }
        let Some(id) = self.ed.buffer_at(resolved) else {
            text_buffer::wipe_string(&mut self.ed.message);
            self.ed.message = "private link unavailable".into();
            return;
        };
        if self.ed.buffers[id].loading().is_some() {
            self.private_opens
                .insert((id, self.ed.buffers[id].version()));
        }
    }

    pub(crate) fn open_editor_file(
        &mut self,
        path: &Path,
        line: Option<usize>,
        col: Option<usize>,
        private: bool,
    ) {
        let Some(id) = self.buffer_for_link(path, private) else {
            return;
        };
        if self.focused_view().is_none() && self.claim_launcher().is_none() {
            // From a terminal: prefer an editor pane already on screen.
            let editor_pane = self
                .layout
                .visible_panes()
                .into_iter()
                .find(|p| matches!(self.layout.content(*p), Some(Content::Editor(_))));
            match editor_pane {
                Some(p) => self.layout.focus(p),
                None => {
                    let v = self.ed.add_view(id);
                    self.layout.open(Content::Editor(v), Place::Column);
                }
            }
        }
        if let Some(v) = self.focused_view() {
            self.show_buffer(v, id);
        }
        if let (Some(v), Some(ln)) = (self.focused_view(), line) {
            // A place landed: a jump however near (jumps.md Decision 2);
            // in a file still arriving, once its text has.
            self.ed.jumping = true;
            let col = col.map(|c| c.saturating_sub(1));
            self.place_at_line(v, ln.max(1) - 1, col);
        }
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("terminal")
                .alias(&["term"])
                .args(Args::rest(&[ArgKind::Text]))
                .doc("a terminal in a column of its own (`terminal.place`), running CMD or the shell"),
            |k, ctx| {
                let cmd = if ctx.args.is_empty() {
                    None
                } else {
                    Some(ctx.args.join(" "))
                };
                let cwd = k.terminal_cwd();
                let t = k.spawn_terminal(cmd.as_deref(), Some(&cwd));
                k.open_command_terminal(t, cmd.is_some() && ctx.submission.is_some_and(|s| s.private));
            },
        ),
        cmd(
            Spec::new("terminal here")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("a terminal where the pane in front is (`<C-w>.`): the file's directory, the listing's, the shell's"),
            |k, ctx| {
                let cmd = (!ctx.args.is_empty()).then(|| ctx.args.join(" "));
                let cwd = k.here_dir_there();
                let t = k.spawn_terminal(cmd.as_deref(), Some(&cwd));
                k.open_command_terminal(t, cmd.is_some() && ctx.submission.is_some_and(|s| s.private));
            },
        ),
        cmd(
            Spec::new("terminal shell")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("a terminal whose shell is NAME (`zsh`, `pwsh`, a path to one) in place of `terminal.shell`'s, nothing between: `:terminal NAME` runs NAME inside that shell. No NAME: the shells on the PATH as a picker"),
            |k, ctx| {
                let name = ctx.args.join(" ");
                let name = name.trim();
                // No name: the shells on the PATH, to pick one from.
                if name.is_empty() {
                    k.shell_command("picker", &["shells".into()], None);
                    k.drain_lua();
                    return;
                }
                let cwd = k.terminal_cwd();
                let t = k.spawn_shell(name, Some(&cwd));
                k.open_command_terminal(t, ctx.submission.is_some_and(|s| s.private));
            },
        ),
        // `<C-w>/`: the same directory, listed beside — `.` is a
        // terminal here, `/` a listing here. The new pane is a view
        // as the one in front (`same_view`, what a split starts on),
        // and `:dir PATH` in it: a listing of that directory already
        // open is shown there (one buffer a directory, as oil has it;
        // a move in either pane leaves the other — `open_scratch`
        // keeps a buffer another pane shows), else one is read.
        cmd(
            Spec::new("dir here")
                .doc("the directory the pane in front is on, listed in a pane beside (`<C-w>/`): the file's, the listing's, the shell's"),
            |k, _| {
                let here = k.here_dir_there().display().to_string();
                let from = k.focused_view().map(|v| k.ed.views[v].clone());
                let v = k.same_view(from);
                k.fill_or_open(Place::Column, Content::Editor(v));
                // As one argument: a command line splits a path with a
                // space in it.
                k.shell_command("dir", &[here], None);
                k.drain_lua();
            },
        ),
        // `<C-w>u`: the disk usage here — `<leader>wu`'s, the working
        // directory's, from where the pane in front is (the same places
        // `<C-w>.` and `<C-w>/` read). `:du` opens or takes its pane.
        cmd(
            Spec::new("du here")
                .doc("the disk usage of the directory the pane in front is on (`<C-w>u`): the file's, the listing's, the shell's, `:du`'s"),
            |k, _| {
                let here = k.here_dir_there().display().to_string();
                k.shell_command("du", &[here], None);
                k.drain_lua();
            },
        ),
        cmd(
            Spec::new("shell")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("`:!CMD`: CMD in a terminal of its own (`terminal.place`), `%` the file (`%:h` its directory, `%:t` its name), quoted — a prompt it asks is answered there"),
            |k, ctx| {
                let line = ctx.args.join(" ");
                if line.trim().is_empty() {
                    k.ed.message = "shell: what to run".into();
                    return;
                }
                let file = k.front_file();
                let cmd = match Editor::expand_percent_from(file.as_deref(), &line, None) {
                    Ok(c) => c,
                    Err(e) => {
                        k.ed.message = e;
                        return;
                    }
                };
                let cwd = k.cwd.clone();
                let t = k.spawn_bang(&cmd, &cwd);
                k.open_command_terminal(t, ctx.submission.is_some_and(|s| s.private));
            },
        ),
        cmd(
            Spec::new("terminal again")
                .when(&["exited"])
                .doc("the line a finished `:!` pane ran, run again in its place (`r` there); a shell its host's connection took down, back once the host is connected again"),
            |k, _| k.term_again(),
        ),
        cmd(
            Spec::new("scrollback").doc(
                "the terminal's scrollback as a buffer in its pane (`<C-S-x>`; `q` or `<C-S-x>` again goes back)",
            ),
            |k, _| {
                if let Some(t) = k.term_of(k.layout.focused()) {
                    k.scrollback_to_buffer(t);
                } else if k
                    .focused_view()
                    .is_some_and(|v| k.ed.buffer_of(v).language.as_ref() == "scrollback")
                {
                    k.scrollback_close();
                } else {
                    k.ed.message = "scrollback: only in a terminal pane".into();
                }
            },
        ),
        cmd(
            Spec::new("terminal raw")
                .when(&["terminal"])
                .args(Args::new(&[ArgKind::Text]))
                .doc("send keys directly to the terminal's program (`on` / `off`, bare toggles with `<C-\\>r`). Kawoosh keeps the escape{{mac: and ⌘}}. `<Esc>` still clears a selection."),
            |k, ctx| k.toggle_raw(ctx.args.first().map(String::as_str)),
        ),
        cmd(
            Spec::new("terminal send")
                .when(&["terminal"])
                .args(Args::rest(&[ArgKind::Text]))
                .doc("KEYS in map notation typed into the terminal — `<C-\\>`, which the escape never types"),
            |k, ctx| k.term_send(&ctx.args.join(" ")),
        ),
        cmd(
            Spec::new("terminal page up")
                .when(&["terminal"])
                .doc("the terminal's view a page into its history, COUNT pages (`<S-PageUp>`)"),
            |k, ctx| {
                if let Some(t) = k.focused_term() {
                    k.term_scroll(t, TermScroll::Page(ctx.count.max(1) as i32));
                }
            },
        ),
        cmd(
            Spec::new("terminal page down")
                .when(&["terminal"])
                .doc("the terminal's view a page back toward the prompt, COUNT pages (`<S-PageDown>`)"),
            |k, ctx| {
                if let Some(t) = k.focused_term() {
                    k.term_scroll(t, TermScroll::Page(-(ctx.count.max(1) as i32)));
                }
            },
        ),
        cmd(
            Spec::new("terminal bottom")
                .when(&["terminal"])
                .doc("the terminal's view back at the prompt (`<S-End>`)"),
            |k, _| {
                if let Some(t) = k.focused_term() {
                    k.term_scroll(t, TermScroll::Bottom);
                }
            },
        ),
        cmd(
            Spec::new("terminal prompt prev")
                .when(&["terminal"])
                .doc("the prompt above the view at its top (the shell's OSC 133 marks; {{mac:`<D-Up>` }}`<C-S-Up>`)"),
            |k, _| k.jump_prompt(true),
        ),
        cmd(
            Spec::new("terminal prompt next")
                .when(&["terminal"])
                .doc("the prompt below at the top, past the last back at the bottom ({{mac:`<D-Down>` }}`<C-S-Down>`)"),
            |k, _| k.jump_prompt(false),
        ),
        cmd(
            Spec::new("terminal output")
                .when(&["terminal"])
                .doc("the last command's output to the clipboard (the shell's OSC 133 marks; `<C-S-o>`)"),
            |k, _| {
                let Some(t) = k.focused_term() else { return };
                match k.terms.map.get(&t).and_then(|t| t.last_output()) {
                    Some(text) => {
                        let n = if text.is_empty() { 0 } else { text.lines().count() };
                        if k.private_terminal(t) {
                            k.clip_out = None;
                            k.clip_secret_out = Some(text);
                        } else {
                            k.clip_secret_out = None;
                            k.clip_out = Some(text);
                        }
                        k.ed.message = format!(
                            "the last command's output: {n} line{} copied",
                            if n == 1 { "" } else { "s" }
                        );
                    }
                    None => {
                        k.ed.message =
                            "no command marked through to its end — the shell sends no OSC 133 (see :terminal integration)"
                                .into()
                    }
                }
            },
        ),
        cmd(
            Spec::new("terminal integration")
                .doc("the lines that make zsh, bash or nushell say where it is and mark its prompts (OSC 7, OSC 133)"),
            |k, _| k.show_in_pane("*shell integration*", INTEGRATION),
        ),
        cmd(
            Spec::new("scrollback close")
                .when(&["language:scrollback"])
                .doc("close the scrollback buffer, its terminal back in the pane (`q`)"),
            |k, _| k.scrollback_close(),
        ),
        // `<Esc>` in copy mode's normal mode (roadmap step 31): the
        // ladder's rungs first — the extra carets, the search's paint —
        // and, with nothing left to clear, the pane back to the
        // terminal, as wezterm's copy mode leaves on `<Esc>`.
        cmd(
            Spec::new("scrollback escape")
                .when(&["language:scrollback"])
                .doc("`<Esc>` in copy mode: clear what the ladder clears, else leave it"),
            |k, _| {
                let Some(v) = k.focused_view() else { return };
                let busy = k.ed.views[v].sels.len() > 1 || (k.ed.search.is_some() && k.ed.search_hl);
                if busy {
                    k.ed.run(v, "normal", &[], None);
                } else {
                    k.scrollback_close();
                }
            },
        ),
    ]
}

impl Kawoosh {
    fn jump_prompt(&mut self, back: bool) {
        let Some(t) = self.focused_term() else { return };
        let Some(term) = self.terms.map.get_mut(&t) else {
            return;
        };
        if term.commands().is_empty() {
            self.ed.message =
                "no prompts marked — the shell sends no OSC 133 (see :terminal integration)".into();
        } else if !term.jump_prompt(back) {
            self.ed.message = if back {
                "no prompt further back".into()
            } else {
                "at the prompt".into()
            };
        }
    }
}

/// What a shell needs to say where it is (OSC 7, for `gf`, a new
/// terminal from this one, a session) and to mark its prompts (OSC 133,
/// for `<D-Up>` and `terminal output`). Windows also accepts OSC 9;9.
const INTEGRATION: &str = r#"# Shell integration for kawoosh: OSC 7 (the directory) and OSC 133 (the
# prompts). kawoosh sets TERM_PROGRAM=kawoosh in every terminal.

# ── nushell (config.nu) — both are built in:
# On Windows, the default osc9_9 setting already reports local drive paths.
$env.config.shell_integration.osc7 = true
$env.config.shell_integration.osc133 = true

# ── zsh (~/.zshrc)
if [[ "$TERM_PROGRAM" == kawoosh ]]; then
  _kawoosh_precmd() {
    local s=$?
    printf '\e]133;D;%s' "$s"
    printf '\e]7;file://%s%s' "$HOST" "${PWD// /%20}"
    printf '\e]133;A'
  }
  _kawoosh_preexec() { printf '\e]133;C' }
  precmd_functions+=(_kawoosh_precmd)
  preexec_functions+=(_kawoosh_preexec)
  PS1="$PS1%{$(printf '\e]133;B')%}"
fi

# ── bash (~/.bashrc)
if [[ "$TERM_PROGRAM" == kawoosh ]]; then
  _kawoosh_prompt() {
    local s=$?
    printf '\e]133;D;%s' "$s"
    printf '\e]7;file://%s%s' "$HOSTNAME" "${PWD// /%20}"
    printf '\e]133;A'
  }
  PROMPT_COMMAND="_kawoosh_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
  PS0=$'\e]133;C'
  PS1="$PS1"$'\[\e]133;B\]'
fi

# ── Directory jumps in kawoosh's picker (`kawoosh pick dirs`: zoxide's
# directories, the pick on stdout, status 1 when closed). `<C-S-z>` in
# the pane does the same at an empty prompt, with the marks above.
# nushell:
def --env zk [...q] { cd (^$env.KAWOOSH_BIN pick dirs ...$q) }
# zsh, bash:
zk() { local d; d=$("$KAWOOSH_BIN" pick dirs "$@") && cd "$d"; }
"#;

/// How a terminal on a host starts: an `ssh -t` in a local pty, or a
/// pty channel of the in-process client's connection.
enum RemoteLaunch {
    Argv(Vec<String>),
    Channel(
        kawoosh_systems::ssh::ChannelPty,
        kawoosh_systems::ssh::ChannelChild,
    ),
    Failed(String),
}
