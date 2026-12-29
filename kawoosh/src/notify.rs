//! Notifications (kui.md Decision 9): a level, and from the level where
//! it shows. An error or a warning is a **toast** — a bordered card at
//! the top-right, under the tab strip, gone after [`TOAST_TTL`] — not
//! while the pointer is over it, and afresh once it leaves — or, when
//! it carries actions, only when one is taken, unless it was given a
//! time of its own: then it is an offer, which goes when its time is up
//! and is put away as a plain toast is ([`Shown::waits`]). An info is a
//! **corner line** — a dim line at the bottom-right above the strips,
//! fidget-style, gone after [`CORNER_TTL`]. A debug goes to the **log**
//! only. Every one lands in the log, which `:messages` opens as the
//! read-only `*messages*` buffer, and so does every message the command
//! line showed. A language server's `$/progress` is a corner line too,
//! live while it runs and lingering [`CORNER_TTL`] once done, under its
//! server's name.
//!
//! An action is a command line, whoever registered the command — the
//! engine's, the shell's, a Lua function `kawoosh.notify` turned into
//! one — so a toast's buttons are data, as a keymap's bindings are.

use std::time::{Duration, Instant, SystemTime};

use kawoosh_editor::{ArgKind, Args, KeyStroke, Spec};
use kawoosh_systems::{Alarm, WakeHandle};
use kui_native::{Align, FloatConfig, Hover, HoverPhase, NodeSpec, Span, TextStyle, Ui};

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::msg::Msg;

/// How long a toast without actions stays.
pub const TOAST_TTL: Duration = Duration::from_secs(8);
/// How long a corner line stays, and a finished progress lingers.
pub const CORNER_TTL: Duration = Duration::from_secs(4);
/// The log keeps this many entries; the oldest go.
pub const LOG_CAP: usize = 1000;
pub const MESSAGES_BUFFER: &str = "*messages*";
/// How long the command line keeps a message before it clears itself
/// (`<Esc>` clears it now). The log keeps it.
pub const ECHO_TTL: Duration = Duration::from_secs(8);
/// A progress bar's width in the corner.
const BAR_W: f32 = 160.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Below the log: a server's stderr, a startup fact — kept only
    /// when `RUST_LOG=trace` asks (`Notifications::keep`).
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        Some(match s {
            "trace" => Level::Trace,
            "debug" => Level::Debug,
            "info" => Level::Info,
            "warn" | "warning" => Level::Warn,
            "error" | "err" => Level::Error,
            _ => return None,
        })
    }

    /// The protocol's `MessageType`: 1 error, 2 warning, 3 info, 4 log
    /// — and 5, the pool's own, for a server's stderr.
    pub fn from_lsp(kind: u64) -> Level {
        match kind {
            1 => Level::Error,
            2 => Level::Warn,
            3 => Level::Info,
            4 => Level::Debug,
            _ => Level::Trace,
        }
    }

    /// Where a notification of this level shows unless told otherwise.
    pub fn show(self) -> Show {
        match self {
            Level::Error | Level::Warn => Show::Toast,
            Level::Info => Show::Corner,
            Level::Debug | Level::Trace => Show::Log,
        }
    }
}

/// Where a notification shows, beyond the log every one lands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    Toast,
    Corner,
    Log,
}

/// How long a notification stays on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ttl {
    /// [`TOAST_TTL`] or [`CORNER_TTL`] by where it shows — or never,
    /// for a toast with actions.
    Default,
    Never,
    After(Duration),
}

/// A button on a toast: its label and the command line it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    retry: Option<Box<crate::installers::Retry>>,
    pub label: String,
    pub command: String,
}

/// What to notify, before the store decides where it goes.
#[derive(Clone, Debug)]
pub struct Note {
    pub level: Level,
    /// Who says so — a server's name, `compile`, a plugin's — shown
    /// before the text and grouping corner lines.
    pub source: Option<String>,
    pub text: String,
    pub actions: Vec<Action>,
    /// `None`: by the level.
    pub show: Option<Show>,
    pub ttl: Ttl,
}

impl Note {
    pub fn new(level: Level, text: impl Into<String>) -> Self {
        Self {
            level,
            source: None,
            text: text.into(),
            actions: Vec::new(),
            show: None,
            ttl: Ttl::Default,
        }
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn action(mut self, label: impl Into<String>, command: impl Into<String>) -> Self {
        self.actions.push(Action {
            retry: None,
            label: label.into(),
            command: command.into(),
        });
        self
    }

    pub(crate) fn with_retry_target(mut self, target: Option<crate::installers::Retry>) -> Self {
        if let Some(action) = self.actions.get_mut(1) {
            action.retry = target.map(Box::new);
        }
        self
    }

    /// Keep the log first for keyboard users. Both actions are optional,
    /// so the error still has the normal timeout.
    pub(crate) fn with_transfer_actions(self, log: &str, retry: Option<String>) -> Self {
        let note = self.action("Open log", log).ttl(Ttl::After(TOAST_TTL));
        match retry {
            Some(command) => note.action("Retry", command),
            None => note,
        }
    }

    pub fn show(mut self, show: Show) -> Self {
        self.show = Some(show);
        self
    }

    pub fn ttl(mut self, ttl: Ttl) -> Self {
        self.ttl = ttl;
        self
    }
}

/// A line of the log.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: u64,
    pub level: Level,
    pub source: Option<String>,
    pub text: String,
    pub at: SystemTime,
    /// How many times in a row this was said: a repeat bumps the count
    /// rather than adding a line.
    pub count: u32,
}

/// A notification in the corner: a toast or a corner line.
#[derive(Clone, Debug)]
pub struct Shown {
    /// Its log entry's.
    pub id: u64,
    pub level: Level,
    pub source: Option<String>,
    pub text: String,
    pub count: u32,
    pub toast: bool,
    pub actions: Vec<Action>,
    /// How long it stays; `None` stays until an action is taken.
    pub ttl: Option<Duration>,
    /// When it goes — `ttl` from when it was said, or from when the
    /// pointer last left it.
    pub until: Option<Instant>,
}

impl Shown {
    /// A question: actions, and no time of its own, so it stays until
    /// one is taken and is not put away unanswered. A toast with
    /// actions and a time is an offer — it goes when its time is up,
    /// and a click or `x` puts it away as a plain toast's does.
    pub fn waits(&self) -> bool {
        !self.actions.is_empty() && self.ttl.is_none()
    }
}

/// A server's work-done token, as last reported.
#[derive(Clone, Debug)]
pub struct Progress {
    pub source: String,
    pub token: String,
    pub title: String,
    pub message: Option<String>,
    pub percentage: Option<u32>,
    pub done: bool,
    /// Set at the end: when the finished line goes.
    pub until: Option<Instant>,
}

pub struct Notifications {
    pub log: Vec<Entry>,
    pub shown: Vec<Shown>,
    pub progress: Vec<Progress>,
    /// Bumped on every change to the log, so a `*messages*` buffer on
    /// show refills once per change, not per frame.
    pub log_version: u64,
    next_id: u64,
    /// The wake for the next expiry: earliest wins, since the first to
    /// go is the one to draw for.
    alarm: Alarm,
    /// The command line's message as last logged, so the frame logs a
    /// message once, when it changes — and when, so it clears after
    /// [`ECHO_TTL`].
    last_echo: String,
    echo_at: Option<Instant>,
    /// The toast the keyboard is on, and which of its actions
    /// (`:toast`, `<C-w>n`). A focused toast does not time out.
    pub focus: Option<Focus>,
    /// The toast the pointer is over. It does not time out either, and
    /// its time starts over when the pointer leaves.
    pub hovered: Option<u64>,
    /// The stderr sink's threshold, when stderr is hooked: every entry
    /// from this level up is written there too — queued here, written
    /// once a frame by [`Notifications::flush_stderr`], never on a
    /// caller's thread.
    pub stderr: Option<Level>,
    stderr_buf: String,
    /// The lowest level the log keeps: debug, or trace when
    /// `RUST_LOG=trace` asks. Below it a notification is nothing.
    pub keep: Level,
}

/// Where the keyboard is among the toasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus {
    pub id: u64,
    pub action: usize,
}

impl Notifications {
    pub fn new(wake: WakeHandle) -> Self {
        Self {
            log: Vec::new(),
            shown: Vec::new(),
            progress: Vec::new(),
            log_version: 0,
            next_id: 0,
            alarm: Alarm::soonest(wake),
            last_echo: String::new(),
            echo_at: None,
            focus: None,
            hovered: None,
            stderr: None,
            stderr_buf: String::new(),
            keep: Level::Debug,
        }
    }

    // ------------------------------------------------------------ focus

    /// The toasts in the order they are drawn, oldest first.
    fn toast_ids(&self) -> Vec<u64> {
        self.shown
            .iter()
            .filter(|s| s.toast)
            .map(|s| s.id)
            .collect()
    }

    /// Puts the keyboard on the newest toast. False when there is none.
    pub fn focus_toast(&mut self) -> bool {
        match self.toast_ids().last() {
            Some(&id) => {
                self.focus = Some(Focus { id, action: 0 });
                true
            }
            None => false,
        }
    }

    pub fn focus_leave(&mut self) {
        self.focus = None;
        self.arm();
    }

    /// The toast `delta` away — down the column for +1 — wrapping.
    pub fn focus_move(&mut self, delta: i32) {
        let ids = self.toast_ids();
        let Some(f) = self.focus else { return };
        let Some(at) = ids.iter().position(|&id| id == f.id) else {
            return;
        };
        let n = ids.len() as i32;
        let next = (at as i32 + delta).rem_euclid(n) as usize;
        self.focus = Some(Focus {
            id: ids[next],
            action: 0,
        });
    }

    /// The action `delta` away on the focused toast, wrapping.
    pub fn focus_action(&mut self, delta: i32) {
        let Some(f) = self.focus else { return };
        let Some(s) = self.shown.iter().find(|s| s.id == f.id) else {
            return;
        };
        let n = s.actions.len() as i32;
        if n == 0 {
            return;
        }
        let action = (f.action as i32 + delta).rem_euclid(n) as usize;
        self.focus = Some(Focus { id: f.id, action });
    }

    /// The focused toast, if any.
    pub fn focused(&self) -> Option<&Shown> {
        let f = self.focus?;
        self.shown.iter().find(|s| s.id == f.id)
    }

    /// Focus onto a toast still up once `id` went — the one after it,
    /// else the last — or off.
    fn refocus_after(&mut self, id: u64, was_at: usize) {
        if self.focus.is_some_and(|f| f.id == id) {
            let ids = self.toast_ids();
            self.focus = ids
                .get(was_at)
                .or(ids.last())
                .map(|&id| Focus { id, action: 0 });
        }
    }

    /// Logs `note` and puts it on show where its level (or its `show`)
    /// says. Returns its id. Said again while on show, or while the
    /// last entry is the same, it counts up instead — `(2x)` — and
    /// stays on show afresh.
    pub fn push(&mut self, note: Note, now: Instant) -> u64 {
        if note.level < self.keep {
            return 0;
        }
        let show = note.show.unwrap_or(note.level.show());
        let same = |level: Level, source: &Option<String>, text: &str| {
            level == note.level && *source == note.source && text == note.text
        };
        let repeat = self
            .shown
            .iter()
            .find(|s| same(s.level, &s.source, &s.text) && s.actions == note.actions)
            .map(|s| s.id)
            .or_else(|| {
                self.log
                    .last()
                    .filter(|e| same(e.level, &e.source, &e.text))
                    // A visible note with different actions (such as Retry
                    // in another directory) must keep its own buttons.
                    .filter(|e| !self.shown.iter().any(|s| s.id == e.id))
                    .map(|e| e.id)
            });
        let (id, count) = match repeat.and_then(|id| self.log.iter_mut().find(|e| e.id == id)) {
            Some(e) => {
                e.count += 1;
                e.at = SystemTime::now();
                (e.id, e.count)
            }
            None => {
                self.next_id += 1;
                let id = self.next_id;
                self.log.push(Entry {
                    id,
                    level: note.level,
                    source: note.source.clone(),
                    text: note.text.clone(),
                    at: SystemTime::now(),
                    count: 1,
                });
                if self.log.len() > LOG_CAP {
                    let excess = self.log.len() - LOG_CAP;
                    self.log.drain(..excess);
                }
                (id, 1)
            }
        };
        self.log_version += 1;
        if let Some(threshold) = self.stderr
            && note.level >= threshold
            && let Some(e) = self.log.iter().rev().find(|e| e.id == id)
        {
            self.stderr_buf.push_str(&entry_line(e));
        }
        if show == Show::Log {
            return id;
        }
        let toast = show == Show::Toast;
        let ttl = match note.ttl {
            Ttl::Never => None,
            Ttl::After(d) => Some(d),
            Ttl::Default if toast && !note.actions.is_empty() => None,
            Ttl::Default => Some(if toast { TOAST_TTL } else { CORNER_TTL }),
        };
        let until = ttl.map(|d| now + d);
        match self.shown.iter_mut().find(|s| s.id == id) {
            Some(s) => {
                s.count = count;
                s.ttl = ttl;
                s.until = until;
                s.actions = note.actions;
            }
            None => self.shown.push(Shown {
                id,
                level: note.level,
                source: note.source,
                text: note.text,
                count,
                toast,
                actions: note.actions,
                ttl,
                until,
            }),
        }
        self.arm();
        id
    }

    /// The command line's message, logged once per change. What the
    /// command line shows is already on show; the log is where it is
    /// kept.
    pub fn echo(&mut self, message: &str, now: Instant) {
        if message == self.last_echo {
            return;
        }
        self.last_echo = message.to_string();
        self.echo_at = (!message.is_empty()).then_some(now);
        if !message.is_empty() {
            self.push(Note::new(Level::Info, message).show(Show::Log), now);
        }
        self.arm();
    }

    /// Whether the command line's message has been up for [`ECHO_TTL`]
    /// and should clear.
    pub fn echo_expired(&self, now: Instant) -> bool {
        self.echo_at.is_some_and(|t| now >= t + ECHO_TTL)
    }

    /// A step of a server's work-done token: begun (with a title),
    /// reported, or ended, after which the line lingers [`CORNER_TTL`].
    #[allow(clippy::too_many_arguments)]
    pub fn progress(
        &mut self,
        source: &str,
        token: &str,
        title: Option<String>,
        message: Option<String>,
        percentage: Option<u32>,
        done: bool,
        now: Instant,
    ) {
        let at = self
            .progress
            .iter()
            .position(|p| p.source == source && p.token == token);
        let p = match at {
            Some(i) => &mut self.progress[i],
            None => {
                // A report or an end for a token never begun: nothing to
                // show it under.
                let Some(title) = title.clone() else { return };
                self.progress.push(Progress {
                    source: source.to_string(),
                    token: token.to_string(),
                    title,
                    message: None,
                    percentage: None,
                    done: false,
                    until: None,
                });
                self.progress.last_mut().unwrap()
            }
        };
        if let Some(t) = title {
            p.title = t;
        }
        if message.is_some() {
            p.message = message;
        }
        if percentage.is_some() {
            p.percentage = percentage;
        }
        if done {
            p.done = true;
            p.until = Some(now + CORNER_TTL);
            let text = format!("{} done", p.title);
            self.push(Note::new(Level::Debug, text).source(source), now);
        }
        self.arm();
    }

    /// The pointer came over toast `id`: it stays while it is there.
    pub fn hover_enter(&mut self, id: u64) {
        if self.shown.iter().any(|s| s.id == id && s.toast) {
            self.hovered = Some(id);
        }
    }

    /// The pointer left toast `id`: its time starts over from `now`.
    pub fn hover_leave(&mut self, id: u64, now: Instant) {
        if self.hovered == Some(id) {
            self.hovered = None;
        }
        if let Some(s) = self.shown.iter_mut().find(|s| s.id == id) {
            s.until = s.ttl.map(|d| now + d);
        }
        self.arm();
    }

    /// Takes a toast down.
    pub fn dismiss(&mut self, id: u64) {
        let was_at = self.toast_ids().iter().position(|&t| t == id);
        self.shown.retain(|s| s.id != id);
        if self.hovered == Some(id) {
            self.hovered = None;
        }
        if let Some(at) = was_at {
            self.refocus_after(id, at);
        }
    }

    /// Takes action `index` of toast `id`: the toast goes and the
    /// command line to run comes back.
    pub fn take_action(&mut self, id: u64, index: usize) -> Option<String> {
        let command = self
            .shown
            .iter()
            .find(|s| s.id == id)?
            .actions
            .get(index)?
            .command
            .clone();
        self.dismiss(id);
        Some(command)
    }

    /// The toasts held under the user — the keyboard on one, the pointer
    /// over one — which do not time out.
    fn held(&self) -> [Option<u64>; 2] {
        [self.focus.map(|f| f.id), self.hovered]
    }

    /// Takes down what has been on show long enough — not the toast the
    /// keyboard is on, nor the one the pointer is over — and arms the
    /// alarm for the next to go.
    pub fn sweep(&mut self, now: Instant) {
        let held = self.held();
        self.shown
            .retain(|s| held.contains(&Some(s.id)) || s.until.is_none_or(|t| t > now));
        self.progress.retain(|p| p.until.is_none_or(|t| t > now));
        self.arm();
    }

    /// What the stderr sink has queued since the last flush.
    pub fn take_stderr(&mut self) -> String {
        std::mem::take(&mut self.stderr_buf)
    }

    fn arm(&self) {
        if let Some(t) = self.next_due() {
            self.alarm.set(t);
        }
    }

    /// When the next thing on show goes.
    pub fn next_due(&self) -> Option<Instant> {
        let held = self.held();
        self.shown
            .iter()
            .filter(|s| !held.contains(&Some(s.id)))
            .filter_map(|s| s.until)
            .chain(self.progress.iter().filter_map(|p| p.until))
            .chain(self.echo_at.map(|t| t + ECHO_TTL))
            .min()
    }

    pub fn clear(&mut self) {
        self.log.clear();
        self.shown.clear();
        self.hovered = None;
        self.log_version += 1;
    }

    /// The log as `*messages*` shows it: one line per entry, the time,
    /// the level, the source and the text, a repeat's count at the end.
    pub fn render_log(&self) -> String {
        self.log.iter().map(entry_line).collect()
    }
}

/// One line of the log, as `*messages*` and stderr show it.
fn entry_line(e: &Entry) -> String {
    let mut out = clock(e.at);
    out.push_str(&format!("  {:<5}  ", e.level.name()));
    if let Some(s) = &e.source {
        out.push_str(s);
        out.push_str(": ");
    }
    out.push_str(&e.text);
    if e.count > 1 {
        out.push_str(&format!("  ({}x)", e.count));
    }
    out.push('\n');
    out
}

/// `HH:MM:SS` in local time.
pub(crate) fn clock(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let local = secs + utc_offset(secs);
    let day = local.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", day / 3600, day % 3600 / 60, day % 60)
}

/// `YYYY-MM-DD HH:MM:SS` in local time.
pub(crate) fn stamp(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let local = secs + utc_offset(secs);
    // The civil date of a day count (Howard Hinnant's `civil_from_days`).
    let z = local.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {}", clock(t))
}

/// Seconds east of UTC at `secs`, from the C library's local time.
#[cfg(unix)]
pub(crate) fn utc_offset(secs: i64) -> i64 {
    let t: libc::time_t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `localtime_r` writes the `tm` it is given and reads a
    // `time_t` it is given; both are ours and outlive the call.
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if ok { tm.tm_gmtoff as i64 } else { 0 }
}

/// Seconds east of UTC at `secs`, by the time zone's rules for that
/// moment — its daylight saving then, not now's.
#[cfg(windows)]
pub(crate) fn utc_offset(secs: i64) -> i64 {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    };
    /// 1970-01-01 in seconds after 1601-01-01, where a FILETIME counts from.
    const EPOCH: i64 = 11_644_473_600;
    let Ok(ticks) = u64::try_from((secs + EPOCH) * 10_000_000) else {
        return 0;
    };
    let utc_file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: plain-data structs, all zeroes a valid value of each.
    let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
    let mut local_file = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: each call reads and writes only the structs it is given,
    // all ours and alive past it; a null zone is the current one's.
    let ok = unsafe {
        FileTimeToSystemTime(&utc_file, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
            && SystemTimeToFileTime(&local, &mut local_file) != 0
    };
    if !ok {
        return 0;
    }
    let local_ticks =
        (u64::from(local_file.dwHighDateTime) << 32) | u64::from(local_file.dwLowDateTime);
    (local_ticks as i64 - ticks as i64) / 10_000_000
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn utc_offset(_secs: i64) -> i64 {
    0
}

impl Kawoosh {
    /// Notifies at `level`.
    pub fn notify(&mut self, level: Level, text: impl Into<String>) -> u64 {
        self.notify_with(Note::new(level, text))
    }

    pub fn notify_with(&mut self, note: Note) -> u64 {
        self.notes.push(note, Instant::now())
    }

    /// Once a frame: the command line's message into the log, what
    /// expired off the corner, the `*messages*` buffer refilled if it is
    /// open and the log moved.
    pub(crate) fn sync_notifications(&mut self) {
        let now = Instant::now();
        // What the `log` macros said since the last frame, ours from
        // debug up, anyone else's from warn (`logger.rs`).
        if let Some(sink) = &self.log_sink {
            for rec in sink.drain() {
                let note = Note::new(rec.level, rec.text()).source(rec.source());
                self.notes.push(note, now);
            }
        }
        let echo = self.ed.message.clone();
        self.notes.echo(&echo, now);
        // The command line's message clears itself; the log has it.
        if self.notes.echo_expired(now) {
            self.ed.message.clear();
            self.notes.echo("", now);
        }
        self.notes.sweep(now);
        let err = self.notes.take_stderr();
        if !err.is_empty() {
            use std::io::Write;
            let mut out = std::io::stderr().lock();
            let _ = out.write_all(err.as_bytes());
            let _ = out.flush();
        }
        if self.messages_shown != self.notes.log_version {
            let id = self
                .ed
                .buffers
                .iter()
                .find(|(_, b)| b.name == MESSAGES_BUFFER)
                .map(|(id, _)| id);
            if let Some(id) = id {
                let text = self.notes.render_log();
                let b = &mut self.ed.buffers[id];
                b.set_text(&text);
                b.mark_saved();
                self.messages_shown = self.notes.log_version;
            }
        }
    }

    /// `:messages`: the log in a read-only pane, live while it is open;
    /// `:messages clear` empties it.
    /// `:messages`: the log in a pane, the keyboard on it.
    pub(crate) fn show_messages(&mut self) {
        let text = self.notes.render_log();
        self.show_in_pane(MESSAGES_BUFFER, &text);
        self.messages_shown = self.notes.log_version;
        // The log is for reading through: the keyboard goes to it, the
        // caret on the newest line.
        let pane = self.layout.visible_panes().into_iter().find(|p| {
            self.view_of(*p)
                .is_some_and(|v| self.ed.buffer_of(v).name == MESSAGES_BUFFER)
        });
        if let Some(p) = pane {
            self.layout.focus(p);
            if let Some(v) = self.view_of(p) {
                let buf = self.ed.buffer_of(v);
                let last = buf.line_start(buf.line_count().saturating_sub(1));
                let last = if last == buf.len() && last > 0 {
                    buf.line_start(buf.line_count().saturating_sub(2))
                } else {
                    last
                };
                self.ed.views[v].sels =
                    kawoosh_editor::Selections::single(kawoosh_editor::Selection::point(last));
            }
        }
    }

    /// A toast clicked: its body (unless it waits for an action) takes
    /// it down; an action runs its command and takes it down.
    pub(crate) fn on_toast(&mut self, id: u64, action: Option<usize>) {
        match action {
            Some(index) => {
                let retry = self
                    .notes
                    .shown
                    .iter()
                    .find(|s| s.id == id)
                    .and_then(|s| s.actions.get(index))
                    .and_then(|a| a.retry.clone());
                if let Some(cmd) = self.notes.take_action(id, index) {
                    if let Some(target) = retry {
                        target.run(self, cmd);
                    } else {
                        self.run_line(&cmd);
                    }
                }
            }
            None => self.notes.dismiss(id),
        }
    }

    /// The pointer over a toast, or one of its buttons, or off it:
    /// while it is over, the toast stays; once it leaves, the toast's
    /// time starts over.
    pub(crate) fn on_toast_hover(&mut self, h: Hover, id: u64) {
        match h.phase {
            HoverPhase::Enter => self.notes.hover_enter(id),
            HoverPhase::Leave => self.notes.hover_leave(id, Instant::now()),
        }
    }

    /// `:toast` / `<C-w>n`: the keyboard onto the newest toast. Then
    /// `j` `k` move between toasts, `h` `l` between actions, `<CR>`
    /// takes the action (or the toast down, when it has none), a digit
    /// takes that action, `x` takes a toast down unless it waits for an
    /// action ([`Shown::waits`]),
    /// `<Esc>` / `q` leave.
    pub(crate) fn toast_focus(&mut self) {
        if !self.notes.focus_toast() {
            self.ed.message = "no toasts".into();
        }
    }

    /// A key while the keyboard is on a toast. True when it was taken.
    pub(crate) fn toast_key(&mut self, stroke: &KeyStroke) -> bool {
        let Some(f) = self.notes.focus else {
            return false;
        };
        let note = stroke.notation();
        let act = |this: &mut Self, index: usize| {
            let actions = this.notes.focused().map_or(0, |s| s.actions.len());
            if actions == 0 {
                this.notes.dismiss(f.id);
            } else {
                this.on_toast(f.id, Some(index));
            }
            if this.notes.focus.is_none() {
                this.notes.focus_leave();
            }
        };
        match note.as_str() {
            "<Esc>" | "q" | "<C-c>" => self.notes.focus_leave(),
            "j" | "<Down>" | "<Tab>" | "<C-n>" => self.notes.focus_move(1),
            "k" | "<Up>" | "<S-Tab>" | "<C-p>" => self.notes.focus_move(-1),
            "l" | "<Right>" => self.notes.focus_action(1),
            "h" | "<Left>" => self.notes.focus_action(-1),
            "<CR>" | "<Space>" => act(self, f.action),
            "x" | "d" | "<BS>" => {
                if self.notes.focused().is_some_and(|s| !s.waits()) {
                    self.notes.dismiss(f.id);
                    if self.notes.focus.is_none() {
                        self.notes.focus_leave();
                    }
                } else {
                    self.ed.message = "this toast wants an action (h l, <CR>)".into();
                }
            }
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && d != "0" => {
                let index = (d.as_bytes()[0] - b'1') as usize;
                if self
                    .notes
                    .focused()
                    .is_some_and(|s| index < s.actions.len())
                {
                    act(self, index);
                }
            }
            _ => {}
        }
        true
    }

    /// Runs a command line as the `:` prompt would, on the focused view
    /// or any.
    pub(crate) fn run_line(&mut self, line: &str) {
        let v = self.command_view();
        self.ed.execute(v, line);
        self.drain_effects();
        self.drain_lua();
    }

    /// The toasts: a float over the body's top-right, under the tab
    /// strip, newest last. Declared every frame, empty when there are
    /// none: kui stacks a float by when it opened, so a layer opened by
    /// a toast that comes while a confirm is up (a server's message,
    /// off the frame) would be over the dialog, inert. Always open, it
    /// is under every confirm, as the rest of the window is.
    pub(crate) fn toasts(&self, ui: &mut Ui<'_>) {
        let pal = self.pal;
        let small = self.chrome.small;
        let max_w = (ui.viewport().w * 0.45).clamp(200.0, 560.0);
        let level_color = |l: Level| match l {
            Level::Error => pal.danger,
            Level::Warn => pal.command,
            Level::Info => pal.accent,
            Level::Debug | Level::Trace => pal.dim,
        };
        ui.with_keyed(
            "toasts",
            NodeSpec::column()
                .float(
                    FloatConfig::viewport()
                        .inside(Align::End, Align::Start)
                        .offset(-12.0, self.title_h + 1.0 + self.tabs_h() + 8.0),
                )
                .max_width(max_w)
                .gap(6.0)
                .cross_align(Align::End)
                // A click on a toast acts and leaves the keyboard with
                // the pane: a button that took it would hold it after
                // the toast went, a key focus on a node no longer
                // drawn, and the pane's keys dead until a click in it.
                // The toasts' own keyboard is `<C-w>n` (`toast_key`).
                .keep_focus(),
            |ui| {
                let focus = self.notes.focus;
                for s in self.notes.shown.iter().filter(|s| s.toast) {
                    let color = level_color(s.level);
                    let focused = focus.is_some_and(|f| f.id == s.id);
                    // A toast is as wide as its line up to the toasts'
                    // width, where the line wraps: the count, the
                    // source and the text are one paragraph
                    // (`rich_text`), so the column's fit is the
                    // paragraph's and the cap folds it — a row of
                    // three texts would be fit at the unwrapped line.
                    let mut spec = NodeSpec::column()
                        .max_width(max_w)
                        .bg(if focused { pal.strip } else { pal.panel })
                        .border(if focused { 2.0 } else { 1.0 }, color)
                        .radius(4.0)
                        .pad_xy(10.0, 6.0)
                        .gap(6.0)
                        .selected(focused);
                    // The pointer over the card holds it — the buttons
                    // carry the tag too, since hover is per node and a
                    // button under the pointer would be the card left.
                    let hover = Msg::Toast { id: s.id };
                    spec = spec.on_hover(hover.clone());
                    if !s.waits() {
                        spec = spec.on_click(Msg::Toast { id: s.id });
                    }
                    ui.with_indexed(s.id, spec, |ui| {
                        let count = format!("({}x) ", s.count);
                        let mut spans: Vec<Span<'_>> = Vec::new();
                        if s.count > 1 {
                            spans.push(Span::new(&count).color(pal.dim));
                        }
                        if let Some(src) = &s.source {
                            spans.push(Span::new(src).color(color));
                            spans.push(Span::new(" "));
                        }
                        spans.push(Span::new(&s.text));
                        ui.rich_text(&spans, TextStyle::new(small).color(pal.fg));
                        if !s.actions.is_empty() {
                            ui.with(NodeSpec::row().gap(6.0).cross_align(Align::Center), |ui| {
                                for (i, a) in s.actions.iter().enumerate() {
                                    let on = focused && focus.is_some_and(|f| f.action == i);
                                    ui.text_in_indexed(
                                        i as u64,
                                        NodeSpec::row()
                                            .pad_xy(9.0, 3.0)
                                            .radius(4.0)
                                            .bg(if on { pal.select } else { pal.strip })
                                            .border(1.0, if on { pal.accent } else { pal.border })
                                            .hover_bg(pal.select)
                                            .cursor(kui_native::CursorShape::Pointer)
                                            .on_hover(hover.clone())
                                            .role(kui_native::Role::Button)
                                            .label(a.label.as_str())
                                            .on_click(Msg::ToastAction {
                                                id: s.id,
                                                action: i,
                                            }),
                                        &a.label,
                                        TextStyle::new(small).color(pal.fg).nowrap(),
                                    );
                                }
                            });
                        }
                    });
                }
            },
        );
    }

    /// Whether the corner has anything to show.
    pub(crate) fn corner_shown(&self) -> bool {
        self.notes.shown.iter().any(|s| !s.toast) || !self.notes.progress.is_empty()
    }

    /// The corner: the corner lines and progress under their sources,
    /// dim, fidget-style — drawn into the bottom-right stack
    /// (`Kawoosh::right_stack`), above the which-key.
    pub(crate) fn corner(&self, ui: &mut Ui<'_>) {
        if !self.corner_shown() {
            return;
        }
        let pal = self.pal;
        let small = self.chrome.small;
        let max_w = (ui.viewport().w * 0.45).clamp(200.0, 560.0);
        // On a panel of its own: it floats over the pane's text, and
        // bare lines over code read as one tangle of the two.
        ui.with_keyed(
            "corner",
            NodeSpec::column()
                .max_width(max_w)
                .gap(6.0)
                .pad_xy(10.0, 6.0)
                .bg(pal.panel)
                .border(1.0, pal.border)
                .radius(6.0)
                .cross_align(Align::End),
            |ui| {
                // By source: a source's lines, then its name — with a
                // tick once every one of its progress tokens is done.
                let mut sources: Vec<Option<&str>> = Vec::new();
                for s in self.notes.shown.iter().filter(|s| !s.toast) {
                    if !sources.contains(&s.source.as_deref()) {
                        sources.push(s.source.as_deref());
                    }
                }
                for p in &self.notes.progress {
                    if !sources.contains(&Some(p.source.as_str())) {
                        sources.push(Some(p.source.as_str()));
                    }
                }
                // One line each, cut with an ellipsis at the corner's
                // width: a path or a server's sentence does not push
                // the column off the pane.
                let dim = TextStyle::new(small).color(pal.dim).max_lines(1).ellipsis();
                // Inside the panel's padding (10 a side).
                let line = || NodeSpec::row().max_width(max_w - 20.0).clip();
                for (gi, source) in sources.iter().enumerate() {
                    ui.with_key(
                        ui.child_key("source").index(gi as u64),
                        NodeSpec::column().gap(1.0).cross_align(Align::End),
                        |ui| {
                            for s in self
                                .notes
                                .shown
                                .iter()
                                .filter(|s| !s.toast && s.source.as_deref() == *source)
                            {
                                let text = if s.count > 1 {
                                    format!("({}x) {}", s.count, s.text)
                                } else {
                                    s.text.clone()
                                };
                                ui.text_in_indexed(s.id, line(), &text, dim);
                            }
                            let mut running = false;
                            for (pi, p) in self
                                .notes
                                .progress
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| Some(p.source.as_str()) == *source)
                            {
                                running |= !p.done;
                                let text = if p.done {
                                    format!("Completed {}", p.title)
                                } else {
                                    let mut t = p.title.clone();
                                    if let Some(m) = &p.message {
                                        t.push(' ');
                                        t.push_str(m);
                                    }
                                    if let Some(pct) = p.percentage {
                                        t.push_str(&format!(" {pct}%"));
                                    }
                                    t
                                };
                                // A running token with a percentage is a
                                // loader: the line, and a bar under it
                                // filled that far.
                                let bar = (!p.done).then_some(p.percentage).flatten();
                                ui.with_key(
                                    ui.child_key("progress").index(pi as u64),
                                    NodeSpec::column().gap(2.0).cross_align(Align::End),
                                    |ui| {
                                        ui.text_in(line(), &text, dim);
                                        if let Some(pct) = bar {
                                            ui.with_keyed(
                                                "bar",
                                                NodeSpec::row()
                                                    .size(BAR_W, 3.0)
                                                    .radius(1.5)
                                                    .bg(pal.border)
                                                    .clip(),
                                                |ui| {
                                                    ui.leaf_keyed(
                                                        "fill",
                                                        NodeSpec::row()
                                                            .width(
                                                                BAR_W * pct.min(100) as f32 / 100.0,
                                                            )
                                                            .grow_height()
                                                            .bg(pal.accent),
                                                    );
                                                },
                                            );
                                        }
                                    },
                                );
                            }
                            if let Some(src) = source {
                                ui.with_keyed("source", NodeSpec::row().gap(6.0), |ui| {
                                    ui.text(src, TextStyle::new(small).color(pal.accent).nowrap());
                                    let has_progress =
                                        self.notes.progress.iter().any(|p| p.source == *src);
                                    if has_progress && running {
                                        ui.text("…", TextStyle::new(small).color(pal.dim).nowrap());
                                    } else if has_progress {
                                        // As tall as the name's line, the
                                        // mark in its middle.
                                        let line_h = ui
                                            .measure_text("Mg", &TextStyle::new(small), None)
                                            .height;
                                        ui.with_keyed(
                                            "done",
                                            NodeSpec::row()
                                                .height(line_h)
                                                .cross_align(kui_native::Align::Center),
                                            |ui| {
                                                let set = self.icons.borrow();
                                                crate::icons::icon(
                                                    ui, &set, "check", small, pal.insert,
                                                )
                                            },
                                        );
                                    }
                                });
                            }
                        },
                    );
                }
            },
        );
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("messages")
                .alias(&["mes"])
                .doc("every notification so far, in a pane"),
            |k, _| k.show_messages(),
        ),
        cmd(Spec::new("messages clear").doc("forget the log"), |k, _| {
            k.notes.clear();
            k.ed.message = "messages cleared".into();
        }),
        // `:notify LEVEL TEXT` (or just the text, at info).
        cmd(
            Spec::new("notify")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("a notification: [LEVEL] TEXT"),
            |k, ctx| {
                let (level, text) = match ctx.args.first().and_then(|a| Level::parse(a)) {
                    Some(l) => (l, ctx.args[1..].join(" ")),
                    None => (Level::Info, ctx.args.join(" ")),
                };
                if text.is_empty() {
                    k.ed.message = "notify what? (:notify [LEVEL] TEXT)".into();
                } else {
                    k.notify(level, text);
                }
            },
        ),
        cmd(
            Spec::new("toast")
                .alias(&["toasts"])
                .doc("the keyboard onto the toasts"),
            |k, _| k.toast_focus(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes() -> Notifications {
        Notifications::new(WakeHandle::new())
    }

    /// A level says where a notification shows: a warning is a toast,
    /// an info a corner line, a debug the log's alone; every one is in
    /// the log.
    #[test]
    fn a_level_says_where_it_shows() {
        let mut n = notes();
        let now = Instant::now();
        n.push(Note::new(Level::Warn, "w"), now);
        n.push(Note::new(Level::Info, "i"), now);
        n.push(Note::new(Level::Debug, "d"), now);
        assert_eq!(n.log.len(), 3);
        let shown: Vec<(&str, bool)> = n.shown.iter().map(|s| (s.text.as_str(), s.toast)).collect();
        assert_eq!(shown, [("w", true), ("i", false)]);
        // Told otherwise: an info as a toast, an error kept to the log.
        n.push(Note::new(Level::Info, "loud").show(Show::Toast), now);
        n.push(Note::new(Level::Error, "quiet").show(Show::Log), now);
        assert!(n.shown.iter().any(|s| s.text == "loud" && s.toast));
        assert!(!n.shown.iter().any(|s| s.text == "quiet"));
        assert_eq!(n.log.len(), 5);
    }

    /// A toast goes after its timeout; one with actions stays until an
    /// action is taken, and the action is its command line.
    #[test]
    fn a_toast_times_out_unless_it_has_actions() {
        let mut n = notes();
        let t0 = Instant::now();
        let plain = n.push(Note::new(Level::Error, "plain"), t0);
        let acted = n.push(
            Note::new(Level::Error, "acted").action("Retry", "compile cargo build"),
            t0,
        );
        let line = n.push(Note::new(Level::Info, "line"), t0);
        n.sweep(t0 + CORNER_TTL + Duration::from_millis(1));
        assert!(
            !n.shown.iter().any(|s| s.id == line),
            "the corner line went"
        );
        assert!(
            n.shown.iter().any(|s| s.id == plain),
            "the toast is still up"
        );
        n.sweep(t0 + TOAST_TTL + Duration::from_millis(1));
        assert!(!n.shown.iter().any(|s| s.id == plain), "the toast went");
        n.sweep(t0 + Duration::from_secs(3600));
        assert!(
            n.shown.iter().any(|s| s.id == acted),
            "the one with actions stays"
        );
        assert_eq!(n.take_action(acted, 1), None, "no such action");
        assert_eq!(
            n.take_action(acted, 0).as_deref(),
            Some("compile cargo build")
        );
        assert!(n.shown.is_empty());
        // A timeout of its own, actions or not.
        let t = n.push(
            Note::new(Level::Warn, "brief")
                .action("ok", "echo ok")
                .ttl(Ttl::After(Duration::from_secs(1))),
            t0,
        );
        n.sweep(t0 + Duration::from_secs(2));
        assert!(!n.shown.iter().any(|s| s.id == t));
    }

    /// The same thing said twice counts up rather than showing twice,
    /// and the count is in the log.
    #[test]
    fn a_repeat_counts_up() {
        let mut n = notes();
        let t0 = Instant::now();
        let a = n.push(
            Note::new(Level::Info, "Completed Loading workspace").source("lua_ls"),
            t0,
        );
        let b = n.push(
            Note::new(Level::Info, "Completed Loading workspace").source("lua_ls"),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(a, b);
        assert_eq!(n.log.len(), 1);
        assert_eq!(n.shown.len(), 1);
        assert_eq!(n.shown[0].count, 2);
        assert_eq!(
            n.shown[0].until,
            Some(t0 + Duration::from_secs(1) + CORNER_TTL),
            "afresh"
        );
        assert!(
            n.render_log()
                .contains("lua_ls: Completed Loading workspace  (2x)")
        );
        // Something else logged in between, while it is still on show:
        // still counted up. Off show and not the last line: a new line.
        n.push(Note::new(Level::Debug, "detail"), t0);
        n.push(
            Note::new(Level::Info, "Completed Loading workspace").source("lua_ls"),
            t0,
        );
        assert_eq!(n.log.len(), 2);
        assert_eq!(n.shown[0].count, 3);
        n.sweep(t0 + Duration::from_secs(3600));
        n.push(
            Note::new(Level::Info, "Completed Loading workspace").source("lua_ls"),
            t0,
        );
        assert_eq!(n.log.len(), 3);
    }

    /// A progress token is one line from its begin to its end, then
    /// lingers and goes; a step for a token never begun is nothing.
    #[test]
    fn progress_is_one_line_per_token() {
        let mut n = notes();
        let t0 = Instant::now();
        n.progress("lua_ls", "1", None, Some("early".into()), None, false, t0);
        assert!(n.progress.is_empty(), "never begun");
        n.progress(
            "lua_ls",
            "1",
            Some("Loading workspace".into()),
            None,
            Some(0),
            false,
            t0,
        );
        n.progress(
            "lua_ls",
            "1",
            None,
            Some("3/12".into()),
            Some(25),
            false,
            t0,
        );
        assert_eq!(n.progress.len(), 1);
        assert_eq!(n.progress[0].message.as_deref(), Some("3/12"));
        assert_eq!(n.progress[0].percentage, Some(25));
        assert!(!n.progress[0].done);
        n.progress("lua_ls", "1", None, None, None, true, t0);
        assert!(n.progress[0].done);
        assert_eq!(n.next_due(), Some(t0 + CORNER_TTL));
        assert_eq!(
            n.log.last().map(|e| e.text.as_str()),
            Some("Loading workspace done")
        );
        n.sweep(t0 + CORNER_TTL + Duration::from_millis(1));
        assert!(n.progress.is_empty());
    }

    /// A trace is nothing unless the log keeps traces.
    #[test]
    fn a_trace_is_kept_only_when_asked() {
        let mut n = notes();
        let t0 = Instant::now();
        assert_eq!(n.push(Note::new(Level::Trace, "chatter"), t0), 0);
        assert!(n.log.is_empty());
        n.keep = Level::Trace;
        n.stderr = Some(Level::Trace);
        assert_ne!(n.push(Note::new(Level::Trace, "chatter"), t0), 0);
        assert_eq!(n.log[0].level, Level::Trace);
        assert!(n.take_stderr().contains("trace  chatter"));
        assert!(n.shown.is_empty(), "the log's alone");
    }

    /// The command line's message is logged once per change, and the
    /// log keeps [`LOG_CAP`] lines.
    #[test]
    fn echoes_are_logged_once_and_the_log_is_capped() {
        let mut n = notes();
        let t0 = Instant::now();
        n.echo("session saved", t0);
        n.echo("session saved", t0);
        n.echo("", t0);
        n.echo("session saved", t0);
        assert_eq!(n.log.len(), 1, "the same message on show is one line");
        assert_eq!(n.log[0].count, 2, "said again after a clear");
        assert!(n.shown.is_empty(), "already on the command line");
        for i in 0..(LOG_CAP + 10) {
            n.push(Note::new(Level::Debug, format!("{i}")), t0);
        }
        assert_eq!(n.log.len(), LOG_CAP);
        assert_eq!(n.log.last().unwrap().text, format!("{}", LOG_CAP + 9));
    }
}
