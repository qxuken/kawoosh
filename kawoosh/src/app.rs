//! The `kui_native::App`: the pane tree (milestone 3) with the modal editor in
//! every editor pane (milestone 2). The engine (`kawoosh-editor`) owns
//! buffers, views, selections, modes and the keymap; the layout owns
//! which view is where; this file draws both and routes kui's events —
//! keys to the focused pane, the mouse by the pane it landed in, and the
//! engine's effects to what only the shell can do.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossbeam_channel::Sender;
use kawoosh_doc::Version;
use kawoosh_doc::{Buffer, BufferId};
use kawoosh_editor::{Editor, Effect, KeyStroke, Lookup, Mode, Selection, ViewId, motions};
use kawoosh_systems::WakeHandle;
use kawoosh_systems::io::{Incoming, Io, IoMsg, OpenRequest, Request};
use kawoosh_systems::ts::{Job, Token, Ts};
use kawoosh_term::TermSize;
use kui_native::{
    Core, Drag, DragPhase, Event, FocusBy, FocusPhase, FontId, KeyMods, KeyPhase, KeyPress,
    NodeSpec, Scroll, Text, Ui, UiEvent, WindowCommand, WindowPhase,
};

use crate::Pal;
use crate::commands::ShellCommands;
use crate::compile::Compile;
use crate::inspector::Inspector;
use crate::layout::{Content, Layout, PaneId, Place, SplitDir, Width};
use crate::lsp::LspState;
use crate::msg::{Along, Msg};
use crate::notify::Notifications;
use crate::rows::{self, Drawn};
use crate::scripting::Scripting;
use crate::settings::Config;
use crate::terminals::{TermId, Terminals};

pub(crate) const DIVIDER: f32 = 4.0;

#[derive(Clone, PartialEq, Eq)]
enum PasteTarget {
    View {
        view: ViewId,
        buffer: BufferId,
        private: bool,
        mode: Mode,
        linewise: bool,
        version: Version,
        selections: kawoosh_editor::Selections,
    },
    Terminal(
        TermId,
        kawoosh_term::Instance,
        Option<kawoosh_term::PasteOwner>,
    ),
    Cancelled,
}

/// Clipboard contents stay out of confirmation labels and command history.
struct TerminalPaste {
    target: PasteTarget,
    text: String,
}

impl Drop for TerminalPaste {
    fn drop(&mut self) {
        text_buffer::wipe_string(&mut self.text);
    }
}

pub struct Kawoosh {
    pub pal: Pal,
    /// The face every mono run is shaped in, from `font.*` (`look.rs`).
    pub face: crate::look::Face,
    /// The face a markdown buffer's rendered prose is shaped in, from
    /// `font.prose` (`look.rs`); none is the editor's.
    pub prose: Option<kui_native::FontFamily>,
    /// The chrome's face and heights, from the face (`look.rs`).
    pub chrome: crate::look::Chrome,
    /// The face kawoosh ships (`main.rs`), what an empty `font.family` names.
    pub bundled_font: Option<FontId>,
    /// What the look was last built from (`look.rs`).
    pub(crate) look: crate::look::Look,
    /// The fonts pane's windowed probe, when `KAWOOSH_PROBE_FONTS` asks
    /// for one (`fonts::Probe`).
    pub(crate) fonts_probe: Option<crate::fonts::Probe>,
    /// The editor's scrolling probe, when `KAWOOSH_PROBE_SCROLL` asks for
    /// one (`scroll_probe::ScrollProbe`).
    pub(crate) scroll_probe: Option<crate::scroll_probe::ScrollProbe>,
    /// Kitty's images, as kui has them (`term_images.rs`).
    pub(crate) term_images: crate::term_images::TermImages,
    /// Soft wrap (`wrap.rs`): each wrapping view's rows as last drawn —
    /// line, text node, drawn text — for `gj` `gk`; a row move asked for
    /// and not yet resolved; the x a run of them keeps, with the caret
    /// it was kept for.
    pub(crate) wrap_rows: HashMap<ViewId, Vec<(usize, kui_native::Key, crate::rows::Drawn)>>,
    pub(crate) row_move: Option<(ViewId, i32)>,
    pub(crate) row_goal: Option<(f32, usize)>,
    /// When the window was last asked to wake for a status segment's
    /// `every` (status.md): one tick out at a time, the sooner kept.
    pub status_due: Option<std::time::SystemTime>,
    /// The disk-usage pane's walks (`du.rs`, roadmap step 52).
    pub(crate) du: crate::du::SharedDu,
    pub ed: Editor,
    pub layout: Layout,
    pub terms: Terminals,
    pub io: Io,
    /// Private link destinations stay hidden until the corresponding
    /// asynchronous open completes, even after the user switches panes.
    pub(crate) private_opens: HashSet<(BufferId, Version)>,
    pub ts: Ts,
    /// The languages: the builtins and what `kawoosh.language` added
    /// (kui.md D13). What a file is detected as, and which buffers
    /// `ts` gets; the thread holds the same table.
    pub languages: kawoosh_languages::Registry,
    /// The grammars there are to install, and those installed
    /// (docs/design/grammars.md).
    pub grammars: crate::grammars::Grammars,
    pub lsp: LspState,
    /// Completion's session, its sources' indexes and its frecency
    /// (docs/design/completion.md).
    pub completion: crate::completion::State,
    /// The snippet live in the text, if one is (completion.md Decision
    /// 7): one at a time, gone when it ends.
    pub snippet: Option<crate::snippet::Live>,
    /// The signature of the call the caret is in, while one is on show
    /// or asked for (completion.md Decision 10).
    pub signature: crate::signature::State,
    /// The user's snippets by language (completion.md Decision 8),
    /// shared with Lua (`user_snippets.rs`).
    pub user_snippets: crate::user_snippets::Shared,
    /// Background server and formatter installs and registry checks.
    pub lsp_installs: crate::lsp_installs::Installs,
    pub scripting: Scripting,
    /// The hosts reached through ssh (docs/design/domains.md).
    pub domains: crate::domains::Domains,
    /// The config files, their watch, and the last reload.
    pub config: Config,
    /// The watch on the open buffers' files (`disk.rs`).
    pub disk: crate::disk::DiskWatch,
    /// The tabs' directories, followed when moved (`cwd_watch.rs`).
    pub cwd_watch: crate::cwd_watch::CwdWatch,
    /// The watch for a new Kawoosh beside this one (`update.rs`).
    pub(crate) update: crate::update::UpdateWatch,
    /// The project `init.lua` records and the question up (`trust.rs`).
    pub trust: crate::trust::Trust,
    pub compile: Compile,
    /// The searches running and the excerpts on screen (`multis.rs`).
    pub multis: crate::multis::Multis,
    /// The buffer `]q` walks (`compile.rs`).
    pub locations: crate::compile::Locations,
    /// The marks a list put on its files, and what its plugin last
    /// heard (`lists.rs`).
    pub lists: crate::lists::Lists,
    /// Toasts, the corner log and the full log (`notify.rs`).
    pub notes: Notifications,
    /// The log version the `*messages*` buffer was last filled from.
    pub(crate) messages_shown: u64,
    /// The `log` crate's records, once `Logger::install` ran (main).
    pub log_sink: Option<crate::logger::Sink>,
    pub(crate) dismissed_downloads: HashSet<String>,
    pub store: Option<std::rc::Rc<kawoosh_systems::store::Store>>,
    /// Where the store is on disk, for a job that reads it on a
    /// connection of its own; none for one in memory.
    pub(crate) store_path: Option<PathBuf>,
    /// The buffer the app began with — the greeting, on a bare launch:
    /// a restored session replaces it (`restore_session_data`).
    pub(crate) launch: Option<BufferId>,
    /// The shell's command bodies; their specs are in `ed` (`commands`).
    pub(crate) commands: ShellCommands,
    /// The undo histories of buffers, kept in the store, with the
    /// unsaved text of scratches and modified files (`history.rs`).
    pub histories: crate::history::Histories,
    pub(crate) session_saved: bool,
    /// Where each buffer was left when a view moved off it — its
    /// selections, `top` and `left` — so coming back lands there
    /// (`show_buffer`).
    pub(crate) last_pos: HashMap<BufferId, (kawoosh_editor::Selections, usize, f32)>,
    /// The buffer each view showed before the one it shows — vim's
    /// alternate, `#` — where `:bd` goes back to.
    pub(crate) alternate: HashMap<ViewId, BufferId>,
    /// Where the Lua API's types were written (`types.rs`), for the Lua
    /// server's library.
    pub(crate) lua_types: Option<PathBuf>,
    /// The `:` prompt's completion (`cmdline.rs`), while it is open.
    pub cmd_completion: Option<crate::cmdline::CmdCompletion>,
    /// The directories the `:` prompt's paths were completed from, each
    /// listed once while it is open (`cmdline.rs`).
    pub(crate) cmd_dirs: crate::cmdline::Listed,
    /// The compile picker's lines as `:compile`'s candidates, read once
    /// while the `:` prompt is open (`cmdline.rs`).
    pub(crate) cmd_compile_lines: Option<std::rc::Rc<Vec<String>>>,
    /// A shell line's completer's answers while the `:` prompt is open
    /// (`shell_complete.rs`).
    pub(crate) line_complete: crate::shell_complete::ShellComplete,
    /// The working directory: where terminals and `:e` relative paths
    /// start; `:cd` and the file manager move it.
    pub cwd: PathBuf,
    /// The theme's base, for `TERM_APPEARANCE` and the syntax palette.
    pub dark: bool,
    /// kui's devtools panel, toggled with F12 or `:kui_debugger`: on and
    /// showing, not hidden by its close button.
    pub devtools: bool,
    /// What the core was last told (or last said): a change on this side
    /// since is pushed, else the core's own — its close button, its
    /// chords, `KUI_DEVTOOLS` at launch — is taken.
    devtools_synced: Option<bool>,
    /// The syntax tab in it: the focused buffer's tree.
    pub inspector: Inspector,
    /// The trees the editor's indenter reads (`indent.rs`).
    pub(crate) indent_trees: crate::indent::Trees,
    /// Selections walking the syntax tree (`nodes.rs`).
    pub(crate) nodes: crate::nodes::NodeSelect,
    /// `:keys` asked for a mode's root which-key: shown until the
    /// next key.
    pub(crate) keys_help: Option<crate::whichkey::Help>,
    pub(crate) help_legend: Option<PaneId>,
    pub(crate) sequencer: Option<crate::sequencer::Sequencer>,
    /// The `lua:NAME` fact published for the focused Lua view, to be
    /// taken back when the keys leave it (`sync_facts`).
    pub(crate) lua_fact: Option<String>,
    /// The Lua views drawn over buffers' text (`headers.rs`).
    pub(crate) headers: HashMap<kawoosh_doc::BufferId, crate::headers::Header>,
    /// The headers as tall as they draw, as laid out last, by pane.
    pub(crate) header_heights: HashMap<PaneId, f32>,
    /// The field each Lua view had focused last, by the view's name:
    /// where the keys go up into its header.
    pub(crate) header_last: HashMap<String, String>,
    /// The pane being made, while a launcher asks what it is for
    /// (`launcher.rs`).
    pub launcher: Option<crate::launcher::Launcher>,
    /// The pictures the panes draw, by path, and the ones read since
    /// the last frame, for kui to register (`pictures.rs`).
    pub(crate) md_images: crate::pictures::Images,
    /// Each rendered row's height as kui laid it out, by view and line:
    /// what the rendered pane scrolls by, a row being as tall as its
    /// text wraps to — and what they are heights of.
    pub(crate) md_heights: HashMap<ViewId, crate::markdown::Heights>,
    /// What each rendered pane showed as source around its carets last
    /// frame under `markdown.reveal = "span"` (`markdown::Shown`).
    pub(crate) md_shown: HashMap<ViewId, crate::markdown::Shown>,
    /// Where each tall pane's caret row was drawn last frame
    /// (`markdown::Anchor`).
    pub(crate) md_anchor: HashMap<ViewId, crate::markdown::Anchor>,
    /// The first line each editor pane drew last frame: what a click's
    /// row ordinal counts from — the view's `top`, or a line above it in
    /// a pane drawn around its caret (`markdown::Anchored`).
    pub(crate) drawn_top: HashMap<ViewId, usize>,
    /// How far each pane's lines column could scroll sideways last
    /// frame: the wheel's offset is held to it before a frame is drawn,
    /// so what is placed by the offset — a rendered pane's numbers kept
    /// at its edge — agrees with where kui scrolls, which clamps it.
    pub(crate) left_max: HashMap<ViewId, f32>,
    /// Each rendered buffer's tables: their lines, columns and widest
    /// cells, kept while its text and its layers stay as they were.
    pub(crate) md_table_cache: HashMap<BufferId, crate::markdown::TableCache>,
    /// An edit whose tables take longer to read again is a slow one, and
    /// enough slow edits in a row offer once a buffer to draw markdown as
    /// its source (`markdown::TableCache::slow`; a test's zero counts any
    /// edit that read a table).
    pub md_slow_tables: std::time::Duration,
    /// The buffers offered so.
    pub(crate) md_slow_offered: HashSet<BufferId>,
    /// A devtools tab to show on the next frame — `:syntax_tree` asks
    /// for the syntax tab. Once, not every frame: kui's
    /// `set_devtools_tab` is edge-triggered, so a standing request would
    /// pin the strip against the user's own clicks.
    pub(crate) show_tab: Option<&'static str>,
    /// The long lines on show, indexed for their cells (`rows::LineCells`).
    pub(crate) line_cells: rows::LineCellsCache,
    /// Reusable cut and paint buffers shared by successive panes.
    pub(crate) row_scratch: rows::RowScratch,
    /// The status line's path as last fitted, and what for
    /// (`statusline.rs`).
    pub(crate) status_fitted: std::cell::RefCell<crate::statusline::Fitted>,
    /// Where each buffer's notes start when they are a column.
    pub(crate) note_columns: rows::NoteColumns,
    /// What kawoosh last told kui's recording of itself (`perf.rs`).
    pub perf: crate::perf::Perf,
    /// The undo history pane (`:undo history`): which buffer it follows,
    /// its rows and its cursor.
    pub undo: crate::undo::UndoPanel,
    /// Each view drawing a `.kdraw` file as its diagram: where it looks,
    /// what is selected, the gesture under way (`canvas.rs`).
    pub canvas: crate::canvas::Canvases,
    /// The memory's deltas, ring and flush (`moments.rs`).
    pub moments: crate::moments::Moments,
    /// The live marks of the open files (docs/design/marks.md).
    pub(crate) marks: crate::marks::Marks,
    /// Where each pane's caret was last seen, for the jumps' look
    /// (docs/design/jumps.md); the lists are the tabs'.
    pub(crate) jump_look: crate::jumps::Look,
    /// The breadcrumbs' outlines and their asks (docs/design/breadcrumbs.md).
    pub(crate) crumbs: crate::breadcrumbs::Breadcrumbs,
    /// The diffs of buffers with a base, in flight (docs/design/vcs.md).
    pub(crate) vcs: crate::vcs::Vcs,
    /// The working memory pane (`:memory`): the register's past.
    pub memory_pane: crate::memory::MemoryPanel,
    /// The keymap version and, at it, the first words of the commands
    /// keys run — the command line ranks them after the typed ones.
    pub(crate) bound_names: (u64, std::collections::HashSet<String>),
    /// The devtools tab kui shows while the panel is on, as the frame
    /// before had it: what `:syntax_tree` and `:perf` toggle against.
    pub(crate) devtools_shows: Option<String>,
    /// `kawoosh.settings`, the settings pane's door
    /// (`settings_pane.rs`).
    pub(crate) settings_door: crate::settings_pane::SharedDoor,
    /// The icon set, the user's shapes over the shipped ones, shared
    /// with Lua (`icons.rs`).
    pub(crate) icons: crate::icons::Shared,
    /// The panes whose view drew a key legend, shared with Lua
    /// (`legends.rs`).
    pub(crate) legends: crate::legends::Shared,
    /// Every pane's own settings (`:setlocal`), shared with Lua
    /// (`pane_settings.rs`).
    pub(crate) pane_settings: crate::pane_settings::Shared,
    /// The face each pane's body was last drawn in (`look::PaneFace`).
    pub(crate) pane_faces: HashMap<PaneId, crate::look::PaneFace>,
    /// kui's latency HUD — frame times as a graph in the corner —
    /// toggled with `:kui_framerate_hud`.
    pub hud: bool,
    pub(crate) wake: WakeHandle,
    /// How often this app's watches stat a host's paths (`ssh.poll_secs`).
    pub(crate) beat: kawoosh_systems::watch::Beat,
    /// Brings the frame that ends a yank's wash (`sync_flash`).
    flash_alarm: kawoosh_systems::Alarm,
    /// The next beat of a status segment's clock (`sync_status_tick`).
    pub(crate) status_alarm: kawoosh_systems::Alarm,
    /// A moving picture's next frame (`picture_play`).
    pub(crate) picture_alarm: kawoosh_systems::Alarm,
    /// A replay's next event (`term_cast`).
    pub(crate) replay_alarm: kawoosh_systems::Alarm,
    /// Wake handles made before the app was — the logger's — set with
    /// the app's own in `setup`.
    pub(crate) shared_wakes: Vec<WakeHandle>,
    /// The version each buffer was last sent to `ts`, so a frame submits
    /// only what changed.
    pub(crate) ts_sent: HashMap<BufferId, Version>,
    /// The command socket's path once listening (`App::setup`).
    pub socket: Option<PathBuf>,
    /// What a terminal's `$EDITOR` is: `kawoosh-edit` beside the binary
    /// (`shipped_editor`), or the binary linked under that name beside
    /// the socket (`editor_link`).
    pub(crate) editor_shim: Option<PathBuf>,
    /// The directory `editor_link` made for this run, removed at its end.
    pub(crate) editor_link_dir: Option<PathBuf>,
    /// The kawoosh a WSL distro's shim runs through interop: this
    /// binary, unless a test names the one cargo built.
    pub cli_exe: Option<PathBuf>,
    /// `$EDITOR --wait` callers, answered when their buffer closes.
    pub(crate) waiters: HashMap<BufferId, Vec<Sender<String>>>,
    pub quit: bool,
    /// Text for the clipboard at the next frame — `on_event` has no `Ui`.
    pub(crate) clip_out: Option<String>,
    /// Files for the clipboard at the next frame, whole paths (kui F247).
    pub(crate) clip_files_out: Option<Vec<String>>,
    /// A secret for the clipboard at the next frame, written marked
    /// concealed and transient (`yank clipboard`, secrets.md Decision 8).
    pub(crate) clip_secret_out: Option<String>,
    /// A socket command waiting for its save or screenshot to finish.
    pub(crate) command_reply: Option<Sender<String>>,
    /// Pictures of the window asked for, handed to kui at the next
    /// frame, and who waits on them (`screenshots.rs`).
    pub(crate) shots: crate::screenshots::Screenshots,
    awaiting_paste: Option<PasteTarget>,
    /// kui allows one outstanding request. Retain a fresh request made
    /// for a different destination until the old reply has been consumed.
    queued_paste: Option<PasteTarget>,
    terminal_paste: Option<TerminalPaste>,
    /// The clipboard asked for to see what is on it (`sync_clipboard`),
    /// not to paste: its answer goes to the register.
    pub(crate) clip_probe: bool,
    /// Whether the focused pane's last frame drew the completion's
    /// ghost: a rendered markdown row that wraps draws none, and a key
    /// that accepts one it cannot see would put an invisible word in the
    /// text (`Kawoosh::completion_on_show`, the `completion` fact).
    pub(crate) ghost_shown: bool,
    /// Whether the focused pane drew the completion's popup last frame:
    /// its keys hold only for a popup on the screen.
    pub(crate) popup_shown: bool,
    /// Whether the focused pane drew the information panel last frame,
    /// and whether it was a signature: their keys hold only then.
    pub(crate) panel_shown: bool,
    pub(crate) signature_shown: bool,
    /// The focused pane's key sink as last drawn (`focus_sink`): where a
    /// click that opened a file sends the keyboard (`on_event_with`).
    pub(crate) sink: Option<kui_native::Key>,
    /// The last text kawoosh put on the clipboard, which is not news.
    pub(crate) clip_last: Option<String>,
    /// Whether an editor pane had the keys last frame: the keys coming
    /// back to one is when the clipboard is looked at, as the window
    /// coming back is.
    pub(crate) clip_editor_seen: bool,
    /// Buffers a view stopped showing since the last sweep — switched
    /// away from (`show_buffer`) or closed with its pane (`drop_view`) —
    /// the only ones `sweep_scratches` looks at.
    pub(crate) left: Vec<BufferId>,
    /// Which buffers are private, their masks, the reveal
    /// (docs/design/secrets.md).
    pub(crate) secrets: crate::secrets::Secrets,
    /// The wheel's fraction of a line carried to the next notch.
    pub(crate) scroll_carry: Option<(ViewId, f32)>,
    /// What the wheel turned with ⌘ or Ctrl held that did not make a
    /// pixel of `font.size` yet (`look.rs`, `on_zoom`).
    pub(crate) zoom_carry: f32,
    /// False after a wheel scroll, so the view stays where the wheel put
    /// it until the caret moves again.
    pub(crate) follow_caret: bool,
    pub(crate) drag_anchor: Option<usize>,
    /// Which of the menu bar's own chords the keymap leaves free, for
    /// the keymap's version it was read at (`menus.rs`): a chord the
    /// bar binds is AppKit's before any keymap hears it.
    pub(crate) bar_chords: Option<(u64, crate::menus::FreeChords)>,
    /// The split divider being dragged, by path.
    pub(crate) dragging: Option<String>,
    /// The pane being dragged by its title bar, and where the pointer is
    /// (`on_pane_drag`); the drop it would make is drawn over the pane
    /// under it.
    pub(crate) pane_drag: Option<(PaneId, f32, f32)>,
    /// The tab the pointer holds on the tab strip, by where it is now,
    /// and whether the pointer has left the click's slop — a drag, the
    /// tab following it (`on_tab_drag`).
    pub(crate) tab_drag: Option<(usize, bool)>,
    /// The tab strip's row as last drawn, whose geometry says which
    /// tab's place the pointer is over.
    pub(crate) tabs_key: Option<kui_native::Key>,
    /// The tabs' order as last drawn, by `Tab::id`: the same tabs in
    /// another order glide to their places.
    pub(crate) tabs_order: Vec<u64>,
    /// That glide, while it runs (`chrome::TabsGlide`).
    pub(crate) tabs_glide: Option<crate::chrome::TabsGlide>,
    pub(crate) body_h: f32,
    /// The strip's shape as last drawn, so the frame it changes on
    /// reveals the focused column (`render_strip`).
    pub(crate) strip_seen: Option<crate::panes::StripShape>,
    /// Frames left on which the focused column is revealed again, and
    /// on which the columns slide.
    pub(crate) strip_settling: u8,
    /// The title bar's height this frame (`chrome.rs`): the platform's,
    /// read off the window.
    pub(crate) title_h: f32,
    /// The active tab and the count as last drawn: a change reveals
    /// the active tab.
    pub(crate) tabs_seen: Option<(usize, usize)>,
    /// Whether `layout.default` has decided the tabs already open
    /// (`sync_layout_settings`), which it does once.
    pub(crate) layout_default_seen: bool,
    /// Panes whose column is far enough off the ribbon's viewport that
    /// this frame draws their chrome and no rows (`Kawoosh::culled`).
    pub(crate) culled: std::collections::HashSet<PaneId>,
    /// An alignment `zs` / `ze` / `zz` asked for, for the next frame.
    pub(crate) strip_align: Option<crate::panes::StripAlign>,
    /// The room past the strip's ends an alignment made (`StripRoom`).
    pub(crate) strip_room: Option<crate::panes::StripRoom>,
    /// Every column drawn so far, by number, so a column arriving in a
    /// strip already on show is the one that slides in.
    pub(crate) strip_known: std::collections::HashSet<u64>,
    /// The ribbon as last declared (`StripFrame`): whether this frame's
    /// widths ease from it, and how much longer it grew.
    pub(crate) strip_frame: Option<crate::panes::StripFrame>,
    /// Room held past the ribbon's end while its widths ease, and the
    /// time it is held until (`render_strip`).
    pub(crate) strip_slack: Option<(f32, f64)>,
    /// The dock's view of the workspaces (roadmap step 32).
    pub(crate) dock_state: crate::dock::DockState,
    /// A mono cell's advance and height, measured each frame.
    pub(crate) cell: (f32, f32),
    /// A terminal grid's cell: the mono cell on whole device pixels, as
    /// kui's cell grid draws it. At a fractional scale it is not `cell`
    /// — a 23 px row at 125% is 29 device px, 23.2 — and rows counted
    /// by `cell` ran past the pane's foot.
    pub(crate) grid_cell: (f32, f32),
    /// Modifier state, from the root's `on_modifiers` (kui ADR 0048).
    pub(crate) mods: KeyMods,
    /// The question on show, if one (`confirm.rs`): the keys are its.
    pub confirm: Option<crate::confirm::Confirm>,
    /// What waits on the confirm's answer, and the field it has: a
    /// connection's question (a host key, a passphrase, a password).
    pub(crate) asking: Option<crate::confirm::Asking>,
    /// Jobs a plugin asked for (`kawoosh.fs.list(path, fn)`) whose
    /// answer is still out on the io thread.
    pub(crate) pending_jobs: usize,
    /// The formatter runs in flight (`format.rs`).
    pub(crate) format: crate::format::FormatState,
    /// For tests: a job runs where it is asked for and its answer lands
    /// in the same frame, so a listing is there when the key returns.
    pub jobs_inline: bool,
    /// A run with no window (`kawoosh --headless`, `headless.rs`): its
    /// socket under its own name, keys over it, replies after a frame.
    pub headless: Option<crate::headless::Headless>,
    /// For tests: the URLs a link would have handed the OS, kept here
    /// instead when set (`links::follow_link`).
    pub urls_opened: Option<Vec<String>>,
    /// For tests: the paths `kawoosh.reveal` would have handed the
    /// file manager, and whether inside, kept here instead when set.
    pub revealed: Option<Vec<(PathBuf, bool)>>,
}

/// How long a yank's ranges stay washed.
pub const FLASH: std::time::Duration = std::time::Duration::from_millis(150);

impl Kawoosh {
    pub fn new(title: impl Into<String>, text: &str) -> Self {
        let mut ed = Editor::new();
        ed.background_writes = true;
        crate::tool_catalog::apply_formatters(&mut ed.settings);
        let b = ed.add_buffer(Buffer::new(title, text));
        let view = ed.add_view(b);
        let wake = WakeHandle::new();
        let secrets_wake = wake.named("secrets");
        let beat = kawoosh_systems::watch::Beat::default();
        let pane_settings = std::rc::Rc::new(std::cell::RefCell::new(
            crate::pane_settings::PaneSettings::new(&ed.settings),
        ));
        let mut app = Self {
            pal: Pal::default(),
            face: Default::default(),
            prose: None,
            chrome: Default::default(),
            bundled_font: None,
            look: Default::default(),
            du: Default::default(),
            fonts_probe: crate::fonts::Probe::from_env(),
            scroll_probe: crate::scroll_probe::ScrollProbe::from_env(),
            term_images: Default::default(),
            wrap_rows: HashMap::new(),
            row_move: None,
            row_goal: None,
            status_due: None,
            ed,
            layout: Layout::new(Content::Editor(view)),
            terms: Terminals::default(),
            io: Io::new(wake.named("io")),
            private_opens: HashSet::new(),
            ts: Ts::spawn(wake.named("parser")),
            languages: kawoosh_languages::Registry::builtin(),
            grammars: crate::grammars::Grammars::default(),
            lsp: LspState::new(wake.clone()),
            completion: crate::completion::State::new(wake.clone()),
            snippet: None,
            signature: crate::signature::State::default(),
            user_snippets: Default::default(),
            lsp_installs: crate::lsp_installs::Installs::new(wake.named("lsp installs")),
            scripting: Scripting {
                servers: crate::lsp_rules::builtin(),
                ..Default::default()
            },
            domains: Default::default(),
            config: Config::new(wake.named("settings"), beat.clone()),
            disk: crate::disk::DiskWatch::new(wake.named("disk"), beat.clone()),
            cwd_watch: crate::cwd_watch::CwdWatch::new(wake.named("cwd"), beat.clone()),
            update: Default::default(),
            trust: Default::default(),
            compile: Compile::default(),
            multis: Default::default(),
            locations: Default::default(),
            lists: Default::default(),
            notes: Notifications::new(wake.named("toasts")),
            messages_shown: 0,
            log_sink: None,
            dismissed_downloads: Default::default(),
            store: None,
            store_path: None,
            launch: Some(b),
            commands: ShellCommands::default(),
            histories: crate::history::Histories::new(wake.named("histories")),
            session_saved: false,
            last_pos: HashMap::new(),
            alternate: HashMap::new(),
            lua_types: None,
            cmd_completion: None,
            cmd_dirs: Default::default(),
            cmd_compile_lines: None,
            line_complete: Default::default(),
            cwd: std::env::current_dir().unwrap_or_default(),
            dark: true,
            devtools: false,
            devtools_synced: None,
            inspector: Inspector::new(wake.named("inspector")),
            indent_trees: Default::default(),
            nodes: Default::default(),
            keys_help: None,
            help_legend: None,
            sequencer: None,
            lua_fact: None,
            headers: HashMap::new(),
            header_heights: HashMap::new(),
            header_last: HashMap::new(),
            launcher: None,
            md_images: Default::default(),
            md_heights: HashMap::new(),
            md_shown: HashMap::new(),
            md_anchor: HashMap::new(),
            drawn_top: HashMap::new(),
            left_max: HashMap::new(),
            md_table_cache: HashMap::new(),
            md_slow_tables: crate::markdown::SLOW_TABLES,
            md_slow_offered: HashSet::new(),
            canvas: Default::default(),
            show_tab: None,
            devtools_shows: None,
            settings_door: Default::default(),
            icons: Default::default(),
            legends: Default::default(),
            pane_settings,
            pane_faces: HashMap::new(),
            line_cells: Default::default(),
            row_scratch: Default::default(),
            status_fitted: Default::default(),
            note_columns: Default::default(),
            perf: Default::default(),
            undo: Default::default(),
            moments: crate::moments::Moments::new(wake.named("moments")),
            marks: Default::default(),
            jump_look: Default::default(),
            crumbs: crate::breadcrumbs::Breadcrumbs::new(wake.named("breadcrumbs")),
            vcs: crate::vcs::Vcs::new(wake.named("vcs")),
            memory_pane: Default::default(),
            bound_names: Default::default(),
            hud: false,
            flash_alarm: kawoosh_systems::Alarm::latest(wake.named("flash")),
            status_alarm: kawoosh_systems::Alarm::soonest(wake.named("status tick")),
            picture_alarm: kawoosh_systems::Alarm::soonest(wake.named("picture frame")),
            replay_alarm: kawoosh_systems::Alarm::soonest(wake.named("replay")),
            wake,
            beat,
            shared_wakes: Vec::new(),
            ts_sent: HashMap::new(),
            socket: None,
            editor_shim: None,
            cli_exe: None,
            editor_link_dir: None,
            waiters: HashMap::new(),
            quit: false,
            clip_out: None,
            clip_files_out: None,
            clip_secret_out: None,
            command_reply: None,
            shots: Default::default(),
            awaiting_paste: None,
            queued_paste: None,
            terminal_paste: None,
            clip_probe: false,
            ghost_shown: false,
            popup_shown: false,
            panel_shown: false,
            signature_shown: false,
            sink: None,
            clip_last: None,
            clip_editor_seen: true,
            left: Vec::new(),
            secrets: crate::secrets::Secrets::new(secrets_wake),
            scroll_carry: None,
            zoom_carry: 0.0,
            follow_caret: true,
            drag_anchor: None,
            bar_chords: None,
            dragging: None,
            pane_drag: None,
            tab_drag: None,
            tabs_key: None,
            tabs_order: Vec::new(),
            tabs_glide: None,
            body_h: 600.0,
            strip_seen: None,
            strip_settling: 0,
            title_h: 0.0,
            tabs_seen: None,
            strip_align: None,
            strip_room: None,
            culled: Default::default(),
            layout_default_seen: false,
            strip_known: Default::default(),
            strip_frame: None,
            strip_slack: None,
            dock_state: Default::default(),
            cell: (7.8, crate::rows::LH),
            grid_cell: (8.0, crate::rows::LH),
            mods: KeyMods::NONE,
            confirm: None,
            asking: None,
            pending_jobs: 0,
            format: Default::default(),
            jobs_inline: false,
            headless: None,
            urls_opened: None,
            revealed: None,
        };
        app.install_commands();
        crate::settings::declare_shell_settings(&mut app.ed.settings);
        app.ed.indenter = Some(Box::new(app.indent_trees.indenter()));
        app.ed.syntax_objects = Some(Box::new(app.indent_trees.objects()));
        app.sync_language_names();
        app
    }

    /// The app's wake, for a system made beside it — a test's logger.
    pub fn wake_handle(&self) -> WakeHandle {
        self.wake.clone()
    }

    /// A wake handle made before the app — the logger's — to be set
    /// with the app's own once the window's waker is known.
    pub fn share_wake(&mut self, wake: WakeHandle) {
        self.shared_wakes.push(wake);
    }

    /// The focused pane's terminal, if it is one.
    pub fn term_of_focused(&self) -> Option<TermId> {
        self.term_of(self.layout.focused())
    }

    /// `path` as the user wrote it — `~/x`, `../y` — against the working
    /// directory (`kawoosh_systems::fs::expand`), in the one spelling a
    /// file has (a WSL share's path on its domain, a distro's drive the
    /// local one: `Kawoosh::one_spelling`).
    pub fn resolve(&self, path: &Path) -> PathBuf {
        self.one_spelling(kawoosh_systems::fs::expand(path, &self.cwd))
    }

    /// `:cd`: the focused tab's working directory moved, and with it
    /// the editor's (docs/design/workspaces.md) — not the process's.
    pub fn set_cwd(&mut self, dir: &Path) {
        let dir = self.resolve(dir);
        if self.domain_gate(&dir, crate::domains::Pending::Cd(dir.clone())) {
            return;
        }
        if !kawoosh_systems::fs::is_dir(&dir) {
            self.ed.message = format!("not a directory: {}", dir.display());
            return;
        }
        // The focused tab's — from the dock too, which has none.
        self.layout.tab_mut().cwd = Some(dir.clone());
        self.apply_cwd(dir, "cd");
        self.ed.message = self.cwd.display().to_string();
    }

    /// `dir` the editor's cwd (docs/design/workspaces.md): the process's
    /// own is never moved — every spawn is handed its directory — and
    /// the project layer and the trusted `init.lua` are read again only
    /// when `dir` is in another project, whose files above it are not
    /// the same list; the settings watch follows it either way. `how`
    /// is what `kawoosh.on_cwd` is told: `cd`, `tab` for a switch to a
    /// tab in another directory, `moved` or `gone` for one moved or
    /// deleted under it (`cwd_watch.rs`).
    pub(crate) fn apply_cwd(&mut self, dir: PathBuf, how: &'static str) {
        let project = |d: &Path| {
            (
                crate::settings::project_settings_files(d),
                crate::trust::project_init_files(d),
            )
        };
        let moved = project(&self.cwd) != project(&dir);
        self.ed.cwd = dir.clone();
        self.cwd = dir;
        self.scripting.cwd_how = how;
        if moved {
            self.reload_project_settings();
            self.reload_project_init();
        }
        // Where a `.kawoosh` could appear is the directory's own, even
        // where none is yet.
        self.rewatch_config();
    }

    /// The editor's cwd made the focused tab's, after anything that may
    /// have switched tabs; a tab with none yet (the first, a session's
    /// from before) takes the one there is.
    pub(crate) fn sync_cwd(&mut self) {
        self.ed.sync_search_tab(
            self.layout.tab().id,
            &self
                .layout
                .tabs
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>(),
        );
        match &self.layout.tab().cwd {
            None => self.layout.tab_mut().cwd = Some(self.cwd.clone()),
            Some(c) if *c != self.cwd => {
                let c = c.clone();
                self.apply_cwd(c, "tab");
            }
            Some(_) => {}
        }
    }

    /// Declares `sink` the focused pane's: it takes the keyboard when the
    /// declaration starts (kui's rule), or now, when nothing holds it — a
    /// press on a dead spot of the devtools panel blurs kui's focus to
    /// none, and a modal editor has no state in which the keyboard goes
    /// nowhere. A click on the chrome leaves the keyboard where it was
    /// (`keep_focus` on the title bar, the tabs, a pane's title).
    pub(crate) fn focus_sink(&mut self, ui: &mut Ui<'_>, sink: kui_native::Key) {
        self.sink = Some(sink);
        ui.take_key_focus(sink);
        if ui.key_focus().is_none() {
            ui.focus(sink);
        }
    }

    /// The last text kawoosh put on the system clipboard.
    pub fn clipboard_last(&self) -> Option<&str> {
        self.clip_last.as_deref()
    }

    /// A mono cell's advance and height, as measured last frame.
    pub fn cell_metrics(&self) -> (f32, f32) {
        self.cell
    }

    /// A terminal grid's cell, on whole device pixels as it is drawn.
    pub fn grid_cell_metrics(&self) -> (f32, f32) {
        self.grid_cell
    }

    /// Pane `pane`'s terminal, if it is one.
    pub fn term_of(&self, pane: PaneId) -> Option<TermId> {
        match self.layout.content(pane) {
            Some(Content::Terminal(t)) => Some(t),
            _ => None,
        }
    }

    // ------------------------------------------------------------ io

    /// Buffers whose text moved since `ts` last saw them get a snapshot;
    /// answers that came back are applied through the journal.
    pub(crate) fn sync_syntax(&mut self) {
        // A plugin's text, highlighted: its runs named and coloured as
        // the theme has them, handed to the callback that asked.
        let texts: Vec<_> = self.ts.text_answers.try_iter().collect();
        if !texts.is_empty()
            && let Some(rt) = self.scripting.rt.clone()
        {
            let dark = self.dark;
            for a in texts {
                self.pending_jobs = self.pending_jobs.saturating_sub(1);
                let runs: Vec<kawoosh_lua::HighlightRun<'_>> = a
                    .runs
                    .iter()
                    .map(|r| {
                        let t = Token::from_style(r.style);
                        let st = self.syntax_style_for(t, dark);
                        kawoosh_lua::HighlightRun {
                            from: r.range.start,
                            to: r.range.end,
                            token: t.name(),
                            color: self.syntax_color_for(t, dark).map(|c| c.to_hex()),
                            bold: st.bold,
                            italic: st.italic,
                            underline: st.underline,
                            strike: st.strike,
                        }
                    })
                    .collect();
                rt.publish(&self.ed, self.focused_view());
                rt.highlighted(a.token, &runs);
            }
            self.drain_lua();
        }
        // A buffer's outline, as a server's symbols: the path its
        // file's (or its name), the kind the grammar's.
        let (marks, outlines): (Vec<_>, Vec<_>) = self
            .ts
            .outline_answers
            .try_iter()
            .partition(|a| self.marks.asked(a.token));
        for a in marks {
            self.mark_outline(a);
        }
        let (crumbs, outlines): (Vec<_>, Vec<_>) = outlines
            .into_iter()
            .partition(|a| self.crumbs.asked(a.token));
        for a in crumbs {
            self.crumbs_outline(a);
        }
        let (symbols, outlines): (Vec<_>, Vec<_>) = outlines
            .into_iter()
            .partition(|a| self.completion.asked_outline(a.token));
        for a in symbols {
            self.completion_outline(a);
        }
        if !outlines.is_empty()
            && let Some(rt) = self.scripting.rt.clone()
        {
            for a in outlines {
                self.pending_jobs = self.pending_jobs.saturating_sub(1);
                let path = self.ed.buffers.get(a.buffer).map(|b| {
                    b.path
                        .clone()
                        .unwrap_or_else(|| std::path::PathBuf::from(&b.name))
                });
                let result = a.result.map(|items| {
                    let path = path.unwrap_or_default();
                    let mut names: Vec<String> = Vec::new();
                    items
                        .into_iter()
                        .map(|o| {
                            names.truncate(o.depth as usize);
                            let container = names.last().cloned();
                            names.push(o.name.clone());
                            kawoosh_systems::lsp::Symbol {
                                name: o.name,
                                kind: 0,
                                kind_name: Some(o.kind),
                                detail: o.detail,
                                container,
                                path: path.clone(),
                                line: o.line,
                                character: o.character,
                                depth: o.depth,
                                end_line: Some(o.end_line),
                            }
                        })
                        .collect()
                });
                rt.publish(&self.ed, self.focused_view());
                rt.symbols_answered(a.token, result);
            }
            self.drain_lua();
        }
        for a in self.ts.drain() {
            // What the parser thread took, reported with the frame.
            self.perf.parses.push(a.elapsed);
            // The spans whose syntax changed, for the tree hooks.
            let spans: Vec<std::ops::Range<usize>> = a
                .updates
                .iter()
                .filter(|u| u.layer == kawoosh_systems::ts::SYNTAX_LAYER)
                .map(|u| u.span.clone())
                .collect();
            self.nodes
                .news
                .parsed(a.buffer, a.version, spans, a.tree.is_some());
            if let Some(b) = self.ed.buffers.get_mut(a.buffer) {
                for u in a.updates {
                    let _ = b.apply(u);
                }
            }
            // The tree behind the runs, for the inspector: a handle, so
            // holding it copies nothing.
            if let Some(rt) = &self.scripting.rt {
                rt.set_tree(a.buffer, a.tree.clone().map(|t| (a.version, t)));
            }
            let language = self
                .ed
                .buffers
                .get(a.buffer)
                .map_or_else(String::new, |b| b.language.to_string());
            self.indent_trees
                .answered(a.buffer, &language, a.version, a.tree.as_ref(), a.parse);
            match a.tree {
                Some(t) => {
                    self.inspector.trees.insert(a.buffer, (a.version, t));
                }
                None => {
                    self.inspector.trees.remove(&a.buffer);
                }
            }
        }
        self.inspector
            .trees
            .retain(|id, _| self.ed.buffers.contains_key(*id));
        self.indent_trees
            .retain(|id| self.ed.buffers.contains_key(id));
        self.tell_trees();
        // What a pane shows, and the files whose excerpts a multibuffer
        // drew last frame.
        let mut shown: Vec<BufferId> = self.ed.views.values().map(|v| v.buffer).collect();
        shown.extend(self.multis.visible.iter().copied());
        shown.sort();
        shown.dedup();
        self.sync_grammar_sources();
        self.check_grammar_updates();
        // The languages on show with a grammar to install and none in,
        // met for the first time (`grammars.install`).
        let mut unmet: Vec<String> = Vec::new();
        for id in shown {
            let Some(b) = self.ed.buffers.get(id) else {
                continue;
            };
            if !self.languages.has_grammar(&b.language) {
                if self.grammar_unmet(&b.language) && !unmet.iter().any(|l| **l == *b.language) {
                    unmet.push(b.language.to_string());
                }
                continue;
            }
            if self.ts_sent.get(&id) == Some(&b.version()) {
                continue;
            }
            // The edits since the last job, for the thread's tree; none
            // when there was no job or the journal no longer reaches it.
            let edits = self
                .ts_sent
                .get(&id)
                .and_then(|v| b.journal().edits_since(*v).ok())
                .map(|it| it.cloned().collect());
            self.ts_sent.insert(id, b.version());
            self.ts.submit(Job {
                buffer: id,
                language: b.language.to_string(),
                snapshot: b.snapshot(),
                edits,
            });
        }
        for language in unmet {
            self.grammar_met(&language);
        }
        self.ask_crumbs();
        self.ask_diffs();
    }

    /// Blocks until `ts` has answered for every buffer sent — for tests,
    /// which have no loop to be woken. By the clock, up to 30 s: two
    /// hundred tries five milliseconds apart gave up within a second
    /// under load, before the parser answered (a review's 32 copies of
    /// `syntax.rs`, 2026-10-18).
    pub fn wait_for_syntax(&mut self) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < until {
            self.sync_syntax();
            // Pending: a buffer sent whose layer has not landed yet, or
            // whose tree is still an older version's.
            let pending = self.ts_sent.iter().any(|(id, v)| {
                self.ed.buffers.get(*id).is_some_and(|b| {
                    b.version() == *v
                        && (b
                            .layer_names()
                            .all(|n| n != kawoosh_systems::ts::SYNTAX_LAYER)
                            || self
                                .inspector
                                .trees
                                .get(id)
                                .is_some_and(|(tv, _)| *tv != *v))
                })
            });
            if !pending {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Everything the systems sent since the last frame, and the
    /// terminals' output for a frame's budget (`pump_ptys`).
    pub(crate) fn drain_io(&mut self) {
        for msg in self.io.drain() {
            match msg {
                IoMsg::Pty { id } => {
                    self.terms.flowing.insert(id);
                }
                IoMsg::DomainUp { name } => self.domain_up(&name),
                IoMsg::DomainFailed {
                    name,
                    error,
                    declined,
                } => self.domain_failed(&name, &error, declined),
                IoMsg::DomainFellBack { name, why } => self.domain_fell_back(&name, &why),
                IoMsg::DomainDropped { name } => self.domain_dropped(&name, None),
                IoMsg::DomainAsk {
                    name,
                    question,
                    reply,
                } => self.domain_ask(&name, question, reply),
                IoMsg::PtyClosed { id } => self.pty_closed(id),
                IoMsg::Request(incoming) => self.on_request(incoming),
                IoMsg::Grammar { name, step } => self.on_grammar(name, step),
                IoMsg::Grammars(result) => self.on_grammars(result),
                IoMsg::FsDone { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.fs_done(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::FsAttrs { token, changed } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.fs_attrs(token, &changed);
                        self.drain_lua();
                    }
                }
                IoMsg::FsApplied {
                    token,
                    outcomes,
                    last,
                } => {
                    if last {
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    }
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.fs_applied(token, &outcomes, last);
                        self.drain_lua();
                    }
                }
                IoMsg::FsCopying {
                    token,
                    title,
                    copying,
                } => self.copying_progress(token, title, copying),
                IoMsg::FsRemoving {
                    token,
                    title,
                    removing,
                } => self.removing_progress(token, title, removing),
                IoMsg::Listed { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.listed(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::FsStat {
                    token,
                    result,
                    local,
                } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.stated(token, result, local);
                        self.drain_lua();
                    }
                }
                IoMsg::FsRead { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.file_read(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::JsonRead { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.json_read(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::Filtered { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.filtered(token, result);
                }
                IoMsg::Diffed { token, hunks } => self.diffed(token, hunks),
                IoMsg::Anchor { token, offset } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.anchor_found(token, offset);
                }
                IoMsg::Image {
                    path,
                    result,
                    drawn,
                } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.image_decoded(path, result, drawn);
                }
                IoMsg::Searched {
                    token,
                    root,
                    result,
                } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.searched(token, root, result);
                }
                IoMsg::Sized { walk, batch } => self.sized(walk, batch),
                IoMsg::PromptListed { dir, entries } => self.prompt_listed(dir, entries),
                IoMsg::LineCompleted { serial, values } => self.line_completed(serial, values),
                IoMsg::NuCompleted { serial, values } => self.nu_completed(serial, values),
                IoMsg::Programs(names) => self.programs_listed(names),
                IoMsg::App(answer) => {
                    if answer.is::<crate::scripting::ListedChannel>() {
                        let w = answer
                            .downcast::<crate::scripting::ListedChannel>()
                            .expect("checked above");
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                        if let Some(rt) = self.scripting.rt.clone() {
                            rt.publish(&self.ed, self.focused_view());
                            rt.listed_channel(w.token, w.result);
                            self.drain_lua();
                        }
                    } else if answer.is::<crate::disk::ConflictPreview>() {
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                        self.confirm_conflict(
                            *answer
                                .downcast::<crate::disk::ConflictPreview>()
                                .expect("checked type"),
                        );
                    } else if answer.is::<crate::disk::Comparison>() {
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                        self.compared_file(
                            *answer
                                .downcast::<crate::disk::Comparison>()
                                .expect("checked type"),
                        );
                    } else if answer.is::<crate::disk::Accepted>() {
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                        self.accepted_disk(
                            *answer
                                .downcast::<crate::disk::Accepted>()
                                .expect("checked type"),
                        );
                    } else if answer.is::<crate::format::SavedSnapshot>() {
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                        self.snapshot_written(
                            *answer
                                .downcast::<crate::format::SavedSnapshot>()
                                .expect("checked type"),
                        );
                    } else if answer.is::<crate::compile::LocationResult>() {
                        self.pending_jobs = self.pending_jobs.saturating_sub(1);
                        self.location_found(
                            *answer
                                .downcast::<crate::compile::LocationResult>()
                                .expect("checked type"),
                        );
                    } else if let Ok(w) = answer.downcast::<crate::compile::PackagesWalked>() {
                        self.packages_walked(*w);
                    }
                }
                IoMsg::CompletionWords { index, masks } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.completion_words_indexed(index, masks);
                }
                IoMsg::CompletionStore {
                    workspace,
                    accepts,
                    recent,
                } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.completion_store_read(workspace, accepts, recent);
                }
                IoMsg::CompletionListed {
                    token,
                    dir,
                    entries,
                } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    self.completion_listed(token, dir, entries);
                }
                IoMsg::Walked { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.walked(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::Sqlite { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.sqlite_rows(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::SqliteSchema { token, result } => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(rt) = self.scripting.rt.clone() {
                        rt.publish(&self.ed, self.focused_view());
                        rt.sqlite_schema(token, result);
                        self.drain_lua();
                    }
                }
                IoMsg::ProcLine { id, line } if self.lsp_installs.owns_process(id) => {
                    self.install_process_output(id, &line, false);
                }
                IoMsg::ProcErr { id, line } if self.lsp_installs.owns_process(id) => {
                    self.install_process_output(id, &line, true);
                }
                IoMsg::ProcStartFailed { id, error } if self.lsp_installs.owns_process(id) => {
                    self.finish_install_process(id, Err(error));
                }
                IoMsg::ProcExit { id, code } if self.lsp_installs.owns_process(id) => {
                    let result = match code {
                        Some(0) => Ok(()),
                        Some(code) => Err(format!("exit code {code}")),
                        None => Err("process terminated".into()),
                    };
                    self.finish_install_process(id, result);
                }
                // A process a plugin spawned: its lines are gathered
                // for one call after the drain (`flush_proc_lines`).
                IoMsg::ProcLine { id, line } if self.scripting.procs.contains_key(&id) => {
                    if let Some(p) = self.scripting.procs.get_mut(&id) {
                        p.lines.push(line);
                    }
                }
                IoMsg::ProcErr { id, line } if self.scripting.procs.contains_key(&id) => {
                    if let Some(p) = self.scripting.procs.get_mut(&id) {
                        p.err.push(line);
                    }
                }
                IoMsg::ProcOut { id, text } if self.scripting.procs.contains_key(&id) => {
                    if let Some(p) = self.scripting.procs.get_mut(&id) {
                        p.out = Some(text);
                    }
                }
                IoMsg::ProcStartFailed { id, error } if self.scripting.procs.contains_key(&id) => {
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(p) = self.scripting.procs.remove(&id) {
                        let quiet = self
                            .scripting
                            .rt
                            .as_ref()
                            .is_some_and(|rt| rt.proc_quiet(p.token));
                        if !quiet {
                            self.ed.message = format!("spawn: {error}");
                        }
                        log::warn!("spawn: {error}");
                        if let Some(rt) = self.scripting.rt.clone() {
                            rt.publish(&self.ed, self.focused_view());
                            self.publish_layout();
                            rt.proc_err(p.token, vec![error]);
                            rt.proc_exit(p.token, None, None);
                            self.drain_lua();
                        }
                    }
                    self.start_queued_procs();
                }
                IoMsg::ProcExit { id, code } if self.scripting.procs.contains_key(&id) => {
                    self.flush_proc_lines();
                    self.pending_jobs = self.pending_jobs.saturating_sub(1);
                    if let Some(p) = self.scripting.procs.remove(&id)
                        && let Some(rt) = self.scripting.rt.clone()
                    {
                        rt.publish(&self.ed, self.focused_view());
                        // The panes as they are now, not as they were
                        // when the process was asked for: a page read
                        // into a pane made since (`man.lua`).
                        self.publish_layout();
                        rt.proc_exit(p.token, code, p.out);
                        self.drain_lua();
                    }
                    self.start_queued_procs();
                }
                other @ (IoMsg::ProcLine { .. }
                | IoMsg::ProcExit { .. }
                | IoMsg::ProcStartFailed { .. }
                | IoMsg::ProcErr { .. }
                | IoMsg::ProcOut { .. }) => self.on_proc_msg(other),
                IoMsg::Opening {
                    request,
                    done,
                    total,
                } => {
                    if self.open_progress(&request, Some((done, total))) {
                        self.ed.buffers[request.buffer].open_progress(done, total);
                    }
                }
                IoMsg::Opened {
                    request,
                    text,
                    mapped,
                    conflicts,
                    elapsed,
                    disk,
                } => {
                    let id = request.buffer;
                    let hidden = self.private_opens.contains(&(id, request.version));
                    if self.open_progress(&request, None) {
                        let b = &mut self.ed.buffers[id];
                        let path = request.path;
                        let version = b.attach(text);
                        if let Some(index) = conflicts {
                            self.vcs.conflicts.insert(
                                id,
                                kawoosh_editor::conflicts::ConflictScan::opened(version, index),
                            );
                        }
                        b.mapped = mapped;
                        b.set_disk_baseline(disk);
                        self.recover_link_file(id, &path, hidden);
                        if let Some(b) = self.ed.buffers.get(id)
                            && &*b.language == kawoosh_languages::FALLBACK
                        {
                            let lang = self.language_of(&path, &first_line(b));
                            self.ed.buffers[id].language = lang.into();
                        }
                        if hidden {
                            self.ed.message = "opened private link".into();
                            continue;
                        }
                        let b = &self.ed.buffers[id];
                        self.ed.message = format!(
                            "\"{}\" {}L, {}B {} in {:.1}s",
                            b.name,
                            b.line_count(),
                            b.len(),
                            if mapped { "mapped" } else { "read" },
                            elapsed.as_secs_f64()
                        );
                    }
                }
                IoMsg::OpenReserved { request } => {
                    let hidden = self
                        .private_opens
                        .contains(&(request.buffer, request.version));
                    if self.open_progress(&request, None) {
                        // Leave no placeholder to claim the alias on a later open.
                        let id = request.buffer;
                        if let Some(waiters) = self.waiters.remove(&id) {
                            for reply in waiters {
                                let _ = reply.send("error: save in progress".into());
                            }
                        }
                        self.ed.buffers[id].fail_open();
                        let next = if self.ed.views.values().any(|v| v.buffer == id) {
                            self.back_from(id)
                        } else {
                            id
                        };
                        self.delete_buffer(id, next);
                        self.ed.message = if hidden {
                            "private link unavailable".into()
                        } else {
                            format!("cannot open {}: save in progress", request.path.display())
                        };
                    }
                }
                IoMsg::OpenFailed {
                    request,
                    error,
                    missing,
                } => {
                    let id = request.buffer;
                    let hidden = self.private_opens.contains(&(id, request.version));
                    if self.open_progress(&request, None) {
                        let path = request.path;
                        self.ed.message = if hidden {
                            "private link unavailable".into()
                        } else {
                            format!("cannot open {}: {error}", path.display())
                        };
                        // A host's path with no file there yet: a new
                        // file, as one read on the frame is (`buffer_for`).
                        if missing && kawoosh_systems::fs::domain_of(&path).is_some() {
                            let b = &mut self.ed.buffers[id];
                            b.attach(text_buffer::Buffer::with_text(b""));
                            self.ed.message = if hidden {
                                "opened private link".into()
                            } else {
                                format!("\"{}\" [new file]", path.display())
                            };
                            self.recover_link_file(id, &path, hidden);
                        } else {
                            self.ed.buffers[id].fail_open();
                        }
                    }
                }
                IoMsg::Counted {
                    buffer,
                    version,
                    pattern,
                    ignore_case,
                    count,
                    elapsed,
                } => {
                    // Remembered for the next `n` in the same text, and
                    // into the message while it is still that search's —
                    // the same pattern, the text unchanged, the message
                    // not yet something else.
                    let current = self
                        .ed
                        .search
                        .as_ref()
                        .is_some_and(|s| s.is(&pattern, ignore_case))
                        && self
                            .ed
                            .buffers
                            .get(buffer)
                            .is_some_and(|b| b.version() == version);
                    if current {
                        if let Some(s) = self.ed.search.as_mut() {
                            s.count = Some((buffer, version, count));
                        }
                        let shown = self
                            .ed
                            .search
                            .as_ref()
                            .map_or(pattern.as_str(), |s| s.shown())
                            .to_string();
                        if self.ed.message.starts_with(&format!("/{shown}  ")) {
                            let wrapped = if self.ed.message.ends_with("· wrapped") {
                                " · wrapped"
                            } else {
                                ""
                            };
                            self.ed.message = format!(
                                "/{shown}  {count} match(es) in {:.1}s{wrapped}",
                                elapsed.as_secs_f64()
                            );
                        }
                    }
                }
                IoMsg::Found {
                    buffer,
                    version,
                    pattern,
                    ignore_case,
                    view,
                    head,
                    hit,
                    elapsed,
                } => {
                    let view = ViewId::from_ffi(view);
                    if self.ed.search_landed(
                        buffer,
                        version,
                        &pattern,
                        ignore_case,
                        view,
                        head,
                        hit,
                    ) {
                        self.follow_caret = true;
                        log::debug!("search landed after {:.1}s", elapsed.as_secs_f64());
                    }
                }
            }
        }
        self.pump_ptys();
        self.pump_replays();
    }

    pub(crate) fn jobs_settled(&self) -> bool {
        self.pending_jobs == 0 && !self.lsp_installs.running()
    }

    /// Blocks until every job a plugin asked for has been answered —
    /// for tests, which have no loop to be woken. What Lua has queued
    /// is applied before the count: a view asks for work as it draws
    /// (the picker's search, on the frame its query changed), and that
    /// waits in the queue for the frame after, which a window is owed
    /// and a test is not. Counted without it, the wait found nothing
    /// begun and returned before the search had.
    pub fn wait_for_jobs(&mut self) {
        for _ in 0..12_000 {
            self.drain_lua();
            self.drain_io();
            self.flush_proc_lines();
            self.run_native_wakes();
            self.sync_syntax();
            self.drain_lsp_installs();
            if self.jobs_settled() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Blocks until every buffer being opened has its text — for tests
    /// and the perf harness, which have no loop to be woken.
    pub fn wait_for_open(&mut self) {
        for _ in 0..12_000 {
            self.drain_io();
            if self.ed.buffers.values().all(|b| b.loading().is_none()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A request over the command socket (mvp.md Decision 3b).
    fn on_request(&mut self, Incoming { request, reply }: Incoming) {
        self.sync_facts();
        match request {
            Request::Open {
                path,
                wait,
                line,
                domain,
            } => {
                // From a host's shim: the path is that host's.
                let path = match domain.filter(|d| !d.is_empty()) {
                    Some(d) => kawoosh_systems::fs::on_domain(&d, Path::new(&path)),
                    None => PathBuf::from(path),
                };
                let path = if kawoosh_systems::fs::is_absolute(&path) {
                    path
                } else {
                    kawoosh_systems::fs::join(&self.cwd, &path)
                };
                // A refused open must neither move the previous caret
                // nor register a waiter on the previous buffer.
                if self.ed.open_reserved(&path) {
                    let _ = reply.send("error: save in progress".into());
                    return;
                }
                // A caller that waits and hands over a file under the
                // temp directory is `ansible-vault edit`'s shape: the
                // buffer is private (docs/design/secrets.md).
                if wait {
                    self.secrets.waited = Some(path.clone());
                }
                self.open_in_editor(&path, line, None);
                self.secrets.waited = None;
                match (wait, self.focused_view().map(|v| self.ed.views[v].buffer)) {
                    (true, Some(id)) => self.waiters.entry(id).or_default().push(reply),
                    _ => {
                        let _ = reply.send("ok".into());
                    }
                }
            }
            Request::Stdin { text, wait } => {
                let id = self.ed.add_buffer(Buffer::new("*stdin*", &text));
                match self.focused_view().or_else(|| self.claim_launcher()) {
                    Some(v) => self.show_buffer(v, id),
                    None => {
                        let v = self.ed.add_view(id);
                        self.layout.open(Content::Editor(v), Place::Column);
                    }
                }
                if wait {
                    self.waiters.entry(id).or_default().push(reply);
                } else {
                    let _ = reply.send("ok".into());
                }
            }
            // `kawoosh theme`: the base the panes are on, for a shell's
            // prompt hook (roadmap step 6).
            Request::Theme => {
                let _ = reply.send(if self.dark { "dark" } else { "light" }.into());
            }
            // `kawoosh pick SOURCE [QUERY]`: answered when the picker
            // is taken or closed.
            Request::Pick { source, query } => self.pick_request(&source, &query, reply),
            Request::Keys { notation } => self.keys_request(&notation, reply),
            Request::Wait => self.wait_request(reply),
            Request::Ex { line } => {
                // Any view will do for a command that needs one.
                let v = self.command_view();
                self.ed.message.clear();
                // A picture of the window the line asks for answers
                // once kui has written it (`screenshots.rs`).
                self.command_reply = Some(reply);
                self.ed.execute(v, &line);
                self.drain_effects();
                if let Some(reply) = self.command_reply.take() {
                    let _ = reply.send(self.ed.message.clone());
                }
            }
        }
    }

    /// `:q` / `:wq`: vim's meaning — the pane closes when there are
    /// others, and the app quits from the last one. A buffer an
    /// `$EDITOR --wait` caller is waiting on answers the caller instead
    /// of quitting, since "the editor exited" is what it asked about.
    /// `:q` (`force`: `:q!`). Unsaved changes in the pane's buffer are
    /// kept for the next launch as a draft when there is a store, and
    /// refuse the quit when there is not — except a buffer an `$EDITOR
    /// --wait` caller is waiting on, whose caller reads the file: that
    /// one wants `:wq` or `:q!`. With `!` the changes are discarded.
    fn request_quit(&mut self, force: bool) {
        if !self.ed.writing.is_empty() {
            self.ed.message = "save in progress; wait for it to finish".into();
            return;
        }
        let pane = self.layout.focused();
        let buffer = self.view_of(pane).map(|v| self.ed.views[v].buffer);
        if let Some(b) = buffer
            && self.ed.buffers[b].modified
        {
            if force {
                self.discard(b);
            } else if self.waiters.contains_key(&b) {
                self.ed.message = "unsaved changes (:wq to hand back, :q! to discard)".into();
                return;
            } else if !self.keep_draft_for_quit(b) {
                return;
            }
        }
        let alone = self.layout.visible_panes().len() == 1 && self.layout.tabs.len() == 1;
        if !alone {
            self.shell_command("close", &[], None);
            return;
        }
        match buffer {
            Some(b) if self.waiters.contains_key(&b) => self.release_waiters(b),
            _ => {
                let others: Vec<_> = self
                    .ed
                    .listed_buffers()
                    .into_iter()
                    .filter(|id| Some(*id) != buffer && self.ed.buffers[*id].modified)
                    .collect();
                if others.into_iter().all(|id| self.keep_draft_for_quit(id)) {
                    self.quit = true;
                }
            }
        }
    }

    /// `:qa` (`force`: `:qa!`): as `request_quit`, over every buffer.
    pub(crate) fn request_quit_all(&mut self, force: bool) {
        if !self.ed.writing.is_empty() {
            self.ed.message = "save in progress; wait for it to finish".into();
            return;
        }
        let modified: Vec<_> = self
            .ed
            .listed_buffers()
            .into_iter()
            .filter(|&id| self.ed.buffers[id].modified)
            .collect();
        if force {
            for id in modified {
                self.discard(id);
            }
        } else if modified.into_iter().any(|id| !self.keep_draft_for_quit(id)) {
            return;
        }
        self.quit = true;
    }

    /// Answers `--wait` callers on `id` — a buffer that was closed.
    /// The yank flash: the ranges the last yank took are washed for
    /// [`FLASH`] after it, and the alarm brings the frame that takes the
    /// wash off; an edit since, or the buffer gone, ends it at once.
    fn sync_flash(&mut self) {
        let Some(f) = self.ed.flash.as_ref() else {
            return;
        };
        let live = self
            .ed
            .buffers
            .get(f.buffer)
            .is_some_and(|b| b.version() == f.version);
        if !live || f.at.elapsed() >= FLASH {
            self.ed.flash = None;
        } else {
            self.flash_alarm.set(f.at + FLASH);
        }
    }

    pub(crate) fn release_waiters(&mut self, id: BufferId) {
        if let Some(ws) = self.waiters.remove(&id) {
            for w in ws {
                let _ = w.send("closed".into());
            }
        }
    }

    /// Sizes terminal `id` to `w × h` px of cells — its pane's cells,
    /// which may be its own size (pane-settings.md Decision 4).
    pub(crate) fn fit_terminal(&mut self, id: TermId, w: f32, h: f32) -> TermSize {
        // A replay keeps the recording's size: a program drew for that.
        if self.is_replay(id) {
            return self
                .terms
                .map
                .get(&id)
                .map_or(TermSize { rows: 24, cols: 80 }, |t| t.size());
        }
        let (cw, ch) = self.term_grid(id);
        let size = TermSize {
            cols: ((w / cw).floor().max(2.0)) as u16,
            rows: ((h / ch).floor().max(1.0)) as u16,
        };
        if let Some(t) = self.terms.map.get_mut(&id) {
            t.resize(size);
        }
        size
    }

    /// Closes buffer `id` as `:bd` does: the tab in front lets it go,
    /// its panes on it moved to another of the tab's — a new scratch
    /// when it was the last — and it closes when nobody else holds it
    /// (workspaces.md Decision 7, amended 2026-10-07), its unsaved
    /// changes kept unless `force` (the reason is the error). Another
    /// tab's, or the dock's, it stays open there, unsaved or not.
    /// A field's buffer is the field's, closed with it, never here.
    pub(crate) fn close_buffer(&mut self, id: BufferId, force: bool) -> Result<(), &'static str> {
        if self.ed.is_field_buffer(id) {
            return Err("a field's buffer closes with its field");
        }
        let shared = self.held_past_front(id);
        if !shared && self.ed.buffers[id].modified {
            if !force {
                return Err("unsaved changes (:bd! to discard)");
            }
            self.discard(id);
        }
        let next = self.back_from(id);
        if self.let_go(id, next) {
            self.delete_buffer(id, next);
        } else {
            self.ed.message = format!(
                "{} left to the other tabs that have it",
                self.ed.buffers[id].name
            );
        }
        Ok(())
    }

    /// Where the focused pane goes from buffer `id`: the buffer it came
    /// from, where it was left, as vim's `:bd` goes back; else the
    /// first other one the tab holds — never another tab's, even under
    /// `buffers.scope = "all"`; else a new scratch.
    pub(crate) fn back_from(&mut self, id: BufferId) -> BufferId {
        self.note_tab_buffers();
        let holds = self.tab_holds(self.layout.tab);
        let listed: Vec<BufferId> = self
            .ed
            .listed_buffers()
            .into_iter()
            .filter(|b| *b != id && holds.contains(b))
            .collect();
        let back = self
            .focused_view()
            .filter(|v| self.ed.views[*v].buffer == id)
            .and_then(|v| self.alternate.get(&v).copied())
            .filter(|b| listed.contains(b));
        match back.or_else(|| listed.first().copied()) {
            Some(n) => n,
            None => self.ed.add_buffer(Buffer::new("*scratch*", "")),
        }
    }

    /// `p` and the system clipboard (`clipboard.system`, on by default):
    /// a yank is on the clipboard already, and what arrived there from
    /// elsewhere — another program, a terminal's selection — is read
    /// when the window comes back to the front and when the keys come
    /// into an editor pane from another kind, and made the register's
    /// newest (`Editor::adopt_clipboard`), so `p` puts it.
    fn sync_clipboard(&mut self, core: &mut Core, window_back: bool) {
        let editor = self.focused_view().is_some();
        let was_editor = std::mem::replace(&mut self.clip_editor_seen, editor);
        if self.ed.settings.bool("clipboard.system") == Some(false) {
            return;
        }
        // A look kui no longer awaits was answered — its text reached
        // `on_event_with` before this frame, which took the flag — or
        // went elsewhere; either way the next text is typing, not the
        // clipboard.
        if self.clip_probe && !core.awaiting_paste() {
            self.clip_probe = false;
        }
        let back = window_back || (editor && !was_editor);
        // kui holds one ask at a time and drops a second: a look asked
        // while another paste is out would claim that paste's answer, so
        // it is asked only when the ask is its own.
        if back && self.awaiting_paste.is_none() && !self.clip_probe && !core.awaiting_paste() {
            core.request_paste();
            self.clip_probe = core.awaiting_paste();
        }
    }

    /// A plugin can reuse a field for a different stage before a
    /// clipboard reply arrives. Consume that reply without inserting it.
    pub(crate) fn reset_paste_field(&mut self, view: ViewId) {
        if matches!(self.awaiting_paste, Some(PasteTarget::View { view: v, .. }) if v == view) {
            self.awaiting_paste = Some(PasteTarget::Cancelled);
        }
        if matches!(self.queued_paste, Some(PasteTarget::View { view: v, .. }) if v == view) {
            self.queued_paste = None;
        }
    }

    /// A modal interrupt invalidates even a reply arriving after it closes.
    pub(crate) fn cancel_pending_paste(&mut self) {
        if self.awaiting_paste.is_some() {
            self.awaiting_paste = Some(PasteTarget::Cancelled);
        }
        self.queued_paste = None;
        self.terminal_paste = None;
    }

    pub(crate) fn answer_terminal_paste(&mut self, accept: bool) -> bool {
        let Some(paste) = self.terminal_paste.take() else {
            return false;
        };
        if accept
            && paste.target == self.paste_target()
            && let PasteTarget::Terminal(id, ..) = paste.target
        {
            self.term_paste(id, &paste.text);
        }
        true
    }

    fn paste_target(&self) -> PasteTarget {
        if self.confirm.is_some() {
            return PasteTarget::Cancelled;
        }
        if let Some(view) = self.keyed_view() {
            let buffer = self.ed.views[view].buffer;
            PasteTarget::View {
                view,
                buffer,
                private: self.ed.buffers[buffer].private,
                mode: self.ed.mode(view),
                linewise: self.ed.views[view].visual_linewise,
                version: self.ed.buffers[buffer].version(),
                selections: self.ed.typing_sites(view).clone(),
            }
        } else if let Some(term) = self.term_of_focused()
            && let Some(instance) = self.terms.input_instance(term)
        {
            // A running job can return to its shell during the clipboard read.
            let job = self
                .terms
                .map
                .get(&term)
                .filter(|t| t.instance() == instance)
                .map(|t| t.paste_owner());
            PasteTarget::Terminal(term, instance, job)
        } else {
            PasteTarget::Cancelled
        }
    }

    /// Input requested before the environment arrived belongs to the
    /// reserved instance's first job. Bind it before sending queued keys.
    pub(crate) fn adopt_terminal_paste(&mut self, id: TermId) {
        for paste in [&mut self.awaiting_paste, &mut self.queued_paste] {
            if let Some(PasteTarget::Terminal(target, instance, job)) = paste
                && *target == id
                && let Some(term) = self.terms.map.get(&id)
                && term.instance() == *instance
            {
                *job = Some(term.paste_owner());
            }
        }
    }

    pub(crate) fn request_paste(&mut self) {
        let target = self.paste_target();
        if target == PasteTarget::Cancelled {
            return;
        }
        // An outstanding refresh owns the next clipboard reply. Queue a
        // separate read for the explicit paste, even in the same view.
        if self.clip_probe {
            self.awaiting_paste = Some(PasteTarget::Cancelled);
            self.queued_paste = Some(target);
        } else if let Some(pending) = &self.awaiting_paste {
            if *pending != target {
                self.awaiting_paste = Some(PasteTarget::Cancelled);
                self.queued_paste = Some(target);
            }
        } else {
            self.awaiting_paste = Some(target);
        }
    }

    /// Whether `id` is an empty `*scratch*` — no path, no hook, no
    /// text, not a field's: what the launcher's `s` and `:enew` make,
    /// nothing in it to lose. The sweep takes one no pane shows; a
    /// compile takes the pane showing one (compile.md Decision 21).
    pub(crate) fn is_empty_scratch(&self, id: BufferId) -> bool {
        self.ed.buffers.get(id).is_some_and(|b| {
            b.name == "*scratch*" && b.path.is_none() && b.hook.is_none() && b.is_empty()
        }) && !self.ed.is_field_buffer(id)
    }

    /// An empty `*scratch*` no pane shows goes — the one a launcher's
    /// `<Esc>` made and a file then replaced, the one `:enew` left
    /// behind — so `:ls` and the pickers list what holds something.
    /// Only a buffer a view has just left can have become one: the
    /// sweep looks at those (`left`), so a scratch nothing has shown
    /// yet — a plugin's, made in the background — is not taken.
    pub(crate) fn sweep_scratches(&mut self) {
        if self.left.is_empty() {
            return;
        }
        let left = std::mem::take(&mut self.left);
        let shown: std::collections::HashSet<BufferId> =
            self.ed.views.values().map(|v| v.buffer).collect();
        let mut gone: Vec<BufferId> = left
            .into_iter()
            .filter(|id| self.is_empty_scratch(*id) && !shown.contains(id))
            .collect();
        gone.sort();
        gone.dedup();
        for id in gone {
            self.delete_buffer(id, id);
        }
    }

    /// What a closed pane showed, let go: an editor pane's view
    /// (`drop_view`), a terminal, the memory pane's filter. Every pane
    /// closed goes through here — `:close`, `:only`, `:tabclose`.
    pub(crate) fn drop_content(&mut self, c: Content) {
        match c {
            Content::Editor(v) => self.drop_view(v),
            Content::Terminal(t) => {
                self.terms.forget(t);
                self.terms.spawned.remove(&t);
                self.terms.done.remove(&t);
                // A shell waiting on its host is not brought back to a
                // pane that is gone.
                self.domains.terminals.retain(|(_, id, _)| *id != t);
            }
            Content::Memory => self.memory_filter_clear(),
            Content::Lua(_) | Content::Undo => {}
        }
    }

    /// Removes view `v`, whose pane is gone: the buffer it showed is
    /// noted for the sweep, and a `--wait` caller on it answered when
    /// no other pane shows it.
    pub(crate) fn drop_view(&mut self, v: ViewId) {
        self.ed.abandon_input(v);
        let Some(view) = self.ed.views.remove(v) else {
            return;
        };
        self.left.push(view.buffer);
        if self.ed.buffers.contains_key(view.buffer) && !self.buffer_shown(view.buffer) {
            self.release_waiters(view.buffer);
        }
    }

    /// Removes buffer `id`: every view on it moves to `next`, a
    /// `--wait` caller on it is answered, the server told, and what
    /// was remembered about it forgotten. A multibuffer still showing
    /// it holds it, as a pane does: it is handed back instead
    /// ([`Self::hand_back`]).
    pub(crate) fn delete_buffer(&mut self, id: BufferId, next: BufferId) {
        // Each view on it shows `next` where it was last left there.
        let on: Vec<ViewId> = self
            .ed
            .views
            .iter()
            .filter(|(_, v)| v.buffer == id)
            .map(|(k, _)| k)
            .collect();
        for v in on {
            self.show_buffer(v, next);
        }
        if self.ed.multi_holds(id) {
            self.hand_back(id);
        } else {
            self.drop_buffer(id);
        }
    }

    /// Buffer `id`, closed while a multibuffer still shows it, borrowed
    /// again (docs/design/search.md Decision 5): out of `:ls`, the
    /// pickers, every tab's own and the session, a `--wait` caller on it
    /// answered — but open, its excerpts as live as before, the server
    /// still holding it. It closes with the last multibuffer that holds
    /// it, as one only a search opened does.
    fn hand_back(&mut self, id: BufferId) {
        self.alternate.retain(|_, b| *b != id);
        for t in &mut self.layout.tabs {
            t.holds.remove(&id);
        }
        self.ed.borrowed.insert(id);
        self.release_waiters(id);
    }

    /// Removes buffer `id`, which no view shows: a `--wait` caller on
    /// it answered, the server told, and what was remembered about it
    /// forgotten.
    pub(crate) fn drop_buffer(&mut self, id: BufferId) {
        self.alternate.retain(|_, b| *b != id);
        // A scratch's row goes with it when nothing in it is unsaved:
        // one typed in and undone back to empty kept its undo as a row,
        // and came back, hidden and empty, at every launch after.
        let b = &self.ed.buffers[id];
        if b.path.is_none() && !b.modified {
            self.discard(id);
        }
        self.ed.remove_buffer(id);
        self.compile.forget(id);
        self.forget_scrollback(id);
        self.forget_jump_ranges(id);
        self.release_waiters(id);
        self.last_pos.remove(&id);
        self.ts_sent.remove(&id);
        self.completion_forget_buffer(id);
        self.secrets.forget(id);
        self.scripting.watched.remove(&id);
        self.scripting.paints.remove(&id);
        self.histories.forget(id);
        self.lsp
            .lsp
            .send(kawoosh_systems::lsp::Cmd::Close { buffer: id });
    }

    /// Resizes the focused pane by `by` along `dir`: the dock's share
    /// when the dock has the keyboard (its height only), else the
    /// tab's tree, the message saying when nothing in that axis holds
    /// the pane. In a strip the horizontal axis is the column's width,
    /// stepped through the presets a step per twentieth asked — so
    /// `<A-S-l>` is one step, `3<A-S-l>` three — and the message names
    /// the preset it landed on (scrolling-tab.md Decision 2).
    pub(crate) fn resize_pane(&mut self, dir: SplitDir, by: f32) {
        // In the dock: its own splits first; up and down past them is
        // the dock's height.
        if self.layout.in_the_dock()
            && let Some(d) = self.layout.dock.as_mut()
        {
            let f = d.focused;
            let alone = matches!(
                &d.layout,
                crate::layout::Kind::Tree(crate::layout::Node::Pane(_))
            );
            if !d.resize(f, dir, by) {
                match dir {
                    SplitDir::V => {
                        self.layout.dock_ratio = (self.layout.dock_ratio + by).clamp(0.1, 0.9)
                    }
                    SplitDir::H if alone => self.ed.message = "the dock spans the window".into(),
                    SplitDir::H => self.ed.message = "no pane beside this one".into(),
                }
            }
            return;
        }
        let focused = self.layout.focused();
        if dir == SplitDir::H && self.layout.tab().is_scroll() {
            let strip = self.layout.tab().strip().unwrap();
            let Some(i) = strip.column_of(focused) else {
                return;
            };
            let column = &strip.columns[i];
            let mut preferred = 0;
            let mut max_chars = u32::MAX;
            if matches!(column.width, Width::Auto | Width::Characters(_)) {
                let handle = if i + 1 == strip.columns.len() {
                    self.strip_gap()
                } else {
                    0.0
                };
                let mut panes = Vec::new();
                column.node.panes(&mut panes);
                for pane in panes {
                    let (want, cell, chrome) =
                        self.column_text_metrics(pane, self.face_of(pane), handle);
                    preferred = preferred.max(want);
                    if let Some(frame) = self.strip_frame {
                        let fit = ((frame.vw.floor() - chrome) / cell) as u32;
                        max_chars = max_chars.min(fit.max(1));
                    }
                }
            }
            let steps = ((by.abs() / 0.05).round() as usize).max(1);
            let mut moved = false;
            for _ in 0..steps {
                if !self.layout.step_width(by > 0.0, preferred, max_chars) {
                    break;
                }
                moved = true;
            }
            let width = self.layout.tab().strip().unwrap().columns[i].width.name();
            self.ed.message = if moved {
                format!("column {width}")
            } else {
                format!("column {width} already")
            };
            return;
        }
        if !self.layout.tab_mut().resize(focused, dir, by) {
            self.ed.message = match dir {
                SplitDir::H => "no pane beside this one".into(),
                SplitDir::V => "no pane above or below this one".into(),
            };
        }
    }

    /// `layout.default` and `layout.column_width` into the layout, on
    /// the frame the settings moved (`sync_look` calls it). The first
    /// time — the first frame, after any session came back — the
    /// default also decides what the tabs already open are, so a
    /// `layout.default = scroll` window opens as a strip rather than
    /// waiting for a `:tabnew`.
    pub(crate) fn sync_layout_settings(&mut self) {
        self.layout.new_tabs_scroll = self.ed.settings.str("layout.default") == Some("scroll");
        if let Some(w) = self
            .ed
            .settings
            .str("layout.column_width")
            .and_then(crate::layout::Width::parse)
        {
            self.layout.column_width = w;
        }
        if !std::mem::replace(&mut self.layout_default_seen, true) {
            self.layout.apply_default_kind();
        }
    }

    /// Whether any pane still shows buffer `id`.
    pub(crate) fn buffer_shown(&self, id: BufferId) -> bool {
        self.layout
            .all_panes()
            .into_iter()
            .any(|p| matches!(self.view_of(p), Some(v) if self.ed.views[v].buffer == id))
    }

    pub fn from_file(path: &Path) -> Self {
        let mut app = Self::new("*scratch*", "");
        app.open_first(path);
        app
    }

    /// Opens the command line's path in the app as it starts — after
    /// the config, so the plugins' openers see it: `kawoosh DIR` lists
    /// the directory. The scratch buffer the app began with stands in
    /// for the path: it opens in the scratch's pane — `init.lua` may
    /// have opened a view beside it and focused that — and the scratch
    /// goes when no pane shows it.
    pub fn open_first(&mut self, path: &Path) {
        let scratch = self
            .ed
            .buffers
            .iter()
            .find(|(_, b)| b.name == "*scratch*" && b.path.is_none())
            .map(|(id, _)| id);
        let pane = scratch.and_then(|s| {
            self.layout
                .all_panes()
                .into_iter()
                .find(|p| matches!(self.view_of(*p), Some(v) if self.ed.views[v].buffer == s))
        });
        if let Some(p) = pane {
            self.layout.focus(p);
        }
        self.open(path);
        if let Some(scratch) = scratch
            && !self.buffer_shown(scratch)
        {
            self.ed.remove_buffer(scratch);
        }
    }

    /// The focused pane's view, if it is an editor pane.
    pub fn focused_view(&self) -> Option<ViewId> {
        match self.layout.focused_content() {
            Some(Content::Editor(v)) => Some(v),
            _ => None,
        }
    }

    /// The file `%` names: the focused editor's (its buffer's file, or
    /// the one a scratch stands for), else the one a plugin's pane says
    /// it shows (`opts.path`: `:hex`'s, `:image`'s, `:sqlite`'s).
    pub(crate) fn front_file(&self) -> Option<PathBuf> {
        match self.focused_view() {
            Some(v) => self.ed.percent_path(v).ok(),
            None => self.pane_file(),
        }
    }

    /// The file the focused plugin's pane says it shows (`opts.path`).
    pub(crate) fn pane_file(&self) -> Option<PathBuf> {
        let focused = self.layout.focused();
        match self.layout.content(focused) {
            Some(Content::Lua(name)) => self.scripting.rt.as_ref()?.view_file(&name, focused),
            _ => None,
        }
    }

    pub(crate) fn view_of(&self, pane: PaneId) -> Option<ViewId> {
        match self.layout.content(pane) {
            Some(Content::Editor(v)) => Some(v),
            _ => None,
        }
    }

    /// The buffer for `path`: the one already open, or loaded, or — for a
    /// path that does not exist — a new unwritten buffer named for it.
    pub(crate) fn buffer_for(&mut self, path: &Path) -> Option<BufferId> {
        self.buffer_for_link(path, false)
    }

    pub(crate) fn buffer_for_link(&mut self, path: &Path, hidden: bool) -> Option<BufferId> {
        let resolved = self.resolve(path);
        let path = resolved.as_path();
        if let Some(id) = self.ed.buffer_at(path) {
            return Some(id);
        }
        if self.ed.open_reserved(path) {
            self.ed.message = format!("cannot open {}: save in progress", path.display());
            return None;
        }
        // A host's file is read on the io thread whatever its size: its
        // stat and its read are round trips, which the window does not
        // wait on (docs/design/domains.md, "Built, speed"). The buffer
        // stands in, read only, until the text lands — or, when there
        // is no such file, becomes a new one then.
        if kawoosh_doc::fs::remote(path).is_some_and(|r| r.is_ok()) {
            let waited = self.secrets.waited.as_deref() == Some(path);
            let private = self.private_path(path, waited);
            let id = self.open_on_io_thread(path, 0);
            self.ed.buffers[id].private = private;
            if private {
                self.drop_file_history(path);
            }
            return Some(id);
        }
        // A big file is opened on the io thread — mapped and indexed in
        // parallel while the window goes on drawing — and its buffer
        // stands in meanwhile, saying how far the open is.
        if let Ok(meta) = std::fs::metadata(path)
            && meta.is_file()
            && meta.len() as usize >= ASYNC_OPEN_BYTES
        {
            return Some(self.open_on_io_thread(path, meta.len() as usize));
        }
        let mut buf = match Buffer::from_file(path) {
            Ok(mut b) => {
                b.language = self.language_of(path, &first_line(&b)).into();
                b
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut b =
                    Buffer::new(kawoosh_systems::fs::basename(path).unwrap_or_default(), "");
                b.path = Some(path.to_path_buf());
                b.language = self.language_of(path, "").into();
                self.ed.message = format!("\"{}\" [new file]", path.display());
                b
            }
            Err(e) => {
                self.ed.message = format!("cannot open {}: {e}", path.display());
                return None;
            }
        };
        let waited = self.secrets.waited.as_deref() == Some(path);
        let private = self.private_path(path, waited);
        // A help page is read-only however it is reached (`help.rs`).
        buf.read_only = crate::help::is_page(path);
        buf.private = private;
        let id = self.ed.add_buffer(buf);
        self.recover_link_file(id, path, hidden);
        Some(id)
    }

    /// The buffer for `path` before its text has arrived: the io thread
    /// maps and indexes the file and `drain_io` attaches it. What a file
    /// past [`ASYNC_OPEN_BYTES`] takes; a test takes it with a small one.
    pub fn open_on_io_thread(&mut self, path: &Path, total: usize) -> BufferId {
        let mut buf = Buffer::opening(path, total);
        // By the name alone; the `#!` line is read when the text lands.
        buf.language = self.language_of(path, "").into();
        buf.private = self.private_path(path, false);
        let id = self.ed.add_buffer(buf);
        self.io
            .open_file_unless(id, &self.ed.buffers[id], self.ed.remote_open_guard());
        id
    }

    /// Opens `path` in the focused editor pane (or a new pane if the
    /// focus is elsewhere) — unless a plugin's opener takes it.
    pub fn open(&mut self, path: &Path) {
        // A host that is down: connected first, the open done after.
        let resolved = self.resolve(path);
        if self.domain_gate(&resolved, crate::domains::Pending::Open(resolved.clone())) {
            return;
        }
        if self.opened_by_plugin(path, false) {
            return;
        }
        self.open_file(path);
    }

    /// `open` past the openers: the caller asked them already. Asked
    /// twice, an opener that takes a path once — the vault's, falling
    /// back to the ciphertext — took it again.
    pub(crate) fn open_file(&mut self, path: &Path) {
        let Some(id) = self.buffer_for(path) else {
            return;
        };
        match self.focused_view().or_else(|| self.claim_launcher()) {
            Some(v) => self.show_buffer(v, id),
            None => {
                let v = self.ed.add_view(id);
                self.layout.open(Content::Editor(v), Place::Column);
            }
        }
    }

    /// Whether a plugin's opener took `path` (`kawoosh.on_open`): a
    /// directory is the file manager's, which lists it. Asked with the
    /// path resolved, and what the opener asked for is done here.
    pub(crate) fn opened_by_plugin(&mut self, path: &Path, private: bool) -> bool {
        let Some(rt) = self.scripting.rt.clone() else {
            return false;
        };
        let resolved = self.resolve(path);
        self.publish_layout();
        self.note_workspace();
        rt.set_workspace(self.moments.workspace());
        rt.publish(&self.ed, self.focused_view());
        let taken = rt.open_hook(&resolved.to_string_lossy(), private);
        if taken {
            self.drain_lua();
        }
        taken
    }

    /// Shows buffer `id` in `view`. The caret and scroll of the buffer
    /// left are remembered (`last_pos`), and the one shown comes back
    /// where it was last left — `:b`, `:bn`, a listing's `<CR>` on the
    /// file `-` came from — or at the top the first time.
    pub fn show_buffer(&mut self, view: ViewId, id: BufferId) {
        // The alternates of views that have gone with their panes.
        let views = &self.ed.views;
        self.alternate.retain(|v, _| views.contains_key(*v));
        // Shown in a pane, a multibuffer's source is a buffer like any other.
        self.ed.borrowed.remove(&id);
        if self.ed.views[view].buffer == id {
            return;
        }
        self.cancel_anchor(view);
        // Insert and visual are the buffer's they began in
        // (pane-placement.md Decision 6).
        self.ed.leave_for_another_buffer(view);
        let v = &mut self.ed.views[view];
        self.last_pos
            .insert(v.buffer, (v.sels.clone(), v.top, v.left));
        self.alternate.insert(view, v.buffer);
        self.left.push(v.buffer);
        v.buffer = id;
        v.goal_col = None;
        match self.last_pos.get(&id) {
            Some((sels, top, left)) => {
                // Clamped: the text may have changed under another view.
                let len = self.ed.buffers[id].len();
                let mut sels = sels.clone();
                sels.map(|s| Selection::new(s.anchor.min(len), s.head.min(len)));
                v.sels = sels;
                v.top = *top;
                v.left = *left;
            }
            None => {
                v.sels = Default::default();
                v.top = 0;
                v.left = 0.0;
            }
        }
    }

    pub fn title(&self) -> String {
        match self.focused_view() {
            Some(v) => self.ed.buffer_of(v).name.clone(),
            None => "kawoosh".into(),
        }
    }

    // ------------------------------------------------------------ events

    fn on_key(&mut self, k: KeyPress, core: &mut Core) {
        let press = k.clone();
        let stroke = KeyStroke {
            code: k.code.name(),
            ctrl: k.mods.ctrl,
            alt: k.mods.alt,
            shift: k.mods.shift,
            sup: k.mods.super_key,
            text: k.text,
        };
        // The root which-key (`:keys`) stays until a key is pressed.
        self.terms.copy_hint = None;
        let card = self.keys_help.take();
        if (card.is_some() || self.help_legend.is_some())
            && stroke.notation() == "<Esc>"
            && self.key_hints()
            && self.confirm.is_none()
            && self.notes.focus.is_none()
            && self.ed.prompt_view().is_none()
            && self.term_of(self.layout.focused()).is_none()
        {
            if let Some(pane) = self.help_legend
                && pane == self.layout.focused()
                && self.focused_mode() == Mode::Pane
                && self.legend_full(pane)
                && self.ed.pending.is_empty()
                && self.ed.count.is_none()
                && self.ed.pending_op.is_none()
                && self.ed.pending_register.is_none()
                && !self.ed.awaiting_char()
            {
                self.flip_legend(pane);
                return;
            }
            if card.is_some_and(|h| {
                h.contextual && h.pane == self.layout.focused() && h.mode == self.focused_mode()
            }) {
                return;
            }
        }
        // F12 is the shell's everywhere, kui's devtools — but a raw
        // terminal's program's (terminal-keys.md Decision 2).
        let raw_term = self
            .term_of(self.layout.focused())
            .is_some_and(|t| self.term_raw(t));
        if stroke.code == "f12" && !raw_term {
            self.devtools = !self.devtools;
            return;
        }
        // A confirm has every key until it is answered; the keyboard on
        // a toast takes them until it leaves.
        if self.confirm_key(&stroke) {
            self.drain_effects();
            self.drain_lua();
            return;
        }
        if self.toast_key(&stroke) || self.sequence_key(&stroke) {
            return;
        }
        // The pane the key is typed in, which its view follows.
        let typed_in = self.layout.focused();
        // <Esc> clears the command line's message, whatever else it does.
        if stroke.code == "escape" {
            self.ed.message.clear();
        }
        // A ctrl-shift or alt-shift chord, or one on ⌘, is the pane
        // cluster's from a terminal pane too (docs/design/keys.md):
        // `<C-S-l>` moves right from one, whose pty could not tell it
        // from `<C-l>` anyway, `<A-S-l>` widens it, and `<D-3>` goes to
        // the third column — a pty has no use for ⌘ at all, which is
        // what makes the digits reachable there. An editor pane has
        // them in its own maps, and every other pane reaches them
        // through pane mode (`listing.rs`). So is `<C-Tab>`, which a pty
        // reads as a plain `<Tab>` — the next tab, as `<C-S-Tab>` is the
        // previous.
        // The terminal's escape and the keys after it are the
        // terminal's to read (`term_key`), a chord among them too; an
        // escape left open by a pane that lost the keys is let go.
        let on_term = self.term_of(self.layout.focused()).is_some();
        if !on_term {
            self.terms.escape = None;
        }
        let escaping = on_term
            && (self.terms.escape.is_some()
                || self.term_escape_key().as_deref() == Some(stroke.notation().as_str()));
        // Raw keeps the escape and ⌘. Plain Esc with a selection is
        // handled in term_key (terminal-keys.md Decision 2).
        let raw = on_term
            && self
                .term_of(self.layout.focused())
                .is_some_and(|t| self.term_raw(t));
        let ctrl_tab = stroke.ctrl && stroke.code == "tab" && !raw;
        // The pane's text size off a Mac, where its keys are Ctrl's and
        // not ⌘'s: what a terminal app's own zoom is on Windows too
        // (pane-settings.md Decision 5), so `<C-0>` resets a terminal
        // pane's as ⌘0 does on a Mac.
        let ctrl_font = !cfg!(target_os = "macos")
            && !raw
            && matches!(
                stroke.notation().as_str(),
                "<C-0>" | "<C-=>" | "<C-->" | "<C-+>" | "<C-_>"
            );
        let chord = (((stroke.ctrl || stroke.alt) && stroke.shift && !raw)
            || stroke.sup
            || ctrl_tab
            || ctrl_font)
            && self.ed.prompt_view().is_none()
            && on_term
            && !escaping
            && self.pane_chord(&stroke);
        // The prompt takes the keys while it is open, from any pane —
        // the engine sends a key on any view to its field — so one
        // opened from a terminal or Lua pane (`<C-w>:`) works too.
        if chord {
        } else if let Some(f) = self
            .header_field()
            .filter(|_| self.ed.prompt_view().is_none())
        {
            // A header's field (`headers.rs`): the editor's own line, as
            // a Lua pane's field is, until `<Esc>` hands the keys down.
            self.ed.key(f, stroke.clone());
            self.cmdline_refresh();
        } else if let Some(f) = self
            .canvas_label_field()
            .filter(|_| self.ed.prompt_view().is_none())
        {
            // A diagram's label typed where it is drawn (`canvas.rs`):
            // the editor's own lines, until `<Esc>` in normal mode or
            // `<C-CR>` writes them.
            self.ed.key(f, stroke.clone());
            self.cmdline_refresh();
        } else if let Some(v) = self.focused_view().or_else(|| self.ed.prompt_view()) {
            // The completion's keys are local to it while it is on show
            // (completion.md Decision 3): said before the key is looked up.
            self.sync_completion_fact();
            // A diagram's canvas takes its keys in pane mode, so a vim
            // letter never edits the text it draws (diagrams.md
            // Decision 4).
            if self.ed.prompt_view().is_none() && self.canvas_mode(v) {
                self.sync_facts();
            }
            if self.ed.prompt_view().is_none()
                && self.ed.mode(v) == Mode::Pane
                && self.pane_help(v, &stroke)
            {
                return;
            }
            // Whether the key was typed into the text (the one that
            // enters insert mode is not), for the completion's trigger.
            let was_insert = self.pane_mode() == Mode::Insert;
            self.ed.key(v, stroke.clone());
            self.completion_after_key(&stroke, was_insert);
            self.signature_after_key(
                stroke
                    .text
                    .as_deref()
                    .filter(|_| !stroke.ctrl && !stroke.alt),
                was_insert,
            );
            self.cmdline_refresh();
        } else if let Some(t) = self.term_of(self.layout.focused()) {
            self.term_key(t, stroke, &press, core);
        } else if let Some(name) = self.lua_name_of(self.layout.focused()) {
            // The view's field, or its handler, first; a key neither
            // took is pane mode's.
            if !self.lua_pane_key(&name, stroke.clone()) {
                self.pane_key(stroke);
            }
        } else if self.layout.focused_content() == Some(Content::Memory)
            && let Some(f) = self.memory_pane.filter_focused()
        {
            // The filter's field: the editor's own line, until `<CR>`
            // or `<Esc>` twice hand the keys back to the pane.
            self.ed.key(f, stroke);
        } else if matches!(
            self.layout.focused_content(),
            Some(Content::Undo | Content::Memory)
        ) {
            self.pane_key(stroke);
        }
        self.follow_caret = true;
        self.drain_effects();
        self.drain_lua();
        // A key that took the keyboard to another pane — a pick, which
        // closes the picker, `<C-w>k` — was not typed there: that pane's
        // view stays as it was left until its caret moves or a key is
        // typed in it. (The frame after, it is still drawn at the height
        // the picker left it — the rects are a frame late — and
        // following there scrolled it.)
        if self.layout.focused() != typed_in {
            self.follow_caret = false;
        }
    }

    /// Runs the normal-mode binding of a chord from a terminal pane,
    /// and says whether there was one.
    fn pane_chord(&mut self, stroke: &KeyStroke) -> bool {
        let note = stroke.notation();
        self.ed.sync_settings();
        self.sync_facts();
        let v = self.focused_view().unwrap_or_else(|| self.ed.pane_view());
        match self.ed.lookup_keys(v, Mode::Normal, &[note]) {
            // Gated off here by its own `when` (`!terminal`, as ⌘C in
            // normal mode is): not kawoosh's here, the program's.
            Lookup::Exact(bs) if self.ed.gated_off(v, &bs) => false,
            Lookup::Exact(bs) => {
                self.run_bindings(&bs);
                true
            }
            _ => false,
        }
    }

    /// A file opening on the io thread, as a corner line under `io`:
    /// Progress and completion belong to the same placeholder as the
    /// bytes. A cancelled read removes only its own progress line.
    fn open_progress(&mut self, request: &OpenRequest, at: Option<(usize, usize)>) -> bool {
        let hidden = self
            .private_opens
            .contains(&(request.buffer, request.version));
        if at.is_none() {
            self.private_opens
                .remove(&(request.buffer, request.version));
        }
        let token = format!("{:?}/{}", request.buffer, request.version.get());
        if !self
            .ed
            .buffers
            .get(request.buffer)
            .is_some_and(|b| request.matches(b))
        {
            self.notes
                .progress
                .retain(|p| p.source != "io" || p.token != token);
            return false;
        }
        let path = &request.path;
        let name = if hidden {
            "private link".into()
        } else {
            kawoosh_systems::fs::basename(path).unwrap_or_else(|| path.display().to_string())
        };
        let pct = at.map(|(d, t)| ((d as f64 / t.max(1) as f64) * 100.0) as u32);
        self.notes.progress(
            "io",
            &token,
            Some(format!("Opening {name}")),
            None,
            pct,
            at.is_none(),
            Instant::now(),
        );
        true
    }

    /// `path copy FORM` in a plugin's pane: the file or directory its
    /// view says it shows (`opts.path`, else `opts.here`), in the form
    /// asked, onto the clipboard and into the register as a file's is.
    fn pane_path_copy(&mut self, form: &str) {
        let focused = self.layout.focused();
        let shown = match self.layout.content(focused) {
            Some(Content::Lua(name)) => self
                .scripting
                .rt
                .as_ref()
                .and_then(|rt| rt.view_path(&name, focused))
                .map(|p| (name, p)),
            _ => None,
        };
        let Some((name, path)) = shown else {
            self.ed.message = "no file for %".into();
            return;
        };
        if form == "file" {
            return self.copy_files(vec![path], &name);
        }
        match kawoosh_editor::path_form(&self.ed.cwd, &path, form) {
            Ok(text) => {
                self.ed.message = format!("copied {text}");
                self.ed.copy_text(text, &name);
            }
            Err(why) => self.ed.message = why,
        }
    }

    /// Files onto the system clipboard as the files themselves, as a
    /// file manager's Copy puts them (kui F247) — `path copy file`,
    /// `kawoosh.copy_files` — and their whole paths into the register,
    /// asked from `from`. A path is made whole against the working
    /// directory; one on a host, or not here, is said and nothing is
    /// copied: no file manager could paste it.
    pub(crate) fn copy_files(&mut self, paths: Vec<PathBuf>, from: &str) {
        use kawoosh_systems::fs::{abbreviate_home, domain_of, exists};
        let mut whole = Vec::with_capacity(paths.len());
        for p in paths {
            let p = if p.is_absolute() || domain_of(&p).is_some() {
                p
            } else {
                self.ed.cwd.join(p)
            };
            let shown = abbreviate_home(&p);
            if domain_of(&p).is_some() {
                self.ed.message = format!("{shown}: on another machine, not for the clipboard");
                return;
            }
            if !exists(&p) {
                self.ed.message = format!("{shown}: not there");
                return;
            }
            whole.push(p.to_string_lossy().into_owned());
        }
        self.ed.message = match whole.as_slice() {
            [] => "no file to copy".into(),
            [one] => format!("copied the file {}", abbreviate_home(Path::new(one))),
            many => format!("copied {} files", many.len()),
        };
        if whole.is_empty() {
            return;
        }
        self.ed.remember_copy(whole.join("\n"), from);
        self.clip_files_out = Some(whole);
    }

    /// A write's copies running long, as a corner line under `fs`:
    /// `Copying NAME 120 of 4,812 files · 31.2 MB of 210.4 MB 14%`,
    /// counting first while what there is to copy is not known yet.
    fn copying_progress(&mut self, token: u64, title: String, c: kawoosh_systems::fs::Copying) {
        let d = c.copied;
        let (message, pct) = if d.measured {
            // By bytes; a tree of empty files by its files.
            let pct = d
                .bytes_done
                .saturating_mul(100)
                .checked_div(d.bytes)
                .unwrap_or_else(|| d.files_done.saturating_mul(100) / d.files.max(1));
            let message = format!(
                "{} of {} files · {} of {}",
                d.files_done,
                d.files,
                crate::perf::bytes(d.bytes_done),
                crate::perf::bytes(d.bytes)
            );
            (message, Some(pct.min(100) as u32))
        } else {
            (format!("counting: {} files", d.files), None)
        };
        self.notes.progress(
            "fs",
            &format!("copy {token}"),
            Some(title),
            Some(message),
            pct,
            c.done,
            Instant::now(),
        );
    }

    fn removing_progress(&mut self, token: u64, title: String, r: kawoosh_systems::fs::Removing) {
        self.notes.progress(
            "fs",
            &format!("remove {token}"),
            Some(title),
            Some(format!(
                "{} of {} selected entries · {:.1}s",
                r.entries_done,
                r.entries,
                r.elapsed.as_secs_f64()
            )),
            None,
            r.done,
            Instant::now(),
        );
    }

    /// A search in a buffer too big to count on the frame: the count runs
    /// on a thread over a snapshot (the piece tree is persistent, so the
    /// snapshot is a handle) and lands in the message as `IoMsg::Counted`.
    fn count_matches(&mut self, id: kawoosh_doc::BufferId) {
        let Some(search) = self.ed.search.clone() else {
            return;
        };
        let Some(buf) = self.ed.buffers.get(id) else {
            return;
        };
        let snap = buf.snapshot();
        self.io.run("count", move || {
            let started = Instant::now();
            // Half the cores: the frame keeps drawing beside the count.
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2);
            let count = kawoosh_editor::search::count_on(&snap.text, &search.re, threads.max(1));
            IoMsg::Counted {
                buffer: id,
                version: snap.version,
                pattern: search.pattern,
                ignore_case: search.ignore_case,
                count,
                elapsed: started.elapsed(),
            }
        });
    }

    /// The rest of a search the frame's budget did not reach: the walk
    /// goes on from `at` on a thread — to the end, then round from the
    /// start — over a snapshot, and lands through `Editor::search_landed`
    /// as `IoMsg::Found`, if nothing has moved meanwhile.
    fn search_continue(
        &mut self,
        id: kawoosh_doc::BufferId,
        view: ViewId,
        head: usize,
        at: usize,
        forward: bool,
        wrapped: bool,
    ) {
        let Some(search) = self.ed.search.clone() else {
            return;
        };
        let Some(buf) = self.ed.buffers.get(id) else {
            return;
        };
        let snap = buf.snapshot();
        let view_key = view.to_ffi();
        self.io.run("search", move || {
            let started = Instant::now();
            let hit = kawoosh_editor::search::continue_search(
                &snap.text, &search.re, head, at, forward, wrapped,
            );
            IoMsg::Found {
                buffer: id,
                version: snap.version,
                pattern: search.pattern,
                ignore_case: search.ignore_case,
                view: view_key,
                head,
                hit,
                elapsed: started.elapsed(),
            }
        });
    }

    pub(crate) fn drain_effects(&mut self) {
        for e in self.ed.take_effects() {
            match e {
                Effect::Quit { force } => self.request_quit(force),
                Effect::QuitAll { force } => self.request_quit_all(force),
                Effect::SetClipboard(t) => {
                    self.clip_secret_out = None;
                    self.clip_out = Some(t);
                }
                Effect::SetClipboardSecret(t) => {
                    self.clip_out = None;
                    self.clip_secret_out = Some(t);
                }
                Effect::CopyFiles { paths, from } => self.copy_files(paths, &from),
                Effect::RequestPaste => self.request_paste(),
                Effect::Recalled => self.note_recall(),
                Effect::BuildPattern {
                    view,
                    line,
                    private,
                    concealed,
                } => self.sequence_pattern_submitted(view, &line, private, concealed),
                Effect::CommandReplayBlocked => self.remember_replay_state(None),
                Effect::PromptLine { kind, line } => {
                    if matches!(kind, kawoosh_editor::Prompt::Command) {
                        self.remember_replay_state(Some(&line));
                    }
                    self.remember_prompt_line(kind, &line);
                }
                Effect::Open(p) => self.open(&p),
                Effect::PanePathCopy(form) => self.pane_path_copy(&form),
                Effect::OpenRetried(id) => {
                    if let Some(path) = self.ed.buffers.get(id).and_then(|b| b.path.clone()) {
                        self.recover_file(id, &path);
                    }
                }
                Effect::Wrote(id) => {
                    self.settings_draft_saved(id);
                    self.history_saved(id);
                    self.disk_settled(id);
                    self.lsp_saved(id);
                    // The plugins told (`kawoosh.on_write`): a backend
                    // reads the file's state again.
                    if let Some(rt) = self.scripting.rt.clone()
                        && let Some(path) = self.ed.buffers.get(id).and_then(|b| b.path.clone())
                    {
                        rt.publish(&self.ed, self.focused_view());
                        rt.wrote_hook(id, &path);
                        self.drain_lua();
                    }
                }
                Effect::DiskConflict(id) => self.confirm_disk_write(id),
                Effect::WriteRefused(id) => self.offer_admin_write(id),
                Effect::CountMatches(b) => self.count_matches(b),
                Effect::SearchContinue {
                    buffer,
                    view,
                    head,
                    at,
                    forward,
                    wrapped,
                } => self.search_continue(buffer, view, head, at, forward, wrapped),
                Effect::Write(b) => {
                    if let Some(v) = self.focused_view() {
                        self.write_hooked(b, v);
                    }
                }
                Effect::Shell { name, ctx } => self.shell_run(&name, &ctx),
                Effect::FormatThenWrite {
                    writes,
                    after,
                    format,
                } => self.format_then_write(writes, after, format),
            }
        }
        // A command that switched or made a tab: the cwd is the new
        // tab's before the next command resolves a path against it.
        self.sync_cwd();
    }

    /// The mouse over an editor pane: `line` is the ordinal among the
    /// drawn rows, `byte` into that row's drawn text.
    fn on_drag(&mut self, pane: PaneId, d: Drag) {
        if d.phase == DragPhase::Start {
            self.layout.focus(pane);
            // A press in the text under a header: the keys down to it.
            self.header_blur(pane);
        }
        let Some(view) = self.view_of(pane) else {
            return;
        };
        let (Some(line), Some(byte)) = (d.line, d.byte) else {
            return;
        };
        let clicks = d.clicks.unwrap_or(1);
        let (off, ln) = self.offset_at(pane, view, line as usize, byte);
        let buf = self.ed.buffer_of(view);
        let range = buf.line_range(ln);
        let word = motions::word_at(buf, off);
        let word_head = if word.1 > word.0 {
            buf.prev_char(word.1)
        } else {
            word.0
        };
        match d.phase {
            DragPhase::Start => {
                if self.ed.prompt_view().is_some() {
                    self.ed.cancel_prompt();
                }
                self.ed.cancel_pending_input(view);
                if self.ed.mode(view) != Mode::Insert {
                    self.ed.restart_change(view);
                }
                // A double click is a gesture a map can take, vim's
                // `<2-LeftMouse>`, with the caret where it landed — a
                // listing enters the line; unbound, it selects the word.
                // With ⌘ (ctrl) held, a click is `gx` where it lands: the
                // link there followed (`links.rs`), nothing selected.
                if self.mods.ctrl || self.mods.super_key {
                    self.ed.views[view].sels =
                        kawoosh_editor::Selections::single(Selection::point(off));
                    self.drag_anchor = None;
                    self.open_link();
                    self.drain_effects();
                    return;
                }
                // A click on a multibuffer's `⋯` shows what it hides.
                if clicks == 1 && self.multi_click(view, off) {
                    self.drag_anchor = None;
                    return;
                }
                if clicks == 2 {
                    self.ed.views[view].sels =
                        kawoosh_editor::Selections::single(Selection::point(off));
                    if self.ed.mouse(view, "<2-LeftMouse>") {
                        self.drag_anchor = None;
                        self.drain_effects();
                        self.drain_lua();
                        return;
                    }
                }
                let sel = match clicks {
                    1 => Selection::point(off),
                    2 => Selection::new(word.0, word_head),
                    _ => Selection::new(range.start, range.end),
                };
                if clicks == 2 && word.0 < word.1 && self.ed.mode(view) == Mode::Insert {
                    self.ed.finish_pointer_insert(view);
                }
                self.drag_anchor = Some(sel.anchor);
                let v = &mut self.ed.views[view];
                v.sels = kawoosh_editor::Selections::single(sel);
                v.goal_col = None;
                if clicks == 2 && word.0 < word.1 {
                    v.visual_linewise = false;
                    self.ed.set_mode(view, Mode::Visual);
                } else if !sel.is_empty() && self.ed.mode(view) == Mode::Normal {
                    self.ed.set_mode(view, Mode::Visual);
                }
            }
            DragPhase::Move => {
                if let Some(anchor) = self.drag_anchor
                    && anchor != off
                {
                    let v = &mut self.ed.views[view];
                    v.sels = kawoosh_editor::Selections::single(Selection::new(anchor, off));
                    if self.ed.mode(view) == Mode::Normal {
                        self.ed.set_mode(view, Mode::Visual);
                    }
                }
            }
            DragPhase::End => self.drag_anchor = None,
        }
        self.follow_caret = true;
    }

    /// Where a press in an editor pane's rows lands in its buffer: kui's
    /// `line` (the drawn row's ordinal) and `byte` (into the row's drawn
    /// text) mapped back through the row as the frame drew it — a long
    /// line's slice, a rendered row's fold. The byte offset and its line.
    /// A drag's and the secondary button's press alike (`menus.rs`).
    pub(crate) fn offset_at(
        &self,
        pane: PaneId,
        view: ViewId,
        line: usize,
        byte: usize,
    ) -> (usize, usize) {
        let tabstop = self.ed.tabstop_in(self.ed.views[view].buffer);
        let cell_w = self.face_of(pane).cell.0;
        let top = self
            .drawn_top
            .get(&view)
            .copied()
            .unwrap_or(self.ed.views[view].top);
        let marked = self.marks.any(self.ed.views[view].buffer);
        let buf = self.ed.buffer_of(view);
        let ln = (top + line).min(buf.line_count() - 1);
        let range = buf.line_range(ln);
        // A long line was drawn from its window's slice, and `byte`
        // counts from the slice's start: the same slice maps it back.
        let width = self
            .layout
            .rects
            .get(&pane)
            .map(|r| {
                let gutter = rows::gutter_w(
                    cell_w,
                    buf.line_count(),
                    marked,
                    self.ed.blame_width(self.ed.views[view].buffer),
                );
                (r.w - gutter - 2.0).max(0.0)
            })
            .unwrap_or(0.0);
        let window = rows::Window {
            left: self.ed.views[view].left,
            width,
            cell_w,
        };
        // A rendered row maps back through the fold it was drawn with:
        // the row as the last frame drew it (`wrap_rows`), since the
        // carets have moved on since — a drag's press put one on the
        // line, and a render around it now would fold the marker the
        // frame showed and map the byte two cells off (2026-10-08) —
        // and only for a row the frame did not draw (a table's), the
        // fold around the carets as they are.
        let drawn = if let Some((_, _, drawn)) = self
            .wrap_rows
            .get(&view)
            .and_then(|rows| rows.iter().find(|(l, ..)| *l == ln))
            .filter(|_| self.markdown_rendered(self.ed.views[view].buffer))
        {
            drawn.clone()
        } else if self.markdown_rendered(self.ed.views[view].buffer) {
            let style = self.markdown_style(self.dark);
            crate::markdown::Carets::of(
                &self.ed,
                view,
                self.md_shown.get(&view),
                self.pane_value(pane, "markdown.reveal")
                    .as_ref()
                    .and_then(|v| v.as_str()),
            )
            .line(
                buf,
                ln,
                &style,
                tabstop,
                &mut crate::markdown::Tables::default(),
            )
            .0
            .drawn
        } else {
            Drawn::for_line(buf, range.clone(), tabstop, Some(window), 0, None).0
        };
        let off = (range.start + drawn.to_src(byte)).min(range.end);
        (off, ln)
    }

    /// How far view `view`'s lines could scroll sideways last frame.
    pub fn left_max_of(&self, view: ViewId) -> f32 {
        self.left_max.get(&view).copied().unwrap_or(0.0)
    }

    fn on_scroll(&mut self, pane: PaneId, s: Scroll) {
        if let Some(zoom) = s.zoom {
            return self.on_pinch(pane, s.pos, zoom);
        }
        if self.on_canvas_scroll(pane, &s) {
            return;
        }
        if let Some(t) = self.term_of(pane) {
            // A grid: kui already turned the wheel into whole lines. A
            // program reporting the mouse gets wheel buttons; a full-screen
            // one without it gets arrows; a shell scrolls its history.
            let lines = s.lines.unwrap_or(0) as i32;
            // A scroll carries no cell: the pointer against the pane's
            // rect, past its border, title and padding.
            let (row, col) = match self.layout.rects.get(&pane) {
                Some(r) => {
                    let (cw, ch) = self.face_of(pane).grid;
                    (
                        ((s.pos.y - r.y - self.chrome.pane_title_h - 1.0 - 4.0) / ch).max(0.0)
                            as usize,
                        ((s.pos.x - r.x - 1.0 - 4.0) / cw).max(0.0) as usize,
                    )
                }
                None => (0, 0),
            };
            if let Some(term) = self.terms.map.get_mut(&t) {
                if term.wants_mouse() && !self.mods.shift {
                    let mods = (self.mods.shift, self.mods.alt, self.mods.ctrl);
                    let button = if lines > 0 { 65 } else { 64 };
                    for _ in 0..lines.unsigned_abs() {
                        term.mouse(button, kawoosh_term::MouseAction::Press, col, row, mods);
                    }
                } else if term.is_alt_screen() {
                    term.wheel_as_arrows(lines);
                } else {
                    term.scroll(-lines);
                }
            }
            return;
        }
        let Some(view) = self.view_of(pane) else {
            return;
        };
        let dx = s.delta.x;
        if dx != 0.0 {
            // Sideways: px, clamped to the content when the frame draws.
            let max = self.left_max.get(&view).copied().unwrap_or(f32::MAX);
            let v = &mut self.ed.views[view];
            v.left = (v.left - dx).clamp(0.0, max.max(0.0));
            if pane == self.layout.focused() {
                self.follow_caret = false;
            }
        }
        let carry = self
            .scroll_carry
            .filter(|(v, _)| *v == view)
            .map_or(0.0, |(_, carry)| carry);
        let total = carry - s.delta.y / self.face_of(pane).face.line_height;
        let whole = total.trunc();
        self.scroll_carry = Some((view, total - whole));
        if whole == 0.0 {
            return;
        }
        let max_top = self.ed.buffer_of(view).line_count().saturating_sub(1);
        let v = &mut self.ed.views[view];
        v.top = (v.top as i64 + whole as i64).clamp(0, max_top as i64) as usize;
        if pane == self.layout.focused() {
            self.follow_caret = false;
        }
    }

    /// A drag over a terminal that asked for the mouse: press, motion
    /// while held, release — as the program's mouse reports.
    fn on_term_drag(&mut self, pane: PaneId, d: Drag) {
        let Some(t) = self.term_of(pane) else {
            return;
        };
        let Some((row, col)) = d.cell else {
            return;
        };
        let Some(term) = self.terms.map.get_mut(&t) else {
            return;
        };
        let mods = (false, self.mods.alt, self.mods.ctrl);
        let action = match d.phase {
            DragPhase::Start => {
                self.layout.focus(pane);
                kawoosh_term::MouseAction::Press
            }
            DragPhase::Move if term.wants_drag() => kawoosh_term::MouseAction::Motion,
            DragPhase::End => kawoosh_term::MouseAction::Release,
            _ => return,
        };
        term.mouse(0, action, col as usize, row as usize, mods);
    }

    /// A button other than the primary one on a terminal's grid (kui's
    /// `on_button`, roadmap step 55). A program that asked for mouse
    /// reports gets it — press, motion while held when it asked for
    /// drags, release — in xterm's numbering (middle 1, secondary 2, back
    /// and forward 128 and 129); shift keeps it the terminal's. Otherwise
    /// the middle button pastes the clipboard there, as ⌘V does.
    fn on_term_button(&mut self, pane: PaneId, b: kui_native::ButtonEvent) {
        use kui_native::{ButtonPhase, MouseButton};
        let Some(t) = self.term_of(pane) else {
            return;
        };
        let Some(term) = self.terms.map.get_mut(&t) else {
            return;
        };
        if term.wants_mouse() && !self.mods.shift {
            let Some((row, col)) = b.cell else {
                return;
            };
            let code = match b.button {
                MouseButton::Middle => 1,
                MouseButton::Secondary => 2,
                MouseButton::Other(n @ 0..=3) => 128 + n,
                _ => return,
            };
            let action = match b.phase {
                ButtonPhase::Press => kawoosh_term::MouseAction::Press,
                ButtonPhase::Move if term.wants_drag() => kawoosh_term::MouseAction::Motion,
                ButtonPhase::Release => kawoosh_term::MouseAction::Release,
                ButtonPhase::Move => return,
            };
            let mods = (false, self.mods.alt, self.mods.ctrl);
            term.mouse(code, action, col as usize, row as usize, mods);
            return;
        }
        if b.button == MouseButton::Middle && b.phase == ButtonPhase::Press {
            self.layout.focus(pane);
            self.request_paste();
        }
    }

    /// The scrollbar on a terminal scrolled away, dragged: the pointer's
    /// height down the pane is where the view is in its history, the
    /// top the oldest line, the bottom the prompt.
    fn on_term_bar_drag(&mut self, pane: PaneId, d: Drag) {
        let (Some(t), Some(r)) = (self.term_of(pane), self.layout.rects.get(&pane).copied()) else {
            return;
        };
        let top = r.y + self.chrome.pane_title_h + 1.0;
        let h = (r.h - self.chrome.pane_title_h - 2.0).max(1.0);
        let at = ((d.pos.y - top) / h).clamp(0.0, 1.0);
        if let Some(term) = self.terms.map.get_mut(&t) {
            let history = term.history_size() as f32;
            let want = ((1.0 - at) * history).round() as i32;
            term.scroll(want - term.display_offset() as i32);
        }
    }

    /// A title bar drag: the pane follows the pointer, and where it is
    /// let go — over the middle of another pane, or one of its edges —
    /// is where it lands (`Layout::drop_at`). Let go elsewhere, nothing
    /// moves.
    fn on_pane_drag(&mut self, pane: PaneId, d: Drag) {
        match d.phase {
            DragPhase::Start => self.layout.focus(pane),
            DragPhase::Move => self.pane_drag = Some((pane, d.pos.x, d.pos.y)),
            DragPhase::End => {
                if self.pane_drag.take().is_some()
                    && let Some((target, drop)) = self.layout.drop_at(d.pos.x, d.pos.y)
                {
                    self.layout.move_pane(pane, target, drop);
                }
            }
        }
    }

    /// A tab dragged along the tab strip: the press goes to it, as a
    /// click does, and while held it is at the place the pointer is over,
    /// the others shifting to make room as `]T` `[T` shift them. Where
    /// it is let go is where it already is. Only the pointer's `x`
    /// counts: a hand that strays off the strip keeps the tab.
    fn on_tab_drag(&mut self, d: Drag, index: usize, core: &Core) {
        match d.phase {
            DragPhase::Start => {
                self.layout.tab = index.min(self.layout.tabs.len() - 1);
                self.layout.dock_focused = false;
                self.tab_drag = Some((self.layout.tab, false));
            }
            DragPhase::Move => {
                let Some((at, _)) = self.tab_drag else {
                    return;
                };
                // The keys took the keyboard to another tab, or its tab
                // closed under it: the hold is over.
                if at != self.layout.tab {
                    self.tab_drag = None;
                    return;
                }
                let to = self.tab_place_at(core, d.pos.x).unwrap_or(at);
                self.tab_drag = Some((self.layout.move_tab_to(to), true));
            }
            DragPhase::End => self.tab_drag = None,
        }
    }

    /// The place in the tab strip under the pointer at `x`, past either
    /// end of the tabs the nearest: the row's content (kui's geometry of
    /// it, as drawn — scrolled, and mid-ease where the offset is easing)
    /// divided evenly (`chrome::tab_pitch`). The places, not the tabs
    /// drawn: one gliding to its place is not there yet.
    fn tab_place_at(&self, core: &Core, x: f32) -> Option<usize> {
        let n = self.layout.tabs.len();
        let g = core.scroll_geometry(self.tabs_key?)?;
        let pitch = crate::chrome::tab_pitch(&g, n);
        if pitch <= 0.0 {
            return None;
        }
        let at = ((x - g.rect.x + g.offset.x) / pitch).floor();
        Some((at.max(0.0) as usize).min(n - 1))
    }

    /// A divider drag: the cursor over the split's own rect is the ratio.
    /// A strip's gap (`gap{i}`) sets the column before it to the width
    /// the pointer makes it, as a fraction of the viewport — a `Ratio`
    /// until a preset key snaps it (scrolling-tab.md Decision 3). The
    /// last column has one too, at its right edge.
    fn on_split_drag(&mut self, d: Drag, path: String, dir: Along, vw: Option<f32>) {
        match d.phase {
            DragPhase::End => self.dragging = None,
            _ if path.starts_with("gap") => {
                let x = d.pos.x;
                // The viewport's width, which the last column's handle,
                // inside its column, has no parent to give.
                let vw = vw.unwrap_or(d.parent.w).max(1.0);
                let gap = self.strip_gap();
                if let Ok(i) = path[3..].parse::<usize>()
                    && let Some(s) = self.layout.tab().strip()
                    && let Some(c) = s.columns.get(i)
                {
                    let mut ps = Vec::new();
                    c.node.panes(&mut ps);
                    // The column's left edge is its top pane's, where it
                    // was drawn last frame.
                    if let Some(r) = ps.first().and_then(|p| self.layout.rects.get(p)) {
                        // The last column's width holds its handle.
                        let own = if i + 1 == s.columns.len() { gap } else { 0.0 };
                        let w = (x - gap / 2.0 + own - r.x) / vw;
                        let s = self.layout.tab_mut().strip_mut().unwrap();
                        s.columns[i].width = crate::layout::Width::Ratio(w.clamp(0.1, 1.0));
                    }
                }
                self.dragging = Some(path);
            }
            _ => {
                let horizontal = dir == Along::H;
                let r = d.ratio();
                let ratio = if horizontal { r.x } else { r.y }.clamp(0.1, 0.9);
                if path == "dock" {
                    self.layout.dock_ratio = 1.0 - ratio;
                } else if let Some(rest) = path.strip_prefix("d:") {
                    if let Some(r) = self.layout.dock.as_mut().and_then(|d| d.ratio_mut(rest)) {
                        *r = ratio;
                    }
                } else if let Some(r) = self.layout.tab_mut().ratio_mut(&path) {
                    *r = ratio;
                }
                self.dragging = Some(path);
            }
        }
    }
}

/// The `$EDITOR` a terminal gets, where a build put it: `kawoosh-edit`
/// (`src/bin/edit.rs`) beside `exe` — the binary itself, not a link to
/// it on the PATH. Not where `cargo run` built the one binary; then it
/// is [`editor_link`].
fn shipped_editor(exe: &Path) -> Option<PathBuf> {
    // Without Windows' `\\?\` prefix, which a shell or git reading
    // `$EDITOR` would not take.
    let real = kawoosh_systems::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let beside = real.with_file_name(format!(
        "{}{}",
        crate::EDITOR_SHIM,
        std::env::consts::EXE_SUFFIX
    ));
    beside.is_file().then_some(beside)
}

/// The `$EDITOR` a terminal gets with no [`shipped_editor`]: a symlink
/// to this binary named `kawoosh-edit`, in a directory beside the
/// socket, made for this run and removed at its end — invoked by that
/// name, the binary is `kawoosh edit --wait` (`main.rs`). None where a
/// symlink cannot be made, and the terminals get the two-word form.
///
/// The directory is this user's alone: made 0700, or — left by a run
/// that crashed with this pid — taken only when it is a directory this
/// user owns that no one else can write. Beside a socket in `/tmp` (no
/// `XDG_RUNTIME_DIR`) the name is guessable, and a directory someone
/// else made there could swap the link for a program of theirs that
/// every `git commit` in a terminal would run.
fn editor_link(socket: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let exe = std::env::current_exe().ok()?;
        let dir = socket.with_extension("bin");
        if std::fs::DirBuilder::new().mode(0o700).create(&dir).is_err() {
            let meta = std::fs::symlink_metadata(&dir).ok()?;
            // SAFETY: `getuid` has no preconditions and cannot fail.
            let me = unsafe { libc::getuid() };
            if !meta.is_dir() || meta.uid() != me || meta.mode() & 0o022 != 0 {
                return None;
            }
        }
        let link = dir.join(crate::EDITOR_SHIM);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(exe, &link).ok()?;
        Some(link)
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        None
    }
}

/// A file this big opens on the io thread (`Io::open_file`) rather than
/// in the frame: sixty-four megabytes reads in well under a frame's
/// worth of patience; a gigabyte does not.
pub const ASYNC_OPEN_BYTES: usize = 64 << 20;

impl kui_native::App for Kawoosh {
    fn on_input(&mut self, input: &kui_native::InputEvent) -> bool {
        if let kui_native::InputEvent::MouseDown {
            button: kui_native::MouseButton::Primary,
            clicks,
        } = input
        {
            self.terms.press_clicks = *clicks;
        }
        false
    }

    fn setup(&mut self, waker: kui_native::Waker) {
        // kui's own children — a link's opener, the file manager, the
        // devtools' "open folder" — start under kawoosh's spawn lock, as
        // every child of this process does (`kawoosh_systems::spawn`;
        // kui F222).
        kui_native::set_spawner(kawoosh_systems::spawn::spawn);
        // Each wake rings kui's waker under the name it went under, made
        // once a name: a recording reads `wake: pty` (kui ADR 0058).
        let named = Arc::new(NamedWakers {
            base: waker,
            named: Mutex::new(Vec::new()),
        });
        let at: kawoosh_systems::WakeAt = {
            let named = named.clone();
            Arc::new(move |t, name| named.of(name).wake_at(t))
        };
        let wake: kawoosh_systems::Wake = Arc::new(move |name| named.of(name).wake());
        for w in &self.shared_wakes {
            w.set(wake.clone());
            w.set_at(at.clone());
        }
        self.wake.set(wake);
        self.wake.set_at(at);
        kawoosh_lua::native::set_waker(self.wake.named("native"));
        let path = if self.is_headless() {
            crate::headless::socket_path()
        } else {
            kawoosh_systems::io::socket_path()
        };
        match self.io.listen(&path) {
            Ok(()) => {
                let shipped = std::env::current_exe()
                    .ok()
                    .and_then(|exe| shipped_editor(&exe));
                self.editor_shim = match shipped {
                    Some(p) => Some(p),
                    None => {
                        let link = editor_link(&path);
                        self.editor_link_dir = link
                            .as_ref()
                            .and_then(|l| l.parent())
                            .map(Path::to_path_buf);
                        link
                    }
                };
                self.socket = Some(path);
            }
            Err(e) => log::warn!("command socket: {e}"),
        }
    }

    /// The window going without `:q` — its close button, ⌘Q, the dock's
    /// Quit — is a quit too: the session is saved as `:q` saves it, once
    /// (`:q` saved it already when it got here).
    fn teardown(&mut self) {
        // A native close can bypass :q while a durable save is still on its worker.
        while !self.ed.writing.is_empty() {
            self.drain_io();
            if !self.ed.writing.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        self.stop_release();
        self.compile.stop_all();
        self.lsp_installs.stop_processes();
        self.lua_procs_teardown();
        self.domains_teardown();
        self.help_teardown();
        // The link's directory, made for this run: never the shipped
        // editor's, which is the binary's own.
        if let Some(dir) = self.editor_link_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        // The socket's file, so `kawoosh-edit` from another terminal
        // finds no Kawoosh that has gone (`running.rs`), and the temp
        // directory keeps no file a run.
        if let Some(sock) = self.socket.take() {
            let _ = std::fs::remove_file(sock);
        }
        if !self.session_saved {
            self.save_session();
            self.session_saved = true;
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>) {
        use crate::perf::Laps;
        if ui.env().focused && !self.moments.window_focused {
            self.load_dismissals();
        }
        self.fire_alarms();
        self.terms.grids.clear();
        if self.terms.private_selection.is_some_and(|(id, _)| {
            self.term_of_focused() != Some(id)
                || !self.private_terminal(id)
                || ui.core().cell_selection().is_some()
                || ui.core().selection().is_some()
        }) {
            self.terms.private_selection = None;
        }
        // `view`'s systems as spans on kui's recording, one after another
        // (kui ADR 0058), the drains and Lua's under a span of their own.
        let io = ui.core().span_begin("io");
        let mut laps = Laps::begin(ui.core(), "io drain");
        // Before the requests: one made in this view is answered in a
        // later one, after the frame its keys reach.
        self.answer_headless(ui);
        self.drain_io();
        // Output a budget left behind: parsed on the next frame.
        if !self.terms.flowing.is_empty() {
            ui.request_frame_for("pty backlog");
        }
        laps.to(ui.core(), "processes");
        self.flush_proc_lines();
        self.sync_native(ui);
        laps.to(ui.core(), "settings");
        // Laps of their own, each its owner's: as one `settings` lap a
        // tab switch read 670 ms with nothing to say which part.
        self.sync_settings();
        self.fire_settings();
        laps.to(ui.core(), "cwd");
        self.sync_dirs(false);
        self.sync_cwd();
        laps.to(ui.core(), "editorconfig");
        self.sync_editorconfig();
        laps.to(ui.core(), "formatters");
        self.sync_probes();
        self.sync_format();
        laps.to(ui.core(), "cwd hooks");
        self.fire_cwd();
        laps.to(ui.core(), "watches");
        self.fire_watches();
        self.fire_du();
        laps.to(ui.core(), "histories");
        self.sync_histories(false);
        laps.to(ui.core(), "disk");
        self.moments.window_focused = ui.env().focused;
        self.sync_disk(false);
        laps.to(ui.core(), "update");
        self.sync_update();
        laps.to(ui.core(), "marks, jumps");
        self.sync_marks();
        self.sync_jumps();
        self.layout.note_focus();
        laps.to(ui.core(), "moments");
        self.sync_moments(false);
        laps.to(ui.core(), "multibuffers");
        // A file's edit from the io thread (it landed, a reload, a
        // server's) in the multibuffers showing it.
        self.sync_multis();
        laps.end(ui.core());
        ui.core().span_end(io);
        let mut laps = Laps::begin(ui.core(), "syntax");
        self.sync_syntax();
        laps.to(ui.core(), "lsp");
        self.sync_lsp();
        self.sync_extension_installs();
        // All installers have drained, including the shared package worker.
        self.sync_transfer_logs();
        self.sync_completion();
        self.sync_signature();
        laps.to(ui.core(), "notifications");
        // Filled again by the panes this frame draws.
        self.multis.visible.clear();
        self.sync_flash();
        self.sync_notifications();
        laps.end(ui.core());
        let lua = ui.core().span_begin("lua");
        let mut laps = Laps::begin(ui.core(), "masks");
        self.publish_masks();
        laps.to(ui.core(), "lua changes");
        self.fire_changes();
        laps.to(ui.core(), "lua lists");
        self.sync_lists();
        laps.to(ui.core(), "lua drain");
        self.drain_lua();
        laps.to(ui.core(), "lua multibuffers");
        self.sync_multis();
        laps.to(ui.core(), "lua publish");
        if let Some(rt) = self.scripting.rt.clone() {
            rt.set_workspace(self.moments.workspace());
            self.publish_jumps();
            rt.publish(&self.ed, self.focused_view());
            self.publish_layout();
        }
        laps.to(ui.core(), "lua gens");
        self.read_frame_gens();
        // A plugin met since the frame before is a kui extension of its
        // own from this one (docs/design/plugin-extensions.md).
        laps.to(ui.core(), "plugin extensions");
        self.load_plugin_extensions(ui);
        laps.end(ui.core());
        ui.core().span_end(lua);
        let mut laps = Laps::begin(ui.core(), "look");
        if self.quit {
            if !self.session_saved {
                self.save_session();
                self.session_saved = true;
            }
            ui.window_command(WindowCommand::Close(ui.env().window.id));
        }
        self.sync_settings_door();
        self.sync_look(ui);
        laps.to(ui.core(), "du");
        self.sync_du();
        laps.to(ui.core(), "probes");
        self.probe_fonts(ui);
        self.probe_scroll(ui);
        laps.to(ui.core(), "terminals");
        self.pal = ui.theme().into();
        if let Some(hit) = self.look.hit {
            self.pal.hit = hit;
        }
        self.icons.borrow_mut().fg = self.pal.fg;
        // The views' fields round their selection as the panes do.
        if let Some(rt) = self.scripting.rt.clone() {
            let r = self.selection_radius();
            rt.set_selection_radius((r > 0.0).then_some(r));
        }
        self.dark = ui.theme().is_dark();
        self.sync_term_palettes();
        self.sync_term_graphics(ui);
        self.sync_status_tick();
        self.sync_term_settings();
        self.ring_bells(ui);
        laps.to(ui.core(), "panes' upkeep");
        self.sync_dock();
        self.spawn_pending();
        self.sweep_closed_tabs();
        self.sweep_scratches();
        self.tick_secrets();
        self.register_images(ui);
        laps.to(ui.core(), "devtools");
        let pal = self.pal;
        // Whether the panel was on through the last frame, and so lists
        // the tabs it declared (below).
        let listing = ui.core().devtools();
        if self.devtools_synced.is_some_and(|s| s != self.devtools) {
            ui.core().set_devtools(self.devtools);
        } else {
            // Whether it shows: the close button hides the panel and
            // leaves it on, and turning on a hidden one shows it again
            // (kui F188), so a toggle from here is one press after it.
            let core = ui.core();
            self.devtools =
                core.devtools() && core.devtools_dock() != kui_native::DevtoolsDock::Off;
        }
        self.devtools_synced = Some(self.devtools);
        self.devtools_shows = self.devtools.then(|| ui.core().devtools_current_tab());
        // A tab asked for once the panel lists it: kui takes in the tabs a
        // frame declared only at the end of a frame the panel is on in,
        // and a name it does not list is its own — kui's Perf is `perf`
        // too. The frame that turns the panel on holds the ask for the
        // next.
        if listing && let Some(tab) = self.show_tab.take() {
            ui.core().set_devtools_tab(tab);
        }
        // The syntax tab: declared every frame, drawn while on show, as a
        // layer over the panel's tab body (kui ADR 0032).
        self.syntax_tab(ui);
        laps.to(ui.core(), "window");
        self.sync_undo_view();
        let m = ui.measure_text("M", &rows::mono(self.face, &pal), None);
        self.cell = (m.width.max(1.0), self.face.line_height);
        let scale = ui.core().scale();
        let snap = |v: f32| (v * scale).round().max(1.0) / scale;
        self.grid_cell = (snap(self.cell.0), snap(self.cell.1));
        let layout = &self.layout;
        self.pane_faces.retain(|p, _| layout.content(*p).is_some());
        self.publish_face();
        if let Some(text) = self.clip_out.take() {
            self.clip_last = Some(text.clone());
            ui.set_clipboard(text, None);
        }
        if let Some(text) = self.clip_secret_out.take() {
            ui.set_clipboard_secret(text);
        }
        if let Some(paths) = self.clip_files_out.take() {
            // What reading the clipboard back gives where it gives the
            // paths as text (a headless run's): not news.
            self.clip_last = Some(paths.join("\n"));
            ui.set_clipboard_files(paths);
        }
        self.hand_screenshots(ui);
        self.sync_clipboard(ui.core(), false);
        // Secure keyboard entry while a terminal at a password prompt
        // has the keys, or the confirm asks for a secret (kui F85; per
        // frame, so it goes when this does).
        if self.asking_secret()
            || self
                .term_of(self.layout.focused())
                .and_then(|t| self.terms.map.get(&t))
                .is_some_and(|t| t.password_prompt())
        {
            ui.secure_input(true);
        }
        // Which Option key is Alt for the keymap on a Mac (kui F113; per
        // frame too): one that is makes ⌥u a chord rather than the start
        // of `ü`, which a dead key otherwise swallows.
        let option = self
            .ed
            .settings
            .str("keys.option_as_alt")
            .and_then(kui_native::OptionAsAlt::from_name)
            .unwrap_or(kui_native::OptionAsAlt::Left);
        ui.option_as_alt(option);
        // The input method off where the keys are commands (kui F125;
        // per frame, so a mode change carries it).
        ui.ime_off(self.ime_off());
        if self.awaiting_paste.is_some() {
            ui.request_paste();
        }
        ui.window_title(&format!("{} — kawoosh", self.title()));
        // What the window says of itself, which no node is under (kui ADR
        // 0048): back in front, the machine's fonts, the documents the OS
        // asked it to open, the modifiers held. Each arrives as the
        // message here, matched on `ev.event` (`on_ui_event`).
        ui.window_events(
            kui_native::WindowEvents::default()
                .on_focus(Msg::Window)
                .on_fonts(Msg::Fonts)
                .on_open(Msg::Open)
                .on_modifiers(Msg::Modifiers),
        );
        self.sync_menu_bar(ui);
        let vp = ui.viewport();
        let lh = self.face.line_height;
        // The title bar's height is the platform's; its hairline is one
        // more pixel.
        self.title_h = kui_native::widgets::titlebar_height(ui);
        let c = self.chrome;
        self.body_h = (vp.h - self.title_h - 1.0 - self.tabs_h() - 2.0 * c.strip_h).max(lh);
        if self
            .terms
            .copy_pause
            .is_some_and(|(t, _, _)| self.term_of_focused() != Some(t))
        {
            self.terms.copy_pause = None;
        }
        if self.terms.copy_hint.is_some_and(|v| {
            self.keyed_view() != Some(v)
                || self.ed.mode(v) != Mode::Normal
                || self.ed.buffer_of(v).language.as_ref() != "scrollback"
                || !self.copy_hint_available(v)
        }) {
            self.terms.copy_hint = None;
        }
        self.validate_sequence();
        if self.help_legend.is_some_and(|pane| {
            pane != self.layout.focused() || !self.key_hints() || !self.legend_full(pane)
        }) {
            self.help_legend = None;
        }
        if self.keys_help.is_some_and(|h| {
            h.contextual && (h.pane != self.layout.focused() || h.mode != self.focused_mode())
        }) {
            self.keys_help = None;
        }
        let body_h = self.body_h;
        laps.to(ui.core(), "title bar");
        self.legends.borrow_mut().roll();
        // The wheel with ⌘ or Ctrl held is the font's size, and the
        // window's to hear (kui F122, `scroll_mods`): ahead of every pane,
        // list and strip under the pointer, none of which scrolls for it.
        let window = NodeSpec::column()
            .fill()
            .bg(pal.bg)
            .on_scroll(Msg::Zoom)
            .scroll_mods(KeyMods::NONE.with_ctrl().with_super());
        ui.with(window, |ui| {
            self.title_bar(ui);
            laps.to(ui.core(), "tab strip");
            self.tab_strip(ui);
            laps.to(ui.core(), "panes");
            ui.with(NodeSpec::column().grow_width().height(body_h), |ui| {
                let dock = match &self.layout.dock {
                    Some(d) if self.layout.dock_open => Some(d.layout.clone()),
                    _ => None,
                };
                // Three lines each at the least while there are six:
                // below that (a window a couple of hundred px tall) the
                // floor passed the ceiling and `clamp` panicked.
                let dock_h = if dock.is_some() {
                    let share = body_h * self.layout.dock_ratio;
                    if body_h >= lh * 6.0 {
                        share.clamp(lh * 3.0, body_h - lh * 3.0)
                    } else {
                        share
                    }
                } else {
                    0.0
                };
                ui.with(NodeSpec::column().fill(), |ui| self.render_tab(ui));
                if let Some(d) = dock {
                    laps.to(ui.core(), "dock");
                    kui_native::widgets::splitter(
                        ui,
                        "dockdiv",
                        kui_native::Dir::Column,
                        DIVIDER,
                        Msg::Split {
                            path: "dock".into(),
                            dir: Along::V,
                            vw: None,
                        },
                    );
                    ui.with_keyed(
                        "dock",
                        NodeSpec::column().grow_width().height(dock_h),
                        // `d:` keeps the dock's divider paths apart
                        // from the tab's (`on_split_drag`).
                        |ui| match &d {
                            crate::layout::Kind::Tree(root) => self.render_node(ui, root, "d:"),
                            crate::layout::Kind::Scroll(s) => self.render_dock_strip(ui, s),
                        },
                    );
                }
            });
            laps.to(ui.core(), "status line");
            let hint = self.selection_hint(ui);
            self.status(ui, hint.is_some());
            laps.to(ui.core(), "command line");
            if !self.sequence_bar(ui) {
                self.command_line(ui, hint);
            }
            laps.to(ui.core(), "floats");
            self.toasts(ui);
            self.right_stack(ui);
            self.confirm_float(ui);
            laps.to(ui.core(), "line cells");
        });
        // A pane that began or stopped drawing a legend: its title bar,
        // drawn before its rows, catches up next frame.
        if !self.legends.borrow().settled() {
            ui.request_frame_for("legend hint");
        }
        self.line_cells.sweep();
        laps.end(ui.core());
        self.perf_plugins(ui.core());
        self.perf_gauges(ui.core());
        if self.hud {
            kui_native::widgets::latency_hud(ui);
        }
    }

    /// Every event, lent the window's core (kui ADR 0036): what an
    /// answer does beyond the model — the keyboard moved, the clipboard
    /// looked at — is done here, in the event's turn.
    fn on_event_with(&mut self, ev: UiEvent, core: &mut Core) {
        let asking = self.confirm.is_some();
        let prompt = self.ed.prompt_view().map(|f| (f, self.layout.focused()));
        self.on_ui_event(ev, core);
        // Each event its own step for the jumps' look: two keys in one
        // frame are two moves, `<C-f>` twice no jump.
        self.sync_jumps();
        // And for where the keys go back when a pane closes: the pane
        // the event left them in.
        self.layout.note_focus();
        // The prompt is the pane's it was opened in: an event that took
        // the keyboard elsewhere — a picker opened from its normal
        // mode's `<leader>t`, `<C-w>l` — leaves it, or it kept every
        // key while the other pane's caret blinked.
        if let Some((field, pane)) = prompt
            && self.ed.prompt_view() == Some(field)
            && self.layout.focused() != pane
        {
            self.ed.cancel_prompt();
        }
        // A confirm answered: the keyboard was its, and goes back to the
        // pane.
        if asking
            && self.confirm.is_none()
            && let Some(sink) = self.sink
        {
            core.set_focus(Some(sink));
        }
    }
}

/// kui's waker under each name kawoosh's wakes go under
/// (`WakeHandle::named`), made the first time a name wakes.
struct NamedWakers {
    base: kui_native::Waker,
    named: Mutex<Vec<(&'static str, kui_native::Waker)>>,
}

impl NamedWakers {
    fn of(&self, name: &'static str) -> kui_native::Waker {
        let mut named = self.named.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, w)) = named.iter().find(|(n, _)| *n == name) {
            return w.clone();
        }
        let w = self.base.named(name);
        named.push((name, w.clone()));
        w
    }
}

impl Kawoosh {
    /// The alarms this frame reached spent, and the loop asked for the
    /// next (`WakeHandle::fire_alarms`): before anything reads the time.
    fn fire_alarms(&self) {
        let now = Instant::now();
        self.wake.fire_alarms(now);
        for w in &self.shared_wakes {
            w.fire_alarms(now);
        }
    }

    /// Every event as the pair it is (kui ADR 0047): the message the node
    /// kawoosh drew declared (`msg.rs`) and what happened to it. A message
    /// two handlers share — a terminal's on its keys, clicks, focus and
    /// wheel — is told apart by the event in the same arm, so no arm
    /// catches another's by coming first. A Lua view's events are its
    /// own: its handler ran in the extension, and what it asked for is
    /// applied here.
    fn on_ui_event(&mut self, ev: UiEvent, core: &mut Core) {
        self.sync_facts();
        let (slot, key) = (ev.instance.is_some(), ev.key);
        // Kawoosh's words only on what the host drew: a Lua view's
        // `{kind = "row"}` is the view's. (The engine's legend, drawn in
        // a Lua view, emits to the Lua host that placed it, never here.)
        let (msg, event) = ev.split::<Msg>();
        let msg = msg.filter(|_| !slot);
        // Anything but what the window says of itself is the hands on
        // the keys: the memory's idle guard (`moments.rs`).
        if !matches!(
            event,
            Event::Window(_)
                | Event::Fonts
                | Event::Open(_)
                | Event::Modifiers(_)
                | Event::Capture(_)
        ) {
            self.note_input();
        }
        if self.sequencer.is_some()
            && matches!(event, Event::Click(_) | Event::Drag(_) | Event::Open(_))
            && self.ed.prompt_kind() != Some(kawoosh_editor::Prompt::Build)
            && !matches!(&msg, Some(Msg::Sequence { .. } | Msg::Split { .. }))
            && !matches!(&msg, Some(Msg::Chrome { run }) if run == "select sequence")
        {
            self.sequencer = None;
        }
        match (msg, event) {
            // ---------------------------------------- the window's own
            // Back in front: the files and the clipboard are looked at
            // for what changed while it was away.
            (Some(Msg::Window), Event::Window(w)) => {
                if w.phase == WindowPhase::Focused {
                    self.sync_dirs(true);
                    self.sync_disk(true);
                    self.sync_clipboard(core, true);
                }
            }
            // A font installed on the machine or taken off it while
            // kawoosh runs (kui alpha.32 rescans and says so): the
            // families read again at the frame, as when the user's folder
            // changes, so the fonts pane lists it and a `font.family`
            // naming it resolves.
            (Some(Msg::Fonts), Event::Fonts) => self.look.fonts.borrow_mut().rescan = true,
            // Documents the OS asked the app to open — Finder's Open
            // With, a file dropped on the Dock icon, `open -a Kawoosh
            // FILE` — at launch or since: each opened as `kawoosh edit`
            // opens it, a directory listed, the last one in front.
            (Some(Msg::Open), Event::Open(paths)) => {
                for path in paths {
                    self.open_in_editor(Path::new(&path), None, None);
                }
            }
            (Some(Msg::Modifiers), Event::Modifiers(m)) => self.mods = m,
            // What kui wrote of the window for a `:screenshot` or a
            // `:screencast`, or why it wrote nothing.
            (Some(Msg::Capture { of }), Event::Capture(c)) => self.on_captured(of, c),
            // The wheel with ⌘ or Ctrl held, for the font's size.
            (Some(Msg::Zoom), Event::Scroll(s)) => self.on_zoom(s.pos, s.delta.y),

            // ---------------------------------------- the keyboard
            (msg, Event::Key(phase, k)) => {
                self.key_event(msg.and_then(|m| m.pane()), phase, k, core)
            }
            (_, Event::Text(t)) => self.text_event(t),

            // ---------------------------------------- the panes
            (Some(Msg::Layout { pane }), Event::Layout(l)) => {
                let r = l.rect;
                self.layout.rects.insert(
                    pane,
                    crate::layout::Rect {
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                    },
                );
            }
            (Some(Msg::HeaderLayout { pane }), Event::Layout(l)) => {
                self.header_laid(pane, l.rect.h)
            }
            // A diagram's canvas, between its toolbar and its status.
            (Some(Msg::CanvasLayout { pane }), Event::Layout(l)) => {
                let r = l.rect;
                self.canvas.laid(pane, r.x, r.y, r.w, r.h);
            }
            (Some(Msg::Title { pane } | Msg::LuaPane { pane }), Event::Click(_)) => {
                self.layout.focus(pane)
            }
            // A press in a terminal's grid starts a selection, which no
            // handler hears, and takes kui's keyboard to its sink: the
            // pane follows. Only the pointer's: kui moving it to a sink
            // the view declared is the pane focus already there.
            (Some(Msg::Term { pane } | Msg::LuaPane { pane }), Event::Focus(f))
                if f.phase == FocusPhase::In && f.by == FocusBy::Pointer =>
            {
                self.layout.focus(pane)
            }
            (Some(Msg::PaneDrag { pane }), Event::Drag(d)) => self.on_pane_drag(pane, d),
            (Some(Msg::Split { path, dir, vw }), Event::Drag(d)) => {
                self.on_split_drag(d, path, dir, vw)
            }
            // A pane's close button: that pane, as `:close` closes the
            // focused one, the keys staying where they were.
            (Some(Msg::PaneClose { pane }), Event::Click(_)) => {
                if !self.close_pane_at(pane) {
                    self.ed.message = "cannot close the last pane".into();
                }
            }
            // A legend's `⌥/ keys`: its pane's whole, or compact again.
            (Some(Msg::Legend { pane }), Event::Click(_)) => self.flip_legend(pane),
            // A right-click a pane asked to answer (`menus.rs`), and a
            // row chosen from any of kawoosh's menus, a pane's or the
            // bar's, on the node that declared it.
            (Some(Msg::PaneMenu { pane, title }), Event::ContextMenu(at)) => {
                self.on_context_menu(key, pane, title, at, core)
            }
            (Some(Msg::Menu), Event::Menu(choice)) => {
                self.on_menu(key, Some(&choice.item), core);
                self.drain_lua();
            }

            // ---------------------------------------- an editor
            (Some(Msg::Editor { pane }), Event::Drag(d)) => self.on_drag(pane, d),
            (
                Some(Msg::Editor { pane } | Msg::Term { pane } | Msg::Canvas { pane }),
                Event::Scroll(s),
            ) => self.on_scroll(pane, s),
            (Some(Msg::EditButton { pane }), Event::Button(b)) => {
                self.on_edit_button(pane, b, key, core)
            }
            // A breadcrumb in an editor pane's title bar: its symbol.
            (
                Some(Msg::Crumb {
                    pane,
                    line,
                    character,
                }),
                Event::Click(_),
            ) => self.on_crumb_click(pane, line, character),

            // ---------------------------------------- a terminal
            // A click focuses; with ⌘ held it follows the link under the
            // pointer (`gx` across the boundary).
            (Some(Msg::Term { pane }), Event::Click(c)) => self.on_term_click(pane, key, c, core),
            (Some(Msg::TermSelect { pane }), Event::Drag(d)) => {
                self.select_private_cells(pane, key, d, core)
            }
            (Some(Msg::TermMouse { pane }), Event::Drag(d)) => self.on_term_drag(pane, d),
            (Some(Msg::TermBar { pane }), Event::Drag(d)) => self.on_term_bar_drag(pane, d),
            (Some(Msg::TermButton { pane }), Event::Button(b)) => self.on_term_button(pane, b),
            // The badge on a terminal scrolled away: back to the prompt.
            (Some(Msg::TermBottom { pane }), Event::Click(_)) => {
                if let Some(t) = self.term_of(pane) {
                    self.layout.focus(pane);
                    self.term_scroll(t, crate::terminals::TermScroll::Bottom);
                }
            }
            (Some(Msg::TermCopy { pane }), Event::Click(_)) => {
                if let Some(t) = self.term_of(pane) {
                    self.layout.focus(pane);
                    self.scrollback_to_buffer(t);
                }
            }

            // ---------------------------------------- a diagram
            (Some(Msg::Canvas { pane }), Event::Drag(d)) => self.on_canvas_drag(pane, d),
            (Some(Msg::CanvasButton { pane }), Event::Button(b)) => {
                self.on_canvas_button(pane, b, key, core)
            }
            // A canvas's toolbar button: its command, on its pane.
            (Some(Msg::CanvasTool { pane, run }), Event::Click(_)) => {
                self.layout.focus(pane);
                self.canvas_label_end_all(true);
                self.run_line(&run);
            }

            // ---------------------------------------- the chrome
            // A press on a tab takes kui's focus to the clicked node, and
            // the keys belong back with the pane.
            (Some(Msg::Tab { index }), Event::Click(_)) => {
                self.layout.tab = index.min(self.layout.tabs.len() - 1);
                self.layout.dock_focused = false;
            }
            (Some(Msg::TabDrag { index }), Event::Drag(d)) => self.on_tab_drag(d, index, core),
            // A tab's close button: that tab, as `:tabclose` closes the
            // one it is in.
            (Some(Msg::TabClose { index }), Event::Click(_)) => {
                let (was, n) = (self.layout.tab, self.layout.tabs.len());
                let i = index.min(n - 1);
                self.layout.tab = i;
                self.layout.dock_focused = false;
                self.run_line("tab close");
                // A tab closed from behind: the one the user was on stays
                // on, one place left if the closed was before.
                if self.layout.tabs.len() < n && i != was {
                    self.layout.tab = if i < was { was - 1 } else { was };
                }
            }
            // A title-bar block's command (the servers: `lsp info`).
            (Some(Msg::Chrome { run }), Event::Click(_)) => self.run_line(&run),
            (Some(Msg::RelaunchUpdate), Event::Click(_)) => self.relaunch_update(),
            (Some(Msg::HideOffer { key }), Event::Click(_)) => self.dismiss_download(key),
            (Some(Msg::RestoreOffer { key }), Event::Click(_)) => {
                if let Err(e) = self.restore_suggestion(&key) {
                    self.ed.message = e;
                }
            }
            (Some(Msg::Sequence { key }), Event::Click(_)) => {
                self.sequence_input(&key, false);
            }
            // The title bar's cwd: listed. As one argument: a command
            // line splits a path with a space in it.
            (Some(Msg::Cwd), Event::Click(_)) => {
                let cwd = self.cwd.display().to_string();
                self.shell_command("dir", &[cwd], None);
                self.drain_lua();
            }

            // ---------------------------------------- the floats
            (Some(Msg::Toast { id }), Event::Hover(h)) => self.on_toast_hover(h, id),
            (Some(Msg::Toast { id }), Event::Click(_)) => self.on_toast(id, None),
            (Some(Msg::ToastAction { id, action }), Event::Click(_)) => {
                self.on_toast(id, Some(action))
            }
            (Some(Msg::ConfirmAnswer { action }), Event::Click(_)) => {
                self.confirm_answer(Some(action));
                self.drain_effects();
                self.drain_lua();
            }
            // `<Esc>` or a press outside the confirm: answered with none.
            (Some(Msg::Confirm), Event::Dismiss(_)) => self.confirm_answer(None),

            // ---------------------------------------- the dev tabs
            (Some(Msg::SyntaxAnonymous), Event::Click(_)) => self.inspector.toggle_anonymous(),
            (Some(Msg::SyntaxFold { id }), Event::Click(_)) => self.inspector.toggle_fold(id),
            (Some(Msg::SyntaxSelect { start, end }), Event::Click(_)) => {
                self.on_syntax_select(start, end)
            }
            (Some(Msg::Memory { pane } | Msg::Undo { pane }), Event::Click(_)) => {
                self.layout.focus(pane)
            }
            (Some(Msg::MemoryView { pane, view }), Event::Click(_)) => {
                self.on_memory_view(pane, &view)
            }
            (Some(Msg::MemoryScope { pane, scope }), Event::Click(_)) => {
                self.on_memory_scope(pane, &scope)
            }
            (Some(Msg::MemoryFilter { pane }), Event::Click(_)) => self.on_memory_filter(pane),
            (Some(Msg::MemoryRow { pane, row }), Event::Click(_)) => self.on_memory_row(pane, row),
            (Some(Msg::UndoState { pane, state }), Event::Click(_)) => {
                self.on_undo_state(pane, state)
            }

            // ---------------------------------------- a Lua view's own
            // Its handler ran in the extension; what it asked for is
            // applied now. Not for a hover, a focus, a dismissal or a
            // button, which ask for nothing a frame does not show.
            (None, Event::Hover(_) | Event::Focus(_) | Event::Dismiss(_) | Event::Button(_)) => {}
            _ if slot => self.drain_lua(),
            // The rest is declared to be measured or not moved: a drag
            // on the canvas's toolbar, the rows laid out for kui's own
            // geometry.
            _ => {}
        }
    }

    /// A key on a sink: `pane` is the sink's, where it says one.
    fn key_event(&mut self, pane: Option<PaneId>, phase: KeyPhase, k: KeyPress, core: &mut Core) {
        // A release, and a modifier key alone, are a terminal's alone to
        // hear — its sink asks for them for kitty's keyboard protocol
        // (terminal-keys.md Decision 5); no keymap reads one.
        if phase == KeyPhase::Up || k.code.is_modifier() {
            if let Some(t) = self.term_of(pane.unwrap_or(self.layout.focused())) {
                self.term_key_aside(t, &k, phase == KeyPhase::Up);
            }
            return;
        }
        // A key goes where the program in front says: asked now, and
        // the reads below (`term_raw`, `term_key`) are this one.
        if let Some(t) = self.term_of(self.layout.focused())
            && let Some(term) = self.terms.map.get(&t)
        {
            term.foreground_now();
        }
        // Ctrl+C belongs to the foreground program, including in RAW.
        if k.code.name().eq_ignore_ascii_case("c")
            && let Some(id) = self.term_of_focused()
            && (k.mods.super_key
                || (k.mods.ctrl
                    && k.mods.shift
                    && !k.mods.alt
                    && k.mods.primary_on(core.platform())
                    && !self.term_raw(id)))
            && self.copy_private_selection(id, core)
        {
            return;
        }
        // ⌘C over a terminal with something selected on screen is kui's
        // copy of it, the runner's own half of the chord: the program
        // hears ⌘C (kitty's keyboard protocol) only when nothing is
        // selected — one or the other, never both. Its release goes
        // nowhere either, its press never having been sent
        // (`term_key_aside`).
        if k.mods.super_key
            && k.code.name().eq_ignore_ascii_case("c")
            && self.term_of(self.layout.focused()).is_some()
            && core.copy_selection().is_some_and(|t| !t.is_empty())
        {
            return;
        }
        self.on_key(k, core);
        // A `gj` / `gk` is resolved against the rows kui laid out
        // (`wrap.rs`), which only the event's core can answer.
        self.resolve_row_move(core);
    }

    /// Text typed, composed or pasted into whatever has the keys, or
    /// the clipboard looked at.
    fn text_event(&mut self, t: Text) {
        let mut text = t.text;
        // What a password manager copied is marked so on the pasteboard
        // (kui F84): a secret (docs/design/secrets.md Decision 4).
        let secret = t.concealed || t.transient;
        // A look at the clipboard, not a paste: into the register,
        // unless it is what was put there from here — or a secret, which
        // is not the register's at all until it is pasted.
        if t.pasted && std::mem::take(&mut self.clip_probe) && self.awaiting_paste.is_none() {
            if self.confirm.is_none() && !secret && self.clip_last.as_deref() != Some(text.as_str())
            {
                self.ed.adopt_clipboard(&text);
            }
            if secret {
                text_buffer::wipe_string(&mut text);
            }
            return;
        }
        let pasted = t.pasted;
        if pasted && let Some(pending) = self.awaiting_paste.take() {
            let here = self.paste_target();
            self.awaiting_paste = self.queued_paste.take().filter(|target| *target == here);
            if pending == PasteTarget::Cancelled || pending != here {
                if secret {
                    text_buffer::wipe_string(&mut text);
                }
                return;
            }
            if matches!(
                pending,
                PasteTarget::Terminal(_, _, Some(kawoosh_term::PasteOwner::Unverified(_)))
            ) {
                self.confirm_with(crate::confirm::Confirm {
                    title: "Paste into this terminal?".into(),
                    lines: vec!["Kawoosh cannot identify the foreground program.".into()],
                    actions: vec![
                        ("Paste".into(), String::new()),
                        ("Cancel".into(), String::new()),
                    ],
                    chosen: 1,
                });
                self.terminal_paste = Some(TerminalPaste {
                    target: pending,
                    text,
                });
                return;
            }
        }
        // A paste delivered by the window bypasses the key map.
        if self.confirm.is_some() || self.sequencer.as_ref().is_some_and(|s| s.editing()) {
            if secret {
                text_buffer::wipe_string(&mut text);
            }
            return;
        }
        // Match key dispatch and the target captured by request_paste.
        // A canvas has no caret, but its active label has one of its own.
        if let Some(v) = self.keyed_view() {
            if self.diagram_drawn(v) {
                if secret {
                    text_buffer::wipe_string(&mut text);
                }
                return;
            }
            if pasted {
                self.ed.paste_text_marked(v, &text, secret);
            } else {
                self.ed.text(v, &text);
            }
        } else if let Some(id) = self.term_of(self.layout.focused()) {
            if pasted {
                self.term_paste(id, &text);
            } else {
                self.term_input(id, text.as_bytes());
            }
        }
        self.follow_caret = true;
        self.drain_effects();
    }

    /// A click on a terminal: it takes the keys, and with ⌘ (or Ctrl)
    /// held the link under the pointer opens — unless the program asked
    /// for the mouse, whose reports carried the press (shift bypasses).
    fn on_term_click(
        &mut self,
        pane: PaneId,
        key: kui_native::Key,
        click: kui_native::Click,
        core: &mut Core,
    ) {
        self.layout.focus(pane);
        let (Some(t), Some((row, col))) = (self.term_of(pane), click.cell) else {
            return;
        };
        // ⌘ is kawoosh's on the mouse whatever the program asked
        // (terminal-keys.md Decision 6): its reports have no bit for it.
        let reporting = self
            .terms
            .map
            .get(&t)
            .is_some_and(|term| term.wants_mouse() && !self.mods.shift && !self.mods.super_key);
        // Reporting: the drag events (start = press, end = release)
        // carried it; the click only focused.
        if reporting {
            return;
        }
        if self.mods.ctrl || self.mods.super_key {
            self.open_location_at(t, row as usize, col as usize);
        } else if self.private_terminal(t)
            && let Some(clicks @ 2..) = click.clicks
            && let Some(pos) = core.cursor()
        {
            if clicks == 2 {
                core.select_word_in_cells(key, pos, self.mods.alt);
            } else {
                core.select_line_in_cells(key, pos, self.mods.alt);
            }
            self.terms.take_selection(t, core);
        }
    }
}

/// A buffer's first line — the `#!` a language is detected by — read
/// off its first bytes, not the whole.
pub(crate) fn first_line(b: &Buffer) -> String {
    b.slice(0..b.len().min(256))
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

#[cfg(all(test, unix))]
mod shim_tests {
    use super::{Kawoosh, editor_link, shipped_editor};
    use std::os::unix::fs::PermissionsExt;

    /// `kawoosh-edit` is found beside the binary, through a link to the
    /// binary on the PATH; and a run's end removes the link directory
    /// it made and nothing else — the shipped editor's directory is the
    /// binary's own (an app's `Contents/MacOS`).
    #[test]
    fn the_shipped_editor_is_found_beside_the_binary_and_outlives_the_run() {
        let base = std::env::temp_dir().join(format!("kawoosh-shipped-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let (bin, on_path) = (base.join("MacOS"), base.join("path"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&on_path).unwrap();
        let bin = std::fs::canonicalize(&bin).unwrap();
        std::fs::write(bin.join("kawoosh"), "").unwrap();
        std::fs::write(bin.join("kawoosh-edit"), "").unwrap();
        std::os::unix::fs::symlink(bin.join("kawoosh"), on_path.join("kawoosh")).unwrap();
        let edit = Some(bin.join("kawoosh-edit"));
        assert_eq!(shipped_editor(&bin.join("kawoosh")), edit);
        assert_eq!(
            shipped_editor(&on_path.join("kawoosh")),
            edit,
            "through the link"
        );
        assert_eq!(shipped_editor(&base.join("kawoosh")), None, "none beside");
        let mut app = Kawoosh::new("t", "");
        app.editor_shim = edit;
        kui_native::App::teardown(&mut app);
        assert!(
            bin.join("kawoosh-edit").is_file(),
            "the binary's directory kept"
        );
        let link = editor_link(&base.join("k.sock")).expect("a link");
        app.editor_link_dir = link.parent().map(|d| d.to_path_buf());
        kui_native::App::teardown(&mut app);
        assert!(
            !link.parent().unwrap().exists(),
            "the link's directory removed"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    /// The shim's directory is made 0700, and one that others can write
    /// — made there before this run — is not used.
    #[test]
    fn the_shim_lives_where_only_its_user_writes() {
        let base = std::env::temp_dir().join(format!("kawoosh-shim-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        std::fs::create_dir_all(&base).unwrap();
        let link = editor_link(&base.join("mine.sock")).expect("a shim");
        let dir = link.parent().unwrap();
        assert_eq!(
            std::fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // Made again by the same run (a pid reused after a crash): kept.
        assert!(editor_link(&base.join("mine.sock")).is_some());
        let open = base.join("open.bin");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            editor_link(&base.join("open.sock")),
            None,
            "a directory others can write"
        );
        std::fs::remove_dir_all(&base).ok();
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    #[test]
    fn a_refused_socket_open_cannot_wait_on_the_previous_buffer() {
        let mut app = Kawoosh::new("test", "one\ntwo\n");
        let v = app.focused_view().unwrap();
        let path = std::env::temp_dir().join("reserved.txt");
        app.ed.writing.insert(app.ed.views[v].buffer, path.clone());
        let (reply, rx) = crossbeam_channel::unbounded();
        app.on_request(Incoming {
            request: Request::Open {
                path: path.display().to_string(),
                wait: true,
                line: Some(2),
                domain: None,
            },
            reply,
        });
        assert_eq!(rx.try_recv().unwrap(), "error: save in progress");
        assert!(app.waiters.is_empty());
        assert_eq!(app.ed.views[v].sels.primary().head, 0);
    }

    #[test]
    fn cancelling_one_of_two_reads_leaves_the_other_progress_line() {
        let mut app = Kawoosh::new("test", "");
        let path = PathBuf::from("shared.txt");
        let mut opening = || {
            let buffer = app.ed.add_buffer(Buffer::opening(&path, 10));
            OpenRequest {
                buffer,
                path: path.clone(),
                version: app.ed.buffers[buffer].version(),
            }
        };
        let first = opening();
        let second = opening();
        assert!(app.open_progress(&first, Some((1, 10))));
        assert!(app.open_progress(&second, Some((7, 10))));
        assert_eq!(app.notes.progress.len(), 2);
        app.ed.remove_buffer(first.buffer);
        assert!(!app.open_progress(&first, None));
        assert_eq!(app.notes.progress.len(), 1);
        assert_eq!(app.notes.progress[0].percentage, Some(70));
        assert!(app.open_progress(&second, None));
        assert!(app.notes.progress[0].done);
    }
}
