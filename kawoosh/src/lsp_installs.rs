//! `lsp.ensure_installed` (docs/design/lsp-installs.md Decisions 4 and
//! 6) and `format.ensure_installed` (docs/design/formatter-installs.md):
//! the servers and formatters a machine wants, said in the settings —
//! which qd keeps — and installed by kawoosh in the background,
//! one at a time on a thread of its own:
//!
//! - a name (`"yaml"`) is installed when it is not in, at the
//!   registry's latest, and then left where it is;
//! - a name at a version (`"yaml@1.15.0"`) is installed at that version,
//!   and again when the one in is another;
//! - one in already as the other kind (biome the server, wanted as a
//!   formatter) is only marked so: the same package;
//! - one kawoosh does not install (brew's, rustup's) is said once, with
//!   how to install it, when its program is not found;
//! - checks for installed packages are opt-in, independent of the lists.
//!   Automatic installs and updates share the same worker.
//!
//! A server's install that ends well starts it for the buffers that
//! missed it, as `:lsp install`'s does; a formatter's has the buffers'
//! formatters found afresh.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use kawoosh_editor::Setting;
use kawoosh_systems::WakeHandle;
use kawoosh_systems::io::{ProcCmd, ProcSpec};
use kawoosh_systems::servers::{self, Kind, Out, Package};

use crate::app::Kawoosh;
use crate::format::Install;
use crate::installers::{Attempt, Installer};
use crate::notify::{Level, Note, Show};
use crate::suggestions::{Policy, Suggestion};

/// Who the corner lines are from.
const SOURCE: &str = "lsp install";

/// A job for the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    /// Installs `package` at `version` (the latest for none) as `kind`,
    /// for the program `command`, named `name` in the list — or, one in
    /// already as the other kind and no version asked, marks it.
    Install {
        /// Only an explicit install may replace an existing executable.
        reinstall: bool,
        name: String,
        command: String,
        package: Package,
        version: Option<String>,
        kind: Kind,
        update: Option<Update>,
    },
    Check(Vec<Kind>),
}

/// What the worker says.
pub enum Said {
    Started {
        kind: Kind,
        name: String,
        what: String,
    },
    Output {
        kind: Kind,
        name: String,
        line: String,
    },
    Current {
        name: String,
        kind: Kind,
        package: Package,
    },
    Installed {
        package: Package,
        name: String,
        command: String,
        version: Option<String>,
        kind: Kind,
        /// Adding a second use to an existing record leaves binaries intact.
        marked_only: bool,
    },
    Failed {
        name: String,
        version: Option<String>,
        why: String,
        kind: Kind,
    },
    Updates(Vec<Kind>, Vec<(PathBuf, servers::Record)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProcessTask {
    InstallFormatter(String),
    UpdateFormatters,
    Install(String, Option<Package>),
    Update(Vec<String>),
}

impl ProcessTask {
    fn formatter(&self) -> bool {
        matches!(self, Self::InstallFormatter(_) | Self::UpdateFormatters)
    }

    fn name(&self) -> &str {
        match self {
            Self::InstallFormatter(name) => name,
            Self::UpdateFormatters => "formatters",
            Self::Install(command, _) => command,
            Self::Update(commands) => match commands.as_slice() {
                [command] => command,
                _ => "language servers",
            },
        }
    }

    fn commands(&self) -> &[String] {
        match self {
            Self::InstallFormatter(_) | Self::UpdateFormatters => &[],
            Self::Install(command, _) => std::slice::from_ref(command),
            Self::Update(commands) => commands,
        }
    }
}

#[derive(PartialEq)]
enum PackageRevision {
    Version(String),
    // cargo --git has no version. A successful reinstall rewrites the record.
    Unversioned(Option<std::time::SystemTime>),
}

impl PackageRevision {
    fn read(dir: &std::path::Path, version: Option<String>) -> Self {
        match version {
            Some(v) => Self::Version(v),
            None => Self::Unversioned(
                dir.join(servers::RECORD)
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok(),
            ),
        }
    }
}

/// Keep a short error for the notification while both output streams
/// go to the live log.
struct Process {
    // Keep the affected packages even if settings change while the CLI runs.
    packages: Vec<(Package, Option<PackageRevision>)>,
    attempt: Attempt,
    task: ProcessTask,
    /// Resolved language or server name, independent of the focused file.
    retry: String,
    last_error: String,
    handle: Option<kawoosh_systems::io::ProcHandle>,
    cwd: PathBuf,
    cmd: ProcCmd,
}

pub(crate) struct PackageUpdate {
    pub from: String,
    pub to: String,
}

/// A server update can restart several commands that share one package.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Update {
    from: Option<String>,
    restart: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Retry(RetryTarget);

#[derive(Clone, Debug, PartialEq, Eq)]
enum RetryTarget {
    Process(ProcessTask, ProcCmd, PathBuf),
    Managed(Job),
}

struct Managed {
    reinstall: bool,
    package: Package,
    command: String,
    attempt: Attempt,
    update: Option<Update>,
}

/// Registry results belong to the installed packages. Which tools in
/// the current project can use them is decided independently.
struct CheckedUpdates {
    records: Vec<servers::Record>,
    dirty: bool,
    announce: bool,
}

pub struct Installs {
    jobs: Option<Sender<Job>>,
    said: Receiver<Said>,
    tx: Sender<Said>,
    wake: WakeHandle,
    /// The lists as they were last acted on — the servers', the
    /// formatters' — so a settings change that does not touch them does
    /// nothing.
    seen: Option<(Vec<String>, Vec<String>)>,
    /// New ensure entries blocked by a running job. Recheck those entries
    /// once after completion, without retrying unrelated failed installs.
    deferred: HashSet<(Kind, String)>,
    /// Entries with no usable personal recipe in this project. Only these
    /// need another look when settings or the server table change.
    blocked: HashSet<(Kind, String)>,
    /// The names said once: unknown, or not kawoosh's to install.
    told: HashSet<String>,
    /// Check on opt-in, including a switch from asking to automatic.
    checked: (Policy, Policy),
    /// Each check may enqueue an automatic update when its result arrives.
    checking: usize,
    snapshots: HashMap<Kind, CheckedUpdates>,
    format_available: Vec<(Package, PackageUpdate)>,
    /// Leave a failed install or update to an explicit retry.
    attempted: HashSet<(PathBuf, Option<String>)>,
    /// An install and an update can write the same files. After either
    /// fails, wait for explicit success before automating either action.
    awaiting_retry: HashSet<PathBuf>,
    /// A deferred alias must not retry the same failed install. A new
    /// pin still requests different work in the same directory.
    failed_installs: HashMap<PathBuf, Option<String>>,
    /// Explicit installs use the high half of process IDs, above
    /// compile jobs and Lua processes. Each tracks its server command.
    next_id: u64,
    manual: HashMap<u64, Process>,
    available: HashMap<String, (Package, PackageUpdate)>,
    /// Installs on their way, by kind and name.
    busy: HashMap<(Kind, String), Managed>,
    /// `$KAWOOSH_SERVERS` as the shell saw it, for a test to read.
    pub root: Option<PathBuf>,
}

impl Installs {
    pub fn new(wake: WakeHandle) -> Self {
        let (tx, said) = channel();
        Self {
            jobs: None,
            said,
            tx,
            wake,
            seen: None,
            deferred: HashSet::new(),
            blocked: HashSet::new(),
            told: HashSet::new(),
            checked: (Policy::Never, Policy::Never),
            checking: 0,
            snapshots: HashMap::new(),
            format_available: Vec::new(),
            attempted: HashSet::new(),
            awaiting_retry: HashSet::new(),
            failed_installs: HashMap::new(),
            busy: HashMap::new(),
            next_id: 1 << 63,
            manual: HashMap::new(),
            available: HashMap::new(),
            root: servers::root(),
        }
    }

    pub(crate) fn stop_processes(&self) {
        for handle in self.manual.values().filter_map(|p| p.handle.as_ref()) {
            handle.kill();
        }
    }

    pub(crate) fn owns_process(&self, id: u64) -> bool {
        self.manual.contains_key(&id)
    }

    fn package_busy(&self, package: &Package) -> bool {
        self.busy
            .values()
            .any(|job| job.package.shares_directory(package))
            || self.manual.values().any(|job| {
                job.packages
                    .iter()
                    .any(|(p, _)| p.shares_directory(package))
            })
    }

    pub(crate) fn server_running(&self, command: &str) -> Option<&Attempt> {
        self.manual
            .values()
            .find(|p| p.task.commands().iter().any(|c| c == command))
            .map(|p| &p.attempt)
            .or_else(|| {
                self.busy.iter().find_map(|((kind, _), job)| {
                    (*kind == Kind::Server
                        && (job.command == command
                            || job
                                .update
                                .as_ref()
                                .is_some_and(|u| u.restart.iter().any(|c| c == command))))
                    .then_some(&job.attempt)
                })
            })
    }

    pub(crate) fn running_server_install(&self) -> Option<&Attempt> {
        self.manual
            .values()
            .find(|job| !job.task.formatter())
            .map(|job| &job.attempt)
            .or_else(|| {
                self.busy
                    .iter()
                    .find_map(|((kind, _), job)| (*kind == Kind::Server).then_some(&job.attempt))
            })
    }

    pub(crate) fn updating(&self) -> Option<&Attempt> {
        self.manual
            .values()
            .find(|job| matches!(job.task, ProcessTask::Update(_)))
            .map(|job| &job.attempt)
            .or_else(|| {
                self.busy.iter().find_map(|((kind, _), job)| {
                    (*kind == Kind::Server && job.update.is_some()).then_some(&job.attempt)
                })
            })
    }

    pub(crate) fn server_offer(&self, command: &str, package: &Package) -> Option<&PackageUpdate> {
        let (checked, update) = self.available.get(command)?;
        (checked == package).then_some(update)
    }

    pub(crate) fn formatter_update(&self, package: &Package) -> Option<&PackageUpdate> {
        self.format_available
            .iter()
            .find(|(p, _)| p == package)
            .map(|(_, u)| u)
    }

    pub(crate) fn clear_formatter_updates(&mut self) {
        self.format_available.clear();
    }

    pub(crate) fn formatter_running(&self) -> Option<&Attempt> {
        self.manual
            .values()
            .find(|job| job.task.formatter())
            .map(|job| &job.attempt)
            .or_else(|| {
                self.busy
                    .iter()
                    .find_map(|((kind, _), job)| (*kind == Kind::Formatter).then_some(&job.attempt))
            })
    }

    pub(crate) fn idle(&self) -> bool {
        !self.running() && self.available.is_empty()
    }

    pub(crate) fn running(&self) -> bool {
        !self.manual.is_empty()
            || !self.busy.is_empty()
            || self.checking > 0
            || !self.deferred.is_empty()
    }

    pub(crate) fn reconsider_blocked(&mut self) {
        self.deferred.extend(self.blocked.drain());
        self.reconsider_updates();
    }

    pub(crate) fn reconsider_updates(&mut self) {
        for snapshot in self.snapshots.values_mut() {
            snapshot.dirty = true;
        }
    }

    /// The worker, started on the first job: installs and checks one at
    /// a time — two npm runs in one prefix trip over each other.
    fn send(&mut self, job: Job) {
        if let Job::Install {
            reinstall,
            kind,
            name,
            command,
            package,
            update,
            version,
        } = &job
        {
            // Worker replies use this identity even if settings replace the recipe.
            if self.busy.contains_key(&(*kind, name.clone())) || self.package_busy(package) {
                return;
            }
            // Every alias and both tool kinds write to this directory.
            // A manual retry may queue again, automatic discovery may not.
            if update.is_none() || version.is_some() {
                self.attempted
                    .insert((package.install_key(), update.as_ref().and(version.clone())));
            }
            let verb = if update.is_some() {
                "Updating"
            } else {
                "Installing"
            };
            let attempt = match kind {
                Kind::Server => Installer::Server.start("LSP", format!("{verb} {command}")),
                Kind::Formatter => {
                    Installer::Formatter.start("Fmt", format!("{verb} {name} formatter"))
                }
            };
            self.busy.insert(
                (*kind, name.clone()),
                Managed {
                    reinstall: *reinstall,
                    package: package.clone(),
                    command: command.clone(),
                    attempt,
                    update: update.clone(),
                },
            );
        } else {
            self.checking += 1;
        }
        if self.jobs.is_none() {
            let (jobs, queue) = channel::<Job>();
            let (tx, wake, root) = (self.tx.clone(), self.wake.clone(), self.root.clone());
            let spawned = std::thread::Builder::new()
                .name("lsp installs".into())
                .spawn(move || {
                    let Some(root) = root else { return };
                    for job in queue {
                        work(&root, job, &tx, &wake);
                    }
                });
            if let Err(error) = spawned {
                self.enqueue_failed(job, error.to_string());
                return;
            }
            self.jobs = Some(jobs);
        }
        if let Some(j) = &self.jobs
            && let Err(err) = j.send(job)
        {
            self.jobs = None;
            self.enqueue_failed(err.0, "package worker stopped".into());
        }
    }

    fn enqueue_failed(&self, job: Job, why: String) {
        let terminal = match job {
            Job::Install {
                kind,
                name,
                version,
                ..
            } => Said::Failed {
                kind,
                name,
                version,
                why,
            },
            Job::Check(kinds) => {
                for &kind in &kinds {
                    let _ = self.tx.send(Said::Output {
                        kind,
                        name: "update check".into(),
                        line: why.clone(),
                    });
                }
                Said::Updates(kinds, vec![])
            }
        };
        let _ = self.tx.send(terminal);
        self.wake.wake();
    }
}

/// A shell recipe runs in its project. The managed CLI is the local
/// Kawoosh binary, even when the selected tab belongs to a remote host.
fn install_cwd(cmd: &ProcCmd, cwd: PathBuf) -> Option<PathBuf> {
    if matches!(cmd, ProcCmd::Argv(_)) && kawoosh_systems::fs::domain_of(&cwd).is_some() {
        None
    } else {
        Some(cwd)
    }
}

fn work(root: &std::path::Path, job: Job, tx: &Sender<Said>, wake: &WakeHandle) {
    let say = |s: Said| {
        let _ = tx.send(s);
        wake.wake();
    };
    match job {
        Job::Install {
            reinstall,
            name,
            command,
            package,
            version,
            kind,
            update,
        } => {
            // A different window may have installed the tool after it was
            // queued. Adopt that executable without changing its version.
            if update.is_none()
                && version.is_none()
                && let Some(record) = servers::installed(root, &package)
                && (!record.is(kind)
                    || (!reinstall
                        && servers::find_for_in(root, &command, Some(&package)).is_some()))
            {
                let marked = if record.is(kind) {
                    Ok(Some(record))
                } else {
                    servers::mark(root, &package, kind)
                };
                match marked {
                    Ok(Some(r)) => say(Said::Installed {
                        package,
                        name,
                        command,
                        version: r.version,
                        kind,
                        marked_only: true,
                    }),
                    Ok(None) => say(Said::Failed {
                        name,
                        version,
                        kind,
                        why: "installed package disappeared".into(),
                    }),
                    Err(why) => say(Said::Failed {
                        name,
                        version,
                        why,
                        kind,
                    }),
                }
                return;
            }
            // An external CLI install or removal may have superseded the offer
            // while the editor was open or another worker job was running.
            if let Some(from) = update.as_ref().and_then(|u| u.from.as_deref())
                && !servers::installed(root, &package).is_some_and(|r| {
                    r.is(kind)
                        && r.package == package
                        && r.version.as_deref().unwrap_or("?") == from
                })
            {
                say(Said::Output {
                    kind,
                    name: name.clone(),
                    line: "The installed package changed. Skipped the old update.".into(),
                });
                say(Said::Current {
                    name,
                    kind,
                    package,
                });
                return;
            }
            let version = if update.is_some() && version.is_none() {
                match servers::latest_managed(root, &package) {
                    Ok(v) => v,
                    Err(why) => {
                        say(Said::Failed {
                            name,
                            version,
                            why,
                            kind,
                        });
                        return;
                    }
                }
            } else {
                version
            };
            if update.is_some()
                && let Some(v) = &version
                && servers::installed(root, &package)
                    .is_some_and(|r| r.is(kind) && r.version.as_ref() == Some(v))
            {
                say(Said::Output {
                    kind,
                    name: name.clone(),
                    line: format!("{v} is already installed"),
                });
                say(Said::Current {
                    name,
                    kind,
                    package,
                });
                return;
            }
            let what = match &version {
                Some(v) => format!("{} {v}", package.describe()),
                None => package.describe(),
            };
            say(Said::Started {
                kind,
                name: name.clone(),
                what,
            });
            let mut log = |line: &str| {
                say(Said::Output {
                    kind,
                    name: name.clone(),
                    line: line.into(),
                })
            };
            match servers::install(
                root,
                &package,
                version.as_deref(),
                kind,
                Out::Logged(&mut log),
            ) {
                Ok((_, version)) => say(Said::Installed {
                    package,
                    name,
                    command,
                    version,
                    kind,
                    marked_only: false,
                }),
                Err(why) => say(Said::Failed {
                    name,
                    version,
                    why,
                    kind,
                }),
            }
        }
        Job::Check(kinds) => {
            let report = servers::check_kinds(root, servers::CHECK_EVERY, &kinds);
            for (affected, line) in report.failures {
                for kind in affected {
                    say(Said::Output {
                        kind,
                        name: "update check".into(),
                        line: line.clone(),
                    });
                }
            }
            say(Said::Updates(kinds, report.updates));
        }
    }
}

/// The names `KEY` (`lsp.ensure_installed`, `format.ensure_installed`)
/// lists, as written.
fn wanted(app: &Kawoosh, key: &str) -> Vec<String> {
    match app.own_setting(key) {
        Some(Setting::List(l)) => l
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Setting::Str(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// What one entry of a list asks, worked out from its def.
enum Wanted {
    /// A package kawoosh installs, for the program `command`.
    Package { command: String, package: Package },
    /// Not kawoosh's to install: said once, when `command` is not on the
    /// PATH, with how to get it.
    Elsewhere { command: String, how: String },
    /// No such server or formatter, or a def that does not read.
    Unknown(String),
}

struct PersonalTools {
    servers: Vec<kawoosh_systems::lsp::ServerDef>,
    formatters: Vec<crate::format::Formatter>,
}

impl PersonalTools {
    // A project cannot reinterpret a personal version pin as a literal
    // tool name or vice versa.
    fn target<'a>(&self, kind: Kind, entry: &'a str) -> (&'a str, Option<&'a str>) {
        crate::lsp_cli::install_target(entry, |name| match kind {
            Kind::Server => crate::lsp_cli::def_of(&self.servers, name).is_ok(),
            Kind::Formatter => self.formatters.iter().any(|def| def.name == name),
        })
    }
}

impl Kawoosh {
    pub(crate) fn process_task_running(&self, task: &ProcessTask) -> bool {
        self.lsp_installs
            .manual
            .values()
            .any(|job| &job.task == task)
            || self.terms.spawned.iter().any(|(id, pane)| {
                pane.install.as_ref() == Some(task) && !self.terms.done.contains_key(id)
            })
    }

    /// Retry the exact failed work. Never resolve a command in the project
    /// that happens to have focus when the user clicks the notification.
    pub(crate) fn retry_install(&mut self, retry: Retry, command: String) {
        match retry.0 {
            RetryTarget::Process(task, cmd, cwd) => {
                self.start_install_process_in(task, cmd, command, cwd);
            }
            RetryTarget::Managed(job) => {
                if let Job::Install {
                    name,
                    package,
                    kind,
                    ..
                } = &job
                    && self.lsp_installs.root.is_some()
                    && !self.lsp_installs.package_busy(package)
                    && !self.lsp_installs.busy.contains_key(&(*kind, name.clone()))
                {
                    self.lsp_installs.send(job);
                }
            }
        }
    }

    /// Both kinds of shell recipe require a manual action. An interactive
    /// recipe owns a kept terminal so the user can answer prompts and rerun it.
    pub(crate) fn start_shell_install(
        &mut self,
        task: ProcessTask,
        line: String,
        interactive: bool,
        retry: String,
    ) {
        if self.process_task_running(&task) {
            self.ed.message = format!("{} installation already in progress", task.name());
            return;
        }
        if !interactive {
            self.start_install_process(task, ProcCmd::Shell(line), retry);
        } else if let Some(id) = self.spawn_bang(&line, &self.cwd.clone()) {
            self.terms.spawned.entry(id).or_default().install = Some(task);
            self.fill_or_open(self.terminal_place(), crate::layout::Content::Terminal(id));
        }
    }

    /// Stream both outputs through the same project-aware runner as
    /// compile jobs. No terminal or open stdin for interactive prompts.
    pub(crate) fn start_install_process(&mut self, task: ProcessTask, cmd: ProcCmd, retry: String) {
        self.start_install_process_in(task, cmd, retry, self.cwd.clone());
    }

    fn start_install_process_in(
        &mut self,
        task: ProcessTask,
        cmd: ProcCmd,
        retry: String,
        cwd: PathBuf,
    ) {
        if self.process_task_running(&task) {
            self.ed.message = format!("{} installation already in progress", task.name());
            return;
        }
        let packages = match &task {
            ProcessTask::UpdateFormatters | ProcessTask::Update(_) => {
                let kind = if task.formatter() {
                    Kind::Formatter
                } else {
                    Kind::Server
                };
                self.lsp_installs
                    .root
                    .as_ref()
                    .map(|root| {
                        servers::installed_in(root)
                            .into_iter()
                            .filter(|(_, record)| record.is(kind))
                            .map(|(dir, record)| {
                                (
                                    record.package,
                                    Some(PackageRevision::read(&dir, record.version)),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
            ProcessTask::Install(_, package) => {
                package.iter().cloned().map(|p| (p, None)).collect()
            }
            ProcessTask::InstallFormatter(_) => Vec::new(),
        };
        if packages
            .iter()
            .any(|(p, _)| self.lsp_installs.package_busy(p))
        {
            self.ed.message = "a package install or update is already running".into();
            return;
        }
        if let ProcessTask::Install(_, Some(package)) = &task {
            // A failed manual pin must not fall through to an automatic
            // install of the latest release when the file gains focus.
            self.lsp_installs
                .attempted
                .insert((package.install_key(), None));
        }
        let attempt = match &task {
            ProcessTask::InstallFormatter(name) => {
                let title = format!("Installing {name} formatter");
                self.format.log.push(&title);
                Installer::Formatter.start("Fmt", title)
            }
            ProcessTask::UpdateFormatters => {
                if self.lsp_installs.formatter_running().is_some() {
                    return;
                }
                self.format.log.push("Updating formatters…");
                Installer::Formatter.start("Fmt", "Updating formatters")
            }
            _ => {
                let verb = if matches!(task, ProcessTask::Update(_)) {
                    "Updating"
                } else {
                    "Installing"
                };
                self.lsp.logs.install_line(task.name(), &format!("{verb}…"));
                Installer::Server.start("LSP", format!("{verb} {}", task.name()))
            }
        };
        let id = self.lsp_installs.next_id;
        self.lsp_installs.next_id += 1;
        self.lsp_installs.manual.insert(
            id,
            Process {
                packages,
                attempt,
                task,
                retry,
                last_error: String::new(),
                handle: None,
                cwd: cwd.clone(),
                cmd: cmd.clone(),
            },
        );
        self.pending_jobs += 1;
        let spec = ProcSpec {
            cwd: install_cwd(&cmd, cwd),
            cmd,
            stdin: None,
            whole: false,
            split_err: true,
            env: Vec::new(),
        };
        match self.io.run_command(id, spec) {
            Ok(handle) => self.lsp_installs.manual.get_mut(&id).unwrap().handle = Some(handle),
            Err(e) => self.finish_install_process(id, Err(e.to_string())),
        }
    }

    pub(crate) fn install_process_output(&mut self, id: u64, line: &str, stderr: bool) {
        let Some(job) = self.lsp_installs.manual.get_mut(&id) else {
            return;
        };
        if job.task.formatter() {
            self.format.log.push(line);
        } else {
            self.lsp.logs.install_line(job.task.name(), line);
        }
        if stderr && !line.trim().is_empty() {
            job.last_error = line.trim().chars().take(160).collect();
        }
    }

    pub(crate) fn finish_install_process(&mut self, id: u64, result: Result<(), String>) {
        let Some(Process {
            packages,
            task,
            retry,
            last_error,
            cwd,
            cmd,
            ..
        }) = self.lsp_installs.manual.remove(&id)
        else {
            return;
        };
        self.pending_jobs = self.pending_jobs.saturating_sub(1);
        let target = Some(Retry(RetryTarget::Process(task.clone(), cmd, cwd)));
        // A bulk CLI run tries every package, even after one fails. Keep
        // the failing offers and refresh the ones it already replaced.
        let packages: Vec<_> = packages
            .into_iter()
            .filter_map(|(package, before)| {
                if result.is_ok() {
                    return Some(package);
                }
                if let Some(before) = before
                    && let Some(root) = &self.lsp_installs.root
                    && let Some(after) = servers::installed(root, &package)
                    && PackageRevision::read(&package.dir(root), after.version) != before
                {
                    Some(package)
                } else {
                    self.lsp_installs
                        .awaiting_retry
                        .insert(package.install_key());
                    None
                }
            })
            .collect();
        if result.is_err() && !packages.is_empty() {
            self.refresh_installed_tools(vec![], &packages, task.formatter());
        }
        match result {
            Ok(()) => self.install_process_succeeded(&task, &packages),
            Err(why) if task.formatter() => {
                let verb = if matches!(task, ProcessTask::UpdateFormatters) {
                    "update"
                } else {
                    "install"
                };
                self.format.log.push(&why);
                let message = format!("Could not {verb} {} ({why})\n{last_error}", task.name());
                self.notify_with(
                    Installer::Formatter
                        .failure(
                            Note::new(Level::Error, message.trim())
                                .source(format!("format {verb}")),
                            Some(retry),
                        )
                        .with_retry_target(target.map(crate::installers::Retry::Tool)),
                );
            }
            Err(why) => self.server_install_failed(
                task.name(),
                &why,
                &last_error,
                matches!(task, ProcessTask::Update(_)),
                retry,
                target,
            ),
        }
    }

    pub(crate) fn install_process_succeeded(&mut self, task: &ProcessTask, packages: &[Package]) {
        match task {
            ProcessTask::InstallFormatter(name) => {
                self.format.log.push(&format!("Installed {name}"))
            }
            ProcessTask::UpdateFormatters => {
                self.format.log.push("Formatters updated");
                self.lsp_installs.clear_formatter_updates();
            }
            ProcessTask::Install(..) | ProcessTask::Update(_) => {
                let verb = if matches!(task, ProcessTask::Update(_)) {
                    "Updated"
                } else {
                    "Installed"
                };
                self.lsp.logs.install_line(task.name(), verb);
            }
        }
        self.refresh_installed_tools(task.commands().to_vec(), packages, task.formatter());
    }

    /// A single installation (e.g. Biome) can serve multiple language
    /// servers and formatters. Invalidate all consumers together.
    fn refresh_installed_tools(
        &mut self,
        mut commands: Vec<String>,
        packages: &[Package],
        formatter: bool,
    ) {
        let affected = |p: &Package| packages.iter().any(|other| p.shares_directory(other));
        if !packages.is_empty() {
            for package in packages {
                let key = package.install_key();
                self.lsp_installs.failed_installs.remove(&key);
                self.lsp_installs.awaiting_retry.remove(&key);
            }
            self.lsp_installs.available.retain(|_, (p, _)| !affected(p));
            self.lsp_installs
                .format_available
                .retain(|(p, _)| !affected(p));
            for def in &self.lsp.defs {
                if def.package.as_ref().is_some_and(affected) && !commands.contains(&def.command) {
                    commands.push(def.command.clone());
                }
            }
        }
        if formatter
            || (!packages.is_empty()
                && crate::format::defs(&self.ed.settings)
                    .iter()
                    .any(|d| d.package().is_some_and(affected)))
        {
            self.reload_probes();
        }
        for command in &commands {
            self.lsp_installs.available.remove(command);
        }
        if !commands.is_empty() {
            self.lsp_restart_commands(commands);
        }
    }

    fn server_install_failed(
        &mut self,
        name: &str,
        why: &str,
        detail: &str,
        updating: bool,
        retry: String,
        target: Option<Retry>,
    ) {
        let verb = if updating { "update" } else { "install" };
        self.lsp.logs.install_line(name, why);
        let reason = why.lines().next().unwrap_or_default();
        let mut message = format!("Could not {verb} {name} ({reason})");
        if !detail.is_empty() {
            message.push('\n');
            message.push_str(detail);
        }
        self.notify_with(
            Installer::Server
                .failure(
                    Note::new(Level::Error, message).source(format!("lsp {verb}")),
                    Some(retry),
                )
                .with_retry_target(target.map(crate::installers::Retry::Tool)),
        );
    }

    // Plugin names can contain a dot. Look them up literally. Removing
    // a nested setting can leave an empty install table in this layer.
    fn project_recipe(&self, group: &str, name: &str) -> bool {
        let Some(Setting::Table(defs)) = self
            .ed
            .settings
            .layer_value(kawoosh_editor::Layer::Project, group)
        else {
            return false;
        };
        match defs.get(name).and_then(|def| def.get("install")) {
            None => false,
            Some(Setting::Table(recipe)) => !recipe.is_empty(),
            Some(_) => true,
        }
    }

    pub(crate) fn project_server_recipe(&self, name: &str) -> bool {
        self.project_recipe("lsp", name)
    }

    pub(crate) fn project_formatter_recipe(&self, name: &str) -> bool {
        self.project_recipe("format", name)
    }

    fn personal_tools(&self) -> PersonalTools {
        let mut personal = self.ed.settings.clone();
        personal.replace(kawoosh_editor::Layer::Project, vec![]);
        PersonalTools {
            servers: self.server_table(&personal, true).0,
            formatters: crate::format::defs(&personal),
        }
    }

    /// Resolve aliases and packages shared between a formatter and a
    /// server before deciding whether an automatic job may change one.
    fn ensured_package(&self, package: &Package, pinned_only: bool) -> bool {
        let Some((servers, formatters)) = &self.lsp_installs.seen else {
            return false;
        };
        if servers.is_empty() && formatters.is_empty() {
            return false;
        }
        // Runtime definitions may be disabled or replaced by the project.
        // A personal pin still owns the package shared with another tool.
        let tools = self.personal_tools();
        [(Kind::Server, servers), (Kind::Formatter, formatters)]
            .into_iter()
            .any(|(kind, list)| {
                list.iter().any(|entry| {
                    let (name, version) = tools.target(kind, entry);
                    if pinned_only && version.is_none() {
                        return false;
                    }
                    let personal = match kind {
                        Kind::Server => crate::lsp_cli::def_of(&tools.servers, name)
                            .ok()
                            .and_then(|d| d.package.as_ref()),
                        Kind::Formatter => tools
                            .formatters
                            .iter()
                            .find(|d| d.name == name)
                            .and_then(|d| d.package()),
                    };
                    personal.is_some_and(|p| p.shares_directory(package))
                        || matches!(self.wanted_install(&tools, kind, name),
                            Wanted::Package {package: p, ..} if p.shares_directory(package))
                })
            })
    }

    /// Only managed packages are safe to install unattended. An explicit
    /// ensure entry already owns the initial attempt, including its pin.
    pub(crate) fn auto_install_server(&mut self, def: kawoosh_systems::lsp::ServerDef) {
        let Some(package) = def.package else { return };
        if self.lsp_installs.root.is_none()
            || self.lsp_installs.package_busy(&package)
            || self
                .lsp_installs
                .awaiting_retry
                .contains(&package.install_key())
            || !Suggestion::Server(&def.language).automatic(self)
            || self
                .lsp_installs
                .attempted
                .contains(&(package.install_key(), None))
            || self.ensured_package(&package, false)
        {
            return;
        }
        self.queue_missing_tool(Kind::Server, def.language, def.command, package);
    }

    /// The CLI cannot tell the editor whether it installed a binary or
    /// only added a role. Let the worker handle existing formatter packages.
    pub(crate) fn add_server_role(
        &mut self,
        def: &kawoosh_systems::lsp::ServerDef,
        package: &Package,
    ) -> bool {
        let Some(root) = &self.lsp_installs.root else {
            return false;
        };
        if servers::installed(root, package).is_none_or(|r| r.is(Kind::Server)) {
            return false;
        }
        self.queue_missing_tool(
            Kind::Server,
            def.language.clone(),
            def.command.clone(),
            package.clone(),
        );
        true
    }

    fn queue_missing_tool(&mut self, kind: Kind, name: String, command: String, package: Package) {
        self.lsp_installs.send(Job::Install {
            reinstall: false,
            name,
            command,
            package,
            version: None,
            kind,
            update: None,
        });
    }

    pub(crate) fn queue_formatter(
        &mut self,
        name: &str,
        command: &str,
        package: &Package,
        version: Option<&str>,
        updating: bool,
    ) {
        if self.lsp_installs.root.is_none() {
            self.ed.message = "format: no managed package directory".into();
            return;
        }
        if self
            .lsp_installs
            .busy
            .contains_key(&(Kind::Formatter, name.into()))
            || self.lsp_installs.package_busy(package)
        {
            return;
        }
        self.lsp_installs.send(Job::Install {
            reinstall: !updating,
            name: name.into(),
            command: command.into(),
            package: package.clone(),
            version: version.map(str::to_owned),
            kind: Kind::Formatter,
            update: updating.then(|| Update {
                from: self
                    .lsp_installs
                    .formatter_update(package)
                    .map(|u| u.from.clone()),
                restart: Vec::new(),
            }),
        });
    }

    pub(crate) fn queue_server_update(
        &mut self,
        def: &kawoosh_systems::lsp::ServerDef,
        package: &Package,
        version: Option<String>,
    ) {
        if self.lsp_installs.root.is_none() {
            self.ed.message = "lsp: no managed package directory".into();
            return;
        }
        if self.lsp_installs.package_busy(package)
            || self.server_install_running(&def.command)
            || self
                .lsp_installs
                .busy
                .contains_key(&(Kind::Server, def.language.clone()))
        {
            self.ed.message = "lsp update: a package install or update is already running".into();
            return;
        }
        let restart = self
            .lsp
            .defs
            .iter()
            .filter(|d| d.package.as_ref() == Some(package))
            .map(|d| d.command.clone())
            .collect();
        self.lsp_installs.send(Job::Install {
            reinstall: false,
            name: def.language.clone(),
            command: def.command.clone(),
            package: package.clone(),
            version,
            kind: Kind::Server,
            update: Some(Update {
                from: self
                    .lsp_installs
                    .server_offer(&def.command, package)
                    .map(|u| u.from.clone()),
                restart,
            }),
        });
    }

    fn auto_install_formatter(&mut self) {
        if self.transfer_policy("format.install") != Policy::Auto
            || self.lsp_installs.root.is_none()
        {
            return;
        }
        let Some(target) = self.focused_formatter_target().filter(|t| t.missing) else {
            return;
        };
        let Install::Package(package) = &target.install else {
            return;
        };
        let key = (package.install_key(), None);
        if !Suggestion::Formatter(&target.name).automatic(self)
            || self.lsp_installs.package_busy(package)
            || self.lsp_installs.awaiting_retry.contains(&key.0)
            || self.lsp_installs.attempted.contains(&key)
            || self.ensured_package(package, false)
        {
            return;
        }
        if !self.formatter_still_missing(target) {
            self.forget_worked_out();
            return;
        }
        let (name, command, package) =
            (target.name.clone(), target.command.clone(), package.clone());
        self.queue_missing_tool(Kind::Formatter, name, command, package);
    }

    /// Checks are independent of the lists. Queue them after ensures so
    /// the checked records reflect any explicit version change.
    pub(crate) fn sync_lsp_installs(&mut self) {
        self.sync_ensured_packages();
        self.auto_install_formatter();
        let checks = (
            self.transfer_policy("lsp.update"),
            self.transfer_policy("format.update"),
        );
        let previous = self.lsp_installs.checked;
        if checks == previous || self.lsp_installs.root.is_none() {
            return;
        }
        self.lsp_installs.checked = checks;
        let mut kinds = Vec::new();
        if checks.0 == Policy::Never {
            self.lsp_installs.snapshots.remove(&Kind::Server);
            self.lsp_installs.available.clear();
        } else if checks.0 != previous.0 {
            kinds.push(Kind::Server);
        }
        if checks.1 == Policy::Never {
            self.lsp_installs.snapshots.remove(&Kind::Formatter);
            self.lsp_installs.clear_formatter_updates();
        } else if checks.1 != previous.1 {
            kinds.push(Kind::Formatter);
        }
        if !kinds.is_empty() {
            self.lsp_installs.send(Job::Check(kinds));
        }
    }

    fn sync_ensured_packages(&mut self) {
        let lists = (
            wanted(self, "lsp.ensure_installed"),
            wanted(self, "format.ensure_installed"),
        );
        let same = self.lsp_installs.seen.as_ref() == Some(&lists);
        if !same {
            self.lsp_installs.blocked.clear();
        }
        if same
            && (self.lsp_installs.deferred.is_empty()
                || !self.lsp_installs.busy.is_empty()
                || !self.lsp_installs.manual.is_empty())
        {
            return;
        }
        let deferred = std::mem::take(&mut self.lsp_installs.deferred);
        let previous = self.lsp_installs.seen.replace(lists.clone());
        if lists.0.is_empty() && lists.1.is_empty() {
            return;
        }
        let Some(root) = self.lsp_installs.root.clone() else {
            return;
        };
        // A pin takes priority over every unpinned alias, even one in
        // the other list. A duplicate must not defer itself indefinitely.
        let mut entries: Vec<_> = [(Kind::Server, &lists.0), (Kind::Formatter, &lists.1)]
            .into_iter()
            .flat_map(|(kind, list)| list.iter().map(move |entry| (kind, entry)))
            .collect();
        let tools = self.personal_tools();
        entries.sort_by_key(|(kind, entry)| tools.target(*kind, entry).1.is_none());
        let mut considered = HashSet::new();
        for (kind, entry) in entries {
            if !considered.insert((kind, entry))
                || (same && !deferred.contains(&(kind, entry.clone())))
            {
                continue;
            }
            let (name, version) = tools.target(kind, entry);
            let told = format!("{}.{entry}", kind.verb());
            let (command, package) = match self.wanted_install(&tools, kind, name) {
                Wanted::Package { command, package } => (command, package),
                Wanted::Elsewhere { command, how } => {
                    self.lsp_installs.blocked.insert((kind, entry.clone()));
                    if kawoosh_systems::io::on_path(&command) == Some(false) {
                        self.tell(
                            &told,
                            Level::Info,
                            format!("`{command}` is not one kawoosh installs: {how}"),
                        );
                    }
                    continue;
                }
                Wanted::Unknown(why) => {
                    self.lsp_installs.blocked.insert((kind, entry.clone()));
                    self.tell(
                        &told,
                        Level::Warn,
                        format!("{}.ensure_installed: {why}", kind.verb()),
                    );
                    continue;
                }
            };
            if self.lsp_installs.package_busy(&package)
                || self
                    .lsp_installs
                    .busy
                    .contains_key(&(kind, name.to_owned()))
            {
                self.lsp_installs.deferred.insert((kind, entry.clone()));
                continue;
            }
            // An edit to another entry is not a retry of this one.
            let retained = previous
                .as_ref()
                .is_some_and(|(servers, formatters)| match kind {
                    Kind::Server => servers.contains(entry),
                    Kind::Formatter => formatters.contains(entry),
                });
            if retained
                && self
                    .lsp_installs
                    .failed_installs
                    .get(&package.install_key())
                    .is_some_and(|failed| failed.as_deref() == version)
            {
                continue;
            }
            let due = match (servers::installed(&root, &package), version) {
                (None, None) => !self.ensured_package(&package, true),
                (None, Some(_)) => true,
                (Some(r), Some(v)) => r.version.as_deref() != Some(v) || !r.is(kind),
                (Some(r), None) => !r.is(kind),
            };
            if due {
                self.lsp_installs.send(Job::Install {
                    reinstall: false,
                    name: name.to_string(),
                    command,
                    package,
                    version: version.map(str::to_string),
                    kind,
                    update: None,
                });
            }
        }
    }

    /// What `name` in `kind`'s list asks: a server by its `lsp.NAME` or
    /// a language it serves, a formatter by its `format.NAME`.
    fn wanted_install(&self, personal: &PersonalTools, kind: Kind, name: &str) -> Wanted {
        match kind {
            Kind::Server => {
                // Resolve the alias in personal settings first. Projects
                // can disable servers or add aliases to unrelated ones.
                let runtime = crate::lsp_cli::def_of(&personal.servers, name)
                    .ok()
                    .and_then(|wanted| {
                        self.lsp.defs.iter().find(|d| d.language == wanted.language)
                    });
                let Some(def) = runtime else {
                    return Wanted::Unknown(format!("no language server for {name}"));
                };
                if self.project_server_recipe(&def.language) {
                    return Wanted::Unknown(format!("project recipe requires :lsp install {name}"));
                }
                match &def.package {
                    Some(p) => Wanted::Package {
                        command: def.command.clone(),
                        package: p.clone(),
                    },
                    None => Wanted::Elsewhere {
                        command: def.command.clone(),
                        how: if def.install.is_empty() {
                            "install it and put it on the PATH".to_string()
                        } else {
                            format!(":lsp install {} ({})", def.language, def.install)
                        },
                    },
                }
            }
            Kind::Formatter => {
                if self.project_formatter_recipe(name) {
                    return Wanted::Unknown(format!(
                        "project recipe requires :format install {name}"
                    ));
                }
                let all = crate::format::defs(&self.ed.settings);
                let Some(def) = all.into_iter().find(|d| d.name == name) else {
                    return Wanted::Unknown(format!("no formatter {name} (format.{name})"));
                };
                match def.install {
                    Some(Ok(Install::Package(package))) => Wanted::Package {
                        command: def.cmd,
                        package,
                    },
                    Some(Ok(Install::Shell { line, .. })) => Wanted::Elsewhere {
                        command: def.cmd,
                        how: format!(":format install {name} ({line})"),
                    },
                    Some(Err(e)) => Wanted::Unknown(format!("format.{name}.install: {e}")),
                    None => Wanted::Elsewhere {
                        command: def.cmd,
                        how: "install it and put it on the PATH".to_string(),
                    },
                }
            }
        }
    }

    /// A word about `entry`, once a session, in the corner.
    fn tell(&mut self, entry: &str, level: Level, text: String) {
        if self.lsp_installs.told.insert(entry.to_string()) {
            self.notify_with(Note::new(level, text).source(SOURCE).show(Show::Corner));
        }
    }

    /// Remember the exact release the registry offered. Shared packages
    /// are installed once and every affected command is restarted.
    fn server_update(&mut self, package: &Package, from: &str, to: &str) -> bool {
        let defs: Vec<_> = self
            .lsp
            .defs
            .iter()
            .filter(|def| {
                def.package.as_ref() == Some(package) && !self.project_server_recipe(&def.language)
            })
            .collect();
        if defs.iter().any(|d| self.server_install_running(&d.command)) {
            return false;
        }
        for d in &defs {
            self.lsp_installs.available.insert(
                d.command.clone(),
                (
                    package.clone(),
                    PackageUpdate {
                        from: from.into(),
                        to: to.into(),
                    },
                ),
            );
        }
        if let Some(def) = defs
            .iter()
            .copied()
            .find(|d| Suggestion::ServerUpdate(&d.language, to).automatic(self))
            && self.can_auto_update(package, from, to)
            && !self
                .lsp_installs
                .attempted
                .contains(&(package.install_key(), Some(to.into())))
        {
            self.queue_server_update(&def.clone(), package, Some(to.into()));
            return false;
        }
        defs.iter().any(|d| {
            Suggestion::ServerUpdate(&d.language, to)
                .visible(self)
                .is_some()
        })
    }

    /// Only move a known version forward automatically. A pin in
    /// either ensure list protects a package shared by both tools.
    fn can_auto_update(&self, package: &Package, from: &str, to: &str) -> bool {
        let parse = |v: &str| semver::Version::parse(v.strip_prefix('v').unwrap_or(v));
        matches!((parse(from), parse(to)), (Ok(a), Ok(b)) if b.cmp_precedence(&a).is_gt())
            && !self
                .lsp_installs
                .awaiting_retry
                .contains(&package.install_key())
            && !self.ensured_package(package, true)
    }

    fn offer_formatter_update(&mut self, package: &Package, from: &str, to: &str) -> bool {
        let defs = crate::format::defs(&self.ed.settings);
        let matches: Vec<_> = defs
            .iter()
            .filter(|def| {
                def.enabled
                    && !def.lua
                    && def.package() == Some(package)
                    && !self.project_formatter_recipe(&def.name)
            })
            .collect();
        if matches.is_empty()
            || matches.iter().any(|d| {
                self.lsp_installs
                    .busy
                    .contains_key(&(Kind::Formatter, d.name.clone()))
            })
        {
            return false;
        }
        self.lsp_installs
            .format_available
            .retain(|(p, _)| p != package);
        self.lsp_installs.format_available.push((
            package.clone(),
            PackageUpdate {
                from: from.into(),
                to: to.into(),
            },
        ));
        if let Some(def) = matches
            .iter()
            .copied()
            .find(|d| Suggestion::FormatterUpdate(&d.name, to).automatic(self))
            && self.can_auto_update(package, from, to)
            && !self
                .lsp_installs
                .attempted
                .contains(&(package.install_key(), Some(to.into())))
        {
            self.queue_formatter(&def.name, &def.cmd, package, Some(to), true);
            return false;
        }
        matches.iter().any(|d| {
            Suggestion::FormatterUpdate(&d.name, to)
                .visible(self)
                .is_some()
        })
    }

    /// What the worker said since the last frame. Both kinds keep the
    /// status line busy until completion and send details to their logs.
    pub(crate) fn drain_lsp_installs(&mut self) {
        let said: Vec<Said> = self.lsp_installs.said.try_iter().collect();
        for s in said {
            match s {
                Said::Started { name, what, kind } => {
                    let Some(job) = self.lsp_installs.busy.get_mut(&(kind, name.clone())) else {
                        continue;
                    };
                    job.attempt.progress(Some(&what), None);
                    let verb = if job.update.is_some() {
                        "Updating"
                    } else {
                        "Installing"
                    };
                    match kind {
                        Kind::Server => self
                            .lsp
                            .logs
                            .install_line(&name, &format!("{verb} {what}…")),
                        Kind::Formatter => {
                            self.format.log.push(&format!("{verb} {name} via {what}…"))
                        }
                    }
                }
                Said::Output { kind, name, line } => match kind {
                    Kind::Server => self.lsp.logs.install_line(&name, &line),
                    Kind::Formatter => self.format.log.push(&format!("{name}: {line}")),
                },
                Said::Current {
                    name,
                    kind,
                    package,
                } => {
                    self.lsp_installs.busy.remove(&(kind, name));
                    self.lsp_installs
                        .awaiting_retry
                        .remove(&package.install_key());
                    self.lsp_installs
                        .available
                        .retain(|_, (p, _)| !p.shares_directory(&package));
                    self.lsp_installs
                        .format_available
                        .retain(|(p, _)| !p.shares_directory(&package));
                }
                Said::Installed {
                    name,
                    command,
                    version,
                    kind,
                    package,
                    marked_only,
                } => {
                    let update = self
                        .lsp_installs
                        .busy
                        .remove(&(kind, name.clone()))
                        .and_then(|job| job.update);
                    let verb = if update.is_some() {
                        "Updated"
                    } else {
                        "Installed"
                    };
                    let commands = match kind {
                        Kind::Server => {
                            self.lsp.logs.install_line(&name, verb);
                            update.map_or_else(|| vec![command], |u| u.restart)
                        }
                        Kind::Formatter => {
                            self.format.log.push(&format!(
                                "{verb} {name} {}",
                                version.as_deref().unwrap_or("")
                            ));
                            Vec::new()
                        }
                    };
                    // A mark makes the tool available in one more role.
                    // Other consumers still run exactly the same version.
                    let changed = if marked_only {
                        &[][..]
                    } else {
                        std::slice::from_ref(&package)
                    };
                    self.refresh_installed_tools(commands, changed, kind == Kind::Formatter);
                }
                Said::Failed {
                    name,
                    version,
                    why,
                    kind,
                } => {
                    let job = self.lsp_installs.busy.remove(&(kind, name.clone()));
                    let updating = job.as_ref().is_some_and(|j| j.update.is_some());
                    if let Some(job) = &job {
                        let key = job.package.install_key();
                        self.lsp_installs.awaiting_retry.insert(key.clone());
                        if !updating {
                            self.lsp_installs
                                .failed_installs
                                .insert(key, version.clone());
                        }
                    }
                    let target = job.map(|j| {
                        Retry(RetryTarget::Managed(Job::Install {
                            reinstall: j.reinstall,
                            name: name.clone(),
                            command: j.command,
                            package: j.package,
                            kind,
                            version: version.clone(),
                            update: j.update,
                        }))
                    });
                    if kind == Kind::Server {
                        let retry = match version {
                            _ if updating => format!("lsp update {name}"),
                            Some(v) => format!("lsp install {name}@{v}"),
                            None => format!("lsp install {name}"),
                        };
                        self.server_install_failed(&name, &why, "", updating, retry, target);
                        continue;
                    }
                    let verb = if updating { "update" } else { "install" };
                    let retry = match version {
                        Some(v) if !updating => format!("format install {name}@{v}"),
                        _ => format!("format {verb} {name}"),
                    };
                    self.format.log.push(&format!("{name}: {why}"));
                    let reason = why.lines().next().unwrap_or_default();
                    self.notify_with(
                        Installer::Formatter
                            .failure(
                                Note::new(
                                    Level::Error,
                                    format!("Could not {verb} {name} ({reason})"),
                                )
                                .source(format!("format {verb}")),
                                Some(retry),
                            )
                            .with_retry_target(target.map(crate::installers::Retry::Tool)),
                    );
                }
                Said::Updates(kinds, list) => {
                    self.lsp_installs.checking = self.lsp_installs.checking.saturating_sub(1);
                    for kind in kinds {
                        if self.transfer_policy(&format!("{}.update", kind.verb())) == Policy::Never
                        {
                            continue;
                        }
                        self.lsp_installs.snapshots.insert(
                            kind,
                            CheckedUpdates {
                                records: list
                                    .iter()
                                    .filter(|(_, r)| r.is(kind))
                                    .map(|(_, r)| r.clone())
                                    .collect(),
                                dirty: true,
                                announce: true,
                            },
                        );
                    }
                }
            }
        }
        // The job that just finished may have held up a personal pin.
        // Headless waits also drain this queue without another frame.
        if !self.lsp_installs.deferred.is_empty() {
            self.sync_ensured_packages();
        }
        self.apply_checked_updates();
    }

    /// A check may finish while another job is adding a role to the same
    /// package. Wait for its record to settle, then validate the release
    /// independently of changes to the other role. Settings changes reuse
    /// the same snapshots without polling or repeating announcements.
    fn apply_checked_updates(&mut self) {
        let jobs = &self.lsp_installs;
        if !jobs.busy.is_empty()
            || !jobs.manual.is_empty()
            || jobs.checking != 0
            || !jobs.snapshots.values().any(|s| s.dirty)
        {
            return;
        }
        let Some(root) = jobs.root.clone() else {
            return;
        };
        let mut kinds = Kind::ALL;
        if self.transfer_policy("format.update") == Policy::Auto
            && self.transfer_policy("lsp.update") != Policy::Auto
        {
            kinds.reverse();
        }
        let mut announced = HashSet::new();
        for kind in kinds {
            let Some(snapshot) = self
                .lsp_installs
                .snapshots
                .get_mut(&kind)
                .filter(|s| s.dirty)
            else {
                continue;
            };
            snapshot.dirty = false;
            let announce = std::mem::take(&mut snapshot.announce);
            snapshot.records.retain(|record| {
                servers::installed(&root, &record.package).is_some_and(|current| {
                    current.is(kind)
                        && current.package == record.package
                        && current.version == record.version
                        && current.latest == record.latest
                        && current.checked == record.checked
                })
            });
            let records = snapshot.records.clone();
            match kind {
                Kind::Server => self.lsp_installs.available.clear(),
                Kind::Formatter => self.lsp_installs.clear_formatter_updates(),
            }
            let mut names = Vec::new();
            for record in records {
                if self.lsp_installs.package_busy(&record.package) {
                    // The other kind just queued a shared automatic update.
                    self.lsp_installs.snapshots.get_mut(&kind).unwrap().dirty = true;
                    continue;
                }
                let Some(to) = record.update() else { continue };
                let from = record.version.as_deref().unwrap_or("?");
                let visible = match kind {
                    Kind::Server => self.server_update(&record.package, from, to),
                    Kind::Formatter => self.offer_formatter_update(&record.package, from, to),
                };
                if visible && announce && announced.insert(record.package.install_key()) {
                    let name = crate::lsp_cli::dir_name(&record.package.dir(&root));
                    names.push(format!("{name} {from} → {to}"));
                }
            }
            if !names.is_empty() {
                let text = format!(
                    "{} {} update{}: {} (:{} update)",
                    names.len(),
                    kind.name(),
                    if names.len() == 1 { "" } else { "s" },
                    names.join(", "),
                    kind.verb()
                );
                self.notify_with(
                    Note::new(Level::Info, text)
                        .source(SOURCE)
                        .show(Show::Corner),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kawoosh_editor::Layer;
    use kawoosh_systems::lsp::ServerDef;

    #[test]
    fn a_current_update_finishes_without_running_the_installer() {
        let root = tempfile::tempdir().unwrap();
        let package = Package::new(servers::Manager::Npm, &["current"], &[]);
        let dir = package.dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        let version = Some("1.2.3".to_owned());
        let record = servers::Record {
            package: package.clone(),
            version: version.clone(),
            latest: None,
            checked: None,
            kinds: vec![Kind::Server],
        };
        std::fs::write(
            dir.join(servers::RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let (tx, rx) = channel();
        for from in [None, Some("0.5.0".to_owned())] {
            let stale = from.is_some();
            work(
                root.path(),
                Job::Install {
                    reinstall: false,
                    name: "test".into(),
                    command: "test".into(),
                    kind: Kind::Server,
                    package: package.clone(),
                    version: if stale {
                        Some("0.9.0".into())
                    } else {
                        version.clone()
                    },
                    update: Some(Update {
                        from,
                        restart: vec![],
                    }),
                },
                &tx,
                &WakeHandle::default(),
            );
            assert!(matches!(rx.try_recv(), Ok(Said::Output { .. })));
            assert!(matches!(rx.try_recv(), Ok(Said::Current { .. })));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_missing_tool_installed_elsewhere_is_adopted_at_its_existing_version() {
        let root = tempfile::tempdir().unwrap();
        let package = Package::new(servers::Manager::Npm, &["demo"], &[]);
        let dir = package.dir(root.path());
        let bin = dir.join("node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("demo"), "").unwrap();
        std::fs::write(
            dir.join(servers::RECORD),
            r#"{"manager":"npm","packages":["demo"],"version":"1.2.3","kinds":["server","formatter"]}"#,
        )
        .unwrap();
        let (tx, rx) = channel();
        for kind in Kind::ALL {
            work(
                root.path(),
                Job::Install {
                    reinstall: false,
                    name: "demo".into(),
                    command: "demo".into(),
                    kind,
                    package: package.clone(),
                    version: None,
                    update: None,
                },
                &tx,
                &WakeHandle::default(),
            );
            assert!(
                matches!(rx.try_recv(), Ok(Said::Installed { version:Some(v), marked_only:true, .. }) if v=="1.2.3")
            );
        }
    }

    #[test]
    fn a_project_cannot_request_ensure_jobs_or_shadow_a_personal_pin() {
        let mut k = Kawoosh::new("x", "");
        for path in ["lsp.ensure_installed", "format.ensure_installed"] {
            k.ed.settings
                .set(Layer::Project, path, Setting::Str("other".into()));
            assert!(wanted(&k, path).is_empty());
            k.ed.settings
                .set(Layer::User, path, Setting::Str("tool@1.0.0".into()));
            assert_eq!(wanted(&k, path), ["tool@1.0.0"]);
        }
    }

    #[test]
    fn leaving_a_project_reconsiders_blocked_personal_pins_once() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        for (group, name) in [("lsp", "yaml"), ("format", "prettier")] {
            k.ed.settings.set(
                Layer::User,
                &format!("{group}.ensure_installed"),
                Setting::Str(format!("{name}@1.2.3")),
            );
            k.ed.settings.set(
                Layer::Project,
                &format!("{group}.{name}.install"),
                Setting::Str("custom command".into()),
            );
        }
        k.sync_lsp();
        assert!(jobs.try_recv().is_err());
        k.ed.settings.replace(Layer::Project, vec![]);
        k.sync_lsp();
        for expected in [Kind::Server, Kind::Formatter] {
            assert!(
                matches!(jobs.try_recv(), Ok(Job::Install {kind, version: Some(v), ..})
                if kind == expected && v == "1.2.3")
            );
        }
        k.lsp_installs.busy.clear();
        k.ed.settings.set(Layer::User, "tabstop", Setting::Int(2));
        k.sync_lsp();
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn install_commands_preserve_the_full_configured_tool_name() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        let name = "prettier  local@legacy";
        k.ed.settings.set(
            Layer::User,
            &format!("format.{name}.cmd"),
            Setting::Str("custom".into()),
        );
        k.ed.settings.set(
            Layer::User,
            &format!("format.{name}.install.npm"),
            Setting::Str("custom".into()),
        );
        k.run_line(&format!("format install {name}  "));
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Install {name: actual, version:None, ..}) if actual == name)
        );
        let tools = k.personal_tools();
        assert_eq!(tools.target(Kind::Formatter, name), (name, None));
        assert_eq!(
            tools.target(Kind::Formatter, &format!("{name}@2")),
            (name, Some("2"))
        );
    }

    #[test]
    fn a_project_alias_cannot_claim_an_unresolved_personal_pin() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        k.ed.settings.set(
            Layer::User,
            "lsp.ensure_installed",
            Setting::Str("mydsl@1.2.3".into()),
        );
        k.sync_lsp();
        k.ed.settings.set(
            Layer::Project,
            "lsp.yaml.languages",
            Setting::List(vec![Setting::Str("mydsl".into())]),
        );
        k.sync_lsp();
        assert_eq!(
            crate::lsp_cli::def_of(&k.lsp.defs, "mydsl")
                .unwrap()
                .language,
            "yaml"
        );
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn disabling_python_does_not_redirect_its_pin_to_ruff() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        k.ed.settings.set(
            Layer::User,
            "lsp.ensure_installed",
            Setting::Str("python@1.1.400".into()),
        );
        k.ed.settings
            .set(Layer::Project, "lsp.python.enabled", Setting::Bool(false));
        k.sync_lsp();
        assert!(jobs.try_recv().is_err());
        let ruff = Package::new(servers::Manager::Pip, &["ruff"], &[]);
        assert!(!k.ensured_package(&ruff, true));
        k.ed.settings.replace(Layer::Project, vec![]);
        k.sync_lsp();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Install {command, version:Some(v), ..})
            if command == "pyright-langserver" && v == "1.1.400")
        );
    }

    #[test]
    fn a_background_retry_cannot_overlap_an_interactive_install() {
        let mut k = Kawoosh::new("x", "");
        let task = ProcessTask::InstallFormatter("test".into());
        k.terms.spawned.entry(1).or_default().install = Some(task.clone());
        let retry = Retry(RetryTarget::Process(
            task,
            ProcCmd::Shell("exit 1".into()),
            k.cwd.clone(),
        ));
        k.retry_install(retry, "format install test".into());
        assert!(k.lsp_installs.manual.is_empty());
        assert!(k.ed.message.contains("already in progress"));
    }

    #[test]
    fn waiting_counts_empty_and_unqueueable_registry_checks() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        k.lsp_installs.send(Job::Check(vec![Kind::Server]));
        k.lsp_installs.send(Job::Check(vec![Kind::Formatter]));
        for remaining in [1, 0] {
            assert!(!k.jobs_settled());
            work(
                root.path(),
                jobs.try_recv().unwrap(),
                &k.lsp_installs.tx,
                &WakeHandle::default(),
            );
            k.drain_lsp_installs();
            assert_eq!(k.lsp_installs.checking, remaining);
        }
        assert!(k.jobs_settled());
        drop(jobs);
        k.lsp_installs.send(Job::Check(vec![Kind::Server]));
        k.drain_lsp_installs();
        assert!(k.jobs_settled());
        assert!(
            k.lsp
                .logs
                .render(&crate::lsp_logs::Shown::Installs)
                .contains("package worker stopped")
        );
        assert!(!k.format.log.render().contains("package worker stopped"));
        assert!(k.notes.shown.is_empty());
    }

    #[test]
    fn waiting_for_jobs_drains_managed_package_completion() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        let package = Package::new(servers::Manager::Npm, &["fmt"], &[]);
        k.queue_formatter("fmt", "fmt", &package, None, false);
        jobs.try_recv().unwrap();
        assert!(!k.jobs_settled());
        k.lsp_installs
            .tx
            .send(Said::Current {
                name: "fmt".into(),
                kind: Kind::Formatter,
                package,
            })
            .unwrap();
        k.wait_for_jobs();
        assert!(k.jobs_settled());
    }

    #[test]
    fn a_dead_package_queue_releases_the_spinner_and_offers_retry() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        drop(jobs);
        let package = Package::new(servers::Manager::Npm, &["fmt"], &[]);
        k.queue_formatter("fmt", "fmt", &package, None, false);
        k.drain_lsp_installs();
        assert!(k.lsp_installs.formatter_running().is_none());
        assert_eq!(k.notes.shown[0].actions[1].command, "format install fmt");
        assert!(k.lsp_installs.jobs.is_none());
    }

    #[test]
    fn a_remote_tab_only_runs_the_shell_recipe_on_the_host() {
        let remote = PathBuf::from("box:~/proj");
        let cli = ProcCmd::Argv(vec!["kawoosh".into(), "lsp".into(), "update".into()]);
        assert_eq!(install_cwd(&cli, remote.clone()), None);
        assert_eq!(
            install_cwd(&ProcCmd::Shell("setup".into()), remote.clone()),
            Some(remote)
        );
        let local = std::env::current_dir().unwrap();
        assert_eq!(install_cwd(&cli, local.clone()), Some(local));
    }

    #[test]
    fn a_check_does_not_retry_a_failed_update_or_lookup() {
        for (updating, requested, resolved) in [
            (true, None, None),
            (true, None, Some("2.0.0".to_string())),
            (false, Some("2.0.0"), Some("2.0.0".to_string())),
        ] {
            let mut k = Kawoosh::new("x", "");
            let root = tempfile::tempdir().unwrap();
            k.lsp_installs.root = Some(root.path().into());
            let (tx, jobs) = channel();
            k.lsp_installs.jobs = Some(tx);
            let package = Package::new(servers::Manager::Npm, &["prettier"], &[]);
            k.ed.settings
                .set(Layer::User, "format.update", Setting::Str("auto".into()));
            k.queue_formatter("prettier", "prettier", &package, requested, updating);
            assert!(
                matches!(jobs.try_recv(), Ok(Job::Install {version, ..}) if version.as_deref() == requested)
            );
            k.lsp_installs
                .tx
                .send(Said::Failed {
                    name: "prettier".into(),
                    kind: Kind::Formatter,
                    version: resolved.clone(),
                    why: "offline".into(),
                })
                .unwrap();
            k.drain_lsp_installs();
            assert!(k.offer_formatter_update(&package, "1.0.0", "2.0.0"));
            assert!(jobs.try_recv().is_err());
            k.on_toast(k.notes.shown[0].id, Some(1));
            assert!(matches!(jobs.try_recv(), Ok(Job::Install {version, ..}) if version==resolved));
        }
    }

    #[test]
    fn restoring_an_auto_update_uses_the_cached_check_once() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        k.lsp_installs.root = Some(root.path().into());
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        let package = Package::new(servers::Manager::Npm, &["prettier"], &[]);
        let record = servers::Record {
            package: package.clone(),
            version: Some("1.0.0".into()),
            latest: Some("2.0.0".into()),
            checked: None,
            kinds: vec![Kind::Formatter],
        };
        let dir = package.dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(servers::RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        k.ed.settings
            .set(Layer::User, "format.update", Setting::Str("auto".into()));
        k.sync_lsp();
        assert!(matches!(jobs.try_recv(), Ok(Job::Check(_))));
        k.lsp_installs
            .tx
            .send(Said::Updates(vec![Kind::Formatter], vec![(dir, record)]))
            .unwrap();
        let key = Suggestion::FormatterUpdate("prettier", "2.0.0")
            .identity()
            .key;
        k.dismiss_download(key.clone());
        k.drain_lsp_installs();
        assert!(jobs.try_recv().is_err());
        k.restore_suggestion(&key).unwrap();
        k.drain_lsp_installs();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Install {kind:Kind::Formatter, version:Some(v), ..}) if v=="2.0.0")
        );
        k.drain_lsp_installs();
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn a_check_survives_a_queued_role_change_and_project_switch() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        k.lsp_installs.root = Some(root.path().into());
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        let package = Package::new(servers::Manager::Npm, &["prettier"], &[]);
        let record = servers::Record {
            package: package.clone(),
            version: Some("1.0.0".into()),
            latest: Some("2.0.0".into()),
            checked: None,
            kinds: vec![Kind::Formatter],
        };
        let dir = package.dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(servers::RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        k.ed.settings
            .set(Layer::User, "format.update", Setting::Str("ask".into()));
        k.sync_lsp();
        assert!(matches!(jobs.try_recv(), Ok(Job::Check(_))));
        k.lsp_installs
            .tx
            .send(Said::Updates(vec![Kind::Formatter], vec![(dir, record)]))
            .unwrap();
        k.queue_missing_tool(
            Kind::Server,
            "shared".into(),
            "shared".into(),
            package.clone(),
        );
        k.drain_lsp_installs();
        assert!(k.lsp_installs.formatter_update(&package).is_none());
        work(
            root.path(),
            jobs.try_recv().unwrap(),
            &k.lsp_installs.tx,
            &WakeHandle::default(),
        );
        k.drain_lsp_installs();
        assert!(k.lsp_installs.formatter_update(&package).is_some());
        k.ed.settings.set(
            Layer::Project,
            "format.prettier.enabled",
            Setting::Bool(false),
        );
        k.sync_lsp();
        assert!(k.lsp_installs.formatter_update(&package).is_none());
        k.ed.settings.replace(Layer::Project, vec![]);
        k.sync_lsp();
        assert!(k.lsp_installs.formatter_update(&package).is_some());
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn marking_a_shared_package_keeps_the_offer_until_its_kind_is_rechecked() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        k.lsp_installs.root = Some(root.path().into());
        let package = Package::new(servers::Manager::Npm, &["shared"], &[]);
        let record = servers::Record {
            package: package.clone(),
            version: Some("1".into()),
            latest: Some("2".into()),
            checked: None,
            kinds: vec![Kind::Server],
        };
        let dir = package.dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(servers::RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        for key in ["lsp.update", "format.update"] {
            k.ed.settings
                .set(Layer::User, key, Setting::Str("ask".into()));
        }
        k.lsp_installs.available.insert(
            "shared".into(),
            (
                package.clone(),
                PackageUpdate {
                    from: "1".into(),
                    to: "2".into(),
                },
            ),
        );
        work(
            root.path(),
            Job::Install {
                reinstall: false,
                name: "shared".into(),
                command: "shared".into(),
                kind: Kind::Formatter,
                package: package.clone(),
                version: None,
                update: None,
            },
            &k.lsp_installs.tx,
            &WakeHandle::default(),
        );
        k.drain_lsp_installs();
        assert!(
            servers::installed(root.path(), &package)
                .unwrap()
                .is(Kind::Formatter)
        );
        assert!(k.lsp_installs.server_offer("shared", &package).is_some());
        k.lsp_installs.format_available.push((
            package.clone(),
            PackageUpdate {
                from: "1".into(),
                to: "2".into(),
            },
        ));
        // Reverse direction through the editor command. Adding a server
        // to a formatter also keeps the offer for its original role.
        let formatter_only = servers::Record {
            kinds: vec![Kind::Formatter],
            ..record
        };
        std::fs::write(
            dir.join(servers::RECORD),
            serde_json::to_vec(&formatter_only).unwrap(),
        )
        .unwrap();
        k.lsp.defs = vec![ServerDef {
            language: "shared".into(),
            command: "shared".into(),
            package: Some(package.clone()),
            ..Default::default()
        }];
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.run_line("lsp install shared");
        work(
            root.path(),
            jobs.try_recv().unwrap(),
            &k.lsp_installs.tx,
            &WakeHandle::default(),
        );
        k.drain_lsp_installs();
        assert!(
            servers::installed(root.path(), &package)
                .unwrap()
                .is(Kind::Server)
        );
        assert!(k.lsp_installs.formatter_update(&package).is_some());
        k.lsp_installs.available.insert(
            "shared".into(),
            (
                package.clone(),
                PackageUpdate {
                    from: "1".into(),
                    to: "2".into(),
                },
            ),
        );
        for kind in [Kind::Server, Kind::Formatter] {
            k.lsp_installs
                .tx
                .send(Said::Updates(vec![kind], vec![]))
                .unwrap();
            k.drain_lsp_installs();
            assert!(k.lsp_installs.server_offer("shared", &package).is_none());
            assert_eq!(
                k.lsp_installs.formatter_update(&package).is_some(),
                kind == Kind::Server
            );
        }
    }

    #[test]
    fn partial_bulk_failure_clears_only_the_offers_that_were_updated() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        k.lsp_installs.root = Some(root.path().into());
        let mut packages = vec![];
        for (name, now) in [("updated", Some("2")), ("failed", Some("1")), ("git", None)] {
            let package = Package::new(servers::Manager::Npm, &[name], &[]);
            let record = servers::Record {
                package: package.clone(),
                version: now.map(String::from),
                latest: None,
                checked: None,
                kinds: vec![Kind::Server, Kind::Formatter],
            };
            let dir = package.dir(root.path());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(servers::RECORD),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            let offer = || PackageUpdate {
                from: "1".into(),
                to: "2".into(),
            };
            k.lsp_installs
                .available
                .insert(name.into(), (package.clone(), offer()));
            k.lsp_installs
                .format_available
                .push((package.clone(), offer()));
            let before = if now.is_none() {
                PackageRevision::Unversioned(Some(std::time::UNIX_EPOCH))
            } else {
                PackageRevision::Version("1".into())
            };
            packages.push((package, Some(before)));
        }
        k.lsp_installs.manual.insert(
            1,
            Process {
                packages,
                attempt: Installer::Server.start("LSP", "Updating"),
                task: ProcessTask::Update(vec![]),
                retry: "lsp update".into(),
                last_error: String::new(),
                handle: None,
                cwd: k.cwd.clone(),
                cmd: ProcCmd::Argv(vec![]),
            },
        );
        k.finish_install_process(1, Err("one failed".into()));
        assert!(!k.lsp_installs.available.contains_key("updated"));
        assert!(!k.lsp_installs.available.contains_key("git"));
        let failed = &k.lsp_installs.available["failed"].0;
        assert_eq!(k.lsp_installs.format_available.len(), 1);
        assert_eq!(&k.lsp_installs.format_available[0].0, failed);
        assert_eq!(k.notes.shown[0].actions[1].command, "lsp update");
        let failed = failed.clone();
        assert!(!k.can_auto_update(&failed, "1.0.0", "2.0.0"));
        k.refresh_installed_tools(vec![], std::slice::from_ref(&failed), true);
        assert!(k.can_auto_update(&failed, "1.0.0", "2.0.0"));
    }

    #[test]
    fn an_ensure_alias_does_not_retry_a_failed_package() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        k.ed.settings.set(
            Layer::User,
            "lsp.ensure_installed",
            Setting::List(vec![
                Setting::Str("html".into()),
                Setting::Str("css".into()),
            ]),
        );
        k.sync_lsp();
        let Job::Install {
            name,
            kind,
            version,
            ..
        } = jobs.try_recv().unwrap()
        else {
            panic!("expected install")
        };
        assert_eq!(name, "html");
        k.lsp_installs
            .tx
            .send(Said::Failed {
                name,
                kind,
                version,
                why: "failed".into(),
            })
            .unwrap();
        k.drain_lsp_installs();
        assert!(jobs.try_recv().is_err());
        assert!(k.lsp_installs.deferred.is_empty());
        assert_eq!(k.notes.shown[0].actions[1].command, "lsp install html");
        k.ed.settings.set(
            Layer::User,
            "format.ensure_installed",
            Setting::Str("prettier".into()),
        );
        k.sync_lsp();
        assert!(matches!(jobs.try_recv(), Ok(Job::Install {name, ..}) if name=="prettier"));
        assert!(jobs.try_recv().is_err());
        k.ed.settings.set(
            Layer::User,
            "lsp.ensure_installed",
            Setting::Str("html@1.2.3".into()),
        );
        k.sync_lsp();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Install {name, version:Some(v), ..}) if name=="html" && v=="1.2.3")
        );
    }

    #[test]
    fn named_server_update_locks_the_shared_package_and_clears_both_offers() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        let package = Package::new(servers::Manager::Npm, &["shared-tool"], &[]);
        k.lsp.defs = vec![ServerDef {
            language: "shared".into(),
            command: "shared-tool".into(),
            package: Some(package.clone()),
            ..Default::default()
        }];
        for (key, value) in [
            ("format.tool.cmd", "shared-tool"),
            ("format.tool.install.npm", "shared-tool"),
            ("format.update", "ask"),
            ("lsp.update", "ask"),
        ] {
            k.ed.settings
                .set(Layer::User, key, Setting::Str(value.into()));
        }
        assert!(k.server_update(&package, "1.0.0", "1.1.0"));
        assert!(k.offer_formatter_update(&package, "1.0.0", "1.1.0"));
        let replacement = Package::new(servers::Manager::Npm, &["other-tool"], &[]);
        assert!(
            k.lsp_installs
                .server_offer("shared-tool", &replacement)
                .is_none()
        );
        k.run_line("lsp update shared");
        k.queue_formatter("tool", "shared-tool", &package, Some("1.1.0"), true);
        assert!(
            matches!(jobs.try_recv(),Ok(Job::Install{kind:Kind::Server,version:Some(v),..}) if v=="1.1.0")
        );
        assert!(jobs.try_recv().is_err());
        k.lsp_installs
            .tx
            .send(Said::Installed {
                package,
                name: "shared".into(),
                command: "shared-tool".into(),
                version: Some("1.1.0".into()),
                kind: Kind::Server,
                marked_only: false,
            })
            .unwrap();
        k.drain_lsp_installs();
        assert!(k.lsp_installs.available.is_empty() && k.lsp_installs.format_available.is_empty());
    }

    #[test]
    fn checks_are_opt_in_and_independent_without_ensure_lists() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        k.ed.settings
            .set(Layer::Project, "lsp.update", Setting::Str("auto".into()));
        k.ed.settings
            .set(Layer::Project, "format.update", Setting::Str("ask".into()));
        k.sync_lsp_installs();
        assert!(jobs.try_recv().is_err());
        k.ed.settings
            .set(Layer::Session, "format.update", Setting::Str("ask".into()));
        k.sync_lsp_installs();
        assert!(matches!(jobs.try_recv(), Ok(Job::Check(kinds)) if kinds == [Kind::Formatter]));
        k.ed.settings
            .set(Layer::Session, "lsp.update", Setting::Str("ask".into()));
        k.sync_lsp_installs();
        assert!(matches!(jobs.try_recv(), Ok(Job::Check(kinds)) if kinds == [Kind::Server]));
        k.sync_lsp_installs();
        assert!(jobs.try_recv().is_err(), "one check per opt-in");
    }

    #[test]
    fn shared_formatter_update_respects_server_pins_and_queues_once() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        let package = Package::new(servers::Manager::Npm, &["shared-tool"], &[]);
        k.add_lsp_server(ServerDef {
            language: "shared".into(),
            command: "shared-tool".into(),
            package: Some(package.clone()),
            ..Default::default()
        });
        for (path, value) in [
            ("format.tool.cmd", "shared-tool"),
            ("format.tool.install.npm", "shared-tool"),
            ("format.update", "auto"),
            ("lsp.update", "ask"),
        ] {
            k.ed.settings
                .set(Layer::User, path, Setting::Str(value.into()));
        }
        k.lsp_installs.seen = Some((vec!["shared@1.0.0".into()], vec![]));
        assert!(k.offer_formatter_update(&package, "1.0.0", "1.1.0"));
        assert!(jobs.try_recv().is_err());
        k.lsp_installs.seen = None;
        let kinds = vec![Kind::Server, Kind::Formatter];
        let record = servers::Record {
            package,
            kinds: kinds.clone(),
            version: Some("1.0.0".into()),
            latest: Some("1.1.0".into()),
            checked: None,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = record.package.dir(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(servers::RECORD),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        k.lsp_installs.root = Some(root.path().to_owned());
        k.lsp_installs
            .tx
            .send(Said::Updates(kinds, vec![(dir, record)]))
            .unwrap();
        k.drain_lsp_installs();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Install { kind: Kind::Formatter, version: Some(v), .. }) if v == "1.1.0")
        );
        assert!(jobs.try_recv().is_err());
        assert!(k.notes.shown.is_empty());
    }

    #[test]
    fn automatic_updates_respect_alias_pins_and_leave_a_failed_job_for_retry() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        let package = Package::new(servers::Manager::Npm, &["custom-ls"], &[]);
        k.add_lsp_server(ServerDef {
            language: "custom".into(),
            languages: vec!["alias".into()],
            command: "custom-ls".into(),
            package: Some(package.clone()),
            ..Default::default()
        });
        k.ed.settings
            .set(Layer::User, "lsp.update", Setting::Str("auto".into()));
        k.lsp_installs.seen = Some((vec!["alias@1.0.0".into()], vec![]));
        assert!(k.server_update(&package, "1.0.0", "1.1.0"));
        k.lsp_installs.seen = None;
        assert!(k.server_update(&package, "?", "1.1.0"));
        assert!(k.server_update(&package, "2.0.0", "1.1.0"));
        assert!(jobs.try_recv().is_err());
        assert!(!k.server_update(&package, "1.0.0", "1.1.0"));
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Install { version: Some(v), .. }) if v == "1.1.0")
        );
        k.lsp_installs
            .tx
            .send(Said::Failed {
                name: "custom".into(),
                version: Some("1.1.0".into()),
                why: "offline".into(),
                kind: Kind::Server,
            })
            .unwrap();
        k.drain_lsp_installs();
        assert_eq!(k.notes.shown[0].actions[1].command, "lsp update custom");
        assert!(k.server_update(&package, "1.0.0", "1.1.0"));
        assert!(jobs.try_recv().is_err());
        k.lsp_installs.available.clear();
        k.on_toast(k.notes.shown[0].id, Some(1));
        assert!(matches!(jobs.try_recv(), Ok(Job::Install{version:Some(v), ..}) if v=="1.1.0"));
    }

    #[test]
    fn shared_server_install_runs_once_and_a_hidden_pin_still_protects_it() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        k.ed.settings
            .set(Layer::User, "lsp.install", Setting::Str("auto".into()));
        let package = Package::new(servers::Manager::Npm, &["shared-tool"], &[]);
        for name in ["html", "json"] {
            k.auto_install_server(ServerDef {
                language: name.into(),
                command: name.into(),
                package: Some(package.clone()),
                ..Default::default()
            });
        }
        assert_eq!(jobs.try_iter().count(), 1);
        assert_eq!(k.server_transfer().unwrap().command, "lsp logs install");
        let variant = Package::new(
            servers::Manager::Npm,
            &["shared-tool"],
            &["--ignore-scripts"],
        );
        assert!(k.lsp_installs.package_busy(&variant));
        k.ed.settings.set(
            Layer::User,
            "lsp.shared.cmd",
            Setting::Str("shared-tool".into()),
        );
        k.ed.settings.set(
            Layer::User,
            "lsp.shared.install.npm",
            Setting::Str("shared-tool".into()),
        );
        k.ed.settings
            .set(Layer::Project, "lsp.shared.enabled", Setting::Bool(false));
        k.lsp_installs.seen = Some((vec!["shared@1.0.0".into()], vec![]));
        assert!(!k.can_auto_update(&package, "1.0.0", "1.1.0"));
        assert!(!k.can_auto_update(&variant, "1.0.0", "1.1.0"));
    }

    #[test]
    fn a_dismissed_alias_does_not_choose_whether_to_update_another_tool() {
        let mut k = Kawoosh::new("x", "");
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(PathBuf::new());
        k.ed.settings
            .set(Layer::User, "lsp.update", Setting::Str("auto".into()));
        let package = Package::new(servers::Manager::Npm, &["shared"], &[]);
        k.lsp.defs = ["html", "css"]
            .into_iter()
            .map(|name| ServerDef {
                language: name.into(),
                command: name.into(),
                package: Some(package.clone()),
                ..Default::default()
            })
            .collect();
        k.dismissed_downloads.insert("lsp:html@2.0.0".into());
        assert!(!k.server_update(&package, "1.0.0", "2.0.0"));
        assert!(matches!(jobs.try_recv(),Ok(Job::Install{name,..}) if name=="css"));
        k.lsp_installs
            .tx
            .send(Said::Failed {
                name: "css".into(),
                version: Some("2.0.0".into()),
                why: "offline".into(),
                kind: Kind::Server,
            })
            .unwrap();
        k.drain_lsp_installs();
        for (key, value) in [
            ("format.tool.cmd", "shared"),
            ("format.tool.install.npm", "shared"),
            ("format.update", "auto"),
        ] {
            k.ed.settings
                .set(Layer::User, key, Setting::Str(value.into()));
        }
        assert!(k.offer_formatter_update(&package, "1.0.0", "2.0.0"));
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn changing_a_pin_mid_update_rechecks_it_once_after_completion() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        let package = Package::new(servers::Manager::Npm, &["tool"], &[]);
        let def = ServerDef {
            language: "demo".into(),
            command: "tool".into(),
            package: Some(package.clone()),
            ..Default::default()
        };
        k.add_lsp_server(def.clone());
        k.queue_server_update(&def, &package, Some("2.0.0".into()));
        jobs.try_recv().unwrap();
        let other = Package::new(servers::Manager::Npm, &["replacement"], &[]);
        let replacement = ServerDef {
            command: "replacement".into(),
            package: Some(other.clone()),
            ..def.clone()
        };
        k.queue_server_update(&replacement, &other, None);
        assert!(jobs.try_recv().is_err());
        assert!(k.lsp_installs.package_busy(&package));
        k.ed.settings.set(
            Layer::User,
            "lsp.ensure_installed",
            Setting::List(vec![
                Setting::Str("demo".into()),
                Setting::Str("demo@1.0.0".into()),
                Setting::Str("demo@1.0.0".into()),
            ]),
        );
        k.sync_ensured_packages();
        assert!(jobs.try_recv().is_err());
        k.lsp_installs.busy.clear();
        assert!(!k.jobs_settled(), "a pin is deferred");
        k.drain_lsp_installs();
        assert!(matches!(jobs.try_recv(),Ok(Job::Install{version:Some(v),..}) if v=="1.0.0"));
        k.lsp_installs.busy.clear();
        k.sync_ensured_packages();
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn a_failed_manual_pin_does_not_start_an_unpinned_automatic_install() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        k.lsp_installs.root = Some(root.path().to_owned());
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp.cli = vec![root.path().join("missing-cli").display().to_string()];
        let def = ServerDef {
            language: "demo".into(),
            command: "demo".into(),
            package: Some(Package::new(servers::Manager::Npm, &["demo"], &[])),
            ..Default::default()
        };
        k.lsp.defs = vec![def.clone()];
        let id = k.lsp_installs.next_id;
        k.run_line("lsp install demo@1.2.3");
        k.finish_install_process(id, Err("unavailable".into()));
        assert_eq!(
            k.notes.shown[0].actions[1].command,
            "lsp install demo@1.2.3"
        );
        k.ed.settings
            .set(Layer::User, "lsp.install", Setting::Str("auto".into()));
        assert!(!k.can_auto_update(def.package.as_ref().unwrap(), "1.0.0", "1.2.3"));
        k.auto_install_server(def);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn a_hook_cannot_authorize_a_stale_formatter_selection() {
        let mut k = Kawoosh::new("x", "");
        let root = tempfile::tempdir().unwrap();
        let (tx, jobs) = channel();
        k.lsp_installs.jobs = Some(tx);
        k.lsp_installs.root = Some(root.path().into());
        let id = k.ed.views[k.focused_view().unwrap()].buffer;
        k.ed.buffers[id].path = Some(root.path().join("sample.txt"));
        for (path, value) in [
            ("formatter", "gone"),
            ("format.gone.cmd", "kawoosh-absent-formatter"),
            ("format.gone.install.npm", "kawoosh-absent-formatter"),
        ] {
            k.ed.settings
                .set(Layer::User, path, Setting::Str(value.into()));
        }
        k.sync_editorconfig();
        k.sync_probes();
        assert!(k.focused_formatter_target().is_some_and(|t| t.missing));
        k.ed.settings
            .set(Layer::Session, "formatter", Setting::Str("lsp".into()));
        k.ed.settings.set(
            Layer::Session,
            "format.install",
            Setting::Str("auto".into()),
        );
        k.auto_install_formatter();
        assert!(jobs.try_recv().is_err());
        k.sync_probes();
        assert!(k.focused_formatter_target().is_none());
    }

    #[test]
    fn identical_errors_keep_distinct_retry_directories() {
        let mut k = Kawoosh::new("x", "");
        for dir in ["first", "second", "first"] {
            let retry = Retry(RetryTarget::Process(
                ProcessTask::Install("demo".into(), None),
                ProcCmd::Shell("exit 7".into()),
                PathBuf::from(dir),
            ));
            k.server_install_failed(
                "demo",
                "exit 7",
                "",
                false,
                "lsp install demo".into(),
                Some(retry),
            );
        }
        assert_eq!(k.notes.shown.len(), 2);
        assert_eq!(k.notes.shown[0].count, 2);
        assert_eq!(k.notes.shown[1].count, 1);
        assert_ne!(k.notes.shown[0].actions, k.notes.shown[1].actions);
    }

    #[test]
    fn retry_preserves_the_ensured_server_version() {
        let mut k = Kawoosh::new("x", "");
        k.lsp_installs
            .tx
            .send(Said::Failed {
                name: "yaml".into(),
                version: Some("1.15.0".into()),
                why: "offline".into(),
                kind: Kind::Server,
            })
            .unwrap();
        k.drain_lsp_installs();
        assert_eq!(
            k.notes.shown[0].actions[1].command,
            "lsp install yaml@1.15.0"
        );
    }
}
