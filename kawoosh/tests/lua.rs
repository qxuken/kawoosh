//! Milestone 7: the Lua API — commands and keymaps from a config, a Lua
//! view in a pane through a kui component with its events routed back, the
//! dir file manager, compile mode.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::layout::Content;
use kui_native::KeyMods;

fn posix_shell() {
    // SAFETY: this binary's terminal and compile commands are POSIX;
    // set before each app's processes start, never read as a preference.
    #[cfg(unix)]
    unsafe {
        std::env::set_var("SHELL", "/bin/sh");
    }
}

fn app_with_lua(d: &mut Drive, title: &str, text: &str) -> Kawoosh {
    posix_shell();
    let mut app = Kawoosh::new(title, text);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app
}

#[test]
fn fs_list_optionally_answers_a_channel() {
    let root = std::env::temp_dir().join(format!("kawoosh-fs-channel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::write(root.join("b"), b"abc").unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let mut d = Drive::new(600.0, 300.0);
    let mut app = app_with_lua(&mut d, "t", "");
    app.run_lua_source(
        "t",
        &format!(
            r#"local fs = kawoosh.fs
               fs.list({root:?}, function(entries, err)
                 assert(entries, err)
                 ordinary = #entries .. ':' .. entries[1].name .. ':' .. tostring(entries[2].size)
               end)
               fs.list({root:?}, function(ch, err)
                 assert(ch, err)
                 assert(ch:get(0, 'name') == 'a')
                 assert(ch:get(0, 'is_dir') == true)
                 assert(ch:get(0, 'is_symlink') == false)
                 assert(ch:get(1, 'has_modified') == true)
                 channel = #ch .. ':' .. ch:get(1, 'name') .. ':' .. ch:get(1, 'size')
               end, {{ channel = true }})"#
        ),
    );
    d.frame(&mut app);
    app.run_lua_source("t", "kawoosh.echo(ordinary .. '|' .. channel)");
    assert_eq!(app.ed.message, "2:a:3|2:b:3");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&root).ok();
}

/// Frames with time passing: a pane opening in a scrolling tab rides
/// the ribbon's glide (scrolling-tab.md), and the harness's keys pass
/// no time, so a test that clicks what a view drew waits for it to
/// land the way a hand does. Keys need no wait — they reach the pane
/// wherever it is drawn (kui's F79).
fn settle(d: &mut Drive, app: &mut Kawoosh) {
    for _ in 0..6 {
        d.advance(0.05);
        d.frame(app);
    }
}

/// These listing tests compare both columns' drawn rows at once.
fn side_by_side(app: &mut Kawoosh) {
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "layout.column_width",
        kawoosh_editor::Setting::Str("half".into()),
    );
    if let Some(strip) = app.layout.tab_mut().strip_mut() {
        for column in &mut strip.columns {
            column.width = kawoosh::layout::Width::Half;
        }
    }
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    posix_shell();
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

/// `q` pressed by accident (asked 2026-10-14): an `init.lua` takes it
/// off, or moves recording to `Q`. `q` alone then records nothing — a
/// pane's own `q` (a listing's close) is local and stays — and `Q`
/// starts and ends a recording that `@` plays: a macro is the commands
/// it ran, `macro record` left out by name whatever key ran it.
#[test]
fn q_is_unmapped_and_recording_moved_to_shift_q_from_init_lua() {
    let mut d = Drive::new(600.0, 200.0);
    let mut app = app_with_lua(&mut d, "t", "a\nb\nc\n");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.unmap("n", "q")
        kawoosh.map("n", "Q", "macro record")
        "#,
    );
    d.frame(&mut app);
    let text = |app: &Kawoosh| app.ed.buffer_of(app.focused_view().unwrap()).text();
    d.keys(&mut app, "q");
    assert_eq!(app.ed.recording(), None, "q records nothing");
    // Nor waits for a register: the `x` after it is a delete.
    d.keys(&mut app, "x");
    assert_eq!(text(&app), "\nb\nc\n");
    d.keys(&mut app, "u");
    assert_eq!(text(&app), "a\nb\nc\n");
    d.keys(&mut app, "Qa");
    assert_eq!(app.ed.recording(), Some('a'));
    d.keys(&mut app, "A;");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "jQ");
    assert_eq!(app.ed.recording(), None);
    d.keys(&mut app, "@a");
    assert_eq!(text(&app), "a;\nb;\nc\n");
    d.keys(&mut app, "@@");
    assert_eq!(text(&app), "a;\nb;\nc;\n");
    // A pane's own `q` is untouched: `:messages` closes with it.
    ex(&mut d, &mut app, "messages");
    let shown = app.focused_view().map(|v| app.ed.buffer_of(v).name.clone());
    d.keys(&mut app, "q");
    assert_ne!(
        app.focused_view().map(|v| app.ed.buffer_of(v).name.clone()),
        shown,
        "the pane's local q closed it"
    );
}

#[test]
fn removing_the_last_insert_chord_releases_its_prefix() {
    let mut d = Drive::new(600.0, 200.0);
    let mut app = app_with_lua(&mut d, "first", "one");
    app.run_lua_source(
        "map",
        r#"kawoosh.unmap("i", "<C-x>")
           kawoosh.map("i", "<C-x>b", "buffer next")
           kawoosh.map("i", "<C-x>c", function() kawoosh.echo("still mapped") end)
           kawoosh.unmap("i", "<C-x>b")"#,
    );
    d.frame(&mut app);
    d.press(&mut app, "i<C-x>c");
    assert_eq!(app.ed.message, "still mapped");
    app.run_lua_source("unmap", r#"kawoosh.unmap("i", "<C-x>c")"#);
    d.frame(&mut app);
    d.press(&mut app, "<C-x>ab<Esc>");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "abone");
}

#[test]
fn insert_prefix_runs_a_map_and_escape_cancels_it() {
    let mut d = Drive::new(600.0, 200.0);
    let mut app = app_with_lua(&mut d, "first", "one");
    let second = app.ed.add_buffer(kawoosh_doc::Buffer::new("second", "two"));
    app.run_lua_source(
        "init",
        r#"kawoosh.unmap("i", "<C-x>")
           kawoosh.map("i", "<C-x>b", "buffer next")"#,
    );
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let first = app.ed.views[v].buffer;
    app.show_buffer(v, second);
    d.frame(&mut app);
    app.show_buffer(v, first);
    d.keys(&mut app, "i");
    d.press(&mut app, "<C-x>z");
    assert_eq!(app.ed.buffer_of(v).text(), "one");
    d.press(&mut app, "<C-x>");
    d.press(&mut app, "<Esc>");
    d.keys(&mut app, "b");
    assert_eq!(app.ed.buffer_of(v).text(), "bone");
    d.press(&mut app, "<C-x>");
    d.keys(&mut app, "b");
    assert_eq!(app.ed.views[v].buffer, second);
    assert_eq!(app.ed.buffers[first].text(), "bone");
}

#[test]
fn config_commands_keymaps_and_edits() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\nworld");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.opt("tabstop", "2")
        kawoosh.command("shout", function(ctx)
          local c = kawoosh.buf.cursor()
          local line = kawoosh.buf.line(c.line)
          kawoosh.buf.replace(c.offset - (c.col - 1), c.offset - (c.col - 1) + #line, line:upper())
          kawoosh.echo("shouted " .. ctx.count)
        end)
        kawoosh.map("n", "<leader>s", "shout")
        kawoosh.map("n", "<leader>x", function() kawoosh.cmd("echo from a function") end)
        kawoosh.colors { keyword = "ff0000" }
        "#,
    );
    d.frame(&mut app);
    assert_eq!(app.ed.tabstop(), 2);
    d.keys(&mut app, "j");
    d.keys(&mut app, " s");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "hello\nWORLD"
    );
    assert_eq!(app.ed.message, "shouted 1");
    d.keys(&mut app, "u");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "hello\nworld",
        "one undo entry"
    );
    d.keys(&mut app, " x");
    assert_eq!(app.ed.message, "from a function");
    ex(
        &mut d,
        &mut app,
        "lua kawoosh.echo(kawoosh.buf.line_count())",
    );
    assert_eq!(app.ed.message, "2");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_lua_view_is_a_pane_and_its_clicks_come_back() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    app.run_lua_source(
        "init",
        r#"
        count = 0
        kawoosh.view("counter", function(ctx)
          return column { pad = 8, gap = 4,
            text("count = " .. count),
            button { key = "plus", label = "plus", on_click = { kind = "plus" } },
            text(ctx.focused and "focused" or "blurred"),
          }
        end, function(ev)
          if ev.kind == "plus" then count = count + 1 end
          if ev.kind == "key" and ev.key == "q" then kawoosh.cmd("close") end
        end)
        "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "view counter");
    assert!(matches!(app.layout.focused_content(), Some(Content::Lua(n)) if n == "counter"));
    settle(&mut d, &mut app);
    let nodes = d.core.nodes();
    assert!(
        nodes.iter().any(|n| n.text.as_deref() == Some("count = 0")),
        "the view drew"
    );
    assert!(nodes.iter().any(|n| n.text.as_deref() == Some("focused")));
    let plus = d.core.key_of("plus").expect("the button's key");
    let rect = nodes.iter().find(|n| n.key == plus).unwrap().rect;
    d.click(&mut app, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    d.frame(&mut app);
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("count = 1")),
        "the click reached Lua"
    );
    // Keys in the pane reach the handler; the pane prefix still works.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "q");
    assert_eq!(
        app.layout.visible_panes().len(),
        1,
        "q asked the view to close its pane"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn dir_confirms_then_renames_creates_and_deletes_on_write() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt", "b.txt"]);
    // Rename a.txt → renamed.txt, delete b.txt, add c.txt and d/.
    d.keys(&mut app, "jj");
    d.keys(&mut app, "ccrenamed.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "jdd");
    d.keys(&mut app, "oc.txt");
    d.key(&mut app, "enter", KeyMods::default());
    d.keys(&mut app, "d/");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    // The write asks first: a confirm over the window, the changes one
    // a line, the keys on it. `<Esc>` answers with none — nothing on
    // disk moved, the listing is still to write — and `:w` again with
    // `<CR>` applies.
    d.frame(&mut app);
    let t = d.confirm_texts();
    assert!(t[0].starts_with("4 change(s) in "), "{t:?}");
    assert!(
        t.contains(&"rename a.txt → renamed.txt".to_string()),
        "{t:?}"
    );
    assert!(t.contains(&"create c.txt".to_string()));
    assert!(t.contains(&"create d/".to_string()));
    assert!(t.contains(&"delete b.txt".to_string()));
    assert_eq!(&t[t.len() - 2..], ["Apply", "Cancel"]);
    // An editing key does not reach the listing while it is up.
    d.keys(&mut app, "x");
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert!(d.confirm_texts().is_empty(), "answered");
    assert!(dir.join("a.txt").is_file(), "nothing moved");
    let listing = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(listing).modified, "still to write");
    assert_eq!(d.line_rows(), ["../", "sub/", "renamed.txt", "c.txt", "d/"]);
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(!d.confirm_texts().is_empty(), "asked again");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(d.confirm_texts().is_empty());
    // What the write did is a corner line under `dir`, not an echo.
    let said = app
        .notes
        .shown
        .iter()
        .find(|s| s.text == "4 change(s) applied")
        .expect("the count in the corner");
    assert_eq!(said.source.as_deref(), Some("dir"));
    assert!(!said.toast);
    assert!(!app.ed.buffer_of(listing).modified, "written");
    assert!(dir.join("renamed.txt").is_file());
    assert!(!dir.join("a.txt").exists());
    assert!(!dir.join("b.txt").exists());
    assert!(dir.join("c.txt").is_file());
    assert!(dir.join("d").is_dir());
    assert_eq!(d.line_rows(), ["../", "d/", "sub/", "c.txt", "renamed.txt"]);
    // A change that cannot be made — a file under a file — is an error
    // toast with the count, and the failure itself is in the log.
    d.keys(&mut app, "Goc.txt/under");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(d.confirm_texts()[1], "create c.txt/under");
    d.keys(&mut app, "y");
    d.frame(&mut app);
    let toast = app
        .notes
        .shown
        .iter()
        .find(|s| s.text.starts_with("1 of 1 failed: create c.txt/under"))
        .unwrap_or_else(|| panic!("the failure toast: {:?}", app.notes.shown));
    assert!(toast.toast && toast.level == kawoosh::notify::Level::Error);
    assert!(
        !toast.text.contains('\n'),
        "one line, no traceback: {:?}",
        toast.text
    );
    assert!(
        app.notes
            .log
            .iter()
            .any(|e| e.text.starts_with("create c.txt/under: ")
                && e.source.as_deref() == Some("dir")),
        "the failure in the log"
    );
    assert!(!dir.join("c.txt/under").exists());
    // Enter on a directory descends; `-` goes up.
    d.keys(&mut app, "ggj");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .name
            .ends_with(&format!("{}d", std::path::MAIN_SEPARATOR))
    );
    d.keys(&mut app, "-");
    assert!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .name
            .ends_with(&dir.display().to_string())
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn compile_mode_streams_and_jumps_to_locations() {
    let dir = std::env::temp_dir().join(format!("kawoosh-compile-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    std::fs::write(dir.join("src/a.rs"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(dir.join("src/b.rs"), "x\ny\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("src/a.rs"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    d.frame(&mut app);
    let command = if cfg!(windows) {
        r#"compile cmd.exe /d /s /c "echo error at src/a.rs:3:1&echo warning src/b.rs:2&exit /b 1""#
    } else {
        "compile printf 'error at src/a.rs:3:1\\nwarning src/b.rs:2\\n'; exit 1"
    };
    ex(&mut d, &mut app, command);
    let mut done = false;
    for _ in 0..300 {
        d.frame(&mut app);
        if !app.compile.running() && app.compile.buffer().is_some() {
            done = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(done);
    let text = app.ed.buffers[app.compile.buffer().unwrap()].text();
    assert!(
        text.contains("error at src/a.rs:3:1") && text.contains("[exited with 1 in "),
        "{text}"
    );
    assert_eq!(app.layout.visible_panes().len(), 2, "shown in a split");
    d.keys(&mut app, "]q");
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    assert!(buf.path.as_ref().unwrap().ends_with("src/a.rs"));
    assert_eq!(buf.line_of(app.ed.views[v].sels.primary().head), 2);
    d.keys(&mut app, "]q");
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    assert!(
        buf.path.as_ref().unwrap().ends_with("src/b.rs"),
        "second location: {:?}; message: {}; compile output: {text:?}",
        buf.path,
        app.ed.message
    );
    assert_eq!(buf.line_of(app.ed.views[v].sels.primary().head), 1);
    d.keys(&mut app, "]q");
    assert_eq!(app.ed.message, "no more locations");
    std::fs::remove_dir_all(&dir).ok();
}

/// `kawoosh.os` names the system — `mac`, `linux` or `windows` — so an
/// `init.lua` names one command whose line is this system's.
#[test]
fn kawoosh_os_picks_a_command_by_system() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "x");
    app.run_lua_source(
        "init",
        r#"
        local lines = { mac = "echo mac", linux = "echo linux", windows = "echo windows" }
        kawoosh.opt("compile.commands.install", lines[kawoosh.os])
        "#,
    );
    d.frame(&mut app);
    let here = if cfg!(target_os = "macos") {
        "echo mac"
    } else if cfg!(windows) {
        "echo windows"
    } else {
        "echo linux"
    };
    assert_eq!(app.ed.settings.str("compile.commands.install"), Some(here));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A bare `:compile` with no `compile.default` runs what the project's
/// files offer first (docs/design/compile.md), then what it ran last;
/// `compile pick` offers them all, `compile pick N` runs one; the
/// output's `path(line,col)` is a location as `path:line:col` is.
#[cfg(unix)]
#[test]
fn a_bare_compile_runs_what_the_project_offers() {
    let dir = std::env::temp_dir().join(format!("kawoosh-compile-deduce-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Makefile"),
        "# say where\nwhere:\n\t@echo 'src/a.rs(2,1): error here'\n\nother: ## the other one\n\t@echo other\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/a.rs"), "one\ntwo\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("src/a.rs"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let wait = |d: &mut Drive, app: &mut Kawoosh| {
        for _ in 0..300 {
            d.frame(app);
            if !app.compile.running() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the compile did not finish");
    };
    ex(&mut d, &mut app, "compile?");
    assert!(app.ed.message.starts_with("make ("), "{}", app.ed.message);
    ex(&mut d, &mut app, "compile");
    assert!(
        app.ed.message.starts_with("make — from"),
        "{}",
        app.ed.message
    );
    wait(&mut d, &mut app);
    assert_eq!(
        app.compile.cwd().as_deref(),
        Some(dir.as_path()),
        "beside the Makefile"
    );
    let text = app.ed.buffers[app.compile.buffer().unwrap()].text();
    assert!(text.contains("src/a.rs(2,1): error here"), "{text}");
    d.keys(&mut app, "]q");
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    assert!(buf.path.as_ref().unwrap().ends_with("src/a.rs"));
    assert_eq!(
        buf.line_of(app.ed.views[v].sels.primary().head),
        1,
        "tsc's (2,1)"
    );

    // The picker: the last run, then the file's, each once.
    ex(&mut d, &mut app, "compile pick");
    d.frame(&mut app);
    let offered: Vec<(&str, &str)> = app
        .compile
        .offer
        .iter()
        .map(|o| (o.cmd.as_str(), o.from.as_str()))
        .collect();
    assert_eq!(offered[0], ("make", "last run here"));
    assert_eq!(offered[1].0, "make where");
    assert_eq!(offered[2].0, "make other");
    assert_eq!(app.compile.offer[2].why, "the other one");
    app.run_lua_source(
        "t",
        r#"local o = kawoosh.compile_offer(); kawoosh.echo(#o .. " " .. o[3].cmd)"#,
    );
    assert_eq!(app.ed.message, "3 make other");
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile pick 3");
    wait(&mut d, &mut app);
    let text = app.ed.buffers[app.compile.buffer().unwrap()].text();
    assert!(text.contains("$ make other"), "{text}");
    // Bare again: the last one, not the first offered.
    ex(&mut d, &mut app, "compile?");
    assert!(
        app.ed.message.starts_with("make other (again"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The compile picker's order (docs/design/compile.md Decision 19): the
/// lines run here, newest first, the user's typed or the project's
/// named, the user's own named commands, the rest of the project's, and
/// last the lines run in another workspace — though one ran last of all. A
/// line the memory kept before it said who said it is the project's when
/// the project offers it; a named command run is its row, moved up.
#[test]
fn the_compile_picker_lists_by_tier() {
    let base = std::env::temp_dir().join(format!("kawoosh-compile-tiers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let here = base.join("here");
    let far = base.join("far");
    for d in [&here, &far] {
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("src")).unwrap();
    }
    std::fs::create_dir_all(here.join(".kawoosh")).unwrap();
    std::fs::write(
        here.join(".kawoosh").join("settings.lua"),
        "return { compile = { commands = { proj = \"echo proj\" } } }\n",
    )
    .unwrap();
    std::fs::write(here.join("Cargo.toml"), "[package]\nname = \"here\"\n").unwrap();
    std::fs::write(here.join("Makefile"), "hello:\n\t@echo hello\n").unwrap();
    std::fs::write(here.join("src").join("main.rs"), "fn main() {}\n").unwrap();
    let main = here.join("src").join("main.rs");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&main);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&here);
    d.frame(&mut app);
    // The user's own command: not the project's settings.
    app.run_lua_source("t", r#"kawoosh.opt("compile.commands.mine", "echo mine")"#);
    d.frame(&mut app);

    // Oldest first: the project's named command, a line typed, a line
    // kept with no word of who said it, and a line run in another
    // repository, last of all.
    ex(&mut d, &mut app, "compile proj");
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile echo typed");
    d.frame(&mut app);
    app.compile_in("make hello", here.clone());
    app.compile_by("echo far", far.clone(), Some(kawoosh::compile::By::User));
    d.frame(&mut app);
    let pane = app
        .layout
        .all_panes()
        .into_iter()
        .find(|p| {
            matches!(app.layout.content(*p), Some(Content::Editor(v))
                if app.ed.buffer_of(v).path.as_ref().is_some_and(|p| p.ends_with("main.rs")))
        })
        .expect("main.rs in a pane");
    app.layout.focus(pane);
    d.frame(&mut app);

    ex(&mut d, &mut app, "compile pick");
    d.frame(&mut app);
    let shown: Vec<(&str, &str, u8)> = app
        .compile
        .shown()
        .into_iter()
        .map(|i| {
            let o = &app.compile.offer[i];
            (o.cmd.as_str(), o.from.as_str(), o.tier)
        })
        .collect();
    assert_eq!(shown[0], ("make hello", "last run here", 1), "{shown:#?}");
    assert_eq!(shown[1], ("echo typed", "recent", 1), "{shown:#?}");
    assert_eq!(shown[2], ("echo proj", "compile.commands", 1), "{shown:#?}");
    assert_eq!(shown[3], ("echo mine", "compile.commands", 2), "{shown:#?}");
    let rest: Vec<&str> = shown[4..shown.len() - 1].iter().map(|r| r.0).collect();
    assert!(
        shown[4..shown.len() - 1].iter().all(|r| r.2 == 3),
        "{shown:#?}"
    );
    for c in ["cargo check", "cargo build --release", "make"] {
        assert!(rest.contains(&c), "{c} in the project's tier: {rest:?}");
    }
    assert!(
        !rest.contains(&"make hello"),
        "listed once, in its highest tier"
    );
    let last = shown.last().unwrap();
    assert_eq!(*last, ("echo far", "recent elsewhere", 4), "{shown:#?}");

    // The picker reads the same order.
    app.run_lua_source(
        "t",
        r#"local o = kawoosh.compile_offer(); kawoosh.echo(o[1].cmd .. " | " .. o[#o].cmd)"#,
    );
    assert_eq!(app.ed.message, "make hello | echo far");
    // Who said each is kept as it was said; the line kept without a
    // word stays so, read again each time the picker opens.
    let kept: Vec<(String, Option<kawoosh::compile::By>)> = app
        .recent_lines()
        .into_iter()
        .map(|r| (r.cmd, r.by))
        .collect();
    assert!(
        kept.contains(&("echo typed".into(), Some(kawoosh::compile::By::User)))
            && kept.contains(&("echo proj".into(), Some(kawoosh::compile::By::Project)))
            && kept.contains(&("make hello".into(), None)),
        "{kept:?}"
    );
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);

    // The project's named command run again is first, over the line
    // typed, and says it ran last; a line run once since is under it,
    // the most run lately first, and says it ran last instead.
    app.compile_by(
        "echo proj",
        here.clone(),
        Some(kawoosh::compile::By::Project),
    );
    d.frame(&mut app);
    app.layout.focus(pane);
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile pick");
    d.frame(&mut app);
    let first = app.compile.shown()[0];
    let o = &app.compile.offer[first];
    assert_eq!(
        (o.cmd.as_str(), o.from.as_str(), o.name.as_deref()),
        ("echo proj", "last run here", Some("proj"))
    );
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);
    app.compile_by("echo once", here.clone(), Some(kawoosh::compile::By::User));
    d.frame(&mut app);
    app.layout.focus(pane);
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile pick");
    d.frame(&mut app);
    let shown: Vec<(&str, &str)> = app.compile.shown()[..3]
        .iter()
        .map(|&i| {
            (
                app.compile.offer[i].cmd.as_str(),
                app.compile.offer[i].from.as_str(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("echo proj", "compile.commands"),
            ("echo once", "last run here"),
            ("make hello", "recent"),
        ]
    );
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);

    // Over the memory's cap the line worth least goes, not the oldest:
    // the one run twice outlasts a run of lines once each.
    for n in 0..kawoosh::compile::RECENT {
        app.compile_by(
            &format!("echo n{n}"),
            here.clone(),
            Some(kawoosh::compile::By::User),
        );
        d.frame(&mut app);
    }
    let kept: Vec<String> = app.recent_lines().into_iter().map(|r| r.cmd).collect();
    assert_eq!(kept.len(), kawoosh::compile::RECENT, "{kept:?}");
    assert!(kept.contains(&"echo proj".to_string()), "{kept:?}");
    assert!(!kept.contains(&"echo once".to_string()), "{kept:?}");
    d.press(&mut app, "<C-c>");
    d.frame(&mut app);
    std::fs::remove_dir_all(&base).ok();
}

/// A `build.nu` used as a module (docs/design/compile.md Decision 6):
/// each `export def` offered, one wanting an argument skipped by a bare
/// `:compile` and put in the prompt by the picker, the caret inside the
/// quote where the argument goes.
#[cfg(unix)]
#[test]
fn a_build_nu_command_wanting_arguments_goes_to_the_prompt() {
    if kawoosh_systems::spawn::output(std::process::Command::new("nu").arg("--version")).is_err() {
        eprintln!("no nu on PATH: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("kawoosh-compile-nu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(
        dir.join("build.nu"),
        "# Ships it.\nexport def deploy [\n  host: string # where to\n  --dry (-n)\n] { print $\"to ($host)\" }\n\nexport def hello [] { print 'hi' }\n",
    )
    .unwrap();
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    d.frame(&mut app);
    ex(&mut d, &mut app, "compile?");
    let m = app.ed.message.clone();
    assert!(
        m.starts_with("nu -c 'use build.nu; build hello' (") && m.ends_with("build.nu)"),
        "{m}"
    );
    ex(&mut d, &mut app, "compile pick");
    d.frame(&mut app);
    assert_eq!(
        app.compile.offer[0].cmd,
        "nu -c 'use build.nu; build deploy'"
    );
    assert!(app.compile.offer[0].needs);
    assert_eq!(app.compile.offer[0].why, "Ships it.");
    assert_eq!(app.compile.offer[0].detail.len(), 4);
    // `<CR>` on it: the prompt, the caret before the closing quote.
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(!app.compile.running(), "not run bare");
    d.keys(&mut app, "box");
    d.key(&mut app, "enter", KeyMods::default());
    for _ in 0..500 {
        d.frame(&mut app);
        if !app.compile.running() && app.compile.buffer().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let text = app.ed.buffers[app.compile.buffer().expect("it ran")].text();
    assert!(
        text.contains("$ nu -c 'use build.nu; build deploy box'") && text.contains("to box"),
        "{text}"
    );
    assert_eq!(app.compile.cwd().as_deref(), Some(dir.as_path()));
    std::fs::remove_dir_all(&dir).ok();
}

/// `<C-c>` in `*compile*` stops the compile — the shell and what it
/// started, a grandchild holding the output open included — and once
/// it is done the key is `normal`'s again.
#[cfg(unix)]
#[test]
fn ctrl_c_in_the_compile_buffer_kills_the_compile() {
    let dir = std::env::temp_dir().join(format!("kawoosh-compile-kill-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    std::fs::write(dir.join("a.rs"), "one\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("a.rs"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let code = app.layout.focused();
    // Elsewhere, and with nothing running, `<C-c>` is not the compile's.
    d.press(&mut app, "<C-c>");
    assert_ne!(app.ed.message, "nothing compiling");
    // `sleep` under a second shell, so killing the first alone would
    // leave the pipes open for its thirty seconds.
    ex(
        &mut d,
        &mut app,
        "compile echo started; sh -c 'sleep 30'; echo late",
    );
    let started = |app: &Kawoosh| {
        app.compile
            .buffer()
            .is_some_and(|b| app.ed.buffers[b].text().contains("\nstarted\n"))
    };
    for _ in 0..300 {
        d.frame(&mut app);
        if started(&app) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        app.compile.running() && started(&app),
        "{}",
        app.ed.buffers[app.compile.buffer().unwrap()].text()
    );
    // The keys went to `*compile*`; back in the code pane, `<C-c>` is
    // still `normal`'s.
    let pane = app.layout.focused();
    assert_ne!(pane, code);
    app.layout.focus(code);
    d.press(&mut app, "<C-c>");
    assert!(app.compile.running());
    let buffer = app.compile.buffer().unwrap();
    assert!(
        matches!(app.layout.content(pane), Some(Content::Editor(v)) if app.ed.views[v].buffer == buffer)
    );
    app.layout.focus(pane);
    d.press(&mut app, "<C-c>");
    let t0 = std::time::Instant::now();
    while app.compile.running() && t0.elapsed() < std::time::Duration::from_secs(5) {
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.compile.running(), "still running after the kill");
    let text = app.ed.buffers[buffer].text();
    assert!(
        text.contains("[killed after ") && !text.contains("\nlate"),
        "{text}"
    );
    // Done: the key is `normal`'s again, and `:compile kill` says so.
    d.press(&mut app, "<C-c>");
    assert!(
        !app.ed.message.contains("compile kill"),
        "{}",
        app.ed.message
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dash_opens_the_files_directory_and_can_move_the_cwd() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dash-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let file = dir.join("inner/f.txt");
    std::fs::write(&file, "x").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&file);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    d.keys(&mut app, "-");
    let name = app.ed.buffer_of(app.focused_view().unwrap()).name.clone();
    assert_eq!(name, format!("dir: {}", dir.join("inner").display()));
    assert_eq!(d.line_rows(), ["../", "f.txt"]);
    d.keys(&mut app, "-");
    assert!(d.line_rows().contains(&"inner/".to_string()));
    // `~` moves the working directory to the listing.
    d.keys(&mut app, "~");
    assert_eq!(app.cwd, dir);
    // And a terminal opened now starts there (by the directory's own
    // name: an MSYS shell on Windows spells the temp directory `/tmp`).
    #[cfg(windows)]
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.shell",
        kawoosh_editor::Setting::Str("cmd.exe".into()),
    );
    let command = if cfg!(windows) {
        "term cd & ping -n 2 127.0.0.1 > nul"
    } else {
        "term pwd; sleep 1"
    };
    ex(&mut d, &mut app, command);
    let t = app.term_of_focused().unwrap();
    let there = dir.file_name().unwrap().to_string_lossy().into_owned();
    let mut seen = String::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        d.frame(&mut app);
        // The terminal is a column of its own (pane-placement.md), half
        // the window: a long path wraps, so the first rows are read
        // together; a command that ended took its pane and its entry.
        let Some(term) = app.terms.map.get(&t) else {
            // The pane exists before its project environment is ready.
            if app.term_of_focused() != Some(t) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        };
        seen = (0..4)
            .map(|r| term.row_text(r))
            .collect::<Vec<_>>()
            .join("");
        if seen.contains(&there) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(seen.contains(&there), "expected {there:?}, got {seen:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dash_lands_on_the_entry_it_came_from_and_reuses_the_listing() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirfrom-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("inner/a.txt"), "1\n2\n3\n").unwrap();
    std::fs::write(dir.join("inner/b.txt"), "x").unwrap();
    std::fs::write(dir.join("z.txt"), "x").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("inner/b.txt"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let buffers = |app: &Kawoosh| app.ed.buffers.len();
    let line = |app: &Kawoosh| {
        let v = app.focused_view().unwrap();
        app.ed
            .buffer_of(v)
            .line_of(app.ed.views[v].sels.primary().head)
    };
    // From b.txt: the listing of inner, the caret on b.txt.
    d.keys(&mut app, "-");
    assert_eq!(d.line_rows(), ["../", "a.txt", "b.txt"]);
    assert_eq!(line(&app), 2, "on b.txt");
    let n = buffers(&app);
    // Up: the caret on inner/, and no second listing buffer.
    d.keys(&mut app, "-");
    assert_eq!(d.line_rows(), ["../", "inner/", "z.txt"]);
    assert_eq!(line(&app), 1, "on inner/");
    assert_eq!(buffers(&app), n, "the listing buffer was reused");
    // Down into inner, up again through `../`: the same.
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(line(&app), 0);
    d.keys(&mut app, "gg");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(line(&app), 1, "on inner/ again");
    assert_eq!(buffers(&app), n);
    // Into a.txt, down to its third line, `-` and back: the caret is
    // where it was left, and the file buffer was not opened twice.
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(line(&app), 0, "a fresh listing starts at its top");
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    d.keys(&mut app, "jj");
    assert_eq!(line(&app), 2);
    let n = buffers(&app);
    d.keys(&mut app, "-");
    assert_eq!(line(&app), 1, "on a.txt");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .path
            .as_ref()
            .unwrap()
            .ends_with("a.txt")
    );
    assert_eq!(line(&app), 2, "back on the third line");
    assert_eq!(buffers(&app), n);
    // `~` is the home in a path given to :dir.
    ex(&mut d, &mut app, "dir ~");
    let name = app.ed.buffer_of(app.focused_view().unwrap()).name.clone();
    assert_eq!(
        name,
        format!("dir: {}", kawoosh_systems::fs::home().unwrap().display())
    );
    ex(&mut d, &mut app, "dir ~/definitely-not-a-directory-here");
    assert_eq!(
        app.ed.message,
        format!(
            "not a directory: {}",
            kawoosh_systems::fs::home()
                .unwrap()
                .join("definitely-not-a-directory-here")
                .display()
        )
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The design check for `kawoosh.command`'s spec: dir's `dir cd` says
/// `when = { "language:dir" }`, so off a listing `:dir cd` runs
/// nothing and the message is the engine's reason, `kawoosh.can` is
/// that reason, and in a listing both are clear; `:dir?` is the query
/// form; `kawoosh.commands()` lists the spec as it was given; a
/// plugin's own fact through `kawoosh.fact` gates a command the same
/// way; and a Lua command with no word for `!` is refused before it
/// runs, while one with a word sees `ctx.bang`.
#[test]
fn a_lua_command_is_gated_questioned_and_banged_by_its_spec() {
    let dir = std::env::temp_dir().join(format!("kawoosh-when-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let file = dir.join("inner/f.txt");
    std::fs::write(&file, "x").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&file);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let cwd = app.cwd.clone();

    // Off a listing: refused with the reason, nothing moved.
    ex(&mut d, &mut app, "dir cd");
    assert_eq!(app.cwd, cwd);
    assert_eq!(app.ed.message, "dir cd: only in a dir buffer");
    ex(&mut d, &mut app, "dir?");
    assert_eq!(app.ed.message, "no listing here");
    app.run_lua_source(
        "t",
        r#"
        assert(kawoosh.can("dir cd") == "dir cd: only in a dir buffer", tostring(kawoosh.can("dir cd")))
        assert(kawoosh.can("dir") == true)
        local found
        for _, c in ipairs(kawoosh.commands()) do
          if c.name == "dir cd" then found = c end
        end
        assert(found, "dir cd is listed")
        assert(found.when[1] == "language:dir", found.when[1])
        assert(found.doc ~= "", "documented")
        for _, c in ipairs(kawoosh.commands()) do
          if c.name == "dir" then
            assert(c.query == "say which directory is listed", tostring(c.query))
            assert(c.args[1] == "path")
          end
          if c.name == "quit" then assert(c.aliases[1] == "q" and c.bang) end
        end
        kawoosh.echo("checked")
        "#,
    );
    assert_eq!(app.ed.message, "checked");

    // `<CR>` off a listing is `goto_location`, the older binding with
    // a `when` of its own that the gated `dir_enter` falls through to:
    // on a `path:line` it opens the file; `dir_enter` itself is refused.
    app.run_lua_source(
        "t",
        r#"assert(kawoosh.can("dir_enter") == "dir_enter: only in a dir buffer")"#,
    );
    ex(&mut d, &mut app, "enew");
    d.keys(&mut app, &format!("i{}:1", file.display()));
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "0");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .path
            .as_deref(),
        Some(file.as_path()),
        "{}",
        app.ed.message
    );

    // In a listing: clear, `<CR>` opens the entry, and the working
    // directory follows `~`.
    d.keys(&mut app, "-");
    ex(&mut d, &mut app, "dir?");
    assert_eq!(
        app.ed.message,
        format!("dir: {}", dir.join("inner").display())
    );
    app.run_lua_source("t", r#"assert(kawoosh.can("dir cd") == true)"#);
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .path
            .as_deref(),
        Some(file.as_path())
    );
    d.keys(&mut app, "-");
    d.keys(&mut app, "~");
    assert_eq!(app.cwd, dir.join("inner"));

    // A plugin's own fact, and the forms.
    app.run_lua_source(
        "t",
        r#"
        kawoosh.command("ready", function() kawoosh.echo("ran") end, { when = { "plug:ready" } })
        kawoosh.command("plain", function(ctx) kawoosh.echo("plain " .. ctx.form) end)
        kawoosh.command("force", function(ctx)
          kawoosh.echo("force " .. ctx.form .. " " .. tostring(ctx.bang))
        end, { bang = "harder", aliases = { "fo" } })
        "#,
    );
    ex(&mut d, &mut app, "ready");
    assert_eq!(app.ed.message, "ready: only where plug:ready holds");
    app.run_lua_source("t", r#"kawoosh.fact("plug:ready")"#);
    ex(&mut d, &mut app, "ready");
    assert_eq!(app.ed.message, "ran");
    app.run_lua_source("t", r#"kawoosh.fact("plug:ready", false)"#);
    ex(&mut d, &mut app, "ready");
    assert_eq!(app.ed.message, "ready: only where plug:ready holds");
    ex(&mut d, &mut app, "plain!");
    assert_eq!(app.ed.message, "plain takes no !");
    ex(&mut d, &mut app, "plain");
    assert_eq!(app.ed.message, "plain run");
    ex(&mut d, &mut app, "fo!");
    assert_eq!(app.ed.message, "force bang true");
    // The shell's own: `:pwd!` is refused, `:cd?` answers.
    ex(&mut d, &mut app, "pwd!");
    assert_eq!(app.ed.message, "pwd takes no !");
    ex(&mut d, &mut app, "cd?");
    assert_eq!(app.ed.message, dir.join("inner").display().to_string());
    std::fs::remove_dir_all(&dir).ok();
}

/// A Lua view's `ctx.field`: a one-line input that is the editor's
/// field (kui.md Decision 12) drawn by `boot.lua` from the engine's
/// data. A click on it takes the keys; typing lands in the field and
/// the view reads it back with `ctx.field_text`; `<Esc>` is normal mode
/// over the line — motions and operators work, the status says so —
/// and `<Esc>` again hands the keys back to the view; a plugin can bind
/// its own keys on the field (`when field:lua:<view>/<name>`) and set
/// its line (`kawoosh.field_set`).
#[test]
fn a_lua_view_has_fields_with_modes() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        submitted = nil
        kawoosh.view("finder", function(ctx)
          return column { pad = 8, gap = 4,
            ctx.field { name = "q", placeholder = "find a thing" },
            text("typed: " .. ctx.field_text("q")),
          }
        end, function(ev)
          if ev.kind == "key" and ev.key == "q" then kawoosh.cmd("close") end
          if ev.kind == "key" and ev.key == "i" then kawoosh.field_focus("finder", "q") end
        end)
        kawoosh.command("finder submit", function()
          submitted = kawoosh.field_text("finder", "q")
        end, { when = { "field:lua:finder/q" } })
        kawoosh.map("i", "<CR>", "finder submit", { when = { "field:lua:finder/q" } })
        "#,
    );
    d.frame(&mut app);
    // Focused before it is ever drawn: the field opens for it.
    app.run_lua_source("t", r#"kawoosh.field_focus("finder", "q")"#);
    d.frame(&mut app);
    assert!(
        app.ed.find_field("lua:finder/q").is_some(),
        "opened by the focus"
    );
    app.run_lua_source("t", r#"kawoosh.field_focus("finder", nil)"#);
    d.frame(&mut app);
    ex(&mut d, &mut app, "view finder");
    d.frame(&mut app);
    d.frame(&mut app);
    let texts = |d: &Drive| -> Vec<String> {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.text.clone())
            .collect()
    };
    assert!(
        texts(&d).contains(&"find a thing".to_string()),
        "the placeholder: {:?}",
        texts(&d)
    );
    assert!(texts(&d).contains(&"typed: ".to_string()));
    // The view's own keys still reach its handler: `i` focuses the field.
    d.keys(&mut app, "i");
    d.frame(&mut app);
    let field = app.ed.find_field("lua:finder/q").expect("the field opened");
    assert_eq!(app.ed.mode(field), kawoosh_editor::Mode::Insert);
    d.keys(&mut app, "hello world");
    d.frame(&mut app);
    assert!(
        texts(&d).contains(&"typed: hello world".to_string()),
        "{:?}",
        texts(&d)
    );
    assert!(
        !texts(&d).contains(&"find a thing".to_string()),
        "no placeholder with text"
    );
    assert!(
        texts(&d).iter().any(|t| t == "INS"),
        "the field's mode in the status"
    );
    let bars = |d: &Drive| d.core.nodes().iter().filter(|n| n.rect.w == 2.0).count();
    assert_eq!(bars(&d), 1, "a bar caret in insert mode, and only there");
    // Normal mode over the line: `b` then `ciw`.
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(app.ed.mode(field), kawoosh_editor::Mode::Normal);
    assert!(texts(&d).iter().any(|t| t == "NOR"));
    assert_eq!(bars(&d), 0, "a block in normal mode, no bar");
    d.keys(&mut app, "bciwthere");
    d.frame(&mut app);
    assert!(
        texts(&d).contains(&"typed: hello there".to_string()),
        "{:?}",
        texts(&d)
    );
    // The plugin's own binding on the field.
    d.key(&mut app, "enter", KeyMods::default());
    app.run_lua_source(
        "t",
        r#"assert(submitted == "hello there", tostring(submitted))"#,
    );
    // `<Esc><Esc>`: back to the view, whose `q` closes the pane.
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert!(
        app.lua_field_focused("finder").is_none(),
        "the keys are the view's again"
    );
    assert!(
        texts(&d).contains(&"typed: hello there".to_string()),
        "the line stays"
    );
    // `kawoosh.field_set` from Lua, and a click on the field focuses it.
    app.run_lua_source("t", r#"kawoosh.field_set("finder", "q", "set from lua")"#);
    d.frame(&mut app);
    assert!(
        texts(&d).contains(&"typed: set from lua".to_string()),
        "{:?}",
        texts(&d)
    );
    settle(&mut d, &mut app);
    let key = d
        .core
        .key_of("field:lua:finder/q")
        .expect("the field's row");
    let rect = d.core.nodes().iter().find(|n| n.key == key).unwrap().rect;
    d.click(&mut app, rect.x + 4.0, rect.y + rect.h / 2.0);
    d.frame(&mut app);
    assert!(
        app.lua_field_focused("finder").is_some(),
        "a click takes the keys"
    );
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "q");
    assert_eq!(app.layout.visible_panes().len(), 1, "q closed the pane");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A field keeps the keys of its view, not of the window: with the
/// keyboard on another pane, a view's field that had them draws no
/// caret, so one caret is on the screen — and it is back with the pane.
#[test]
fn a_lua_field_shows_no_caret_off_the_focused_pane() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.view("finder", function(ctx)
          return column { pad = 8, gap = 4,
            ctx.field { name = "q", placeholder = "find a thing" },
            text("typed: " .. ctx.field_text("q")),
          }
        end, function(ev) end)
        "#,
    );
    d.frame(&mut app);
    let editor = app.layout.focused();
    ex(&mut d, &mut app, "view finder");
    d.frame(&mut app);
    let finder = app
        .layout
        .visible_panes()
        .into_iter()
        .find(|p| matches!(app.layout.content(*p), Some(Content::Lua(_))))
        .expect("the finder's pane");
    app.layout.focus(finder);
    app.run_lua_source("t", r#"kawoosh.field_focus("finder", "q")"#);
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.keys(&mut app, "abc");
    d.frame(&mut app);
    let bars = |d: &Drive| d.core.nodes().iter().filter(|n| n.rect.w == 2.0).count();
    assert_eq!(bars(&d), 1, "the field's bar while its pane has the keys");
    app.layout.focus(editor);
    d.frame(&mut app);
    assert!(
        app.lua_field_focused("finder").is_some(),
        "still the view's"
    );
    assert_eq!(bars(&d), 0, "no caret in a pane without the keyboard");
    app.layout.focus(finder);
    d.frame(&mut app);
    assert_eq!(bars(&d), 1, "back with the pane");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A click inside a Lua view in a pane without the keyboard — on its
/// field, or on a node with its own `on_click` — focuses that pane: the
/// field's caret and the keys go together.
#[test]
fn a_click_in_a_lua_view_focuses_its_pane() {
    let mut d = Drive::new(1400.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        pressed = 0
        kawoosh.view("finder", function(ctx)
          return column { pad = 8, gap = 4,
            ctx.field { name = "q", placeholder = "find a thing" },
            row { key = "press", on_click = { kind = "press" }, text("press me") },
          }
        end, function(ev)
          if ev.kind == "press" then pressed = pressed + 1 end
        end)
        "#,
    );
    d.frame(&mut app);
    let editor = app.layout.focused();
    let text_view = app.focused_view().unwrap();
    // Below the editor, in its column: both on screen whichever is
    // focused.
    app.run_lua_source("t", r#"kawoosh.view_open("finder", { below = true })"#);
    d.frame(&mut app);
    let finder = app
        .layout
        .visible_panes()
        .into_iter()
        .find(|p| matches!(app.layout.content(*p), Some(Content::Lua(_))))
        .expect("the finder's pane");
    let centre = |d: &mut Drive, label: &str| {
        let key = d.core.key_of(label).expect(label);
        let r = d.core.nodes().iter().find(|n| n.key == key).unwrap().rect;
        assert!(r.x + 4.0 < 1400.0, "{label} on screen: {r:?}");
        (r.x + 4.0, r.y + r.h / 2.0)
    };
    // The field.
    app.layout.focus(editor);
    settle(&mut d, &mut app);
    let (x, y) = centre(&mut d, "field:lua:finder/q");
    d.click(&mut app, x, y);
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), finder, "a click on the field");
    assert!(app.lua_field_focused("finder").is_some(), "and its keys");
    d.keys(&mut app, "ihi");
    d.frame(&mut app);
    app.run_lua_source(
        "t",
        r#"assert(kawoosh.field_text("finder", "q") == "hi", kawoosh.field_text("finder", "q"))"#,
    );
    assert_eq!(
        app.ed.buffer_of(text_view).text(),
        "hello\n",
        "nothing typed into the editor"
    );
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    // A node of the view's own.
    app.layout.focus(editor);
    settle(&mut d, &mut app);
    let (x, y) = centre(&mut d, "press");
    d.click(&mut app, x, y);
    d.frame(&mut app);
    app.run_lua_source("t", r#"assert(pressed == 1, tostring(pressed))"#);
    assert_eq!(app.layout.focused(), finder, "a click on a row of the view");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `kawoosh.language` (kui.md D13): a language of files alone names
/// them — one opened after, and one already open that nothing had
/// claimed — and a grammar that is not where it was said to be is a
/// warning under the `language` source, the language in regardless.
#[test]
fn a_language_from_lua_names_its_files_and_warns_of_a_missing_grammar() {
    let dir = std::env::temp_dir().join(format!("kawoosh-lua-lang-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let before = dir.join("early.zig");
    std::fs::write(&before, "const x = 1;\n").unwrap();
    let after = dir.join("late.zig");
    std::fs::write(&after, "const y = 2;\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.open(&before);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(&*app.ed.buffer_of(v).language, "text");
    app.run_lua_source(
        "init",
        &format!(
            r#"
            kawoosh.language("zig", {{ extensions = {{ "zig" }}, aliases = {{ "zg" }} }})
            kawoosh.language("nim", {{ extensions = {{ "nim" }}, path = [[{}/nowhere/nim]] }})
            "#,
            dir.display()
        ),
    );
    d.frame(&mut app);
    assert_eq!(
        &*app.ed.buffer_of(v).language,
        "zig",
        "an open file, claimed now"
    );
    assert!(app.languages.by_name("zg").is_some_and(|l| l.name == "zig"));
    assert!(!app.languages.has_grammar("zig"));
    app.open(&after);
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(&*app.ed.buffer_of(v).language, "zig");
    // The toast's own text: the drawn row ends the long path in an
    // ellipsis.
    let texts: Vec<&str> = app.notes.shown.iter().map(|s| s.text.as_str()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("no parser for nim") && t.contains("nowhere")),
        "{texts:?}"
    );
    assert!(
        d.corner_texts()
            .iter()
            .any(|t| t.contains("no parser for nim"))
    );
    assert!(
        app.languages.get("nim").is_some(),
        "in, without its grammar"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing's entries carry what they are past their lines
/// (`kawoosh.buf.annotate`): a file's size and its mtime, a directory's
/// mtime alone, none on `../` — drawn under `Role::None`, so the rows'
/// text is the names alone. An annotation follows its line: one typed
/// above moves it down, the line deleted takes it away, undo brings it
/// back. `<C-l>` reads the directory again with the caret on its entry,
/// refused while the listing has edits unless `!` drops them.
#[test]
fn a_listing_is_annotated_and_refreshed() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirmeta-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.join("b.txt"), vec![b'x'; 2048]).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt", "b.txt"]);
    let e = d.row_extras();
    assert_eq!(e[0], "", "nothing on ../");
    assert!(e[2].contains(" 5 B  20"), "{e:?}");
    assert!(e[3].contains(" 2.0 KB  20"), "{e:?}");
    let date = e[1].trim();
    assert!(
        date.len() == 16 && date.as_bytes()[4] == b'-' && date.as_bytes()[10] == b' ',
        "the mtime alone on a directory: {e:?}"
    );
    // A line typed above: the annotations move with their entries.
    d.keys(&mut app, "ggOnew.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["new.txt", "../", "sub/", "a.txt", "b.txt"]);
    let e = d.row_extras();
    assert!(e[3].contains(" 5 B"), "{e:?}");
    // The line typed above says what it is: new. The entry's line
    // deleted: its annotation is gone; the deletion undone, it is back
    // — the journal cannot tell an undo from a line typed where it
    // was, but a line of the entry's name that no entry owns is the
    // entry as it was, as the plan has it. Retyped whole, a line keeps
    // its annotation and says what it was.
    assert!(e[0].contains("← new"), "{e:?}");
    d.keys(&mut app, "jjjdd");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["new.txt", "../", "sub/", "b.txt"]);
    let e = d.row_extras();
    assert!(!e.iter().any(|x| x.contains(" 5 B")), "{e:?}");
    assert!(e[3].contains(" 2.0 KB"), "{e:?}");
    d.keys(&mut app, "u");
    d.frame(&mut app);
    let e = d.row_extras();
    assert!(e[3].contains(" 5 B"), "back: {e:?}");
    assert!(e[4].contains(" 2.0 KB"), "{e:?}");
    d.keys(&mut app, "ggjjjjccrenamed.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["new.txt", "../", "sub/", "a.txt", "renamed.txt"]
    );
    let e = d.row_extras();
    assert!(
        e[4].contains(" 2.0 KB") && e[4].ends_with("← was b.txt"),
        "{e:?}"
    );
    d.keys(&mut app, "u");
    // Refresh: asked with edits, kept on `Keep`; `!` drops them; a file
    // made behind the listing's back appears, the caret still on its
    // entry.
    d.keys(&mut app, "jjjj");
    d.press(&mut app, "<C-l>");
    d.frame(&mut app);
    assert!(
        d.confirm_texts()[0].starts_with("Drop the edits to "),
        "{:?}",
        d.confirm_texts()
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["new.txt", "../", "sub/", "a.txt", "b.txt"],
        "kept"
    );
    std::fs::write(dir.join("c.txt"), "").unwrap();
    ex(&mut d, &mut app, "dir refresh!");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt", "b.txt", "c.txt"]);
    let v = app.focused_view().unwrap();
    assert_eq!(
        app.ed
            .buffer_of(v)
            .line_of(app.ed.views[v].sels.primary().head),
        3,
        "on b.txt still"
    );
    assert!(!app.ed.buffer_of(v).modified);
    std::fs::remove_file(dir.join("c.txt")).unwrap();
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(app.ed.message, "");
    d.press(&mut app, "<C-l>");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt", "b.txt"]);
    assert_eq!(app.ed.message, "", "not refused");
    // The write's tracking follows the same identity: a line opened
    // above an entry is a create, not the entry renamed; an entry
    // deleted and undone is itself (a delete and a create of one name
    // are no change), and the one below it is not it.
    d.keys(&mut app, "ggjjOnew.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "jjddu");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["create new.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "dir refresh!");
    // The annotation keeps its place under a block caret past the
    // line's end (`$` then `l`, or `A` and `<Esc>` at the end).
    let extra_x = |d: &Drive| -> Vec<f32> {
        let nodes = d.core.nodes();
        nodes
            .iter()
            .filter(|n| n.role == Some(kui_native::Role::None))
            .flat_map(|n| {
                nodes
                    .iter()
                    .filter(move |c| c.parent == Some(n.key) && c.text.is_some())
                    .map(|c| c.rect.x)
            })
            .collect()
    };
    d.keys(&mut app, "gg");
    d.keys(&mut app, "jj");
    d.frame(&mut app);
    let at_start = extra_x(&d);
    d.keys(&mut app, "$l");
    d.frame(&mut app);
    assert_eq!(
        extra_x(&d),
        at_start,
        "the caret past the end shifts nothing"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A path argument's `%` is the view's file (`%:h` its directory,
/// `%:t` its name), resolved by the engine for every command that
/// declares a path — `:dir %` lists the file's directory with the
/// caret on it, `:cd %:h` moves there — and refused where there is no
/// file. `:dir FILE` lists the file's directory the same way.
#[test]
fn a_path_argument_knows_the_current_file() {
    let dir = std::env::temp_dir().join(format!("kawoosh-pct-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("inner/a.txt"), "1").unwrap();
    std::fs::write(dir.join("inner/f.txt"), "x").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("inner/f.txt"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let line = |app: &Kawoosh| {
        let v = app.focused_view().unwrap();
        app.ed
            .buffer_of(v)
            .line_of(app.ed.views[v].sels.primary().head)
    };
    ex(&mut d, &mut app, "dir %");
    assert_eq!(d.line_rows(), ["../", "a.txt", "f.txt"]);
    assert_eq!(line(&app), 2, "on the file");
    ex(&mut d, &mut app, "dir %");
    assert_eq!(app.ed.message, "no file for %", "a listing is not a file");
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    ex(&mut d, &mut app, "cd %:h");
    assert_eq!(app.cwd, dir.join("inner"));
    ex(&mut d, &mut app, "dir %:h");
    assert_eq!(d.line_rows(), ["../", "a.txt", "f.txt"]);
    assert_eq!(line(&app), 0);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("inner/f.txt").display()),
    );
    assert_eq!(line(&app), 2, "a file's path lists its directory, on it");
    std::fs::remove_dir_all(&dir).ok();
}

/// `<C-p>` in a listing opens a preview beside it — the keyboard stays
/// in the listing — showing the entry under the caret: its path, its
/// size and mtime, its first lines; `j` moves it to the next entry, a
/// directory shows its names; `<C-p>` again closes it, and `q` in the
/// preview pane does too.
#[test]
fn a_listing_previews_the_entry_under_the_caret() {
    let dir = std::env::temp_dir().join(format!("kawoosh-preview-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("sub/inside.txt"), "").unwrap();
    std::fs::write(dir.join("a.txt"), "alpha\nbeta\n").unwrap();
    std::fs::write(dir.join("b.txt"), "gamma\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    // This one reads its directories on the io thread, as the app does.
    app.jobs_inline = false;
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    // Read on the io thread: a fast one may be back before this looks,
    // so the unread scratch is not asserted.
    app.wait_for_jobs();
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt", "b.txt"]);
    d.keys(&mut app, "jj");
    d.press(&mut app, "<C-p>");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(app.layout.visible_panes().len(), 2, "a preview pane");
    assert!(
        matches!(app.layout.focused_content(), Some(Content::Editor(_))),
        "the keyboard stays in the listing"
    );
    let texts = |d: &Drive| -> Vec<String> {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.text.clone())
            .collect()
    };
    // The node listing cuts a long text: the path's start is enough.
    let t = texts(&d);
    let path = dir.join("a.txt").display().to_string();
    assert!(
        t.iter().any(|s| s.starts_with(&path[..path.len().min(40)])),
        "{t:?}"
    );
    assert!(t.iter().any(|s| s.starts_with("11 B")), "{t:?}");
    assert!(t.contains(&"alpha".to_string()) && t.contains(&"beta".to_string()));
    d.keys(&mut app, "j");
    d.frame(&mut app);
    let t = texts(&d);
    assert!(
        t.contains(&"gamma".to_string()) && !t.contains(&"alpha".to_string()),
        "{t:?}"
    );
    d.keys(&mut app, "gg");
    d.keys(&mut app, "j");
    d.frame(&mut app);
    let t = texts(&d);
    assert!(
        t.iter().any(|s| s.starts_with("directory")) && t.contains(&"reading…".to_string()),
        "{t:?}"
    );
    app.wait_for_jobs();
    d.frame(&mut app);
    let t = texts(&d);
    assert!(
        t.contains(&"inside.txt".to_string()) && !t.contains(&"reading…".to_string()),
        "{t:?}"
    );
    d.press(&mut app, "<C-p>");
    d.frame(&mut app);
    assert_eq!(app.layout.visible_panes().len(), 1, "closed again");
    d.press(&mut app, "<C-p>");
    d.frame(&mut app);
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Lua(_))
    ));
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert_eq!(app.layout.visible_panes().len(), 1, "q closed it");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// `kawoosh.confirm`: one modal float with the keys — `<CR>` takes the
/// default, a digit its action, `h`/`l` move, a click on a button
/// answers, a press outside dismisses with none — and the editor under
/// it gets no key until it is answered.
#[test]
fn a_plugin_asks_with_a_confirm() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        answered = "none"
        function ask()
          kawoosh.confirm {
            title = "Really?",
            lines = { "one", "two" },
            actions = {
              { label = "Yes", run = function() answered = "yes" end },
              { label = "No", run = function() answered = "no" end },
            },
            default = 2,
          }
        end
        kawoosh.command("ask", ask)
        "#,
    );
    d.frame(&mut app);
    let answered = |app: &mut Kawoosh| {
        app.run_lua_source("t", "kawoosh.echo(answered)");
        app.ed.message.clone()
    };
    ex(&mut d, &mut app, "ask");
    d.frame(&mut app);
    assert!(
        app.confirm.is_some(),
        "{} / {:?}",
        app.ed.message,
        app.ed.buffer_of(app.focused_view().unwrap()).text()
    );
    assert_eq!(d.confirm_texts(), ["Really?", "one", "two", "Yes", "No"]);
    // Keys under it do not reach the buffer.
    d.keys(&mut app, "x");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "hello\n"
    );
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(answered(&mut app), "no", "the default");
    assert!(app.confirm.is_none());
    ex(&mut d, &mut app, "ask");
    d.keys(&mut app, "1");
    assert_eq!(answered(&mut app), "yes");
    ex(&mut d, &mut app, "ask");
    d.keys(&mut app, "h");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(answered(&mut app), "yes", "moved to the first");
    // A click on a button.
    app.run_lua_source("t", "answered = 'none'");
    ex(&mut d, &mut app, "ask");
    d.frame(&mut app);
    let no = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some("No"))
        .expect("the button");
    d.click(
        &mut app,
        no.rect.x + no.rect.w / 2.0,
        no.rect.y + no.rect.h / 2.0,
    );
    assert_eq!(answered(&mut app), "no");
    // A press outside: dismissed, nothing ran.
    app.run_lua_source("t", "answered = 'none'");
    ex(&mut d, &mut app, "ask");
    d.frame(&mut app);
    d.click(&mut app, 30.0, 60.0);
    d.frame(&mut app);
    assert!(app.confirm.is_none(), "dismissed");
    assert_eq!(answered(&mut app), "none");
    d.keys(&mut app, "x");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "ello\n",
        "the keys are the editor's again"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A listing split into two panes (`<C-w>v`) has a caret in each, and
/// `<CR>` and `-` in one act on that pane's line and move that pane
/// alone: the snapshot Lua reads gives a buffer the focused view's
/// selections, not the first view's on it.
#[test]
fn a_split_listing_moves_on_alone() {
    let dir = std::env::temp_dir().join(format!("kawoosh-splitdir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("sub/f.txt"), "x").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    let names = |app: &Kawoosh| -> Vec<String> {
        app.layout
            .visible_panes()
            .into_iter()
            .map(|p| match app.layout.content(p) {
                Some(Content::Editor(v)) => app.ed.buffer_of(v).name.clone(),
                _ => String::new(),
            })
            .collect()
    };
    let top = format!("dir: {}", dir.display());
    let sub = format!("dir: {}", dir.join("sub").display());
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "v");
    // The new pane asks; `<CR>` is the same listing, vim's split.
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(names(&app), [top.clone(), top.clone()]);
    // The left pane's caret stays on `../`; the right pane's goes to
    // `sub/` and enters it.
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(names(&app), [top.clone(), sub.clone()]);
    d.keys(&mut app, "-");
    assert_eq!(
        names(&app),
        [top.clone(), top.clone()],
        "back up, on the same buffer"
    );
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(names(&app), [top.clone(), sub.clone()]);
    // And from the left pane, with the right one in `sub`: `<CR>` on
    // `../` in the left goes up in the left alone.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(
        names(&app),
        [
            format!("dir: {}", dir.parent().unwrap().display()),
            sub.clone()
        ]
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// `<C-w>/` (`:dir here`) lists the directory the pane in front is
/// on in a pane beside: a listing's own, a file's — the pane in front
/// left as it was, the new one a listing that moves on alone.
#[test]
fn a_directory_here_is_listed_beside() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirhere-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("sub/f.txt"), "x").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    let names = |app: &Kawoosh| -> Vec<String> {
        app.layout
            .visible_panes()
            .into_iter()
            .map(|p| match app.layout.content(p) {
                Some(Content::Editor(v)) => app.ed.buffer_of(v).name.clone(),
                _ => String::new(),
            })
            .collect()
    };
    let top = format!("dir: {}", dir.display());
    let sub = format!("dir: {}", dir.join("sub").display());

    // From a file: its directory beside, the file still in front.
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("sub/f.txt").display()),
    );
    d.press(&mut app, "<C-w>/");
    assert_eq!(names(&app), ["f.txt".to_string(), sub.clone()]);
    let listing = app.layout.focused();
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).name,
        sub,
        "the keyboard on the listing"
    );
    ex(&mut d, &mut app, "only");

    // From a listing: the same listing beside, one buffer a directory;
    // a move in the new pane leaves the first where it was.
    assert_eq!(app.layout.focused(), listing);
    d.press(&mut app, "<C-w>/");
    assert_eq!(names(&app), [sub.clone(), sub.clone()]);
    d.keys(&mut app, "gg");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(
        names(&app),
        [sub.clone(), top.clone()],
        "up in the new pane alone"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// `<C-w>/` from a file whose directory is not there — a new file's not
/// made yet, or one deleted under it — lists the closest parent that
/// is, and says so (dir.md Decision 4).
#[test]
fn a_directory_here_that_is_gone_lists_its_closest_parent() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirgone-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("old")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("old/f.txt"), "x").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    let listed = |app: &Kawoosh| app.ed.buffer_of(app.focused_view().unwrap()).name.clone();
    let top = format!("dir: {}", dir.display());
    let said = |app: &Kawoosh| {
        app.notes
            .shown
            .iter()
            .any(|s| s.text.contains("is not there"))
    };

    // A new file two directories deep that are not made yet.
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("new/deeper/g.txt").display()),
    );
    d.press(&mut app, "<C-w>/");
    assert_eq!(listed(&app), top, "the closest directory that is there");
    assert!(said(&app), "the user told");
    ex(&mut d, &mut app, "only");

    // A file whose directory went away under it.
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("old/f.txt").display()),
    );
    std::fs::remove_dir_all(dir.join("old")).unwrap();
    d.press(&mut app, "<C-w>/");
    assert_eq!(listed(&app), top);
    std::fs::remove_dir_all(&dir).ok();
}

/// A line yanked in one listing and pasted in another is that entry
/// copied — a file, or a directory with everything in it — from the
/// listing that still has it, which need not have changes of its own;
/// beside a move in the same write. The copy never writes over a file
/// that is there.
#[test]
fn a_yanked_line_pasted_into_another_listing_is_a_copy() {
    let dir = std::env::temp_dir().join(format!("kawoosh-copy-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b/sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/a1.txt"), "alpha").unwrap();
    std::fs::write(dir.join("b/b1.txt"), "beta").unwrap();
    std::fs::write(dir.join("b/sub/inner.txt"), "inner").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b").display()),
    );
    assert_eq!(d.line_rows(), ["../", "a1.txt", "../", "sub/", "b1.txt"]);
    // `yy` on b1.txt and on sub/, pasted into a; a1.txt moved to b.
    d.keys(&mut app, "jyy");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "jp");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "jyy");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "p");
    d.keys(&mut app, "ggjdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "Gp");
    assert_eq!(
        d.line_rows(),
        ["../", "sub/", "b1.txt", "../", "sub/", "b1.txt", "a1.txt"],
        "{:?}",
        d.line_rows()
    );
    // Before the write, each pasted line says where it comes from.
    d.frame(&mut app);
    let e: Vec<String> = d.row_extras();
    assert!(e[1].ends_with("← copy from ../b/"), "{e:?}");
    assert!(e[2].ends_with("← copy from ../b/"), "{e:?}");
    assert!(e[6].ends_with("← move from ../a/"), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        d.confirm_texts(),
        [
            "3 change(s) in 2 directories?",
            "between them:",
            "  move a1.txt: a/ → b/",
            "  copy b1.txt: b/ → a/",
            "  copy sub/: b/ → a/",
            "Apply",
            "Cancel",
        ]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        std::fs::read_to_string(dir.join("a/b1.txt")).unwrap(),
        "beta"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("b/b1.txt")).unwrap(),
        "beta"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("a/sub/inner.txt")).unwrap(),
        "inner"
    );
    assert!(dir.join("b/sub/inner.txt").is_file());
    assert_eq!(
        std::fs::read_to_string(dir.join("b/a1.txt")).unwrap(),
        "alpha"
    );
    assert!(!dir.join("a/a1.txt").exists());
    assert_eq!(
        d.line_rows(),
        ["../", "sub/", "b1.txt", "../", "sub/", "a1.txt", "b1.txt"]
    );
    for (_, buf) in app.ed.buffers.iter() {
        assert!(!buf.modified, "{} written", buf.name);
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A line yanked in a listing is its entry wherever it is pasted, the
/// listing it was yanked in gone on to another directory meanwhile —
/// the buffer reused, its lines tracked anew — and however many times:
/// `FiraMono/` yanked in `a/fonts`, pasted in `b/fonts/FiraMono` (as
/// many lines as `a/fonts`, listed straight after) and then, by `-`
/// and `<CR>`, in `c/fonts`, all in one pane, is the directory copied
/// twice — never a new one, nor the entry on that line of the listing
/// that took the buffer over.
#[test]
fn a_line_yanked_before_its_listing_moved_on_is_still_its_entry() {
    let dir = std::env::temp_dir().join(format!("kawoosh-yankmove-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a/fonts/FiraMono")).unwrap();
    std::fs::create_dir_all(dir.join("b/fonts/FiraMono")).unwrap();
    std::fs::create_dir_all(dir.join("c/fonts")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/fonts/FiraMono/Regular.ttf"), "fira").unwrap();
    std::fs::write(dir.join("b/fonts/FiraMono/Old.ttf"), "old").unwrap();
    std::fs::write(dir.join("c/fonts/x.ttf"), "x").unwrap();
    std::fs::write(dir.join("c/fonts/y.ttf"), "y").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a/fonts").display()),
    );
    assert_eq!(d.line_rows(), ["../", "FiraMono/"]);
    let n = app.ed.buffers.len();
    d.keys(&mut app, "jyy");
    d.frame(&mut app);
    // Straight to b/fonts/FiraMono, in the same pane: the listing
    // buffer reused, `Old.ttf` on the line `FiraMono/` was on.
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b/fonts/FiraMono").display()),
    );
    assert_eq!(d.line_rows(), ["../", "Old.ttf"]);
    assert_eq!(app.ed.buffers.len(), n, "the listing buffer was reused");
    d.keys(&mut app, "Gp");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "Old.ttf", "FiraMono/"]);
    let e: Vec<String> = d.row_extras();
    assert!(e[2].contains("← copy from "), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..3],
        ["between them:", "  copy FiraMono/: fonts/ → FiraMono/"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        std::fs::read_to_string(dir.join("b/fonts/FiraMono/FiraMono/Regular.ttf")).unwrap(),
        "fira"
    );
    assert!(dir.join("b/fonts/FiraMono/Old.ttf").is_file());
    // Up and over to c/fonts by keys, the buffer reused again and
    // again: the same entry.
    d.keys(&mut app, "---");
    assert_eq!(d.line_rows(), ["../", "a/", "b/", "c/"]);
    d.keys(&mut app, "G");
    d.key(&mut app, "enter", KeyMods::default());
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(d.line_rows(), ["../", "x.ttf", "y.ttf"]);
    assert_eq!(app.ed.buffers.len(), n, "the listing buffer was reused");
    d.keys(&mut app, "Gp");
    d.frame(&mut app);
    let e: Vec<String> = d.row_extras();
    assert!(e[3].contains("← copy from "), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    // Two `fonts/`, so by their paths, which the confirm cuts.
    let c = d.confirm_texts();
    assert_eq!(c[1], "between them:");
    let root = dir.ancestors().last().unwrap().display().to_string();
    assert!(
        c[2].starts_with(&format!("  copy FiraMono/: {root}")),
        "{c:?}"
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        std::fs::read_to_string(dir.join("c/fonts/FiraMono/Regular.ttf")).unwrap(),
        "fira"
    );
    assert!(dir.join("a/fonts/FiraMono/Regular.ttf").is_file());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A line cut or yanked in one listing and pasted in another is that
/// entry, by the register's word on where its text came from: two
/// files of one name swapped between two listings are two moves, and
/// a pasted line renamed after is the entry moved under its new name;
/// each pasted line says so, with the entry's own size and date.
#[test]
fn a_pasted_line_is_its_entry_so_files_of_one_name_swap() {
    let dir = std::env::temp_dir().join(format!("kawoosh-ident-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/file.txt"), "from a").unwrap();
    std::fs::write(dir.join("b/file.txt"), "from b, longer").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b").display()),
    );
    // a's file.txt cut and pasted below b's; then b's own cut and pasted
    // into a.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "jdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "Gp");
    d.frame(&mut app);
    let e = d.row_extras();
    assert!(e[3].ends_with("← twice"), "{e:?} / {}", app.ed.message);
    d.keys(&mut app, "ggjdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "p");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "file.txt", "../", "file.txt"]);
    let e = d.row_extras();
    assert!(
        e[1].contains("14 B") && e[1].ends_with("← move from ../b/"),
        "{e:?}"
    );
    assert!(
        e[3].contains(" 6 B") && e[3].ends_with("← move from ../a/"),
        "{e:?}"
    );
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        d.confirm_texts(),
        [
            "2 change(s) in 2 directories?",
            "between them:",
            "  move file.txt: a/ → b/",
            "  move file.txt: b/ → a/",
            "Apply",
            "Cancel",
        ]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        (read("a/file.txt"), read("b/file.txt")),
        ("from b, longer".into(), "from a".into())
    );
    // Pasted and renamed: moved under the new name.
    d.keys(&mut app, "jdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "Gp");
    d.keys(&mut app, "ccrenamed.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    let e = d.row_extras();
    assert!(e[3].ends_with("← move from ../a/file.txt"), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        [
            "between them:",
            "  move file.txt: a/ → b/renamed.txt",
            "Apply",
            "Cancel"
        ]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(read("b/renamed.txt"), "from b, longer");
    assert!(!dir.join("a/file.txt").exists());
    assert_eq!(read("b/file.txt"), "from a");
    // Cut and pasted back in its own listing: the entry as it was, its
    // meta with it, and nothing to write.
    d.keys(&mut app, "ggjddp");
    d.frame(&mut app);
    assert_eq!(d.line_rows()[1..], ["../", "renamed.txt", "file.txt"]);
    let e = d.row_extras();
    assert!(e[3].contains(" 6 B") && !e[3].contains("←"), "{e:?}");
    ex(&mut d, &mut app, "w");
    assert_eq!(app.ed.message, "nothing to apply");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A file replaced by one copied in — its line cut, the other's pasted
/// under the same name — is put aside until the copy has arrived, and
/// then removed; when nothing arrives (the source gone behind the
/// listing's back), it stays, and the plan says so. Never a delete
/// after a failed copy.
#[test]
fn a_file_replaced_by_a_copy_is_kept_until_the_copy_arrives() {
    let dir = std::env::temp_dir().join(format!("kawoosh-replace-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/f.txt"), "from a").unwrap();
    std::fs::write(dir.join("b/f.txt"), "from b").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
    let replace = |d: &mut Drive, app: &mut Kawoosh| {
        ex(d, app, &format!("dir {}", dir.join("a").display()));
        ex(d, app, "vsplit");
        ex(d, app, &format!("dir {}", dir.join("b").display()));
        d.press(app, "<C-w>");
        d.keys(app, "h");
        d.keys(app, "jyy");
        d.press(app, "<C-w>");
        d.keys(app, "l");
        d.keys(app, "jpkdd");
        ex(d, app, "w");
        d.frame(app);
        assert!(!d.confirm_texts().is_empty(), "{}", app.ed.message);
        assert_eq!(
            &d.confirm_texts()[2..],
            [
                "  delete f.txt",
                "between them:",
                "  copy f.txt: a/ → b/",
                "Apply",
                "Cancel"
            ]
        );
    };
    replace(&mut d, &mut app);
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        (read("a/f.txt"), read("b/f.txt")),
        ("from a".into(), "from a".into())
    );
    let names = |p: &str| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir.join(p))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(names("b"), ["f.txt"], "nothing put aside is left");
    // The same, the source gone before Apply: b's file stays.
    std::fs::write(dir.join("b/f.txt"), "from b").unwrap();
    ex(&mut d, &mut app, "only");
    replace(&mut d, &mut app);
    std::fs::remove_file(dir.join("a/f.txt")).unwrap();
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(read("b/f.txt"), "from b");
    assert_eq!(names("b"), ["f.txt"]);
    assert!(
        app.notes
            .log
            .iter()
            .any(|e| e.text.contains("nothing came in its place")),
        "{:?}",
        app.notes.log.iter().map(|e| &e.text).collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// An entry cut and undone in a listing with no other edits — which
/// reads as it opened, and counts as unmodified — keeps its size and
/// date: the register says the line come back is the entry.
#[test]
fn an_entry_cut_and_undone_keeps_its_meta() {
    let dir = std::env::temp_dir().join(format!("kawoosh-ddu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.join("b.txt"), "be").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.frame(&mut app);
    assert!(d.row_extras()[1].contains(" 5 B"));
    d.keys(&mut app, "jddu");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "a.txt", "b.txt"]);
    assert!(!app.ed.buffer_of(app.focused_view().unwrap()).modified);
    let e = d.row_extras();
    assert!(e[1].contains(" 5 B") && e[2].contains(" 2 B"), "{e:?}");
    // And the same on the last line, in two frames.
    d.keys(&mut app, "jdd");
    d.frame(&mut app);
    d.keys(&mut app, "u");
    d.frame(&mut app);
    let e = d.row_extras();
    assert!(e[2].contains(" 2 B"), "{e:?}");
    // Renamed after, the entry come back is still the entry.
    d.keys(&mut app, "ccb2.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["rename b.txt → b2.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "escape", KeyMods::default());
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing's edits are kept: open a file from it and come back with
/// `-`, or go up and come down again, and the edits are there; `<C-l>`
/// asks before dropping them, with what they would have done, and
/// `Keep` keeps them; going up from a listing with edits leaves it in
/// its buffer rather than moving that buffer on.
#[test]
fn a_listings_edits_are_kept_until_written_or_dropped() {
    let dir = std::env::temp_dir().join(format!("kawoosh-keep-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("inner/a.txt"), "a").unwrap();
    std::fs::write(dir.join("inner/b.txt"), "b").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    let name = |app: &Kawoosh| app.ed.buffer_of(app.focused_view().unwrap()).name.clone();
    let inner = format!("dir: {}", dir.join("inner").display());
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("inner").display()),
    );
    d.keys(&mut app, "jdd");
    assert_eq!(d.line_rows(), ["../", "b.txt"]);
    // Into b.txt and back: the edit is there, the caret on b.txt.
    d.key(&mut app, "enter", KeyMods::default());
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).path.is_some());
    d.keys(&mut app, "-");
    assert_eq!(name(&app), inner);
    assert_eq!(d.line_rows(), ["../", "b.txt"]);
    let v = app.focused_view().unwrap();
    assert_eq!(
        app.ed
            .buffer_of(v)
            .line_of(app.ed.views[v].sels.primary().head),
        1
    );
    // Up and down again: the parent in a buffer of its own, the edited
    // listing kept and found again.
    let n = app.ed.buffers.len();
    d.keys(&mut app, "-");
    assert_eq!(name(&app), format!("dir: {}", dir.display()));
    assert_eq!(app.ed.buffers.len(), n + 1, "not moved on in place");
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(name(&app), inner);
    assert_eq!(d.line_rows(), ["../", "b.txt"]);
    assert!(app.ed.buffer_of(app.focused_view().unwrap()).modified);
    // <C-l> asks; Keep keeps; Drop drops.
    d.press(&mut app, "<C-l>");
    d.frame(&mut app);
    let t = d.confirm_texts();
    assert!(t[0].starts_with("Drop the edits to "), "{t:?}");
    assert_eq!(&t[1..], ["delete a.txt", "Drop", "Keep"]);
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "b.txt"], "kept");
    d.press(&mut app, "<C-l>");
    d.frame(&mut app);
    d.keys(&mut app, "1");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "a.txt", "b.txt"], "dropped");
    assert!(!app.ed.buffer_of(app.focused_view().unwrap()).modified);
    assert!(dir.join("inner/a.txt").is_file(), "nothing written");
    // `-` at the root of the tree says so where there are no drives;
    // on Windows it lists them.
    ex(&mut d, &mut app, "dir /");
    d.keys(&mut app, "-");
    #[cfg(not(windows))]
    assert!(
        app.ed.message == "at the root" || app.ed.message == "at the top",
        "{}",
        app.ed.message
    );
    #[cfg(windows)]
    {
        assert_eq!(name(&app), "dir: <drives>");
        assert!(
            d.line_rows().iter().any(|r| r == "C:\\"),
            "{:?}",
            d.line_rows()
        );
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// `,s` `,m` `,a` `,e` list a directory again by size, mtime, name or
/// type, the capitals reversed, directories first either way, the
/// order remembered for the directory; `,` off a listing still keeps
/// the primary selection.
#[test]
fn a_listing_sorts_with_yazis_keys() {
    let dir = std::env::temp_dir().join(format!("kawoosh-sort-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("d")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("b.md"), "bb").unwrap();
    std::fs::write(dir.join("a.txt"), "aaaa").unwrap();
    std::fs::write(dir.join("c.rs"), "c").unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    let older = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
    std::fs::File::options()
        .write(true)
        .open(dir.join("a.txt"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    std::fs::File::options()
        .write(true)
        .open(dir.join("c.rs"))
        .unwrap()
        .set_modified(older)
        .unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "x y");
    d.frame(&mut app);
    // Off a listing `m` marks (docs/design/marks.md): a scratch is no
    // file to mark, and says so.
    d.keys(&mut app, "ms");
    assert!(app.ed.pending.is_empty());
    assert_eq!(app.ed.message, "mark: this buffer is no file");
    assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).text(), "x y");
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    assert_eq!(d.line_rows(), ["../", "d/", "a.txt", "b.md", "c.rs"]);
    d.keys(&mut app, "ms");
    assert_eq!(
        d.line_rows(),
        ["../", "d/", "c.rs", "b.md", "a.txt"],
        "by size"
    );
    d.keys(&mut app, "mS");
    assert_eq!(
        d.line_rows(),
        ["../", "d/", "a.txt", "b.md", "c.rs"],
        "largest first"
    );
    d.keys(&mut app, "mm");
    assert_eq!(
        d.line_rows(),
        ["../", "d/", "c.rs", "a.txt", "b.md"],
        "oldest first"
    );
    d.keys(&mut app, "mM");
    assert_eq!(
        d.line_rows(),
        ["../", "d/", "b.md", "a.txt", "c.rs"],
        "newest first"
    );
    d.keys(&mut app, "me");
    assert_eq!(
        d.line_rows(),
        ["../", "d/", "b.md", "c.rs", "a.txt"],
        "by type"
    );
    d.keys(&mut app, "mA");
    assert_eq!(
        d.line_rows(),
        ["../", "d/", "c.rs", "b.md", "a.txt"],
        "z first"
    );
    // Remembered: away and back, the same order.
    d.keys(&mut app, "-");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    assert_eq!(d.line_rows(), ["../", "d/", "c.rs", "b.md", "a.txt"]);
    // With edits, a sort asks as <C-l> does.
    d.keys(&mut app, "Gdd");
    d.keys(&mut app, "ma");
    d.frame(&mut app);
    assert!(d.confirm_texts()[0].starts_with("Drop the edits to "));
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing's order is remembered per directory, and a directory with
/// none of its own takes the order chosen last anywhere — both past a
/// restart, kept in the state db (docs/design/dir.md Decision 2).
#[test]
fn a_listing_s_order_is_its_own_else_the_last_chosen_and_outlasts_a_restart() {
    let root = std::env::temp_dir().join(format!("kawoosh-sortkept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (d, files) in [
        ("a", vec![("a.txt", "aaa"), ("b.txt", "b")]),
        ("b", vec![("x.txt", "x"), ("y.txt", "yyy"), ("z.txt", "zz")]),
        ("c", vec![("p.txt", "p"), ("q.txt", "q")]),
    ] {
        std::fs::create_dir_all(root.join(d)).unwrap();
        for (f, text) in files {
            std::fs::write(root.join(d).join(f), text).unwrap();
        }
    }
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let db = root.join("state.db");
    let open = |d: &mut Drive, app: &mut Kawoosh, sub: &str| {
        ex(d, app, &format!("dir {}", root.join(sub).display()));
        d.line_rows()
    };
    {
        let mut d = Drive::new(900.0, 500.0);
        let mut app = app_with_lua(&mut d, "t", "");
        app.open_store(Some(&db));
        d.frame(&mut app);
        assert_eq!(
            open(&mut d, &mut app, "a"),
            ["../", "a.txt", "b.txt"],
            "by name at first"
        );
        d.keys(&mut app, "ms");
        assert_eq!(d.line_rows(), ["../", "b.txt", "a.txt"]);
        // `b` has no order of its own: the last chosen, by size.
        assert_eq!(
            open(&mut d, &mut app, "b"),
            ["../", "x.txt", "z.txt", "y.txt"]
        );
        d.keys(&mut app, "mA");
        assert_eq!(d.line_rows(), ["../", "z.txt", "y.txt", "x.txt"]);
        // `c` takes `b`'s, chosen last; `a` keeps its own.
        assert_eq!(open(&mut d, &mut app, "c"), ["../", "q.txt", "p.txt"]);
        assert_eq!(open(&mut d, &mut app, "a"), ["../", "b.txt", "a.txt"]);
        assert_eq!(d.warnings(), Vec::<String>::new());
    }
    // Another run on the same state db: the same orders.
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    app.open_store(Some(&db));
    d.frame(&mut app);
    assert_eq!(open(&mut d, &mut app, "a"), ["../", "b.txt", "a.txt"]);
    assert_eq!(open(&mut d, &mut app, "c"), ["../", "q.txt", "p.txt"]);
    assert_eq!(
        open(&mut d, &mut app, "b"),
        ["../", "z.txt", "y.txt", "x.txt"]
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&root).ok();
}

/// `:dir chmod MODE` and `:dir chown OWNER` (docs/design/dir.md
/// Decision 1) act on the entry under the caret, or every line a
/// visual selection covers — the entry the line tracks, so a line
/// renamed and not written is still its file — and `!` on everything
/// under a directory, a link there left alone. A mode that does not
/// read changes nothing; an owner that cannot be taken is an error
/// toast for that entry, the failure in the log. The preview says the
/// mode and the owner.
#[cfg(unix)]
#[test]
fn a_listing_sets_modes_and_owners_on_its_entries() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = std::env::temp_dir().join(format!("kawoosh-modes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    for f in ["a.sh", "b.txt", "sub/c.txt"] {
        std::fs::write(dir.join(f), f).unwrap();
    }
    std::os::unix::fs::symlink(dir.join("b.txt"), dir.join("sub/link")).unwrap();
    let set = |p: &str, m: u32| {
        std::fs::set_permissions(dir.join(p), std::fs::Permissions::from_mode(m)).unwrap()
    };
    let mode = |p: &str| std::fs::metadata(dir.join(p)).unwrap().permissions().mode() & 0o7777;
    for p in ["a.sh", "b.txt", "sub/c.txt"] {
        set(p, 0o644);
    }
    set("sub", 0o755);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    let said = |app: &Kawoosh, start: &str| -> bool {
        app.notes
            .shown
            .iter()
            .any(|s| s.text.starts_with(start) && s.source.as_deref() == Some("dir"))
    };
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    assert_eq!(d.line_rows(), ["../", "sub/", "a.sh", "b.txt"]);

    // The entry under the caret; the answer is its mode as `ls` has it.
    d.keys(&mut app, "jj");
    ex(&mut d, &mut app, "dir chmod u+x");
    assert_eq!(mode("a.sh"), 0o744, "{}", app.ed.message);
    assert!(said(&app, "a.sh: rwxr--r-- (744)"), "{:?}", app.notes.shown);
    // The preview says it too, and the owner.
    d.press(&mut app, "<C-p>");
    d.frame(&mut app);
    d.frame(&mut app);
    let me = std::fs::metadata(dir.join("a.sh")).unwrap();
    let user = kawoosh_systems::fs::user_name(me.uid()).unwrap_or(me.uid().to_string());
    let texts: Vec<String> = d
        .core
        .nodes()
        .iter()
        .filter_map(|n| n.text.clone())
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with(&format!("rwxr--r--  {user}:"))),
        "{texts:?}"
    );
    d.press(&mut app, "<C-p>");
    // A mode that does not read: said, nothing changed.
    ex(&mut d, &mut app, "dir chmod u+q");
    assert!(
        app.ed.message.starts_with("chmod: `u+q` is not a mode"),
        "{}",
        app.ed.message
    );
    assert_eq!(mode("a.sh"), 0o744);

    // Every line a visual selection covers.
    d.keys(&mut app, "Vj");
    ex(&mut d, &mut app, "dir chmod 600");
    assert_eq!((mode("a.sh"), mode("b.txt")), (0o600, 0o600));
    assert_eq!(
        app.ed.mode(app.focused_view().unwrap()),
        kawoosh_editor::Mode::Normal,
        "visual mode left"
    );
    assert!(said(&app, "chmod 600: 2 changed"), "{:?}", app.notes.shown);

    // A line renamed and not written is still its file; a line typed
    // in is nothing on disk yet.
    d.keys(&mut app, "Gciwrenamed");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(d.line_rows(), ["../", "sub/", "a.sh", "renamed.txt"]);
    ex(&mut d, &mut app, "dir chmod 640");
    assert_eq!(mode("b.txt"), 0o640);
    d.keys(&mut app, "onew.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "dir chmod 644");
    assert_eq!(
        app.ed.message,
        "not on disk until :w: write the new line first"
    );
    ex(&mut d, &mut app, "dir refresh!");
    assert_eq!(d.line_rows(), ["../", "sub/", "a.sh", "b.txt"]);

    // A directory alone, then with everything under it; the link under
    // it left alone, so b.txt, its target, keeps its 640.
    d.keys(&mut app, "ggj");
    ex(&mut d, &mut app, "dir chmod 750");
    assert_eq!((mode("sub"), mode("sub/c.txt")), (0o750, 0o644));
    ex(&mut d, &mut app, "dir chmod! go-rwx");
    assert_eq!(
        (mode("sub"), mode("sub/c.txt"), mode("b.txt")),
        (0o700, 0o600, 0o640)
    );
    assert!(
        said(&app, "chmod go-rwx: 2 changed"),
        "{:?}",
        app.notes.shown
    );

    // Owners: ours taken by number; root's refused, in a toast and the
    // log, the entry named.
    d.keys(&mut app, "j");
    ex(
        &mut d,
        &mut app,
        &format!("dir chown {}:{}", me.uid(), me.gid()),
    );
    assert!(
        said(&app, &format!("a.sh: {user}:")),
        "{:?}",
        app.notes.shown
    );
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        ex(&mut d, &mut app, "dir chown 0");
        let toast = app
            .notes
            .shown
            .iter()
            .find(|s| s.text.starts_with("1 of 1 failed: "))
            .unwrap_or_else(|| panic!("the failure toast: {:?}", app.notes.shown));
        assert!(toast.toast && toast.text.contains("a.sh"), "{toast:?}");
        assert!(
            app.notes
                .log
                .iter()
                .any(|e| e.text.starts_with("chown 0: ") && e.source.as_deref() == Some("dir")),
            "the failure in the log"
        );
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing comes back with a session: filled again where it was,
/// its entries known, writable.
#[test]
fn a_listing_comes_back_with_a_session() {
    let root = std::env::temp_dir().join(format!("kawoosh-dirsession-{}", std::process::id()));
    std::fs::create_dir_all(root.join("listed")).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let dir = root.join("listed");
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    let db = root.join("state.db");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "*scratch*", "");
    app.open_store(Some(&db));
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit);
    drop(app);

    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "*scratch*", "");
    app.open_store(Some(&db));
    assert!(app.restore_session());
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).name, format!("dir: {}", dir.display()));
    assert_eq!(d.line_rows(), ["../", "a.txt"]);
    assert!(d.row_extras()[1].contains('B'), "{:?}", d.row_extras());
    d.keys(&mut app, "jcca2.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["rename a.txt → a2.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(dir.join("a2.txt").is_file());
    std::fs::remove_dir_all(&root).ok();
}

/// A man page comes back with a session (man.md): kept by its name
/// (`open_scratch`'s `restore`), read again by the man plugin's
/// `on_restore` — read-only, rendered again, `:w` refused as before,
/// one buffer of its name. It came back a blank scratch: a
/// page has no `on_write`, so the session kept nothing of it.
#[test]
fn a_man_page_comes_back_with_a_session() {
    let root = std::env::temp_dir().join(format!("kawoosh-mansession-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let reader = root.join("man.sh");
    std::fs::write(
        &reader,
        "printf 'LS(1)    General Commands Manual    LS(1)\\n\\nN\\bNA\\bAM\\bME\\bE\\n     ls - list directory contents\\n'\n",
    )
    .unwrap();
    // sh reads `/` on Windows too.
    let command = format!("sh {}", reader.display().to_string().replace('\\', "/"));
    let db = root.join("state.db");
    let launch = || {
        let mut d = Drive::new(900.0, 500.0);
        let mut app = app_with_lua(&mut d, "*scratch*", "");
        app.ed.settings.set(
            kawoosh_editor::Layer::User,
            "man.command",
            kawoosh_editor::Setting::Str(command.clone()),
        );
        app.open_store(Some(&db));
        (d, app)
    };
    let page = "*man ls(1)*";
    let filled = |d: &mut Drive, app: &mut Kawoosh| {
        for _ in 0..500 {
            d.frame(app);
            if app
                .ed
                .buffers
                .values()
                .any(|b| b.name == page && b.text().contains("list directory"))
            {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    };
    let (mut d, mut app) = launch();
    d.frame(&mut app);
    ex(&mut d, &mut app, "man ls");
    assert!(
        filled(&mut d, &mut app),
        "the page read: {}",
        app.ed.message
    );
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit);
    drop(app);

    let (mut d, mut app) = launch();
    assert!(app.restore_session());
    assert!(
        filled(&mut d, &mut app),
        "the page read again: {}",
        app.ed.message
    );
    let v = app.focused_view().unwrap();
    let b = app.ed.buffer_of(v);
    assert_eq!(b.name, page, "back in its pane");
    assert!(b.read_only, "read-only, as it was");
    assert_eq!(&*b.language, "man");
    assert!(b.hook.is_none(), "it writes nothing");
    assert_eq!(
        app.ed.buffers.values().filter(|b| b.name == page).count(),
        1
    );
    assert!(
        b.text().lines().any(|l| l == "NAME"),
        "rendered, its overstrikes read off: {:?}",
        b.text()
    );
    // As a page never restored: no writer to hand the lines to.
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(
        app.ed.message.starts_with("no file name"),
        "{}",
        app.ed.message
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&root).ok();
}

/// A line pasted into a listing and yanked from there again is still
/// the entry it was — `yy`, `p`, `k`, `dd`, `yy` leaves the listing's
/// own copy standing in for the entry — and pasted into another
/// listing it is that entry copied; the listing it stands in has
/// nothing to write.
#[test]
fn a_pasted_line_yanked_again_is_still_its_entry() {
    let dir = std::env::temp_dir().join(format!("kawoosh-reyank-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("dir1")).unwrap();
    std::fs::create_dir_all(dir.join("dir2")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("dir1/file.txt"), "one").unwrap();
    std::fs::write(dir.join("dir2/file2.txt"), "two!").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("dir1").display()),
    );
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("dir2").display()),
    );
    d.keys(&mut app, "jyyp");
    d.frame(&mut app);
    d.keys(&mut app, "kdd");
    d.frame(&mut app);
    d.keys(&mut app, "yy");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "jp");
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["../", "file.txt", "file2.txt", "../", "file2.txt"]
    );
    let e: Vec<String> = d.row_extras();
    assert!(
        e[2].contains(" 4 B") && e[2].ends_with("← copy from ../dir2/"),
        "{e:?}"
    );
    assert!(
        e[4].contains(" 4 B") && !e[4].contains("←"),
        "the entry put back: {e:?}"
    );
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        [
            "between them:",
            "  copy file2.txt: dir2/ → dir1/",
            "Apply",
            "Cancel"
        ]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        std::fs::read_to_string(dir.join("dir1/file2.txt")).unwrap(),
        "two!"
    );
    assert!(dir.join("dir2/file2.txt").is_file());
    for (_, buf) in app.ed.buffers.iter() {
        assert!(!buf.modified, "{} written", buf.name);
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// Renames and moves never write one file over another, whatever the
/// order they would run in: two entries' names swapped in one listing,
/// and a file moved in from one listing while the file of that name
/// moves on to a third, both come out whole — each source goes to a
/// temporary name first. A name still taken by a file no plan moves is
/// refused, the file put back.
#[test]
fn renames_and_moves_swap_without_writing_over_anything() {
    let dir = std::env::temp_dir().join(format!("kawoosh-swap-{}", std::process::id()));
    for d in ["a", "b", "c"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/one.txt"), "one").unwrap();
    std::fs::write(dir.join("a/two.txt"), "two").unwrap();
    std::fs::write(dir.join("a/x.txt"), "from a").unwrap();
    std::fs::write(dir.join("b/x.txt"), "from b").unwrap();
    std::fs::write(dir.join("c/x.txt"), "from c").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
    // one ↔ two, by editing the names.
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    d.keys(&mut app, "jcctwo.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "jccone.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..3],
        ["rename one.txt → two.txt", "rename two.txt → one.txt"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        (read("a/one.txt"), read("a/two.txt")),
        ("two".into(), "one".into())
    );
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text == "2 change(s) applied")
    );
    // a's x pasted into b, which has an x of its own: a name twice in
    // a listing, which the line says and the write refuses — never a
    // bare delete of a's x.
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b").display()),
    );
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "Gdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "Gp");
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["../", "one.txt", "two.txt", "../", "x.txt", "x.txt"]
    );
    let e: Vec<String> = d.row_extras();
    assert!(e[4].contains(" B") && e[5].ends_with("← twice"), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(d.confirm_texts().is_empty(), "refused");
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text.starts_with("x.txt twice in ")),
        "{:?}",
        app.notes.shown.iter().map(|s| &s.text).collect::<Vec<_>>()
    );
    assert_eq!(
        (read("a/x.txt"), read("b/x.txt")),
        ("from a".into(), "from b".into())
    );
    d.keys(&mut app, "u");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "u");
    // A name taken by a file the listing does not know (made behind
    // its back): refused, the file back where it was, nothing of the
    // temporary name left behind.
    ex(&mut d, &mut app, "only");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("c").display()),
    );
    assert_eq!(d.line_rows(), ["../", "x.txt"]);
    d.keys(&mut app, "jcckeep.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    // Create the conflict after the rename plan is ready. A watcher
    // seeing it earlier would test the duplicate-name case above again.
    assert!(!d.confirm_texts().is_empty());
    std::fs::write(dir.join("c/keep.txt"), "kept").unwrap();
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    let names: Vec<String> = std::fs::read_dir(dir.join("c"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(
        (read("c/keep.txt"), read("c/x.txt")),
        ("kept".into(), "from c".into())
    );
    assert!(
        app.notes.shown.iter().any(|s| s.text.contains("exists")),
        "{:?}",
        app.notes.shown.iter().map(|s| &s.text).collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing's notes are a column whatever the names are written in:
/// every size starts at one x, past the widest name as it is drawn. A
/// name the mono font has no glyphs for is drawn in another font at its
/// own widths, and the spaces a count of characters padded it with put
/// its size left or right of the rest (2026-10-05, a folder of
/// `Grafana: Календарь релизов.yaml`). The names here have no `:`,
/// which Windows reads as a stream of a file `Grafana` — two of them
/// one file there.
#[test]
fn a_listing_s_notes_are_a_column_in_any_script() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dircol-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    for name in [
        "a.txt",
        "Grafana - job monitoring.yaml",
        "Grafana - Календарь релизов.yaml",
        "Метрики воронки заявочной формы.yaml",
        "日本語のファイル名.txt",
        "mixed ОП КК 文件 Webview 🎉.yaml",
    ] {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.frame(&mut app);
    d.frame(&mut app);
    let places = d.note_places();
    assert_eq!(places.len(), 6, "a note a file: {places:?}");
    let x = places[0].0;
    let widest = places.iter().map(|p| p.1).fold(0.0, f32::max);
    for (at, end) in &places {
        assert!((at - x).abs() < 0.5, "one column: {places:?}");
        assert!(*at >= *end, "past its own name: {places:?}");
    }
    assert!(x > widest, "past the widest name: {places:?}");
    // A name grown past the rest takes the column with it.
    d.keys(&mut app, "ggjA");
    d.keys(&mut app, &"w".repeat(40));
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    let moved = d.note_places();
    assert!(moved[0].0 > x + 50.0, "{x} {moved:?}");
    for (at, end) in &moved {
        assert!((at - moved[0].0).abs() < 0.5, "one column still: {moved:?}");
        assert!(*at >= *end, "{moved:?}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A wrapped listing's notes are a column too: a wrapped row carries its
/// line number in the row, before its text, and the column — measured
/// from the text's start — was set against an x from the row's, so each
/// note hung after its own name (2026-10-08, `:wrap` in `dir`).
#[test]
fn a_wrapped_listing_s_notes_are_a_column() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirwrap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    for name in ["a", "LICENSE", "Cargo.toml", "CHANGELOG.md", "README.md"] {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.frame(&mut app);
    let flat = d.note_places();
    ex(&mut d, &mut app, "wrap");
    assert_eq!(app.ed.message, "wrap on");
    d.frame(&mut app);
    d.frame(&mut app);
    let places = d.note_places();
    assert_eq!(places.len(), 5, "a note a file: {places:?}");
    for (at, _) in &places {
        assert!((at - places[0].0).abs() < 0.5, "one column: {places:?}");
    }
    assert!(
        (places[0].0 - flat[0].0).abs() < 0.5,
        "where unwrapped: {flat:?} {places:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing with a name wider than its pane keeps every note in the
/// pane: the column starts past the widest name only while the widest
/// note still fits after it, and no further in than half the room.
/// Wrapped, a name wraps before the column; unwrapped, a name past the
/// column has its note past its own end, the rest at the column.
/// `:dir ~/Downloads` in a half column with a torrent's 180-char title
/// drew no size or date at all, wrapped, every row's past the pane's
/// edge (2026-10-22).
#[test]
fn a_listing_s_notes_stay_in_a_pane_narrower_than_its_names() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirlong-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let long = "Звёздный путь Нижние палубы Star Trek Lower Decks Сезон 5 Серии 1-10 из 10 \
                (Бэрри Дж. Келли Barry J. Kelly) [2024, США, мультфильм, комедия] \
                [rutracker-6591349].torrent";
    for name in ["a.txt", "Profile.pdf", long, "carnet.yaml"] {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.frame(&mut app);
    d.frame(&mut app);
    let pane = app.layout.rects[&app.layout.focused()];
    let right = pane.x + pane.w;
    // Unwrapped: the short names' notes one column inside the pane.
    let places = d.note_places();
    let spans = d.note_spans();
    assert_eq!(places.len(), 4, "a note a file: {places:?}");
    let longest = places.iter().map(|p| p.1).fold(0.0, f32::max);
    assert!(
        longest > right,
        "the name is wider than the pane: {places:?}"
    );
    let short: Vec<_> = places
        .iter()
        .zip(&spans)
        .filter(|(p, _)| p.1 < longest)
        .collect();
    assert_eq!(short.len(), 3, "{places:?}");
    for ((at, end), (_, r)) in &short {
        assert!((at - short[0].0.0).abs() < 0.5, "one column: {places:?}");
        assert!(at >= end, "past its own name: {places:?}");
        assert!(*r <= right, "inside the pane ({right}): {spans:?}");
    }
    // Wrapped: every note in the pane, one column, past its name's
    // last visual line.
    ex(&mut d, &mut app, "wrap");
    assert_eq!(app.ed.message, "wrap on");
    d.frame(&mut app);
    d.frame(&mut app);
    let places = d.note_places();
    let spans = d.note_spans();
    assert_eq!(places.len(), 4, "a note a file, wrapped: {places:?}");
    for ((at, end), (_, r)) in places.iter().zip(&spans) {
        assert!((at - places[0].0).abs() < 0.5, "one column: {places:?}");
        assert!(at >= end, "past its name: {places:?}");
        assert!(
            *r <= right && r - at > 40.0,
            "inside the pane ({right}): {spans:?}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A listing sizes its directories where asked — `gS` (`dir.sizes`), or
/// a sort by size: everything under each counted by a sizing walk
/// (`kawoosh.du`), the size on the directory's line, and the listing
/// sorted by size in the order of what its directories hold. Asked no
/// more, a directory says its mtime alone again.
#[test]
fn a_listing_sizes_its_directories() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dirsize-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("big/deep")).unwrap();
    std::fs::create_dir_all(dir.join("small")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("big/deep/blob"), vec![0u8; 5000]).unwrap();
    std::fs::write(dir.join("big/a"), vec![0u8; 120]).unwrap();
    std::fs::write(dir.join("small/b"), vec![0u8; 10]).unwrap();
    std::fs::write(dir.join("mid.bin"), vec![0u8; 700]).unwrap();
    let mut d = Drive::new(1000.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "big/", "small/", "mid.bin"]);
    let e = d.row_extras();
    assert!(!e[1].contains(" KB") && !e[2].contains(" B "), "{e:?}");
    // `gS`: sized, in the order the listing has.
    d.keys(&mut app, "gS");
    for _ in 0..4 {
        d.frame(&mut app);
    }
    assert_eq!(d.line_rows(), ["../", "big/", "small/", "mid.bin"]);
    let e = d.row_extras();
    assert!(e[1].contains(" 5.0 KB  20"), "{e:?}");
    assert!(e[2].contains(" 10 B  20"), "{e:?}");
    assert!(e[3].contains(" 700 B  20"), "{e:?}");
    // Off again: the mtime alone.
    d.keys(&mut app, "gS");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let e = d.row_extras();
    assert!(!e[1].contains(" KB"), "{e:?}");
    // Sorted by size, the smallest first: sized without being asked,
    // and in the order of what the directories hold.
    d.keys(&mut app, "ms");
    for _ in 0..5 {
        d.frame(&mut app);
    }
    assert_eq!(d.line_rows(), ["../", "small/", "big/", "mid.bin"]);
    let e = d.row_extras();
    assert!(
        e[1].contains(" 10 B  20") && e[2].contains(" 5.0 KB  20"),
        "{e:?}"
    );
    d.keys(&mut app, "mS");
    for _ in 0..5 {
        d.frame(&mut app);
    }
    assert_eq!(d.line_rows(), ["../", "big/", "small/", "mid.bin"]);
    // By name again: no sizes, and the walk let go.
    d.keys(&mut app, "ma");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let e = d.row_extras();
    assert!(!e[1].contains(" KB"), "{e:?}");
    app.run_lua_source(
        "t",
        "local n = 0 for _ in pairs(kawoosh.dir.walks) do n = n + 1 end kawoosh.echo(tostring(n))",
    );
    assert_eq!(app.ed.message, "0", "no walk kept");
    std::fs::remove_dir_all(&dir).ok();
}

/// Listings are many: a listing shown in two panes is not renamed under
/// the other pane when one of them moves on — that pane gets a buffer
/// of its own — `:dir!` opens a new buffer outright, every listing
/// keeps its own entries and writes to its own directory, the buffers
/// stay in `:ls` for `:b`, and the preview follows the listing the
/// keyboard is in.
#[test]
fn listings_are_many_and_each_writes_its_own_directory() {
    let dir = std::env::temp_dir().join(format!("kawoosh-many-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/a1.txt"), "alpha").unwrap();
    std::fs::write(dir.join("b/b1.txt"), "beta").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    let name = |app: &Kawoosh| app.ed.buffer_of(app.focused_view().unwrap()).name.clone();
    let a = format!("dir: {}", dir.join("a").display());
    let b = format!("dir: {}", dir.join("b").display());
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    assert_eq!(name(&app), a);
    // The listing in two panes; the right one moves to b: a new buffer,
    // the left pane still on a.
    ex(&mut d, &mut app, "vsplit");
    // The new pane asks; `<CR>` is the same listing, vim's split.
    d.key(&mut app, "enter", KeyMods::default());
    let n = app.ed.listed_buffers().len();
    assert_eq!(app.layout.visible_panes().len(), 2);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b").display()),
    );
    assert_eq!(name(&app), b);
    assert_eq!(app.ed.listed_buffers().len(), n + 1, "a buffer of its own");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    assert_eq!(name(&app), a, "the other pane keeps its listing");
    // Each writes to its own directory, from its own entries.
    d.keys(&mut app, "jcca2.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["rename a1.txt → a2.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(dir.join("a/a2.txt").is_file() && dir.join("b/b1.txt").is_file());
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    assert_eq!(name(&app), b);
    d.keys(&mut app, "jccb2.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["rename b1.txt → b2.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(dir.join("b/b2.txt").is_file() && dir.join("a/a2.txt").is_file());
    // Lines swapped between listings — `dd` in one, `p` in the other,
    // both ways — are two moves: a name one listing deletes and the
    // other creates. `:w` in either plans both listings' changes, the
    // pasted line has no annotation until then (it is no entry here
    // yet, never the entry it landed beside renamed), and `Apply`
    // moves the files and lists both directories again, the other
    // pane's listing where it is.
    d.keys(&mut app, "jdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    assert_eq!(name(&app), a);
    d.keys(&mut app, "jp");
    d.keys(&mut app, "kdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    d.keys(&mut app, "p");
    assert_eq!(
        d.line_rows(),
        ["../", "b2.txt", "../", "a2.txt"],
        "{:?}",
        d.line_rows()
    );
    d.frame(&mut app);
    let e: Vec<String> = d.row_extras();
    assert!(e[1].ends_with("← move from ../b/"), "{e:?}");
    assert!(e[3].ends_with("← move from ../a/"), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    let t = d.confirm_texts();
    // A group's header is the full path, cut here by the node listing;
    // a move names the directories short, each the only one of its name.
    let da = dir.join("a").display().to_string();
    assert!(!t.is_empty(), "no confirm: {}", app.ed.message);
    assert_eq!(t[0], "2 change(s) in 2 directories?");
    assert_eq!(
        &t[1..],
        [
            "between them:".to_string(),
            "  move a2.txt: a/ → b/".to_string(),
            "  move b2.txt: b/ → a/".to_string(),
            "Apply".to_string(),
            "Cancel".to_string(),
        ]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(dir.join("a/b2.txt").is_file() && dir.join("b/a2.txt").is_file());
    assert!(!dir.join("a/a2.txt").exists() && !dir.join("b/b2.txt").exists());
    assert_eq!(d.line_rows(), ["../", "b2.txt", "../", "a2.txt"]);
    let e = d.row_extras();
    assert!(
        e[1].contains("4") && e[3].contains("5"),
        "both listed again: {e:?}"
    );
    assert_eq!(name(&app), b, "the keyboard where it was");
    for (_, buf) in app.ed.buffers.iter() {
        assert!(!buf.modified, "{} written", buf.name);
    }
    // A move and a rename together, planned from the other listing,
    // grouped under their directories; cancelled, and both listings
    // read again.
    d.keys(&mut app, "jdd");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "p");
    d.keys(&mut app, "kcca3.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    let t = d.confirm_texts();
    assert_eq!(t[0], "2 change(s) in 2 directories?");
    assert!(t[1].starts_with(&da[..da.len().min(40)]), "{t:?}");
    assert_eq!(
        &t[2..],
        [
            "  rename b2.txt → a3.txt",
            "between them:",
            "  move a2.txt: b/ → a/",
            "Apply",
            "Cancel",
        ]
    );
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "dir refresh!");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "l");
    ex(&mut d, &mut app, "dir refresh!");
    // `:dir!` lists in a new buffer; the one it came from stays listed
    // and `:b` reaches it. A plain `:dir` in one pane still moves on
    // in place.
    ex(&mut d, &mut app, &format!("dir! {}", dir.display()));
    assert_eq!(name(&app), format!("dir: {}", dir.display()));
    assert_eq!(app.ed.listed_buffers().len(), n + 2);
    let names: Vec<String> = app.ed.buffers.values().map(|b| b.name.clone()).collect();
    assert!(names.contains(&a) && names.contains(&b), "{names:?}");
    ex(
        &mut d,
        &mut app,
        &format!("b {}b", std::path::MAIN_SEPARATOR),
    );
    assert_eq!(name(&app), b, "reached by a substring of its name");
    d.keys(&mut app, "-");
    assert_eq!(name(&app), format!("dir: {}", dir.display()));
    assert_eq!(app.ed.listed_buffers().len(), n + 2, "moved on in place");
    // The preview follows the keyboard from one listing to another.
    d.keys(&mut app, "j");
    d.press(&mut app, "<C-p>");
    d.frame(&mut app);
    d.frame(&mut app);
    let texts = |d: &Drive| -> Vec<String> {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.text.clone())
            .collect()
    };
    assert!(
        texts(&d).iter().any(|s| s.starts_with("directory")),
        "{:?}",
        texts(&d)
    );
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    assert_eq!(name(&app), a);
    d.keys(&mut app, "j");
    d.frame(&mut app);
    assert!(
        texts(&d).contains(&"beta".to_string()),
        "the other listing's entry, b2.txt moved into a: {:?}",
        texts(&d)
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A file renamed or moved by the listing while a buffer has it open
/// is that buffer's path from then on — and one under a directory
/// renamed follows the directory.
#[test]
fn a_renamed_file_is_still_its_buffer() {
    let dir = std::env::temp_dir().join(format!("kawoosh-retarget-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.join("sub/inner.txt"), "inner").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("sub/inner.txt").display()),
    );
    app.wait_for_open();
    d.keys(&mut app, "-");
    d.keys(&mut app, "-");
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt"]);
    // The caret is on `sub/`, the directory `-` came up from.
    d.keys(&mut app, "ccmoved/");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "jccb.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["../", "moved/", "b.txt"],
        "{:?} / {}",
        app.notes.log.iter().map(|e| &e.text).collect::<Vec<_>>(),
        app.ed.message
    );
    let at = |app: &Kawoosh, p: &str| -> Option<String> {
        app.ed
            .buffer_at(&dir.join(p))
            .map(|id| app.ed.buffers[id].name.clone())
    };
    assert_eq!(at(&app, "b.txt").as_deref(), Some("b.txt"));
    assert_eq!(at(&app, "moved/inner.txt").as_deref(), Some("inner.txt"));
    assert_eq!(at(&app, "a.txt"), None);
    assert_eq!(at(&app, "sub/inner.txt"), None);
    // And the buffer writes where the file is now.
    ex(&mut d, &mut app, "b b.txt");
    d.keys(&mut app, "Abeta");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    assert_eq!(
        std::fs::read_to_string(dir.join("b.txt")).unwrap(),
        "alphabeta"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A line opened above, joined to the next (`<Del>` at its end) and
/// its text erased again — `x`, or `u` back to the listing as read —
/// leaves that next line, not two entries on one: no `← joined`, and
/// the write has nothing to refuse.
#[test]
fn a_joined_line_erased_back_is_one_entry() {
    let dir = std::env::temp_dir().join(format!("kawoosh-unjoin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a1.txt"), "one").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.settle(&mut app);
    for erase in ["x", "u"] {
        d.press(&mut app, "O-<Del><Esc>");
        d.settle(&mut app);
        assert_eq!(d.line_rows(), ["-../", "a1.txt"]);
        assert!(
            d.row_extras()[0].ends_with("← joined"),
            "{:?}",
            d.row_extras()
        );
        d.press(&mut app, erase);
        d.settle(&mut app);
        assert_eq!(d.line_rows(), ["../", "a1.txt"], "{erase}");
        assert_eq!(d.row_extras()[0], "", "{erase}");
        ex(&mut d, &mut app, "w");
        d.settle(&mut app);
        assert!(d.confirm_texts().is_empty(), "{erase}");
        assert!(
            !app.notes
                .shown
                .iter()
                .any(|s| s.text.contains("on one line")),
            "{erase}: {:?}",
            app.notes.shown.iter().map(|s| &s.text).collect::<Vec<_>>()
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// Two entries on one line is nothing the write could do: `J` is
/// refused in a listing, and a join made some other way is marked on
/// the line and refused by the write, nothing on disk touched. A name
/// typed by hand is a new file, whatever other listings hold.
#[test]
fn joined_lines_are_refused_and_a_typed_name_is_new() {
    let dir = std::env::temp_dir().join(format!("kawoosh-join-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/a1.txt"), "one").unwrap();
    std::fs::write(dir.join("a/a2.txt"), "two").unwrap();
    std::fs::write(dir.join("b/b1.txt"), "bee").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    d.keys(&mut app, "jJ");
    assert_eq!(d.line_rows(), ["../", "a1.txt", "a2.txt"]);
    assert_eq!(
        app.ed.message,
        "a line is one entry: no joining in a listing"
    );
    app.run_lua_source(
        "join",
        "local l = kawoosh.buf.lines(); local off = #l[1] + 1 + #l[2]; kawoosh.buf.replace(off, off + 1, ' ')",
    );
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["../", "a1.txt a2.txt"],
        "{} / {:?}",
        app.ed.message,
        d.warnings()
    );
    let e: Vec<String> = d.row_extras();
    assert!(
        e[1].contains(" 3 B  ") && e[1].ends_with("← joined") && !e[1].contains("was"),
        "{e:?}"
    );
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(d.confirm_texts().is_empty(), "refused");
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text.starts_with("2 entries on one line in ")),
        "{:?}",
        app.notes.shown.iter().map(|s| &s.text).collect::<Vec<_>>()
    );
    assert!(dir.join("a/a1.txt").is_file() && dir.join("a/a2.txt").is_file());
    ex(&mut d, &mut app, "dir refresh!");
    d.frame(&mut app);
    // b's name typed into a: a new file, not b's copied.
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b").display()),
    );
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "Gob1.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    let e: Vec<String> = d.row_extras();
    assert!(e[3].ends_with("← new"), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["create b1.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(std::fs::read_to_string(dir.join("a/b1.txt")).unwrap(), "");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A write with nothing to apply — an entry cut and pasted back
/// elsewhere in its listing — reads the listing again, so what the
/// plugin knows of its lines and what the engine tracks are one thing,
/// and the next rename is of the entry on the line.
#[test]
fn a_write_with_nothing_to_apply_reads_the_listing_again() {
    let dir = std::env::temp_dir().join(format!("kawoosh-nothing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    d.keys(&mut app, "jddp");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "b.txt", "a.txt"]);
    let listing = app.focused_view().unwrap();
    assert!(app.ed.buffer_of(listing).modified);
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "nothing to apply");
    assert_eq!(d.line_rows(), ["../", "a.txt", "b.txt"], "read again");
    assert!(!app.ed.buffer_of(listing).modified);
    d.keys(&mut app, "Gccx.txt");
    d.key(&mut app, "escape", KeyMods::default());
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert_eq!(
        &d.confirm_texts()[1..],
        ["rename b.txt → x.txt", "Apply", "Cancel"]
    );
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(dir.join("a.txt").is_file() && dir.join("x.txt").is_file());
    assert!(!dir.join("b.txt").exists());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A directory opened as a file is a listing: `:e DIR`, and the
/// command line's argument (`Kawoosh::open_first`, which leaves no
/// scratch buffer behind). Every path goes past the plugins' openers
/// first (`kawoosh.on_open`); the file manager takes the directories,
/// and a file is still the editor's.
#[test]
fn a_directory_opens_as_a_listing() {
    let dir = std::env::temp_dir().join(format!("kawoosh-opendir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "alpha").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("e {}", dir.display()));
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["../", "sub/", "a.txt"],
        "{}",
        app.ed.message
    );
    d.keys(&mut app, "jj");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["alpha"]);
    assert_eq!(d.warnings(), Vec::<String>::new());

    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.open_first(&dir);
    d.frame(&mut app);
    assert_eq!(
        d.line_rows(),
        ["../", "sub/", "a.txt"],
        "{}",
        app.ed.message
    );
    assert!(
        app.ed.buffers.values().all(|b| b.name != "*scratch*"),
        "the scratch buffer is gone"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// An `init.lua` that opens a view at startup, then the command line's
/// file (`Kawoosh::open_first`): the file opens beside the view, and
/// the scratch buffer goes only with every view that showed it — a
/// pane left on a buffer that is gone took the first frame down.
#[test]
fn a_view_opened_by_init_lua_then_the_file_argument() {
    let dir = std::env::temp_dir().join(format!("kawoosh-initview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "a note").unwrap();
    std::fs::write(dir.join("init.lua"), "kawoosh.run(\"themes\")\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.run_init(&dir.join("init.lua"));
    app.open_first(&dir.join("notes.txt"));
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let mut panes = Vec::new();
    app.layout.tabs[app.layout.tab].panes(&mut panes);
    for p in &panes {
        if let Some(Content::Editor(v)) = app.layout.content(*p) {
            assert!(
                app.ed.buffers.contains_key(app.ed.views[v].buffer),
                "every editor pane shows a buffer that is there"
            );
        }
    }
    assert!(
        panes
            .iter()
            .any(|p| matches!(app.layout.content(*p), Some(Content::Lua(_)))),
        "the view init.lua opened is still there"
    );
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).name,
        "notes.txt"
    );
    assert!(
        app.ed.buffers.values().all(|b| b.name != "*scratch*"),
        "the file took the scratch's pane, and the scratch is gone"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A moment recalled from the memory is the register, origin and all:
/// two lines yanked in one listing, the older put in another from the
/// pane, and the plugin reads it as the entry it was — a copy from
/// there. `kawoosh.memory()` lists the moments newest first, and
/// `kawoosh.recall` is the pane's `y`.
#[test]
fn a_moment_recalled_keeps_its_entry() {
    let dir = std::env::temp_dir().join(format!("kawoosh-memdir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/a1.txt"), "one").unwrap();
    std::fs::write(dir.join("a/a2.txt"), "two!").unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    d.keys(&mut app, "jyyjyy");
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("b").display()),
    );
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "a1.txt", "a2.txt", "../"]);
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    d.keys(&mut app, "j");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "a1.txt", "a2.txt", "../", "a1.txt"]);
    let e: Vec<String> = d.row_extras();
    assert!(
        e[4].contains(" 3 B") && e[4].ends_with("← copy from ../a/"),
        "{e:?}"
    );
    ex(
        &mut d,
        &mut app,
        "lua local m = kawoosh.memory(); kawoosh.echo(m[1].took .. \" \" .. m[1].text .. \"|\" .. m[2].text .. \"|\" .. #m)",
    );
    assert_eq!(app.ed.message, "yank a1.txt\n|a2.txt\n|2");
    ex(&mut d, &mut app, "lua kawoosh.recall(2)");
    assert_eq!(app.ed.memory.head().unwrap().text, "a2.txt\n");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// The Lua API's types for lua-language-server: `kawoosh.lua` from the
/// runtime — what a config added among the rest — and `kui.lua` from
/// kui's schema, written into the directory, and the Lua server's
/// settings carrying it on `workspace.library`, over what a config's
/// `kawoosh.lsp.server` said. A second write of the same text leaves
/// the files alone.
#[test]
fn the_lua_types_are_written_for_the_language_server() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "*scratch*", "");
    let dir = std::env::temp_dir().join(format!("kawoosh-types-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let init = dir.join("init.lua");
    std::fs::write(
        &init,
        "-- Mine.\n---@param a string\nfunction kawoosh.mine(a, b) end\n\
         kawoosh.lsp.server('lua', { cmd = 'lua-language-server', settings = { Lua = { hint = { enable = true } } } })\n",
    )
    .unwrap();
    app.run_lua_file(&init);
    app.write_lua_types(&dir);
    let kawoosh = std::fs::read_to_string(dir.join("kawoosh.lua")).unwrap();
    assert!(kawoosh.starts_with("---@meta kawoosh"));
    assert!(kawoosh.contains("function kawoosh.buf.close(buffer, opts) end"));
    assert!(
        kawoosh.contains("---Mine.\n---@param a string\n---@param b? any\n---@return any\nfunction kawoosh.mine(a, b) end"),
        "the config's own, read back from its file: what it types typed, the rest `any`"
    );
    assert!(
        kawoosh.contains("---@class kawoosh.picker"),
        "a bundled plugin's module"
    );
    let kui = std::fs::read_to_string(dir.join("kui.lua")).unwrap();
    assert!(kui.starts_with("---@meta kui"));
    assert!(kui.contains("function row(t) end"));
    // What the pool runs: the config's definition with the library.
    let def = app.lsp.defs.iter().find(|s| s.language == "lua").unwrap();
    assert_eq!(def.settings["Lua"]["hint"]["enable"], true, "theirs kept");
    assert_eq!(
        def.settings["Lua"]["workspace"]["library"][0],
        dir.display().to_string()
    );
    // A config that defines the Lua server again later — a project's
    // init.lua on `:cd` — keeps the library.
    let again = dir.join("again.lua");
    std::fs::write(
        &again,
        "kawoosh.lsp.server('lua', { cmd = 'lua-language-server' })\n",
    )
    .unwrap();
    app.run_lua_file(&again);
    // What the pool runs: the config's definition with the library.
    let def = app.lsp.defs.iter().find(|s| s.language == "lua").unwrap();
    assert_eq!(
        def.settings["Lua"]["workspace"]["library"][0],
        dir.display().to_string(),
        "still on the library"
    );
    let stamp = std::fs::metadata(dir.join("kui.lua"))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    app.write_lua_types(&dir);
    assert_eq!(
        std::fs::metadata(dir.join("kui.lua"))
            .unwrap()
            .modified()
            .unwrap(),
        stamp,
        "the same text is not written again"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A double click on a listing's line enters it, as `<CR>` does: a
/// directory lists, a file opens and the listing goes. The gesture is
/// the keymap's `<2-LeftMouse>` (dir.lua maps it for listings); in a
/// file it is unbound and selects the word.
#[test]
fn a_double_click_enters_a_listing_line() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dblclick-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "alpha beta").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("e {}", dir.display()));
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "sub/", "a.txt"]);
    let at = |d: &Drive, text: &str| {
        let n = d
            .core
            .nodes()
            .iter()
            .find(|n| n.text.as_deref() == Some(text))
            .unwrap_or_else(|| panic!("{text} drawn"))
            .rect;
        (n.x + 4.0, n.y + n.h / 2.0)
    };
    let (x, y) = at(&d, "a.txt");
    d.double_click(&mut app, x, y);
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["alpha beta"]);
    assert!(
        app.ed
            .buffers
            .values()
            .all(|b| !b.name.starts_with("dir: ")),
        "the listing went"
    );
    // In the file the gesture is unbound: the word.
    let (x, y) = at(&d, "alpha beta");
    d.double_click(&mut app, x + 60.0, y);
    let v = app.focused_view().unwrap();
    let s = app.ed.views[v].sels.primary();
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.slice(s.start()..buf.next_char(s.end())), "beta");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A Lua view's field rounds its selection as the panes do while
/// `editor.selection_radius` is on: the field's selected spans carry the
/// radius and kui rounds them (its F101) — one piece, no neighbours, so
/// every corner round — with the block caret drawn over it rather than
/// cutting a hole in it (boot.lua's `field_node`). Off, it is the square
/// spans it always was.
#[test]
fn a_lua_fields_selection_is_rounded_as_the_panes_is() {
    use kawoosh_editor::{Layer, Setting};
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.view("finder", function(ctx)
          return column { pad = 8, ctx.field { name = "q", size = 16 } }
        end, function(ev)
          if ev.kind == "key" and ev.key == "i" then kawoosh.field_focus("finder", "q") end
        end)
        "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "view finder");
    // The strip scrolls to the new pane over a few frames.
    for _ in 0..10 {
        d.advance(0.1);
        d.frame(&mut app);
    }
    d.keys(&mut app, "i");
    d.frame(&mut app);
    d.keys(&mut app, "hello world");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "0v4l");
    d.frame(&mut app);
    let fragments = |d: &mut Drive| -> Vec<(kui_native::Rect, [f32; 16], kui_native::Color)> {
        let dl = d.core.output().0;
        dl.quads
            .iter()
            .filter(|q| q.kind == kui_native::QuadKind::Fragment)
            .map(|q| (q.rect, dl.fragments[q.uv[0] as usize].params, q.color))
            .collect()
    };
    assert!(fragments(&mut d).is_empty(), "square while the radius is 0");
    app.ed.settings.set(
        Layer::Session,
        "editor.selection_radius",
        Setting::Float(4.0),
    );
    // The field's colour, as its spans painted it while square.
    let square = |d: &mut Drive| -> Vec<kui_native::Color> {
        let dl = d.core.output().0;
        let colors = dl
            .quads
            .iter()
            .filter(|q| q.kind == kui_native::QuadKind::Solid);
        colors.map(|q| q.color).filter(|c| c.a < 1.0).collect()
    };
    let before = square(&mut d);
    d.frame(&mut app);
    d.frame(&mut app);
    let quads = fragments(&mut d);
    assert_eq!(quads.len(), 1, "the field's row: {quads:?}");
    let (rect, p, sel) = quads[0];
    // `hello`, from the line's start: five cells of the field's face.
    let style = kui_native::TextStyle::new(16.0).mono();
    let w = d.core.measure_text("hello", &style, None).width;
    assert_eq!(p[0], 0.0);
    assert!(
        (p[1] - w).abs() < 0.5,
        "to `hello`'s end: {} against {w}",
        p[1]
    );
    assert_eq!((p[6], p[7]), (4.0, 0.0), "the radius, and no neighbours");
    assert!(
        before.iter().any(|c| c.to_hex() == sel.to_hex()),
        "the field's own selection colour {sel:?}, one of {before:?}"
    );
    assert!(rect.w + 1.0 >= w, "the piece holds `hello`: {rect:?}");
    let cell = d.core.measure_text("o", &style, None).width;
    let dl = d.core.output().0;
    assert!(
        !dl.quads
            .iter()
            .any(|q| q.kind == kui_native::QuadKind::Solid && q.color == sel),
        "no square selection"
    );
    // The caret on `o`, over the selection: a cell of its own at the
    // piece's last character.
    assert!(
        dl.quads
            .iter()
            .any(|q| q.kind == kui_native::QuadKind::Solid
                && q.color.a == 1.0
                && (q.rect.x - (rect.x + p[1] - cell)).abs() < 1.0
                && (q.rect.w - cell).abs() < 1.0),
        "the block caret over the selection's last cell"
    );
}

/// A field is one line whatever its line's length (a long path in
/// `<leader>f`, reported 2026-09-29): a line wider than the field is
/// never wrapped — its second row was drawn over the rows under the
/// field — but scrolls sideways under it, as little as keeps the caret
/// in view: the end while typing, the start again on `0`.
#[test]
fn a_lua_fields_long_line_scrolls_sideways_under_the_caret() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.view("finder", function(ctx)
          local f = ctx.field { name = "q", size = 13, width = "grow" }
          return column { pad = 8, gap = 4, width = 240, f, text("under") }
        end, function(ev)
          if ev.kind == "key" and ev.key == "i" then kawoosh.field_focus("finder", "q") end
        end)
        "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "view finder");
    settle(&mut d, &mut app);
    d.keys(&mut app, "i");
    d.frame(&mut app);
    let long = "kawoosh/src/some/deeply/nested/directory/with/a/long/name/and/more/of/it/file.rs";
    d.keys(&mut app, long);
    d.frame(&mut app);
    d.frame(&mut app);
    let field = |d: &Drive| {
        d.core
            .nodes()
            .into_iter()
            .find(|n| n.label.as_deref() == Some("field:lua:finder/q"))
            .expect("the field is drawn")
    };
    let f = field(&d);
    assert_eq!(f.rect.h, 19.0, "one row high: {:?}", f.rect);
    // The pieces of the line — its texts, the bar — in the row the
    // field scrolls (the field's row, the scroller in it, the line).
    let inside = |d: &Drive| -> Vec<kui_native::Rect> {
        let f = field(d);
        let nodes = d.core.nodes();
        let scroller = nodes
            .iter()
            .find(|n| n.parent == Some(f.key))
            .expect("the scroller")
            .key;
        let line = nodes
            .iter()
            .find(|n| n.parent == Some(scroller))
            .expect("the line")
            .key;
        nodes
            .iter()
            .filter(|n| n.parent == Some(line))
            .map(|n| n.rect)
            .collect()
    };
    for r in inside(&d) {
        assert!(
            r.h <= f.rect.h,
            "a child one line high: {r:?} in {:?}",
            f.rect
        );
    }
    let under = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some("under"))
        .unwrap();
    assert!(
        under.rect.y >= f.rect.y + f.rect.h,
        "what is under the field stays under it"
    );
    // The bar caret at the line's end, inside the field.
    let bar = inside(&d)
        .into_iter()
        .find(|r| r.w == 2.0)
        .expect("the bar caret");
    assert!(
        bar.x >= f.rect.x && bar.x + bar.w <= f.rect.x + f.rect.w + 0.5,
        "the caret in view: {bar:?} in {:?}",
        f.rect
    );
    let first = inside(&d)[0];
    assert!(first.x < f.rect.x, "the line scrolled left: {first:?}");
    // `<Esc>0`: the block on the first character, the line back at its start.
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "0");
    d.frame(&mut app);
    d.frame(&mut app);
    let first = inside(&d)[0];
    assert_eq!(first.x, field(&d).rect.x, "back at the start");
    // `$`: at the end again, the block's character in view.
    d.keys(&mut app, "$");
    d.frame(&mut app);
    d.frame(&mut app);
    let f = field(&d);
    let first = inside(&d)[0];
    let style = kui_native::TextStyle::new(13.0).mono();
    let w = d.core.measure_text(long, &style, None).width;
    assert!(
        (first.x + w - (f.rect.x + f.rect.w)).abs() < 1.0,
        "the line's end at the field's: {first:?}, {w} in {:?}",
        f.rect
    );
}

/// No bundled plugin takes an engine command's name: `search.lua`'s
/// whole-word switch was `search word`, gated to its pane, and so `*` —
/// the engine's `search word` — ran only in the search pane (reported
/// 2026-09-28). `*` works with the plugins loaded, and no engine
/// command has another `when` once they are.
#[test]
fn the_bundled_plugins_take_no_engine_command_name() {
    let bare = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "foo bar\nbaz foo qux\nfoo");
    d.frame(&mut app);
    let taken: Vec<String> = app
        .ed
        .commands
        .specs()
        .into_iter()
        .filter(|s| {
            bare.ed
                .commands
                .spec(&s.name)
                .is_some_and(|e| e.when != s.when)
        })
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(
        taken,
        Vec::<String>::new(),
        "engine commands a plugin gated"
    );
    d.press(&mut app, "*");
    let v = app.focused_view().unwrap();
    let head = app.ed.views[v].sels.primary().head;
    assert_eq!(head, 12, "`*` on the next foo: {}", app.ed.message);
}

/// A write's slow half off the frame (roadmap step 58): a directory
/// deleted is gone from its listing as the write is applied — put aside
/// by a rename and removed on a thread of its own — and a copy is made
/// on one too, the rename after it waiting for it, so a file copied and
/// renamed in one write is copied from before it moves. The summary
/// comes when the last removal is back, and nothing put aside is left.
#[test]
fn a_write_deletes_and_copies_off_the_frame() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dir-bg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("dir1/big/deep")).unwrap();
    std::fs::create_dir_all(dir.join("dir2")).unwrap();
    for i in 0..200 {
        std::fs::write(dir.join(format!("dir1/big/deep/f{i}")), "x".repeat(4096)).unwrap();
    }
    std::fs::write(dir.join("dir1/file.txt"), "text").unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    side_by_side(&mut app);
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("dir2").display()),
    );
    ex(&mut d, &mut app, "vsplit");
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("dir1").display()),
    );
    assert_eq!(d.line_rows(), ["../", "../", "big/", "file.txt"]);
    // In dir1: `big/` deleted, `file.txt` yanked and renamed; pasted in
    // dir2.
    d.keys(&mut app, "jdd");
    d.keys(&mut app, "yy");
    d.keys(&mut app, "ccmoved.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.keys(&mut app, "p");
    d.frame(&mut app);
    app.jobs_inline = false;
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(
        d.confirm_texts()[0].starts_with("3 change(s) in 2 directories"),
        "{:?}",
        d.confirm_texts()
    );
    d.key(&mut app, "enter", KeyMods::default());
    // `big` put aside first, the copy and the rename after it — all off
    // the frame (`fs::apply`) — and no listing shows what it was put
    // aside as (below).
    for _ in 0..40 {
        if !dir.join("dir1/big").exists() {
            break;
        }
        app.wait_for_jobs();
        d.frame(&mut app);
    }
    assert!(!dir.join("dir1/big").exists(), "put aside by the write");
    for _ in 0..40 {
        app.wait_for_jobs();
        d.frame(&mut app);
        if app
            .notes
            .shown
            .iter()
            .any(|s| s.text == "3 change(s) applied")
        {
            break;
        }
    }
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text == "3 change(s) applied"),
        "{:?}",
        app.notes.shown.iter().map(|s| &s.text).collect::<Vec<_>>()
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("dir2/file.txt")).unwrap(),
        "text",
        "copied before the rename"
    );
    assert!(dir.join("dir1/moved.txt").is_file() && !dir.join("dir1/file.txt").exists());
    let left: Vec<String> = std::fs::read_dir(dir.join("dir1"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["moved.txt"], "nothing put aside is left");
    assert!(d.line_rows().iter().all(|r| !r.contains("~gone")));
    std::fs::remove_dir_all(&dir).ok();
}

/// A delete that cannot take everything — a program running from the
/// directory, a folder that refuses — is an error toast saying what is
/// left and where: put back under its own name, where the listing shows
/// it, for the user to free and delete again. Nothing stays hidden as
/// `.~gone N~`.
#[test]
fn a_delete_that_cannot_take_everything_puts_the_rest_back() {
    let dir = std::env::temp_dir().join(format!("kawoosh-dir-held-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("big/held")).unwrap();
    for i in 0..20 {
        std::fs::write(dir.join(format!("big/f{i}")), "x").unwrap();
    }
    // Something keeps a file there: a running program's own executable
    // on Windows, a folder whose entries cannot be unlinked elsewhere.
    #[cfg(windows)]
    let mut holder = {
        let exe = dir.join("big/held/ping.exe");
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &exe).unwrap();
        kawoosh_systems::spawn::spawn(
            std::process::Command::new(&exe)
                .args(["-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null()),
        )
        .unwrap()
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(dir.join("big/held/kept"), "k").unwrap();
        std::fs::set_permissions(dir.join("big/held"), std::fs::Permissions::from_mode(0o555))
            .unwrap();
    }
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("dir {}", dir.display()));
    assert_eq!(d.line_rows(), ["../", "big/"]);
    d.keys(&mut app, "jdd");
    app.jobs_inline = false;
    ex(&mut d, &mut app, "w");
    d.key(&mut app, "enter", KeyMods::default());
    let failed = |app: &Kawoosh| {
        app.notes
            .shown
            .iter()
            .find(|s| s.text.starts_with("1 of 1 failed"))
            .map(|s| s.text.clone())
    };
    for _ in 0..400 {
        app.wait_for_jobs();
        d.frame(&mut app);
        if failed(&app).is_some() {
            break;
        }
    }
    let said = failed(&app).expect("an error toast");
    assert!(
        said.contains("what is left is back as big; free it and delete again"),
        "{said}"
    );
    assert!(said.contains("1 file left"), "{said}");
    assert!(!said.contains("~gone"), "named as it is now: {said}");
    assert!(
        app.notes
            .shown
            .iter()
            .any(|s| s.text == said && s.level == kawoosh::notify::Level::Error),
        "a toast, at error"
    );
    // Back where it was, with only what was held; nothing aside.
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["big"]);
    assert!(!dir.join("big/f0").exists(), "what could go went");
    assert_eq!(d.line_rows(), ["../", "big/"], "the listing shows it");
    #[cfg(windows)]
    {
        let _ = holder.kill();
        let _ = holder.wait();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ =
            std::fs::set_permissions(dir.join("big/held"), std::fs::Permissions::from_mode(0o755));
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A Lua view's field takes the text keys a Mac types with (Ctrl's
/// word keys elsewhere) as every line does: `<A-BS>` `<A-Del>` a word
/// before, after the caret, `<D-BS>` `<D-Del>` to the start, the end,
/// `<A-Left>` `<A-Right>` `<D-Left>` `<D-Right>` the caret.
#[test]
fn a_lua_field_takes_the_word_and_line_keys() {
    let w = if cfg!(target_os = "macos") { "A" } else { "C" };
    let k = |s: &str| s.replace("W-", &format!("{w}-"));
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "hello\n");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.view("finder", function(ctx)
          return column { ctx.field { name = "q", placeholder = "find" } }
        end, function(ev)
          if ev.kind == "key" and ev.key == "i" then kawoosh.field_focus("finder", "q") end
        end)
        "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "view finder");
    d.frame(&mut app);
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.frame(&mut app);
    let field = app.ed.find_field("lua:finder/q").expect("the field opened");
    assert_eq!(app.focused_mode(), kawoosh_editor::Mode::Insert);
    d.keys(&mut app, "src/app.rs main");
    let text = |app: &Kawoosh| app.ed.field_text(field).unwrap_or_default();
    d.press(&mut app, &k("<W-BS>"));
    assert_eq!(text(&app), "src/app.rs ");
    d.press(&mut app, &k("<W-Left><W-Left><W-BS>"));
    assert_eq!(text(&app), "src/.rs ");
    d.press(&mut app, &k("<W-Right><D-Del>"));
    assert_eq!(text(&app), "src/.");
    d.press(&mut app, &k("<D-Left><W-Del>"));
    assert_eq!(text(&app), "/.");
    d.press(&mut app, "<D-Right><D-BS>");
    assert_eq!(text(&app), "");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `kawoosh.lsp.server` reads a server as `lsp.NAME` says it and as
/// the builtin table's rows are: `when`, a package to install, a line
/// by platform.
#[test]
fn a_lua_server_is_an_lsp_table() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "*scratch*", "");
    app.run_lua_source(
        "init.lua",
        "kawoosh.lsp.server('mylint', { cmd = 'mylint-lsp', languages = { 'typescript' },\n\
         when = { '.mylint' }, install = { npm = 'mylint-lsp' } })\n\
         kawoosh.lsp.server('mine', { cmd = 'mine-ls', install = { mac = 'brew install mine', linux = 'brew install mine', windows = 'scoop install mine' } })\n",
    );
    let def = |n: &str| {
        app.lsp
            .defs
            .iter()
            .find(|s| s.language == n)
            .unwrap()
            .clone()
    };
    let mylint = def("mylint");
    assert_eq!(mylint.when, [".mylint"]);
    assert_eq!(mylint.package.unwrap().packages, ["mylint-lsp"]);
    let mine = def("mine");
    assert!(mine.package.is_none());
    assert_eq!(
        mine.install,
        if cfg!(windows) {
            "scoop install mine"
        } else {
            "brew install mine"
        }
    );
    assert!(
        app.lsp.defs.iter().any(|s| s.language == "typescript"),
        "the builtin beside"
    );
}

/// A plugin's processes run 32 at a time, the rest waiting their turn
/// in order: a review of two thousand files asks for a `git show` each,
/// and as many children at once would spend the pipes' descriptors. A
/// waiting one killed ends with no code, as a running one does; every
/// other one runs.
#[test]
#[cfg(unix)]
fn a_plugins_processes_wait_their_turn() {
    // The children wait for this file, not a clock: on a loaded machine
    // a short sleep ends before the count below is taken.
    let go = std::env::temp_dir().join(format!("kawoosh-procs-turn-{}", std::process::id()));
    let _ = std::fs::remove_file(&go);
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    app.jobs_inline = false;
    d.frame(&mut app);
    app.run_lua_source(
        "t",
        &r#"done, killed = 0, nil
           local tokens = {}
           for i = 1, 40 do
             tokens[i] = kawoosh.spawn({ "sh", "-c", "while [ ! -e 'GO' ]; do sleep 0.02; done" }, {
               on_exit = function(code)
                 if code == nil then killed = i else done = done + 1 end
               end,
             })
           end
           last = tokens[40]
           kawoosh.echo(table.concat(tokens, " "))"#
            .replace("GO", &go.display().to_string()),
    );
    // The test's own processes, whatever the bundled plugins run beside.
    let mine: std::collections::HashSet<u64> = app
        .ed
        .message
        .split(' ')
        .map(|t| t.parse().unwrap())
        .collect();
    d.frame(&mut app);
    let running = |app: &Kawoosh| {
        app.scripting
            .procs
            .values()
            .filter(|p| mine.contains(&p.token))
            .count()
    };
    let waiting = |app: &Kawoosh| {
        app.scripting
            .queued
            .iter()
            .filter(|(t, _)| mine.contains(t))
            .count()
    };
    assert!(app.scripting.procs.len() <= 32, "32 at once at most");
    assert_eq!(running(&app) + waiting(&app), 40);
    assert!(waiting(&app) >= 8, "the rest waiting");
    let before = waiting(&app);
    app.run_lua_source("t", "kawoosh.kill(last)");
    assert_eq!(waiting(&app), before - 1, "the last one, never started");
    d.frame(&mut app);
    std::fs::write(&go, "").unwrap();
    for _ in 0..200 {
        app.wait_for_jobs();
        d.frame(&mut app);
        if running(&app) + waiting(&app) == 0 {
            break;
        }
    }
    app.run_lua_source("t", "kawoosh.echo(done .. ' ' .. tostring(killed))");
    d.frame(&mut app);
    assert_eq!(
        app.ed.message, "39 40",
        "every other one ran; the waiting one killed"
    );
    let _ = std::fs::remove_file(&go);
}

/// The app going — `:q`, its window's button, ⌘Q, all `teardown` —
/// kills every process a plugin spawned, and what each started, and
/// starts none still waiting its turn: each leads a session of its own,
/// which the window going takes nothing of.
#[test]
#[cfg(unix)]
fn a_plugins_processes_end_as_the_app_quits() {
    use kui_native::App;
    let dir = std::env::temp_dir().join(format!("kawoosh-procs-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    app.jobs_inline = false;
    d.frame(&mut app);
    // Two that leave a `sleep` behind them, and forty more: the last
    // ones wait their turn.
    app.run_lua_source(
        "t",
        &r#"local tokens = {}
           for i = 1, 2 do
             tokens[i] = kawoosh.spawn({ "sh", "-c", "sleep 300 & echo $! > 'DIR/" .. i .. "'; wait" })
           end
           for i = 3, 42 do
             tokens[i] = kawoosh.spawn({ "sh", "-c", "sleep 300" })
           end
           kawoosh.echo(table.concat(tokens, " "))"#
            .replace("DIR", &dir.display().to_string()),
    );
    let mine: std::collections::HashSet<u64> = app
        .ed
        .message
        .split(' ')
        .map(|t| t.parse().unwrap())
        .collect();
    let read = |n: &str| {
        std::fs::read_to_string(dir.join(n))
            .ok()
            .filter(|s| s.ends_with('\n'))
            .and_then(|s| s.trim().parse::<i32>().ok())
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while (read("1").is_none() || read("2").is_none()) && std::time::Instant::now() < until {
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let sleeps = [read("1").expect("a pid"), read("2").expect("a pid")];
    // SAFETY: a signal 0 asks whether the process is there; nothing sent.
    let alive = |&pid: &i32| unsafe { libc::kill(pid, 0) } == 0;
    assert!(sleeps.iter().all(alive), "both sleep");
    assert!(
        app.scripting.queued.iter().any(|(t, _)| mine.contains(t)),
        "some waiting"
    );

    app.teardown();
    assert!(app.scripting.procs.is_empty());
    assert!(app.scripting.queued.is_empty(), "none started later");
    // Reaped by init once their shells are gone: a moment, not at once.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while sleeps.iter().any(alive) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for p in &sleeps {
        assert!(!alive(p), "{p} outlived the app");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A line yanked in a listing that is then closed outright pastes as
/// its entry all the same: the register carries what each tracked line
/// is (its payload), not only which line of which listing it was — so
/// the paste in another listing is a copy, not a new empty file.
#[test]
fn a_line_yanked_in_a_listing_since_closed_is_still_its_entry() {
    let dir = std::env::temp_dir().join(format!("kawoosh-yankclose-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("a/f.txt"), "text").unwrap();
    let mut d = Drive::new(1200.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("dir {}", dir.join("a").display()),
    );
    assert_eq!(d.line_rows(), ["../", "f.txt"]);
    d.keys(&mut app, "jyy");
    d.frame(&mut app);
    // b in a buffer of its own, and a's listing closed.
    ex(
        &mut d,
        &mut app,
        &format!("dir! {}", dir.join("b").display()),
    );
    app.run_lua_source(
        "t",
        &format!(
            r#"for _, h in ipairs(kawoosh.buf.list()) do
                 if kawoosh.buf.name(h) == "dir: {}" then kawoosh.buf.close(h, {{ force = true }}) end
               end"#,
            dir.join("a").display()
        ),
    );
    d.frame(&mut app);
    assert!(
        !app.ed.buffers.iter().any(|(_, b)| b.name.ends_with("/a")),
        "a's listing closed"
    );
    d.keys(&mut app, "p");
    d.frame(&mut app);
    assert_eq!(d.line_rows(), ["../", "f.txt"]);
    let e: Vec<String> = d.row_extras();
    assert!(e[1].contains("← copy from "), "{e:?}");
    ex(&mut d, &mut app, "w");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(
        std::fs::read_to_string(dir.join("b/f.txt")).unwrap(),
        "text"
    );
    assert!(dir.join("a/f.txt").is_file(), "a copy, the source kept");
    std::fs::remove_dir_all(&dir).ok();
}

/// A click on a Lua view where none of its nodes asks for one takes the
/// keys to its pane: the column the view draws in says so itself
/// (`Msg::LuaPane`, kui ADR 0047).
#[test]
fn a_click_on_a_lua_view_takes_the_keys_to_its_pane() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "text\n");
    app.run_lua_source(
        "init",
        r#"
        kawoosh.view("still", function()
          return column { pad = 8, text("nothing to press") }
        end)
        "#,
    );
    d.frame(&mut app);
    let editor = app.layout.focused();
    ex(&mut d, &mut app, "view still");
    settle(&mut d, &mut app);
    let view = app.layout.focused();
    assert_ne!(view, editor);
    app.layout.focus(editor);
    d.frame(&mut app);
    let words = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some("nothing to press"))
        .expect("the view drew")
        .rect;
    d.click(&mut app, words.x + words.w / 2.0, words.y + words.h / 2.0);
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), view, "the view's pane has the keys");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `kawoosh.open`'s line is a whole number: `3.0` is line 3, and `2.5`
/// is the caller's error, said — under mlua 0.12.2 it was dropped and
/// the file opened at its top.
#[test]
fn open_takes_a_whole_line_and_says_a_fractional_one() {
    let dir = std::env::temp_dir().join(format!("kawoosh-open-line-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("five.txt");
    std::fs::write(&file, "1\n2\n3\n4\n5\n").unwrap();
    let path = file.display().to_string().replace('\\', "\\\\");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    d.frame(&mut app);
    app.run_lua_source(
        "t",
        &format!(
            r#"local ok, err = pcall(kawoosh.open, "{path}", {{ line = 2.5 }})
               kawoosh.echo(tostring(ok) .. " " .. tostring(err))"#
        ),
    );
    assert!(
        app.ed.message.starts_with("false") && app.ed.message.contains("kawoosh.open: line"),
        "{}",
        app.ed.message
    );
    app.run_lua_source("t", &format!(r#"kawoosh.open("{path}", {{ line = 3.0 }})"#));
    app.wait_for_open();
    settle(&mut d, &mut app);
    let v = app.focused_view().expect("the file open");
    let b = app.ed.buffer_of(v);
    assert_eq!(b.name, "five.txt");
    assert_eq!(b.line_of(app.ed.views[v].sels.primary().head), 2, "line 3");
    std::fs::remove_dir_all(&dir).ok();
}

/// A context set to a fraction is whole lines: the search's parts take
/// lines, where `2.5` raised under mlua 0.12.2 (the setting says
/// integer, and nothing makes it one).
#[test]
fn a_fractional_search_context_is_whole_lines() {
    let dir = std::env::temp_dir().join(format!("kawoosh-search-context-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text: String = (1..=30).map(|i| format!("row {i}\n")).collect();
    std::fs::write(dir.join("rows.txt"), &text).unwrap();
    std::fs::write(dir.join(".ignore"), "").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = app_with_lua(&mut d, "t", "");
    app.set_cwd(&dir);
    d.frame(&mut app);
    app.run_lua_source("t", r#"kawoosh.opt("search.context", 2.5)"#);
    ex(&mut d, &mut app, "search project row 15");
    for _ in 0..20 {
        d.advance(0.05);
        d.frame(&mut app);
    }
    assert!(
        !app.ed.message.contains("integer"),
        "the search failed: {}",
        app.ed.message
    );
    let shown: String = app
        .ed
        .multis
        .keys()
        .map(|id| &app.ed.buffers[*id])
        // The search field also contains "row 15"; inspect its results.
        .find(|b| b.name == "*search*" || b.name.starts_with("*search:"))
        .map(|b| b.text())
        .unwrap_or_default();
    assert!(
        shown.contains("row 13") && shown.contains("row 17"),
        "two lines each side: {shown}"
    );
    assert!(!shown.contains("row 12\n"), "not three: {shown}");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// `gX` in a listing (`:dir reveal`): the entry under the caret handed
/// to the OS's file manager, selected in the listed directory; on
/// `../` the listed directory's own entries; a line not written yet is
/// nothing there, said, and nothing is handed over. Off a listing the
/// command is refused. The paths are kept (`revealed`), no Finder
/// opened.
#[test]
fn a_listing_shows_its_entry_in_the_file_manager() {
    let dir = std::env::temp_dir().join(format!("kawoosh-reveal-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let file = dir.join("f.txt");
    std::fs::write(&file, "x").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&file);
    app.jobs_inline = true;
    app.revealed = Some(Vec::new());
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let manager = kawoosh::links::file_manager();
    let shown = |p: &std::path::Path| kawoosh_systems::fs::abbreviate_home(p);

    ex(&mut d, &mut app, "dir reveal");
    assert_eq!(app.ed.message, "dir reveal: only in a dir buffer");

    // `-` lists the directory, the caret on the file.
    d.keys(&mut app, "-");
    d.keys(&mut app, "gX");
    assert_eq!(app.revealed.as_deref(), Some(&[(file.clone(), false)][..]));
    assert_eq!(
        app.ed.message,
        format!("shown in {manager}: {}", shown(&file))
    );
    // A directory's line is shown as itself, selected.
    d.keys(&mut app, "k");
    d.keys(&mut app, "gX");
    assert_eq!(app.revealed.as_ref().unwrap()[1], (dir.join("sub"), false));
    // `../`: the listed directory's own entries.
    d.keys(&mut app, "gg");
    d.keys(&mut app, "gX");
    assert_eq!(app.revealed.as_ref().unwrap()[2], (dir.clone(), true));
    // A line typed in is not on disk until `:w`.
    d.keys(&mut app, "Gonew.txt");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "gX");
    assert_eq!(app.revealed.as_ref().map(Vec::len), Some(3));
    assert_eq!(
        app.ed.message,
        format!("{}: not there", shown(&dir.join("new.txt")))
    );
    std::fs::remove_dir_all(&dir).ok();
}
