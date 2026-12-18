//! A host's latency on the frame (docs/design/domains.md, "Built,
//! speed"): a mirrored host whose every call takes a while, counted by
//! the thread it was made on — the frame's, or another — while the keys
//! a session on a host is made of are pressed.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_doc::fs::{Entry, Fs, Stat};
use kui_native::KeyMods;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// A host whose `/` is a local directory, each call `delay` long, every
/// call made on `frame`'s thread kept with where it came from.
struct Slow {
    root: PathBuf,
    delay: Duration,
    frame: ThreadId,
    calls: Mutex<Vec<(String, bool, String)>>,
}

fn secs(m: &std::fs::Metadata) -> Option<u64> {
    m.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

impl Slow {
    fn at(&self, p: &Path) -> PathBuf {
        self.root.join(p.strip_prefix("/").unwrap_or(p))
    }
    fn call(&self, op: &str, p: &Path) {
        let on_frame = std::thread::current().id() == self.frame;
        let from = if on_frame || std::env::var_os("KAWOOSH_LAG_CALLS").is_some() {
            // The first frames of this workspace's code above the fs
            // layer: what asked.
            let bt = std::backtrace::Backtrace::force_capture().to_string();
            bt.lines()
                .filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit()))
                .map(|l| l.trim().split_once(": ").map_or(l, |x| x.1).to_string())
                .filter(|l| {
                    (l.starts_with("kawoosh") || l.starts_with("kawoosh_"))
                        && !l.contains("remote_frames::")
                        && !l.contains("kawoosh_systems::fs::")
                        && !l.contains("kawoosh_doc::fs::")
                })
                .take(4)
                .collect::<Vec<_>>()
                .join(" < ")
        } else {
            String::new()
        };
        self.calls
            .lock()
            .unwrap()
            .push((format!("{op} {}", p.display()), on_frame, from));
        std::thread::sleep(self.delay);
    }
    fn take(&self) -> Vec<(String, bool, String)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

impl Fs for Slow {
    fn local(&self, p: &Path) -> Option<PathBuf> {
        Some(self.at(p))
    }
    fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
        self.call("read", p);
        std::fs::read(self.at(p))
    }
    fn write(&self, p: &Path, bytes: &[u8]) -> io::Result<()> {
        self.call("write", p);
        std::fs::write(self.at(p), bytes)
    }
    fn stat(&self, p: &Path) -> io::Result<Stat> {
        self.call("stat", p);
        let m = std::fs::metadata(self.at(p))?;
        Ok(Stat {
            is_dir: m.is_dir(),
            is_file: m.is_file(),
            is_symlink: false,
            size: m.len(),
            modified: secs(&m),
            ..Default::default()
        })
    }
    fn list(&self, p: &Path) -> io::Result<Vec<Entry>> {
        self.call("list", p);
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
        self.call("rename", a);
        std::fs::rename(self.at(a), self.at(b))
    }
    fn remove(&self, p: &Path) -> io::Result<()> {
        self.call("remove", p);
        let at = self.at(p);
        if at.is_dir() {
            std::fs::remove_dir_all(at)
        } else {
            std::fs::remove_file(at)
        }
    }
    fn create(&self, p: &Path, is_dir: bool) -> io::Result<()> {
        self.call("create", p);
        if is_dir {
            std::fs::create_dir_all(self.at(p))
        } else {
            std::fs::write(self.at(p), "")
        }
    }
    fn canonicalize(&self, p: &Path) -> io::Result<PathBuf> {
        self.call("canonicalize", p);
        let path = self.at(p).canonicalize()?;
        Ok(Path::new("/").join(path.strip_prefix(self.root.canonicalize()?).unwrap()))
    }
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

fn until(d: &mut Drive, app: &mut Kawoosh, what: &str, done: impl Fn(&Kawoosh) -> bool) {
    for _ in 0..1000 {
        d.frame(app);
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("never: {what} ({})", app.ed.message);
}

fn focused_name(app: &Kawoosh) -> String {
    app.focused_view()
        .map(|v| app.ed.buffer_of(v).name.clone())
        .unwrap_or_default()
}

/// What one step asked of the host: on the frame, and in all.
struct Step {
    name: &'static str,
    frame: usize,
    all: usize,
    took: Duration,
    sites: Vec<(usize, String)>,
    calls: Vec<(String, bool, String)>,
}

/// A step kept, and said when the run is asked to say (`KAWOOSH_LAG_MS`).
fn push(steps: &mut Vec<Step>, s: Step) {
    if std::env::var_os("KAWOOSH_LAG_MS").is_some() {
        eprintln!(
            "{:<24} frame {:>4}  all {:>4}  {:>6} ms",
            s.name,
            s.frame,
            s.all,
            s.took.as_millis()
        );
        for (n, site) in &s.sites {
            eprintln!("      {n:>4} x {site}");
        }
        if std::env::var_os("KAWOOSH_LAG_CALLS").is_some() {
            for (what, on_frame, _from) in &s.calls {
                eprintln!(
                    "        {} {what}  <- {}",
                    if *on_frame { "F" } else { " " },
                    _from
                );
            }
        }
    }
    steps.push(s);
}

fn step(host: &Slow, name: &'static str, took: Duration) -> Step {
    let calls = host.take();
    let mut sites: Vec<(usize, String)> = Vec::new();
    for (what, on_frame, from) in calls.iter().filter(|c| c.1) {
        let _ = on_frame;
        let key = format!("{} <- {from}", what.split(' ').next().unwrap_or(""));
        match sites.iter_mut().find(|s| s.1 == key) {
            Some(s) => s.0 += 1,
            None => sites.push((1, key)),
        }
    }
    Step {
        name,
        frame: calls.iter().filter(|c| c.1).count(),
        all: calls.len(),
        took,
        sites,
        calls,
    }
}

/// The command runs through the SSH stand-in. Its paths also exist here,
/// but the domain serves different files and counts calls on the frame.
#[cfg(unix)]
#[test]
fn remote_compile_locations_use_the_step_domain_off_the_frame() {
    use kawoosh_systems::io::{Ssh, Transport, register_transport, unregister_transport};
    let name = format!("build{}", std::process::id());
    let dir = std::env::temp_dir().join(&name);
    let host = Arc::new(Slow {
        root: dir.join("mirror"),
        delay: Duration::from_millis(5),
        frame: std::thread::current().id(),
        calls: Mutex::new(Vec::new()),
    });
    std::fs::create_dir_all(host.at(&dir)).unwrap();
    for file in ["one.c", "two.c"] {
        std::fs::write(dir.join(file), "local\n").unwrap();
        std::fs::write(host.at(&dir.join(file)), "remote\nline two\n").unwrap();
    }
    std::fs::create_dir_all(host.at(&dir.join("build"))).unwrap();
    std::fs::write(host.at(&dir.join("build/output.o")), "object").unwrap();
    std::fs::write(dir.join("missing.c"), "local only\n").unwrap();
    let ctl = dir.join("ctl");
    std::fs::write(&ctl, "").unwrap();
    let ssh = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_ssh.py");
    register_transport(
        &name,
        Transport::Ssh(Ssh {
            ssh: ssh.display().to_string(),
            host: dir.display().to_string(),
            ctl,
            master: true,
            builtin: false,
            client: None,
            fall_back: false,
        }),
    );
    kawoosh_doc::fs::register(&name, host.clone());
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    d.frame(&mut app);
    let where_run = format!("{name}:{}", dir.display());
    app.compile_in(
        &format!(
            r"printf 'missing.c:1:1\none.c:2:3\n{}/two.c:2:4\none.c:1:2\n./build/\n'",
            dir.display()
        ),
        PathBuf::from(&where_run),
    );
    until(&mut d, &mut app, "compile done", |a| !a.compile.running());
    let output = app.ed.buffers[app.compile.buffer().unwrap()].text();
    assert!(output.contains("one.c:2:3\n"), "{output}");
    let pane = app.layout.focused();
    host.take();
    for (keys, file, at) in [
        ("]q]q", "two.c", 10),
        ("]q", "one.c", 1),
        ("[q[q", "one.c", 9),
        // At the first location a backward miss cannot swallow the
        // two forward steps queued behind it.
        ("[q]q]q", "one.c", 1),
        ("[q", "two.c", 10),
        ("ggjjj<CR>", "one.c", 9),
        ("ggjjjjgx", "two.c", 10),
    ] {
        app.layout.focus(pane);
        if keys == "[q[q" {
            // Let the first jump take focus between the next bracket
            // and its q, even on a slow host.
            d.press(&mut app, "[q[");
            until(&mut d, &mut app, "first backward jump", |a| {
                a.layout.focused() != pane
            });
            d.press(&mut app, "q");
        } else {
            d.press(&mut app, keys);
        }
        let expected = PathBuf::from(format!("{where_run}/{file}"));
        until(&mut d, &mut app, keys, |a| {
            a.focused_view().is_some_and(|v| {
                let b = a.ed.buffer_of(v);
                b.path.as_ref() == Some(&expected)
                    && b.text().starts_with("remote")
                    && a.ed.views[v].sels.primary().head == at
            })
        });
    }
    app.layout.focus(pane);
    d.press(&mut app, "gg6jgx");
    until(
        &mut d,
        &mut app,
        "gx lists the directory in the build domain",
        |a| {
            a.focused_view()
                .is_some_and(|v| a.ed.buffer_of(v).text().contains("output.o"))
        },
    );
    // Copy mode also takes its paths from the captured host, even
    // when the tab has a tempting local file with the same name.
    app.set_cwd(&dir);
    let term = app.add_headless_terminal();
    app.terms
        .map
        .get_mut(&term)
        .unwrap()
        .set_domain(&name, where_run.clone().into());
    app.feed_terminal(term, b"missing.c:1:1\r\none.c:2:3\r\n");
    app.scrollback_to_buffer(term);
    d.frame(&mut app);
    let copy = app.focused_view().unwrap();
    d.press(&mut app, "gg0gx");
    until(&mut d, &mut app, "remote copy mode miss", |a| {
        a.ed.message == "no location on this line"
    });
    assert_eq!(app.focused_view(), Some(copy));
    d.press(&mut app, "j0gx");
    let expected = PathBuf::from(format!("{where_run}/one.c"));
    until(&mut d, &mut app, "remote copy mode hit", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).path.as_ref() == Some(&expected))
    });
    // Already open files can reuse an earlier stat within a frame.
    let calls = host.take();
    for file in ["missing.c", "one.c", "two.c"] {
        let stat = format!("stat {}", dir.join(file).display());
        assert!(
            calls.iter().any(|(op, _, _)| op == &stat),
            "{stat}: {calls:?}"
        );
    }
    assert!(calls.iter().all(|(_, on_frame, _)| !on_frame), "{calls:?}");
    unregister_transport(&name);
    kawoosh_doc::fs::unregister(&name);
    std::fs::remove_dir_all(&dir).ok();
}

/// A project on a host, its files a few directories deep, and the
/// session a user makes there: a file opened, moved through, typed in
/// and written; `-` to its directory and its parent, into another; the
/// files picker. Each step's calls on the frame are counted — a call
/// there is the window stopped for a round trip.
fn a_session_on(delay_ms: u64) -> Vec<Step> {
    let root = std::env::temp_dir().join(format!(
        "kawoosh-remote-frames-{}-{delay_ms}",
        std::process::id()
    ));
    std::fs::remove_dir_all(&root).ok();
    let src = root.join("proj/src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(root.join("proj/.git")).unwrap();
    std::fs::write(root.join("proj/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(root.join("proj/Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
    std::fs::write(root.join("proj/.editorconfig"), "root = true\n").unwrap();
    let text: String = (0..200).map(|i| format!("fn f{i}() {{}}\n")).collect();
    std::fs::write(src.join("main.rs"), &text).unwrap();
    for i in 0..20 {
        std::fs::write(src.join(format!("m{i}.rs")), "fn x() {}\n").unwrap();
    }
    std::fs::create_dir_all(root.join("proj/docs")).unwrap();
    std::fs::write(root.join("proj/docs/a.md"), "# a\n").unwrap();

    let name = format!("lag{}x{delay_ms}", std::process::id());
    let host = Arc::new(Slow {
        root: root.clone(),
        delay: Duration::from_millis(delay_ms),
        frame: std::thread::current().id(),
        calls: Mutex::new(Vec::new()),
    });
    kawoosh_doc::fs::register(&name, host.clone());

    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    host.take();
    let mut steps = Vec::new();
    let file = format!("{name}:/proj/src/main.rs");

    let t = Instant::now();
    ex(&mut d, &mut app, &format!("e {file}"));
    until(&mut d, &mut app, "the file open", |a| {
        a.focused_view()
            .is_some_and(|v| a.ed.buffer_of(v).text().starts_with("fn f0"))
    });
    for _ in 0..5 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, "open", t.elapsed()));

    let t = Instant::now();
    for _ in 0..20 {
        d.keys(&mut app, "j");
    }
    for _ in 0..10 {
        d.keys(&mut app, "k");
    }
    d.keys(&mut app, "G");
    d.keys(&mut app, "gg");
    push(&mut steps, step(&host, "34 motions", t.elapsed()));

    let t = Instant::now();
    d.keys(&mut app, "ohello world");
    d.key(&mut app, "escape", KeyMods::default());
    push(&mut steps, step(&host, "typing 12 chars", t.elapsed()));

    let t = Instant::now();
    for _ in 0..20 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, "20 idle frames", t.elapsed()));

    let t = Instant::now();
    ex(&mut d, &mut app, "w");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, ":w", t.elapsed()));

    let t = Instant::now();
    d.keys(&mut app, "-");
    until(&mut d, &mut app, "the listing", |a| {
        focused_name(a) == format!("dir: {name}:/proj/src")
    });
    for _ in 0..5 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, "- (listing)", t.elapsed()));

    let t = Instant::now();
    for _ in 0..10 {
        d.keys(&mut app, "j");
    }
    push(&mut steps, step(&host, "10 j in the listing", t.elapsed()));

    let t = Instant::now();
    d.keys(&mut app, "-");
    until(&mut d, &mut app, "the parent", |a| {
        focused_name(a) == format!("dir: {name}:/proj")
    });
    for _ in 0..5 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, "- (parent)", t.elapsed()));

    let t = Instant::now();
    d.keys(&mut app, "/docs");
    d.key(&mut app, "enter", KeyMods::default());
    d.key(&mut app, "enter", KeyMods::default());
    until(&mut d, &mut app, "into docs", |a| {
        focused_name(a) == format!("dir: {name}:/proj/docs")
    });
    for _ in 0..5 {
        d.frame(&mut app);
    }
    push(
        &mut steps,
        step(&host, "<CR> into a directory", t.elapsed()),
    );

    let t = Instant::now();
    d.keys(&mut app, "/a.md");
    d.key(&mut app, "enter", KeyMods::default());
    d.key(&mut app, "enter", KeyMods::default());
    until(&mut d, &mut app, "a.md open", |a| focused_name(a) == "a.md");
    for _ in 0..5 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, "<CR> on a file", t.elapsed()));

    let t = Instant::now();
    ex(&mut d, &mut app, &format!("cd {name}:/proj"));
    app.run_lua_source("t", "kawoosh.picker.open('files')");
    let mut rows = String::new();
    for _ in 0..1000 {
        d.frame(&mut app);
        app.run_lua_source(
            "t",
            "local s = kawoosh.picker.state()\n\
             kawoosh.echo(s and table.concat(s.rows or {}, '|') or 'none')",
        );
        rows = app.ed.message.clone();
        if rows.contains("main.rs") {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rows.contains("main.rs"), "the picker's rows: {rows}");
    for _ in 0..5 {
        d.frame(&mut app);
    }
    push(&mut steps, step(&host, "files picker", t.elapsed()));
    d.key(&mut app, "escape", KeyMods::default());

    kawoosh_doc::fs::unregister(&name);
    std::fs::remove_dir_all(&root).ok();
    steps
}

/// The measure, printed: `cargo test --test remote_frames -- --ignored
/// --nocapture`.
/// What the frame waits on a host for, step by step: nothing while the
/// keys move and type, the idle frames and a listing's `j`; one stat
/// for a listing (its directory, asked once a moment however many ask);
/// a stat and a look at the head for a file opened (the openers'), its
/// text read off the frame; and never the file's whole read on it.
#[test]
fn a_host_is_asked_little_on_the_frame() {
    let steps = a_session_on(0);
    let frame = |name: &str| {
        let s = steps.iter().find(|s| s.name == name).expect(name);
        (s.frame, s.sites.clone())
    };
    for quiet in [
        "34 motions",
        "typing 12 chars",
        "20 idle frames",
        "10 j in the listing",
    ] {
        assert_eq!(frame(quiet).0, 0, "{quiet}: {:?}", frame(quiet).1);
    }
    // One stat a moment: the command's and the answer's asks are one
    // when the answer lands in the same moment, two when the machine is
    // busy enough (the whole suite at once) that it lands in the next —
    // never the three a listing asked before.
    for listing in ["- (listing)", "- (parent)", "<CR> into a directory"] {
        assert!(frame(listing).0 <= 2, "{listing}: {:?}", frame(listing).1);
    }
    let (n, sites) = frame("<CR> on a file");
    assert!(n <= 2, "{sites:?}");
    let on_frame_read = steps
        .iter()
        .flat_map(|s| s.sites.iter())
        .any(|(_, site)| site.starts_with("read") && site.contains("buffer_for"));
    assert!(!on_frame_read, "a file's text read on the frame");
}

#[test]
#[ignore]
fn measure_a_session_on_a_slow_host() {
    let ms: u64 = std::env::var("KAWOOSH_LAG_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    a_session_on(ms);
}

#[test]
fn small_remote_saves_never_wait_for_the_host_on_the_frame() {
    let dir = tempfile::tempdir().unwrap();
    let name = format!("save{}", std::process::id());
    let host = Arc::new(Slow {
        root: dir.path().to_owned(),
        delay: Duration::from_millis(5),
        frame: std::thread::current().id(),
        calls: Mutex::new(Vec::new()),
    });
    kawoosh_doc::fs::register(&name, host.clone());
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("*scratch*", "");
    d.frame(&mut app);
    let mut ids = Vec::new();
    for file in ["a.txt", "b.txt"] {
        std::fs::write(dir.path().join(file), "base").unwrap();
        ex(&mut d, &mut app, &format!("e {name}:/{file}"));
        until(&mut d, &mut app, "the file open", |a| {
            focused_name(a) == file && a.ed.buffer_of(a.focused_view().unwrap()).text() == "base"
        });
        d.keys(&mut app, "x");
        ids.push(app.ed.views[app.focused_view().unwrap()].buffer);
    }

    let file = dir.path().join("b.txt");
    let id = ids[1];
    std::fs::write(dir.path().join("c.txt"), "other").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("b.txt", dir.path().join("alias.txt")).unwrap();
    host.take();
    ex(&mut d, &mut app, "w");
    let calls = step(&host, ":w", Duration::ZERO);
    assert_eq!(calls.frame, 0, "{:?}", calls.sites);
    assert!(app.ed.writing.contains_key(&id));
    assert!(app.ed.apply_edits(id, &[(0..1, String::new())]));
    // Opening a different path on the same host must not wait for
    // the host to tell us whether it aliases the pending destination.
    app.open(Path::new(&format!("{name}:/c.txt")));
    #[cfg(unix)]
    let alias = PathBuf::from(format!("{name}:/alias.txt"));
    #[cfg(unix)]
    app.open(&alias);
    app.wait_for_open();
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "other"
    );
    #[cfg(unix)]
    assert!(app.ed.buffer_at(&alias).is_none());
    let calls = step(&host, "open during :w", Duration::ZERO);
    assert_eq!(calls.frame, 0, "{:?}", calls.sites);
    assert!(!calls.calls.iter().any(|(op, _, _)| op == "read /alias.txt"));
    app.open(Path::new(&format!("{name}:/b.txt")));
    app.wait_for_jobs();
    assert_eq!(std::fs::read(&file).unwrap(), b"ase");
    assert!(app.ed.buffers[id].modified);
    assert_eq!(app.ed.buffers[id].text(), "se");

    ex(&mut d, &mut app, "wa");
    app.wait_for_jobs();
    assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"ase");
    assert_eq!(std::fs::read(&file).unwrap(), b"se");
    assert!(ids.iter().all(|&id| !app.ed.buffers[id].modified));
    let calls = step(&host, ":wa", Duration::ZERO);
    assert_eq!(calls.frame, 0, "{:?}", calls.sites);

    d.keys(&mut app, "x");
    std::fs::write(&file, "no").unwrap();
    ex(&mut d, &mut app, "w");
    app.wait_for_jobs();
    assert_eq!(std::fs::read(&file).unwrap(), b"no");
    assert!(app.ed.buffers[id].modified);
    assert!(
        app.ed.message.contains("changed on disk"),
        "{}",
        app.ed.message
    );
    let preview = app.confirm.as_ref().expect("save conflict confirmation");
    assert!(preview.lines.iter().any(|line| line == "-no"));
    let calls = step(&host, "conflict", Duration::ZERO);
    assert_eq!(calls.frame, 0, "{:?}", calls.sites);

    // The host only reports whole seconds. Identical stamps must not
    // authorize a different pair of bytes while the preview is open.
    let modified_at = file.metadata().unwrap().modified().unwrap();
    std::fs::write(&file, "xx").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(modified_at)
        .unwrap();
    d.keys(&mut app, "y");
    app.wait_for_jobs();
    assert_eq!(std::fs::read(&file).unwrap(), b"xx");
    assert!(app.ed.buffers[id].modified);
    let preview = app.confirm.as_ref().expect("refreshed save conflict");
    assert!(preview.lines.iter().any(|line| line == "-xx"));
    d.keys(&mut app, "y");
    app.wait_for_jobs();
    assert_eq!(std::fs::read(&file).unwrap(), b"e");
    assert!(!app.ed.buffers[id].modified);
    assert!(app.confirm.is_none());
    let calls = step(&host, "confirm overwrite", Duration::ZERO);
    assert_eq!(calls.frame, 0, "{:?}", calls.sites);
    kawoosh_doc::fs::unregister(&name);
}

#[cfg(unix)]
#[test]
fn remote_save_as_respects_a_new_file_open_through_a_directory_link() {
    let dir = tempfile::tempdir().unwrap();
    let name = format!("newfile{}", std::process::id());
    let host = Arc::new(Slow {
        root: dir.path().to_owned(),
        delay: Duration::from_millis(1),
        frame: std::thread::current().id(),
        calls: Mutex::new(Vec::new()),
    });
    std::fs::create_dir(dir.path().join("real")).unwrap();
    std::os::unix::fs::symlink("real", dir.path().join("alias")).unwrap();
    std::fs::write(dir.path().join("a.txt"), "Alpha").unwrap();
    kawoosh_doc::fs::register(&name, host);
    let mut d = Drive::new(900., 500.);
    let mut app = Kawoosh::new("*scratch*", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("e {name}:/real/b.txt"));
    app.wait_for_open();
    d.press(&mut app, "iBeta<Esc>");
    let draft = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(&mut d, &mut app, &format!("e {name}:/a.txt"));
    app.wait_for_open();
    for cmd in ["w!", "w"] {
        ex(&mut d, &mut app, &format!("{cmd} {name}:/alias/b.txt"));
        app.wait_for_jobs();
        assert!(!dir.path().join("real/b.txt").exists(), "{cmd}");
        assert!(
            app.ed.message.contains("already open"),
            "{}",
            app.ed.message
        );
        assert_eq!(focused_name(&app), "a.txt");
        assert_eq!(app.ed.buffers[draft].text(), "Beta");
        assert!(app.ed.buffers[draft].modified);
    }
    kawoosh_doc::fs::unregister(&name);
}
