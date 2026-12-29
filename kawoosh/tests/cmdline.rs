//! The command line's completion: in place, a ghost after the caret,
//! on the buffer completion's keys — `<C-n>`/`<C-p>` cycling, `<Tab>`
//! taking; commands, paths, buffers.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh_editor::Mode;
use kui_native::KeyMods;

fn texts(d: &Drive) -> Vec<String> {
    d.core
        .nodes()
        .iter()
        .filter_map(|n| n.text.clone())
        .collect()
}

fn tab(d: &mut Drive, app: &mut Kawoosh) {
    d.key(app, "tab", KeyMods::default());
}

/// The directories the prompt asked for listed — on a job, the
/// candidates there as it lands — and a frame drawn with them.
fn listed(d: &mut Drive, app: &mut Kawoosh) {
    app.wait_for_jobs();
    d.frame(app);
}

/// `<Esc><Esc>`: the first is normal mode in the prompt's field, the
/// second leaves it.
fn leave(d: &mut Drive, app: &mut Kawoosh) {
    d.key(app, "escape", KeyMods::default());
    assert!(app.ed.prompt_view().is_some(), "one <Esc> is normal mode");
    d.key(app, "escape", KeyMods::default());
    assert!(app.ed.prompt_view().is_none(), "two leave");
}

#[test]
fn buffer_completion_opens_the_selected_file() {
    let dir = std::env::temp_dir().join(format!("kawoosh-buffers-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("other dir")).unwrap();
    for name in ["main.txt", "other dir/main.txt", "delete"] {
        std::fs::write(dir.join(name), name).unwrap();
    }
    let mut app = Kawoosh::new("old-main.txt", "old-main.txt");
    app.set_cwd(&dir);
    let mut d = Drive::new(900.0, 500.0);
    app.open(&dir.join("main.txt"));
    d.frame(&mut app);
    let text = |app: &Kawoosh| app.ed.buffer_of(app.focused_view().unwrap()).text();
    d.press(&mut app, ":b 1<CR>");
    assert_eq!(text(&app), "old-main.txt");
    d.keys(&mut app, ":b mai");
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap(), "b main.txt");
    d.press(&mut app, "<CR>");
    assert_eq!(text(&app), "main.txt");

    app.open(&dir.join("other dir/main.txt"));
    d.frame(&mut app);
    d.press(&mut app, ":b 1<CR>");
    assert_eq!(text(&app), "old-main.txt");
    d.keys(&mut app, ":b mai");
    let choices = &app.cmd_completion.as_ref().unwrap().candidates;
    assert_eq!(choices.len(), 3);
    assert!(choices[0].ends_with("main.txt"));
    assert!(choices[1].contains("other dir"));
    d.press(&mut app, "<C-n>");
    tab(&mut d, &mut app);
    d.press(&mut app, "<CR>");
    assert_eq!(text(&app), "other dir/main.txt");

    // A file named like a subcommand must not run that subcommand.
    app.open(&dir.join("delete"));
    d.frame(&mut app);
    d.press(&mut app, ":b 1<CR>");
    assert_eq!(text(&app), "old-main.txt");
    // A temporary directory such as "complete" can match "lete" in
    // the absolute paths of the other buffers. Select the intended file.
    d.keys(&mut app, ":b lete");
    let choices = &app.cmd_completion.as_ref().unwrap().candidates;
    let file = choices
        .iter()
        .position(|path| path.ends_with("delete"))
        .unwrap();
    for _ in 0..file {
        d.press(&mut app, "<C-n>");
    }
    d.press(&mut app, "<Tab><CR>");
    assert_eq!(app.ed.listed_buffers().len(), 4);
    assert_eq!(text(&app), "delete");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_command_line_completes_commands_paths_and_buffers() {
    let dir = std::env::temp_dir().join(format!("kawoosh-cmdline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join(".hidden"), "").unwrap();
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    let ext = app.attach_lua().unwrap();
    let mut d = Drive::new(900.0, 500.0);
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    d.frame(&mut app);

    // A command: the ghost is the first candidate's rest, drawn dim;
    // `<C-n>` and `<C-p>` move the ghost through the candidates and
    // leave the line alone, `<Tab>` takes the current one. `<S-Tab>`
    // is nothing to the completion.
    d.keys(&mut app, ":v");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("iew"));
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("iew")),
        "the ghost is on the strip"
    );
    d.press(&mut app, "<C-n>");
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        "v",
        "cycling does not take"
    );
    assert_eq!(app.cmdline_ghost().as_deref(), Some("ne"));
    d.press(&mut app, "<C-n>");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("new"));
    d.press(&mut app, "<C-n>");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("s"));
    d.press(&mut app, "<C-n>");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("split"));
    d.press(&mut app, "<C-p>");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("s"));
    d.press(&mut app, "<C-p>");
    d.press(&mut app, "<C-p>");
    d.press(&mut app, "<C-p>");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("iew"));
    d.press(&mut app, "<C-p>");
    let last = app
        .cmd_completion
        .as_ref()
        .unwrap()
        .candidates
        .last()
        .cloned()
        .unwrap();
    assert_eq!(
        app.cmdline_ghost().as_deref(),
        last.strip_prefix('v'),
        "wraps"
    );
    d.key(&mut app, "tab", KeyMods::NONE.with_shift());
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), "v");
    assert_eq!(app.cmdline_ghost().as_deref(), last.strip_prefix('v'));
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), last);
    assert_eq!(app.cmdline_ghost(), None, "taken whole");
    leave(&mut d, &mut app);
    assert!(app.cmd_completion.is_none(), "cleared with the prompt");

    // `<Tab>` on a taken candidate goes on to the candidates past it —
    // the longer spellings — and `<C-y>` takes like `<Tab>`.
    d.keys(&mut app, ":bu");
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), "buffer");
    assert_eq!(app.cmdline_ghost(), None);
    d.press(&mut app, "<C-n>");
    let ghost = app.cmdline_ghost().unwrap();
    assert!(!ghost.is_empty());
    d.press(&mut app, "<C-y>");
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        format!("buffer{ghost}")
    );
    leave(&mut d, &mut app);

    // From visual mode the line starts `'<,'>` (substitute.md Decision
    // 2), and the command after it completes as on a line of its own.
    d.keys(&mut app, "v:ali");
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), "'<,'>ali");
    let ghost = app.cmdline_ghost().unwrap_or_default();
    assert!(ghost.starts_with("gn"), "{ghost:?}");
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        format!("'<,'>ali{ghost}")
    );
    leave(&mut d, &mut app);
    d.press(&mut app, "<Esc>");
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);

    // A path: the directory's entries, hidden ones only asked for; one
    // candidate taken goes on into what it opens. After the command's
    // word, before a letter, the first is suggested and the row is up.
    d.keys(&mut app, ":e ");
    listed(&mut d, &mut app);
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(app.cmdline_ghost(), Some(format!("src{sep}")));
    let cands = app.cmd_completion.as_ref().unwrap().candidates.clone();
    assert_eq!(
        cands,
        [format!("src{}", std::path::MAIN_SEPARATOR), "a.txt".into()]
    );
    d.press(&mut app, "<C-n>");
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        "e a.txt",
        "the cycled-to candidate is taken"
    );
    leave(&mut d, &mut app);
    d.keys(&mut app, ":e s");
    listed(&mut d, &mut app);
    assert_eq!(app.cmdline_ghost(), Some(format!("rc{sep}")));
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        format!("e src{sep}")
    );
    listed(&mut d, &mut app);
    assert_eq!(
        app.cmdline_ghost().as_deref(),
        Some("main.rs"),
        "the one candidate opened onto its entries"
    );
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        format!("e src{sep}main.rs")
    );
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(d.line_rows()[0], "fn main() {}");
    d.keys(&mut app, ":e .h");
    listed(&mut d, &mut app);
    assert_eq!(app.cmdline_ghost().as_deref(), Some("idden"));
    leave(&mut d, &mut app);

    // A buffer, by prefix then by substring.
    d.keys(&mut app, ":b a");
    assert_eq!(app.cmdline_ghost().as_deref(), Some(".txt"));
    leave(&mut d, &mut app);
    d.keys(&mut app, ":b ain");
    assert_eq!(app.cmd_completion.as_ref().unwrap().candidates, ["main.rs"]);
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), "b main.rs");
    leave(&mut d, &mut app);

    // A Lua command completes like any other, and what it declared its
    // argument to be is what the command line completes and what the
    // command gets — a path, resolved. A kind that is not one is refused
    // by name.
    app.run_lua_source(
        "t",
        r#"
        kawoosh.command("visit", function(ctx)
          kawoosh.echo("visit " .. ctx.args[1] .. " " .. (ctx.args[2] or ""))
        end, { args = { "path", "text" } })
        local ok, err = pcall(kawoosh.command, "bad", function() end, { args = { "thing" } })
        assert(not ok and tostring(err):find("unknown argument kind `thing`", 1, true), tostring(err))
        "#,
    );
    d.keys(&mut app, ":visit s");
    listed(&mut d, &mut app);
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(app.cmdline_ghost(), Some(format!("rc{sep}")));
    tab(&mut d, &mut app);
    d.keys(&mut app, " ~/x");
    assert_eq!(app.cmdline_ghost(), None, "text is not completed");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(
        app.ed.message,
        format!("visit {} ~/x", dir.join("src").display()),
        "the path resolved, the text as typed"
    );
    // A command with subcommands offers them the moment its word is
    // followed by a space, the row drawn before a letter is typed.
    d.keys(&mut app, ":memory ");
    let cands = app.cmd_completion.as_ref().unwrap().candidates.clone();
    assert!(
        cands.iter().any(|c| c == "forget") && cands.iter().any(|c| c == "pin"),
        "{cands:?}"
    );
    assert!(app.cmdline_ghost().is_some(), "the first suggested");
    assert!(texts(&d).iter().any(|t| t == "forget"), "the row is drawn");
    leave(&mut d, &mut app);
    // `<Tab>` with nothing to complete is not a character.
    d.keys(&mut app, ":dir");
    assert_eq!(app.cmdline_ghost().as_deref(), None);
    tab(&mut d, &mut app);
    tab(&mut d, &mut app);
    assert!(
        app.ed.prompt_text().unwrap_or_default().starts_with("dir"),
        "{}",
        app.ed.prompt_text().unwrap_or_default()
    );
    leave(&mut d, &mut app);
    d.keys(&mut app, ":echo x");
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), "echo x");
    leave(&mut d, &mut app);

    // A subcommand completes as its parent's first word — the shell's
    // `:memory forget`, a plugin's `:dir cd` — and what follows it
    // completes as the subcommand's own; a subcommand and the parent's
    // first argument are offered side by side.
    d.keys(&mut app, ":memory ");
    assert_eq!(
        app.cmd_completion.as_ref().unwrap().candidates,
        [
            "all",
            "clear",
            "commands",
            "dismissed",
            "files",
            "filter",
            "forget",
            "global",
            "jumps",
            "origin",
            "pin",
            "pins",
            "recall",
            "recent",
            "scope",
            "searches",
            "texts",
            "workspace"
        ]
    );
    d.keys(&mut app, "fo");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("rget"));
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap_or_default(), "memory forget");
    leave(&mut d, &mut app);
    d.keys(&mut app, ":settings re");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("load"));
    leave(&mut d, &mut app);

    // Past an option's path, after a `=` or a space, its value: the
    // families kui can see for `font.family` (the monospaced first, not
    // the OS's `.` ones — and no user's folder, the config not loaded,
    // so every one the machine's, in its order), the rest of the line the
    // token, spaces and all; a one-of's words, the value it has first;
    // a flag's `true` and `false`.
    d.keys(&mut app, ":set font.fam");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("ily"));
    leave(&mut d, &mut app);
    let fonts: Vec<_> = d
        .core
        .system_fonts()
        .into_iter()
        .filter(|f| !f.family.starts_with('.'))
        .collect();
    let families: Vec<String> = fonts
        .iter()
        .filter(|f| f.monospaced)
        .chain(fonts.iter().filter(|f| !f.monospaced))
        .map(|f| f.family.clone())
        .collect();
    d.keys(&mut app, ":set font.family ");
    let c = app.cmd_completion.clone().unwrap();
    assert_eq!(c.start, "set font.family ".len());
    assert_eq!(
        c.candidates, families,
        "the monospaced first, the OS's hidden faces left out"
    );
    leave(&mut d, &mut app);
    // `:font NAME` the same, the rest of the line.
    d.keys(&mut app, ":font ");
    let c = app.cmd_completion.clone().unwrap();
    assert_eq!(c.start, "font ".len());
    assert_eq!(c.candidates, families);
    leave(&mut d, &mut app);
    if let Some(spaced) = families.iter().find(|f| f.contains(' ')) {
        let (head, _) = spaced.split_once(' ').unwrap();
        d.keys(&mut app, &format!(":set font.family={head} "));
        let c = app.cmd_completion.clone().unwrap();
        assert_eq!(c.start, "set font.family=".len());
        assert!(c.candidates.contains(spaced), "{:?}", c.candidates);
        tab(&mut d, &mut app);
        assert!(
            app.ed
                .prompt_text()
                .unwrap_or_default()
                .starts_with(&format!("set font.family={head} ")),
        );
        leave(&mut d, &mut app);
    }
    d.keys(&mut app, ":set theme.appearance=");
    assert_eq!(
        app.cmd_completion.as_ref().unwrap().candidates,
        ["system", "dark", "light"]
    );
    d.keys(&mut app, "d");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("ark"));
    leave(&mut d, &mut app);
    d.keys(&mut app, ":set expandtab ");
    assert_eq!(
        app.cmd_completion.as_ref().unwrap().candidates,
        ["true", "false"]
    );
    leave(&mut d, &mut app);
    d.keys(&mut app, ":dir ");
    listed(&mut d, &mut app);
    let cands = app.cmd_completion.as_ref().unwrap().candidates.clone();
    assert_eq!(
        cands,
        [
            "cd",
            "chmod",
            "chown",
            "close",
            "copy",
            "enter",
            "here",
            "hidden",
            "join",
            "preview",
            "refresh",
            "reveal",
            "sizes",
            "sort",
            &format!("src{sep}"),
            "a.txt"
        ],
        "the subcommands, then the path"
    );
    d.keys(&mut app, "c");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("d"));
    leave(&mut d, &mut app);
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// The prompt is a field — the editor's own line — so its keys are the
/// editor's: `<Esc>` is normal mode over the line, where `b`, `ciw`,
/// `0`, `D` and `u` work, the status shows the field's mode, and the
/// strip draws the line with a block caret; `<Esc>` again leaves. A
/// paste with a newline in it is one line. `<C-u>` clears in insert
/// mode; `<BS>` on an empty line leaves.
#[test]
fn the_prompt_is_a_field_with_modes_and_motions() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "hello\n");
    d.frame(&mut app);
    // One caret on the screen: the buffer's, in insert mode, is a bar
    // — then the prompt opens and the buffer pane draws none.
    let bars = |d: &Drive| {
        d.core
            .nodes()
            .iter()
            .filter(|n| n.float && n.rect.w == 2.0)
            .count()
    };
    d.keys(&mut app, "i");
    d.frame(&mut app);
    assert_eq!(bars(&d), 1, "the buffer's bar caret");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, ":echo hello world");
    d.frame(&mut app);
    assert_eq!(bars(&d), 1, "the prompt's alone");
    let field = app.ed.prompt_view().unwrap();
    assert_eq!(app.ed.mode(field), Mode::Insert);
    assert_eq!(app.focused_mode(), Mode::Insert);
    assert!(texts(&d).iter().any(|t| t == "INS"), "{:?}", texts(&d));
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(app.ed.mode(field), Mode::Normal);
    assert!(texts(&d).iter().any(|t| t == "NOR"));
    assert!(app.ed.prompt_view().is_some(), "still open");
    d.keys(&mut app, "bciwthere");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("echo hello there"));
    assert_eq!(app.ed.mode(field), Mode::Insert);
    // Undo in the field.
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "u");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("echo hello world"));
    d.press(&mut app, "<C-r>");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("echo hello there"));
    // `<CR>` in normal mode submits too.
    d.key(&mut app, "enter", KeyMods::default());
    assert!(app.ed.prompt_view().is_none());
    assert_eq!(app.ed.message, "hello there");
    assert_eq!(app.focused_mode(), Mode::Normal, "the buffer's own mode");
    // The buffer is untouched by any of it.
    assert_eq!(d.line_rows()[0], "hello");
    assert_eq!(
        app.ed.listed_buffers().len(),
        1,
        "a field is not a buffer to list"
    );

    // Pasted text with a newline is one line; `<C-u>` clears; `<BS>`
    // on an empty line leaves.
    d.keys(&mut app, ":");
    let v = app.focused_view().unwrap();
    app.ed.paste_text(v, "echo a\nb");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("echo a b"));
    d.press(&mut app, "<C-u>");
    assert_eq!(app.ed.prompt_text().as_deref(), Some(""));
    d.key(&mut app, "backspace", KeyMods::default());
    assert!(app.ed.prompt_view().is_none());
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// Many candidates are a strip that scrolls: each at its own width, not
/// squeezed to share the row, and the current one in view as `<C-n>`
/// walks past the edge.
#[test]
fn the_candidates_scroll_and_keep_their_width() {
    let dir = std::env::temp_dir().join(format!("kawoosh-cands-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..30 {
        std::fs::write(dir.join(format!("a-rather-long-name-{i:02}.txt")), "").unwrap();
    }
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "");
    app.set_cwd(&dir);
    d.frame(&mut app);
    d.keys(&mut app, ":e ");
    // The directory is listed on a job: waited for, or under load the
    // `<C-n>`s walk no candidates and none is current.
    listed(&mut d, &mut app);
    for _ in 0..24 {
        d.press(&mut app, "<C-n>");
    }
    for _ in 0..8 {
        d.advance(0.05);
        d.frame(&mut app);
    }
    let current = app
        .cmd_completion
        .as_ref()
        .unwrap()
        .current()
        .unwrap()
        .to_string();
    let r = d
        .core
        .nodes()
        .iter()
        .find(|n| n.text.as_deref() == Some(current.as_str()))
        .map(|n| n.rect)
        .expect("the current candidate drawn");
    assert!(r.w > 120.0, "at its own width: {r:?}");
    assert!(r.x >= 0.0 && r.x + r.w <= 900.5, "in view: {r:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A line wider than the window scrolls sideways in the command line,
/// under the caret (reported 2026-09-29): the line was as wide as its
/// text and spilled past both of the window's edges, the strip centred
/// on it and the `:` gone off the left. The sigil stays where it is,
/// the caret in the window: at the end while typing, the start on `0`.
#[test]
fn a_long_command_line_scrolls_sideways_under_the_caret() {
    // Unframed: keys go in with no frame between them, as keys faster
    // than frames — a paste, a script's keystrokes — do.
    let mut d = Drive(kui_native::testing::Drive::new(
        kui_native::system::new_core(),
        400.0,
        300.0,
    ));
    let mut app = Kawoosh::new("*scratch*", "hello\n");
    d.frame(&mut app);
    let long =
        "echo kawoosh/src/some/deeply/nested/directory/with/a/rather/long/name/in/it/file.rs";
    // The line typed before the field's first frame, then frames only
    // while one is asked for, as the driver paces them: the scroll
    // lands without another key.
    d.keys(&mut app, ":");
    d.keys(&mut app, long);
    d.frame(&mut app);
    for _ in 0..4 {
        if !d.core.animating() {
            break;
        }
        d.frame(&mut app);
    }
    let nodes = d.core.nodes();
    let sigil = nodes
        .iter()
        .find(|n| n.text.as_deref() == Some(":"))
        .expect("the sigil");
    assert_eq!(sigil.rect.x, 8.0, "the sigil where it is: {:?}", sigil.rect);
    let bar = nodes
        .iter()
        .find(|n| n.float && n.rect.w == 2.0)
        .expect("the bar caret");
    assert!(
        bar.rect.x >= sigil.rect.x + sigil.rect.w && bar.rect.x + bar.rect.w <= 400.0,
        "the caret in the window: {:?}",
        bar.rect
    );
    let line = |d: &Drive| {
        d.core
            .nodes()
            .into_iter()
            .find(|n| n.text.as_deref().is_some_and(|t| t.starts_with("echo")))
            .expect("the line's text")
            .rect
    };
    assert!(line(&d).x < sigil.rect.x, "scrolled left: {:?}", line(&d));
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "0");
    d.frame(&mut app);
    d.frame(&mut app);
    let x = line(&d).x;
    assert!(
        x > sigil.rect.x && x < sigil.rect.x + 40.0,
        "back at the start, after the sigil: {x}"
    );
}

/// The text keys a Mac types with (Ctrl's word keys elsewhere) reach
/// every place text is typed, as the keyboard sends them: insert mode
/// in a buffer, the prompt's line and a pane's field (the memory's
/// filter) — `<A-BS>` `<A-Del>` a word before, after the caret,
/// `<D-BS>` `<D-Del>` to the line's start, end, `<A-Left>` `<A-Right>`
/// `<D-Left>` `<D-Right>` the caret by a word, to an end.
#[test]
fn the_word_and_line_keys_reach_insert_mode_the_prompt_and_a_field() {
    let w = if cfg!(target_os = "macos") { "A" } else { "C" };
    let k = |s: &str| s.replace("W-", &format!("{w}-"));
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "one two three\n");
    d.frame(&mut app);
    d.keys(&mut app, "A");
    d.press(&mut app, &k("<W-BS><W-Left><D-BS>"));
    d.press(&mut app, &k("<D-Right><W-Left><W-Left><W-Del>"));
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), " \n");
    d.key(&mut app, "escape", KeyMods::default());
    assert!(app.ed.memory.head().is_none(), "nothing remembered");

    d.keys(&mut app, ":echo one two");
    d.press(&mut app, &k("<W-BS>"));
    assert_eq!(app.ed.prompt_text().as_deref(), Some("echo one "));
    d.press(&mut app, &k("<D-Left><W-Right><W-Del>"));
    assert_eq!(app.ed.prompt_text().as_deref(), Some("echo "));
    d.press(&mut app, "<D-Right><D-BS>");
    assert_eq!(app.ed.prompt_text().as_deref(), Some(""));
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    assert!(app.ed.prompt_view().is_none());

    d.keys(&mut app, "yy mm");
    d.frame(&mut app);
    d.keys(&mut app, "/");
    d.frame(&mut app);
    let field = app
        .memory_pane
        .filter_focused()
        .expect("the filter's field");
    d.keys(&mut app, "row two");
    d.press(&mut app, &k("<W-Left><D-Del>"));
    assert_eq!(app.ed.field_text(field).as_deref(), Some("row "));
    d.press(&mut app, &k("<D-Left><W-Del>"));
    assert_eq!(app.ed.field_text(field).as_deref(), Some(" "));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// What completes is the word before the caret: a caret moved back
/// inside a word offers nothing (the ghost was drawn there, a value's
/// `false` in the middle of `markdown.render`); one moved back after a
/// word completes it, the text after the caret kept and the caret
/// after what was taken.
#[test]
fn the_completion_reads_up_to_the_caret() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "");
    d.frame(&mut app);
    d.keys(&mut app, ":set markdown.render ");
    assert!(app.cmdline_ghost().is_some(), "a value at the end");
    for _ in 0.."markdown.render ".len() {
        d.press(&mut app, "<Left>");
    }
    assert_eq!(app.ed.prompt_caret(), Some("set ".len()));
    assert_eq!(app.cmdline_ghost(), None, "inside a word, nothing");
    assert!(app.cmd_completion.is_none());
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().as_deref(),
        Some("set markdown.render "),
        "nothing taken"
    );
    leave(&mut d, &mut app);

    d.keys(&mut app, ":set mark true");
    for _ in 0.." true".len() {
        d.press(&mut app, "<Left>");
    }
    let ghost = app.cmdline_ghost().expect("the path before the caret");
    let cand = format!("mark{ghost}");
    assert!(cand.starts_with("markdown."), "{cand}");
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().unwrap_or_default(),
        format!("set {cand} true")
    );
    assert_eq!(app.ed.prompt_caret(), Some("set ".len() + cand.len()));
    leave(&mut d, &mut app);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A space that is more than a byte — a no-break space, what Option+Space
/// types on a Mac — ends a word as any space does, and the word after it
/// starts past all of it: the line is not cut inside the character.
#[test]
fn a_wide_space_ends_a_word_whole() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "");
    d.frame(&mut app);
    for line in [":compile cargo\u{a0}", ":e a\u{a0}", ":set\u{2003}mark"] {
        d.keys(&mut app, line);
        assert!(app.ed.prompt_view().is_some(), "{line:?}");
        leave(&mut d, &mut app);
    }
    d.keys(&mut app, ":set\u{a0}markdown.ren");
    assert_eq!(app.cmdline_ghost().as_deref(), Some("der"));
    leave(&mut d, &mut app);
}

/// A `:s` is previewed in the pane as it is typed (substitute.md
/// Decision 1): once the replacement is begun each match the line would
/// take has its replacement drawn after it, beside the line's own text
/// and not in it; the buffer is untouched until `<CR>`, and `<Esc>`
/// takes the replacements off the pane.
#[test]
fn a_substitution_is_previewed_in_the_pane_as_it_is_typed() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "alpha beta alpha\nalpha\ngamma\n");
    d.frame(&mut app);
    d.keys(&mut app, ":s/alpha");
    d.frame(&mut app);
    assert_eq!(d.row_extras()[0], "", "the pattern alone puts nothing in");
    d.keys(&mut app, "/OMEGA");
    d.frame(&mut app);
    assert_eq!(d.line_rows()[0], "alpha beta alpha", "the line's own text");
    assert_eq!(d.row_extras()[0], "OMEGA", "the first match's replacement");
    assert_eq!(
        d.row_extras()[1],
        "",
        "not the next line's: `:s` is this line"
    );
    // Every line, every match.
    d.press(&mut app, "<C-u>");
    d.keys(&mut app, "%s/alpha/OMEGA/g");
    d.frame(&mut app);
    assert_eq!(d.row_extras()[0], "OMEGAOMEGA");
    assert_eq!(d.row_extras()[1], "OMEGA");
    let view = app.ed.prompt_from().unwrap();
    assert_eq!(
        app.ed.buffer_of(view).text(),
        "alpha beta alpha\nalpha\ngamma\n"
    );
    leave(&mut d, &mut app);
    d.frame(&mut app);
    assert_eq!(d.row_extras()[0], "");
    assert_eq!(d.line_rows()[0], "alpha beta alpha");
    d.keys(&mut app, ":%s/alpha/OMEGA/g");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(d.line_rows()[..3], ["OMEGA beta OMEGA", "OMEGA", "gamma"]);
    assert_eq!(d.row_extras()[0], "");
}

/// A `:s` with no match in sight takes the pane to its first match in
/// the range and keeps it there across frames and keys — the caret it
/// leaves alone does not pull it back — and `<Esc>` puts it back; the
/// strip says how many changes `<CR>` would make (substitute.md
/// Decision 5).
#[test]
fn a_substitution_out_of_sight_is_shown_and_counted() {
    let text: String = (0..200)
        .map(|i| if i == 150 { "target here\n" } else { "x\n" })
        .collect();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", &text);
    d.frame(&mut app);
    let view = app.focused_view().unwrap();
    assert_eq!(app.ed.views[view].top, 0);
    d.keys(&mut app, ":%s/target/T");
    d.frame(&mut app);
    d.frame(&mut app);
    let top = app.ed.views[view].top;
    assert!(top > 100 && top <= 150, "line 151 in sight: top {top}");
    assert!(
        d.line_rows().iter().any(|r| r == "target here"),
        "{:?}",
        d.line_rows()
    );
    assert!(
        texts(&d).iter().any(|t| t == "1 change on 1 line"),
        "{:?}",
        texts(&d)
    );
    leave(&mut d, &mut app);
    d.frame(&mut app);
    assert_eq!(app.ed.views[view].top, 0, "put back");
    assert!(!texts(&d).iter().any(|t| t == "1 change on 1 line"));
}

#[test]
fn save_as_keeps_the_whole_typed_path() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("notes");
    let target = dir.path().join("notes final.txt");
    std::fs::write(&prefix, "other document").unwrap();
    let mut app = Kawoosh::new("*scratch*", "delivery");
    app.set_cwd(dir.path());
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.press(&mut app, ":w notes final.txt<CR>");
    app.wait_for_jobs();
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
        Some(&target)
    );
    assert_eq!(std::fs::read_to_string(prefix).unwrap(), "other document");
    assert_eq!(std::fs::read_to_string(target).unwrap(), "delivery");
}

#[cfg(unix)]
#[test]
fn saving_a_path_with_trailing_spaces_preserves_its_shorter_neighbor() {
    for (name, complete) in [("notes final", true), ("notes", false)] {
        let dir = tempfile::tempdir().unwrap();
        let neighbor = dir.path().join(name);
        let target = dir.path().join(format!("{name}  "));
        std::fs::write(&neighbor, "keep\n").unwrap();
        std::fs::write(&target, "target\n").unwrap();
        let mut app = Kawoosh::new("*scratch*", "delivery\n");
        app.set_cwd(dir.path());
        let mut d = Drive::new(900., 500.);
        d.frame(&mut app);
        d.keys(&mut app, &format!(":w {name} "));
        if complete {
            listed(&mut d, &mut app);
            tab(&mut d, &mut app);
        } else {
            d.keys(&mut app, " ");
        }
        assert_eq!(app.ed.prompt_text().unwrap(), format!("w {name}  "));
        d.press(&mut app, "<CR>");
        listed(&mut d, &mut app);
        assert_eq!(std::fs::read_to_string(neighbor).unwrap(), "keep\n");
        assert_eq!(std::fs::read_to_string(target).unwrap(), "delivery\n");
    }
}

#[cfg(windows)]
#[test]
fn a_local_name_ending_in_a_space_cannot_overwrite_a_windows_file() {
    let dir = tempfile::tempdir().unwrap();
    let neighbor = dir.path().join("notes final");
    std::fs::write(&neighbor, "keep\n").unwrap();
    let mut app = Kawoosh::new("*scratch*", "delivery\n");
    app.set_cwd(dir.path());
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.press(&mut app, ":w! notes final <CR>");
    listed(&mut d, &mut app);
    assert_eq!(std::fs::read_to_string(neighbor).unwrap(), "keep\n");
    assert!(
        app.ed.message.contains("trailing space"),
        "{}",
        app.ed.message
    );
}

#[test]
fn completing_a_leading_space_cannot_write_the_shorter_neighbor() {
    let dir = tempfile::tempdir().unwrap();
    let neighbor = dir.path().join("notes");
    let selected = dir.path().join(" notes");
    std::fs::write(&neighbor, "keep\n").unwrap();
    std::fs::write(&selected, "old\n").unwrap();
    let mut app = Kawoosh::new("*scratch*", "delivery\n");
    app.set_cwd(dir.path());
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.keys(&mut app, ":w ");
    listed(&mut d, &mut app);
    let index = app
        .cmd_completion
        .as_ref()
        .unwrap()
        .candidates
        .iter()
        .position(|s| s.ends_with(" notes"))
        .unwrap();
    for _ in 0..index {
        d.press(&mut app, "<C-n>");
    }
    tab(&mut d, &mut app);
    d.press(&mut app, "<CR>");
    listed(&mut d, &mut app);
    assert_eq!(std::fs::read_to_string(neighbor).unwrap(), "keep\n");
    assert_eq!(std::fs::read_to_string(selected).unwrap(), "delivery\n");
}

#[test]
fn compare_and_write_complete_and_keep_repeated_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("notes final.txt");
    let two = dir.path().join("notes  final.txt");
    std::fs::write(&one, "one\n").unwrap();
    std::fs::write(&two, "two\n").unwrap();
    let mut app = Kawoosh::new("*scratch*", "source\n");
    app.set_cwd(dir.path());
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    d.keys(&mut app, ":file compare notes  f");
    listed(&mut d, &mut app);
    tab(&mut d, &mut app);
    assert_eq!(
        app.ed.prompt_text().unwrap(),
        "file compare notes  final.txt"
    );
    d.press(&mut app, "<CR>");
    listed(&mut d, &mut app);
    let diff = app.ed.buffer_of(app.focused_view().unwrap()).text();
    assert!(diff.contains("-source\n+two\n"), "{diff}");
    d.press(&mut app, "q");
    d.keys(&mut app, ":w notes  f");
    listed(&mut d, &mut app);
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap(), "w notes  final.txt");
    d.press(&mut app, "<CR>");
    listed(&mut d, &mut app);
    assert_eq!(std::fs::read_to_string(one).unwrap(), "one\n");
    assert_eq!(std::fs::read_to_string(two).unwrap(), "source\n");
}

#[test]
fn exact_buffer_path_beats_a_longer_display_label() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("a")).unwrap();
    std::fs::create_dir(root.join("b")).unwrap();
    let mut app = Kawoosh::new("*scratch*", "start");
    app.set_cwd(root);
    let mut d = Drive::new(900., 500.);
    for name in ["a/main.txt", "a/main.txt.bak", "b/main.txt.bak"] {
        std::fs::write(root.join(name), name).unwrap();
        app.open(&root.join(name));
        d.frame(&mut app);
    }
    let path = root.join("a/main.txt");
    let original = app.ed.buffer_at(&path).unwrap();
    d.keys(&mut app, &format!(":b {}", path.display()));
    d.press(&mut app, "<CR>");
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, original);
}

#[test]
fn buffer_completion_keeps_repeated_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Kawoosh::new("*scratch*", "start");
    app.set_cwd(dir.path());
    let mut d = Drive::new(900., 500.);
    for name in ["main  task.txt", "main task.txt"] {
        std::fs::write(dir.path().join(name), name).unwrap();
        app.open(&dir.path().join(name));
        d.frame(&mut app);
    }
    let expected = app
        .ed
        .buffer_at(&dir.path().join("main  task.txt"))
        .unwrap();
    d.keys(&mut app, ":b main  t");
    tab(&mut d, &mut app);
    assert_eq!(app.ed.prompt_text().unwrap(), "b main  task.txt");
    d.press(&mut app, "<CR>");
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, expected);
}
