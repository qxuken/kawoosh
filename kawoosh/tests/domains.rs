//! Domains (roadmap step 27, docs/design/domains.md): a path spelled
//! `box:/…` goes through the domain's file system — open, save, stat,
//! list — with nothing above the fs layer knowing which disk it is.
//! Round one's tests register an in-process file system that mirrors a
//! temporary directory, so they need no host and no ssh.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_doc::fs::{Entry, Fs, Stat};
use kui_native::KeyMods;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A host whose `/` is a local directory.
struct Mirror(PathBuf);

impl Mirror {
    fn at(&self, p: &Path) -> PathBuf {
        self.0.join(p.strip_prefix("/").unwrap_or(p))
    }
}

fn secs(m: &std::fs::Metadata) -> Option<u64> {
    m.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

impl Fs for Mirror {
    fn local(&self, p: &Path) -> Option<PathBuf> {
        Some(self.at(p))
    }
    fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(self.at(p))
    }
    fn write(&self, p: &Path, bytes: &[u8]) -> io::Result<()> {
        std::fs::write(self.at(p), bytes)
    }
    fn stat(&self, p: &Path) -> io::Result<Stat> {
        let m = std::fs::metadata(self.at(p))?;
        Ok(Stat {
            is_dir: m.is_dir(),
            is_file: m.is_file(),
            is_symlink: false,
            size: m.len(),
            modified: secs(&m),
            mode: mode_of(&m),
            ..Default::default()
        })
    }
    fn list(&self, p: &Path) -> io::Result<Vec<Entry>> {
        std::fs::read_dir(self.at(p))?
            .map(|e| {
                let e = e?;
                let m = e.metadata()?;
                Ok(Entry {
                    name: e.file_name().to_string_lossy().into_owned(),
                    is_dir: m.is_dir(),
                    is_symlink: false,
                    size: m.len(),
                    modified: secs(&m),
                })
            })
            .collect()
    }
    fn rename(&self, a: &Path, b: &Path) -> io::Result<()> {
        std::fs::rename(self.at(a), self.at(b))
    }
    fn remove(&self, p: &Path) -> io::Result<()> {
        let at = self.at(p);
        if at.is_dir() {
            std::fs::remove_dir_all(at)
        } else {
            std::fs::remove_file(at)
        }
    }
    fn create(&self, p: &Path, is_dir: bool) -> io::Result<()> {
        if is_dir {
            std::fs::create_dir_all(self.at(p))
        } else {
            std::fs::write(self.at(p), "")
        }
    }
    fn canonicalize(&self, p: &Path) -> io::Result<PathBuf> {
        Ok(p.to_path_buf())
    }
    /// Its bits, as SFTP sets them; no owners, as a host that has none.
    #[cfg(unix)]
    fn set_mode(&self, p: &Path, mode: u32) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(self.at(p), std::fs::Permissions::from_mode(mode))
    }
}

fn mode_of(m: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(m.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        None
    }
}

/// `line` run at the `:` prompt, put on it whole: typed a key at a time,
/// the prompt lists every directory a host path passes through for its
/// completion — inline here (`jobs_inline`) — and the temp folder's
/// parent can hold tens of thousands of entries, a few forks each on a
/// host without `stat`. Off the tests a host's listing is a job's
/// (`a_hosts_path_completes_off_the_ui_thread`).
fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    app.ed.set_prompt_text(line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

/// Frames until `done`, the io thread's work landing between them.
fn until(d: &mut Drive, app: &mut Kawoosh, what: &str, done: impl Fn(&Kawoosh) -> bool) {
    for _ in 0..300 {
        d.frame(app);
        if done(app) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never: {what} ({})", app.ed.message);
}

fn focused_name(app: &Kawoosh) -> String {
    app.focused_view()
        .map(|v| app.ed.buffer_of(v).name.clone())
        .unwrap_or_default()
}

/// Round one: a file on a mirrored host opened, edited, written back
/// and listed, and a domain nobody named said so.
#[test]
fn a_hosts_file_is_opened_written_and_listed_through_its_domain() {
    let root = std::env::temp_dir().join(format!("kawoosh-domain-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("doc.md"), "[a](src/a.txt)\n").unwrap();
    let name = format!("m{}", std::process::id());
    kawoosh_doc::fs::register(&name, Arc::new(Mirror(root.clone())));

    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let file = format!("{name}:/src/a.txt");
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "the file open", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).text() == "hello\n")
    });
    let v = app.focused_view().unwrap();
    assert_eq!(
        app.ed.buffer_of(v).path.as_deref(),
        Some(Path::new(&file)),
        "the path keeps its domain"
    );
    assert_eq!(app.ed.buffer_of(v).name, "a.txt");
    d.keys(&mut app, "Aworld");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(root.join("src/a.txt")).unwrap(),
        "helloworld\n",
        "written through the domain: {}",
        app.ed.message
    );
    assert!(!app.ed.buffer_of(v).modified);
    // `-` lists the host's directory, the caret on the file; `-` again
    // its parent, the host's root.
    d.keys(&mut app, "-");
    until(&mut d, &mut app, "the listing", |a| {
        focused_name(a).starts_with("dir: ")
    });
    assert_eq!(focused_name(&app), format!("dir: {name}:/src"));
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "../\na.txt");
    d.keys(&mut app, "-");
    until(&mut d, &mut app, "the root", |a| {
        focused_name(a) == format!("dir: {name}:/")
    });
    // No file manager here shows the host's entry (`gX`): said, and
    // nothing handed over.
    app.revealed = Some(Vec::new());
    d.keys(&mut app, "gX");
    assert_eq!(
        app.ed.message,
        format!(
            "{name}:/src: on another machine, not for {}",
            kawoosh::links::file_manager()
        )
    );
    assert_eq!(app.revealed.as_deref(), Some(&[][..]));
    // A path's copy keeps its domain.
    ex(&mut d, &mut app, &format!("e {file}"));
    d.keys(&mut app, " yP");
    assert_eq!(app.ed.memory.head().unwrap().text, file);
    // Joined and cut on the host's `/` on every platform — the text,
    // since a `PathBuf` compares `\` and `/` alike on Windows. `:cd`
    // with no path is the file's directory.
    let path_text = |a: &Kawoosh| {
        a.focused_view()
            .and_then(|v| a.ed.buffer_of(v).path.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    };
    ex(&mut d, &mut app, "cd");
    assert_eq!(app.cwd.display().to_string(), format!("{name}:/src"));
    // A link in a file at the host's root is against that root. The
    // buffer is named before the host's bytes arrive, and `gx` on an
    // empty one finds no link: wait for the text.
    ex(&mut d, &mut app, &format!("e {name}:/doc.md"));
    until(&mut d, &mut app, "the markdown read", |a| {
        a.focused_view().is_some_and(|v| {
            let b = a.ed.buffer_of(v);
            b.name == "doc.md" && b.loading().is_none() && b.text() == "[a](src/a.txt)\n"
        })
    });
    d.press(&mut app, "gg");
    d.press(&mut app, "gx");
    until(&mut d, &mut app, "the link followed", |a| {
        path_text(a) == file
    });
    // A buffer under a directory moved on the host follows it.
    app.run_lua_source(
        "t",
        &format!("kawoosh.buf.retarget('{name}:/src', '{name}:/moved')"),
    );
    d.frame(&mut app);
    assert_eq!(path_text(&app), format!("{name}:/moved/a.txt"));
    // A domain the settings do not name says so, and opens nothing.
    ex(&mut d, &mut app, "e nowhere:/x.txt");
    assert!(
        app.ed.message.starts_with("no domain named nowhere"),
        "{}",
        app.ed.message
    );
    assert!(app.ed.buffer_at(Path::new("nowhere:/x.txt")).is_none());
    kawoosh_doc::fs::unregister(&name);
    std::fs::remove_dir_all(&root).ok();
}

/// A host's directory is no workspace until `memory.hosts` names its
/// domain; then its project is, as a local one's — the outermost
/// `.kawoosh`, else the repository — and a domain gone has none again.
#[test]
fn a_host_memory_hosts_names_has_workspaces() {
    let root = std::env::temp_dir().join(format!("kawoosh-domain-ws-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("proj/.git")).unwrap();
    std::fs::create_dir_all(root.join("proj/src")).unwrap();
    std::fs::create_dir_all(root.join("kw/.kawoosh")).unwrap();
    std::fs::create_dir_all(root.join("kw/inner/.git")).unwrap();
    let name = format!("ws{}", std::process::id());
    kawoosh_doc::fs::register(&name, Arc::new(Mirror(root.clone())));
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("cd {name}:/proj/src"));
    assert_eq!(app.cwd.display().to_string(), format!("{name}:/proj/src"));
    assert_eq!(app.moments.workspace(), "", "not named: no workspace");

    app.run_lua_source(
        "t",
        &format!(r#"kawoosh.opt("memory.hosts", {{ "{name}" }})"#),
    );
    d.frame(&mut app);
    assert_eq!(
        app.moments.workspace(),
        format!("{name}:/proj"),
        "named: the repository's root, asked of the host"
    );
    ex(&mut d, &mut app, &format!("cd {name}:/kw/inner"));
    assert_eq!(
        app.moments.workspace(),
        format!("{name}:/kw"),
        "the outermost .kawoosh over the repository"
    );
    ex(&mut d, &mut app, &format!("cd {name}:/"));
    assert_eq!(app.moments.workspace(), "", "nothing above the host's root");

    // Not connected, the host cannot be asked: no workspace.
    ex(&mut d, &mut app, &format!("cd {name}:/proj/src"));
    assert_eq!(app.moments.workspace(), format!("{name}:/proj"));
    kawoosh_doc::fs::unregister(&name);
    d.frame(&mut app);
    assert_eq!(app.moments.workspace(), "", "{}", app.ed.message);
    std::fs::remove_dir_all(&root).ok();
}

/// `:dir chmod` in a host's listing goes through its domain — the
/// mode read off the host's stat, changed here, set by its `set_mode`
/// (SFTP's SETSTAT) — and `:dir chown` on a host that keeps no owners
/// is refused for that entry, in a toast naming it.
#[cfg(unix)]
#[test]
fn a_hosts_entries_take_a_mode_and_refuse_an_owner_it_has_not() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("kawoosh-domain-modes-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.sh"), "x").unwrap();
    std::fs::set_permissions(root.join("a.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let name = format!("mm{}", std::process::id());
    kawoosh_doc::fs::register(&name, Arc::new(Mirror(root.clone())));
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {name}:/"));
    until(&mut d, &mut app, "the listing", |a| {
        focused_name(a) == format!("dir: {name}:/")
    });
    d.keys(&mut app, "j");
    ex(&mut d, &mut app, "dir chmod u+x");
    let mode = std::fs::metadata(root.join("a.sh"))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o744, "{}", app.ed.message);
    ex(&mut d, &mut app, "dir chown 0");
    let toast = app
        .notes
        .shown
        .iter()
        .find(|s| s.text.starts_with("1 of 1 failed: "))
        .unwrap_or_else(|| panic!("the refusal: {:?}", app.notes.shown));
    assert!(
        toast.text.contains(&format!("{name}:/a.sh")) && toast.text.contains("no owners here"),
        "{toast:?}"
    );
    kawoosh_doc::fs::unregister(&name);
    std::fs::remove_dir_all(&root).ok();
}

/// An app whose `ssh` is the stand-in, with domain `name` on `host`.
fn ssh_app(name: &str, host: &str) -> (Drive, Kawoosh) {
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_ssh.py");
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("set ssh.command={}", fake.display()),
    );
    ex(&mut d, &mut app, &format!("set domains.{name}.ssh={host}"));
    (d, app)
}

fn sftp_server() -> bool {
    [
        "/usr/libexec/sftp-server",
        "/usr/lib/openssh/sftp-server",
        "/usr/lib/ssh/sftp-server",
    ]
    .iter()
    .any(|p| Path::new(p).exists())
}

/// The first use of a domain starts the master in the dock and opens
/// the file over SFTP. After a disconnect, the next use reconnects.
#[test]
fn a_domain_connects_over_ssh_on_first_use() {
    if !sftp_server() {
        eprintln!("no sftp-server here: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-ssh-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(&root).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    std::fs::write(root.join("a.txt"), "on the host\n").unwrap();
    // The host's home: where the stand-in's server starts, and where
    // the connection writes the host's CLI.
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let name = format!("s{}", std::process::id());
    let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
    let file = format!("{name}:{}", root.join("a.txt").display());
    ex(&mut d, &mut app, &format!("e {file}"));
    assert!(app.ed.message.contains("connecting"), "{}", app.ed.message);
    assert!(app.layout.dock_open, "the master's pane in the dock");
    until(&mut d, &mut app, "connected and opened", |a| {
        a.ed.buffers
            .values()
            .any(|b| b.path.as_deref() == Some(Path::new(&file)) && b.text() == "on the host\n")
    });
    // The master up, the dock steps aside: the keys are on the file.
    assert!(!app.layout.dock_open);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).path.as_deref(), Some(Path::new(&file)));
    d.keys(&mut app, "Ahere ");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "on the hosthere \n",
        "{}",
        app.ed.message
    );
    // Changed on the host: the poll sees it, and the clean buffer
    // reads it again (domains.md Decision 5).
    ex(&mut d, &mut app, "set ssh.poll_secs=0.2");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(root.join("a.txt"), "changed on the host\n").unwrap();
    until(&mut d, &mut app, "the poll's reload", |a| {
        a.ed.buffer_at(Path::new(&file))
            .is_some_and(|id| a.ed.buffers[id].text() == "changed on the host\n")
    });
    ex(&mut d, &mut app, "domain");
    let v = app.focused_view().unwrap();
    let listing = app.ed.buffer_of(v).text();
    assert!(
        listing.contains(&format!(
            "{name}\tssh: {}\tconnected · files over SFTP\t1 open",
            home.display()
        )),
        "{listing}"
    );
    assert!(listing.contains(":domain disconnect NAME"), "{listing}");
    // The host's CLI, written at connect.
    assert!(home.join(".cache/kawoosh/kawoosh").is_file());
    d.keys(&mut app, "q");
    // Disconnected: the files go; the next use connects again.
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    assert!(!kawoosh_doc::fs::is_registered(&name));
    ex(&mut d, &mut app, &format!("cd {name}:{}", root.display()));
    until(
        &mut d,
        &mut app,
        "connected again, the tab's directory",
        |a| a.ed.cwd == Path::new(&format!("{name}:{}", root.display())),
    );
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// The master can refuse before SFTP starts, even without an installed
/// sftp-server. Its last line should survive the dock pane closing.
#[cfg(unix)]
#[test]
fn a_refused_master_reports_its_last_line() {
    let bad = format!("r{}", std::process::id());
    let (mut d, mut app) = ssh_app(&bad, "refuse");
    ex(&mut d, &mut app, &format!("e {bad}:/x.txt"));
    let reason = format!("{bad}: Permission denied (publickey,password).");
    until(&mut d, &mut app, "the permission-denied toast", |a| {
        toasted(a, &reason) == 1
    });
    assert!(
        app.ed
            .buffer_at(Path::new(&format!("{bad}:/x.txt")))
            .is_none()
    );
}

fn toasted(app: &Kawoosh, words: &str) -> usize {
    app.notes
        .shown
        .iter()
        .filter(|s| s.toast && s.text.contains(words))
        .count()
}

/// A host nothing listens on (asked 2026-10-14: "got refused connection,
/// but kawoosh did not throw a toast"): the refusal said in a toast with
/// ssh's own reason, once, however the connection was asked for — a file
/// opened, a directory made the tab's, `:ssh`, with a master and without
/// — and nothing opened. The master's pane had closed with the reason in
/// it, and the message line said only "the connection's pane closed".
#[test]
fn a_refused_connection_is_said_in_a_toast() {
    if !cfg!(unix) {
        eprintln!("the stand-in ssh is a unix script: skipped");
        return;
    }
    let pid = std::process::id();
    let why = "ssh: connect to host closed port 22: Connection refused";

    // OpenSSH's client with a master, the default off Windows.
    let name = format!("c{pid}");
    let (mut d, mut app) = ssh_app(&name, "closed");
    ex(&mut d, &mut app, &format!("e {name}:/x.txt"));
    until(&mut d, &mut app, "the refusal toasted", |a| {
        toasted(a, why) == 1
    });
    assert!(
        app.ed
            .buffer_at(Path::new(&format!("{name}:/x.txt")))
            .is_none()
    );
    // The connecting thread catching up says nothing more.
    for _ in 0..40 {
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(toasted(&app, &name), 1, "{:?}", app.notes.shown);
    assert!(app.ed.message.contains(why), "{}", app.ed.message);

    // A directory asked for, and no master: each channel its own ssh.
    let name = format!("n{pid}");
    ex(&mut d, &mut app, "set ssh.master=false");
    ex(&mut d, &mut app, &format!("set domains.{name}.ssh=closed"));
    ex(&mut d, &mut app, &format!("cd {name}:/"));
    // ssh's failure, met by the SFTP channel and the shell alike, is
    // the connection's: said once, not as a host with no SFTP.
    until(&mut d, &mut app, "the refusal toasted, no master", |a| {
        toasted(a, &format!("{name}: {why}")) == 1
    });
    assert_eq!(toasted(&app, "no SFTP"), 0, "{:?}", app.notes.shown);

    // `:ssh`, the domain made on the spot.
    let dir = std::env::temp_dir().join(format!("kawoosh-refused-{pid}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config"), "").unwrap();
    // SAFETY: read by the `:ssh` below alone; the stand-in passes `-F` over.
    unsafe { std::env::set_var("KAWOOSH_SSH_CONFIG", dir.join("config")) };
    app.store = Some(std::rc::Rc::new(
        kawoosh_systems::store::Store::in_memory().unwrap(),
    ));
    ex(&mut d, &mut app, "set ssh.master=true");
    ex(&mut d, &mut app, "ssh me@closed");
    until(&mut d, &mut app, "the refusal toasted, :ssh", |a| {
        a.notes
            .shown
            .iter()
            .any(|s| s.toast && s.text.starts_with("me-closed") && s.text.contains(why))
    });
    unsafe { std::env::remove_var("KAWOOSH_SSH_CONFIG") };
    std::fs::remove_dir_all(&dir).ok();
}

/// A host as small as OpenWrt's — dropbear with no SFTP subsystem,
/// busybox with no `base64`, `stat` or bash (the stand-in's
/// `.fake-ssh-small`) — still connects: its files through its shell,
/// read, written, listed; a process and a terminal run there, the
/// terminal's `$EDITOR` left the host's, since the host's CLI is bash.
#[test]
fn a_host_with_no_sftp_or_base64_still_connects() {
    if !cfg!(unix) {
        eprintln!("the stand-in ssh is a unix script: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-small-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("proj")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let (home, proj) = (root.join("home"), root.join("proj"));
    std::fs::write(home.join(".fake-ssh-small"), "").unwrap();
    std::fs::write(proj.join("a.txt"), "on a small host\n").unwrap();
    let name = format!("o{}", std::process::id());
    // SAFETY: this case checks that a host without the CLI leaves the
    // inherited variable out; set it before the app's threads start.
    unsafe { std::env::remove_var("KAWOOSH_BIN") };
    let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
    let sock = root.join("k.sock");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    let file = format!("{name}:{}/a.txt", proj.display());
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "connected and opened", |a| {
        a.ed.buffer_at(Path::new(&file))
            .is_some_and(|id| a.ed.buffers[id].text() == "on a small host\n")
    });
    assert_eq!(
        kawoosh_doc::fs::via(&name),
        Some("shell commands (no SFTP on the host)")
    );
    d.keys(&mut app, "Aand back ");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(proj.join("a.txt")).unwrap(),
        "on a small hostand back \n",
        "{}",
        app.ed.message
    );
    // The host's directory listed.
    d.keys(&mut app, "-");
    until(&mut d, &mut app, "the listing", |a| {
        focused_name(a) == format!("dir: {name}:{}", proj.display())
    });
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "../\na.txt");
    // The CLI was written, through the shell.
    assert!(home.join(".cache/kawoosh/kawoosh").is_file());
    // A process on the host, in the tab's directory.
    let there = format!("{name}:{}", proj.display());
    ex(&mut d, &mut app, &format!("cd {there}"));
    app.run_lua_source(
        "t",
        "kawoosh.spawn('echo \"$PWD\"', { on_lines = function(l) kawoosh.echo('ran ' .. l[1]) end })",
    );
    until(&mut d, &mut app, "the process's line", |a| {
        a.ed.message.starts_with("ran ")
    });
    assert_eq!(app.ed.message, format!("ran {}", proj.display()));
    // A terminal starts, with no bash for the CLI: `$EDITOR` the host's.
    ex(
        &mut d,
        &mut app,
        "term printf '%s|%s' \"${KAWOOSH_BIN-none}\" \"$KAWOOSH_DOMAIN\" > term.txt",
    );
    for _ in 0..300 {
        // Redirection creates the file before printf writes its output.
        if proj.join("term.txt").metadata().is_ok_and(|m| m.len() > 0) {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        std::fs::read_to_string(proj.join("term.txt")).unwrap_or_default(),
        format!("none|{name}"),
        "the terminal ran, the CLI's variables left out"
    );
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// A host's path at the `:` prompt completes from a listing on a job:
/// the key returns at once, the candidates there when it lands. Typed
/// through a crowded directory on a slow host the editor had waited at
/// each key — through `$TMPDIR`'s parent, sixty thousand entries on a
/// host without `stat`, for minutes (found 2026-10-14 as this file's
/// small-host test hanging).
#[test]
fn a_hosts_path_completes_off_the_ui_thread() {
    if !cfg!(unix) {
        eprintln!("the stand-in ssh is a unix script: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-complete-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("proj")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let (home, proj) = (root.join("home"), root.join("proj"));
    std::fs::write(home.join(".fake-ssh-small"), "").unwrap();
    std::fs::write(proj.join("a.txt"), "x\n").unwrap();
    let name = format!("c{}", std::process::id());
    let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
    let file = format!("{name}:{}/a.txt", proj.display());
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "connected and opened", |a| {
        a.ed.buffer_at(Path::new(&file)).is_some()
    });
    app.jobs_inline = false;
    d.keys(&mut app, ":");
    app.ed
        .set_prompt_text(&format!("e {name}:{}/", proj.display()));
    d.keys(&mut app, "a");
    let candidates = |a: &Kawoosh| {
        a.cmd_completion
            .as_ref()
            .map(|c| c.candidates.clone())
            .unwrap_or_default()
    };
    assert_eq!(candidates(&app), Vec::<String>::new(), "not waited on");
    until(&mut d, &mut app, "the listing landed", |a| {
        candidates(a) == [format!("{name}:{}/a.txt", proj.display())]
    });
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// The same against a real small host, when one is named
/// (`KAWOOSH_TEST_SSH_HOST`, a `Host` of `~/.ssh/config` reached with a
/// key): OpenSSH's own `ssh` and its master, the host's dropbear and
/// busybox — an OpenWrt container's. A file read and written in its
/// `/tmp`, listed; a terminal there runs; a process says the host's
/// `$HOME`.
#[test]
fn a_real_small_host_connects() {
    let Ok(host) = std::env::var("KAWOOSH_TEST_SSH_HOST") else {
        eprintln!("KAWOOSH_TEST_SSH_HOST not set: skipped");
        return;
    };
    let name = format!("rs{}", std::process::id());
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("set domains.{name}.ssh={host}"));
    let dir = format!("/tmp/kawoosh-real-{}", std::process::id());
    ex(&mut d, &mut app, &format!("domain connect {name}"));
    for _ in 0..1500 {
        // Up, and the word of it taken: the dock has stepped aside.
        if kawoosh_doc::fs::is_registered(&name) && app.ed.message.contains("connected") {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(kawoosh_doc::fs::is_registered(&name), "{}", app.ed.message);
    let fs = |p: &str| PathBuf::from(format!("{name}:{p}"));
    kawoosh_systems::fs::create(&fs(&dir), true).unwrap();
    let file = format!("{name}:{dir}/a.txt");
    kawoosh_systems::fs::write(&fs(&format!("{dir}/a.txt")), "on the router\n").unwrap();
    ex(&mut d, &mut app, &format!("e {file}"));
    // Each call a channel and a shell on the router: slower than SFTP.
    for _ in 0..1500 {
        if app
            .ed
            .buffer_at(Path::new(&file))
            .is_some_and(|id| app.ed.buffers[id].text() == "on the router\n")
        {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        app.ed
            .buffer_at(Path::new(&file))
            .map(|id| app.ed.buffers[id].text()),
        Some("on the router\n".to_string()),
        "{}",
        app.ed.message
    );
    d.keys(&mut app, "Aand back ");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    app.wait_for_jobs();
    assert_eq!(
        kawoosh_systems::fs::read(&fs(&format!("{dir}/a.txt"))).unwrap(),
        "on the routerand back \n",
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, &format!("cd {name}:{dir}"));
    app.run_lua_source(
        "t",
        "kawoosh.spawn('echo \"$PWD|$HOME\"', { on_lines = function(l) kawoosh.echo('ran ' .. l[1]) end })",
    );
    until(&mut d, &mut app, "the process's line", |a| {
        a.ed.message.starts_with("ran ")
    });
    assert!(
        app.ed.message.starts_with(&format!("ran {dir}|/")),
        "{}",
        app.ed.message
    );
    ex(
        &mut d,
        &mut app,
        "term printf '%s|%s' \"${KAWOOSH_BIN-none}\" \"$KAWOOSH_DOMAIN\" > term.txt",
    );
    let out = fs(&format!("{dir}/term.txt"));
    for _ in 0..1000 {
        if kawoosh_systems::fs::read(&out).is_ok_and(|t| !t.is_empty()) {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        kawoosh_systems::fs::read(&out).unwrap_or_default(),
        format!("none|{name}"),
        "a terminal ran there"
    );
    let _ = kawoosh_systems::fs::remove(&fs(&dir));
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
}

/// Round three: processes run on the host. A plugin's process and a
/// compile start in the tab's directory there; a terminal is a shell on
/// the host whose `$EDITOR` — the CLI written at connect — comes back to
/// this window over a forwarded port, the file opened as the host's.
#[test]
fn processes_and_terminals_run_on_the_host() {
    if !sftp_server() {
        eprintln!("no sftp-server here: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-proc-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("proj")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let (home, proj) = (root.join("home"), root.join("proj"));
    let name = format!("p{}", std::process::id());
    let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
    let sock = root.join("k.sock");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    let there = format!("{name}:{}", proj.display());
    ex(&mut d, &mut app, &format!("cd {there}"));
    until(&mut d, &mut app, "connected, the tab there", |a| {
        a.ed.cwd == Path::new(&there)
    });
    // A plugin's process: on the host, in the tab's directory, with the
    // host's home.
    app.run_lua_source(
        "t",
        "kawoosh.spawn('echo \"$PWD|$HOME\"', { on_lines = function(l) kawoosh.echo('ran ' .. l[1]) end })",
    );
    until(&mut d, &mut app, "the process's line", |a| {
        a.ed.message.starts_with("ran ")
    });
    assert_eq!(
        app.ed.message,
        format!("ran {}|{}", proj.display(), home.display())
    );
    // A terminal whose `$EDITOR` opens a file of the host's, and waits.
    ex(
        &mut d,
        &mut app,
        "term \"$EDITOR\" note.txt && echo edited > done.txt",
    );
    let note = format!("{name}:{}/note.txt", proj.display());
    // Read, not only named: a buffer the host has not answered for yet
    // is read only, and what is typed into it is refused.
    until(&mut d, &mut app, "the host's $EDITOR opening here", |a| {
        a.focused_view().is_some_and(|v| {
            let b = a.ed.buffer_of(v);
            b.path.as_deref() == Some(Path::new(&note)) && b.loading().is_none()
        })
    });
    let t = app.terms.map.keys().copied().max().expect("the terminal");
    assert_eq!(
        app.terms.map[&t].cwd().as_deref(),
        Some(Path::new(&there)),
        "the terminal is where it was started, on the host"
    );
    d.keys(&mut app, "ihello");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "wq");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(proj.join("note.txt")).unwrap(),
        "hello"
    );
    // The editor answered: the command after it ran.
    for _ in 0..300 {
        if proj.join("done.txt").exists() {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        proj.join("done.txt").exists(),
        "the host's $EDITOR returned"
    );
    // A terminal whose ssh is refused (the stand-in's
    // `.fake-ssh-refuse-tty`: a host gone down since it was connected)
    // says why in a toast as its pane closes, rather than vanish with
    // ssh's word in it. A shell that ended (the `$EDITOR` one above,
    // 0) said nothing.
    assert_eq!(toasted(&app, &name), 0, "{:?}", app.notes.shown);
    std::fs::write(home.join(".fake-ssh-refuse-tty"), "").unwrap();
    // Run as the command, not typed: the keys would go to whichever
    // terminal is focused.
    app.shell_command("term", &[], None);
    until(&mut d, &mut app, "the terminal's failure toasted", |a| {
        toasted(
            a,
            &format!(
                "{name}: the terminal's ssh failed: ssh: connect to host box port 22: Connection refused"
            ),
        ) == 1
    });
    std::fs::remove_file(home.join(".fake-ssh-refuse-tty")).unwrap();
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// Round four: a language server for a host's file runs on the host,
/// through the domain, in the project's root there; what it says of its
/// own paths comes back spelled on the domain, so a definition lands in
/// the host's buffer and not in a local file of the same name.
#[test]
fn a_language_server_runs_on_the_host() {
    if !sftp_server() {
        eprintln!("no sftp-server here: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-lsp-host-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("proj/src")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let proj = root.join("proj");
    std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(proj.join("src/main.rs"), "fn main() {\n    hel\n}\n").unwrap();
    let name = format!("l{}", std::process::id());
    let (mut d, mut app) = ssh_app(&name, &root.join("home").display().to_string());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_lsp.py");
    app.add_lsp_server(kawoosh_systems::lsp::ServerDef {
        language: "rust".into(),
        command: "python3".into(),
        args: vec![script.display().to_string()],
        roots: vec!["Cargo.toml".into()],
        ..Default::default()
    });
    let file = format!("{name}:{}", proj.join("src/main.rs").display());
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "the host's file open", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).path.as_deref() == Some(Path::new(&file)))
    });
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    until(&mut d, &mut app, "the server's diagnostic", |a| {
        a.ed.diagnostics
            .of(id)
            .iter()
            .map(|d| d.message.as_str())
            .eq(["boom"])
    });
    // Its root is the host's project, spelled on the domain.
    let roots: Vec<String> = app
        .lsp
        .status
        .iter()
        .map(|s| s.0.display().to_string())
        .collect();
    assert_eq!(roots, [format!("{name}:{}", proj.display())]);
    // A definition: the server's own path, back as the host's.
    d.keys(&mut app, "gd");
    until(
        &mut d,
        &mut app,
        "the definition, in the host's buffer",
        |a| {
            let v = a.focused_view().unwrap();
            a.ed.views[v].buffer == id
                && a.ed.buffer_of(v).line_of(a.ed.views[v].sels.primary().head) == 1
        },
    );
    assert!(
        app.ed.buffer_at(&proj.join("src/main.rs")).is_none(),
        "no local twin opened"
    );
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// Round four, the rest: a session brings a host's file, directory and
/// shell back without asking for a password — the path at once, the
/// text and the shell when the domain is connected; a dropped master is
/// connected again on the next use; a host's walk is kept, and a change
/// made from here forgets it.
#[test]
fn a_session_on_a_host_restores_lazily_and_a_drop_reconnects() {
    if !sftp_server() {
        eprintln!("no sftp-server here: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-lazy-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("proj")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let (home, proj) = (root.join("home"), root.join("proj"));
    std::fs::write(proj.join("a.txt"), "kept\n").unwrap();
    let db = root.join("state.db");
    let name = format!("z{}", std::process::id());
    let there = format!("{name}:{}", proj.display());
    let file = format!("{there}/a.txt");
    {
        let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
        app.open_store(Some(&db));
        ex(&mut d, &mut app, &format!("e {file}"));
        until(&mut d, &mut app, "open", |a| {
            a.ed.buffer_at(Path::new(&file))
                .is_some_and(|id| a.ed.buffers[id].text() == "kept\n")
        });
        ex(&mut d, &mut app, &format!("cd {there}"));
        app.save_session();
        ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    }

    let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
    app.open_store(Some(&db));
    assert!(app.restore_session());
    d.frame(&mut app);
    // The path at once, read only and empty; nothing connected, nothing
    // asked.
    let id = app
        .ed
        .buffer_at(Path::new(&file))
        .expect("the host's file restored");
    assert!(app.ed.buffers[id].loading().is_some() && app.ed.buffers[id].read_only);
    assert_eq!(app.ed.buffers[id].text(), "");
    assert!(!app.layout.dock_open, "no master asked for at launch");
    assert_eq!(app.ed.cwd, Path::new(&there), "the tab's directory kept");
    // Connected: the text comes.
    ex(&mut d, &mut app, &format!("domain connect {name}"));
    until(&mut d, &mut app, "the restored text", |a| {
        a.ed.buffers[id].loading().is_none() && a.ed.buffers[id].text() == "kept\n"
    });
    assert!(!app.ed.buffers[id].read_only);
    // A host's walk: said once, kept, forgotten by a change from here.
    let walk = |app: &mut Kawoosh| {
        app.run_lua_source(
            "t",
            &format!(
                "kawoosh.fs.walk('{there}', function(p) table.sort(p); kawoosh.opt('walked', table.concat(p, ',')) end)"
            ),
        );
    };
    walk(&mut app);
    until(&mut d, &mut app, "the walk", |a| {
        a.ed.settings.str("walked") == Some("a.txt")
    });
    std::fs::write(proj.join("b.txt"), "outside").unwrap();
    walk(&mut app);
    d.frame(&mut app);
    assert_eq!(app.ed.settings.str("walked"), Some("a.txt"), "kept");
    app.run_lua_source("t", &format!("kawoosh.fs.write('{there}/c.txt', 'here')"));
    walk(&mut app);
    until(&mut d, &mut app, "walked again", |a| {
        a.ed.settings.str("walked") == Some("a.txt,b.txt,c.txt")
    });
    // The master dropped: the next use connects again and does it.
    let ctl = std::fs::read_dir(kawoosh_systems::io::socket_path().parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.to_string_lossy().ends_with(&format!("-{name}.ctl")))
        .expect("the control file");
    std::fs::remove_file(&ctl).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    ex(&mut d, &mut app, &format!("e {there}/b.txt"));
    until(&mut d, &mut app, "connected again, the file open", |a| {
        a.ed.buffer_at(Path::new(&format!("{there}/b.txt")))
            .is_some_and(|id| a.ed.buffers[id].text() == "outside")
    });
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// A connection that drops by itself (domains.md R2; the todo: "when
/// ssh disconnects we should indicate it and add reconnect command for
/// current dir. funny thing is, i still can spawn terminals if i had
/// some other buffer open"): the master gone, the domain is said to be
/// disconnected — a corner line and the log, no toast, the status line
/// of a file on it, `:domain` — nothing of it is held, so a terminal
/// asked for there says so rather than half work; the shell it took
/// down stays in its pane, and `:domain reconnect` from the file brings
/// the host back and the shell with it, in that pane.
#[test]
fn a_dropped_connection_is_said_and_reconnects() {
    if !sftp_server() {
        eprintln!("no sftp-server here: skipped");
        return;
    }
    let root = std::env::temp_dir().join(format!("kawoosh-drop-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("proj")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let (home, proj) = (root.join("home"), root.join("proj"));
    std::fs::write(proj.join("a.txt"), "on the host\n").unwrap();
    let name = format!("q{}", std::process::id());
    let (mut d, mut app) = ssh_app(&name, &home.display().to_string());
    let there = format!("{name}:{}", proj.display());
    let file = format!("{there}/a.txt");
    ex(&mut d, &mut app, &format!("cd {there}"));
    until(&mut d, &mut app, "connected, the tab there", |a| {
        a.ed.cwd == Path::new(&there)
    });
    // A shell on the host, in its own pane; then the file in front.
    app.shell_command("term", &[], None);
    let t = app
        .term_of_focused()
        .expect("the terminal's reserved identity");
    // Through the master already: its prompt printed.
    until(&mut d, &mut app, "the host's shell's prompt", |a| {
        a.terms
            .map
            .get(&t)
            .is_some_and(|t| t.domain().is_some() && !t.scrollback_text().trim().is_empty())
    });
    // `:` from the shell's pane: after the escape.
    d.press(&mut app, "<C-\\>");
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "the host's file", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).text() == "on the host\n")
    });
    let shells = |a: &Kawoosh| {
        a.layout
            .all_panes()
            .into_iter()
            .filter(|p| a.layout.content(*p) == Some(kawoosh::layout::Content::Terminal(t)))
            .count()
    };
    assert_eq!(shells(&app), 1);
    let corner = |a: &Kawoosh, words: &str| {
        a.notes
            .shown
            .iter()
            .any(|s| !s.toast && s.text.contains(words))
    };
    // The connection drops: the master ends by itself, and the
    // channels through it.
    let ctl = std::fs::read_dir(kawoosh_systems::io::socket_path().parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.to_string_lossy().ends_with(&format!("-{name}.ctl")))
        .expect("the control file");
    std::fs::remove_file(&ctl).unwrap();
    // Said once, with ssh's word when it said one first: the master's,
    // or the shell's channel's, whichever ended first.
    let dropped = format!("{name}: disconnected");
    until(&mut d, &mut app, "the drop said", |a| corner(a, &dropped));
    let said: Vec<_> = app
        .notes
        .shown
        .iter()
        .filter(|s| s.text.contains(&dropped))
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0]
            .text
            .ends_with("closed by remote host. (:domain reconnect)")
            || said[0].text.ends_with("closed. (:domain reconnect)"),
        "{said:?}"
    );
    assert_eq!(toasted(&app, &name), 0, "no toast: {:?}", app.notes.shown);
    until(&mut d, &mut app, "the shell's end", |a| {
        a.terms.done.contains_key(&t)
    });
    assert_eq!(shells(&app), 1, "the shell kept in its pane");
    d.frame(&mut app);
    let texts: Vec<String> = d
        .core
        .nodes()
        .iter()
        .filter_map(|n| n.text.clone())
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains(&format!("[{name}: disconnected]"))),
        "the file's status line says so: {texts:?}"
    );
    ex(&mut d, &mut app, "domain");
    let listing = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(listing.contains("\tdisconnected: "), "{listing}");
    ex(&mut d, &mut app, "q");
    // Nothing of it held: a terminal there is refused, and says why.
    let before = app.terms.map.len();
    let panes = app.layout.all_panes();
    app.shell_command("term", &[], None);
    assert_eq!(
        app.terms.map.len(),
        before,
        "no terminal through a dropped master"
    );
    assert_eq!(app.layout.all_panes(), panes, "no pending terminal pane");
    assert_eq!(
        app.ed.message,
        format!("{name}: disconnected (:domain reconnect {name})")
    );
    // Reconnected from the file, its host the default: the shell back in
    // its pane, running again.
    ex(&mut d, &mut app, "domain reconnect");
    until(&mut d, &mut app, "connected again, the shell back", |a| {
        kawoosh_doc::fs::is_registered(&name)
            && !a.terms.done.contains_key(&t)
            && a.terms.map.get(&t).is_some_and(|t| t.domain().is_some())
    });
    assert_eq!(shells(&app), 1, "in the same pane");
    d.frame(&mut app);
    assert!(
        !d.core.nodes().iter().any(|n| n
            .text
            .as_deref()
            .is_some_and(|t| t.contains("disconnected]"))),
        "the status line connected again"
    );
    ex(&mut d, &mut app, &format!("domain disconnect {name}"));
    std::fs::remove_dir_all(&root).ok();
}

/// WSL (domains.md, "WSL, and the picker"), against the real default
/// distro where there is one: `wsl:` connects with no settings and no
/// pane; a file of the distro's is opened, written and read back through
/// the share; the share's own spelling of it is the same buffer, and the
/// distro's `/mnt/c` is the local disk; a process runs in the distro in
/// the tab's directory; a terminal's `$EDITOR` is this window, through
/// the Windows binary run by interop.
#[test]
fn a_wsl_distro_is_a_domain() {
    let Some(probe) = kawoosh_systems::wsl::Wsl::new(None).and_then(|w| w.probe().ok()) else {
        eprintln!("no WSL distro here: skipped");
        return;
    };
    let share = kawoosh_systems::wsl::share(&probe.distro).expect("the distro's share");
    let dir = format!("/tmp/kawoosh-wsl-{}", std::process::id());
    let local = |p: &str| share.join(p.trim_start_matches('/').replace('/', "\\"));
    std::fs::create_dir_all(local(&dir)).unwrap();
    std::fs::write(local(&format!("{dir}/a.txt")), "in the distro\n").unwrap();

    let root = std::env::temp_dir().join(format!("kawoosh-wsl-local-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(&root).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    std::fs::write(root.join("here.txt"), "on windows\n").unwrap();

    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let sock = root.join("k.sock");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    app.cli_exe = Some(env!("CARGO_BIN_EXE_kawoosh").into());

    let file = format!("wsl:{dir}/a.txt");
    ex(&mut d, &mut app, &format!("e {file}"));
    assert!(app.ed.message.contains("starting"), "{}", app.ed.message);
    assert!(!app.layout.dock_open, "no pane: nothing to type");
    until(&mut d, &mut app, "connected and opened", |a| {
        a.focused_view().is_some_and(|v| {
            let b = a.ed.buffer_of(v);
            b.path.as_deref() == Some(Path::new(&file)) && b.text() == "in the distro\n"
        })
    });
    d.keys(&mut app, "Ahere ");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(local(&format!("{dir}/a.txt"))).unwrap(),
        "in the distrohere \n",
        "{}",
        app.ed.message
    );
    // One file, one buffer: the share's spelling is the domain's, the
    // distro's drive the local disk.
    let buffers = app.ed.buffers.len();
    let unc = format!(
        "\\\\wsl.localhost\\{}{}",
        probe.distro,
        dir.replace('/', "\\")
    );
    ex(&mut d, &mut app, &format!("e {unc}\\a.txt"));
    assert_eq!(focused_name(&app), "a.txt");
    assert_eq!(app.ed.buffers.len(), buffers, "the same buffer");
    let here = root.join("here.txt");
    let mounted = kawoosh_systems::wsl::mounted(&here, &probe.mount).unwrap();
    ex(&mut d, &mut app, &format!("e wsl:{mounted}"));
    until(&mut d, &mut app, "the local file", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).text() == "on windows\n")
    });
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).path.as_deref(), Some(here.as_path()));
    ex(&mut d, &mut app, "domain");
    let v = app.focused_view().unwrap();
    let listing = app.ed.buffer_of(v).text();
    assert!(
        listing.contains(&format!(
            "wsl\twsl: {} (default)\tconnected · files over the \\\\wsl.localhost share\t1 open",
            probe.distro
        )),
        "{listing}"
    );
    d.keys(&mut app, "q");

    // A process in the distro, in the tab's directory, its home the
    // distro's; the login shell's PATH with it.
    let there = format!("wsl:{dir}");
    ex(&mut d, &mut app, &format!("cd {there}"));
    assert_eq!(app.ed.cwd, Path::new(&there));
    app.run_lua_source(
        "t",
        r#"kawoosh.spawn({ "sh", "-c", 'echo "$PWD|$HOME"' }, { on_lines = function(l) kawoosh.echo('ran ' .. l[1]) end })"#,
    );
    until(&mut d, &mut app, "the process's line", |a| {
        a.ed.message.starts_with("ran ")
    });
    assert_eq!(app.ed.message, format!("ran {dir}|{}", probe.home));

    // A terminal whose `$EDITOR` opens the distro's file here, and
    // waits for it. `sh -c`, whatever the login shell reads.
    ex(
        &mut d,
        &mut app,
        "term sh -c '\"$KAWOOSH_BIN\" edit --wait note.txt && echo edited > done.txt'",
    );
    let note = format!("wsl:{dir}/note.txt");
    let t = app.terms.map.keys().copied().max().expect("the terminal");
    for _ in 0..1000 {
        if app
            .focused_view()
            .is_some_and(|v| app.ed.buffer_of(v).path.as_deref() == Some(Path::new(&note)))
        {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let rows = app.terms.map.get(&t).map_or(0, |t| t.size().rows as usize);
    let screen: Vec<String> = (0..rows)
        .filter_map(|r| app.terms.map.get(&t).map(|t| t.row_text(r)))
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(
        app.focused_view()
            .and_then(|v| app.ed.buffer_of(v).path.clone()),
        Some(PathBuf::from(&note)),
        "the distro's $EDITOR opening here; the terminal: {screen:#?} ({})",
        app.ed.message
    );
    d.keys(&mut app, "ihello");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "wq");
    app.wait_for_jobs();
    assert_eq!(
        std::fs::read_to_string(local(&format!("{dir}/note.txt"))).unwrap(),
        "hello"
    );
    let done = local(&format!("{dir}/done.txt"));
    for _ in 0..500 {
        if done.exists() {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(done.exists(), "the distro's $EDITOR returned");
    // The keys are the terminal's again: the command called, not typed.
    app.shell_command("domain disconnect", &["wsl".to_string()], None);
    assert!(!kawoosh_doc::fs::is_registered("wsl"));
    std::fs::remove_dir_all(local(&dir)).ok();
    std::fs::remove_dir_all(&root).ok();
}

/// The domains' picker (domains.md W3): every domain there is — the
/// settings' first, how each stands — and a pick a new tab on the
/// machine, its home listed and its working directory, connected first.
#[test]
fn the_domains_picker_opens_a_tab_on_a_machine() {
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(&mut d, &mut app, "set domains.zbox.ssh=nowhere.invalid");
    ex(&mut d, &mut app, "domain pick");
    app.run_lua_source(
        "t",
        r#"local d = kawoosh.domains()[1]; kawoosh.echo(d.name .. "|" .. d.kind .. "|" .. d.target .. "|" .. d.label .. "|" .. d.from .. "|" .. d.state)"#,
    );
    assert_eq!(
        app.ed.message,
        "zbox|ssh|nowhere.invalid|ssh: nowhere.invalid|settings|down"
    );
    // What `down` means, and what to do about it, in the row's preview.
    app.run_lua_source("t", r#"kawoosh.echo(kawoosh.domains()[1].means)"#);
    assert!(
        app.ed
            .message
            .starts_with("not connected: nothing is open to it. <C-o>"),
        "{}",
        app.ed.message
    );
    let Some(probe) = kawoosh_systems::wsl::Wsl::new(None).and_then(|w| w.probe().ok()) else {
        eprintln!("no WSL distro here: the tab skipped");
        return;
    };
    app.run_lua_source(
        "t",
        r#"for _, d in ipairs(kawoosh.domains()) do if d.name == "wsl" then kawoosh.echo(d.from .. "|" .. d.target) end end"#,
    );
    assert_eq!(app.ed.message, "WSL|", "the default distro, found");
    // Every distro says it is one: its label `wsl: DISTRO`, and one
    // found rather than named is `wsl-` and its name.
    app.run_lua_source(
        "t",
        r#"local out = {}
           for _, d in ipairs(kawoosh.domains()) do
             if d.kind == "wsl" then out[#out + 1] = d.name .. "=" .. d.label end
           end
           kawoosh.echo(table.concat(out, ";"))"#,
    );
    let rows: Vec<String> = app.ed.message.split(';').map(str::to_string).collect();
    assert!(
        rows.contains(&format!("wsl=wsl: {} (default)", probe.distro)),
        "{rows:?}"
    );
    for (d, default) in kawoosh_systems::wsl::distros().unwrap() {
        if !default {
            let n = format!("wsl-{}", d.to_lowercase());
            assert!(rows.contains(&format!("{n}=wsl: {d}")), "{rows:?}");
        }
    }
    // The distro under a name of this test's: the registry of connected
    // domains is the process's, and another test has `wsl`.
    d.key(&mut app, "escape", KeyMods::default());
    let name = format!("w{}", std::process::id());
    ex(
        &mut d,
        &mut app,
        &format!("set domains.{name}.wsl={}", probe.distro),
    );
    ex(&mut d, &mut app, "domain pick");
    let tabs = app.layout.tabs.len();
    d.keys(&mut app, &name);
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(app.layout.tabs.len(), tabs + 1, "a tab, at once");
    let home = format!("{name}:{}", probe.home);
    until(&mut d, &mut app, "the home listed in the tab", |a| {
        focused_name(a) == format!("dir: {home}")
    });
    assert_eq!(app.ed.cwd, Path::new(&home), "the tab's directory");
    // Up, the picker says what that is; `<C-x>` lets it go, and the row
    // says so.
    ex(&mut d, &mut app, "domain pick");
    let row = |app: &mut Kawoosh, name: &str| {
        app.run_lua_source(
            "t",
            &format!(
                r#"for _, d in ipairs(kawoosh.domains()) do if d.name == "{name}" then kawoosh.echo(d.state .. "|" .. d.means) end end"#
            ),
        );
        app.ed.message.clone()
    };
    let up = row(&mut app, &name);
    assert!(up.starts_with("up|connected: the distro answered"), "{up}");
    d.keys(&mut app, &name);
    d.key(&mut app, "x", KeyMods::NONE.with_ctrl());
    until(&mut d, &mut app, "disconnected", |_| {
        !kawoosh_doc::fs::is_registered(&name)
    });
    d.frame(&mut app);
    let down = row(&mut app, &name);
    assert!(down.starts_with("down|not connected"), "{down}");
}

/// A language server for a distro's file runs in the distro, through
/// `wsl.exe` with the login shell's PATH, in the project's root there;
/// what it says of its own paths comes back on the domain. A walk of
/// the distro's directory is the local walker's over the share, cut on
/// `/`, hidden entries left out.
#[test]
fn a_language_server_runs_in_the_distro() {
    let Some(probe) = kawoosh_systems::wsl::Wsl::new(None).and_then(|w| w.probe().ok()) else {
        eprintln!("no WSL distro here: skipped");
        return;
    };
    let share = kawoosh_systems::wsl::share(&probe.distro).expect("the distro's share");
    let dir = format!("/tmp/kawoosh-wsl-lsp-{}", std::process::id());
    let local = |p: &str| share.join(p.trim_start_matches('/').replace('/', "\\"));
    std::fs::create_dir_all(local(&format!("{dir}/proj/src"))).unwrap();
    std::fs::create_dir_all(local(&format!("{dir}/proj/.hidden"))).unwrap();
    std::fs::write(
        local(&format!("{dir}/proj/Cargo.toml")),
        "[package]\nname = \"x\"\n",
    )
    .unwrap();
    std::fs::write(
        local(&format!("{dir}/proj/src/main.rs")),
        "fn main() {\n    hel\n}\n",
    )
    .unwrap();
    std::fs::write(local(&format!("{dir}/proj/.hidden/x")), "").unwrap();

    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    // A name of this test's: the registry of connected domains is the
    // process's, and another test has `wsl`.
    let name = format!("l{}w", std::process::id());
    ex(
        &mut d,
        &mut app,
        &format!("set domains.{name}.wsl={}", probe.distro),
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_lsp.py");
    let script = kawoosh_systems::fs::canonicalize(&script).unwrap();
    app.add_lsp_server(kawoosh_systems::lsp::ServerDef {
        language: "rust".into(),
        command: "python3".into(),
        args: vec![kawoosh_systems::wsl::mounted(&script, &probe.mount).unwrap()],
        roots: vec!["Cargo.toml".into()],
        ..Default::default()
    });
    let proj = format!("{name}:{dir}/proj");
    let file = format!("{proj}/src/main.rs");
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "the distro's file open", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).path.as_deref() == Some(Path::new(&file)))
    });
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    until(&mut d, &mut app, "the server's diagnostic", |a| {
        a.ed.diagnostics
            .of(id)
            .iter()
            .map(|d| d.message.as_str())
            .eq(["boom"])
    });
    let roots: Vec<String> = app
        .lsp
        .status
        .iter()
        .map(|s| s.0.display().to_string())
        .collect();
    assert_eq!(
        roots,
        std::slice::from_ref(&proj),
        "its root, spelled on the domain"
    );
    d.keys(&mut app, "gd");
    until(
        &mut d,
        &mut app,
        "the definition, in the distro's buffer",
        |a| {
            let v = a.focused_view().unwrap();
            a.ed.views[v].buffer == id
                && a.ed.buffer_of(v).line_of(a.ed.views[v].sels.primary().head) == 1
        },
    );
    assert_eq!(
        app.ed.buffers.values().filter(|b| b.path.is_some()).count(),
        1,
        "no twin opened"
    );
    assert_eq!(
        kawoosh_systems::fs::walk(Path::new(&proj), 100).unwrap(),
        ["Cargo.toml", "src/main.rs"]
    );
    app.shell_command("domain disconnect", &[name], None);
    std::fs::remove_dir_all(local(&dir)).ok();
}

fn rewrite_at_fixed_time(file: &Path, bytes: &str) {
    std::fs::write(file, bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
        .unwrap();
}

#[test]
fn checktime_after_reload_still_detects_same_stamp_changes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let name = format!("tick{}", std::process::id());
    kawoosh_doc::fs::register(&name, Arc::new(Mirror(dir.path().to_owned())));
    let path = PathBuf::from(format!("{name}:/a.txt"));
    rewrite_at_fixed_time(&file, "base");
    let mut app = Kawoosh::new("*scratch*", "");
    let id = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::from_file(&path).unwrap());
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);

    for text in ["peer", "next"] {
        rewrite_at_fixed_time(&file, text);
        assert_eq!(
            kawoosh_doc::Stamp::of(&path),
            app.ed.buffers[id].disk_stamp()
        );
        ex(&mut d, &mut app, "checktime");
        assert_eq!(app.ed.buffers[id].text(), text);
    }
    app.ed.buffers[id].replace(0..4, "mine");
    rewrite_at_fixed_time(&file, "last");
    ex(&mut d, &mut app, "checktime");
    assert_eq!(
        toasted(&app, "changed on disk while it has unsaved changes"),
        1
    );
    assert_eq!(app.ed.buffers[id].text(), "mine");
    assert!(app.ed.buffers[id].modified);
    assert_eq!(std::fs::read(&file).unwrap(), b"last");
    kawoosh_doc::fs::unregister(&name);
}

/// No inode or change counter on this domain. Even all metadata together
/// cannot distinguish the revisions that arrived within one clock tick.
#[test]
fn same_stamp_domain_saves_verify_the_accepted_bytes() {
    use kawoosh_doc::{Buffer, Stamp};
    use kawoosh_editor::{Editor, disk::Disk};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let name = format!("coarse{}", std::process::id());
    kawoosh_doc::fs::register(&name, Arc::new(Mirror(dir.path().to_owned())));
    let path = PathBuf::from(format!("{name}:/a.txt"));
    let rewrite = |bytes: &str| rewrite_at_fixed_time(&file, bytes);
    rewrite("base");
    let mut ed = Editor::new();
    let id = ed.add_buffer(Buffer::from_file(&path).unwrap());
    ed.buffers[id].replace(0..4, "mine");
    let planned = ed.plan_write(id, path.clone(), false).unwrap();
    rewrite("peer");
    assert_eq!(Stamp::of(&path), ed.buffers[id].disk_stamp());
    assert_eq!(ed.disk_state(id), Disk::Changed);
    assert!(!ed.write_target(&planned));
    assert!(ed.save(id).is_err());
    assert_eq!(ed.write_all().changed, ["a.txt"]);
    assert_eq!(std::fs::read(&file).unwrap(), b"peer");

    ed.keep_mine(id).unwrap();
    assert_eq!(ed.disk_state(id), Disk::Same);
    let forced = ed.plan_write(id, path.clone(), true).unwrap();
    rewrite("next");
    assert!(!ed.write_target(&forced));
    assert!(ed.save(id).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"next");
    ed.keep_mine(id).unwrap();
    ed.save(id).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"mine");
    rewrite("last");
    assert_eq!(ed.disk_state(id), Disk::Changed);
    kawoosh_doc::fs::unregister(&name);
}
