//! Compile commands by name (docs/design/compile.md Decision 7):
//! `compile.commands` in the settings called as `:compile NAME [ARGS]`,
//! `compile.default` the bare one, `%` the file from where the command
//! runs, the lines run kept by the memory and offered again, `<Tab>`
//! over the names and the paths, and a trusted `init.lua` saying where
//! with `kawoosh.project` and `kawoosh.fs.join`.
//!
//! Each reads what a Unix shell prints (`echo %`, `pwd`), so the file is
//! unix's alone: on Windows its helpers would be dead code.
#![cfg(unix)]

mod drive;

use std::path::{Path, PathBuf};

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::settings::{PROJECT_DIR, SETTINGS_FILE};
use kui_native::KeyMods;

fn project(tag: &str, settings: &str) -> PathBuf {
    // SAFETY: this binary's commands are POSIX, and its colour tests ask
    // for the defaults and then none; no test reads other values of these.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh");
        for key in [
            "NO_COLOR",
            "FORCE_COLOR",
            "CLICOLOR",
            "CLICOLOR_FORCE",
            "CARGO_TERM_COLOR",
        ] {
            std::env::remove_var(key);
        }
    }
    let dir = std::env::temp_dir().join(format!("kawoosh-compile-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("sub/deeper")).unwrap();
    std::fs::create_dir_all(dir.join(PROJECT_DIR)).unwrap();
    std::fs::write(dir.join(PROJECT_DIR).join(SETTINGS_FILE), settings).unwrap();
    std::fs::write(dir.join("src/a.rs"), "one\n").unwrap();
    dir
}

fn open(d: &mut Drive, dir: &Path) -> Kawoosh {
    let mut app = Kawoosh::from_file(&dir.join("src/a.rs"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(dir);
    d.frame(&mut app);
    app
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

/// Frames until the compile is done; its output. By the clock, and
/// long: a loaded machine takes seconds to start a process.
fn finished(d: &mut Drive, app: &mut Kawoosh) -> String {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < until {
        d.frame(app);
        if let Some(b) = app.compile.buffer().filter(|_| !app.compile.running()) {
            return app.ed.buffers[b].text();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the compile did not finish");
}

#[cfg(unix)]
#[test]
fn named_commands_the_default_and_the_recent_lines() {
    let dir = project(
        "named",
        r#"return {
  compile = {
    default = "file",
    commands = {
      file = "echo %",
      where = { cmd = "pwd", cwd = "sub/deeper", doc = "where it runs" },
      ask = { cmd = "echo asked", args = true },
    },
  },
}"#,
    );
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    assert_eq!(d.warnings(), Vec::<String>::new());

    // Bare: the default, a name, `%` the file from where it runs.
    ex(&mut d, &mut app, "compile?");
    assert_eq!(app.ed.message, "compile.default = file: echo 'src/a.rs'");
    ex(&mut d, &mut app, "compile");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ echo 'src/a.rs'\nsrc/a.rs"), "{out}");

    // A name, the line's words after its command.
    ex(&mut d, &mut app, "compile file and more");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("src/a.rs and more"), "{out}");

    // A relative `cwd`: the project's whose settings file said it.
    ex(&mut d, &mut app, "compile where");
    let out = finished(&mut d, &mut app);
    let deeper = dir.join("sub/deeper");
    assert_eq!(app.compile.cwd().as_deref(), Some(deeper.as_path()));
    assert!(out.contains("sub/deeper"), "{out}");

    // A concealed command name stays concealed while finishing its arguments.
    d.press(&mut app, ":compile ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "ask", true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.prompt_text().as_deref(), Some("compile ask "));
    assert!(app.ed.prompt_concealed());
    assert!(app.cmdline_ghost().is_none());
    d.press(&mut app, "<Esc>");

    // `args = true`, called bare: the prompt, to finish.
    ex(&mut d, &mut app, "compile ask");
    assert!(!app.compile.running());
    d.keys(&mut app, "yes");
    d.key(&mut app, "enter", KeyMods::default());
    let out = finished(&mut d, &mut app);
    assert!(out.contains("asked yes"), "{out}");

    // The picker: the default, the names, the lines run (newest first),
    // then the files'.
    ex(&mut d, &mut app, "compile pick");
    let rows: Vec<(Option<&str>, &str, &str)> = app
        .compile
        .offer
        .iter()
        .map(|o| (o.name.as_deref(), o.cmd.as_str(), o.from.as_str()))
        .collect();
    assert_eq!(rows[0], (Some("file"), "echo %", "compile.default"));
    assert_eq!(rows[1], (Some("ask"), "echo asked", "compile.commands"));
    assert_eq!(rows[2], (Some("where"), "pwd", "compile.commands"));
    assert_eq!(rows[3], (None, "echo asked yes", "last run here"));
    // `pwd` ran too, but it is `where`'s row already: once.
    assert_eq!(rows[4], (None, "echo 'src/a.rs' and more", "recent"));
    assert_eq!(rows[5], (None, "echo 'src/a.rs'", "recent"));
    assert!(rows.iter().any(|r| r.1 == "cargo check"), "{rows:?}");
    assert!(app.compile.offer[1].needs);
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);

    // `<C-e>` on a named row: `compile NAME `, the arguments to come.
    ex(&mut d, &mut app, "compile edit 3");
    d.keys(&mut app, "x");
    let v = app.ed.prompt_view().expect("the prompt");
    assert_eq!(app.ed.field_text(v).as_deref(), Some("compile where x"));
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());

    // `<Tab>`: the names, then paths from where the command runs.
    d.keys(&mut app, ":compile wh");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("ere"));
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, ":compile file sr");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("c/"));
    d.key(&mut app, "escape", KeyMods::default());

    // `compile.deduce` off: the files are not read.
    ex(&mut d, &mut app, "set compile.deduce=false");
    ex(&mut d, &mut app, "compile pick");
    assert!(
        !app.compile.offer.iter().any(|o| o.cmd == "cargo check"),
        "no deduced rows"
    );
    d.press(&mut app, "<C-c>");
    std::fs::remove_dir_all(&dir).ok();
}

/// A trusted `init.lua` says where with `kawoosh.project.root` and a
/// `kawoosh.fs.join` of any number of parts; `kawoosh.project` is gone
/// once it has run.
#[cfg(unix)]
#[test]
fn a_trusted_init_lua_joins_its_project_root() {
    let dir = project("init", "return {}");
    std::fs::write(
        dir.join(PROJECT_DIR).join(kawoosh::trust::INIT_FILE),
        r#"local root = kawoosh.project.root
kawoosh.opt("compile.commands.there", { cmd = "pwd", cwd = kawoosh.fs.join(root, "sub", "deeper") })
"#,
    )
    .unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "trust");
    ex(&mut d, &mut app, "compile there");
    finished(&mut d, &mut app);
    let deeper = dir.join("sub").join("deeper");
    assert_eq!(app.compile.cwd().as_deref(), Some(deeper.as_path()));
    app.run_lua_source("t", "kawoosh.echo(tostring(kawoosh.project))");
    assert_eq!(app.ed.message, "nil");
    std::fs::remove_dir_all(&dir).ok();
}

/// `r` in `*compile*` runs what it shows again, where it ran (emacs's
/// `g` in `*compilation*`).
#[cfg(unix)]
#[test]
fn r_in_the_compile_buffer_runs_it_again() {
    let dir = project("again", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        "compile echo x >> runs; echo RUN $(wc -l < runs)",
    );
    let out = finished(&mut d, &mut app);
    assert!(out.contains("RUN 1"), "{out}");
    let buffer = app.compile.buffer().unwrap();
    let pane = app
        .layout
        .all_panes()
        .into_iter()
        .find(|p| {
            matches!(app.layout.content(*p), Some(kawoosh::layout::Content::Editor(v))
                if app.ed.views[v].buffer == buffer)
        })
        .expect("*compile* in a pane");
    app.layout.focus(pane);
    d.frame(&mut app);
    d.keys(&mut app, "r");
    assert!(
        app.compile.running() || app.compile.started > 1,
        "started again"
    );
    let out = finished(&mut d, &mut app);
    assert!(out.contains("RUN 2") && !out.contains("RUN 1"), "{out}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A buffer is named for the command it shows the run of; its maps are
/// `*compile*`'s whatever it is called.
#[cfg(unix)]
#[test]
fn the_compile_buffer_is_named_for_its_command() {
    // A tag of its own: `named` is another test's project, and the two
    // run at once in one process (`cargo test`, a copy run by hand).
    let dir = project("buffer-name", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile echo  one");
    finished(&mut d, &mut app);
    let buffer = app.compile.buffer().unwrap();
    assert_eq!(app.ed.buffers[buffer].name, "*compile: echo one*");
    assert!(keys_in_compile(&app));
    assert!(app.ed.holds(app.focused_view(), "buffer:*compile*"));
    assert!(!app.ed.holds(app.focused_view(), "buffer:*comp*"));

    let long = format!("echo {}", "x".repeat(100));
    assert_eq!(
        kawoosh::compile::buffer_name(&long, None).chars().count(),
        "*compile: *".len() + 60
    );
    assert_eq!(
        kawoosh::compile::buffer_name("yarn build", Some("apps/web")),
        "*compile: yarn build in apps/web*"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The buffers of the compile's runs, by name.
fn compile_buffers(app: &Kawoosh) -> Vec<String> {
    let mut names: Vec<String> = app
        .ed
        .buffers
        .values()
        .filter(|b| b.name.starts_with("*compile"))
        .map(|b| b.name.clone())
        .collect();
    names.sort();
    names
}

/// A run is its command and its directory (compile.md Decision 10):
/// another command has a buffer of its own, the one before keeping its
/// output; the same command somewhere else is another too; the same
/// one in the same place runs into its buffer again. One pane shows
/// them, a run that has ended giving its place.
#[cfg(unix)]
#[test]
fn a_run_is_its_command_and_its_directory() {
    let dir = project(
        "runs",
        r#"return { compile = { commands = {
  deep = { cmd = "echo one", cwd = "sub/deeper" },
} } }"#,
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile echo one");
    finished(&mut d, &mut app);
    let one = app.compile.buffer().unwrap();
    let pane = compile_pane(&app).expect("on show");

    // Another command: its own buffer, in the pane the first was in.
    ex(&mut d, &mut app, "compile echo two");
    let out = finished(&mut d, &mut app);
    let two = app.compile.buffer().unwrap();
    assert_ne!(one, two);
    assert!(out.contains("$ echo two\ntwo"), "{out}");
    assert!(
        app.ed.buffers[one].text().contains("$ echo one\none"),
        "the first's output kept"
    );
    assert_eq!(compile_pane(&app), Some(pane), "one pane of output");
    assert_eq!(
        compile_buffers(&app),
        ["*compile: echo one*", "*compile: echo two*"]
    );

    // The same command, another directory: another run, named for it.
    ex(&mut d, &mut app, "compile deep");
    finished(&mut d, &mut app);
    let deep = app.compile.buffer().unwrap();
    assert!(deep != one && deep != two);
    assert_eq!(
        app.ed.buffers[deep].name,
        "*compile: echo one in sub/deeper*"
    );

    // The same command in the same place: its buffer again.
    ex(&mut d, &mut app, "compile echo one");
    finished(&mut d, &mut app);
    assert_eq!(app.compile.buffer(), Some(one));
    assert_eq!(app.compile.runs.len(), 3);
    assert_eq!(compile_buffers(&app).len(), 3);

    // `r` is the run's the pane shows, not the last started.
    app.show_buffer(app.focused_view().unwrap(), two);
    d.frame(&mut app);
    let before = app.compile.started;
    d.keys(&mut app, "r");
    assert!(app.compile.started > before, "ran again");
    finished(&mut d, &mut app);
    assert_eq!(app.compile.buffer(), Some(two));
    assert_eq!(app.compile.runs.len(), 3);

    // A buffer closed is a run forgotten.
    ex(&mut d, &mut app, "bd");
    assert_eq!(app.compile.runs.len(), 2);
    assert!(app.compile.of(two).is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// Two commands run at once: the one still going keeps its pane and
/// its process, the next has a column of its own, and each stops by
/// its own `<C-c>`.
#[cfg(unix)]
#[test]
fn two_commands_run_side_by_side() {
    let dir = project("side", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile echo slow; sleep 30");
    let slow = app.compile.buffer().unwrap();
    let slow_pane = compile_pane(&app).expect("on show");
    ex(&mut d, &mut app, "compile echo quick; sleep 30");
    let quick = app.compile.buffer().unwrap();
    assert_ne!(slow, quick);
    let quick_pane = compile_pane(&app).expect("on show");
    assert_ne!(slow_pane, quick_pane, "a column of its own");
    assert!(app.compile.runs.iter().all(|r| r.running()), "both run");
    for _ in 0..300 {
        d.frame(&mut app);
        let said = |b, w| app.ed.buffers[b].text().contains(w);
        if said(slow, "\nslow") && said(quick, "\nquick") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.ed.buffers[slow].text().contains("\nslow"));
    assert!(!app.ed.buffers[slow].text().contains("quick"));

    // `<C-c>` where the keys are stops that one, and only it.
    d.press(&mut app, "<C-c>");
    for _ in 0..500 {
        d.frame(&mut app);
        if !app.compile.of(quick).unwrap().running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.compile.of(quick).unwrap().running(), "stopped");
    assert!(app.compile.of(slow).unwrap().running(), "left alone");
    app.layout.focus(slow_pane);
    d.frame(&mut app);
    d.press(&mut app, "<C-c>");
    for _ in 0..500 {
        d.frame(&mut app);
        if !app.compile.running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.compile.running());
    std::fs::remove_dir_all(&dir).ok();
}

/// The app going — `:q`, its window's button, ⌘Q, all `teardown` —
/// stops every command still running, and what each started: each
/// leads a session of its own, which the window going takes nothing of.
#[cfg(unix)]
#[test]
fn every_compile_stops_as_the_app_quits() {
    use kui_native::App;
    let dir = project("quit", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let pids: Vec<PathBuf> = ["one", "two"].iter().map(|n| dir.join(n)).collect();
    for p in &pids {
        let line = format!("compile sleep 300 & echo $! > '{}'; wait", p.display());
        ex(&mut d, &mut app, &line);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let read = |p: &PathBuf| {
        std::fs::read_to_string(p)
            .ok()
            .filter(|s| s.ends_with('\n'))
            .map(|s| s.trim().to_string())
    };
    while pids.iter().any(|p| read(p).is_none()) && std::time::Instant::now() < until {
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let sleeps: Vec<i32> = pids
        .iter()
        .map(|p| read(p).expect("a pid").parse().unwrap())
        .collect();
    assert_eq!(app.compile.runs.iter().filter(|r| r.running()).count(), 2);
    // SAFETY: a signal 0 asks whether the process is there; nothing sent.
    let alive = |&pid: &i32| unsafe { libc::kill(pid, 0) } == 0;
    assert!(sleeps.iter().all(alive), "both sleep");

    app.teardown();
    assert!(!app.compile.running());
    // Reaped by init once their shells are gone: a moment, not at once.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while sleeps.iter().any(alive) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for p in &sleeps {
        assert!(!alive(p), "{p} outlived the app");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// The pane showing `*compile*`, wherever it is.
fn compile_pane(app: &Kawoosh) -> Option<kawoosh::layout::PaneId> {
    let buffer = app.compile.buffer()?;
    app.layout.all_panes().into_iter().find(|p| {
        matches!(app.layout.content(*p), Some(kawoosh::layout::Content::Editor(v))
            if app.ed.views[v].buffer == buffer)
    })
}

/// Whether the keys are in `*compile*`.
fn keys_in_compile(app: &Kawoosh) -> bool {
    app.focused_view()
        .is_some_and(|v| Some(app.ed.views[v].buffer) == app.compile.buffer())
}

/// A way to start a compile, by name.
type Door = (&'static str, fn(&mut Drive, &mut Kawoosh));

/// A compile gives the keys to its pane, made or on show already, by
/// every door — `:compile`, its `:c`, `<leader>cc`, the picker's `<CR>`,
/// `kawoosh.compile` — and `q` there gives them back to the file.
#[cfg(unix)]
#[test]
fn every_compile_gives_the_keys_to_its_pane_and_q_gives_them_back() {
    let dir = project(
        "focus",
        r#"return {
  compile = {
    default = "hi",
    deduce = false,
    commands = { hi = "echo hi" },
  },
}"#,
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let editor = app.layout.focused();

    ex(&mut d, &mut app, "compile echo one");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ echo one\none"), "{out}");
    assert!(keys_in_compile(&app), "the pane made has the keys");
    let pane = compile_pane(&app).expect("*compile* on show");
    let panes = app.layout.all_panes().len();

    // On show already: run in it, the keys going to it, no pane more.
    let doors: [Door; 4] = [
        ("c", |d, app| ex(d, app, "c echo two")),
        ("<leader>cc", |d, app| d.press(app, "<leader>cc")),
        ("<leader>cC", |d, app| {
            d.press(app, "<leader>cC");
            d.frame(app);
            d.key(app, "enter", KeyMods::default());
            d.frame(app);
        }),
        ("kawoosh.compile", |d, app| {
            app.run_lua_source("t", r#"kawoosh.compile("echo lua")"#);
            d.frame(app);
        }),
    ];
    for (door, run) in doors {
        app.layout.focus(editor);
        d.frame(&mut app);
        let before = app.compile.started;
        run(&mut d, &mut app);
        finished(&mut d, &mut app);
        assert!(app.compile.started > before, "{door}: it ran");
        assert_eq!(app.layout.focused(), pane, "{door}: the keys in *compile*");
        assert_eq!(app.layout.all_panes().len(), panes, "{door}: no pane more");
    }
    let out = app.ed.buffers[app.compile.buffer().unwrap()].text();
    assert!(out.contains("$ echo lua"), "{out}");
    // `:c ` completes as `:compile ` does: the names first.
    d.keys(&mut app, ":c h");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("i"));
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    assert!(app.ed.prompt_view().is_none());

    // `q`: closed, the keys back in the file they came from.
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert!(compile_pane(&app).is_none(), "closed");
    assert_eq!(app.layout.focused(), editor, "back in the file");
    std::fs::remove_dir_all(&dir).ok();
}

/// A `%` in a line asked from `*compile*` — where the keys are after a
/// compile — is the file its run was asked from, not "no file".
#[cfg(unix)]
#[test]
fn a_percent_asked_from_the_compile_pane_is_the_file_it_ran_from() {
    let dir = project(
        "percent",
        r#"return { compile = { default = "file", commands = { file = "echo %" } } }"#,
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    d.press(&mut app, "<leader>cc");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ echo 'src/a.rs'"), "{out}");
    assert!(keys_in_compile(&app));
    let before = app.compile.started;
    d.press(&mut app, "<leader>cc");
    assert!(!app.ed.message.contains("no file"), "{}", app.ed.message);
    let out = finished(&mut d, &mut app);
    assert!(app.compile.started > before, "ran again");
    assert!(out.contains("$ echo 'src/a.rs'\nsrc/a.rs"), "{out}");
    std::fs::remove_dir_all(&dir).ok();
}

/// The caret in `*compile*` follows the output while it is at the end;
/// moved up to read a line, it stays there as more comes.
#[cfg(unix)]
#[test]
fn a_caret_moved_up_in_the_compile_pane_stays_as_output_comes() {
    let dir = project("follow", "return {}");
    let go = dir.join("go");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        &format!(
            "compile echo one; echo two; while [ ! -f '{}' ]; do sleep 0.02; done; echo three",
            go.display()
        ),
    );
    let b = app.compile.buffer().expect("the compile started");
    for _ in 0..300 {
        d.frame(&mut app);
        if app.ed.buffers[b].text().contains("two\n") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].buffer, b, "the keys in *compile*");
    assert_eq!(
        app.ed.views[v].sels.primary().head,
        app.ed.buffers[b].len(),
        "at the end, following"
    );
    d.keys(&mut app, "gg");
    assert_eq!(app.ed.views[v].sels.primary().head, 0);
    std::fs::write(&go, "").unwrap();
    let out = finished(&mut d, &mut app);
    assert!(out.contains("three"), "{out}");
    assert_eq!(
        app.ed.views[v].sels.primary().head,
        0,
        "stays where it was put"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// compile.md Decision 12: the buffer opens on where and when, the
/// program's colours are paints over text with no escapes in it, a
/// plain line's place and `error` are painted for it as a compiler
/// would (Decision 15), and the last line says how long it took.
#[cfg(unix)]
#[test]
fn the_head_the_colours_and_how_long_it_took() {
    let dir = project("colours", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        r"compile printf '\033[1;31merror\033[0m: red\nsrc/a.rs:1: error: plain\n'; echo $FORCE_COLOR$CARGO_TERM_COLOR",
    );
    let out = finished(&mut d, &mut app);
    let lines: Vec<&str> = out.lines().collect();
    let (place, when) = lines[0].split_once(" · ").expect(lines[0]);
    assert!(
        place.ends_with(dir.file_name().unwrap().to_str().unwrap()),
        "{out}"
    );
    let shape: String = when
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    assert_eq!(shape, "0000-00-00 00:00:00", "{out}");
    assert!(lines[1].starts_with("$ printf "), "{out}");
    assert_eq!(
        lines[2..5],
        ["error: red", "src/a.rs:1: error: plain", "1always"],
        "{out}"
    );
    let last = lines.last().unwrap();
    assert!(
        last.starts_with("[finished in 0.") && last.ends_with("s]"),
        "{out}"
    );

    let buffer = app.compile.buffer().unwrap();
    let painted = &app.scripting.paints[&buffer]["compile"];
    assert_eq!(painted.version, app.ed.buffers[buffer].version());
    let said: Vec<(&str, &str)> = painted
        .spans
        .iter()
        .map(|(r, c)| (&out[r.clone()], c.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            (lines[0], "dim"),
            ("error", "ansi:1"),
            ("src/a.rs:1", "bold"),
            ("error", "bold error"),
            ("plain", "bold"),
            (&last[..], "added"),
        ]
    );
    // The head is not a location; the output's is the first.
    d.keys(&mut app, "]q");
    let v = app.focused_view().unwrap();
    assert!(
        app.ed
            .buffer_of(v)
            .path
            .as_ref()
            .unwrap()
            .ends_with("src/a.rs")
    );

    // Run again: the paints are the new text's alone.
    ex(&mut d, &mut app, "compile again");
    finished(&mut d, &mut app);
    assert_eq!(app.scripting.paints[&buffer]["compile"].spans.len(), 6);

    // `compile.color` off: the programs are not asked.
    ex(&mut d, &mut app, "set compile.color false");
    ex(
        &mut d,
        &mut app,
        "compile echo c=$FORCE_COLOR$CLICOLOR_FORCE",
    );
    let out = finished(&mut d, &mut app);
    assert!(out.contains("\nc=\n"), "{out}");
}

/// How a run ended is a toast (or a corner line) only when its pane
/// does not have the keys: watched, its last line says the same, and
/// the note goes to the log alone (compile.md Decision 13).
#[cfg(unix)]
#[test]
fn how_a_run_ended_is_no_toast_while_its_pane_has_the_keys() {
    let dir = project("quiet", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let editor = app.layout.focused();
    let compile_notes = |app: &Kawoosh| -> Vec<String> {
        app.notes
            .shown
            .iter()
            .filter(|s| s.source.as_deref() == Some("compile"))
            .map(|s| s.text.clone())
            .collect()
    };

    // Watched: the keys in `*compile*` as it ends.
    ex(&mut d, &mut app, "compile false");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("[exited with 1"), "{out}");
    assert!(keys_in_compile(&app));
    assert_eq!(compile_notes(&app), Vec::<String>::new(), "no toast");
    assert!(
        app.notes
            .log
            .iter()
            .any(|e| e.text.starts_with("exited with 1")),
        "the log has it"
    );

    // Away: a toast says so. The run waits for a file made once the
    // keys are away, so it cannot end before they leave, however
    // loaded the machine (a `sleep` could).
    let go = dir.join("go");
    ex(
        &mut d,
        &mut app,
        &format!(
            "compile until [ -e '{}' ]; do sleep 0.01; done; false",
            go.display()
        ),
    );
    app.layout.focus(editor);
    d.frame(&mut app);
    assert!(!keys_in_compile(&app));
    std::fs::write(&go, "").unwrap();
    let out = finished(&mut d, &mut app);
    assert!(out.contains("[exited with 1"), "{out}");
    let notes = compile_notes(&app);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].starts_with("exited with 1"), "{notes:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A location whose file is on show already opens in that pane: the
/// pane the compile was asked from keeps what it shows (compile.md
/// Decision 13).
#[cfg(unix)]
#[test]
fn a_location_opens_in_the_pane_showing_its_file() {
    let dir = project("shown", "return {}");
    std::fs::write(dir.join("src/b.rs"), "two\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let a = app.layout.focused();
    let a_buf = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(&mut d, &mut app, "vs");
    ex(&mut d, &mut app, "e src/b.rs");
    let b = app.layout.focused();
    assert_ne!(a, b);
    let b_buf = app.ed.views[app.focused_view().unwrap()].buffer;
    assert_ne!(a_buf, b_buf);

    // Asked from b.rs: the compile pane opens beside it.
    ex(&mut d, &mut app, "compile echo src/a.rs:1:1: error: x");
    finished(&mut d, &mut app);
    assert!(keys_in_compile(&app));
    let panes = app.layout.visible_panes().len();
    assert_eq!(panes, 3);

    d.press(&mut app, "]q");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), a, "the pane showing a.rs");
    let shows = |app: &Kawoosh, p| match app.layout.content(p) {
        Some(kawoosh::layout::Content::Editor(v)) => Some(app.ed.views[v].buffer),
        _ => None,
    };
    assert_eq!(shows(&app, a), Some(a_buf));
    assert_eq!(shows(&app, b), Some(b_buf), "b.rs stays on show");
    assert_eq!(app.layout.visible_panes().len(), panes, "no pane more");
    std::fs::remove_dir_all(&dir).ok();
}

/// A path a run printed is looked for where its step ran first, the
/// workspace after: `<CR>` and a ⌘-click (`open link`) alike — the
/// run's `src/a.rs` before the workspace's, and `top.txt`, there only,
/// from the workspace — each opened beside the output, not over it.
#[cfg(unix)]
#[test]
fn a_location_is_found_where_its_run_ran_first() {
    let dir = project(
        "run-cwd",
        r#"return { compile = { commands = {
  deep = { cmd = "printf 'src/a.rs:1:1 here\\ntop.txt:1 there\\n'", cwd = "sub/deeper" },
} } }"#,
    );
    std::fs::create_dir_all(dir.join("sub/deeper/src")).unwrap();
    std::fs::write(dir.join("sub/deeper/src/a.rs"), "deep\n").unwrap();
    std::fs::write(dir.join("top.txt"), "top\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile deep");
    let out = finished(&mut d, &mut app);
    let b = app.compile.buffer().unwrap();
    let pane = compile_pane(&app).expect("on show");
    let opened = |app: &Kawoosh| {
        let v = app.focused_view().unwrap();
        app.ed.buffers[app.ed.views[v].buffer]
            .path
            .clone()
            .unwrap_or_default()
    };
    let to_line = |app: &mut Kawoosh, starts: &str| {
        app.layout.focus(pane);
        let ln = out
            .lines()
            .position(|l| l.starts_with(starts))
            .unwrap_or_else(|| panic!("no {starts} in {out}"));
        let at = app.ed.buffers[b].line_range(ln).start;
        let v = app.focused_view().unwrap();
        app.ed.views[v].sels =
            kawoosh_editor::Selections::single(kawoosh_editor::Selection::point(at));
    };
    for open_it in ["enter", "open link"] {
        let go = |d: &mut Drive, app: &mut Kawoosh| match open_it {
            "enter" => drop(d.key(app, "enter", KeyMods::default())),
            line => ex(d, app, line),
        };
        to_line(&mut app, "src/a.rs");
        go(&mut d, &mut app);
        d.frame(&mut app);
        assert!(
            opened(&app).ends_with("sub/deeper/src/a.rs"),
            "{open_it}: {:?} {}",
            opened(&app),
            app.ed.message
        );
        to_line(&mut app, "top.txt");
        go(&mut d, &mut app);
        d.frame(&mut app);
        assert_eq!(
            opened(&app).file_name().and_then(|n| n.to_str()),
            Some("top.txt"),
            "{open_it}: {}",
            app.ed.message
        );
        assert_eq!(
            compile_pane(&app),
            Some(pane),
            "{open_it}: the output on show"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// compile.md Decision 16: `<Tab>` after a nushell command the project
/// offers completes its positional parameters — a completer's list read
/// from the file, an inline list, a completer run in nu — a flag's value
/// passed over; and `toolkit.nu` is read as a module.
#[cfg(unix)]
#[test]
fn a_nushell_parameter_completes_from_its_completer() {
    let dir = project("nu-tab", "return {}");
    std::fs::write(
        dir.join("build.nu"),
        r#"
def targets [] { ["debug", "release"] }
def files [] { ["alpha.txt", "beta.txt"] | each {|f| $f } }
def "main build" [target: string@targets, --jobs (-j): int, file?: string@files] { }
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("toolkit.nu"),
        "export def deploy [where: string@[staging prod]] { }\nexport def fmt [] { }\n",
    )
    .unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    d.keys(&mut app, ":compile nu build.nu build r");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("elease"));
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(
        &mut app,
        ":compile nu -c 'use toolkit.nu; toolkit deploy st",
    );
    assert_eq!(app.cmdline_ghost().as_deref(), Some("aging"));
    d.key(&mut app, "escape", KeyMods::default());
    let nu = kawoosh_systems::spawn::output(std::process::Command::new("nu").arg("--version"));
    if nu.is_ok_and(|o| o.status.success()) {
        // The second positional, past `--jobs 4`: its completer is code,
        // so nu answers it once the file is trusted — on a job, the line
        // completed again as it lands.
        ex(
            &mut d,
            &mut app,
            &format!("trust allow {}", dir.join("build.nu").display()),
        );
        d.keys(&mut app, ":compile nu build.nu build --jobs 4 release al");
        app.wait_for_jobs();
        d.frame(&mut app);
        assert_eq!(app.cmdline_ghost().as_deref(), Some("pha.txt"));
        d.key(&mut app, "escape", KeyMods::default());
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// compile.md Decision 17: a plugin's kind of build (`kawoosh.compile_kind`)
/// is found and ranked as the builtin ones are — its markers at their
/// nearest, its commands a list or a function of the file's text, its
/// programs run where its file is — a builtin's name puts it in that
/// kind's place, and `false` turns a kind off.
#[cfg(unix)]
#[test]
fn a_plugin_s_kind_of_build_is_read_as_the_builtin_ones() {
    let dir = project("kinds", "return {}");
    std::fs::write(dir.join("sub/mix.exs"), "# deps: phoenix\n").unwrap();
    std::fs::write(dir.join("sub/deeper/b.ex"), "x\n").unwrap();
    std::fs::write(dir.join("Makefile"), "all:\n\techo\n").unwrap();
    let sub = dir.join("sub");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("sub/deeper/b.ex"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&sub);
    app.layout.tab_mut().cwd = Some(dir.clone());
    d.frame(&mut app);
    app.run_lua_source(
        "t",
        r#"
kawoosh.compile_kind("mix", {
  markers = { "mix.exs" },
  runner = true,
  programs = { "mix" },
  commands = function(ctx)
    local rows = { "mix compile", { cmd = "mix test", why = "the tests" } }
    if ctx.text:find("phoenix") then rows[#rows + 1] = "mix phx.server" end
    return rows
  end,
})
"#,
    );
    d.frame(&mut app);
    let cmds = |app: &Kawoosh| -> Vec<(String, PathBuf)> {
        app.deduce_compile()
            .commands
            .into_iter()
            .map(|c| (c.cmd, c.cwd))
            .collect()
    };
    assert_eq!(
        cmds(&app)[..4],
        [
            ("mix compile".to_string(), sub.clone()),
            ("mix test".to_string(), sub.clone()),
            ("mix phx.server".to_string(), sub.clone()),
            ("make".to_string(), dir.clone()),
        ],
        "the nearer runner first"
    );
    assert_eq!(app.deduce_compile().commands[1].why, "the tests");
    assert_eq!(
        app.compile_dir_of("mix deps.get"),
        dir,
        "a direct compile uses the tab cwd, not the package's"
    );
    let kawoosh::compile::Line::Run(_, cwd) = app.compile_line("mix deps.get").unwrap() else {
        panic!("a direct command line")
    };
    assert_eq!(cwd, dir);
    // A builtin's name: in its place, a list for its commands.
    app.run_lua_source(
        "t",
        r#"kawoosh.compile_kind("make", { markers = { "Makefile" }, commands = { "make -j8" } })"#,
    );
    d.frame(&mut app);
    let all = cmds(&app);
    assert!(all.iter().any(|(c, _)| c == "make -j8"), "{all:?}");
    assert!(!all.iter().any(|(c, _)| c == "make all"), "{all:?}");
    // Off.
    app.run_lua_source("t", r#"kawoosh.compile_kind("make", false)"#);
    d.frame(&mut app);
    assert!(!cmds(&app).iter().any(|(c, _)| c.starts_with("make")));
    std::fs::remove_dir_all(&dir).ok();
}

/// The panes of the tab on show.
fn pane_count(app: &Kawoosh) -> usize {
    let mut ps = Vec::new();
    app.layout.tab().panes(&mut ps);
    ps.len()
}

/// A compile asked from a pane that holds nothing — an empty scratch
/// (`:enew`, the launcher's `s`), the launcher itself — takes that pane
/// rather than a column beside it, and the scratch goes; a scratch with
/// text in it keeps its pane (compile.md Decision 21).
#[cfg(unix)]
#[test]
fn a_compile_from_an_empty_scratch_takes_its_pane() {
    let dir = project("scratch", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "enew");
    let scratch = app.ed.buffer_of(app.focused_view().unwrap()).name.clone();
    assert_eq!(scratch, "*scratch*");
    let (pane, panes) = (app.layout.focused(), pane_count(&app));
    ex(&mut d, &mut app, "compile echo one");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ echo one\none"), "{out}");
    assert_eq!(compile_pane(&app), Some(pane), "in the scratch's pane");
    assert_eq!(pane_count(&app), panes, "no column more");
    assert!(keys_in_compile(&app));
    d.frame(&mut app);
    assert!(
        !app.ed.buffers.values().any(|b| b.name == "*scratch*"),
        "the empty scratch swept"
    );

    // A scratch with something in it is kept, and its pane too.
    ex(&mut d, &mut app, "enew");
    d.keys(&mut app, "ikept");
    d.key(&mut app, "escape", KeyMods::default());
    let (pane, panes) = (app.layout.focused(), pane_count(&app));
    ex(&mut d, &mut app, "compile echo two");
    finished(&mut d, &mut app);
    assert_ne!(compile_pane(&app), Some(pane), "not over the text");
    assert_eq!(pane_count(&app), panes + 1, "a column of its own");

    // The launcher asked from a split is filled as by any opener.
    ex(&mut d, &mut app, "only");
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    let (pane, panes) = (app.layout.focused(), pane_count(&app));
    assert_eq!(app.launcher_pane(), Some(pane), "a launcher");
    ex(&mut d, &mut app, "compile echo three");
    finished(&mut d, &mut app);
    assert_eq!(compile_pane(&app), Some(pane), "in the launcher's pane");
    assert_eq!(pane_count(&app), panes);
    assert!(app.launcher_pane().is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// A chain (compile.md Decision 22): `compile.default` a list of
/// `:compile` lines — `commands:NAME` as the user wrote it, a bare name,
/// a command — run in turn into one buffer, each under its own `$ CMD`
/// and its own last line; `cwd = "root"` the project's root, as a
/// tool's. The picker lists it as one row; `r` runs it again from its
/// first step; the memory keeps it as one line, run again whole.
#[cfg(unix)]
#[test]
fn a_chain_runs_its_steps_in_turn() {
    let dir = project(
        "chain",
        r#"return {
  compile = {
    default = { "commands:build", "commands:run", "echo inline" },
    deduce = false,
    commands = {
      run = { cmd = "cat out.txt", cwd = "root" },
      build = { cmd = "echo built > out.txt; echo building", cwd = "root" },
    },
  },
}"#,
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    assert_eq!(
        d.warnings(),
        Vec::<String>::new(),
        "a list default is declared"
    );

    ex(&mut d, &mut app, "compile?");
    assert!(
        app.ed
            .message
            .ends_with("echo built > out.txt; echo building && cat out.txt && echo inline"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "compile");
    let out = finished(&mut d, &mut app);
    let order = [
        "$ echo built > out.txt; echo building\nbuilding\n\n[finished in",
        "$ cat out.txt\nbuilt\n\n[finished in",
        "$ echo inline\ninline\n\n[finished in",
    ];
    let mut at = 0;
    for part in order {
        let found = out[at..].find(part);
        assert!(found.is_some(), "{part:?} after {at} in {out}");
        at += found.unwrap() + part.len();
    }
    assert_eq!(app.compile.runs.len(), 1, "one run");
    assert_eq!(
        compile_buffers(&app).len(),
        1,
        "one buffer: {:?}",
        compile_buffers(&app)
    );
    assert_eq!(app.compile.cwd().as_deref(), Some(dir.as_path()), "root");
    assert!(!out.contains("not run"), "{out}");

    // `r`: again from the first step, into the same buffer.
    let started = app.compile.started;
    d.keys(&mut app, "r");
    let out = finished(&mut d, &mut app);
    assert_eq!(app.compile.started, started + 3, "three steps again");
    assert_eq!(out.matches("$ cat out.txt").count(), 1, "{out}");
    assert_eq!(app.compile.runs.len(), 1);

    // The picker: one row for the chain, its steps in the preview, the
    // names' rows besides; the memory's line the same chain, once.
    ex(&mut d, &mut app, "compile pick");
    let chain = "echo built > out.txt; echo building && cat out.txt && echo inline";
    let rows: Vec<(&str, &str)> = app
        .compile
        .offer
        .iter()
        .map(|o| (o.cmd.as_str(), o.from.as_str()))
        .collect();
    // Run last, the default's row says so (Decision 19), and is still
    // the default's: taken, its lines resolved again.
    assert_eq!(rows[0], (chain, "last run here"), "{rows:?}");
    assert_eq!(app.compile.offer[0].chain.len(), 3);
    assert_eq!(rows.iter().filter(|r| r.0 == chain).count(), 1, "{rows:?}");
    assert_eq!(app.compile.offer[0].detail.len(), 3);
    assert!(app.compile.offer[0].detail[1].starts_with("2. cat out.txt"));
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);

    // With no default, a bare `:compile` runs the last line again: the
    // whole chain, not its last step.
    ex(&mut d, &mut app, "set compile.default=");
    ex(&mut d, &mut app, "compile?");
    assert_eq!(
        app.ed.message,
        format!("{chain} (again: compile.default is not set)")
    );
    assert_eq!(app.recent_lines()[0].steps.len(), 3);
    std::fs::remove_dir_all(&dir).ok();
}

/// A step that ends badly stops the chain there, as `&&` does: the
/// steps after it are said not run and are not started; `<C-c>` mid-chain
/// is such an end. A named command can be a chain itself, its steps
/// names or lines; one naming itself, however far round, is refused.
#[cfg(unix)]
#[test]
fn a_failing_step_stops_the_chain() {
    let dir = project(
        "chain-fail",
        r#"return {
  compile = {
    deduce = false,
    commands = {
      bad = "echo first; exit 3",
      both = { "bad", "echo never" },
      slow = { "sleep 30", "echo after" },
      a = { "b" },
      b = { cmd = { "echo b", "a" } },
    },
  },
}"#,
    );
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    assert_eq!(d.warnings(), Vec::<String>::new());

    ex(&mut d, &mut app, "compile both");
    let out = finished(&mut d, &mut app);
    assert!(
        out.contains("$ echo first; exit 3\nfirst\n\n[exited with 3"),
        "{out}"
    );
    assert!(out.contains("not run: echo never"), "{out}");
    assert!(
        !out.contains("$ echo never") && !out.contains("\nnever"),
        "{out}"
    );

    // `<C-c>` while the first step runs: killed, the second not run.
    ex(&mut d, &mut app, "compile slow");
    assert!(app.compile.running());
    d.press(&mut app, "<C-c>");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("[killed after"), "{out}");
    assert!(out.contains("not run: echo after"), "{out}");
    assert!(!out.contains("\nafter"), "{out}");

    // A chain in a circle: refused, nothing run.
    let started = app.compile.started;
    ex(&mut d, &mut app, "compile a");
    assert_eq!(app.compile.started, started, "nothing ran");
    assert!(app.ed.message.contains("a → b → a"), "{}", app.ed.message);

    // `commands:NAME` names a command and nothing else.
    ex(&mut d, &mut app, "compile commands:nope");
    assert_eq!(app.ed.message, "no compile.commands.nope");
    // A chain takes no arguments.
    ex(&mut d, &mut app, "compile both extra");
    assert!(
        app.ed.message.contains("takes no arguments"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The candidates up at the `:` prompt.
fn candidates(app: &Kawoosh) -> Vec<String> {
    app.cmd_completion
        .as_ref()
        .map(|c| c.candidates.clone())
        .unwrap_or_default()
}

fn leave(d: &mut Drive, app: &mut Kawoosh) {
    d.key(app, "escape", KeyMods::default());
    d.key(app, "escape", KeyMods::default());
    assert!(app.ed.prompt_view().is_none());
}

/// compile.md Decision 23: `:compile`'s first word completes to the
/// names, the picker's lines in its order and `commands:NAME`; a line
/// the picker has that goes on from what is typed completes whole;
/// paths, and `%`'s spellings with what they name, complete as `:e`'s.
/// No completer runs: this app loaded no config.
#[cfg(unix)]
#[test]
fn the_compile_line_completes_names_the_picker_s_lines_and_paths() {
    let dir = project(
        "cmdline",
        r#"return {
  compile = {
    default = "make all",
    commands = { build = "echo build", e2e = { cmd = "echo e2e", args = true } },
  },
}"#,
    );
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile echo ran here");
    finished(&mut d, &mut app);

    // The first word: the names, sorted; then the picker's lines in
    // the picker's order — the line run here, the default, the files'.
    d.keys(&mut app, ":compile ");
    let c = candidates(&app);
    assert_eq!(
        c[..5],
        ["build", "e2e", "echo ran here", "make all", "cargo check"],
        "{c:?}"
    );
    assert_eq!(app.cmdline_ghost().as_deref(), Some("build"));
    leave(&mut d, &mut app);
    ex(&mut d, &mut app, "compile pick");
    let shown: Vec<String> = app
        .compile
        .shown()
        .into_iter()
        .map(|i| &app.compile.offer[i])
        .filter(|o| o.name.is_none())
        .map(|o| o.cmd.clone())
        .collect();
    assert_eq!(c[2..], shown[..], "the picker's lines, in its order");
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);

    // Narrowed: the start first, then a line that has the word.
    d.keys(&mut app, ":compile ca");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("rgo check"));
    assert!(candidates(&app).iter().all(|c| c.starts_with("cargo ")));
    leave(&mut d, &mut app);
    d.keys(&mut app, ":compile clippy");
    assert_eq!(candidates(&app), ["cargo clippy"]);
    tab(&mut d, &mut app);
    assert_eq!(prompt(&app), "compile cargo clippy");
    leave(&mut d, &mut app);

    // `commands:NAME`, the strict spelling, once a letter is typed.
    d.keys(&mut app, ":compile comm");
    assert_eq!(candidates(&app), ["commands:build", "commands:e2e"]);
    assert_eq!(app.cmdline_ghost().as_deref(), Some("ands:build"));
    leave(&mut d, &mut app);

    // A line of the picker's going on from what is typed: whole.
    d.keys(&mut app, ":compile cargo b");
    let c = candidates(&app);
    assert_eq!(c[..2], ["cargo build", "cargo build --release"], "{c:?}");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("uild"));
    tab(&mut d, &mut app);
    assert_eq!(prompt(&app), "compile cargo build");
    leave(&mut d, &mut app);

    // Paths: a first word that reads as one, and the words after.
    d.keys(&mut app, ":compile ./s");
    assert_eq!(candidates(&app), ["./src/", "./sub/"]);
    leave(&mut d, &mut app);
    d.keys(&mut app, ":compile echo s");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("rc/"));
    leave(&mut d, &mut app);

    // `%`: its spellings, each with what it names, drawn beside the
    // candidates; `%:h/` lists the file's directory.
    d.keys(&mut app, ":compile echo %");
    assert_eq!(candidates(&app), ["%", "%:h", "%:t"]);
    let file = kawoosh_systems::fs::abbreviate_home(&dir.join("src/a.rs"));
    let said = app
        .cmd_completion
        .as_ref()
        .unwrap()
        .detail()
        .map(str::to_string);
    assert_eq!(said.as_deref(), Some(file.as_str()));
    // Cut to its room at the strip's end, an ellipsis for the rest.
    let drawn = texts(&d)
        .into_iter()
        .any(|t| t == file || t.strip_suffix('…').is_some_and(|t| file.starts_with(t)));
    assert!(drawn, "the detail is drawn");
    d.press(&mut app, "<C-n>");
    assert_eq!(app.cmdline_ghost().as_deref(), Some(":h"));
    leave(&mut d, &mut app);
    d.keys(&mut app, ":compile echo %:h/");
    assert_eq!(candidates(&app), ["%:h/a.rs"]);
    leave(&mut d, &mut app);
    // `:e`'s `%` is the focused pane's file: the source's, not the
    // compile pane's that has the keys since the run.
    ex(&mut d, &mut app, "e src/a.rs");
    d.keys(&mut app, ":e %:h/");
    assert_eq!(
        app.cmdline_ghost().as_deref(),
        Some("a.rs"),
        "a path argument's too"
    );
    leave(&mut d, &mut app);
    std::fs::remove_dir_all(&dir).ok();
}

fn tab(d: &mut Drive, app: &mut Kawoosh) {
    d.key(app, "tab", KeyMods::default());
}

fn prompt(app: &Kawoosh) -> String {
    app.ed.prompt_text().unwrap_or_default()
}

fn texts(d: &Drive) -> Vec<String> {
    d.core
        .nodes()
        .iter()
        .filter_map(|n| n.text.clone())
        .collect()
}

/// `:compile here` (compile.md Decision 25): the line where the pane in
/// front is — over where its kind says, a name's `cwd` too, `%` written
/// from there; bare, the prompt open on `:compile here ` to say which;
/// in a *compile* buffer, where its run ran; `<leader>c.` its key.
#[cfg(unix)]
#[test]
fn compile_here_runs_where_the_pane_in_front_is() {
    let dir = project(
        "here",
        r#"return { compile = { default = "pwd", commands = {
  deep = { cmd = "pwd", cwd = "sub/deeper" },
} } }"#,
    );
    let src = dir.join("src").canonicalize().unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let back = |d: &mut Drive, app: &mut Kawoosh| {
        d.keys(app, "q");
        d.frame(app);
        assert!(!keys_in_compile(app), "the keys back in the file's pane");
    };

    // Bare `:compile` runs the default at the workspace; `:compile
    // here` asks which line, and runs it beside the file.
    ex(&mut d, &mut app, "compile");
    let out = finished(&mut d, &mut app);
    assert!(!out.contains(&format!("{}\n", src.display())), "{out}");
    back(&mut d, &mut app);
    let before = app.compile.started;
    ex(&mut d, &mut app, "compile here");
    assert_eq!(app.compile.started, before, "a bare one runs nothing");
    assert_eq!(prompt(&app), "compile here ");
    d.keys(&mut app, "pwd");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    let out = finished(&mut d, &mut app);
    assert!(
        out.contains(&format!("$ pwd\n{}\n", src.display())),
        "{out}"
    );
    assert_eq!(
        app.ed.buffers[app.compile.buffer().unwrap()].name,
        "*compile: pwd in src*"
    );
    back(&mut d, &mut app);

    // `:ch` is the same command, relative to the file's pane.
    ex(&mut d, &mut app, "ch pwd");
    let out = finished(&mut d, &mut app);
    assert!(
        out.contains(&format!("$ pwd\n{}\n", src.display())),
        "{out}"
    );

    // From the *compile* buffer: where its run ran.
    ex(&mut d, &mut app, "compile here echo again; pwd");
    let out = finished(&mut d, &mut app);
    assert!(
        out.contains(&format!("again\n{}\n", src.display())),
        "{out}"
    );
    back(&mut d, &mut app);

    // A name's `cwd` gives way, and `%` is the file from here.
    ex(&mut d, &mut app, "compile here deep");
    let out = finished(&mut d, &mut app);
    assert!(out.contains(&format!("{}\n", src.display())), "{out}");
    back(&mut d, &mut app);
    ex(&mut d, &mut app, "compile here echo %");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ echo 'a.rs'\na.rs"), "{out}");
    back(&mut d, &mut app);

    // The key: the prompt, a path from here.
    let before = app.compile.started;
    d.press(&mut app, "<leader>c.");
    assert_eq!(app.compile.started, before, "<leader>c. asks first");
    assert_eq!(prompt(&app), "compile here ");
    d.keys(&mut app, "cat a.");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("rs"), "a.rs beside");
    tab(&mut d, &mut app);
    assert_eq!(prompt(&app), "compile here cat a.rs");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ cat a.rs\none\n"), "{out}");
    std::fs::remove_dir_all(&dir).ok();
}

/// `%` in a plugin's pane on a file (`:hex`) is that file: `:compile %`
/// runs it, from the project — `:compile here %` beside it, `./` before
/// it so the shell runs the file rather than looking on the PATH — and
/// `:!` has it too.
#[cfg(unix)]
#[test]
fn percent_in_the_hex_pane_is_its_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = project("hex", "return {}");
    let tool = dir.join("sub/tool.sh");
    std::fs::write(&tool, "#!/bin/sh\necho ran \"$0\"\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut d = Drive::new(1200.0, 600.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "hex sub/tool.sh");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    assert!(app.focused_view().is_none(), "the keys in the hex pane");

    ex(&mut d, &mut app, "compile %");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ 'sub/tool.sh'\nran sub/tool.sh\n"), "{out}");
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert!(app.focused_view().is_none(), "back in the hex pane");

    ex(&mut d, &mut app, "compile here %");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ './tool.sh'\nran ./tool.sh\n"), "{out}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn compile_navigation_opens_parenthesized_stack_frames() {
    let dir = project("stack-frames", "return {}");
    std::fs::write(dir.join("src/main.txt"), "source\nright place\n").unwrap();
    std::fs::write(dir.join("trace.log"), "    at charge (src/main.txt:2:3)\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile cat trace.log");
    let output = finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for keys in ["]q", "ggjj<CR>"] {
        app.layout.focus(pane);
        d.press(&mut app, keys);
        let v = app.focused_view().unwrap();
        assert_eq!(
            app.ed.buffer_of(v).path.as_ref(),
            Some(&dir.join("src/main.txt")),
            "{keys}: {output}"
        );
        assert_eq!(app.ed.views[v].sels.primary().head, 9, "{keys}");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn diagnostic_paths_with_spaces_win_over_an_existing_suffix() {
    let dir = project("clang-spaces", "return {}");
    std::fs::write(
        dir.join("src/bad file.c"),
        "int f(void) {\n   return bad;\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("file.c"), "other\nsource\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        r"compile printf 'src/bad file.c:2:11: error: undeclared identifier\nsrc/missing file.c:1:1: error\nwarning at file.c(2, 3): note\n'",
    );
    let output = finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for (keys, file, at) in [
        ("]q", "src/bad file.c", 24),
        ("]q", "file.c", 8),
        ("ggjj<CR>", "src/bad file.c", 24),
    ] {
        app.layout.focus(pane);
        d.press(&mut app, keys);
        let v = app.focused_view().unwrap();
        let path = app.ed.buffer_of(v).path.as_ref().unwrap();
        assert_eq!(path, &dir.join(file), "{keys}: {output}");
        assert_eq!(app.ed.views[v].sels.primary().head, at, "{keys}");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_path_in_diagnostic_prose_does_not_hide_the_numbered_location() {
    let dir = project("diagnostic-prose", "return {}");
    std::fs::write(dir.join("src/helper.c"), "helper\n").unwrap();
    std::fs::write(dir.join("src/main.c"), "first\nsecond\n").unwrap();
    std::fs::write(dir.join("main.c"), "first\nsecond\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        r"compile printf 'src/helper.c failed at src/main.c:2:3\nsrc/helper.c failed at main.c:2:3\n'",
    );
    let output = finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for (keys, file) in [
        ("]q", "src/main.c"),
        ("]q", "main.c"),
        ("ggjj<CR>", "src/main.c"),
        ("ggjj$gx", "src/main.c"),
        ("ggjjj<CR>", "main.c"),
        ("ggjjj$gx", "main.c"),
    ] {
        app.layout.focus(pane);
        d.press(&mut app, keys);
        let v = app.focused_view().unwrap();
        assert_eq!(
            app.ed.buffer_of(v).path.as_ref(),
            Some(&dir.join(file)),
            "{keys}: {output}"
        );
        assert_eq!(app.ed.views[v].sels.primary().head, 8);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn diagnostic_steps_skip_echoed_sources_but_enter_opens_them() {
    let dir = project("cc-output", "return {}");
    std::fs::write(dir.join("ok.c"), "int ok;\n").unwrap();
    std::fs::write(dir.join("fail.c"), "one\ntwo\nreturn the wrong value;\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        r"compile printf 'cc -c ok.c\ncc -c fail.c\nfail.c:3:12: error\ncc -c ok.c\nok.c:1:3: warning\n'",
    );
    let output = finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for (keys, file, at) in [
        ("]q", "fail.c", 19),
        ("]q", "ok.c", 2),
        ("[q", "fail.c", 19),
    ] {
        d.keys(&mut app, keys);
        let v = app.focused_view().unwrap();
        assert_eq!(app.ed.buffer_of(v).name, file, "{output}");
        assert_eq!(app.ed.views[v].sels.primary().head, at, "{keys}");
    }
    app.layout.focus(pane);
    d.press(&mut app, "ggjj<CR>");
    assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).name, "ok.c");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn discovery_refresh_keeps_the_highlighted_command_when_a_better_match_arrives() {
    let dir = project("refresh-ranked", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    app.run_lua_source(
        "t",
        r#"
        kawoosh.opt("mise.enabled", false)
        extra = {"echo test-tidy"}
        kawoosh.compile_kind("late", {context=true, commands=function() return extra end})
        "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile pick");
    d.keys(&mut app, "tidy");
    d.frame(&mut app);
    app.run_lua_source("t", "kawoosh.echo(kawoosh.picker.state().text)");
    assert_eq!(app.ed.message, "echo test-tidy");
    d.press(&mut app, "<C-s>");
    d.frame(&mut app);
    assert!(app.compile.last().is_none());

    app.run_lua_source("t", r#"extra[2] = "echo tidy"; kawoosh.compile_changed()"#);
    d.frame(&mut app);
    app.run_lua_source("t", "kawoosh.echo(kawoosh.picker.state().rows[1])");
    assert_eq!(app.ed.message, "echo tidy");
    app.run_lua_source("t", "kawoosh.echo(kawoosh.picker.state().text)");
    assert_eq!(app.ed.message, "echo test-tidy");
    d.press(&mut app, "<CR>");
    let out = finished(&mut d, &mut app);
    assert!(out.contains("$ echo test-tidy\ntest-tidy"), "{out}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn discovery_refresh_keeps_compile_indices_and_the_original_project() {
    let dir = project("refresh", "return {}");
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    std::fs::create_dir_all(dir.join("sub/.git")).unwrap();
    std::fs::write(dir.join("sub/Cargo.toml"), "").unwrap();
    app.set_cwd(&dir.join("sub"));
    app.run_lua_source(
        "t",
        r#"
        kawoosh.opt("mise.enabled", false)
        extra = {}
        kawoosh.compile_kind("late", {context=true, commands=function(ctx)
            return extra
        end})
    "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile pick");
    let offered = |a: &Kawoosh| {
        a.compile
            .offer
            .iter()
            .map(|o| (o.cmd.clone(), o.cwd.clone()))
            .collect::<Vec<_>>()
    };
    let before = offered(&app);
    let run = before
        .iter()
        .position(|(cmd, _)| cmd == "cargo run")
        .unwrap();
    app.run_lua_source(
        "t",
        r#"extra = {"echo discovered"}; kawoosh.compile_changed()"#,
    );
    d.frame(&mut app);
    let after = offered(&app);
    assert!(after.starts_with(&before), "{before:?} became {after:?}");
    assert!(
        after.contains(&("echo discovered".to_string(), dir.join("src"))),
        "{after:?}"
    );
    let old = after
        .iter()
        .position(|(cmd, _)| cmd == "echo discovered")
        .unwrap();
    d.keys(&mut app, "echo");
    d.frame(&mut app);
    app.run_lua_source("t", "kawoosh.echo(kawoosh.picker.state().text)");
    assert_eq!(app.ed.message, "echo discovered");
    app.run_lua_source(
        "t",
        r#"extra = {"echo replacement"}; kawoosh.compile_changed()"#,
    );
    d.frame(&mut app);
    assert!(!app.compile.shown().contains(&old));
    assert!(app.compile.shown().contains(&run));
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert!(app.compile.last().is_none(), "the replacement must not run");
    d.press(&mut app, "<C-n>");
    d.frame(&mut app);
    app.run_lua_source("t", "kawoosh.echo(kawoosh.picker.state().text)");
    assert_eq!(app.ed.message, "echo replacement");
    app.compile_offered(old + 1, false);
    assert!(
        app.ed.message.starts_with("no compile command"),
        "{}",
        app.ed.message
    );
    app.run_lua_source("t", "kawoosh.picker.close()");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("compile edit {}", run + 1));
    let v = app.ed.prompt_view().unwrap();
    assert_eq!(app.ed.field_text(v).as_deref(), Some("compile cargo run "));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn since_pass_reviews_the_start_of_the_last_success_and_edits_live_sources() {
    let dir = project("since-pass", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let a = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
    let add = |app: &mut Kawoosh, name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, "one\n").unwrap();
        app.ed
            .add_buffer(kawoosh_doc::Buffer::from_file(&path).unwrap())
    };
    let z = add(&mut app, "z.rs");
    let hidden = add(&mut app, "private.rs");
    app.ed.buffers[hidden].private = true;
    let dirty = add(&mut app, "draft.rs");
    app.ed.buffers[dirty].replace(0..3, "draft");
    let line = "if test -f fail; then echo z.rs:1:1: error; exit 1; fi";
    app.compile_in(line, dir.clone());
    // Change while the process result is still in flight.
    app.ed.buffers[a].replace(0..3, "alpha");
    let passed = finished(&mut d, &mut app);
    assert!(passed.contains("[finished"));
    assert!(!passed.contains(":since-pass"));
    app.ed.buffers[z].replace(0..3, "broken");
    app.ed.buffers[hidden].replace(0..3, "secret");
    add(&mut app, "later.rs");
    std::fs::write(dir.join("fail"), "").unwrap();
    for _ in 0..2 {
        app.compile_in(line, dir.clone());
        let failed = finished(&mut d, &mut app);
        assert!(failed.contains("[exited with 1"));
        assert!(
            failed.lines().last().unwrap().contains(":since-pass"),
            "{failed}"
        );
    }
    ex(&mut d, &mut app, "since-pass");
    let page = app.ed.views[app.focused_view().unwrap()].buffer;
    let text = app.ed.buffers[page].text();
    assert!(
        app.ed.buffers[page].name.starts_with("*since-pass "),
        "{text}"
    );
    assert_eq!(app.ed.multis[&page].sources(), [z, a]);
    assert!(
        text.contains("reported") && text.contains("alpha"),
        "{text}"
    );
    assert!(
        text.contains("Outside the checkpoint") && text.contains("later.rs"),
        "{text}"
    );
    assert!(text.contains("draft.rs · unsaved"), "{text}");
    assert!(
        !text.contains("private.rs") && !text.contains("secret"),
        "{text}"
    );
    d.keys(&mut app, "x");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[z].text(), "roken\n");

    app.compile_in("exit 1", dir.clone());
    assert!(!finished(&mut d, &mut app).contains(":since-pass"));
    ex(&mut d, &mut app, "since-pass");
    assert!(
        app.ed.message.contains("no previous pass"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn since_pass_undo_and_refresh_belong_to_the_review_across_tabs() {
    let dir_a = project("since-a", "return {}");
    let dir_b = project("since-b", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir_a);
    let review = |d: &mut Drive, app: &mut Kawoosh, dir: &Path| {
        let src = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
        let cmd = "test ! -f fail";
        app.compile_in(cmd, dir.to_owned());
        assert!(finished(d, app).contains("[finished"));
        app.ed.buffers[src].replace(0..3, "broken");
        std::fs::write(dir.join("fail"), "").unwrap();
        app.compile_in(cmd, dir.to_owned());
        assert!(finished(d, app).contains("[exited with 1"));
        ex(d, app, "since-pass");
        let page = app.ed.views[app.focused_view().unwrap()].buffer;
        assert_eq!(app.ed.multis[&page].sources(), [src]);
        (page, src)
    };
    let (first, a) = review(&mut d, &mut app, &dir_a);
    d.keys(&mut app, "x");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[a].text(), "roken\n");
    ex(&mut d, &mut app, "tabnew");
    app.open(&dir_b.join("src/a.rs"));
    app.set_cwd(&dir_b);
    let (second, b) = review(&mut d, &mut app, &dir_b);
    d.keys(&mut app, "u");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[a].text(), "roken\n");
    assert_eq!(app.ed.buffers[b].text(), "broken\n");
    assert_ne!(first, second);

    ex(&mut d, &mut app, "tabprev");
    ex(&mut d, &mut app, "since-pass");
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, first);
    assert_eq!(app.ed.multis[&first].sources(), [a]);
    d.keys(&mut app, "u");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[a].text(), "broken\n");
    std::fs::remove_dir_all(dir_a).ok();
    std::fs::remove_dir_all(dir_b).ok();
}

#[test]
fn since_pass_keeps_hidden_saved_files_open_on_refresh_and_close() {
    let dir = project("since-hidden", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let shown = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
    let path = dir.join("src/b.rs");
    std::fs::write(&path, "two\n").unwrap();
    let hidden = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::from_file(&path).unwrap());
    let cmd = "test ! -f fail";
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    for id in [shown, hidden] {
        let b = &mut app.ed.buffers[id];
        b.replace(0..3, "changed");
        b.mark_saved();
    }
    std::fs::write(dir.join("fail"), "").unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[exited with 1"));
    for _ in 0..2 {
        ex(&mut d, &mut app, "since-pass");
        let page = app.ed.views[app.focused_view().unwrap()].buffer;
        assert_eq!(app.ed.multis[&page].sources(), [shown, hidden]);
        assert!(!app.ed.borrowed.contains(&hidden));
    }
    ex(&mut d, &mut app, "bd");
    assert_eq!(app.ed.buffer_at(&path), Some(hidden));
    assert!(!app.ed.borrowed.contains(&hidden));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn since_pass_refresh_after_reverting_the_last_hunk_detaches_the_source() {
    let dir = project("since-empty", "return {}");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = open(&mut d, &dir);
    let src = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
    let cmd = "test ! -f fail";
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    app.ed.buffers[src].replace(0..0, "x");
    std::fs::write(dir.join("fail"), "").unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[exited with 1"));
    ex(&mut d, &mut app, "since-pass");
    let page = app.ed.views[app.focused_view().unwrap()].buffer;
    d.keys(&mut app, "x");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[src].text(), "one\n");
    ex(&mut d, &mut app, "since-pass");
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, page);
    assert!(app.ed.buffers[page].text().contains("No changed hunks"));
    d.keys(&mut app, "x");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[src].text(), "one\n");
    d.keys(&mut app, "u");
    d.frame(&mut app);
    assert_eq!(app.ed.buffers[src].text(), "xone\n");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn since_pass_does_not_treat_a_skipped_command_as_a_diagnostic() {
    let dir = project(
        "since-skipped",
        r#"return {
        compile = { commands = { check = { "true", ":\n: src/a.rs:1\ntest ! -f fail", "echo src/a.rs:1" } } }
    }"#,
    );
    let mut d = Drive::new(900., 500.);
    let mut app = open(&mut d, &dir);
    let src = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
    ex(&mut d, &mut app, "compile check");
    assert!(finished(&mut d, &mut app).contains("[finished"));
    app.ed.buffers[src].replace(0..3, "changed");
    std::fs::write(dir.join("fail"), "").unwrap();
    ex(&mut d, &mut app, "compile check");
    let output = finished(&mut d, &mut app);
    assert!(output.contains("not run: echo src/a.rs:1"));
    let pane = compile_pane(&app).unwrap();
    app.layout.focus(pane);
    d.frame(&mut app);
    d.press(&mut app, "]q");
    assert_eq!(
        app.layout.focused(),
        pane,
        "neither command continuations nor skipped steps are diagnostics"
    );
    assert!(
        output.lines().last().unwrap().contains(":since-pass"),
        "{output}"
    );
    ex(&mut d, &mut app, "since-pass");
    let text = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(
        text.contains("changed") && !text.contains("reported"),
        "{text}"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn root_diagnostics_choose_the_full_filename_over_its_suffix() {
    let dir = project("root-spaces", "return {}");
    for file in ["bad file.c", "file.c"] {
        std::fs::write(dir.join(file), "first\nsecond\n").unwrap();
    }
    let mut d = Drive::new(900., 500.);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        r#"compile printf 'bad file.c:2:3: error: failure\n"bad file.c":2:3: error: failure\n  --> bad file.c:2:3\nbad file.c(2, 3): error\n'"#,
    );
    let output = finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for keys in [
        "]q",
        "]q",
        "]q",
        "]q",
        "ggjj<CR>",
        "ggjjj<CR>",
        "ggjj05lgx",
        "ggjj011lgx",
        "ggjj013lgx",
        "ggjjj06lgx",
        "ggjjjj0<CR>",
        "ggjjjj012lgx",
        "ggjjjjj011lgx",
        "ggjjjjj014lgx",
    ] {
        app.layout.focus(pane);
        d.press(&mut app, keys);
        let v = app.focused_view().unwrap();
        assert_eq!(
            app.ed.buffer_of(v).path.as_ref(),
            Some(&dir.join("bad file.c")),
            "{keys}: {output}"
        );
        assert_eq!(app.ed.views[v].sels.primary().head, 8);
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn diagnostic_enter_sets_the_origin_for_both_directions() {
    let dir = project("step-enter", "return {}");
    std::fs::write(dir.join("test.c"), "a\nb\nc\n").unwrap();
    let mut d = Drive::new(900., 500.);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        r"compile printf 'test.c:1:1\ntest.c:2:1\ntest.c:3:1\n'",
    );
    let output = finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for (route, key, want) in [
        ("gg3j0gx", "]q", 4),
        ("gg3j0gx", "[q", 0),
        ("gg3j<CR>", "]q", 4),
        ("gg3j<CR>", "[q", 0),
    ] {
        app.layout.focus(pane);
        d.press(&mut app, route);
        assert_eq!(
            app.ed.views[app.focused_view().unwrap()]
                .sels
                .primary()
                .head,
            2
        );
        d.press(&mut app, key);
        assert_eq!(
            app.ed.views[app.focused_view().unwrap()]
                .sels
                .primary()
                .head,
            want,
            "{key}: {output}"
        );
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn passing_rerun_detaches_old_since_pass_excerpts() {
    check_stale_review(false);
}

#[test]
fn evicting_a_checkpoint_detaches_the_open_review() {
    check_stale_review(true);
}

fn check_stale_review(evict: bool) {
    let dir = project("since-pass-detach", "return {}");
    let mut d = Drive::new(900., 500.);
    let mut app = open(&mut d, &dir);
    let src = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
    let cmd = "test ! -f fail";
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    app.ed.buffers[src].replace(0..0, "x");
    std::fs::write(dir.join("fail"), "").unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[exited with 1"));
    ex(&mut d, &mut app, "since-pass");
    let v = app.focused_view().unwrap();
    let page = app.ed.views[v].buffer;
    assert!(!app.ed.multis[&page].excerpts.is_empty());
    if evict {
        for i in 0..10 {
            app.compile_in(&format!("echo {i}"), dir.clone());
            assert!(finished(&mut d, &mut app).contains("[finished"));
        }
        assert!(app.ed.multis[&page].excerpts.is_empty());
    }
    std::fs::remove_file(dir.join("fail")).unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    assert!(app.ed.multis[&page].excerpts.is_empty());
    let reason = if evict { "expired" } else { "last run passed" };
    assert!(app.ed.buffers[page].text().contains(reason));
    app.ed.run(v, "delete char", &[], None);
    assert_eq!(app.ed.buffers[src].text(), "xone\n");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn private_compile_arguments_stay_out_of_recent_tasks_after_rerun_and_restart() {
    let dir = project("compile-privacy", "return {}");
    let db = dir.join("memory.db");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    app.open_store(Some(&db));
    d.press(&mut app, ":compile echo ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "concealed_marker", true);
    d.press(&mut app, "<CR>");
    assert!(finished(&mut d, &mut app).contains("concealed_marker"));
    assert!(app.recent_lines().is_empty());
    app.shell_command("compile again", &[], None);
    assert!(finished(&mut d, &mut app).contains("concealed_marker"));
    app.flush_moments();
    drop(app);
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    app.open_store(Some(&db));
    assert!(app.recent_lines().is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn since_pass_resolves_a_spaced_diagnostic_only_once() {
    check_spaced_report(true);
}

#[test]
fn since_pass_does_not_mark_a_suffix_when_the_named_file_is_closed() {
    check_spaced_report(false);
}

fn check_spaced_report(full_open: bool) {
    let dir = project("one-spaced-file", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    let mut files = vec![];
    for name in ["bad file.c", "file.c"] {
        let path = dir.join(name);
        std::fs::write(&path, "first\nsecond\n").unwrap();
        if !full_open && name == "bad file.c" {
            continue;
        }
        files.push(
            app.ed
                .add_buffer(kawoosh_doc::Buffer::from_file(&path).unwrap()),
        );
    }
    let cmd = "test ! -f fail || { echo 'bad file.c:2:3 bad file.c:2:3'; echo '  --> bad file.c:2:3'; exit 1; }";
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    for id in files {
        app.ed.buffers[id].replace(6..12, "changed");
    }
    std::fs::write(dir.join("fail"), "").unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[exited with 1"));
    ex(&mut d, &mut app, "since-pass");
    let page = app.ed.buffer_of(app.focused_view().unwrap()).text();
    let hits: Vec<_> = page.lines().filter(|l| l.contains(" · reported")).collect();
    assert_eq!(hits.len(), usize::from(full_open), "{page}");
    if full_open {
        assert!(hits[0].starts_with("bad file.c"), "{page}");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn passing_while_typing_an_excerpt_keeps_source_undo() {
    let dir = project("excerpt-insert", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    let src = app.ed.buffer_at(&dir.join("src/a.rs")).unwrap();
    let cmd = "test ! -f fail";
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    app.ed.buffers[src].replace(0..0, "x");
    std::fs::write(dir.join("fail"), "").unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[exited with 1"));
    ex(&mut d, &mut app, "since-pass");
    let pane = app.layout.focused();
    let v = app.focused_view().unwrap();
    std::fs::remove_file(dir.join("fail")).unwrap();
    app.compile_in(cmd, dir.clone());
    app.layout.focus(pane);
    // Type before the event loop receives completion.
    app.ed.run(v, "insert", &[], None);
    app.ed.text(v, "ZZ");
    assert_eq!(app.ed.buffers[src].text(), "ZZxone\n");
    assert!(finished(&mut d, &mut app).contains("[finished"));
    app.layout.focus(pane);
    d.press(&mut app, "<Esc>u");
    assert_eq!(app.ed.buffers[src].text(), "xone\n");
    d.press(&mut app, "<C-r>");
    assert_eq!(app.ed.buffers[src].text(), "ZZxone\n");
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn prose_before_a_diagnostic_preserves_the_clicked_file() {
    let dir = project("prose-click", "return {}");
    for file in ["a.c", "b.c"] {
        std::fs::write(dir.join(file), "first\nsecond\n").unwrap();
    }
    let mut d = Drive::new(900., 500.);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile echo 'a.c failed at b.c:2:3'");
    finished(&mut d, &mut app);
    app.layout.focus(compile_pane(&app).unwrap());
    d.press(&mut app, "ggjj0gx");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
        Some(&dir.join("a.c"))
    );
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn concurrent_private_build_keeps_its_command_out_of_messages() {
    let dir = project("private-log", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile sleep 1");
    d.press(&mut app, ":compile echo ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "concealed_marker", true);
    d.press(&mut app, "<CR>");
    finished(&mut d, &mut app);
    let log = app.notes.render_log();
    assert!(log.contains("finished"), "{log}");
    assert!(!log.contains("concealed_marker"), "{log}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_private_diagnostic_opens_without_creating_location_history() {
    let dir = project("private-location", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    app.open_store(Some(&dir.join("state.db")));
    d.press(&mut app, ":compile echo src/a.rs:1 ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "concealed_marker", true);
    d.press(&mut app, "<CR>");
    assert!(finished(&mut d, &mut app).contains("src/a.rs:1 concealed_marker"));
    let pane = compile_pane(&app).unwrap();
    for keys in ["]q", "ggjj0gx", "ggjj0<CR>"] {
        app.layout.focus(pane);
        d.press(&mut app, keys);
        assert_eq!(
            app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
            Some(&dir.join("src/a.rs"))
        );
    }
    app.flush_moments();
    app.run_lua_source(
        "private-jump",
        r#"kawoosh.echo(tostring(#kawoosh.memory {kind="location"}))"#,
    );
    assert_eq!(app.ed.message, "0");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn gx_opens_either_parenthesized_coordinate_in_compiler_output() {
    let dir = project("coords", "return {}");
    std::fs::write(dir.join("file.rs"), "first\nsecond\n").unwrap();
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    app.compile_in("echo 'file.rs(2, 3): error'", dir.clone());
    finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    for keys in ["ggjj08lgx", "ggjj011lgx", "ggjj0<CR>"] {
        app.layout.focus(pane);
        d.press(&mut app, keys);
        let v = app.focused_view().unwrap();
        assert_eq!(
            app.ed.buffer_of(v).path.as_ref(),
            Some(&dir.join("file.rs")),
            "{keys}"
        );
        assert_eq!(app.ed.views[v].sels.primary().head, 8);
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn bare_private_compile_keeps_expanded_default_commands_private() {
    for keys in [":compile<CR>", "<Space>cc", ":compile pick<CR><CR>"] {
        for default in [r#""echo %""#, r#"{"echo %", "echo done"}"#] {
            let dir = project(
                "private-default",
                &format!("return {{compile={{default={default}}}}}"),
            );
            let mut d = Drive::new(960., 540.);
            let mut app = open(&mut d, &dir);
            app.open_store(Some(&dir.join("state.db")));
            ex(&mut d, &mut app, "mask private on");
            d.press(&mut app, keys);
            assert!(finished(&mut d, &mut app).contains("a.rs"));
            assert!(app.ed.buffers[app.compile.buffer().unwrap()].private);
            assert!(app.recent_lines().is_empty());
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

#[test]
fn a_private_unknown_compile_name_does_not_enter_messages() {
    let dir = project("private-name", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    d.press(&mut app, ":compile commands:");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "concealed_marker", true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "private compile request failed");
    assert!(!app.notes.render_log().contains("concealed_marker"));
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn diagnostic_prefix_keeps_the_spaced_path_for_navigation() {
    let dir = project("prefixed-click", "return {}");
    for file in ["bad file.c", "file.c"] {
        std::fs::write(dir.join(file), "first\nsecond\n").unwrap();
    }
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile echo 'ERROR in bad file.c:2:3'");
    finished(&mut d, &mut app);
    app.layout.focus(compile_pane(&app).unwrap());
    d.press(&mut app, "ggjj0wwwgx");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
        Some(&dir.join("bad file.c"))
    );
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn a_public_rerun_from_a_private_file_keeps_its_new_origin_private() {
    let dir = project("private-rerun", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    ex(&mut d, &mut app, "compile true");
    finished(&mut d, &mut app);
    ex(&mut d, &mut app, "mask private on");
    ex(&mut d, &mut app, "compile again");
    finished(&mut d, &mut app);
    assert!(app.ed.buffers[app.compile.buffer().unwrap()].private);
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn a_missing_link_in_private_output_stays_out_of_messages() {
    let dir = project("private-link", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    d.press(&mut app, ":compile echo ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "missing_marker.rs:2", true);
    d.press(&mut app, "<CR>");
    finished(&mut d, &mut app);
    app.layout.focus(compile_pane(&app).unwrap());
    d.press(&mut app, "ggjj0gx");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "private link unavailable");
    assert!(!app.notes.render_log().contains("missing_marker"));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn compile_markdown_label_with_a_location_opens_the_explicit_destination() {
    let dir = project("markdown-diagnostic", "return {}");
    for file in ["app.c", "report.md"] {
        std::fs::write(dir.join(file), "first\nsecond\n").unwrap();
    }
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    std::fs::write(
        dir.join("report.md"),
        "# Intro\n\nfirst text\n\n# Failure\n",
    )
    .unwrap();
    app.compile_in("echo 'See [app.c:2](report.md#failure)'", dir.clone());
    finished(&mut d, &mut app);
    for seq in ["ggjj05lgx", "ggjj015lgx"] {
        app.layout.focus(compile_pane(&app).unwrap());
        d.press(&mut app, seq);
        app.wait_for_open();
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        assert_eq!(
            app.ed
                .buffer_of(v)
                .line_of(app.ed.views[v].sels.primary().head),
            4
        );
        assert_eq!(
            app.ed.buffer_of(v).path.as_ref(),
            Some(&dir.join("report.md"))
        );
    }
}

#[cfg(unix)]
#[test]
fn private_output_never_echoes_a_link_fragment_on_open_or_revisit() {
    let dir = project("private-heading", "return {}");
    std::fs::write(dir.join("report.md"), "# Report\n").unwrap();
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    d.press(&mut app, ":compile echo ");
    let field = app.ed.prompt_view().unwrap();
    app.ed
        .paste_text_marked(field, "'[report](report.md#concealed_marker)'", true);
    d.press(&mut app, "<CR>");
    finished(&mut d, &mut app);
    for _ in 0..2 {
        app.layout.focus(compile_pane(&app).unwrap());
        d.press(&mut app, "ggjj02lgx");
        app.wait_for_open();
        d.frame(&mut app);
        assert_eq!(
            app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
            Some(&dir.join("report.md"))
        );
        assert_eq!(app.ed.message, "private link unavailable");
        assert!(!app.notes.render_log().contains("concealed_marker"));
    }
}

#[cfg(unix)]
#[test]
fn enter_and_gx_prefer_the_whole_filename_behind_nested_log_labels() {
    let dir = project("nested-labeled-path", "return {}");
    for file in ["a | b.c", "b.c"] {
        std::fs::write(dir.join(file), "first\nsecond\n").unwrap();
    }
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    ex(
        &mut d,
        &mut app,
        "compile echo 'outer | service | a | b.c:2'",
    );
    finished(&mut d, &mut app);
    for keys in ["ggjj0<CR>", "ggjj$gx"] {
        app.layout.focus(compile_pane(&app).unwrap());
        d.press(&mut app, keys);
        assert_eq!(
            app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
            Some(&dir.join("a | b.c")),
            "{keys}"
        );
    }
    std::fs::remove_dir_all(dir).ok();
}
#[test]
fn a_scratch_opener_leaves_the_only_compile_pane_beside_it() {
    for redirect in [false, true] {
        check_opener(redirect);
    }
}

fn check_opener(redirect: bool) {
    let dir = project("build-audit-opener", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    std::fs::write(dir.join("other.txt"), "one\ntwo").unwrap();
    app.run_lua_source(
        "redirect",
        if redirect {
            "redirect = true"
        } else {
            "redirect = false"
        },
    );
    app.run_lua_source(
        "scratch-hook",
        r#"
        kawoosh.on_open(function(path)
            if path:match("report%.demo$") then
                if redirect then kawoosh.open("other.txt", {line=2})
                else kawoosh.buf.open_scratch { name = "My Report", text = "one\ntwo" } end
                return true
            end
        end)
    "#,
    );
    std::fs::write(dir.join("report.demo"), "one\ntwo").unwrap();
    ex(&mut d, &mut app, "enew");
    ex(&mut d, &mut app, "compile echo report.demo:2");
    finished(&mut d, &mut app);
    let pane = compile_pane(&app).unwrap();
    assert_eq!(pane_count(&app), 1);
    d.press(&mut app, "ggjj0<CR>");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).name,
        if redirect { "other.txt" } else { "My Report" }
    );
    assert_eq!(compile_pane(&app), Some(pane));
    std::fs::remove_dir_all(dir).ok();
}
#[test]
fn bracketed_first_diagnostic_is_navigable_and_ranked() {
    for pair in [
        "[a.ts(2,3)] b.ts(2,3)",
        "[a.ts( 2,3)] my b.ts(2,3)",
        "[my a.ts(2,3)] b.ts(2,3)",
    ] {
        check_bracketed(pair);
    }
}
fn check_bracketed(pair: &str) {
    let dir = project("build-audit-brackets", "return {}");
    let mut d = Drive::new(960., 540.);
    let mut app = open(&mut d, &dir);
    let mut ids = vec![];
    for name in ["a.ts", "my a.ts", "b.ts", "my b.ts"] {
        let path = dir.join(name);
        std::fs::write(&path, "first\nsecond\n").unwrap();
        ids.push(
            app.ed
                .add_buffer(kawoosh_doc::Buffer::from_file(&path).unwrap()),
        );
    }
    let cmd = &format!("test ! -f fail || {{ echo '{pair}'; exit 1; }}");
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[finished"));
    for id in ids {
        app.ed.buffers[id].replace(6..12, "changed");
    }
    std::fs::write(dir.join("fail"), "").unwrap();
    app.compile_in(cmd, dir.clone());
    assert!(finished(&mut d, &mut app).contains("[exited with 1"));
    app.layout.focus(compile_pane(&app).unwrap());
    d.press(&mut app, "ggjj0<CR>");
    let opened = app.ed.buffer_of(app.focused_view().unwrap()).path.clone();
    ex(&mut d, &mut app, "since-pass");
    let page = app.ed.buffer_of(app.focused_view().unwrap()).text();
    let hits = page.lines().filter(|l| l.contains(" · reported")).count();
    if pair.contains("my b") {
        assert!(
            page.lines()
                .any(|l| l.contains("my b.ts") && l.contains(" · reported")),
            "{page}"
        );
    }
    let first = if pair.starts_with("[my ") {
        "my a.ts"
    } else {
        "a.ts"
    };
    assert_eq!((opened, hits), (Some(dir.join(first)), 2), "{page}");
    std::fs::remove_dir_all(dir).ok();
}
