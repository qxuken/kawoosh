//! Formatters (docs/design/formatters.md): a program that reads a
//! buffer's text on stdin and writes it formatted — prettier, biome,
//! stylua, gofmt, … — defined as data under `format.NAME`, chosen for a
//! buffer by its `formatter` setting (`auto`: the one whose config is
//! nearest, then one that always runs, then its language server), run
//! off the frame with a timeout, its answer put in as a line diff at
//! the version sent (`Editor::replace_diffed`). `indent` is a formatter
//! too, not a program: the lines put where the syntax says
//! (docs/design/indent.md), nothing else touched — `auto`'s last resort,
//! for a language nothing else formats.
//!
//! `:format` formats the focused buffer, `:format NAME` with that one,
//! `:format selection` the selection (a formatter's `range`), `:format?`
//! says which one and why.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kawoosh_doc::{BufferId, Version};
use kawoosh_editor::disk::{WriteTarget, Written};
use kawoosh_editor::{AfterWrite, ArgKind, Args, Effect, Setting, Spec};
use kawoosh_systems::filter::Failure;
use kawoosh_systems::io::IoMsg;
use kawoosh_systems::lsp::{Cmd, FormatRequest, TextEdit};
use kawoosh_systems::project_env::Environment;
use kawoosh_systems::servers::Package;

use crate::Kawoosh;
use crate::commands::{ShellCommand, cmd};
use crate::installers::Transfer;
use crate::suggestions::Suggestion;

/// A formatter's timeout when its def says none.
pub const TIMEOUT: Duration = Duration::from_millis(5000);

/// When a formatter formats a buffer it was not named for.
#[derive(Clone, Debug, PartialEq)]
pub enum When {
    Always,
    Never,
    /// The files that say a project uses it, found from the buffer's
    /// directory up: a name, or `FILE:KEY` for a key in it.
    Files(Vec<String>),
}

/// One `format.NAME`.
#[derive(Clone, Debug, PartialEq)]
pub struct Formatter {
    pub name: String,
    pub cmd: String,
    pub args: Vec<String>,
    pub languages: Vec<String>,
    pub when: When,
    /// `node_modules/.bin/CMD` from the buffer up, before the `PATH`.
    pub node: bool,
    /// The args that format a range, added to `args`.
    pub range: Option<Vec<String>>,
    /// A snippet per language whose formatting says the indent.
    pub probe: BTreeMap<String, String>,
    pub timeout: Duration,
    pub enabled: bool,
    /// A Lua `run` formats in its place (`kawoosh.formatter`).
    pub lua: bool,
    /// How it installs (formatter-installs.md): `None` for no way
    /// known, an error for an `install` that does not read.
    pub install: Option<Result<Install, String>>,
}

pub use crate::lsp_rules::Install;

fn install_of(v: &Setting) -> Option<Result<Install, String>> {
    match Install::parse(v) {
        Ok(Install::Shell { line, .. }) if line.is_empty() => None,
        recipe => Some(recipe),
    }
}

impl Formatter {
    /// The def at `format.NAME`, or `None` for one with no `cmd`.
    pub fn from_setting(name: &str, t: &Setting) -> Option<Self> {
        let strs = |k: &str| -> Vec<String> {
            match t.get(k) {
                Some(Setting::List(l)) => l
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect(),
                Some(Setting::Str(s)) => vec![s.clone()],
                _ => Vec::new(),
            }
        };
        let lua = t.get("run").and_then(Setting::as_str) == Some("lua");
        let cmd = match t.get("cmd").and_then(Setting::as_str) {
            Some(c) => c.to_string(),
            None if lua => "lua".to_string(),
            None => return None,
        };
        let when = match t.get("when") {
            Some(Setting::Str(s)) if s == "always" => When::Always,
            Some(Setting::Str(s)) if s == "never" => When::Never,
            Some(_) => When::Files(strs("when")),
            None => When::Never,
        };
        let probe = match t.get("probe") {
            Some(Setting::Table(p)) => p
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect(),
            _ => BTreeMap::new(),
        };
        Some(Self {
            name: name.to_string(),
            cmd,
            args: strs("args"),
            languages: strs("languages"),
            when,
            node: t.get("node").and_then(Setting::as_bool).unwrap_or(false),
            range: t.get("range").is_some().then(|| strs("range")),
            probe,
            timeout: t
                .get("timeout_ms")
                .and_then(Setting::as_int)
                .filter(|n| *n > 0)
                .map(|n| Duration::from_millis(n as u64))
                .unwrap_or(TIMEOUT),
            enabled: t.get("enabled").and_then(Setting::as_bool).unwrap_or(true),
            lua,
            install: t.get("install").and_then(install_of),
        })
    }

    /// The package kawoosh installs it from, when it says one.
    pub fn package(&self) -> Option<&Package> {
        match &self.install {
            Some(Ok(Install::Package(p))) => Some(p),
            _ => None,
        }
    }

    /// What a "not found" adds: how to install it, when there is a way.
    fn install_hint(&self) -> String {
        match &self.install {
            Some(Ok(_)) => format!("; :format install {}", self.name),
            _ => String::new(),
        }
    }

    fn formats(&self, language: &str) -> bool {
        self.languages.iter().any(|l| l == language)
    }
}

/// What formats a buffer, and why.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Tool(Box<Picked>),
    Lsp(String),
    /// The syntax's indentation (`indent`), and why.
    Indent(String),
    None(String),
}

/// A formatter picked for a buffer: the program found, where it runs,
/// the config that chose it.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub def: Formatter,
    /// The `when` file found, if one was.
    pub config: Option<PathBuf>,
    /// The program: the project's own (`node_modules/.bin`), the one
    /// kawoosh installed, or the name for the `PATH`.
    pub program: String,
    /// Whether the program is the project's own.
    pub own: bool,
    /// Resolved from the shared package directory.
    managed: bool,
    /// Where it runs: the config's directory, else the buffer's.
    pub cwd: PathBuf,
    pub why: String,
    /// This candidate won provisionally while its PATH was resolving.
    /// Reselect before launch even if the worker has since answered.
    pending: bool,
}

impl Picked {
    /// Whether what runs is code from the repository — its own binary,
    /// or a config that is code (formatters.md Decision 5).
    pub fn is_projects_code(&self) -> bool {
        self.own
            || self.config.as_deref().is_some_and(|c| {
                matches!(
                    c.extension().and_then(|e| e.to_str()),
                    Some("js" | "cjs" | "mjs" | "ts" | "cts" | "mts")
                )
            })
    }
}

/// What a run is for, once its answer lands.
#[derive(Clone, Debug)]
pub(crate) enum Then {
    /// Put in the buffer, and said.
    Apply,
    /// Put in, then the buffer written (formatters.md Decision 4).
    Write(PendingWrite),
    /// Its indent read (Decision 6), kept under the key.
    Probe(ProbeKey),
}

/// A probe's answer is kept per formatter, the directory it runs in,
/// the config that chose it and the language (Decision 6).
pub type ProbeKey = (String, PathBuf, Option<PathBuf>, String);

/// A buffer's probe as worked out, and what from: the buffer's path and
/// language, and its `formatter` setting — with the `format` defs and
/// the formats allowed, which empty every one when they move, all that
/// `probe_key` reads but the files.
struct Probed {
    dependencies: Vec<PathBuf>,
    fallback: Option<(bool, bool)>,
    path: PathBuf,
    language: std::sync::Arc<str>,
    formatter: Option<Setting>,
    key: Option<ProbeKey>,
    target: Option<FormatterTarget>,
}

/// Cached alongside the indent probe so drawing a suggestion never
/// walks parent directories or resolves the project's PATH.
#[derive(Clone, PartialEq)]
pub(crate) struct FormatterTarget {
    pub name: String,
    pub command: String,
    pub install: Install,
    pub missing: bool,
}

/// What a probe said.
#[derive(Clone, Debug, PartialEq)]
enum Probe {
    Running,
    /// The settings its answer makes: `expandtab`, and for spaces
    /// `shiftwidth` and `tabstop`.
    Indent(Setting),
    /// Why it said nothing.
    Nothing(String),
}

/// The indent a formatted probe shows: its first indented line's.
fn indent_of(text: &str) -> Probe {
    for line in text.lines() {
        if line.starts_with('\t') {
            let mut t = Setting::table();
            t.set("expandtab", Setting::Bool(false));
            return Probe::Indent(t);
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if n > 0 && n < line.len() {
            let mut t = Setting::table();
            t.set("expandtab", Setting::Bool(true));
            t.set("shiftwidth", Setting::Int(n as i64));
            t.set("tabstop", Setting::Int(n as i64));
            return Probe::Indent(t);
        }
    }
    Probe::Nothing("its answer has no indented line".into())
}

/// A save waiting on its format (Decision 4): the buffer, and the
/// batch — one `:w`, `:wa`, `:wqa` — it is part of.
#[derive(Clone, Debug)]
pub struct PendingWrite {
    target: WriteTarget,
    batch: u64,
}

/// The worker returns the exact tree it wrote, including when the editor has moved on.
pub(crate) struct SavedSnapshot {
    write: PendingWrite,
    text: text_buffer::Buffer,
    result: std::io::Result<Option<kawoosh_doc::Stamp>>,
    formatted: String,
}

/// One save's pending buffers and what follows when they are all written.
struct Batch {
    origin: Option<BufferId>,
    reply: Option<crossbeam_channel::Sender<String>>,
    pane: crate::layout::PaneId,
    remaining: std::collections::HashSet<BufferId>,
    after: AfterWrite,
    /// Includes results from sources written before the workers started.
    writes: Written,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Lsp,
    Lua,
    Process,
}

enum Output {
    Text(String),
    Edits(Vec<TextEdit>),
}

struct Job {
    request: FormatRequest,
    backend: Backend,
    path: Option<PathBuf>,
    name: String,
    then: Then,
}

/// Selection inputs belong to the request's buffer/project, even if a
/// different project's settings are loaded while its environment is pending.
struct Selection {
    language: String,
    wanted: Vec<String>,
    remote: bool,
    dir: Option<PathBuf>,
    path: Option<PathBuf>,
    all: Vec<Formatter>,
    lsp: Option<Choice>,
    lsp_named_errors: Vec<String>,
    lsp_auto_errors: Vec<String>,
    indents: bool,
    indent_unit: kawoosh_editor::IndentUnit,
    expandtab: bool,
    deadline: Option<std::time::Instant>,
}

struct WaitingFormat {
    buffer: BufferId,
    version: Version,
    path: Option<PathBuf>,
    selection: Selection,
    range: Option<std::ops::Range<usize>>,
    then: Then,
}

struct EnvironmentAnswer {
    generation: u64,
    at: std::time::Instant,
    value: Option<Environment>,
}

#[derive(Default)]
struct Environments {
    entries: HashMap<PathBuf, EnvironmentAnswer>,
    revision: u64,
}

impl FormatState {
    fn token(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// The formatter runs in flight.
#[derive(Default)]
pub struct FormatState {
    pub(crate) log: crate::transfer_log::TransferLog,
    /// The allows asked for this run, so a save does not ask again.
    asked: std::collections::HashSet<String>,
    next: u64,
    jobs: HashMap<u64, Job>,
    probe_environments: HashMap<u64, (u64, u64)>,
    waiting: Vec<WaitingFormat>,
    deadline_alarm: Option<kawoosh_systems::Alarm>,
    environments: Arc<Mutex<Environments>>,
    environment_seen: (u64, u64),
    batches: HashMap<u64, Batch>,
    /// The probes' answers (Decision 6).
    probes: HashMap<ProbeKey, Probe>,
    /// Each buffer's probe, with what it was worked out from.
    probed: HashMap<BufferId, Probed>,
    /// Configs and local executables, including absent candidates.
    pub watched: Vec<PathBuf>,
    /// The `format` table the answers were had under: a def changed
    /// (its args) asks again.
    defs_seen: Option<Setting>,
    /// How many times a buffer's probe was worked out (`probe_key`):
    /// what a test reads to see it is not done for nothing.
    worked_out: u64,
    /// The settings' version the defs and the buffers' `formatter` were
    /// last looked at under.
    settings_seen: Option<u64>,
}

/// The formatters the settings define, by name.
pub fn defs(settings: &kawoosh_editor::Settings) -> Vec<Formatter> {
    match settings.get("format") {
        Some(Setting::Table(t)) => t
            .iter()
            .filter_map(|(name, def)| Formatter::from_setting(name, def))
            .collect(),
        _ => Vec::new(),
    }
}

/// The nearest `when` file for `def` from `dir` up, and how deep its
/// directory is.
fn find_config(def: &Formatter, dir: &Path) -> Option<PathBuf> {
    find_config_tracking(def, dir, &mut |_| {})
}

fn find_config_tracking(
    def: &Formatter,
    dir: &Path,
    visit: &mut dyn FnMut(&Path),
) -> Option<PathBuf> {
    let When::Files(files) = &def.when else {
        return None;
    };
    for d in dir.ancestors() {
        for f in files {
            let (name, key) = match f.split_once(':') {
                Some((n, k)) => (n, Some(k)),
                None => (f.as_str(), None),
            };
            let p = d.join(name);
            visit(&p);
            if !p.is_file() {
                continue;
            }
            match key {
                None => return Some(p),
                Some(k) if has_key(&p, k) => return Some(p),
                Some(_) => {}
            }
        }
    }
    None
}

/// Whether the file at `path` has `key`: a JSON file's dotted key, a
/// TOML file's table (`tool.ruff`).
fn has_key(path: &Path, key: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    if path.extension().is_some_and(|e| e == "toml") {
        return text.lines().any(|l| {
            let l = l.trim();
            l.starts_with(&format!("[{key}]")) || l.starts_with(&format!("[{key}."))
        });
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let mut cur = &v;
    for k in key.split('.') {
        match cur.get(k) {
            Some(n) => cur = n,
            None => return false,
        }
    }
    true
}

/// The project's own `node_modules/.bin/CMD` from `dir` up.
fn node_bin(cmd: &str, dir: &Path, visit: &mut dyn FnMut(&Path)) -> Option<PathBuf> {
    dir.ancestors().find_map(|d| {
        let bin = d.join("node_modules").join(".bin");
        let names: &[String] = if cfg!(windows) {
            &[format!("{cmd}.cmd"), cmd.to_string()]
        } else {
            &[cmd.to_string()]
        };
        names.iter().map(|n| bin.join(n)).find(|p| {
            visit(p);
            p.is_file()
        })
    })
}

/// `def` made ready for a buffer at `path` in `dir`: its program the
/// project's own (`node`), else the one kawoosh installed
/// (formatter-installs.md), else its command for the `PATH`.
fn pick(
    def: &Formatter,
    dir: &Path,
    config: Option<PathBuf>,
    why: String,
    visit: &mut dyn FnMut(&Path),
) -> Picked {
    let own = def.node.then(|| node_bin(&def.cmd, dir, visit)).flatten();
    let installed = if own.is_none() && !def.lua {
        kawoosh_systems::servers::find_for(&def.cmd, def.package())
    } else {
        None
    };
    let cwd = config
        .as_deref()
        .and_then(Path::parent)
        .unwrap_or(dir)
        .to_path_buf();
    // A relative path (`./scripts/fmt.sh`) is from where it runs, not
    // the editor's own directory: made whole, so the check that it is
    // there and the run agree.
    let cmd = Path::new(&def.cmd);
    let program = if cmd.is_relative() && cmd.components().count() > 1 {
        let rest = cmd
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir));
        cwd.join(rest.collect::<PathBuf>()).display().to_string()
    } else {
        def.cmd.clone()
    };
    if let Some(path) = installed.as_deref() {
        visit(path);
    } else if own.is_none() && Path::new(&program).is_absolute() {
        visit(Path::new(&program));
    }
    Picked {
        def: def.clone(),
        program: own
            .as_ref()
            .or(installed.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or(program),
        own: own.is_some(),
        managed: installed.is_some(),
        cwd,
        config,
        why,
        pending: false,
    }
}

/// `args` with the placeholders filled: `{path}`, and a range's
/// `{start}` `{end}` `{length}` (bytes) and `{start_utf16}`
/// `{end_utf16}`.
fn fill(
    args: &[String],
    path: &Path,
    text: &str,
    range: Option<&std::ops::Range<usize>>,
) -> Vec<String> {
    let utf16 = |at: usize| text[..at.min(text.len())].encode_utf16().count();
    args.iter()
        .map(|a| {
            let mut a = a.replace("{path}", &path.display().to_string());
            if let Some(r) = range {
                a = a
                    .replace("{start_utf16}", &utf16(r.start).to_string())
                    .replace("{end_utf16}", &utf16(r.end).to_string())
                    .replace("{start}", &r.start.to_string())
                    .replace("{end}", &r.end.to_string())
                    .replace("{length}", &(r.end - r.start).to_string());
            }
            a
        })
        .collect()
}

impl Kawoosh {
    /// Availability never starts a provider on the window thread. Its
    /// worker wakes the window once the scoped PATH can be inspected.
    fn formatter_environment(&self, cwd: &Path) -> Option<Environment> {
        let registry = &self.io.environments;
        if !registry.available(cwd) {
            return Some(Vec::new());
        }
        let generation = registry.generation();
        let mut cache = self
            .format
            .environments
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(answer) = cache.entries.get(cwd)
            && answer.generation == generation
            && (answer.value.is_none() || answer.at.elapsed() < Duration::from_secs(5))
        {
            return answer.value.clone();
        }
        if cache.entries.len() >= 64 && !cache.entries.contains_key(cwd) {
            // An in-flight answer is never removed: removing it would
            // allow a second request for that same provider/directory.
            let old = cache
                .entries
                .iter()
                .find(|(_, e)| e.value.is_some())
                .map(|(d, _)| d.clone());
            cache.entries.remove(&old?);
        }
        let started = std::time::Instant::now();
        cache.entries.insert(
            cwd.to_path_buf(),
            EnvironmentAnswer {
                generation,
                at: started,
                value: None,
            },
        );
        drop(cache);
        let registry = registry.clone();
        let cache = self.format.environments.clone();
        let cwd = cwd.to_path_buf();
        self.io.run("formatter environment", move || {
            let value = registry.resolve(&cwd);
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if registry.generation() == generation
                && let Some(answer) = cache.entries.get_mut(&cwd)
                && answer.generation == generation
                && answer.at == started
            {
                answer.value = Some(value);
                answer.at = std::time::Instant::now();
                cache.revision = cache.revision.wrapping_add(1);
            }
            // The result lives in the formatter's cache. App messages
            // with no typed consumer still drain and wake the window.
            IoMsg::App(Box::new(()))
        });
        None
    }

    fn formatter_candidate(&self, picked: &mut Picked) -> bool {
        if picked.def.lua {
            return true;
        }
        let environment = self.formatter_environment(&picked.cwd);
        picked.pending = environment.is_none();
        environment.is_none_or(|env| {
            kawoosh_systems::filter::find_in_env(&picked.program, Some(&picked.cwd), &env)
                != Some(None)
        })
    }

    /// What formats buffer `id`: `named`, else its `formatter` setting
    /// (formatters.md Decision 2).
    pub fn formatter_for(&self, id: BufferId, named: Option<&str>) -> Choice {
        match self.formatter_selection(id, named, None) {
            Ok(selection) => self.choose_formatter(&selection),
            Err(choice) => choice,
        }
    }

    fn formatter_selection(
        &self,
        id: BufferId,
        named: Option<&str>,
        destination: Option<&Path>,
    ) -> Result<Selection, Choice> {
        let Some(b) = self.ed.buffers.get(id) else {
            return Err(Choice::None("no buffer".into()));
        };
        let language = b.language.to_string();
        if b.private {
            return Err(Choice::None(
                "a private buffer is not sent to a formatter".into(),
            ));
        }
        let wanted: Vec<String> = match named {
            Some(n) => vec![n.to_string()],
            None => match self.ed.setting_in(id, "formatter") {
                Some(Setting::List(l)) => l
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect(),
                Some(Setting::Str(s)) => vec![s.clone()],
                _ => vec!["auto".into()],
            },
        };
        let target = destination.or(b.path.as_deref());
        let remote = target.is_some_and(|p| kawoosh_systems::fs::domain_of(p).is_some());
        let path = target.map(|p| crate::editorconfig::absolute(p, &self.cwd));
        let dir = path
            .as_deref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let all = defs(&self.ed.settings);
        // `named`: `lsp` asked for by name, where no server at all is
        // worth saying; `auto` says only one down.
        let lsp = |skipped: &mut Vec<String>, named: bool| {
            if self.lsp.detached.contains(&id) {
                if named {
                    skipped.push(crate::lsp::DETACHED.into());
                }
            } else if !self.lsp_serves_buffer(id) {
                if named {
                    skipped.push(self.lsp_absent(&language));
                } else if let Some(why) = self.lsp_down(&language) {
                    skipped.push(why);
                }
            } else if !self.caps_of(id).format {
                skipped.push(format!("the {language} server does not do formatting"));
            } else {
                return Some(Choice::Lsp(format!("the {language} server")));
            }
            None
        };
        let indents = self.indent_trees.serves(id, &language);
        let mut lsp_named_errors = Vec::new();
        let mut lsp_auto_errors = Vec::new();
        let lsp_choice = lsp(&mut lsp_named_errors, true);
        lsp(&mut lsp_auto_errors, false);
        Ok(Selection {
            language,
            wanted,
            remote,
            dir,
            path,
            all,
            lsp: lsp_choice,
            lsp_named_errors,
            lsp_auto_errors,
            indents,
            indent_unit: self.ed.indent_unit(id),
            expandtab: self.ed.expandtab_in(id),
            deadline: None,
        })
    }

    fn choose_formatter(&self, selection: &Selection) -> Choice {
        self.choose_tracking_missing(selection, &mut None, &mut |_| {})
    }

    fn choose_tracking_missing<'a>(
        &self,
        selection: &'a Selection,
        missing: &mut Option<&'a Formatter>,
        visit: &mut dyn FnMut(&Path),
    ) -> Choice {
        let Selection {
            language,
            wanted,
            remote,
            dir,
            all,
            indents,
            ..
        } = selection;
        let remote = *remote;
        let indents = *indents;
        let mut skipped = Vec::new();
        let lsp = |skipped: &mut Vec<String>, named: bool| {
            skipped.extend(
                if named {
                    &selection.lsp_named_errors
                } else {
                    &selection.lsp_auto_errors
                }
                .iter()
                .cloned(),
            );
            selection.lsp.clone()
        };
        for w in wanted {
            match w.as_str() {
                "lsp" => {
                    if let Some(c) = lsp(&mut skipped, true) {
                        return c;
                    }
                }
                // The syntax's, unless a `format.indent` says otherwise.
                "indent" if !all.iter().any(|d| d.name == "indent") => {
                    if indents {
                        return Choice::Indent("indent: named".into());
                    }
                    skipped.push(format!("no indent rules for {language}"));
                }
                "auto" => {
                    let Some(dir) = dir.as_deref().filter(|_| !remote) else {
                        if let Some(c) = lsp(&mut skipped, false) {
                            return c;
                        }
                        // No file, or one on a host: no config to find,
                        // and the syntax's indent needs none.
                        if indents {
                            return Choice::Indent(format!(
                                "indent: the syntax's, nothing else formats {language}"
                            ));
                        }
                        continue;
                    };
                    // The nearest config's formatter; a tie to the
                    // first by name that is found — prettierd, which
                    // reads prettier's configs, where prettier is not.
                    let mut best: Option<(usize, &Formatter, Picked)> = None;
                    for def in all.iter().filter(|d| d.enabled && d.formats(language)) {
                        if let Some(c) = find_config_tracking(def, dir, visit) {
                            let depth = c.components().count();
                            let why = format!("{}: {}", def.name, self.short_name(&c));
                            let mut p = pick(def, dir, Some(c), why, visit);
                            if best.as_mut().is_none_or(|(d, _, b)| {
                                depth > *d
                                    || (depth == *d
                                        && !self.formatter_candidate(b)
                                        && self.formatter_candidate(&mut p))
                            }) {
                                best = Some((depth, def, p));
                            }
                        }
                    }
                    if let Some((_, def, mut p)) = best {
                        // The project's word: not another formatter's
                        // style in its place when this one is missing.
                        if !self.formatter_candidate(&mut p) {
                            missing.get_or_insert(def);
                            let config = p.config.as_deref().map(|c| self.short_name(c));
                            return Choice::None(format!(
                                "{} is not found, and {} says the project formats with it{}",
                                p.def.name,
                                config.unwrap_or_default(),
                                p.def.install_hint()
                            ));
                        }
                        return Choice::Tool(Box::new(p));
                    }
                    if let Some(def) = all
                        .iter()
                        .find(|d| d.enabled && d.formats(language) && d.when == When::Always)
                    {
                        let why = format!("{}: always for {language}", def.name);
                        let mut p = pick(def, dir, None, why, visit);
                        if self.formatter_candidate(&mut p) {
                            return Choice::Tool(Box::new(p));
                        }
                        missing.get_or_insert(def);
                        skipped.push(format!("{} is not found{}", def.name, def.install_hint()));
                    }
                    if let Some(c) = lsp(&mut skipped, false) {
                        return c;
                    }
                    if indents {
                        return Choice::Indent(format!(
                            "indent: the syntax's, nothing else formats {language}"
                        ));
                    }
                }
                name => {
                    let Some(def) = all.iter().find(|d| d.name == name) else {
                        return Choice::None(format!("no formatter {name} (format.{name})"));
                    };
                    if !def.enabled {
                        skipped.push(format!("{name} is off (format.{name}.enabled)"));
                        continue;
                    }
                    let Some(dir) = dir.as_deref().filter(|_| !remote) else {
                        skipped.push(if remote {
                            format!("{name} runs here, the file is on a host")
                        } else {
                            format!("{name} needs a file to format")
                        });
                        continue;
                    };
                    let config = find_config_tracking(def, dir, visit);
                    let why = match &config {
                        Some(c) => format!("{name}: {}", self.short_name(c)),
                        None => format!("{name}: named"),
                    };
                    let mut p = pick(def, dir, config, why, visit);
                    if !self.formatter_candidate(&mut p) {
                        missing.get_or_insert(def);
                        skipped.push(format!("{name} is not found{}", def.install_hint()));
                        continue;
                    }
                    return Choice::Tool(Box::new(p));
                }
            }
        }
        Choice::None(match skipped.len() {
            0 => format!("no formatter for {language}"),
            1 => skipped.remove(0),
            _ => format!("no formatter for {language}: {}", skipped.join("; ")),
        })
    }

    /// Formats buffer `id` — `named` or its own — the selection's
    /// `range` when there is one; `then` once it lands. Whether a
    /// format started; the message line says either way.
    pub(crate) fn format_buffer(
        &mut self,
        id: BufferId,
        named: Option<&str>,
        range: Option<std::ops::Range<usize>>,
        then: Then,
    ) -> bool {
        let destination = match &then {
            Then::Write(w) => Some(w.target.path.as_path()),
            _ => None,
        };
        let selection = match self.formatter_selection(id, named, destination) {
            Ok(selection) => selection,
            Err(Choice::None(why)) => {
                self.ed.message = why;
                return false;
            }
            Err(_) => unreachable!("selection errors explain why"),
        };
        // A request revalidates even a cached negative on its worker.
        // Local config stamps can change before a plugin watch fires;
        // scanning provider watch trees belongs off the window thread.
        if let Some(dir) = &selection.dir {
            let mut cache = self
                .format
                .environments
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cache.entries.remove(dir);
            for def in &selection.all {
                if let Some(config) = find_config(def, dir)
                    && let Some(cwd) = config.parent()
                {
                    cache.entries.remove(cwd);
                }
            }
        }
        self.format_with_selection(id, selection, range, then)
    }

    fn format_with_selection(
        &mut self,
        id: BufferId,
        mut selection: Selection,
        range: Option<std::ops::Range<usize>>,
        then: Then,
    ) -> bool {
        if selection
            .deadline
            .is_some_and(|at| std::time::Instant::now() >= at)
        {
            self.ed.message = "formatter environment did not answer in time".into();
            return false;
        }
        let choice = self.choose_formatter(&selection);
        if let Choice::Tool(p) = &choice
            && p.pending
        {
            let now = std::time::Instant::now();
            let deadline = *selection
                .deadline
                .get_or_insert(now + TIMEOUT + Duration::from_secs(1));
            self.arm_format_deadline(deadline);
            let b = &self.ed.buffers[id];
            self.format.waiting.push(WaitingFormat {
                buffer: id,
                version: b.version(),
                path: b.path.clone(),
                selection,
                range,
                then,
            });
            self.ed.message = "resolving formatter environment…".into();
            return true;
        }
        match choice {
            Choice::None(why) => {
                self.ed.message = why;
                false
            }
            Choice::Indent(_) => self.format_indent(id, range, then, selection.indent_unit),
            Choice::Lsp(who) => {
                if range.is_some() {
                    self.ed.message = "the language server formats the whole buffer here; :format without a selection".into();
                    return false;
                }
                match self.lsp_format_buffer_with(
                    id,
                    selection.indent_unit.width,
                    selection.expandtab,
                    then,
                ) {
                    Ok(()) => {
                        self.ed.message = format!("formatting with {who}…");
                        true
                    }
                    Err(e) => {
                        self.ed.message = e;
                        false
                    }
                }
            }
            Choice::Tool(p) => {
                if matches!(then, Then::Write(_)) && !self.may_run_unasked(&p) {
                    self.ask_allow(&p);
                    self.ed.message = format!(
                        "{} here is the project's own; :format allow lets it run on save",
                        p.def.name
                    );
                    return false;
                }
                let b = &self.ed.buffers[id];
                let Some(path) = selection.path else {
                    self.ed.message = format!("{} needs a file to format", p.def.name);
                    return false;
                };
                let text = b.text();
                let mut args = fill(&p.def.args, &path, &text, None);
                if let Some(r) = &range {
                    let Some(extra) = &p.def.range else {
                        self.ed.message = format!("{} does not format a range", p.def.name);
                        return false;
                    };
                    args.extend(fill(extra, &path, &text, Some(r)));
                }
                let name = &p.def.name;
                // Said first: a run inline (a test) says its end at once.
                self.ed.message = format!("formatting with {name}…");
                self.run_formatter(&p, args, text, id, then, range);
                true
            }
        }
    }

    /// One owner for every in-flight formatter. The token is consumed
    /// once, whether a worker, a callback, or the deadline wins.
    fn register_format(
        &mut self,
        buffer: BufferId,
        name: String,
        backend: Backend,
        timeout: Duration,
        then: Then,
    ) -> FormatRequest {
        let token = self.format.token();
        let b = &self.ed.buffers[buffer];
        let request = FormatRequest {
            token,
            buffer,
            version: b.version(),
            deadline: std::time::Instant::now() + timeout,
        };
        self.format.jobs.insert(
            token,
            Job {
                request,
                backend,
                path: b.path.clone(),
                name,
                then,
            },
        );
        self.arm_format_deadline(request.deadline);
        request
    }

    pub(crate) fn register_lsp_format(&mut self, id: BufferId, then: Then) -> FormatRequest {
        self.register_format(id, "language server".into(), Backend::Lsp, TIMEOUT, then)
    }

    /// Runs `p` over `text` off the frame — at once in a test
    /// (`jobs_inline`) — its answer to [`Kawoosh::filtered`].
    fn run_formatter(
        &mut self,
        p: &Picked,
        args: Vec<String>,
        text: String,
        buffer: BufferId,
        then: Then,
        range: Option<std::ops::Range<usize>>,
    ) {
        let probe = matches!(&then, Then::Probe(_));
        let backend = if p.def.lua {
            Backend::Lua
        } else {
            Backend::Process
        };
        let token = self
            .register_format(buffer, p.def.name.clone(), backend, p.def.timeout, then)
            .token;
        if probe {
            let revision = self
                .format
                .environments
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .revision;
            self.format
                .probe_environments
                .insert(token, (self.io.environments.generation(), revision));
        }
        if p.def.lua {
            self.run_lua_formatter(p, token, buffer, text, range);
            return;
        }
        let (program, cwd, timeout) = (p.program.clone(), p.cwd.clone(), p.def.timeout);
        let registry = self.io.environments.clone();
        let run = move || {
            let env = registry.resolve(&cwd);
            kawoosh_systems::filter::run_in_env(&program, &args, Some(&cwd), &text, timeout, &env)
        };
        if self.jobs_inline {
            let result = run();
            self.filtered(token, result);
        } else {
            self.pending_jobs += 1;
            self.io.run("format", move || IoMsg::Filtered {
                token,
                result: run(),
            });
        }
    }

    /// A Lua formatter's `run` for job `token`: called now, its `done`
    /// heard as `Msg::Formatted` whenever it comes, within the def's
    /// timeout (`sync_format`).
    fn run_lua_formatter(
        &mut self,
        p: &Picked,
        token: u64,
        buffer: BufferId,
        text: String,
        range: Option<std::ops::Range<usize>>,
    ) {
        let fail = |short: String| Failure {
            short,
            stderr: String::new(),
        };
        let Some(rt) = self.scripting.rt.clone() else {
            self.filtered(token, Err(fail(format!("{}: no Lua", p.def.name))));
            return;
        };
        let b = &self.ed.buffers[buffer];
        let path = match &self.format.jobs[&token].then {
            Then::Write(w) => Some(w.target.path.as_path()),
            _ => b.path.as_deref(),
        };
        let ctx = kawoosh_lua::FormatCtx {
            path: path
                .map(|x| crate::editorconfig::absolute(x, &self.cwd))
                .unwrap_or_default(),
            language: b.language.to_string(),
            buffer: kawoosh_lua::handle_of(buffer),
            cwd: p.cwd.clone(),
            range,
        };
        rt.publish(&self.ed, self.focused_view());
        if let Err(e) = rt.format_run(&p.def.name, &ctx, &text, token) {
            self.filtered(token, Err(fail(e)));
            return;
        }
        // A `run` that answered at once: its message is here now.
        self.drain_lua();
    }

    /// A Lua formatter's `done`, or its failure (`Msg::Formatted`).
    pub(crate) fn lua_formatted(&mut self, token: u64, result: Result<String, String>) {
        let Some(job) = self
            .format
            .jobs
            .get(&token)
            .filter(|job| job.backend == Backend::Lua)
        else {
            return;
        };
        let name = &job.name;
        let result = result.map_err(|e| Failure {
            short: format!("{name}: {e}"),
            stderr: String::new(),
        });
        self.filtered(token, result);
    }

    /// `kawoosh.formatter(name, def)`: its data under `format.NAME` in
    /// the engine's layer — a user's file over it, key by key — and
    /// `run = "lua"` when a function formats.
    pub(crate) fn formatter_from_lua(&mut self, name: &str, def: Setting, run: bool) {
        let mut def = def;
        if run {
            def.set("run", Setting::Str("lua".into()));
        }
        self.ed.settings.set(
            kawoosh_editor::Layer::Default,
            &format!("format.{name}"),
            def,
        );
    }

    /// `kawoosh.format(buffer, { with = })`.
    pub(crate) fn format_from_lua(&mut self, buffer: Option<u64>, with: Option<String>) {
        let id = match buffer {
            Some(h) => kawoosh_lua::id_of(h),
            None => match self.focused_view() {
                Some(v) => self.ed.views[v].buffer,
                None => return,
            },
        };
        if self.ed.buffers.contains_key(id) {
            self.format_buffer(id, with.as_deref(), None, Then::Apply);
        }
    }

    /// A formatter's answer: put in at the version it was given, or why
    /// not; then what it was for.
    pub(crate) fn filtered(&mut self, token: u64, result: Result<String, Failure>) {
        self.finish_format(token, Some(result.map(Output::Text)));
    }

    pub(crate) fn lsp_formatted(
        &mut self,
        request: FormatRequest,
        result: Result<Vec<TextEdit>, String>,
    ) {
        if self
            .format
            .jobs
            .get(&request.token)
            .is_some_and(|job| job.backend == Backend::Lsp && job.request == request)
        {
            self.finish_format(
                request.token,
                Some(result.map(Output::Edits).map_err(|short| Failure {
                    short,
                    stderr: String::new(),
                })),
            );
        }
    }

    fn finish_format(&mut self, token: u64, reply: Option<Result<Output, Failure>>) {
        let Some(job) = self.format.jobs.remove(&token) else {
            return;
        };
        let FormatRequest {
            buffer,
            version,
            deadline,
            ..
        } = job.request;
        // The event queue can drain before the alarm is processed.
        let result = if let Some(reply) = reply.filter(|_| std::time::Instant::now() < deadline) {
            reply
        } else {
            if job.backend == Backend::Lsp {
                self.lsp.lsp.send(Cmd::CancelFormat(job.request));
            }
            Err(Failure {
                short: format!("{} did not answer in time", job.name),
                stderr: String::new(),
            })
        };
        if let Then::Probe(key) = job.then {
            let revision = self
                .format
                .environments
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .revision;
            if self.format.probe_environments.remove(&token)
                != Some((self.io.environments.generation(), revision))
            {
                return;
            }
            let answer = match result {
                Ok(Output::Text(text)) => indent_of(&text),
                Ok(Output::Edits(_)) => unreachable!("only tools can probe"),
                Err(f) => Probe::Nothing(f.short),
            };
            log::debug!("format: {} probed for {}: {answer:?}", key.0, key.3);
            self.format.probes.insert(key, answer);
            return;
        }
        let said = match result {
            Ok(_)
                if self
                    .ed
                    .buffers
                    .get(buffer)
                    .is_none_or(|b| b.path != job.path || b.version() != version) =>
            {
                "not formatted: the text or file moved since; format again".into()
            }
            Ok(Output::Text(text)) => self.put_formatted(buffer, &text, version, &job.name),
            Ok(Output::Edits(edits)) => {
                let resolved = crate::lsp::resolve_edits(&self.ed.buffers[buffer], &edits);
                let n = resolved.len();
                if n == 0 || !self.ed.apply_edits(buffer, &resolved) {
                    "already formatted".into()
                } else {
                    format!("formatted ({n} edit{})", if n == 1 { "" } else { "s" })
                }
            }
            Err(f) => {
                if !f.stderr.is_empty() {
                    log::warn!("{}: {}", job.name, f.stderr.trim_end());
                }
                format!("not formatted: {}", f.short)
            }
        };
        match job.then {
            Then::Apply => self.ed.message = said,
            Then::Write(w) => self.write_formatted(w, &said),
            Then::Probe(_) => unreachable!("answered above"),
        }
    }

    /// `text`, formatted by `name` from buffer `id` at `version`, put in
    /// as a line diff; what to say of it.
    fn put_formatted(&mut self, id: BufferId, text: &str, version: Version, name: &str) -> String {
        match self.ed.replace_diffed(id, text, Some(version)) {
            Ok(0) => "already formatted".to_string(),
            Ok(n) => format!(
                "formatted with {name} ({n} edit{})",
                if n == 1 { "" } else { "s" }
            ),
            Err(e) => format!("not formatted: {e}"),
        }
    }

    /// The `indent` formatter: the lines of `range` (else every line)
    /// put where the syntax says, on the frame — a pass over a file is
    /// milliseconds — and landed as a tool's answer would.
    fn format_indent(
        &mut self,
        id: BufferId,
        range: Option<std::ops::Range<usize>>,
        then: Then,
        unit: kawoosh_editor::IndentUnit,
    ) -> bool {
        let b = &self.ed.buffers[id];
        let version = b.version();
        let lines = match &range {
            Some(r) => b.line_of(r.start)..b.line_of(r.end.saturating_sub(1).max(r.start)) + 1,
            None => 0..b.line_count(),
        };
        let mut indenter = self.ed.indenter.take();
        let want = indenter
            .as_mut()
            .and_then(|x| x.lines(id, &self.ed.buffers[id], lines.clone(), &unit));
        self.ed.indenter = indenter;
        let Some(want) = want else {
            let language = self.ed.buffers[id].language.to_string();
            self.ed.message = format!("no indent rules for {language}");
            return false;
        };
        let text = self.ed.buffers[id].text();
        let formatted: Vec<String> = text
            .split('\n')
            .enumerate()
            .map(
                |(i, line)| match i.checked_sub(lines.start).and_then(|j| want.get(j)) {
                    Some(Some(w)) if lines.contains(&i) => {
                        format!("{w}{}", line.trim_start_matches([' ', '\t']))
                    }
                    _ => line.to_string(),
                },
            )
            .collect();
        let said = self.put_formatted(id, &formatted.join("\n"), version, "indent");
        match then {
            Then::Apply => self.ed.message = said,
            Then::Write(w) => self.write_formatted(w, &said),
            Then::Probe(_) => {}
        }
        true
    }

    /// `Effect::FormatThenWrite`: each buffer formatted, then written —
    /// one with no formatter, or whose format could not start, written
    /// at once — and `after` done once every write has landed.
    pub(crate) fn format_then_write(
        &mut self,
        mut writes: Written,
        after: AfterWrite,
        format: bool,
    ) {
        let buffers = std::mem::take(&mut writes.deferred);
        let batch = self.format.token();
        self.format.batches.insert(
            batch,
            Batch {
                origin: self.focused_view().map(|v| self.ed.views[v].buffer),
                pane: self.layout.focused(),
                reply: if buffers
                    .iter()
                    .any(|target| self.ed.background_write(target))
                {
                    self.command_reply.take()
                } else {
                    None
                },
                remaining: buffers.iter().map(|t| t.buffer).collect(),
                after,
                writes,
            },
        );
        for target in buffers {
            let id = target.buffer;
            let w = PendingWrite { target, batch };
            if !format || (!w.target.is_save_as() && !self.ed.formats_on_save(id)) {
                self.write_formatted(w, "");
                continue;
            }
            if !self.check_destination_draft(&w.target) {
                self.finish_write_batch(w, false, "");
                continue;
            }
            // Unasked: a project's own tool waits to be allowed.
            if !w.target.is_save_as()
                && let Choice::Tool(p) = self.formatter_for(id, None)
                && !self.may_run_unasked(&p)
            {
                self.ask_allow(&p);
                let why = format!(
                    "{} here is the project's own; :format allow lets it run on save",
                    p.def.name
                );
                self.write_formatted(w, &format!("not formatted: {why}"));
                continue;
            }
            if !self.format_buffer(id, None, None, Then::Write(w.clone())) {
                let why = std::mem::take(&mut self.ed.message);
                self.write_formatted(w, &format!("not formatted: {why}"));
            }
        }
    }

    /// Whether `p` may run without being asked for — on a save, for a
    /// probe: a tool on the `PATH` with a config that is data may; the
    /// project's own binary, or a config that is code, once allowed
    /// (formatters.md Decision 5).
    pub(crate) fn may_run_unasked(&self, p: &Picked) -> bool {
        !p.is_projects_code() || self.format_allowed(&p.def.name, &p.cwd)
    }

    /// The confirm that allows `p` here — once a run.
    fn ask_allow(&mut self, p: &Picked) {
        let key = crate::trust::format_key(&p.def.name, &p.cwd);
        if !self.format.asked.insert(key) || self.confirm.is_some() {
            return;
        }
        let dir = self.short_name(&p.cwd);
        let mut lines = vec![format!("runs: {}", p.program)];
        if let Some(c) = &p.config {
            lines.push(format!("config: {}", self.short_name(c)));
        }
        lines.push("Allowed, it runs on save and to read the indent, without asking.".into());
        self.confirm_with(crate::confirm::Confirm {
            title: format!("{dir} formats with its own {}. Allow it?", p.def.name),
            lines,
            actions: vec![
                (
                    "allow".to_string(),
                    format!("format allow {} {}", p.def.name, p.cwd.display()),
                ),
                ("not now".to_string(), String::new()),
            ],
            chosen: 0,
        });
    }

    /// `:format allow [TOOL DIR]`: the focused buffer's formatter, or the
    /// one named, allowed to run unasked; `:format revoke` forgets it.
    fn format_allow(&mut self, args: &[String], allow: bool) {
        let (tool, dir) = match args.split_first() {
            Some((tool, rest)) if !rest.is_empty() => (tool.clone(), PathBuf::from(rest.join(" "))),
            _ => {
                let Some(v) = self.focused_view() else { return };
                let id = self.ed.views[v].buffer;
                match self.formatter_for(id, None) {
                    Choice::Tool(p) => (p.def.name.clone(), p.cwd.clone()),
                    Choice::Lsp(_) => {
                        self.ed.message = "the language server needs no allowing".into();
                        return;
                    }
                    Choice::Indent(_) => {
                        self.ed.message = "the syntax's indent needs no allowing".into();
                        return;
                    }
                    Choice::None(why) => {
                        self.ed.message = why;
                        return;
                    }
                }
            }
        };
        let short = self.short_name(&dir);
        if allow {
            self.allow_format(&tool, &dir);
            self.ed.message = format!("{tool} allowed in {short}");
        } else {
            let n = self.revoke_formats(&dir, Some(&tool));
            self.ed.message = match n {
                0 => format!("{tool} was not allowed in {short}"),
                _ => format!("{tool} no longer allowed in {short}"),
            };
        }
    }

    /// Opening a path explicitly skips session restoration. An unopened
    /// destination can still have unsaved text from a previous launch.
    fn check_destination_draft(&mut self, target: &WriteTarget) -> bool {
        if !target.needs_draft_check() {
            return true;
        }
        let Some(store) = &self.store else {
            return true;
        };
        let path = self.resolve(&target.path);
        let keys = match store.file_draft_keys() {
            Ok(keys) => keys,
            Err(e) => {
                self.ed.message = format!(
                    "write failed: cannot check the draft for {}: {e}",
                    path.display()
                );
                return false;
            }
        };
        // Either spelling can contain the symlink. Keep the stored key
        // intact and tell the user which name will recover the draft.
        for (key, revision) in keys {
            if !self.histories.owns(target.buffer, &key, revision)
                && let Some(draft) = key.strip_prefix("file:")
                && kawoosh_editor::disk::same_destination(&path, Path::new(draft))
            {
                self.ed.message =
                    format!("write failed: {draft} has an unsaved draft, open it first");
                return false;
            }
        }
        true
    }

    /// A save's format landed — or failed, or ran out of time: the
    /// buffer written as it is now, said with what the format did, and
    /// the save's quit done once its last write has landed well.
    pub(crate) fn write_formatted(&mut self, mut w: PendingWrite, said: &str) {
        let id = w.target.buffer;
        if !self.ed.buffers.get(id).is_some_and(|b| w.target.matches(b)) {
            self.ed.message = "save cancelled: buffer closed or destination changed".into();
            self.finish_write_batch(w, false, said);
            return;
        };
        // Another instance may have persisted a draft during formatting.
        if !self.check_destination_draft(&w.target) {
            self.finish_write_batch(w, false, said);
            return;
        }
        if self.ed.background_write(&w.target) {
            if let Err(e) = self.ed.prepare_background_write(&mut w.target) {
                self.ed.message = format!("write failed: {e}");
                self.finish_write_batch(w, false, said);
                return;
            }
            let path = &w.target.path;
            self.ed.tidy(id);
            let buf = &self.ed.buffers[id];
            let text = buf.text_root();
            let mapped = buf.mapped;
            let formatted = said.to_owned();
            self.ed.writing.insert(id, path.clone());
            self.ed.message = format!("saving {}…", path.display());
            self.pending_jobs += 1;
            let failed = w.clone();
            if !self.io.try_run("save", move || {
                let result = w
                    .target
                    .save_snapshot(&text, mapped)
                    .map(|()| kawoosh_doc::Stamp::of(&w.target.path));
                kawoosh_systems::io::IoMsg::App(Box::new(SavedSnapshot {
                    write: w,
                    text,
                    result,
                    formatted,
                }))
            }) {
                self.pending_jobs -= 1;
                self.ed.writing.remove(&id);
                self.ed.message = "write failed: no worker thread".into();
                self.finish_write_batch(failed, false, said);
            }
            return;
        }
        let wrote = self.ed.write_target(&w.target);
        self.finish_write_batch(w, wrote, said);
    }

    pub(crate) fn snapshot_written(&mut self, saved: SavedSnapshot) {
        let target = &saved.write.target;
        let id = target.buffer;
        self.ed.writing.remove(&id);
        let result = saved
            .result
            .and_then(|stamp| self.ed.commit_write(target, saved.text, stamp));
        let clean = self.ed.report_write(target, result);
        self.finish_write_batch(saved.write, clean, &saved.formatted);
    }

    fn finish_write_batch(&mut self, w: PendingWrite, wrote: bool, said: &str) {
        let line = std::mem::take(&mut self.ed.message);
        self.ed.message = if said.is_empty() || said == "already formatted" || !wrote {
            line
        } else {
            format!("{line}; {said}")
        };
        let Some(b) = self.format.batches.get_mut(&w.batch) else {
            return;
        };
        b.remaining.remove(&w.target.buffer);
        if wrote {
            b.writes.written += 1;
        } else {
            b.writes.failed.push(self.ed.message.clone());
        }
        if b.remaining.is_empty() {
            let b = self.format.batches.remove(&w.batch).unwrap();
            let ok = b.writes.complete();
            // A single save keeps its detailed status and formatter output.
            if b.writes.written + b.writes.failed.len() + b.writes.changed.len() > 1 {
                self.ed.message = b.writes.message();
            }
            if let Some(reply) = b.reply {
                let _ = reply.send(self.ed.message.clone());
            }
            let original_view = b.pane == self.layout.focused()
                && self.focused_view().is_some_and(|v| {
                    let id = self.ed.views[v].buffer;
                    Some(id) == b.origin && (id == w.target.buffer || self.ed.is_multi(id))
                });
            if ok && (b.after != AfterWrite::Quit || original_view) {
                match b.after {
                    AfterWrite::Nothing => {}
                    AfterWrite::Quit => self.ed.effects.push(Effect::Quit { force: false }),
                    AfterWrite::QuitAll => self.ed.effects.push(Effect::QuitAll { force: false }),
                }
            }
        }
        // Not only from a command: a format that landed on the io thread
        // has no command after it to take the effects.
        self.drain_effects();
    }

    fn arm_format_deadline(&mut self, deadline: std::time::Instant) {
        self.format
            .deadline_alarm
            .get_or_insert_with(|| {
                kawoosh_systems::Alarm::soonest(self.wake.named("formatter deadline"))
            })
            .set(deadline);
    }

    /// Each frame: a save whose server has not answered by its deadline
    /// is written as it is.
    pub(crate) fn sync_format(&mut self) {
        // Selection resumes from the request's snapshot, preserving its
        // project and recipe while another buffer may now be focused.
        let waiting = std::mem::take(&mut self.format.waiting);
        for w in waiting {
            let stale = self
                .ed
                .buffers
                .get(w.buffer)
                .is_none_or(|b| b.version() != w.version || b.path != w.path);
            let write = match &w.then {
                Then::Write(write) => Some(write.clone()),
                _ => None,
            };
            let started = if stale {
                self.ed.message = "buffer changed while resolving formatter environment".into();
                false
            } else {
                self.format_with_selection(w.buffer, w.selection, w.range, w.then)
            };
            if !started && let Some(write) = write {
                let why = std::mem::take(&mut self.ed.message);
                self.write_formatted(write, &format!("not formatted: {why}"));
            }
        }
        let now = std::time::Instant::now();
        let late: Vec<_> = self
            .format
            .jobs
            .values()
            .filter(|job| job.request.deadline <= now)
            .map(|job| job.request.token)
            .collect();
        for token in late {
            self.finish_format(token, None);
        }
        // A soonest alarm forgets later deadlines when it fires.
        if let Some(next) = self
            .format
            .jobs
            .values()
            .map(|job| job.request.deadline)
            .chain(
                self.format
                    .waiting
                    .iter()
                    .filter_map(|w| w.selection.deadline),
            )
            .min()
        {
            self.arm_format_deadline(next);
        }
    }

    /// Each frame: every resolved buffer's formatter asked what its
    /// indent is — once per formatter, directory, config and language,
    /// off the frame — and the answer made the buffer's own source over
    /// its `.editorconfig` (Decision 6). Worked out again when what it
    /// was worked out from moves: the buffer's path or language, its
    /// `formatter`, the `format` defs, the formats allowed. Not at every
    /// settings change: working one out walks the buffer's directories
    /// for every def's `when` files and reads a `package.json` whole at
    /// each level, 2.6 ms a buffer under a monorepo's — a tab switch
    /// into another project cost a frame 105 ms with forty files open
    /// (Decision 6's cost).
    pub(crate) fn sync_probes(&mut self) {
        let before = (self.format.worked_out, self.format.probed.len());
        let environment_revision = self
            .format
            .environments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision;
        let environment = (self.io.environments.generation(), environment_revision);
        if self.format.environment_seen != environment {
            self.format.environment_seen = environment;
            self.reload_probes();
        }
        // The defs and the buffers' `formatter` looked at when the
        // settings moved: the `format` table cloned each frame to be
        // compared was a frame's cost of its own.
        let version = self.ed.settings.version();
        let moved = self.format.settings_seen != Some(version);
        if moved {
            self.format.settings_seen = Some(version);
            let defs_now = self.ed.settings.get("format");
            if self.format.defs_seen.as_ref() != defs_now {
                self.format.defs_seen = defs_now.cloned();
                self.format.probes.clear();
                self.format.probed.clear();
            }
        }
        let ids: Vec<(BufferId, PathBuf)> = self
            .ed
            .locals
            .iter()
            .map(|(id, l)| (*id, l.path.clone()))
            .collect();
        self.format
            .probed
            .retain(|id, _| ids.iter().any(|(i, _)| i == id));
        for (id, path) in ids {
            let language = self
                .ed
                .buffers
                .get(id)
                .map(|b| b.language.clone())
                .unwrap_or_else(|| "".into());
            let formatter = || self.ed.setting_in(id, "formatter").cloned();
            let fallback = || {
                (
                    !self.lsp.detached.contains(&id)
                        && self.lsp_serves_buffer(id)
                        && self.caps_of(id).format,
                    self.indent_trees.serves(id, &language),
                )
            };
            let key = match self.format.probed.get(&id) {
                Some(p)
                    if p.path == path
                        && p.language == language
                        && p.fallback.is_none_or(|previous| previous == fallback())
                        && (!moved || p.formatter == formatter()) =>
                {
                    p.key.clone()
                }
                _ => {
                    let mut dependencies = Vec::new();
                    let (key, target, tracks_fallback) = self.probe_target(id, &mut dependencies);
                    let probed = Probed {
                        dependencies,
                        fallback: tracks_fallback.then(fallback),
                        path,
                        language,
                        formatter: formatter(),
                        target,
                        key: key.clone(),
                    };
                    self.format.worked_out += 1;
                    self.format.probed.insert(id, probed);
                    key
                }
            };
            let tool = key.and_then(|k| {
                if !self.format.probes.contains_key(&k) {
                    self.start_probe(id, k.clone());
                }
                match self.format.probes.get(&k) {
                    Some(Probe::Indent(t)) => {
                        let from = k.2.as_deref().unwrap_or(&k.1);
                        Some((format!("{}: {}", k.0, from.display()), t.clone()))
                    }
                    _ => None,
                }
            });
            if let Some(l) = self.ed.locals.get_mut(&id) {
                l.set_tool(tool);
            }
        }
        if before != (self.format.worked_out, self.format.probed.len())
            || (self.format.probed.is_empty() && !self.format.watched.is_empty())
        {
            let mut watched: Vec<_> = self
                .format
                .probed
                .values()
                .flat_map(|p| p.dependencies.iter().cloned())
                .collect();
            watched.sort_unstable();
            watched.dedup();
            if self.format.watched != watched {
                self.format.watched = watched;
                self.rewatch_config();
            }
        }
    }

    /// How many times a buffer's formatter was worked out for its probe
    /// (`sync_probes`), since the start.
    pub fn formatters_worked_out(&self) -> u64 {
        self.format.worked_out
    }

    /// One selection serves both the indent probe and the installer.
    /// Let a working fallback win, including a project's own executable.
    fn probe_target(
        &self,
        id: BufferId,
        dependencies: &mut Vec<PathBuf>,
    ) -> (Option<ProbeKey>, Option<FormatterTarget>, bool) {
        let Ok(selection) = self.formatter_selection(id, None, None) else {
            return (None, None, false);
        };
        let tracks_fallback = selection.wanted.len() > 1
            && selection
                .wanted
                .iter()
                .any(|s| matches!(s.as_str(), "lsp" | "indent" | "auto"));
        let mut missing = None;
        let choice = self.choose_tracking_missing(&selection, &mut missing, &mut |p| {
            dependencies.push(p.to_owned())
        });
        let tracks_fallback =
            tracks_fallback || (missing.is_some() && selection.wanted.iter().any(|s| s == "auto"));
        let target = |def: &Formatter, missing| {
            Some(FormatterTarget {
                name: def.name.clone(),
                command: def.cmd.clone(),
                install: def.install.as_ref()?.as_ref().ok()?.clone(),
                missing,
            })
        };
        let p = match choice {
            Choice::Tool(p) => p,
            Choice::None(_) => {
                return (
                    None,
                    missing.and_then(|def| target(def, true)),
                    tracks_fallback,
                );
            }
            Choice::Indent(_) | Choice::Lsp(_) => return (None, None, tracks_fallback),
        };
        let key = (p.def.probe.contains_key(&selection.language) && self.may_run_unasked(&p)).then(
            || {
                (
                    p.def.name.clone(),
                    p.cwd.clone(),
                    p.config.clone(),
                    selection.language,
                )
            },
        );
        let managed = !p.pending && p.managed;
        (
            key,
            if managed { target(&p.def, false) } else { None },
            tracks_fallback,
        )
    }

    pub(crate) fn formatter_transfer(&self) -> Option<Transfer> {
        if let Some(attempt) = self.lsp_installs.formatter_running() {
            return Some(attempt.transfer());
        }
        let target = self.focused_formatter_target()?;
        let name = &target.name;
        let (suggestion, run, title) = if target.missing {
            (
                Suggestion::Formatter(name),
                format!("format install {name}"),
                format!("Install {name} formatter via {}", target.install.describe()),
            )
        } else {
            let Install::Package(package) = &target.install else {
                return None;
            };
            let update = self.lsp_installs.formatter_update(package)?;
            (
                Suggestion::FormatterUpdate(name, &update.to),
                format!("format update {name}"),
                format!("Update {name} formatter {} → {}", update.from, update.to),
            )
        };
        suggestion
            .offer("Fmt", format!("{title} · :{run}"), run)
            .transfer(self)
    }

    pub(crate) fn focused_formatter_target(&self) -> Option<&FormatterTarget> {
        let id = self.ed.views[self.focused_view()?].buffer;
        let b = &self.ed.buffers[id];
        if b.private || crate::help::is_page(b.path.as_deref()?) || b.ensure_loaded().is_err() {
            return None;
        }
        // Directory and watch hooks can change the selection after probes
        // run. Only the next probe may authorize work under the new policy.
        let probe = self.format.probed.get(&id)?;
        if self.format.settings_seen != Some(self.ed.settings.version())
            || b.path.as_ref() != Some(&probe.path)
            || b.language != probe.language
        {
            return None;
        }
        let target = probe.target.as_ref()?;
        (!self.project_formatter_recipe(&target.name)).then_some(target)
    }

    /// Watch events can lag behind a local install. Recheck once at
    /// dispatch, after eligibility checks, never while drawing the offer.
    pub(crate) fn formatter_still_missing(&self, expected: &FormatterTarget) -> bool {
        let Some(view) = self.focused_view() else {
            return false;
        };
        let id = self.ed.views[view].buffer;
        self.probe_target(id, &mut Vec::new()).1.as_ref() == Some(expected)
    }

    /// Runs the probe for `key` from buffer `id`: the snippet sent with
    /// the buffer's path, so the tool finds its config as for the file.
    fn start_probe(&mut self, id: BufferId, key: ProbeKey) {
        let Choice::Tool(p) = self.formatter_for(id, None) else {
            return;
        };
        if p.pending {
            return;
        }
        self.format.probes.insert(key.clone(), Probe::Running);
        let Some(snippet) = p.def.probe.get(&key.3).cloned() else {
            return;
        };
        let Some(path) = self.ed.buffers[id]
            .path
            .as_deref()
            .map(|p| crate::editorconfig::absolute(p, &self.cwd))
        else {
            return;
        };
        let args = fill(&p.def.args, &path, &snippet, None);
        self.run_formatter(&p, args, snippet, id, Then::Probe(key), None);
    }

    /// The formats allowed moved (`:format allow`, `:trust revoke`):
    /// every buffer's probe worked out again, a tool allowed now probed.
    pub(crate) fn forget_worked_out(&mut self) {
        self.format.probed.clear();
    }

    /// A probed config was saved: every answer asked again.
    pub(crate) fn reload_probes(&mut self) {
        self.format.probes.clear();
        self.format.probed.clear();
        for l in self.ed.locals.values_mut() {
            l.set_tool(None);
        }
    }

    /// What `:format?` says of the buffer's indent from its formatter.
    fn probe_note(&self, id: BufferId, p: &Picked) -> Option<String> {
        let language = self.ed.buffers.get(id)?.language.to_string();
        if !p.def.probe.contains_key(&language) {
            return None;
        }
        let key = (
            p.def.name.clone(),
            p.cwd.clone(),
            p.config.clone(),
            language,
        );
        Some(match self.format.probes.get(&key) {
            Some(Probe::Indent(t)) => match t.get("expandtab").and_then(Setting::as_bool) {
                Some(false) => "indent: tabs".into(),
                _ => format!(
                    "indent: {} spaces",
                    t.get("shiftwidth").and_then(Setting::as_int).unwrap_or(0)
                ),
            },
            Some(Probe::Running) => "reading its indent…".into(),
            Some(Probe::Nothing(why)) => format!("no indent read: {why}"),
            None => return None,
        })
    }

    /// `:format?`: what formats the focused buffer, and why.
    fn say_formatter(&mut self) {
        let Some(v) = self.focused_view() else { return };
        let id = self.ed.views[v].buffer;
        self.ed.message = match self.formatter_for(id, None) {
            Choice::Tool(p) => {
                let mut s = format!("{} ({})", p.why, p.program);
                if let Some(note) = self.probe_note(id, &p) {
                    s.push_str("; ");
                    s.push_str(&note);
                }
                if p.is_projects_code() {
                    s.push_str(if self.format_allowed(&p.def.name, &p.cwd) {
                        "; the project's own, allowed"
                    } else {
                        "; the project's own: :format allow to run it on save"
                    });
                }
                s
            }
            Choice::Lsp(why) => format!("lsp: {why}"),
            Choice::Indent(why) => why,
            Choice::None(why) => why,
        };
    }

    /// The formatter `:format install` with no name means for buffer
    /// `id`: the first its `formatter` setting names, or — `auto` — the
    /// one whose config is nearest, else one that always runs for its
    /// language. Found or not: what is wanted is the one it would use.
    fn formatter_wanted(&self, id: BufferId) -> Option<String> {
        let b = self.ed.buffers.get(id)?;
        let language = b.language.to_string();
        let dir = b
            .path
            .as_deref()
            .map(|p| crate::editorconfig::absolute(p, &self.cwd))
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let wanted: Vec<String> = match self.ed.setting_in(id, "formatter") {
            Some(Setting::List(l)) => l
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            Some(Setting::Str(s)) => vec![s.clone()],
            _ => vec!["auto".into()],
        };
        let all = defs(&self.ed.settings);
        let usable = |d: &&Formatter| d.enabled && d.formats(&language);
        for w in wanted {
            match w.as_str() {
                "lsp" | "indent" => {}
                "auto" => {
                    let nearest = dir.as_deref().and_then(|dir| {
                        all.iter()
                            .filter(usable)
                            .filter_map(|d| Some((find_config(d, dir)?.components().count(), d)))
                            // The deepest; a tie to the first by name.
                            .reduce(|a, b| if b.0 > a.0 { b } else { a })
                    });
                    if let Some((_, d)) = nearest {
                        return Some(d.name.clone());
                    }
                    if let Some(d) = all.iter().filter(usable).find(|d| d.when == When::Always) {
                        return Some(d.name.clone());
                    }
                }
                name if all.iter().any(|d| d.name == name) => return Some(name.to_string()),
                _ => {}
            }
        }
        None
    }

    /// `kawoosh format ARGS…`, by the program this is: `:lsp install`'s
    /// command with `format` for its verb.
    fn format_cli(&self, args: &[&str]) -> Vec<String> {
        let mut argv = self.lsp.cli.clone();
        if let Some(verb) = argv.last_mut() {
            *verb = "format".into();
        }
        argv.extend(args.iter().map(|a| a.to_string()));
        argv
    }

    /// The def `:format install NAME` or `:format update NAME` means —
    /// the focused buffer's formatter for none — or the message line
    /// says why there is none.
    fn format_def_for(&mut self, verb: &str, named: Option<&str>) -> Option<Formatter> {
        let name = match named {
            Some(n) => n.to_string(),
            None => {
                let id = self.ed.views[self.focused_view()?].buffer;
                let Some(n) = self.formatter_wanted(id) else {
                    self.ed.message = format!(
                        "format {verb}: which? no formatter for this buffer (:format {verb} NAME)"
                    );
                    return None;
                };
                n
            }
        };
        let def = defs(&self.ed.settings).into_iter().find(|d| d.name == name);
        if def.is_none() {
            self.ed.message = format!("format {verb}: no formatter {name} (format.{name})");
        }
        def
    }

    /// Managed packages and shell recipes run in the background by default.
    fn format_install(&mut self, named: Option<&str>) {
        let (named, version) = named
            .map(|target| {
                crate::lsp_cli::install_target(target, |name| {
                    defs(&self.ed.settings).iter().any(|def| def.name == name)
                })
            })
            .map_or((None, None), |(name, version)| (Some(name), version));
        let Some(def) = self.format_def_for("install", named) else {
            return;
        };
        match def.install {
            Some(Ok(Install::Package(p))) => {
                self.queue_formatter(&def.name, &def.cmd, &p, version, false)
            }
            Some(Ok(Install::Shell { line, interactive })) => {
                if version.is_some() {
                    self.ed.message =
                        format!("format install: cannot pin a version for `{}`", def.cmd);
                    return;
                }
                self.start_shell_install(
                    crate::lsp_installs::ProcessTask::InstallFormatter(def.name.clone()),
                    line,
                    interactive,
                    format!("format install {}", def.name),
                );
            }
            Some(Err(e)) => {
                self.ed.message = format!("format install: format.{}.install: {e}", def.name);
            }
            None => {
                self.ed.message = format!(
                    "format install: kawoosh has no install command for `{}`; install it yourself, or set format.{}.install to one",
                    def.cmd, def.name
                );
            }
        }
    }

    /// Named updates use the same worker as the status line. A bulk
    /// update still delegates to the CLI for every recorded formatter.
    fn format_update(&mut self, named: Option<&str>) {
        if let Some(n) = named {
            let Some(def) = self.format_def_for("update", Some(n)) else {
                return;
            };
            let Some(package) = def.package() else {
                self.ed.message =
                    format!("format update: `{}` is not one kawoosh installs", def.cmd);
                return;
            };
            let version = self
                .lsp_installs
                .formatter_update(package)
                .map(|u| u.to.clone());
            self.queue_formatter(&def.name, &def.cmd, package, version.as_deref(), true);
            return;
        }
        self.start_install_process(
            crate::lsp_installs::ProcessTask::UpdateFormatters,
            kawoosh_systems::io::ProcCmd::Argv(self.format_cli(&["update"])),
            "format update".into(),
        );
    }

    fn format_focused(&mut self, named: Option<&str>, selection: bool) {
        let Some(v) = self.focused_view() else { return };
        let id = self.ed.views[v].buffer;
        let range = selection
            .then(|| {
                let primary = self.ed.views[v].sels.primary;
                self.ed.selection_ranges(v).get(primary).cloned()
            })
            .flatten();
        if selection && range.as_ref().is_none_or(|r| r.is_empty()) {
            self.ed.message = "format selection: nothing selected".into();
            return;
        }
        self.format_buffer(id, named, range, Then::Apply);
    }
}

pub(crate) fn commands() -> Vec<ShellCommand> {
    vec![
        cmd(
            Spec::new("format")
                .args(Args::new(&[ArgKind::Text]))
                .query("say what formats the buffer, and why")
                .doc("format the buffer with its formatter, or with NAME (`format.NAME`)"),
            |k, ctx| {
                if ctx.query() {
                    return k.say_formatter();
                }
                k.format_focused(ctx.args.first().map(String::as_str), false)
            },
        ),
        cmd(
            Spec::new("format allow")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("let the buffer's formatter — the project's own — run on save and read the indent without asking; or TOOL DIR"),
            |k, ctx| k.format_allow(&ctx.args, true),
        ),
        cmd(
            Spec::new("format revoke")
                .args(Args::rest(&[ArgKind::Text]))
                .doc("take back `:format allow` for the buffer's formatter, or TOOL DIR"),
            |k, ctx| k.format_allow(&ctx.args, false),
        ),
        cmd(
            Spec::new("format logs").doc("open the live formatter installation log"),
            |k, _| k.show_live_log(crate::transfer_log::FORMAT_LOG, &k.format.log.render()),
        ),
        cmd(
            Spec::new("format install")
                .args(Args::new(&[ArgKind::Text]))
                .doc("install the buffer's formatter — or NAME — into kawoosh's own folder, as `:lsp install` does a server (`format.NAME.install`)"),
            |k, ctx| k.format_install(ctx.args.first().map(String::as_str)),
        ),
        cmd(
            Spec::new("format update")
                .args(Args::new(&[ArgKind::Text]))
                .doc("move every formatter kawoosh installed — or NAME — to its registry's latest"),
            |k, ctx| k.format_update(ctx.args.first().map(String::as_str)),
        ),
        cmd(
            Spec::new("format selection")
                .doc("format the selection, with a formatter that formats a range"),
            |k, _| k.format_focused(None, true),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_appearing_or_disappearing_changes_the_missing_formatter_offer() {
        use kawoosh_editor::Layer;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".prettierrc");
        let mut k = Kawoosh::new("demo", "");
        let id = k.ed.views[k.focused_view().unwrap()].buffer;
        k.ed.buffers[id].path = Some(dir.path().join("example.ts"));
        k.ed.buffers[id].language = "typescript".into();
        k.ed.settings.set(
            Layer::User,
            "format.prettier.cmd",
            Setting::Str("kawoosh-absent-formatter".into()),
        );
        k.ed.settings.set(
            Layer::User,
            "format.prettier.install.npm",
            Setting::Str("prettier".into()),
        );
        k.ed.settings.set(
            Layer::User,
            "format.prettier.languages",
            Setting::List(vec![Setting::Str("typescript".into())]),
        );
        k.ed.settings.set(
            Layer::User,
            "format.prettier.when",
            Setting::List(vec![Setting::Str(".prettierrc".into())]),
        );
        k.ed.settings
            .set(Layer::User, "format.prettier.node", Setting::Bool(true));
        k.sync_editorconfig();
        k.sync_probes();
        assert!(k.format.watched.contains(&config));
        for present in [true, false] {
            if present {
                std::fs::write(&config, "{}").unwrap();
            } else {
                std::fs::remove_file(&config).unwrap();
            }
            k.reload_changed(std::slice::from_ref(&config));
            k.sync_editorconfig();
            k.sync_probes();
            assert_eq!(
                k.focused_formatter_target()
                    .is_some_and(|t| t.missing && t.name == "prettier"),
                present
            );
            if present {
                let bin = dir
                    .path()
                    .join("node_modules/.bin/kawoosh-absent-formatter");
                assert!(k.format.watched.contains(&bin));
                std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
                std::fs::write(&bin, "").unwrap();
                assert!(!k.formatter_still_missing(k.focused_formatter_target().unwrap()));
                k.reload_changed(std::slice::from_ref(&bin));
                k.sync_probes();
                assert!(k.focused_formatter_target().is_none());
                std::fs::remove_file(&bin).unwrap();
                k.reload_changed(std::slice::from_ref(&bin));
                k.sync_probes();
                assert!(k.focused_formatter_target().unwrap().missing);
            }
        }
    }

    #[test]
    fn placeholders_are_filled_and_a_key_is_found() {
        let args = vec![
            "--stdin-filepath".to_string(),
            "{path}".into(),
            "--r={start_utf16}-{end_utf16}".into(),
            "{length}".into(),
        ];
        let text = "é\nabc";
        let got = fill(&args, Path::new("/p/a.ts"), text, Some(&(3..5)));
        assert_eq!(got, ["--stdin-filepath", "/p/a.ts", "--r=2-4", "2"]);
        let dir = std::env::temp_dir().join(format!("kawoosh-fmt-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pkg = dir.join("package.json");
        std::fs::write(&pkg, r#"{ "name": "x", "prettier": { "useTabs": true } }"#).unwrap();
        assert!(has_key(&pkg, "prettier"));
        assert!(!has_key(&pkg, "biome"));
        let py = dir.join("pyproject.toml");
        std::fs::write(
            &py,
            "[project]\nname = \"x\"\n\n[tool.ruff.format]\nquote-style = \"single\"\n",
        )
        .unwrap();
        assert!(has_key(&py, "tool.ruff"));
        assert!(!has_key(&py, "tool.black"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
