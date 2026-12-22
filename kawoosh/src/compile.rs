//! Compile mode and locations (mvp.md Decision 5c): a command's output
//! streams into a read-only buffer, and a `path:line:col` on any line —
//! there, in a scrollback buffer, or in a terminal — is one mechanism
//! with three consumers.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use kawoosh_doc::{Buffer, BufferId};
use kawoosh_editor::{ArgKind, Args, Editor, Layer, Selection, Setting, Spec, ViewId};
use kawoosh_lua::CompileOfferSnap;
use kawoosh_systems::io::{IoMsg, ProcCmd, ProcHandle, ProcSpec};
use kawoosh_systems::store::MomentKey;

use crate::app::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::deduce::{self, Deduced, Project};
use crate::layout::PaneId;
use crate::notify::{Level, Note, Show};
use crate::scripting::Painted;

mod since_pass;

/// A compile buffer's kind: what its maps and a `when` name it by
/// (`buffer:*compile*`). Each is named for its command, and its
/// directory ([`buffer_name`]).
pub const COMPILE_BUFFER: &str = "*compile*";

/// The paint set a compile buffer's colours are (compile.md Decision
/// 12): its programs', and the buffer's own lines'.
const PAINT: &str = "compile";

/// What asks a program for the colours a pipe would not get, where the
/// environment does not say already: node's and python's tools, the
/// BSD convention (cmake, ninja, `ls`), cargo.
const COLOR_ENV: [(&str, &str); 4] = [
    ("FORCE_COLOR", "1"),
    ("CLICOLOR", "1"),
    ("CLICOLOR_FORCE", "1"),
    ("CARGO_TERM_COLOR", "always"),
];

/// How long a run took, as its last line says it: `0.34s`, `8.2s`,
/// `2m 03s`, `1h 02m`.
pub fn took(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0 => format!("{:.2}s", d.as_secs_f64()),
        1..=59 => format!("{:.1}s", d.as_secs_f64()),
        60..=3599 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// A line its program printed plain, painted as the compilers that
/// colour paint theirs (compile.md Decisions 12 and 15) — clang's and
/// gcc's palette, which neither prints on a pipe whatever the
/// environment says: the location heading the line bold, `error` and
/// `warning` before a `:` or a code (`error[E0308]`, `error TS2322`) in
/// the diagnostics' colours with the message after them bold, `note`,
/// `help` and `remark` cyan, the caret line under a quoted source line
/// (`^~~~`) green; and a test runner's verdict heading a line — go's
/// `--- FAIL`, `FAIL`, `--- PASS`, `PASS`, `ok`, `--- SKIP` — red, green
/// or yellow.
fn plain_paints(line: &str) -> Vec<(Range<usize>, String)> {
    if let Some(p) = verdict(line) {
        return vec![p];
    }
    if let Some(r) = carets(line) {
        return vec![(r, "bold ansi:2".into())];
    }
    let mut out = Vec::new();
    let lead = line.len() - line.trim_start().len();
    if let Some(span) = crate::links::location_span(line, lead).filter(|s| s.start == lead)
        && crate::links::location_at(line, lead).is_some_and(|(_, l, _)| l.is_some())
    {
        // tsc's `(3,5)` after the path is the place's too.
        let paren = line[span.end..]
            .strip_prefix('(')
            .and_then(|r| r.find(')'))
            .filter(|&c| {
                line[span.end + 1..span.end + 1 + c]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ',')
            })
            .map_or(0, |c| c + 2);
        out.push((span.start..span.end + paren, "bold".into()));
    }
    let lower = line.to_ascii_lowercase();
    for (word, paint) in [
        ("error", "bold error"),
        ("warning", "bold warning"),
        ("note", "bold ansi:6"),
        ("help", "bold ansi:6"),
        ("remark", "bold ansi:6"),
    ] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(word) {
            let (start, end) = (from + i, from + i + word.len());
            from = end;
            let before = lower[..start].chars().next_back();
            let after = &lower[end..];
            let severity = paint.ends_with("error") || paint.ends_with("warning");
            let coded = severity && (after.starts_with('[') || after.starts_with(" ts"));
            if before.is_none_or(|c| !c.is_alphanumeric()) && (after.starts_with(':') || coded) {
                out.push((start..end, paint.to_string()));
                // The message after an error or a warning, bold as the
                // compilers print it.
                if severity
                    && let Some(colon) = after.find(": ").map(|c| end + c + 2)
                    && !line[colon..].trim_end().is_empty()
                {
                    out.push((colon..line.trim_end().len(), "bold".into()));
                }
            }
        }
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// A test runner's verdict heading `line`, and its colour.
fn verdict(line: &str) -> Option<(Range<usize>, String)> {
    let lead = line.len() - line.trim_start().len();
    let rest = &line[lead..];
    for (word, paint) in [
        ("--- FAIL", "error"),
        ("--- PASS", "added"),
        ("--- SKIP", "warning"),
        ("FAIL", "error"),
        ("PASS", "added"),
        ("ok", "added"),
    ] {
        let Some(after) = rest.strip_prefix(word) else {
            continue;
        };
        // A word of its own: the line's end, a tab, a space, or `:`.
        if after.is_empty() || after.starts_with(['\t', ' ', ':']) {
            // go's `ok  \tpkg` and `FAIL\tpkg` are its package lines;
            // a word heading prose (`ok, so…`) is not a verdict.
            if (word == "ok" || word == "FAIL" || word == "PASS")
                && !(after.is_empty() || after.trim_start_matches(' ').starts_with('\t'))
            {
                continue;
            }
            return Some((lead..lead + word.len(), paint.into()));
        }
    }
    None
}

/// The marks under a quoted source line — clang's and gcc's `^~~~`,
/// after a `  3 | ` gutter or none — as the range from the first mark
/// to the last.
fn carets(line: &str) -> Option<Range<usize>> {
    let body = match line.find('|') {
        Some(bar) if line[..bar].trim().chars().all(|c| c.is_ascii_digit()) => bar + 1,
        _ => 0,
    };
    let marks = &line[body..];
    if !marks.contains(['^', '~'])
        || !marks
            .chars()
            .all(|c| matches!(c, '^' | '~' | '-' | '+' | ' '))
    {
        return None;
    }
    let start = body + marks.find(|c: char| c != ' ')?;
    let end = body + marks.trim_end().len();
    Some(start..end)
}

/// A completion as a word of the command line: double-quoted when it
/// has what a shell would split or read — inside a `nu -c '…'` too,
/// where a single quote would end the line's.
pub(crate) fn quote_arg(v: &str) -> String {
    if !v.is_empty() && !v.contains(|c: char| c.is_whitespace() || "\"'$`\\;|&<>()*?#".contains(c))
    {
        return v.to_string();
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// What nushell completer `name` of `file` answers: a list of values,
/// of `{ value }` records, or a record of `completions`; read from the
/// last line printed, the file's own top level printing before it.
/// Bounded as a shell line's completer is (`shell_complete::bounded`);
/// run on a job, it waits.
pub(crate) fn nu_answer(file: &Path, name: &str) -> Option<Vec<String>> {
    let dir = file.parent()?;
    let script = format!(
        "source '{}'; {name} | to json -r",
        file.file_name()?.to_string_lossy()
    );
    let mut command = kawoosh_systems::io::command("nu");
    command
        .args(["--no-config-file", "-c", &script])
        .current_dir(dir);
    let out = crate::shell_complete::bounded(&mut command)?;
    let out = String::from_utf8_lossy(&out);
    let json: serde_json::Value =
        serde_json::from_str(out.lines().rev().find(|l| !l.trim().is_empty())?).ok()?;
    let list = json
        .get("completions")
        .and_then(|c| c.as_array())
        .or_else(|| json.as_array())?;
    Some(
        list.iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => Some(s.clone()),
                v => v
                    .get("value")
                    .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string)),
            })
            .collect(),
    )
}

/// Whether `name` may be spliced into a nushell script as a command's
/// name: words of letters, digits, `-` and `_`, one space between
/// (`nu-complete git branches`). Anything else would be code of the
/// signature's own — `string@x; rm -rf ~` — and is asked of no one.
fn nu_command_name(name: &str) -> bool {
    !name.is_empty()
        && name.split(' ').all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
}

/// A nushell completer's answer (compile.md Decision 16).
pub enum NuAnswer {
    /// Out on a job, by serial.
    Asked(u64),
    /// Its values; none when nu failed, hung or said no list.
    Got(Rc<Vec<String>>),
}

/// How much of a command the buffer's name says.
const NAME_CHARS: usize = 60;

/// The name of the buffer showing `cmd`'s run: `*compile: cargo
/// build*`, so a list of buffers says which build it is — and, run
/// somewhere other than the working directory, where (`dir`):
/// `*compile: yarn build in apps/web*`. The command on one line, cut at
/// [`NAME_CHARS`].
pub fn buffer_name(cmd: &str, dir: Option<&str>) -> String {
    let line = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    let said: String = if line.chars().count() > NAME_CHARS {
        line.chars().take(NAME_CHARS - 1).chain(['…']).collect()
    } else {
        line
    };
    match dir {
        Some(dir) => format!("*compile: {said} in {dir}*"),
        None => format!("*compile: {said}*"),
    }
}

/// A bare `:compile` with nothing to run.
const NOTHING: &str =
    "compile what? no compile.default, no project file here (:compile CMD, or compile.commands)";

/// How many command lines the memory keeps per workspace (compile.md
/// Decision 7).
pub const RECENT: usize = 10;

/// What the picker says beside the line run here last (Decision 19).
const LAST_HERE: &str = "last run here";

/// A command and where it runs: a run's step. Most runs are one; a
/// chain's steps run in turn, each only once the one before it
/// finished well, as a shell's `&&` (compile.md Decision 22).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub cmd: String,
    pub argv: Option<Vec<String>>,
    pub cwd: PathBuf,
}

impl Step {
    pub fn new(cmd: &str, cwd: PathBuf) -> Self {
        Step {
            argv: None,
            cmd: cmd.to_string(),
            cwd,
        }
    }
}

/// Steps as one line, what a chain's buffer, row and memory say it
/// is: `cc main.c && ./a.out`. Read, not run — kawoosh runs the steps,
/// so no shell has to know `&&`.
pub fn chain_cmd(steps: &[Step]) -> String {
    steps
        .iter()
        .map(|s| s.cmd.as_str())
        .collect::<Vec<_>>()
        .join(" && ")
}

/// Steps from the memory's JSON: `[{ cmd, cwd }, …]`; none when it has
/// no list.
pub(crate) fn steps_of_json(v: Option<&serde_json::Value>) -> Vec<Step> {
    let Some(list) = v.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|s| {
            let mut step = Step::new(
                s.get("cmd")?.as_str()?,
                PathBuf::from(s.get("cwd")?.as_str()?),
            );
            step.argv = s
                .get("argv")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            Some(step)
        })
        .collect()
}

fn steps_json(steps: &[Step]) -> serde_json::Value {
    steps
        .iter()
        .map(|s| {
            let mut value = serde_json::json!({ "cmd": s.cmd, "cwd": s.cwd.display().to_string() });
            if let Some(argv) = &s.argv {
                value["argv"] = serde_json::json!(argv);
            }
            value
        })
        .collect::<Vec<_>>()
        .into()
}

/// A command's run in a directory, and the buffer showing it. The two
/// are what a run is: the same command in the same directory runs into
/// the same buffer again; another command, or the same one somewhere
/// else, has a buffer of its own (compile.md Decision 10).
pub struct Run {
    cancelled: bool,
    pub buffer: BufferId,
    /// What it runs, as one line ([`chain_cmd`]), and where its first
    /// step runs.
    pub cmd: String,
    pub cwd: PathBuf,
    /// Its steps (one, but for a chain), which are what the run is.
    pub steps: Vec<Step>,
    /// The step running, else the last one run.
    pub at: usize,
    /// The line each step started has its `$ CMD` on: where a
    /// location's path is read from that step's directory.
    pub begun: Vec<usize>,
    /// Bytes emitted by the last step, excluding its possibly multiline
    /// command echo, exit status and any skipped steps.
    output: Range<usize>,
    /// When its first step started: what a chain's end says it took.
    pub chain_started: Instant,
    /// The file the run was asked from: what `%` names in a line asked
    /// from its buffer, where the keys are once it runs.
    pub file: Option<PathBuf>,
    /// The io thread's id of its process: the last started for it.
    pub proc_id: u64,
    /// The command's, while it runs: for `compile kill` (`<C-c>` in its
    /// buffer) and for its next run, which replaces it.
    pub proc: Option<ProcHandle>,
    /// When its step was started: what that step's last line says it
    /// took.
    pub started: Instant,
    /// Its output's reader: the escape sequences out, the colours
    /// they set so far kept.
    pub plain: kawoosh_term::plain::Plain,
}

impl Run {
    pub fn running(&self) -> bool {
        self.proc.is_some()
    }

    /// Where line `ln` of its output was printed: the directory of the
    /// step whose output it is.
    pub fn dir_at(&self, ln: usize) -> &Path {
        let i = self.begun.iter().rposition(|&l| l <= ln).unwrap_or(0);
        self.steps.get(i).map_or(&self.cwd, |s| &s.cwd)
    }
}

#[derive(Default)]
pub struct Compile {
    passes: since_pass::Passes,
    argv_prompt: Option<ArgvPrompt>,
    lookup: u64,
    /// Only one remote step at a time can know its starting line.
    stepping: Option<StepQueue>,
    /// Discovery still belongs to the file that opened the picker once
    /// the picker has taken focus.
    offer_origin: Option<(PathBuf, Option<String>)>,
    offer_private: bool,
    /// The runs whose buffers are open, the last started last.
    pub runs: Vec<Run>,
    /// How many commands were started: the last one's process id.
    pub started: u64,
    /// The rows `compile pick` offered, in the order they were added —
    /// a row's index never moves; [`Compile::shown`] is the picker's.
    pub offer: Vec<Offer>,
    /// Retained even when an earlier tier currently supplies the command.
    runnables: Vec<Offer>,
    /// The runnables asked of the caret's server as the picker opened
    /// (compile.md Decision 18): the token, and the server's name for the
    /// rows; and the tokens handed out.
    pub asked: Option<(u64, String)>,
    pub tokens: u64,
    /// Nushell completers' answers (compile.md Decision 16), by file and
    /// completer, with the file's stamp they were asked at; and the asks
    /// handed out.
    pub completions: std::collections::HashMap<(PathBuf, String), (Option<SystemTime>, NuAnswer)>,
    pub nu_asks: u64,
    /// The repository's packages' commands (Decision 9), walked on a
    /// job: a walk of every entry is too long for a frame.
    pub packages: Packages,
}

enum SourceLocation {
    File {
        listing_line: usize,
        path: PathBuf,
        line: Option<usize>,
        col: Option<usize>,
    },
    Directory(PathBuf, kawoosh_systems::fs::Stat),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LocationOrigin {
    pane: PaneId,
    buffer: BufferId,
    proc_id: Option<u64>,
}

struct StepQueue {
    origin: LocationOrigin,
    pending: VecDeque<bool>,
}

pub(crate) struct LocationResult {
    serial: u64,
    origin: LocationOrigin,
    forward: Option<bool>,
    found: Option<SourceLocation>,
    anchor: Option<String>,
}

struct ArgvPrompt {
    field: kawoosh_editor::ViewId,
    step: Step,
    by: By,
}

impl Compile {
    pub(crate) fn validate_prompt(&mut self, field: Option<kawoosh_editor::ViewId>) {
        if let Some(field) = field
            && self.argv_prompt.as_ref().is_some_and(|p| p.field != field)
        {
            self.argv_prompt = None;
        }
    }
}

/// What a packages walk starts from ([`deduce::packages`]): the
/// caret's directory, and the open buffers' directories.
type PackagesFrom = (PathBuf, Vec<PathBuf>);

/// The packages' commands the last walk found, and the walk out.
#[derive(Default)]
pub struct Packages {
    /// What the last walk found, and what it walked from: offered while
    /// asked from the same.
    found: Option<(PackagesFrom, Rc<Vec<Deduced>>)>,
    /// The walk out, by serial, and what it walks from.
    walking: Option<(u64, PackagesFrom)>,
    serial: u64,
    /// The compile picker opened while the walk is out: its rows are
    /// the picker's to add.
    picker: bool,
    /// The `:` prompt open asked a walk: once a prompt, its lines read
    /// again as it lands asking none.
    pub(crate) prompt_asked: bool,
}

/// A packages walk's answer, from its job (`IoMsg::App`).
pub(crate) struct PackagesWalked {
    serial: u64,
    from: PackagesFrom,
    rows: Vec<Deduced>,
}

impl Compile {
    /// The offer's rows in the order the picker shows them (compile.md
    /// Decision 19): by tier, then by place in it, then as added — each
    /// its index in [`Compile::offer`].
    pub fn shown(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.offer.len())
            .filter(|&i| !self.offer[i].withdrawn)
            .collect();
        order.sort_by_key(|&i| (self.offer[i].tier, self.offer[i].rank, i));
        order
    }

    fn refresh_rows(&mut self, rows: Vec<Offer>) {
        // Preserve published indices even if providers answer out of order,
        // or remove a task. A stale selection must never run another task.
        let offer = &mut self.offer;
        for row in offer.iter_mut() {
            row.withdrawn = true;
        }
        for row in rows {
            match offer
                .iter_mut()
                .find(|old| old.cmd == row.cmd && old.cwd == row.cwd && old.name == row.name)
            {
                Some(old) => *old = row,
                None => offer.push(row),
            }
        }
        self.merge_runnables();
    }

    /// Server and project discovery can finish in either order. Keep
    /// the earliest tier visible without changing a published slot.
    fn merge_runnables(&mut self) -> bool {
        let mut changed = false;
        for row in &self.runnables {
            let same = |old: &Offer| old.cmd == row.cmd && old.cwd == row.cwd;
            if let Some(old) = self.offer.iter_mut().find(|o| !o.withdrawn && same(o)) {
                if (old.tier, old.rank) <= (row.tier, row.rank) {
                    continue;
                }
                *old = row.clone();
            } else if let Some(old) = self.offer.iter_mut().find(|o| o.name.is_none() && same(o)) {
                *old = row.clone();
            } else {
                self.offer.push(row.clone());
            }
            changed = true;
        }
        changed
    }

    /// The run started last: what `]q` walks, and what `r` and `<C-c>`
    /// mean asked from outside a compile buffer.
    pub fn last(&self) -> Option<&Run> {
        self.runs.last()
    }

    /// The run `buffer` shows.
    pub fn of(&self, buffer: BufferId) -> Option<&Run> {
        self.runs.iter().find(|r| r.buffer == buffer)
    }

    /// The buffer of the run started last.
    pub fn buffer(&self) -> Option<BufferId> {
        self.last().map(|r| r.buffer)
    }

    /// Where the run started last ran.
    pub fn cwd(&self) -> Option<PathBuf> {
        self.last().map(|r| r.cwd.clone())
    }

    /// Whether any command is running.
    pub fn running(&self) -> bool {
        self.runs.iter().any(Run::running)
    }

    /// Every command still running stopped, and what it started: at
    /// quit, as each leads a session of its own (`spawn::session`),
    /// which the window going takes nothing of.
    pub(crate) fn stop_all(&mut self) {
        for r in &mut self.runs {
            if let Some(p) = r.proc.take() {
                self.passes.abort(r.buffer);
                p.kill();
            }
        }
    }

    /// `buffer` is gone: its run with it, stopped if it still ran.
    pub(crate) fn forget(&mut self, buffer: BufferId) {
        self.passes.abort(buffer);
        self.runs.retain_mut(|r| {
            if r.buffer != buffer {
                return true;
            }
            if let Some(p) = r.proc.take() {
                p.kill();
            }
            false
        });
    }
}

/// A command the settings name (`compile.commands.NAME`, compile.md
/// Decision 7): a string is its `cmd`.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    /// Its command; a chain's steps joined (`build && run`).
    pub cmd: String,
    /// A chain's steps, each a `:compile` line (compile.md Decision
    /// 22); empty for a command.
    pub steps: Vec<String>,
    /// Where it runs, resolved: a relative `cwd` against the project
    /// whose settings file said it.
    pub cwd: Option<PathBuf>,
    /// It wants arguments: called bare, it is put in the prompt.
    pub args: bool,
    pub doc: String,
}

/// A row of `compile pick`: a command, where it runs, and what said so.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub cmd: String,
    pub cwd: PathBuf,
    /// `compile.default`, `compile.commands`, `recent`, or the file's path.
    pub from: String,
    pub why: String,
    /// A `:compile` line resolved when the row is taken — a name, the
    /// default — so its `%` is the file then; `None` runs `cmd` as it is.
    pub line: Option<String>,
    /// `compile.default`'s lines when it is a list, resolved and run in
    /// turn when the row is taken (compile.md Decision 22).
    pub chain: Vec<String>,
    /// A chain run before, as it ran: its steps.
    pub steps: Vec<Step>,
    /// The settings' name for it.
    pub name: Option<String>,
    /// It takes arguments it has no default for: taken, it goes to the
    /// prompt to finish rather than running (compile.md Decision 6).
    pub needs: bool,
    /// Where in `cmd` arguments go.
    pub args_at: usize,
    /// How it is declared, for the preview.
    pub detail: Vec<String>,
    /// A language server's runnable (Decision 18): shown after the
    /// settings' rows, before the files' — wherever it was added.
    pub server: bool,
    /// A withdrawn row keeps its slot until the next picker session.
    withdrawn: bool,
    /// Who said it (Decision 19): the user, or the project.
    pub by: By,
    /// Its tier, 1 to 4 (Decision 19): the lines run here, whoever said
    /// them, the user's commands, the project's, the lines run
    /// elsewhere. A command in several is listed in its first.
    pub tier: u8,
    /// Its place in the tier: by [`Recent::score`], for the lines run;
    /// else the settings' rows (0), a server's (1), the files' (2), each
    /// in the order they were added.
    pub rank: usize,
}

/// Who said a command (compile.md Decision 19): the user — a line typed,
/// a name or a default in their own settings, `:set` — or the project:
/// its files, its server, its `.kawoosh` settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    User,
    Project,
}

impl By {
    fn word(self) -> &'static str {
        match self {
            By::User => "user",
            By::Project => "project",
        }
    }
}

/// A line the memory keeps (compile.md Decision 7): the command as it
/// ran, where, who said it — `None` in a row from before it was kept,
/// read by what the project offers then — and how often and lately it
/// ran (Decision 19).
#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub cmd: String,
    pub cwd: PathBuf,
    /// A chain's steps (compile.md Decision 22); empty for a line.
    pub steps: Vec<Step>,
    pub by: Option<By>,
    /// How many times it ran, each run halved every week since
    /// ([`HALF_LIFE`]), as of `at` — one for a line kept before the
    /// memory counted.
    pub runs: f64,
    /// When it last ran, unix seconds; `None` kept before.
    pub at: Option<i64>,
}

/// A line's runs count half after a week (compile.md Decision 19), as the
/// memory's own scores do.
pub const HALF_LIFE: f64 = 7.0 * 86_400.0;

impl Recent {
    fn json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({ "cmd": self.cmd, "cwd": self.cwd.display().to_string() });
        if let Some(by) = self.by {
            v["by"] = by.word().into();
        }
        v["runs"] = self.runs.into();
        if let Some(at) = self.at {
            v["at"] = at.into();
        }
        if !self.steps.is_empty() {
            v["steps"] = steps_json(&self.steps);
        }
        v
    }

    /// What running it again runs: its steps, else its line.
    pub fn steps(&self) -> Vec<Step> {
        if self.steps.is_empty() {
            vec![Step::new(&self.cmd, self.cwd.clone())]
        } else {
            self.steps.clone()
        }
    }

    /// Its runs as of `now`: how often and how lately — what the picker
    /// ranks the lines run by, and the cap keeps.
    pub fn score(&self, now: i64) -> f64 {
        match self.at {
            Some(at) => self.runs * 0.5f64.powf((now - at).max(0) as f64 / HALF_LIFE),
            None => self.runs,
        }
    }
}

impl Offer {
    fn of(cmd: &str, cwd: PathBuf, from: &str, why: &str) -> Self {
        Offer {
            cmd: cmd.to_string(),
            cwd,
            from: from.to_string(),
            why: why.to_string(),
            line: None,
            chain: Vec::new(),
            steps: Vec::new(),
            name: None,
            needs: false,
            args_at: cmd.len(),
            detail: Vec::new(),
            server: false,
            withdrawn: false,
            by: By::Project,
            tier: 3,
            rank: 2,
        }
    }

    /// In tier `tier` at `rank` — a deduced row's place unless said.
    fn at(mut self, by: By, tier: u8, rank: usize) -> Self {
        self.by = by;
        self.tier = tier;
        self.rank = rank;
        self
    }

    /// The `:` line that finishes it, and the caret where its arguments
    /// go: `compile NAME ` for a named one, else `compile CMD ` — inside
    /// a `nu -c '…'`'s quote, after npm's `--`.
    pub fn prompt(&self) -> (String, usize) {
        if let Some(name) = &self.name {
            let line = format!("compile {name} ");
            let caret = line.len();
            return (line, caret);
        }
        let (head, tail) = self.cmd.split_at(self.args_at.min(self.cmd.len()));
        let sep = if tail.is_empty() && npm_wants_dashes(head) {
            " --"
        } else {
            ""
        };
        let line = format!("compile {head}{sep} {tail}");
        (line, "compile ".len() + head.len() + sep.len() + 1)
    }
}

/// Whether arguments after `cmd` need a `--` to reach the script: npm
/// takes them as its own otherwise; yarn, pnpm and bun pass them on.
fn npm_wants_dashes(cmd: &str) -> bool {
    let mut words = cmd.split_whitespace();
    words.next() == Some("npm")
        && matches!(words.next(), Some("run" | "run-script"))
        && !cmd.split_whitespace().any(|w| w == "--")
}

/// `cmd` with `args` after it — past a `--` for npm's scripts.
pub fn with_args(cmd: &str, args: &str) -> String {
    let args = args.trim();
    if args.is_empty() {
        cmd.to_string()
    } else if npm_wants_dashes(cmd) && !args.starts_with("--") {
        format!("{cmd} -- {args}")
    } else {
        format!("{cmd} {args}")
    }
}

/// What a bare `:compile` runs (compile.md Decisions 2 and 7).
#[derive(Clone, Debug, PartialEq)]
pub enum Bare {
    /// `compile.default`: a `:compile` line — a name, or a command — or
    /// a list of them, run in turn (Decision 22).
    Default(Vec<String>),
    /// The command last compiled in this workspace — the memory's — again:
    /// its steps.
    Again(Vec<Step>),
    /// The first the project's files offer — boxed, a Windows `PathBuf`
    /// making it the enum's size many times over.
    Deduced(Box<Deduced>),
    Nothing,
}

/// What a `:compile` line comes to.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// Run `cmd` in `cwd`.
    Run(String, PathBuf),
    /// Run these in turn, each once the one before finished well
    /// (Decision 22).
    Chain(Vec<Step>),
    /// A named command wanting arguments, called without: the prompt.
    Finish(String),
}

/// The buffer `]q` / `[q` walk: the last list of locations made — a
/// compile's output, a list multibuffer (`lists.rs`) — and the line
/// last jumped to in it.
#[derive(Default)]
pub struct Locations {
    pub buffer: Option<BufferId>,
    pub cursor_line: Option<usize>,
    /// A list multibuffer's: the layer its files mark its places with.
    pub layer: Option<&'static str>,
    /// A list's place last opened: its file and offset there.
    pub last: Option<(BufferId, usize)>,
}

impl Kawoosh {
    /// The run the focused pane shows, in a compile buffer.
    pub(crate) fn compile_shown(&self) -> Option<&Run> {
        let v = self.focused_view()?;
        self.compile.of(self.ed.views.get(v)?.buffer)
    }

    /// The run `compile again` and `compile kill` mean from here: the
    /// one the focused pane shows, else the one started last.
    pub fn compile_here(&self) -> Option<&Run> {
        self.compile_shown().or_else(|| self.compile.last())
    }

    /// Where a compile asked from here starts looking: the caret's
    /// file's directory, else the working directory — and the file's
    /// language.
    fn compile_start(&self) -> (PathBuf, Option<String>) {
        let view = self.focused_view();
        let file = view.and_then(|v| {
            let b = self.ed.buffer_of(v);
            Some((b.path.clone()?, b.language.to_string()))
        });
        match file {
            Some((path, language)) => (
                kawoosh_systems::fs::parent(&path).unwrap_or_else(|| self.cwd.clone()),
                Some(language),
            ),
            // In a compile buffer, where its command ran: `<leader>cc`
            // there compiles the same project again.
            // A plugin's pane on a file (`:hex`): its directory.
            None => match self.compile_shown() {
                Some(run) => (run.cwd.clone(), None),
                None => (
                    self.pane_file()
                        .and_then(|p| kawoosh_systems::fs::parent(&p))
                        .unwrap_or_else(|| self.cwd.clone()),
                    None,
                ),
            },
        }
    }

    /// The project around the caret, as its files say (compile.md
    /// Decision 1), ranked by the root markers of the server for the
    /// caret's language — the running table's, else the one it would
    /// be switched back on. Nothing when `compile.deduce` is off.
    pub fn deduce_compile(&self) -> Project {
        self.deduce_compile_at(self.compile_start())
    }

    fn deduce_compile_at(&self, (dir, language): (PathBuf, Option<String>)) -> Project {
        if self.ed.settings.bool("compile.deduce") == Some(false) {
            return Project::default();
        }
        let markers = language
            .and_then(|l| {
                self.lsp
                    .defs
                    .iter()
                    .chain(self.scripting.servers.iter())
                    .find(|d| d.serves(&l))
                    .map(|d| d.roots.clone())
            })
            .unwrap_or_default();
        let plugins: Vec<deduce::PluginKind> = self
            .scripting
            .compile_kinds
            .iter()
            .map(|(name, def)| match def {
                Some(d) => deduce::PluginKind {
                    name: name.clone(),
                    off: false,
                    markers: d.markers.clone(),
                    outermost: d.outermost,
                    runner: d.runner,
                    programs: d.programs.clone(),
                },
                None => deduce::PluginKind {
                    name: name.clone(),
                    off: true,
                    ..Default::default()
                },
            })
            .collect();
        let rows = |i: usize, f: &deduce::Found| self.compile_kind_rows(i, f);
        let mut project = deduce::deduce(
            &dir,
            &markers,
            &deduce::Kinds {
                nu_files: &self.compile_nushell(),
                plugins: &plugins,
                rows: &rows,
            },
        );
        // Context providers keep their own asynchronous discovery. This
        // works on a domain too, without probing its files on the UI.
        for (i, (_, definition)) in self.scripting.compile_kinds.iter().enumerate() {
            let Some(definition) = definition.as_ref().filter(|d| d.context) else {
                continue;
            };
            let found = deduce::Found {
                kind: deduce::Kind::Plugin(i),
                dir: dir.clone(),
                file: dir.join(&plugins[i].name),
                programs: definition.programs.clone(),
            };
            project.commands.extend(self.compile_kind_rows(i, &found));
            project.found.push(found);
        }
        project
    }

    /// Plugin kind `i`'s commands for the file found (compile.md Decision
    /// 17): its list, or what its function answers for the file's text —
    /// an error said in the log, the kind offering nothing then.
    fn compile_kind_rows(&self, i: usize, f: &deduce::Found) -> Vec<Deduced> {
        let Some((name, Some(def))) = self.scripting.compile_kinds.get(i) else {
            return Vec::new();
        };
        let rows = if def.dynamic {
            let text = if def.context {
                String::new()
            } else {
                kawoosh_systems::fs::read(&f.file).unwrap_or_default()
            };
            let answer = self.scripting.rt.as_ref().map(|rt| {
                rt.compile_kind_rows(
                    name,
                    &f.file.display().to_string(),
                    &f.dir.display().to_string(),
                    &text,
                )
            });
            match answer {
                Some(Ok(rows)) => rows,
                Some(Err(e)) => {
                    log::warn!("compile kind {name}: {e}");
                    return Vec::new();
                }
                None => return Vec::new(),
            }
        } else {
            def.rows.clone()
        };
        rows.into_iter()
            .map(|r| {
                let mut d = Deduced::new(r.cmd, f, &r.why);
                d.argv = r.argv;
                if let Some(cwd) = r.cwd {
                    d.cwd = PathBuf::from(cwd);
                }
                if let Some(file) = r.file {
                    d.file = PathBuf::from(file);
                }
                d.needs = r.needs;
                d.detail = r.detail;
                d
            })
            .collect()
    }

    /// The nushell files a project's commands are read from
    /// (`compile.nushell`, compile.md Decision 16).
    fn compile_nushell(&self) -> Vec<String> {
        match self
            .ed
            .settings
            .get("compile.nushell")
            .and_then(Setting::as_list)
        {
            Some(list) => list
                .iter()
                .filter_map(Setting::as_str)
                .map(str::to_string)
                .collect(),
            None => deduce::NU_FILES.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// What `<Tab>` offers for the word `token` after `:compile WORDS`
    /// when the words are a nushell command the project offers and the
    /// token one of its positional parameters with a completion
    /// (compile.md Decision 16): the values the file says, else its
    /// completer's answer. A value with a space is quoted; one asked
    /// inside a `nu -c '…'`, before its closing quote, keeps the quote.
    pub(crate) fn compile_arg_candidates(&mut self, words: &[String], token: &str) -> Vec<String> {
        let rows = self.deduce_compile().commands;
        for row in rows {
            let Some(nu) = &row.nu else { continue };
            let head: Vec<&str> = row.cmd[..row.args_at].split_whitespace().collect();
            if words.len() < head.len()
                || words[..head.len()].iter().zip(&head).any(|(w, h)| w != h)
            {
                continue;
            }
            // Which positional the token is: the words after the
            // command, a flag's value passed over.
            let mut index = 0;
            let mut after = words[head.len()..].iter();
            while let Some(w) = after.next() {
                if w.starts_with('-') && w.len() > 1 {
                    if !w.contains('=') && nu.valued.iter().any(|v| v == w) {
                        after.next();
                    }
                } else {
                    index += 1;
                }
            }
            let Some(Some(completion)) = nu.positional.get(index).cloned() else {
                return Vec::new();
            };
            let quoted = row.args_at < row.cmd.len();
            let (typed, close) = match token.strip_suffix('\'') {
                Some(t) if quoted => (t, "'"),
                _ => (token, ""),
            };
            let values = match completion {
                deduce::Completion::Values(v) => Rc::new(v),
                deduce::Completion::Command(name) => self.nu_completions(&nu.file, &name),
            };
            return values
                .iter()
                .filter(|v| v.starts_with(typed))
                .map(|v| format!("{}{close}", quote_arg(v)))
                .collect();
        }
        Vec::new()
    }

    /// Completer `name`'s answer in nushell file `file`, run there —
    /// `source` defines the file's commands and does not run its `main`
    /// — and kept while the file is unchanged. Nothing until nu answers,
    /// asked on a job now when it has not been; a completer that hangs
    /// costs its patience once per change, and no key waits for it.
    ///
    /// `source` runs the file's top level, so nu is asked only once the
    /// file's text is trusted, as a project's `init.lua` is (`:trust
    /// allow FILE`, compile.md Decision 16): a file from a fresh clone,
    /// or one a project's settings point `compile.nushell` at, runs
    /// nothing until then. Nor does a completer whose name is no name.
    fn nu_completions(&mut self, file: &Path, name: &str) -> Rc<Vec<String>> {
        let stamp = std::fs::metadata(file).and_then(|m| m.modified()).ok();
        let key = (file.to_path_buf(), name.to_string());
        match self.compile.completions.get(&key) {
            Some((at, NuAnswer::Got(values))) if *at == stamp => return values.clone(),
            Some((at, NuAnswer::Asked(_))) if *at == stamp => return Rc::default(),
            _ => {}
        }
        if !nu_command_name(name)
            || file
                .file_name()
                .is_none_or(|n| n.to_string_lossy().contains('\''))
        {
            return Rc::default();
        }
        let trusted = std::fs::read_to_string(file)
            .is_ok_and(|src| self.standing(file, &src) == crate::trust::Standing::Trusted);
        if !trusted {
            log::debug!(
                "compile: {} is not trusted; its completer {name} is not run",
                file.display()
            );
            return Rc::default();
        }
        // One count with a shell line's completers; no thread, no ask —
        // asked again at a later key, never run on the frame.
        if !self.line_complete.room() {
            return Rc::default();
        }
        self.compile.nu_asks += 1;
        let serial = self.compile.nu_asks;
        let (file, name) = key.clone();
        if !self.io.try_run("nu complete", move || IoMsg::NuCompleted {
            serial,
            values: nu_answer(&file, &name),
        }) {
            return Rc::default();
        }
        self.compile
            .completions
            .insert(key, (stamp, NuAnswer::Asked(serial)));
        self.line_complete.running += 1;
        self.pending_jobs += 1;
        Rc::default()
    }

    /// The nushell files `:compile` reads its commands from here
    /// (`compile.nushell`): code from the repository, which `:trust`
    /// lists and allows beside the project's `init.lua`.
    pub(crate) fn compile_nu_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = Vec::new();
        for row in self.deduce_compile().commands {
            if let Some(nu) = row.nu
                && !files.contains(&nu.file)
            {
                files.push(nu.file);
            }
        }
        files
    }

    /// nu answered ask `serial`: kept under it, and the line completed
    /// again. An ask outlives the prompt that made it — the answer is
    /// the file's, by its stamp, and the next prompt's to show; while it
    /// runs no prompt asks again. Dropped when the file changed since.
    pub(crate) fn nu_completed(&mut self, serial: u64, values: Option<Vec<String>>) {
        self.pending_jobs = self.pending_jobs.saturating_sub(1);
        let freed = self.line_complete.ended();
        let Some((_, slot)) = self
            .compile
            .completions
            .values_mut()
            .find(|(_, a)| matches!(a, NuAnswer::Asked(s) if *s == serial))
        else {
            if freed {
                self.cmdline_refresh();
            }
            return;
        };
        if values.is_none() {
            log::debug!("compile: a nushell completer gave no answer");
        }
        *slot = NuAnswer::Got(Rc::new(values.unwrap_or_default()));
        self.cmdline_refresh();
    }

    /// What the packages around are walked from (compile.md Decision
    /// 9): the caret's directory, and the open buffers'. None when
    /// `compile.deduce` is off.
    fn packages_from(&self, dir: PathBuf) -> Option<PackagesFrom> {
        // A plugin's `node` in the builtin's place reads what it reads.
        if self.ed.settings.bool("compile.deduce") == Some(false)
            || self
                .scripting
                .compile_kinds
                .iter()
                .any(|(n, _)| n == "node")
        {
            return None;
        }
        let mut open: Vec<PathBuf> = Vec::new();
        for (_, b) in self.ed.buffers.iter() {
            let d = b.path.as_deref().and_then(kawoosh_systems::fs::parent);
            if let Some(d) = d.filter(|d| !open.contains(d)) {
                open.push(d);
            }
        }
        Some((dir, open))
    }

    /// The scripts of the packages around (compile.md Decision 9): the
    /// open buffers' `package.json`s, then every one in the caret's
    /// repository — as the last walk from here found them, nothing
    /// before one has ([`Kawoosh::ask_packages`]); walked now in a test
    /// (`jobs_inline`). Nothing when `compile.deduce` is off.
    fn compile_packages(&self, dir: PathBuf) -> Rc<Vec<Deduced>> {
        let Some(from) = self.packages_from(dir) else {
            return Rc::default();
        };
        if self.jobs_inline {
            return Rc::new(deduce::packages(&from.0, &from.1));
        }
        match &self.compile.packages.found {
            Some((at, rows)) if *at == from => rows.clone(),
            _ => Rc::default(),
        }
    }

    /// The packages around walked again, on a job — the walk reads up to
    /// every entry of the repository, too long for a frame — unless a
    /// walk from here is out already. `picker`: asked as the compile
    /// picker opened, which takes the rows it adds when it lands.
    pub(crate) fn ask_packages(&mut self, picker: bool) {
        let Some(from) = self.packages_from(self.compile_start().0) else {
            return;
        };
        let p = &mut self.compile.packages;
        if self.jobs_inline || p.walking.as_ref().is_some_and(|(_, at)| *at == from) {
            p.picker |= picker;
            return;
        }
        p.serial += 1;
        p.picker = picker;
        let serial = p.serial;
        p.walking = Some((serial, from.clone()));
        self.pending_jobs += 1;
        self.io.run("compile packages", move || {
            let rows = deduce::packages(&from.0, &from.1);
            IoMsg::App(Box::new(PackagesWalked { serial, from, rows }))
        });
    }

    /// A packages walk landed: kept, and when it found what the last did
    /// not, the `:` prompt's `:compile` lines read again with it and the
    /// rows new to the compile picker added there. One a later walk
    /// replaced is dropped.
    pub(crate) fn packages_walked(&mut self, w: PackagesWalked) {
        self.pending_jobs = self.pending_jobs.saturating_sub(1);
        let p = &mut self.compile.packages;
        if p.walking.as_ref().map(|(s, _)| *s) != Some(w.serial) {
            return;
        }
        p.walking = None;
        let same = matches!(&p.found, Some((at, rows)) if *at == w.from && **rows == w.rows);
        let rows = Rc::new(w.rows);
        p.found = Some((w.from, rows.clone()));
        let picker = std::mem::take(&mut p.picker);
        if same {
            return;
        }
        if self.cmd_compile_lines.take().is_some() {
            self.cmdline_refresh();
        }
        if picker {
            self.offer_more(&rows);
        }
    }

    /// The commands the settings name (`compile.commands`), by name. A
    /// relative `cwd` is the project's whose `.kawoosh/settings.lua`
    /// said it; from any other source — the user's file, an `init.lua`,
    /// `:set` — the caret's project's (its `.kawoosh`, else its
    /// repository); `"root"` is that project itself, as a tool's is the
    /// root. A list, or a table whose `cmd` is one, is a chain of steps
    /// (Decision 22).
    pub fn compile_commands(&self) -> Vec<Named> {
        let Some(Setting::Table(t)) = self.ed.settings.get("compile.commands") else {
            return Vec::new();
        };
        // A chain's steps: `:compile` lines, each a string.
        let lines = |l: &[Setting]| -> Vec<String> {
            l.iter()
                .filter_map(Setting::as_str)
                .map(str::to_string)
                .collect()
        };
        t.iter()
            .filter_map(|(name, v)| {
                let (cmd, steps, cwd, args, doc) = match v {
                    Setting::Str(c) => (c.clone(), Vec::new(), None, false, String::new()),
                    Setting::List(l) => (String::new(), lines(l), None, false, String::new()),
                    Setting::Table(_) => {
                        let (cmd, steps) = match v.get("cmd")? {
                            Setting::Str(c) => (c.clone(), Vec::new()),
                            Setting::List(l) => (String::new(), lines(l)),
                            _ => return None,
                        };
                        (
                            cmd,
                            steps,
                            v.get("cwd").and_then(Setting::as_str).map(str::to_string),
                            v.get("args").and_then(Setting::as_bool).unwrap_or(false),
                            v.get("doc")
                                .and_then(Setting::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        )
                    }
                    _ => return None,
                };
                let cwd = cwd.map(|c| {
                    let base = || self.named_base(&format!("compile.commands.{name}"));
                    if c == "root" {
                        return base();
                    }
                    let c = kawoosh_doc::paths::expand(Path::new(&c), Path::new(""));
                    if kawoosh_systems::fs::is_absolute(&c) {
                        c
                    } else {
                        kawoosh_systems::fs::join(&base(), &c)
                    }
                });
                let cmd = if steps.is_empty() {
                    cmd
                } else {
                    steps.join(" && ")
                };
                Some(Named {
                    name: name.clone(),
                    cmd,
                    steps,
                    cwd,
                    args,
                    doc,
                })
            })
            .collect()
    }

    /// What a relative `cwd` under `path` is relative to.
    fn named_base(&self, path: &str) -> PathBuf {
        let file = self
            .ed
            .settings
            .source_of(path)
            .map(|(_, src)| PathBuf::from(src))
            .filter(|p| {
                p.parent()
                    .and_then(Path::file_name)
                    .is_some_and(|d| d == crate::settings::PROJECT_DIR)
            });
        if let Some(root) = file
            .as_deref()
            .and_then(Path::parent)
            .and_then(Path::parent)
        {
            return root.to_path_buf();
        }
        self.compile_root()
    }

    /// The caret's workspace, as the memory reads one (its outermost
    /// `.kawoosh`, else its repository), else where a command no file
    /// claims runs: what a line run "here" ran under (compile.md
    /// Decision 19).
    fn compile_root(&self) -> PathBuf {
        self.compile_root_at(&self.compile_start().0)
    }

    fn compile_root_at(&self, dir: &Path) -> PathBuf {
        match self.workspace_of(dir) {
            ws if ws.is_empty() => self.compile_dir(),
            ws => PathBuf::from(ws),
        }
    }

    /// A `:compile` line as it will run (compile.md Decision 7): a name
    /// first — its command, the line's other words after it, in its
    /// `cwd` — else the line itself in the tab's working directory; `%`
    /// put in as the caret's file from that directory.
    pub fn compile_line(&self, line: &str) -> Result<Line, String> {
        self.compile_line_at(line, None)
    }

    /// [`Self::compile_line`], every step run in `here` when it says one
    /// (`:compile here`) — over a name's `cwd` and its program's kind,
    /// `%` written from there.
    pub fn compile_line_at(&self, line: &str, here: Option<&Path>) -> Result<Line, String> {
        self.resolve_line(line, &mut Vec::new(), None, here)
    }

    /// [`Self::compile_line`] inside the chains `seen` are steps of, the
    /// innermost last, so one naming itself is refused rather than run
    /// for ever; `within` is where a step runs that does not say (the
    /// chain's `cwd`), `here` where every step runs whatever it says.
    /// `commands:NAME` is a name and only a name: no such command is an
    /// error, not a line (Decision 22).
    fn resolve_line(
        &self,
        line: &str,
        seen: &mut Vec<String>,
        within: Option<PathBuf>,
        here: Option<&Path>,
    ) -> Result<Line, String> {
        let line = line.trim();
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let (word, strict) = match word.strip_prefix("commands:") {
            Some(name) => (name, true),
            None => (word, false),
        };
        let named = self.compile_commands().into_iter().find(|n| n.name == word);
        if strict && named.is_none() {
            return Err(format!("no compile.commands.{word}"));
        }
        if let Some(n) = named.as_ref().filter(|n| !n.steps.is_empty()) {
            if !rest.trim().is_empty() {
                return Err(format!("{word} is a chain of steps: it takes no arguments"));
            }
            if seen.iter().any(|s| s == word) {
                let path: Vec<&str> = seen.iter().map(String::as_str).chain([word]).collect();
                return Err(format!(
                    "compile.commands: a chain in a circle: {}",
                    path.join(" → ")
                ));
            }
            seen.push(word.to_string());
            let steps = self.resolve_steps(&n.steps, seen, n.cwd.clone().or(within), here);
            seen.pop();
            return steps.map(Line::Chain);
        }
        let (cmd, cwd) = match named {
            Some(n) if n.args && rest.trim().is_empty() => return Ok(Line::Finish(n.name)),
            Some(n) => (with_args(&n.cmd, rest), n.cwd.or(within)),
            None => (line.to_string(), within),
        };
        let cwd = here
            .map(Path::to_path_buf)
            .or(cwd)
            .unwrap_or_else(|| self.compile_dir());
        let cmd = if cmd.contains('%') {
            Editor::expand_percent_from(self.compile_file().as_deref(), &cmd, Some(&cwd))?
        } else {
            cmd
        };
        Ok(Line::Run(cmd, cwd))
    }

    /// `lines`, a chain's, as the steps they run — a step naming a chain
    /// its steps in its place; one wanting arguments it was not given
    /// refused, there being no prompt between two steps.
    fn resolve_steps(
        &self,
        lines: &[String],
        seen: &mut Vec<String>,
        within: Option<PathBuf>,
        here: Option<&Path>,
    ) -> Result<Vec<Step>, String> {
        let mut steps = Vec::new();
        for l in lines {
            match self.resolve_line(l, seen, within.clone(), here)? {
                Line::Run(cmd, cwd) => steps.push(Step::new(&cmd, cwd)),
                Line::Chain(s) => steps.extend(s),
                Line::Finish(name) => {
                    return Err(format!("{name} wants arguments: a step has to be whole"));
                }
            }
        }
        if steps.is_empty() {
            return Err("a chain with no steps".into());
        }
        Ok(steps)
    }

    /// `compile.default`'s lines: the one it is, or its list's.
    pub fn compile_default(&self) -> Option<Vec<String>> {
        match self.ed.settings.get("compile.default")? {
            Setting::Str(s) if !s.trim().is_empty() => Some(vec![s.clone()]),
            Setting::List(l) => {
                let lines: Vec<String> = l
                    .iter()
                    .filter_map(Setting::as_str)
                    .map(str::to_string)
                    .collect();
                (!lines.is_empty()).then_some(lines)
            }
            _ => None,
        }
    }

    /// `compile.default` as it will run: its one line as `:compile`
    /// reads it, its list a chain of them.
    pub fn default_line(&self, lines: &[String]) -> Result<Line, String> {
        match lines {
            [one] => self.compile_line_at(one, None),
            _ => self
                .resolve_steps(lines, &mut Vec::new(), None, None)
                .map(Line::Chain),
        }
    }

    /// The file `%` names in a line asked from here: the caret's, or a
    /// plugin pane's (`:hex`'s); in `*compile*`, the one its run was
    /// asked from.
    pub(crate) fn compile_file(&self) -> Option<PathBuf> {
        if let Some(run) = self.compile_shown() {
            return run.file.clone();
        }
        self.front_file()
    }

    /// Where a `:compile` line runs: a name's `cwd`, else the tab's
    /// working directory.
    pub fn compile_dir_of(&self, line: &str) -> PathBuf {
        let word = line.split_whitespace().next().unwrap_or_default();
        let word = word.strip_prefix("commands:").unwrap_or(word);
        self.compile_commands()
            .into_iter()
            .find(|n| n.name == word)
            .and_then(|n| n.cwd)
            .unwrap_or_else(|| self.compile_dir())
    }

    /// The memory's row for this workspace's compiles (its `tool` row,
    /// memory.md round four): what is pending of it first, else the
    /// store's — across launches, gone once the row is forgotten.
    fn compile_memory(&self) -> Option<serde_json::Value> {
        let key = MomentKey::new("tool", "compile", self.moments.workspace());
        let meta = self
            .moments
            .pending_meta(&key)
            .or_else(|| Some(self.store.as_ref()?.moment(&key)?.meta))?;
        serde_json::from_str(&meta).ok()
    }

    /// The command lines compiled in this workspace, newest first, and
    /// where each ran (compile.md Decision 7): the memory's.
    pub fn recent_compiles(&self) -> Vec<(String, PathBuf)> {
        self.recent_lines()
            .into_iter()
            .map(|r| (r.cmd, r.cwd))
            .collect()
    }

    /// The same lines, each with who said it where the memory knows
    /// (compile.md Decision 19).
    pub fn recent_lines(&self) -> Vec<Recent> {
        let Some(meta) = self.compile_memory() else {
            return Vec::new();
        };
        let entry = |v: &serde_json::Value| {
            let cmd = v.get("cmd")?.as_str()?.to_string();
            let cwd = v
                .get("cwd")
                .and_then(|c| c.as_str())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.compile_dir());
            let by = match v.get("by").and_then(|b| b.as_str()) {
                Some("user") => Some(By::User),
                Some("project") => Some(By::Project),
                _ => None,
            };
            let runs = v.get("runs").and_then(|r| r.as_f64()).unwrap_or(1.0);
            let at = v.get("at").and_then(|a| a.as_i64());
            Some(Recent {
                cmd,
                cwd,
                steps: steps_of_json(v.get("steps")),
                by,
                runs,
                at,
            })
        };
        match meta.get("recent").and_then(|r| r.as_array()) {
            Some(list) => list.iter().filter_map(entry).collect(),
            // A row from before the list: its one command.
            None => entry(&meta).into_iter().collect(),
        }
    }

    /// Who said the setting at `path`: the project when its layer is
    /// the project's (a `.kawoosh/settings.lua`, a trusted `init.lua`
    /// there), else the user.
    fn setting_by(&self, path: &str) -> By {
        match self.ed.settings.source_of(path) {
            Some((Layer::Project, _)) => By::Project,
            _ => By::User,
        }
    }

    /// Who said a `:compile` line: a name's settings, the default's when
    /// it is the default, else the user, who typed it.
    fn line_by(&self, line: &str) -> By {
        let line = line.trim();
        let word = line.split_whitespace().next().unwrap_or_default();
        let word = word.strip_prefix("commands:").unwrap_or(word);
        if self.compile_commands().iter().any(|n| n.name == word) {
            self.setting_by(&format!("compile.commands.{word}"))
        } else if self.ed.settings.str("compile.default").map(str::trim) == Some(line) {
            self.setting_by("compile.default")
        } else {
            By::User
        }
    }

    /// The command last compiled in this workspace, and where.
    pub fn last_compile(&self) -> Option<(String, PathBuf)> {
        self.recent_compiles().into_iter().next()
    }

    /// What a bare `:compile` runs from here (compile.md Decisions 2,
    /// 7 and 22).
    pub fn bare_compile(&self) -> Bare {
        if let Some(lines) = self.compile_default() {
            return Bare::Default(lines);
        }
        if let Some(r) = self.recent_lines().into_iter().next() {
            return Bare::Again(r.steps());
        }
        // The first that runs as it is: one wanting arguments is the
        // picker's to offer.
        match self
            .deduce_compile()
            .commands
            .into_iter()
            .find(|d| !d.needs)
        {
            Some(d) => Bare::Deduced(Box::new(d)),
            None => Bare::Nothing,
        }
    }

    /// `:compile LINE` / `kawoosh.compile(line)`: the line resolved
    /// ([`Self::compile_line`]) and run into `*compile*`, shown beside
    /// the code with the keys in it; a named command wanting arguments
    /// put in the prompt instead.
    pub fn compile(&mut self, line: &str) {
        self.compile_at(line, None);
    }

    /// [`Self::compile`], run in `here` when it says one (`:compile
    /// here LINE`, [`Self::compile_line_at`]).
    pub fn compile_at(&mut self, line: &str, here: Option<&Path>) {
        self.compile_submitted(line, here, None);
    }

    fn compile_origin_private(&self) -> bool {
        self.focused_view()
            .is_some_and(|v| self.ed.buffer_of(v).private)
    }

    fn compile_submitted(
        &mut self,
        line: &str,
        here: Option<&Path>,
        submission: Option<kawoosh_editor::command::Submission>,
    ) {
        let private = submission.is_some_and(|s| s.private) || self.compile_origin_private();
        self.run_compile_line(line, here, submission, private);
    }

    fn run_compile_line(
        &mut self,
        line: &str,
        here: Option<&Path>,
        submission: Option<kawoosh_editor::command::Submission>,
        private: bool,
    ) {
        let field = submission.map(|s| s.field);
        let concealed = submission.is_some_and(|s| s.concealed);
        if here.is_none()
            && let Some(mut prompt) = self.compile.argv_prompt.take_if(|p| field == Some(p.field))
            && let Some(tail) = line.strip_prefix(&prompt.step.cmd)
            && (tail.is_empty() || tail.starts_with(' '))
        {
            match shell_words::split(tail) {
                Ok(words) => {
                    prompt
                        .step
                        .argv
                        .as_mut()
                        .expect("argv prompt")
                        .extend(words);
                    prompt.step.cmd = line.to_string();
                    self.run_steps(vec![prompt.step], Some(prompt.by), private);
                }
                Err(error) => {
                    let full = format!("compile {line}");
                    self.open_compile_prompt(&full, full.len(), private, concealed);
                    if let Some(field) = self.ed.prompt_view() {
                        prompt.field = field;
                        self.compile.argv_prompt = Some(prompt);
                    }
                    self.ed.message = format!("arguments: {error}");
                }
            }
            return;
        }
        match self.compile_line_at(line, here) {
            Ok(Line::Run(cmd, cwd)) => {
                let by = self.line_by(line);
                self.run_steps(vec![Step::new(&cmd, cwd)], Some(by), private);
            }
            Ok(Line::Chain(steps)) => {
                let by = self.line_by(line);
                self.run_steps(steps, Some(by), private);
            }
            Ok(Line::Finish(name)) => {
                let line = match here {
                    Some(_) => format!("compile here {name} "),
                    None => format!("compile {name} "),
                };
                self.open_compile_prompt(&line, line.len(), private, concealed);
            }
            Err(e) => {
                self.ed.message = if private {
                    "private compile request failed".into()
                } else {
                    e
                }
            }
        }
    }

    /// The prompt open on `line`, the caret at byte `caret`: a command
    /// to finish — a compile's arguments, a diagram's label.
    pub(crate) fn compile_prompt(&mut self, line: &str, caret: usize) {
        self.open_compile_prompt(line, caret, self.compile_origin_private(), false);
    }

    fn open_compile_prompt(&mut self, line: &str, caret: usize, private: bool, concealed: bool) {
        self.compile.argv_prompt = None;
        self.open_cmdline();
        if concealed {
            self.ed.conceal_prompt();
        }
        self.ed.set_prompt_text(line);
        if let Some(v) = self.ed.prompt_view() {
            self.ed.buffers[self.ed.views[v].buffer].private |= private;
            self.ed.views[v].sels = kawoosh_editor::Selections::single(Selection::point(caret));
        }
        self.cmdline_refresh();
    }

    /// Where a command with no explicit `cwd` runs: the tab's working
    /// directory, else the process's when the tab has none of its own.
    fn compile_dir(&self) -> PathBuf {
        self.layout
            .tab()
            .cwd
            .clone()
            .unwrap_or_else(|| self.cwd.clone())
    }

    /// `cmd` run in `cwd` into the buffer of that command there, exactly
    /// — under a line saying where and when, its colours kept and its
    /// last line what it came to and how long it took (compile.md
    /// Decision 12) — and remembered at the head of the memory's list for this
    /// workspace. The keys go to the buffer ([`Self::compile_show`]),
    /// and `q` there gives them back to the pane they were in
    /// (`Layout::close`). Who said it is what the memory knew of the line
    /// — a run again, `r`.
    pub fn compile_in(&mut self, cmd: &str, cwd: PathBuf) {
        self.compile_by(cmd, cwd, None);
    }

    /// [`Self::compile_in`], the line remembered as `by`'s (compile.md
    /// Decision 19); `None` keeps what the memory knew.
    pub fn compile_by(&mut self, cmd: &str, cwd: PathBuf, by: Option<By>) {
        self.compile_steps(vec![Step::new(cmd, cwd)], by);
    }

    /// `compile.default` run as a bare `:compile` runs it: its line, or
    /// its list in turn (Decision 22).
    pub fn compile_default_lines(&mut self, lines: &[String]) {
        self.submit_default(lines, self.compile_origin_private());
    }

    fn submit_default(&mut self, lines: &[String], private: bool) {
        match lines {
            [one] => self.run_compile_line(one, None, None, private),
            _ => match self.default_line(lines) {
                Ok(Line::Chain(steps)) => {
                    let by = self.setting_by("compile.default");
                    self.run_steps(steps, Some(by), private);
                }
                Ok(_) => {}
                Err(e) => {
                    self.ed.message = if private {
                        "private compile request failed".into()
                    } else {
                        format!("compile.default: {e}")
                    }
                }
            },
        }
    }

    /// What a bare `:compile` found ([`Self::bare_compile`]) run.
    fn compile_bare(
        &mut self,
        bare: Bare,
        submission: Option<kawoosh_editor::command::Submission>,
    ) {
        let private = submission.is_some_and(|s| s.private) || self.compile_origin_private();
        match bare {
            Bare::Default(lines) => self.submit_default(&lines, private),
            Bare::Again(steps) => self.run_steps(steps, None, private),
            Bare::Deduced(d) => {
                let from = self.compile_from(&d.file);
                let mut step = Step::new(&d.cmd, d.cwd);
                step.argv = d.argv;
                self.run_steps(vec![step], Some(By::Project), private);
                if !private {
                    self.ed.message = format!("{} — from {from} (<leader>cC for the rest)", d.cmd);
                }
            }
            Bare::Nothing => self.ed.message = NOTHING.into(),
        }
    }

    /// Where `:compile here` runs: in a *compile* buffer, where its run
    /// ran; else where the pane in front is, as `<C-w>.` reads it.
    fn compile_here_dir(&mut self) -> PathBuf {
        match self.compile_shown() {
            Some(run) => run.cwd.clone(),
            None => self.here_dir_there(),
        }
    }

    /// The run of `steps` — one, or a chain's (Decision 22) — as
    /// [`Self::compile_by`] says: one buffer, its steps' output in turn,
    /// each step under its own `$ CMD`, the next started only once the
    /// one before finished well; the chain remembered as one line.
    pub fn compile_steps(&mut self, steps: Vec<Step>, by: Option<By>) {
        self.run_steps(steps, by, false);
    }

    fn remember_compile(&mut self, cmd: &str, steps: &[Step], by: Option<By>) {
        let first = &steps[0];
        let cwd = first.cwd.clone();
        // The memory's: a chain's steps with it, a line's none.
        let kept = if steps.len() > 1 || first.argv.is_some() {
            steps.to_vec()
        } else {
            Vec::new()
        };
        let now = kawoosh_systems::store::now();
        let known = self.recent_lines();
        let before = known
            .iter()
            .find(|r| r.cmd == cmd && r.cwd == cwd && r.steps == kept);
        let by = by.or_else(|| before.and_then(|r| r.by));
        let runs = before.map_or(0.0, |r| r.score(now)) + 1.0;
        let mut lines: Vec<Recent> = known
            .into_iter()
            .filter(|r| !(r.cmd == cmd && r.cwd == cwd && r.steps == kept))
            .map(|mut r| {
                // A line kept before the memory said when: its one run
                // counted from now on.
                r.at.get_or_insert(now);
                r
            })
            .collect();
        lines.insert(
            0,
            Recent {
                cmd: cmd.to_string(),
                cwd: cwd.clone(),
                steps: kept.clone(),
                by,
                runs,
                at: Some(now),
            },
        );
        // Over the cap, the line worth least goes, the older of two
        // equal — never the one just run.
        while lines.len() > RECENT {
            let least = (1..lines.len())
                .rev()
                .min_by(|&a, &b| lines[a].score(now).total_cmp(&lines[b].score(now)))
                .unwrap_or(lines.len() - 1);
            lines.remove(least);
        }
        let recent: Vec<serde_json::Value> = lines.iter().map(Recent::json).collect();
        let mut meta =
            serde_json::json!({ "cmd": cmd, "cwd": cwd.display().to_string(), "recent": recent });
        if !kept.is_empty() {
            meta["steps"] = steps_json(&kept);
        }
        self.note_tool("compile", meta);
    }

    fn run_steps(&mut self, steps: Vec<Step>, by: Option<By>, private: bool) {
        let Some(first) = steps.first().cloned() else {
            return;
        };
        let cmd = chain_cmd(&steps);
        let cmd = cmd.as_str();
        let cwd = first.cwd.clone();
        // Rerunning from the output pane must preserve the same privacy.
        let private = private
            || self.compile.runs.iter().any(|r| {
                r.steps == steps && self.ed.buffers.get(r.buffer).is_some_and(|b| b.private)
            });
        if !private {
            self.remember_compile(cmd, &steps, by);
        }
        // Before the keys move: `r` in its buffer keeps the file.
        let file = self.compile_file();
        let name = buffer_name(cmd, self.compile_where(&cwd).as_deref());
        // A run is its command and its directory: this one's buffer
        // again, its last run stopped if it has not ended — else a
        // buffer of its own, beside the other commands'.
        let before = self
            .compile
            .runs
            .iter()
            .position(|r| r.steps == steps)
            .map(|i| self.compile.runs.remove(i));
        let buffer = match before {
            Some(mut run) => {
                if let Some(p) = run.proc.take() {
                    p.kill();
                }
                run.buffer
            }
            None => {
                let mut b = Buffer::new(&name, "");
                b.read_only = true;
                self.ed.add_buffer(b)
            }
        };
        // Where and when, then the command: what the output below is of.
        let head = format!(
            "{} · {}\n",
            kawoosh_systems::fs::abbreviate_home(&cwd),
            crate::notify::stamp(SystemTime::now())
        );
        let b = &mut self.ed.buffers[buffer];
        b.name = if private {
            "*compile: private*".into()
        } else {
            name
        };
        b.private = private;
        b.set_text(&format!("{head}$ {}\n", first.cmd));
        b.mark_saved();
        let version = b.version();
        self.scripting.paints.entry(buffer).or_default().insert(
            PAINT.into(),
            Painted {
                version,
                spans: vec![(0..head.len() - 1, "dim".into())],
            },
        );
        self.compile_show(buffer);
        // Its views start at the end, and follow the output from there
        // (`compile_append`).
        let end = self.ed.buffers[buffer].len();
        for v in self.ed.views.values_mut() {
            if v.buffer == buffer {
                v.sels = kawoosh_editor::Selections::single(Selection::point(end));
            }
        }
        self.compile.passes.begin(&mut self.ed, buffer, &steps);
        self.compile.runs.push(Run {
            cancelled: false,
            buffer,
            cmd: cmd.to_string(),
            cwd,
            steps,
            at: 0,
            begun: vec![1],
            output: end..end,
            chain_started: Instant::now(),
            file,
            proc_id: 0,
            proc: None,
            started: Instant::now(),
            plain: Default::default(),
        });
        self.locations = Locations {
            buffer: Some(buffer),
            ..Default::default()
        };
        self.compile_spawn(buffer);
    }

    /// The step of `buffer`'s run it is at, its process started — what
    /// it cannot start said in the buffer, and the steps after it not
    /// run.
    fn compile_spawn(&mut self, buffer: BufferId) {
        let env = self.compile_env();
        let Some(run) = self.compile.runs.iter_mut().find(|r| r.buffer == buffer) else {
            return;
        };
        let step = run.steps[run.at].clone();
        self.compile.started += 1;
        let proc_id = self.compile.started;
        let spec = ProcSpec {
            cmd: step
                .argv
                .map(ProcCmd::Argv)
                .unwrap_or_else(|| ProcCmd::Shell(step.cmd)),
            cwd: Some(step.cwd),
            stdin: None,
            whole: false,
            split_err: false,
            env,
        };
        let failed = match self.io.run_command(proc_id, spec) {
            Ok(p) => {
                run.proc = Some(p);
                None
            }
            Err(e) => Some(e),
        };
        run.proc_id = proc_id;
        run.started = Instant::now();
        run.plain = Default::default();
        if let Some(e) = failed {
            self.compile.passes.abort(buffer);
            let line = format!("cannot run: {e}");
            let paints = vec![(0..line.len(), "error".to_string())];
            self.compile_append(buffer, &format!("{line}\n"), paints);
            self.compile_not_run(buffer);
        }
    }

    /// The steps after the one `buffer`'s run is at, said not run: a
    /// step ended badly, and a chain stops there as `&&` does.
    fn compile_not_run(&mut self, buffer: BufferId) {
        let Some(run) = self.compile.of(buffer) else {
            return;
        };
        let rest: Vec<String> = run.steps[run.at + 1..]
            .iter()
            .map(|s| format!("not run: {}", s.cmd))
            .collect();
        for line in rest {
            let paints = vec![(0..line.len(), "dim".to_string())];
            self.compile_append(buffer, &format!("{line}\n"), paints);
        }
    }

    /// `buffer`'s run on to its next step: a blank line, where it runs
    /// when that is not where the step before ran, its `$ CMD`, and its
    /// process started.
    fn compile_next(&mut self, buffer: BufferId) {
        let Some(run) = self.compile.runs.iter_mut().find(|r| r.buffer == buffer) else {
            return;
        };
        let (was, step) = (run.steps[run.at].cwd.clone(), run.steps[run.at + 1].clone());
        run.at += 1;
        if step.cwd != was {
            let line = kawoosh_systems::fs::abbreviate_home(&step.cwd);
            let paints = vec![(1..1 + line.len(), "dim".to_string())];
            self.compile_append(buffer, &format!("\n{line}\n"), paints);
        } else {
            self.compile_append(buffer, "\n", Vec::new());
        }
        let line = self.ed.buffers[buffer].line_count().saturating_sub(1);
        self.compile_append(buffer, &format!("$ {}\n", step.cmd), Vec::new());
        if let Some(run) = self.compile.runs.iter_mut().find(|r| r.buffer == buffer) {
            run.begun.push(line);
            let start = self.ed.buffers[buffer].len();
            run.output = start..start;
        }
        self.compile_spawn(buffer);
    }

    /// The variables a compile's command has over the editor's: the
    /// ones asking for colours ([`COLOR_ENV`]), unless `compile.color`
    /// is off or the environment says `NO_COLOR` — each only where the
    /// environment has no word of its own.
    fn compile_env(&self) -> Vec<(String, String)> {
        if self.ed.settings.bool("compile.color") == Some(false)
            || std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
        {
            return Vec::new();
        }
        COLOR_ENV
            .iter()
            .filter(|(k, _)| std::env::var_os(k).is_none())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Where a run in `cwd` is, as its buffer's name says it: nothing in
    /// the working directory, else the path from it, else from home.
    fn compile_where(&self, cwd: &Path) -> Option<String> {
        if cwd == self.cwd {
            return None;
        }
        Some(
            kawoosh_systems::fs::relative(cwd, &self.cwd)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| kawoosh_systems::fs::abbreviate_home(cwd)),
        )
    }

    /// `buffer`, a run's, on show with the keys: the pane showing it
    /// already; else the focused pane when it holds nothing — the
    /// launcher, an empty scratch: the place asked for (Decision 21);
    /// else one showing a run that has ended, which gives its place —
    /// one pane of output, not one a command; else a column of its own,
    /// a run still going left to be watched.
    fn compile_show(&mut self, buffer: BufferId) {
        let views: Vec<ViewId> = self
            .layout
            .visible_panes()
            .into_iter()
            .filter_map(|p| self.view_of(p))
            .collect();
        let shows = |k: &Self, v: &ViewId| k.ed.views[*v].buffer;
        if !views.iter().any(|v| shows(self, v) == buffer) {
            let ended = views.iter().copied().find(|v| {
                self.compile
                    .of(shows(self, v))
                    .is_some_and(|r| !r.running())
            });
            let empty = self
                .focused_view()
                .filter(|v| self.is_empty_scratch(self.ed.views[*v].buffer));
            if self.launcher_focused() {
                let v = self.ed.add_view(buffer);
                self.fill_or_open(
                    crate::layout::Place::Column,
                    crate::layout::Content::Editor(v),
                );
            } else if let Some(v) = empty.or(ended) {
                self.show_buffer(v, buffer);
            }
        }
        self.show_buffer_in_pane(buffer, true, crate::layout::Place::Column);
    }

    /// A project file as a picker row names it: from the working
    /// directory, else from home.
    fn compile_from(&self, file: &Path) -> String {
        kawoosh_systems::fs::relative(file, &self.cwd)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| kawoosh_systems::fs::abbreviate_home(file))
    }

    /// A chain's row (Decision 22), from `from`: one line saying its
    /// steps as they resolved, where the first runs, each step on a
    /// line of the preview — refused, what it was written as and why.
    fn chain_offer(
        &self,
        resolved: Result<Line, String>,
        written: &str,
        from: &str,
        doc: &str,
    ) -> Offer {
        match resolved {
            Ok(Line::Chain(steps)) => {
                let mut o = Offer::of(&chain_cmd(&steps), steps[0].cwd.clone(), from, doc);
                o.detail = steps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        format!(
                            "{}. {}  in {}",
                            i + 1,
                            s.cmd,
                            kawoosh_systems::fs::abbreviate_home(&s.cwd)
                        )
                    })
                    .collect();
                o
            }
            Ok(Line::Run(cmd, cwd)) => Offer::of(&cmd, cwd, from, doc),
            Ok(Line::Finish(_)) => Offer::of(written, self.compile_dir(), from, doc),
            Err(e) => Offer::of(written, self.compile_dir(), from, &format!("refused: {e}")),
        }
    }

    /// `compile pick`: `compile.default`, the named commands, the
    /// command lines run here and every command the project's files
    /// offer, one row per command, as the picker's `compile` source
    /// (`kawoosh.compile_offer()`) — each in its tier (Decision 19).
    pub fn offer_compile(&mut self) {
        // The repository's packages as the last walk found them, walked
        // again and added as it lands.
        self.ask_packages(true);
        let origin = self.compile_start();
        let rows = self.compile_rows(origin.clone());
        // What the caret's server says can run there, asked now and
        // added as it answers.
        let ask = self.runnables_at();
        if rows.is_empty()
            && ask.is_none()
            && self.compile.packages.walking.is_none()
            && !self
                .scripting
                .compile_kinds
                .iter()
                .any(|(_, d)| d.as_ref().is_some_and(|d| d.context))
        {
            self.ed.message = NOTHING.into();
            return;
        }
        if self.scripting.rt.is_none() {
            self.ed.message = "the compile picker needs lua".into();
            return;
        }
        self.compile.offer_private = self.compile_origin_private();
        self.compile.offer_origin = Some(origin);
        self.compile.runnables.clear();
        self.compile.offer = rows;
        self.publish_offer();
        self.run_lua_source("compile", "kawoosh.picker.open(\"compile\")");
        self.compile.asked = None;
        if let Some((buffer, offset, server)) = ask {
            self.compile.tokens += 1;
            let token = self.compile.tokens;
            self.compile.asked = Some((token, server));
            self.positional_cmd(kawoosh_systems::lsp::Cmd::Runnables {
                buffer,
                offset,
                token,
            });
        }
    }

    /// Cached plugin discovery landed. Rebuild only while this picker
    /// is open; its query, selection and calling pane remain in place.
    pub(crate) fn refresh_compile_offer(&mut self) {
        let active = self.scripting.rt.as_ref().is_some_and(|rt| {
            rt.eval("local s = kawoosh.picker.state(); return s ~= nil and s.source == 'compile'")
                .is_ok_and(|s| s == "true")
        });
        if !active {
            return;
        }
        let Some(origin) = self.compile.offer_origin.clone() else {
            return;
        };
        let rows = self.compile_rows(origin);
        self.compile.refresh_rows(rows);
        self.publish_offer();
        self.run_lua_source("compile", "kawoosh.picker.reload()");
    }

    /// The lines the compile picker offers, as the command line
    /// completes `:compile`'s (compile.md Decision 23): in the picker's
    /// order, each a line `:compile` runs as it is — not a name's row
    /// (the names complete as names), nor a chain's (its steps joined
    /// are no one line).
    pub(crate) fn compile_lines(&self) -> Vec<String> {
        let mut rows = Compile {
            offer: self.compile_rows(self.compile_start()),
            ..Compile::default()
        };
        let mut out: Vec<String> = Vec::new();
        for i in rows.shown() {
            let o = &mut rows.offer[i];
            if o.name.is_none() && o.chain.is_empty() && o.steps.is_empty() && !out.contains(&o.cmd)
            {
                out.push(std::mem::take(&mut o.cmd));
            }
        }
        out
    }

    /// The picker's rows but a server's, each in its tier (Decision 19):
    /// what `offer_compile` lists first.
    fn compile_rows(&self, origin: (PathBuf, Option<String>)) -> Vec<Offer> {
        let mut rows: Vec<Offer> = Vec::new();
        let add = |rows: &mut Vec<Offer>, o: Offer| {
            // Once where it runs: two packages' `yarn run build` are two.
            // Met again in a higher tier, the row moves up to it — the
            // line last run here saying so, a named row too.
            let same = rows.iter_mut().find(|r| {
                r.cmd == o.cmd && r.cwd == o.cwd && (r.name.is_some() || o.name.is_none())
            });
            match same {
                Some(r) if o.tier < r.tier => {
                    r.tier = o.tier;
                    r.rank = o.rank;
                    if o.from == LAST_HERE {
                        r.from = o.from;
                    }
                }
                Some(_) => {}
                None => rows.push(o),
            }
        };
        let root = self.compile_root_at(&origin.0);
        let project = self.deduce_compile_at(origin.clone());
        // After the caret's project's, every package's in the repository
        // (Decision 9).
        let packages = self.compile_packages(origin.0);
        let named = self.compile_commands();
        let dir_of = |n: &Named| n.cwd.clone().unwrap_or_else(|| self.compile_dir());
        // The settings' rows: the user's own a tier above the project's.
        let tier = |by: By| if by == By::User { 2 } else { 3 };
        // A named command's row; a chain's says its steps (Decision 22).
        let named_row = |n: &Named, from: &str| {
            let by = self.setting_by(&format!("compile.commands.{}", n.name));
            let mut o = if n.steps.is_empty() {
                Offer::of(&n.cmd, dir_of(n), from, &n.doc)
            } else {
                self.chain_offer(self.compile_line(&n.name), &n.cmd, from, &n.doc)
            };
            o = o.at(by, tier(by), 0);
            o.line = Some(n.name.clone());
            o.name = Some(n.name.clone());
            o.needs = n.args && n.steps.is_empty();
            o
        };
        match self.compile_default().as_deref() {
            Some([d]) => {
                // Named, it is that command's row, marked; else a row of its own.
                let word = d.split_whitespace().next().unwrap_or_default();
                let word = word.strip_prefix("commands:").unwrap_or(word);
                if let Some(n) = named.iter().find(|n| n.name == word) {
                    let mut o = named_row(n, "compile.default");
                    o.line = Some(d.to_string());
                    o.needs &= d.trim() == word;
                    add(&mut rows, o);
                } else {
                    let by = self.setting_by("compile.default");
                    let mut o =
                        Offer::of(d, self.compile_dir(), "compile.default", "").at(by, tier(by), 0);
                    o.line = Some(d.to_string());
                    add(&mut rows, o);
                }
            }
            // A list: a chain of its own, its lines run in turn.
            Some(lines) => {
                let by = self.setting_by("compile.default");
                let written = lines.join(", ");
                let resolved = self.default_line(lines);
                let mut o = self
                    .chain_offer(resolved, &written, "compile.default", "")
                    .at(by, tier(by), 0);
                o.chain = lines.to_vec();
                add(&mut rows, o);
            }
            None => {}
        }
        for n in &named {
            let o = named_row(n, "compile.commands");
            if !rows.iter().any(|r| r.name == o.name) {
                rows.push(o);
            }
        }
        // The lines run here, the most run lately first, whoever said
        // them — a named command run is the user's choice as much as a
        // line typed — above the settings' rows; a line run outside the
        // caret's workspace below everything it offers. Of two lines
        // run as much, the newer first.
        let now = kawoosh_systems::store::now();
        let lines = self.recent_lines();
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|&a, &b| {
            lines[b]
                .score(now)
                .total_cmp(&lines[a].score(now))
                .then(a.cmp(&b))
        });
        let place = |i: usize| order.iter().position(|&o| o == i).unwrap_or(i);
        let mut first = true;
        for (i, r) in lines.into_iter().enumerate() {
            let offered = project
                .commands
                .iter()
                .chain(packages.iter())
                .any(|d| d.cmd == r.cmd && d.cwd == r.cwd)
                || rows
                    .iter()
                    .any(|o| o.by == By::Project && o.cmd == r.cmd && o.cwd == r.cwd);
            let here = offered || r.cwd.starts_with(&root);
            // A line from before the memory kept who said it: the
            // project's when the project offers it.
            let by = r.by.unwrap_or(if offered { By::Project } else { By::User });
            let (tier, from) = match (here, first) {
                (false, _) => (4, "recent elsewhere"),
                (true, true) => (1, LAST_HERE),
                (true, false) => (1, "recent"),
            };
            first &= !here;
            let mut o = Offer::of(&r.cmd, r.cwd.clone(), from, "").at(by, tier, place(i));
            o.steps = r.steps;
            add(&mut rows, o);
        }
        for d in project.commands.into_iter().chain(packages.iter().cloned()) {
            add(&mut rows, self.deduced_offer(d));
        }
        rows
    }

    /// The row a command the project's files offer is.
    fn deduced_offer(&self, d: Deduced) -> Offer {
        let from = self.compile_from(&d.file);
        let direct = d.argv.map(|argv| Step {
            cmd: d.cmd.clone(),
            cwd: d.cwd.clone(),
            argv: Some(argv),
        });
        let mut o = Offer::of(&d.cmd, d.cwd, &from, &d.why);
        if let Some(step) = direct {
            o.steps.push(step);
        }
        o.needs = d.needs;
        o.args_at = d.args_at;
        o.detail = d.detail;
        o
    }

    /// The offer as `kawoosh.compile_offer()` reads it: each row its
    /// index in [`Compile::offer`], which a row added later never moves,
    /// in the order shown ([`Compile::shown`], Decision 19): by tier, a
    /// server's runnables among the project's between its settings' rows
    /// and its files'.
    fn publish_offer(&self) {
        let Some(rt) = &self.scripting.rt else {
            return;
        };
        let snap: Vec<CompileOfferSnap> = self
            .compile
            .shown()
            .into_iter()
            .map(|i| {
                let o = &self.compile.offer[i];
                CompileOfferSnap {
                    index: i + 1,
                    cmd: o.cmd.clone(),
                    name: o.name.clone(),
                    from: o.from.clone(),
                    cwd: kawoosh_systems::fs::abbreviate_home(&o.cwd),
                    why: o.why.clone(),
                    needs: o.needs,
                    detail: o.detail.clone(),
                }
            })
            .collect();
        rt.set_compile_offer(Some(Rc::new(snap)));
    }

    /// Where to ask the caret's server what can run (compile.md Decision
    /// 18): its buffer, the caret, and the server's name — when it is a
    /// file here whose server says it answers.
    fn runnables_at(&self) -> Option<(BufferId, usize, String)> {
        let v = self.focused_view()?;
        let buffer = self.ed.views[v].buffer;
        let path = self.ed.buffers[buffer].path.as_deref()?;
        if kawoosh_systems::fs::domain_of(path).is_some()
            || self.ed.settings.bool("compile.deduce") == Some(false)
            || !self.lsp_answers(buffer)
            || !self.caps_of(buffer).runnables
        {
            return None;
        }
        let server = self
            .lsp
            .holders
            .get(&buffer)
            .and_then(|c| c.first())
            .map(|c| kawoosh_systems::fs::basename(Path::new(c)).unwrap_or_else(|| c.clone()))
            .unwrap_or_else(|| "language server".into());
        Some((buffer, self.ed.views[v].sels.primary().head, server))
    }

    /// The server's runnables for the picker opened last (compile.md
    /// Decision 18): each a row under the server's name, its label the
    /// why, run where it says; added to the offer, and the picker read
    /// again if it is still the compile one. A row there already, where
    /// it runs, is not made twice.
    pub(crate) fn compile_runnables(
        &mut self,
        token: u64,
        result: Result<Vec<kawoosh_systems::lsp::Runnable>, String>,
    ) {
        let Some((asked, server)) = self.compile.asked.clone() else {
            return;
        };
        if asked != token {
            return;
        }
        self.compile.asked = None;
        let list = match result {
            Ok(list) => list,
            Err(e) => {
                log::debug!("runnables: {e}");
                return;
            }
        };
        let fallback = self.compile_dir();
        for r in list {
            let cmd = std::iter::once(r.program.as_str())
                .chain(r.args.iter().map(String::as_str))
                .map(kawoosh_systems::io::shell_quote)
                .collect::<Vec<_>>()
                .join(" ");
            let cwd = r.cwd.unwrap_or_else(|| fallback.clone());
            let why = if r.label == cmd {
                String::new()
            } else {
                r.label
            };
            let mut o = Offer::of(&cmd, cwd, &server, &why).at(By::Project, 3, 1);
            o.server = true;
            self.compile.runnables.push(o);
        }
        if !self.compile.merge_runnables() {
            return;
        }
        self.publish_offer();
        self.run_lua_source(
            "compile",
            "local s = kawoosh.picker.state(); if s and s.source == \"compile\" then kawoosh.picker.reload() end",
        );
    }

    /// The packages' rows the offer is short of — a walk landed since
    /// the picker opened — added, and the picker read again if it is
    /// still the compile one. A row there already, where it runs, stays
    /// where it is.
    fn offer_more(&mut self, packages: &[Deduced]) {
        let mut added = false;
        for d in packages {
            let o = self.deduced_offer(d.clone());
            if !self
                .compile
                .offer
                .iter()
                .any(|r| !r.withdrawn && r.cmd == o.cmd && r.cwd == o.cwd)
            {
                self.compile.offer.push(o);
                added = true;
            }
        }
        if !added {
            return;
        }
        self.publish_offer();
        self.run_lua_source(
            "compile",
            "local s = kawoosh.picker.state(); if s and s.source == \"compile\" then kawoosh.picker.reload() end",
        );
    }

    /// Row `n` (from 1) of the last `compile pick`, run where it said —
    /// a named one resolved then, its `%` the file then — or, when it
    /// wants arguments or `edit` asks, put in the prompt to finish
    /// (compile.md Decisions 6 and 7).
    pub fn compile_offered(&mut self, n: usize, edit: bool) {
        let Some(o) = n
            .checked_sub(1)
            .and_then(|i| self.compile.offer.get(i))
            .filter(|o| !o.withdrawn)
            .cloned()
        else {
            self.ed.message = format!("no compile command {n} on offer (:compile pick)");
            return;
        };
        // A chain's steps are no one line to finish (Decision 22); a
        // named one's prompt is its name.
        let direct = o.steps.len() == 1 && o.steps[0].argv.is_some();
        if edit && o.name.is_none() && !(o.chain.is_empty() && (o.steps.is_empty() || direct)) {
            self.ed.message = "a chain of steps: nothing to finish (r runs it again)".into();
            return;
        }
        let private = self.compile.offer_private || self.compile_origin_private();
        if edit || o.needs {
            let (line, caret) = o.prompt();
            self.open_compile_prompt(&line, caret, private, false);
            if direct && let Some(field) = self.ed.prompt_view() {
                self.compile.argv_prompt = Some(ArgvPrompt {
                    field,
                    step: o.steps[0].clone(),
                    by: o.by,
                });
            }
            return;
        }
        if !o.chain.is_empty() {
            self.submit_default(&o.chain, private);
            return;
        }
        match &o.line {
            Some(line) => self.run_compile_line(line, None, None, private),
            None if !o.steps.is_empty() => self.run_steps(o.steps, Some(o.by), private),
            None => self.run_steps(vec![Step::new(&o.cmd, o.cwd)], Some(o.by), private),
        }
    }

    /// `compile kill`: stops the command running here
    /// ([`Self::compile_here`]), and everything it started. Its exit reports it (`[killed]`), as any exit does.
    pub fn compile_kill(&mut self) {
        if let Some(buffer) = self.compile_here().map(|r| r.buffer)
            && let Some(run) = self.compile.runs.iter_mut().find(|r| r.buffer == buffer)
            && let Some(p) = &run.proc
        {
            run.cancelled = true;
            p.kill();
        } else {
            self.ed.message = "nothing compiling".into();
        }
    }

    /// `text` at the end of run buffer `id`, `paints` its colours as
    /// ranges of it.
    pub(crate) fn compile_append(
        &mut self,
        id: BufferId,
        text: &str,
        paints: Vec<(Range<usize>, String)>,
    ) {
        let Some(b) = self.ed.buffers.get_mut(id) else {
            return;
        };
        let len = b.len();
        b.replace(len..len, text);
        b.mark_saved();
        // Only its end moved: the paints before it stand as they are, at
        // the buffer's version, with nothing to carry through the edit.
        let version = b.version();
        if let Some(p) = self
            .scripting
            .paints
            .get_mut(&id)
            .and_then(|sets| sets.get_mut(PAINT))
        {
            p.version = version;
            p.spans.extend(
                paints
                    .into_iter()
                    .map(|(r, c)| (len + r.start..len + r.end, c)),
            );
        }
        // Views on the buffer follow the output while their caret is at
        // its end; one moved up to read a line stays there.
        let last = b.len();
        for v in self.ed.views.values_mut() {
            if v.buffer == id && v.sels.primary().head == len {
                v.sels = kawoosh_editor::Selections::single(Selection::point(last));
            }
        }
    }

    pub(crate) fn on_proc_msg(&mut self, msg: IoMsg) {
        match msg {
            IoMsg::ProcLine { id, line } => {
                let Some(run) = self.compile.runs.iter_mut().find(|r| r.proc_id == id) else {
                    return;
                };
                // The program's colours; a line it printed plain says
                // its `error` and `warning` in ours.
                use kawoosh_term::plain::Paint;
                let (text, printed) = run.plain.read(&line);
                let paints = if printed.is_empty() {
                    plain_paints(&text)
                } else {
                    let name = |p| match p {
                        Paint::Ansi(n) => format!("ansi:{n}"),
                        Paint::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
                        Paint::Dim => "dim".into(),
                    };
                    printed.into_iter().map(|(r, p)| (r, name(p))).collect()
                };
                let buffer = run.buffer;
                self.compile_append(buffer, &format!("{text}\n"), paints);
            }
            IoMsg::ProcStartFailed { id, error } => {
                let Some(run) = self.compile.runs.iter_mut().find(|r| r.proc_id == id) else {
                    return;
                };
                run.proc = None;
                let buffer = run.buffer;
                self.compile.passes.abort(buffer);
                let line = format!("cannot run: {error}");
                let paints = vec![(0..line.len(), "error".to_string())];
                self.compile_append(buffer, &format!("{line}\n"), paints);
                self.compile_not_run(buffer);
            }
            IoMsg::ProcExit { id, code } => {
                let Some(run) = self.compile.runs.iter_mut().find(|r| r.proc_id == id) else {
                    return;
                };
                if run.proc.take().is_none() {
                    return;
                }
                // A kill can race a successful exit. Never advance a
                // cancelled chain or publish its snapshot in that case.
                let code = if run.cancelled { None } else { code };
                run.output.end = self.ed.buffers.get(run.buffer).map_or(0, Buffer::len);
                let (buffer, mut cmd) = (run.buffer, run.cmd.clone());
                let all_took = took(run.chain_started.elapsed());
                let took = took(run.started.elapsed());
                let (chain, more) = (run.steps.len() > 1, run.at + 1 < run.steps.len());
                let step = run.steps[run.at].cmd.clone();
                let (mut status, paint) = match code {
                    Some(0) => (format!("finished in {took}"), "added"),
                    Some(c) => (format!("exited with {c} in {took}"), "error"),
                    None => (format!("killed after {took}"), "warning"),
                };
                let last = format!("[{status}]");
                let paints = vec![(1..1 + last.len(), paint.to_string())];
                let hint =
                    code.is_some_and(|c| c != 0) && self.compile.passes.has_checkpoint(buffer);
                let after_skips = chain && more;
                const REVIEW: &str = ":since-pass to review changes";
                let footer = if hint && !after_skips {
                    format!(" · {REVIEW}")
                } else {
                    String::new()
                };
                self.compile_append(buffer, &format!("\n{last}{footer}\n"), paints);
                // A chain goes on while its steps finish well (Decision
                // 22), and is said once, at its end.
                if chain {
                    if code == Some(0) && more {
                        self.compile_next(buffer);
                        return;
                    }
                    self.compile_not_run(buffer);
                    if hint && after_skips {
                        self.compile_append(buffer, &format!("{REVIEW}\n"), Vec::new());
                    }
                    if code == Some(0) {
                        status = format!("finished in {all_took}");
                    } else {
                        cmd = step;
                    }
                }
                self.compile.passes.finish(buffer, code);
                if code == Some(0) {
                    self.compile.passes.detach_passed(&mut self.ed, buffer);
                }
                // Asynchronous: the corner, not the command line. Which
                // one, when another still runs.
                let level = if code == Some(0) {
                    Level::Info
                } else {
                    Level::Warn
                };
                let text = if !self.ed.buffers[buffer].private
                    && (self.compile.running() || (chain && code != Some(0)))
                {
                    format!("{status}: {cmd}")
                } else {
                    status
                };
                // The pane with the keys shows the run: its last line
                // says the same, under the eyes — the log only
                // (compile.md Decision 13).
                let watched = self.compile_shown().is_some_and(|r| r.buffer == buffer);
                let mut note = Note::new(level, text).source("compile");
                if watched {
                    note = note.show(Show::Log);
                }
                self.notify_with(note);
            }
            _ => {}
        }
    }

    /// Enter and diagnostic stepping share the lookup. A step only
    /// accepts numbered locations, while Enter can also open bare paths.
    pub(crate) fn goto_location(&mut self, view: ViewId) -> bool {
        let buffer = self.ed.views[view].buffer;
        let ln = self.ed.buffers[buffer].line_of(self.ed.views[view].sels.primary().head);
        self.find_location(buffer, Some(ln), None, None, None)
    }

    /// Take a cheap snapshot so a host's stat (including any misses)
    /// and the rest of that search can run together off the frame.
    pub(crate) fn find_location(
        &mut self,
        buffer: BufferId,
        at: Option<usize>,
        forward: Option<bool>,
        link: Option<Vec<crate::links::Location>>,
        anchor: Option<String>,
    ) -> bool {
        use kawoosh_systems::fs;
        let origin = LocationOrigin {
            pane: self.layout.focused(),
            buffer,
            proc_id: self.compile.of(buffer).map(|r| r.proc_id),
        };
        if let Some(direction) = forward
            && let Some(queue) = &mut self.compile.stepping
            && queue.origin == origin
        {
            queue.pending.push_back(direction);
            return true;
        }
        let b = &self.ed.buffers[buffer];
        let snapshot = b.snapshot();
        let run = self.compile.of(buffer);
        let output_end = run.filter(|r| r.proc.is_none()).map(|r| r.output.end);
        let steps: Vec<_> = run
            .into_iter()
            .flat_map(|r| {
                r.begun.iter().zip(&r.steps).map(|(&ln, step)| {
                    let body = ln + 1 + step.cmd.matches('\n').count();
                    (ln..body, step.cwd.clone())
                })
            })
            .collect();
        let cwd = self.cwd.clone();
        let base = self.location_base(buffer).unwrap_or_else(|| cwd.clone());
        let output = !steps.is_empty() || self.terms.scrollbacks.contains_key(&buffer);
        let remote = if steps.is_empty() {
            fs::domain_of(&base).is_some()
        } else {
            steps.iter().any(|(_, dir)| fs::domain_of(dir).is_some())
        };
        // A direct jump, different pane or new build supersedes a pending walk.
        self.compile.stepping = None;
        self.compile.lookup += 1;
        let serial = self.compile.lookup;
        let lookup = move || {
            let count = snapshot.text.line_count();
            let lines: Box<dyn Iterator<Item = usize>> = match forward {
                Some(true) => Box::new(at.map_or(0, |n| n + 1)..count),
                Some(false) => Box::new((0..at.unwrap_or(count)).rev()),
                None => Box::new(at.into_iter()),
            };
            let mut found = None;
            for ln in lines {
                let Some(range) = snapshot.text.get_line_range(ln) else {
                    continue;
                };
                let step = steps.iter().rev().find(|(echo, _)| echo.start <= ln);
                if link.is_none()
                    && !steps.is_empty()
                    && (step.is_none_or(|(echo, _)| echo.contains(&ln))
                        || output_end.is_some_and(|end| range.start >= end))
                {
                    continue;
                }
                let text = snapshot.slice(range);
                let dir = step.map_or(&base, |(_, dir)| dir);
                fn domain(p: &Path) -> Option<&str> {
                    fs::domain_of(p).map(|(name, _)| name)
                }
                let fallback = output && dir != &cwd && domain(dir) == domain(&cwd);
                let resolve = |(path, line, col): (String, Option<usize>, Option<usize>)| {
                    let p = Path::new(&path);
                    let at_base = |base: &Path| {
                        let path = fs::join(base, p);
                        if link.is_some() {
                            let stat = fs::stat(&path).ok()?;
                            if stat.is_dir {
                                return Some(SourceLocation::Directory(path, stat));
                            }
                            if !stat.is_file {
                                return None;
                            }
                        } else if !fs::is_file(&path) {
                            return None;
                        }
                        Some(SourceLocation::File {
                            listing_line: ln,
                            path,
                            line,
                            col,
                        })
                    };
                    at_base(dir).or_else(|| {
                        if fallback && !fs::is_absolute(p) {
                            at_base(&cwd)
                        } else {
                            None
                        }
                    })
                };
                if let Some(target) = link.as_ref() {
                    found = target.iter().cloned().find_map(resolve);
                } else {
                    // Enter prefers a diagnostic to a bare path earlier
                    // in its message, but can still open a file by itself.
                    let locations = || crate::links::line_locations(&text);
                    found = locations()
                        .filter(|(_, line, _)| line.is_some())
                        .find_map(resolve);
                    if found.is_none() && forward.is_none() {
                        found = locations()
                            .filter(|(_, line, _)| line.is_none())
                            .find_map(resolve);
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            LocationResult {
                serial,
                origin,
                forward,
                found,
                anchor,
            }
        };
        if remote {
            if !self
                .io
                .try_run("compile location", move || IoMsg::App(Box::new(lookup())))
            {
                self.ed.message = "could not start location lookup".into();
                return false;
            }
            self.pending_jobs += 1;
            if forward.is_some() {
                self.compile.stepping = Some(StepQueue {
                    origin,
                    pending: VecDeque::new(),
                });
            }
            true
        } else {
            self.location_found(lookup())
        }
    }

    pub(crate) fn location_found(&mut self, result: LocationResult) -> bool {
        if result.serial != self.compile.lookup {
            return false;
        }
        let LocationOrigin {
            pane,
            buffer,
            proc_id,
        } = result.origin;
        let LocationResult { forward, found, .. } = result;
        let queue = self.compile.stepping.take();
        if pane != self.layout.focused()
            || !self.ed.buffers.contains_key(buffer)
            || self.compile.of(buffer).map(|r| r.proc_id) != proc_id
            || (forward.is_some() && self.locations.buffer != Some(buffer))
        {
            return false;
        }
        let hit = found.is_some();
        if let Some(SourceLocation::Directory(path, stat)) = found {
            let path = self.resolve(&path);
            kawoosh_systems::fs::remember_host_stat(&path, stat);
            self.open_link_path(&path, None, None, self.ed.buffers[buffer].private);
        } else if let Some(SourceLocation::File {
            listing_line: ln,
            path,
            line,
            col,
        }) = found
        {
            if forward.is_some() {
                let off = self.ed.buffers[buffer].line_start(ln);
                for v in self.ed.views.values_mut().filter(|v| v.buffer == buffer) {
                    v.sels = kawoosh_editor::Selections::single(Selection::point(off));
                }
            }
            // A remote step can finish between the bracket and q of
            // the next step, moving focus or replacing the source file.
            let prefix = queue.as_ref().and_then(|_| {
                self.ed
                    .take_normal_prefix(self.focused_view()?, &["[", "]"])
            });
            self.open_location(&path, line, col, Some((buffer, ln)), result.anchor);
            if let Some(key) = prefix
                && let Some(view) = self.focused_view()
            {
                self.ed.resume_normal_prefix(view, key);
            }
        } else {
            self.ed.message = match forward {
                Some(true) => "no more locations",
                Some(false) => "no earlier locations",
                None => "no location on this line",
            }
            .into();
        }
        // Even after a miss, a queued step in the other direction can succeed.
        if let Some(mut queue) = queue
            && let Some(direction) = queue.pending.pop_front()
        {
            self.error_step(direction);
            if let Some(next) = &mut self.compile.stepping {
                next.pending = queue.pending;
            }
        }
        hit
    }

    /// Opens a location in an editor pane other than the one showing
    /// `from` (the compile buffer stays visible), and remembers it (a
    /// `location` moment, memory.md round four) with the listing it
    /// came from and the line that named it.
    pub(crate) fn open_location(
        &mut self,
        path: &Path,
        line: Option<usize>,
        col: Option<usize>,
        from: Option<(BufferId, usize)>,
        anchor: Option<String>,
    ) {
        let (source, message) = match from {
            Some((b, ln)) => {
                // Both direct links and stepped diagnostics set the
                // origin for the next forward or backward jump.
                if self.locations.buffer == Some(b) {
                    self.locations.cursor_line = Some(ln);
                }
                let buf = &self.ed.buffers[b];
                // The listing's kind, not what it lists: `compile` of
                // `*compile: cargo build*`.
                let name = buf.name.trim_matches('*');
                let kind = name.split_once(": ").map_or(name, |(kind, _)| kind);
                (kind.to_string(), buf.line_text(ln))
            }
            None => ("location".to_string(), String::new()),
        };
        let private = from.is_some_and(|(id, _)| self.ed.buffers[id].private);
        if !private {
            self.note_location(path, line, &source, &message);
        }
        let from = from.map(|(b, _)| b);
        // A remote lookup already verified a regular file. Asking the
        // openers for a stat and a sample here would block the frame.
        let checked = from.is_some() && kawoosh_systems::fs::domain_of(path).is_some();
        let editor_elsewhere = |k: &Self, p: PaneId| matches!(k.view_of(p), Some(v) if Some(k.ed.views[v].buffer) != from);
        // The pane showing the file already, if one does: the place
        // asked for is in it, and no other pane loses what it shows
        // (compile.md Decision 13). Else the pane the list was opened
        // from, when the list has the keys (`grr`, then `<CR>`); else
        // the first other editor pane.
        let visible = self.layout.visible_panes();
        let open = self
            .ed
            .buffer_at(&self.resolve(path))
            .filter(|b| Some(*b) != from);
        let showing = |k: &Self, p: PaneId| matches!(k.view_of(p), Some(v) if Some(k.ed.views[v].buffer) == open);
        let other = visible
            .iter()
            .copied()
            .find(|p| showing(self, *p))
            .or_else(|| {
                self.layout
                    .came_from(self.layout.focused())
                    .filter(|p| visible.contains(p) && editor_elsewhere(self, *p))
            })
            .or_else(|| visible.iter().copied().find(|p| editor_elsewhere(self, *p)));
        if let Some(p) = other {
            self.layout.focus(p);
        } else {
            // Let plugins take the link before a split starts a second,
            // unmarked read of a file the plugin may even refuse.
            if !checked {
                // Default scratch openers normally replace their caller.
                // Keep the output here without preloading a refused file.
                let saved = self
                    .scripting
                    .preserve_opener
                    .replace(self.layout.focused());
                let handled = self.link_handled(path, line, col, private);
                self.scripting.preserve_opener = saved;
                if handled {
                    return;
                }
            }
            // Only the compile pane is open: split for the file.
            let Some(id) = self.buffer_for_link(path, private) else {
                if private {
                    text_buffer::wipe_string(&mut self.ed.message);
                    self.ed.message = "private link unavailable".into();
                }
                return;
            };
            let v = self.ed.add_view(id);
            self.layout.open(
                crate::layout::Content::Editor(v),
                crate::layout::Place::Column,
            );
        }
        if checked || other.is_none() {
            self.open_editor_file(path, line, col, private);
            self.mark_private_open(&self.resolve(path), private);
        } else {
            self.open_link_path(path, line, col, private);
        }
        if let Some(anchor) = anchor
            && let Some(v) = self.focused_view()
            && self.ed.buffer_at(&self.resolve(path)) == Some(self.ed.views[v].buffer)
        {
            self.place_anchor(anchor, private);
        }
    }

    /// `]q` / `[q`: the next or previous line of the locations buffer
    /// (`*compile*`, `*references*`) naming a location, opened.
    pub(crate) fn error_step(&mut self, forward: bool) {
        if self
            .locations
            .buffer
            .is_some_and(|b| self.is_list(b) && self.ed.buffers.contains_key(b))
        {
            self.list_step(forward);
            return;
        }
        let Some(buffer) = self
            .locations
            .buffer
            .filter(|b| self.ed.buffers.contains_key(*b))
        else {
            self.ed.message = "no locations (:compile CMD, or gr)".into();
            return;
        };
        self.find_location(
            buffer,
            self.locations.cursor_line,
            Some(forward),
            None,
            None,
        );
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        // `:compile LINE`: a name of `compile.commands` with arguments
        // after it, or a command, `%` the caret's file (compile.md
        // Decision 7). Bare, `compile.default` — the line a
        // `.kawoosh/settings.lua` is there to set — else the last
        // compiled here, else what its files offer first (Decision 2).
        cmd(
            Spec::new("compile")
                .alias(&["c", "make"])
                .args(Args::rest(&[ArgKind::Text]))
                .query("say what a bare :compile would run")
                .doc("run NAME [ARGS] (compile.commands) or CMD, `%` the file — bare, compile.default, the last run here, what the project's files offer — into its *compile* buffer (one a command and directory), the keys there"),
            |k, ctx| {
                if !ctx.args.is_empty() {
                    k.compile_submitted(&ctx.args.join(" "), None, ctx.submission);
                    return;
                }
                let bare = k.bare_compile();
                if ctx.query() {
                    k.ed.message = match bare {
                        Bare::Default(lines) => {
                            let c = lines.join(", ");
                            match k.default_line(&lines) {
                                Ok(Line::Run(cmd, _)) if cmd != c => {
                                    format!("compile.default = {c}: {cmd}")
                                }
                                Ok(Line::Chain(steps)) => {
                                    format!("compile.default = {c}: {}", chain_cmd(&steps))
                                }
                                Ok(Line::Finish(name)) => {
                                    format!("compile.default = {c}: asks for {name}'s arguments")
                                }
                                Err(e) => format!("compile.default = {c}: {e}"),
                                _ => format!("compile.default = {c}"),
                            }
                        }
                        Bare::Again(steps) => format!(
                            "{} (again: compile.default is not set)",
                            chain_cmd(&steps)
                        ),
                        Bare::Deduced(d) => format!("{} ({})", d.cmd, k.compile_from(&d.file)),
                        Bare::Nothing => NOTHING.into(),
                    };
                    return;
                }
                k.compile_bare(bare, ctx.submission);
            },
        ),
        // `<leader>c.` — `.` for here, as `<C-w>.` is a terminal here:
        // the line run where the pane in front is rather than where its
        // kind says; bare, the prompt open on it to say which line
        // (Decision 25, amended).
        cmd(
            Spec::new("compile here")
                .alias(&["ch"])
                .args(Args::rest(&[ArgKind::Text]))
                .doc("`:compile LINE` run where the pane in front is (`<leader>c.`): the file's directory, the listing's, the shell's, a *compile* buffer's run's; bare, the prompt open on `:compile here `"),
            |k, ctx| {
                if ctx.args.is_empty() {
                    let line = "compile here ";
                    k.compile_prompt(line, line.len());
                } else {
                    let here = k.compile_here_dir();
                    k.compile_submitted(&ctx.args.join(" "), Some(&here), ctx.submission);
                }
            },
        ),
        // The project's commands as a picker (compile.md Decision 3);
        // `compile pick N` runs the Nth offered.
        cmd(
            Spec::new("compile pick")
                .args(Args::new(&[ArgKind::Text]))
                .doc("what the project can compile — compile.default, compile.commands, the recent runs, its files' commands — in a picker"),
            |k, ctx| match ctx.args.first().and_then(|a| a.parse::<usize>().ok()) {
                Some(n) => k.compile_offered(n, false),
                None => k.offer_compile(),
            },
        ),
        // `<C-e>` on the picker's row: its command in the prompt, the
        // caret where arguments go, to finish before it runs.
        cmd(
            Spec::new("compile edit")
                .args(Args::new(&[ArgKind::Text]))
                .doc("command N of the last compile pick in the prompt, to add arguments before it runs"),
            |k, ctx| match ctx.args.first().and_then(|a| a.parse::<usize>().ok()) {
                Some(n) => k.compile_offered(n, true),
                None => k.ed.message = "compile edit N: the Nth of :compile pick".into(),
            },
        ),
        // `r` in `*compile*` (emacs's `g` in `*compilation*`): what it
        // shows run again, stopped first if it still runs.
        cmd(
            Spec::new("compile again")
                .doc("the command a *compile* buffer shows — else the last started — run again where it ran (`r` there)"),
            |k, _| match k.compile_here().map(|r| r.steps.clone()) {
                Some(steps) => k.run_steps(steps,None,k.compile_origin_private()),
                None => k.ed.message = "compile again: nothing compiled yet".into(),
            },
        ),
        // `<C-c>` in `*compile*` while it runs (emacs's `C-c C-k`);
        // elsewhere, or once it is done, the key is `normal`'s.
        cmd(
            Spec::new("compile kill")
                .when(&["compiling"])
                .doc("stop the compile running here — else the last started — and what it started"),
            |k, _| k.compile_kill(),
        ),
        cmd(
            Spec::new("since-pass")
                .doc("after a failed compile, edit changes since this command last passed, with reported locations first"),
            |k, _| k.since_pass(),
        ),
        cmd(
            Spec::new("goto location").doc("open the path:line under the caret"),
            |k, ctx| {
                if let Some(v) = k.view_arg(ctx) {
                    k.goto_location(v);
                }
            },
        ),
        cmd(
            Spec::new("error next")
                .alias(&["cn", "cnext"])
                .doc("the next location in the compile output or the references"),
            |k, _| k.error_step(true),
        ),
        cmd(
            Spec::new("error prev")
                .alias(&["cp", "cprev", "cprevious"])
                .doc("the previous location in the compile output or the references"),
            |k, _| k.error_step(false),
        ),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn refreshing_discovery_keeps_runnables_and_the_earliest_tier_in_one_slot() {
        let mut compile = Compile::default();
        let mut server =
            Offer::of("cargo test", ".".into(), "server", "test").at(By::Project, 3, 1);
        server.server = true;
        let user = Offer::of("cargo test", ".".into(), "user", "").at(By::User, 2, 0);
        compile.offer.push(user.clone());
        compile.runnables.push(server.clone());
        assert!(!compile.merge_runnables());
        compile.refresh_rows(vec![]);
        assert_eq!(compile.offer, [server]);
        compile.refresh_rows(vec![user.clone()]);
        assert_eq!(compile.offer, [user]);
        assert_eq!(compile.shown(), [0]);
    }

    #[test]
    fn a_completer_s_name_is_a_name_or_nothing_is_run() {
        for ok in ["targets", "nu-complete git branches", "my_files2"] {
            assert!(nu_command_name(ok), "{ok}");
        }
        for bad in [
            "",
            "x; touch pwned",
            "x | rm",
            "(rm)",
            "a  b",
            "$env.X",
            "x\nrm",
            "'q'",
        ] {
            assert!(!nu_command_name(bad), "{bad:?}");
        }
    }

    use super::*;

    fn painted(line: &str) -> Vec<(&str, String)> {
        plain_paints(line)
            .into_iter()
            .map(|(r, p)| (&line[r], p))
            .collect()
    }

    #[test]
    fn a_plain_line_is_painted_as_the_compilers_paint_theirs() {
        let s = |v: &[(&'static str, &str)]| -> Vec<(&'static str, String)> {
            v.iter().map(|(a, b)| (*a, b.to_string())).collect()
        };
        // clang's and gcc's, which print plain on a pipe.
        assert_eq!(
            painted("b.c:3:22: error: use of undeclared identifier 'x'"),
            s(&[
                ("b.c:3:22", "bold"),
                ("error", "bold error"),
                ("use of undeclared identifier 'x'", "bold"),
            ])
        );
        assert_eq!(
            painted("b.c:2:11: note: passing argument to parameter 'a' here"),
            s(&[("b.c:2:11", "bold"), ("note", "bold ansi:6")])
        );
        assert_eq!(
            painted("      |                     ^~~"),
            s(&[("^~~", "bold ansi:2")])
        );
        assert_eq!(painted("    ^~~~~ ~~~"), s(&[("^~~~~ ~~~", "bold ansi:2")]));
        assert_eq!(painted("    3 | int main(){ return x; }"), s(&[]));
        assert_eq!(painted("  |  ----- a table"), s(&[]), "no caret, no marks");
        // rustc's and tsc's codes, as before.
        assert_eq!(
            painted("error[E0308]: mismatched types"),
            s(&[("error", "bold error"), ("mismatched types", "bold")])
        );
        assert_eq!(
            painted("src/a.ts(3,5): error TS2322: Type"),
            s(&[
                ("src/a.ts(3,5)", "bold"),
                ("error", "bold error"),
                ("Type", "bold")
            ])
        );
        // go: its locations, and its tests' verdicts.
        assert_eq!(
            painted("./main.go:3:30: undefined: x"),
            s(&[("./main.go:3:30", "bold")])
        );
        assert_eq!(
            painted("--- FAIL: TestA (0.00s)"),
            s(&[("--- FAIL", "error")])
        );
        assert_eq!(
            painted("    --- PASS: TestB (0.00s)"),
            s(&[("--- PASS", "added")])
        );
        assert_eq!(painted("FAIL"), s(&[("FAIL", "error")]));
        assert_eq!(painted("FAIL\tex\t0.217s"), s(&[("FAIL", "error")]));
        assert_eq!(painted("ok  \tex\t0.2s"), s(&[("ok", "added")]));
        // Prose is not a verdict, nor a word inside another one.
        assert_eq!(painted("ok, so the errors: none"), s(&[]));
        assert_eq!(painted("no warnings: 3 terrors:"), s(&[]));
        assert_eq!(painted("see src/a.rs for more"), s(&[]));
    }

    #[test]
    fn a_line_s_runs_count_half_after_a_week() {
        let line = |runs, at| Recent {
            cmd: "make".into(),
            cwd: PathBuf::from("/p"),
            steps: Vec::new(),
            by: None,
            runs,
            at,
        };
        let week = HALF_LIFE as i64;
        assert_eq!(line(4.0, Some(0)).score(0), 4.0);
        assert_eq!(line(4.0, Some(0)).score(week), 2.0);
        assert_eq!(line(4.0, Some(0)).score(2 * week), 1.0);
        // Run three times a week ago outweighs once today.
        assert!(line(3.0, Some(0)).score(week) > line(1.0, Some(week)).score(week));
        // Kept before the memory said when: as it is.
        assert_eq!(line(1.0, None).score(week), 1.0);
        let json = line(2.5, Some(7)).json();
        assert_eq!(
            (json["runs"].as_f64(), json["at"].as_i64()),
            (Some(2.5), Some(7))
        );
    }

    #[test]
    fn npm_s_scripts_take_their_arguments_past_dashes() {
        assert_eq!(
            with_args("npm run pw", "e2e/a.spec.ts"),
            "npm run pw -- e2e/a.spec.ts"
        );
        assert_eq!(
            with_args("npm run pw -- --ui", "e2e"),
            "npm run pw -- --ui e2e"
        );
        assert_eq!(with_args("npm run pw", "-- e2e"), "npm run pw -- e2e");
        assert_eq!(
            with_args("yarn pw", "e2e/a.spec.ts"),
            "yarn pw e2e/a.spec.ts"
        );
        assert_eq!(with_args("npm run pw", "  "), "npm run pw");
        let o = Offer::of("npm run pw", PathBuf::new(), "package.json", "");
        assert_eq!(o.prompt(), ("compile npm run pw -- ".to_string(), 22));
        let o = Offer::of("yarn run pw", PathBuf::new(), "package.json", "");
        assert_eq!(o.prompt(), ("compile yarn run pw ".to_string(), 20));
        let mut o = Offer::of(
            "nu -c 'use build.nu; build x'",
            PathBuf::new(),
            "build.nu",
            "",
        );
        o.args_at = o.cmd.len() - 1;
        let (line, caret) = o.prompt();
        assert_eq!(line, "compile nu -c 'use build.nu; build x '");
        assert_eq!(&line[caret..], "'");
    }
}
