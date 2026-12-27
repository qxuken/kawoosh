//! Milestone 4: terminal panes as `cells`, the escape to normal mode's
//! keys, the scrollback buffer, and `gf` from terminal output.

mod drive;

use drive::{Drive, posix_shell};
use kawoosh::Kawoosh;
use kawoosh::layout::Content;
use kawoosh_editor::{Lookup, Mode};
use kui_native::{InputEvent, KeyMods, Rect, Vec2};

#[test]
fn a_terminal_pane_draws_cells_and_takes_the_escape() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    assert!(matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t));
    app.feed_terminal(t, b"$ echo hi\r\nhi\r\n$ ");
    d.frame(&mut app);
    d.frame(&mut app); // the rect is known now, the grid is sized to it
    let cells = d
        .core
        .nodes()
        .into_iter()
        .filter(|n| n.kind == kui_native::NodeKind::Cells)
        .count();
    assert_eq!(cells, 1, "one cells node for the terminal pane");
    let term = &app.terms.map[&t];
    assert!(
        term.size().cols > 40 && term.size().rows > 5,
        "sized to the pane: {:?}",
        term.size()
    );
    // The escape, then `<C-w>k`: normal mode's pane command runs,
    // nothing reaches the shell.
    d.press(&mut app, "<C-\\>");
    assert_eq!(app.terms.escape, Some(Vec::new()));
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    assert!(app.terms.escape.is_none());
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    // Back down; the escape and ctrl-n (vim's `<C-\><C-n>`)
    // materialise the scrollback in the terminal's own pane, and `q`
    // gives the pane back.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "j");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Terminal(_))
    ));
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-n>");
    let v = app
        .focused_view()
        .expect("an editor pane with the scrollback");
    let text = app.ed.buffer_of(v).text();
    assert!(text.starts_with("$ echo hi\nhi\n"), "{text:?}");
    assert_eq!(app.layout.visible_panes().len(), 2, "in place, not a split");
    d.keys(&mut app, "q");
    assert!(matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t));
    assert_eq!(app.layout.visible_panes().len(), 2);
    // `:scrollback` is the terminal pane's (`when = terminal`): from the
    // editor pane above, the engine says so and nothing opens.
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    d.keys(&mut app, ":scrollback");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(app.ed.message, "scrollback: only in a terminal pane");
    assert_eq!(app.layout.visible_panes().len(), 2);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The terminal's escape (terminal-keys.md Decision 1): `<C-w>` is the
/// shell's; after `<C-\>` the keys are normal mode's — the which-key
/// open on them, the leader's groups, `:` — `<C-\>` again or `<Esc>`
/// lets it go, a key bound to nothing says so; and
/// `terminal.escape` names another key, or none.
#[test]
fn the_escape_takes_normal_modes_keys_and_is_a_setting() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();
    let on_term = |app: &Kawoosh| matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t);
    sent(&mut app);
    // `<C-w>` reaches the shell: its delete-word.
    d.press(&mut app, "<C-w>");
    assert_eq!(sent(&mut app), b"\x17");
    assert!(on_term(&app));
    // The escape opens the which-key on normal mode's first keys.
    d.press(&mut app, "<C-\\>");
    d.frame(&mut app);
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.label.as_deref() == Some("whichkey")),
        "the which-key after the escape"
    );
    assert!(sent(&mut app).is_empty(), "the escape is not the pty's");
    // The leader's groups: the memory pane, from a terminal.
    d.keys(&mut app, " mm");
    assert!(app.terms.escape.is_none());
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert!(on_term(&app), "back on the terminal");
    // Twice: let go, the pty hearing nothing (`:terminal send` types it).
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-\\>");
    assert!(app.terms.escape.is_none());
    assert!(sent(&mut app).is_empty());
    // `<Esc>` lets it go, and the next key is the shell's again.
    d.press(&mut app, "<C-\\>");
    d.key(&mut app, "escape", KeyMods::default());
    assert!(app.terms.escape.is_none());
    d.keys(&mut app, "j");
    assert_eq!(sent(&mut app), b"j");
    // A key bound to nothing says so.
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<F9>");
    assert_eq!(app.ed.message, "<F9>: not bound");
    assert!(sent(&mut app).is_empty());
    // `:` the command line: `terminal.escape` set to `<C-a>`.
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, ":");
    assert!(app.ed.prompt_view().is_some());
    d.keys(&mut app, "set terminal.escape=<C-a>");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(on_term(&app));
    d.press(&mut app, "<C-\\>");
    assert_eq!(sent(&mut app), b"\x1c", "the old escape is the shell's");
    d.press(&mut app, "<C-a>");
    assert!(sent(&mut app).is_empty(), "the new one is the escape");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    assert!(!on_term(&app), "`<C-a><C-w>k` moved up");
    // Empty: no escape; every key is the pty's.
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.escape",
        kawoosh_editor::Setting::Str(String::new()),
    );
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "j");
    assert!(on_term(&app));
    d.press(&mut app, "<C-a>");
    assert_eq!(sent(&mut app), b"\x01");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// Copy mode is a mode to the eye and to `<Esc>` (roadmap step 31): the
/// status says `COPY`; the buffer carries the colours the terminal
/// printed in, as a paint; `<Esc>` clears the search's paint first and
/// then gives the pane back.
#[test]
fn copy_mode_is_a_mode_in_colour_and_esc_leaves_it() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"plain \x1b[31mred\x1b[0m plain\r\n$ ");
    d.frame(&mut app);
    let shifted = KeyMods::NONE.with_shift().with_ctrl();
    d.key(&mut app, "X", shifted);
    d.frame(&mut app);
    let v = app.focused_view().expect("copy mode");
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("COPY")),
        "the status names the mode"
    );
    // `red` is painted the red it was printed in, and nothing else.
    let bid = app.ed.views[v].buffer;
    let red = app.terms.map[&t].palette().ansi[1];
    let paints = app.scripting.paints[&bid]["terminal"].spans.clone();
    assert_eq!(
        paints,
        vec![(6..9, format!("#{:06x}", red >> 8))],
        "{paints:?}"
    );
    // `<Esc>`: the search's paint first, then out.
    d.keys(&mut app, "/plain");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(app.ed.search_hl);
    d.key(&mut app, "escape", KeyMods::default());
    assert!(!app.ed.search_hl, "the ladder's rung");
    assert!(app.focused_view().is_some(), "still in copy mode");
    d.key(&mut app, "escape", KeyMods::default());
    assert!(matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// Copy mode on wezterm's chord: `<C-S-x>` from a terminal pane is its
/// scrollback as a buffer in the same pane, the caret where the
/// terminal's cursor was — or, scrolled back past it, on the top row the
/// pane showed — and `q` is the terminal again: two keys round trip.
/// From an editor pane the chord says what it needs.
#[test]
fn ctrl_shift_x_is_copy_mode_and_q_comes_back() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"$ ls\r\nCargo.toml\r\n$ ");
    d.frame(&mut app);
    let shifted = KeyMods::NONE.with_shift().with_ctrl();
    let pane = app.layout.focused();
    d.key(&mut app, "X", shifted);
    let v = app
        .focused_view()
        .expect("the scrollback buffer in the pane");
    assert_eq!(app.layout.focused(), pane, "the same pane");
    assert_eq!(app.layout.visible_panes().len(), 2);
    let buf = app.ed.buffer_of(v);
    assert!(buf.name.starts_with("*scrollback"), "{}", buf.name);
    assert_eq!(&*buf.language, "scrollback");
    let text = buf.text();
    assert!(text.starts_with("$ ls\nCargo.toml\n$"), "{text:?}");
    let head = app.ed.views[v].sels.primary().head;
    assert_eq!(
        (buf.line_of(head), head - buf.line_start(2)),
        (2, 0),
        "the caret at the terminal's cursor: past the prompt's trimmed space, on its `$`"
    );
    // Modal editing works there; then `q` is the terminal again.
    d.keys(&mut app, "ggyy");
    assert_eq!(app.ed.memory.head().unwrap().text, "$ ls\n");
    d.keys(&mut app, "q");
    assert!(matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t));
    assert_eq!(app.layout.visible_panes().len(), 2);
    assert!(
        !app.ed
            .buffers
            .iter()
            .any(|(_, b)| b.name.starts_with("*scrollback")),
        "the buffer is gone"
    );
    // The chord again goes back too: a toggle.
    d.key(&mut app, "X", shifted);
    assert!(app.focused_view().is_some(), "copy mode again");
    d.key(&mut app, "X", shifted);
    assert!(matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t));
    app.feed_terminal(t, b"still here\r\n");
    d.frame(&mut app);
    // Scrolled back past the cursor, the caret is on the top row shown.
    let rows = app.terms.map[&t].size().rows as usize;
    for i in 0..rows * 2 {
        app.feed_terminal(t, format!("line {i}\r\n").as_bytes());
    }
    let term = app.terms.map.get_mut(&t).unwrap();
    term.scroll(rows as i32);
    let top = term.history_size() - term.display_offset();
    d.frame(&mut app);
    d.key(&mut app, "X", shifted);
    let v = app.focused_view().expect("copy mode again");
    let buf = app.ed.buffer_of(v);
    let head = app.ed.views[v].sels.primary().head;
    assert_eq!(head, buf.line_start(top), "{:?}", buf.line_text(top));
    d.key(&mut app, "X", shifted);
    // From the editor pane the chord is refused with its reason.
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    d.key(&mut app, "X", shifted);
    assert_eq!(app.ed.message, "scrollback: only in a terminal pane");
    assert_eq!(app.layout.visible_panes().len(), 2);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A line the terminal wrapped at its width is one line of the
/// scrollback buffer: `yy` on it yanks it whole, no newline where the
/// pane's edge was, and the caret lands on the terminal's cursor
/// counted over the joined rows.
#[test]
fn a_wrapped_row_is_one_line_in_copy_mode() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    let cols = app.terms.map[&t].size().cols as usize;
    let hex: String = (0..cols * 3 + 5)
        .map(|i| b"0123456789ABCDEF"[i % 16] as char)
        .collect();
    app.feed_terminal(
        t,
        format!("$ ./a.out\r\nRandom bytes: {hex}\r\n$ ").as_bytes(),
    );
    d.frame(&mut app);
    d.key(&mut app, "X", KeyMods::NONE.with_shift().with_ctrl());
    let v = app.focused_view().expect("the scrollback buffer");
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.line_text(1).trim_end(), format!("Random bytes: {hex}"));
    let head = app.ed.views[v].sels.primary().head;
    assert_eq!(
        (buf.line_of(head), head - buf.line_start(2)),
        (2, 0),
        "the caret on the prompt after the wrapped line"
    );
    d.keys(&mut app, "kyy");
    assert_eq!(
        app.ed.memory.head().unwrap().text,
        format!("Random bytes: {hex}\n"),
        "yanked whole"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A BEL (roadmap step 29): a chime by default, at most one in
/// `BELL_GAP`; a terminal not on screen marks its tab until the tab is
/// visited; `terminal.bell = "off"` does neither, `visual` marks without
/// a sound; the editor rings for a search with no match only under
/// `editor.bell`.
#[test]
fn a_bell_chimes_and_marks_a_tab_out_of_sight() {
    let played = |d: &mut Drive| {
        d.core
            .take_audio_commands()
            .iter()
            .filter(|c| matches!(c, kui_native::AudioCommand::Play { .. }))
            .count()
    };
    let mut app = Kawoosh::new("t", "hello");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    played(&mut d);
    app.feed_terminal(t, b"\x07\x07\x07");
    d.frame(&mut app);
    assert_eq!(played(&mut d), 1, "one chime for three BELs");
    assert!(!app.layout.tabs[0].bell, "in sight: no mark");
    // A new tab in front; the terminal rings behind it.
    app.shell_command("tab new", &[], None);
    d.frame(&mut app);
    std::thread::sleep(kawoosh::terminals::BELL_GAP);
    app.feed_terminal(t, b"\x07");
    d.frame(&mut app);
    assert_eq!(played(&mut d), 1);
    assert!(app.layout.tabs[0].bell, "the tab behind is marked");
    assert!(!app.layout.tabs[1].bell);
    app.shell_command("tab prev", &[], None);
    d.frame(&mut app);
    assert!(!app.layout.tabs[0].bell, "visited: the mark goes");
    // `visual`: the mark, no sound; `off`: neither.
    app.shell_command("tab next", &[], None);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.bell",
        kawoosh_editor::Setting::Str("visual".into()),
    );
    std::thread::sleep(kawoosh::terminals::BELL_GAP);
    app.feed_terminal(t, b"\x07");
    d.frame(&mut app);
    assert_eq!(played(&mut d), 0);
    assert!(app.layout.tabs[0].bell);
    app.shell_command("tab prev", &[], None);
    d.frame(&mut app);
    app.shell_command("tab next", &[], None);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.bell",
        kawoosh_editor::Setting::Str("off".into()),
    );
    app.feed_terminal(t, b"\x07");
    d.frame(&mut app);
    assert_eq!(played(&mut d), 0);
    assert!(!app.layout.tabs[0].bell, "off: nothing");
    // The editor's own: a search with no match, under `editor.bell`.
    d.keys(&mut app, "/zzz");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(played(&mut d), 0, "editor.bell is off by default");
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "editor.bell",
        kawoosh_editor::Setting::Bool(true),
    );
    std::thread::sleep(kawoosh::terminals::BELL_GAP);
    d.keys(&mut app, "/zzz");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(played(&mut d), 1, "a search with no match rings");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

fn report_cwd(app: &mut Kawoosh, t: kawoosh::terminals::TermId, dir: &std::path::Path) {
    // OSC 7 uses a URL path: `/tmp/x`, or `/C:/x` on Windows.
    let path = dir.to_str().unwrap().replace('\\', "/");
    let path = match path.starts_with('/') {
        true => path,
        false => format!("/{path}"),
    };
    app.feed_terminal(t, format!("\x1b]7;file://{path}\x07").as_bytes());
}

#[test]
fn deleting_scrollback_releases_only_the_last_owner_of_the_shell() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.scrollback_to_buffer(t);
    let original = app.layout.focused();
    let first = app.ed.views[app.focused_view().unwrap()].buffer;
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    d.press(&mut app, "q");
    assert_eq!(app.term_of_focused(), Some(t));
    let shell = app.layout.focused();
    app.layout.focus(original);
    d.press(&mut app, ":bd<CR>");
    d.frame(&mut app);
    assert!(!app.ed.buffers.contains_key(first));
    assert!(!app.terms.scrollbacks.contains_key(&first));
    assert!(
        app.terms.map.contains_key(&t),
        "another pane owns the shell"
    );

    app.layout.focus(shell);
    app.scrollback_to_buffer(t);
    let last = app.ed.views[app.focused_view().unwrap()].buffer;
    // A second snapshot is a separate buffer for the same process.
    app.scrollback_to_buffer(t);
    let other = app.ed.views[app.focused_view().unwrap()].buffer;
    assert_ne!(last, other);
    d.press(&mut app, ":bd<CR>");
    d.frame(&mut app);
    assert!(!app.terms.scrollbacks.contains_key(&other));
    assert!(
        app.terms.map.contains_key(&t),
        "another snapshot owns the shell"
    );

    app.layout.focus(shell);
    d.press(&mut app, ":bd<CR>");
    d.frame(&mut app);
    assert!(!app.ed.buffers.contains_key(last));
    assert!(
        !app.terms.map.contains_key(&t),
        "no pane or copy owns the shell"
    );
    assert!(!app.terms.scrollbacks.contains_key(&last));
}

#[test]
fn copy_mode_follows_links_from_the_directory_at_capture() {
    let dir = std::env::temp_dir().join(format!("kawoosh-copy-links-{}", std::process::id()));
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(dir.join("main.txt"), "root\nwrong place\n").unwrap();
    std::fs::write(src.join("main.txt"), "source\nright place\n").unwrap();
    for (split, action) in [(false, "gg0gx"), (false, "gg0<CR>"), (true, "gg0gx")] {
        let mut app = Kawoosh::new("t", "");
        app.set_cwd(&dir);
        let mut d = Drive::new(900.0, 500.0);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        report_cwd(&mut app, t, &src);
        app.feed_terminal(t, b"main.txt:2:3\r\n");
        d.frame(&mut app);
        d.key(&mut app, "X", KeyMods::NONE.with_shift().with_ctrl());
        // Returning one split to its terminal must preserve the original snapshot.
        if split {
            let original = app.layout.focused();
            let id = app.ed.views[app.focused_view().unwrap()].buffer;
            d.press(&mut app, "<C-w>v");
            d.frame(&mut app);
            assert_ne!(app.layout.focused(), original);
            assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, id);
            d.press(&mut app, "q");
            d.frame(&mut app);
            assert_eq!(app.term_of_focused(), Some(t));
            app.layout.focus(original);
            // A second q must not mount the very same PTY twice.
            d.press(&mut app, "q");
            d.frame(&mut app);
            assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, id);
            assert!(app.terms.map.contains_key(&t));
        }
        // The live shell changes directory while we read its earlier output.
        report_cwd(&mut app, t, &dir);
        d.press(&mut app, action);
        app.wait_for_open();
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        assert_eq!(
            app.ed.buffer_of(v).path.as_ref(),
            Some(&src.join("main.txt"))
        );
        assert_eq!(app.ed.views[v].sels.primary().head, 9);
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn ctrl_click_on_a_path_in_the_terminal_opens_it() {
    let dir = std::env::temp_dir().join(format!("kawoosh-gf-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let file = dir.join("src/lib.rs");
    std::fs::write(&file, "l1\nl2\nl3\nl4\n").unwrap();
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    // The shell says where it is (OSC 7), and `gf` resolves from there.
    report_cwd(&mut app, t, &dir);
    app.feed_terminal(t, b"error[E0000]: boom\r\n  --> src/lib.rs:3:1\r\n");
    d.frame(&mut app);
    d.frame(&mut app);
    // The cells node's rect; row 1, ~col 8 is inside "src/lib.rs".
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    // The frame after the modifier, as the runner draws one: the grid
    // takes clicks while ctrl is held.
    d.frame(&mut app);
    // The hover says so first (roadmap step 29): over the path the
    // pointer is a hand — the path underlined — and over words that are
    // no path it is not.
    let at = |col: f32, row: f32| Vec2::new(cells.rect.x + col * cw, cells.rect.y + row * ch);
    d.input(&mut app, InputEvent::CursorMoved(at(8.5, 1.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        d.core.cursor_shape(),
        kui_native::CursorShape::Pointer,
        "a path"
    );
    d.input(&mut app, InputEvent::CursorMoved(at(2.5, 0.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_ne!(
        d.core.cursor_shape(),
        kui_native::CursorShape::Pointer,
        "`error[E0000]:` is no path"
    );
    d.input(&mut app, InputEvent::Modifiers(KeyMods::default()));
    d.input(&mut app, InputEvent::CursorMoved(at(8.5, 1.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_ne!(
        d.core.cursor_shape(),
        kui_native::CursorShape::Pointer,
        "without ctrl, text"
    );
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    d.frame(&mut app);
    d.click(&mut app, cells.rect.x + 8.5 * cw, cells.rect.y + 1.5 * ch);
    let v = app
        .focused_view()
        .expect("the file opened in an editor pane");
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.path.as_deref(), Some(file.as_path()));
    assert_eq!(
        buf.line_of(app.ed.views[v].sels.primary().head),
        2,
        "at line 3"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_editor_handoff_opens_a_pane_and_waits_for_the_buffer_to_close() {
    use kawoosh_systems::io::{Request, send_request};
    let dir = std::env::temp_dir().join(format!("kawoosh-sock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("COMMIT_EDITMSG");
    std::fs::write(&file, "subject\n").unwrap();
    let sock = dir.join("k.sock");
    let mut app = Kawoosh::new("t", "");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    // The shim, on its own thread, blocks until the buffer closes.
    let (sock2, file2) = (sock.clone(), file.clone());
    let client = std::thread::spawn(move || {
        send_request(
            &sock2,
            &Request::Open {
                path: file2.display().to_string(),
                wait: true,
                line: None,
                domain: None,
            },
        )
    });
    // Wait for the request to land, then draw: the pane opens.
    let mut tries = 0;
    while app.io.rx.is_empty() && tries < 200 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        tries += 1;
    }
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).path.as_deref(), Some(file.as_path()));
    assert!(!client.is_finished(), "the caller is still waiting");
    // Edit, write, close: the caller is answered.
    d.keys(&mut app, "A!");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, ":wq");
    d.key(&mut app, "enter", KeyMods::default());
    // `:wq` wrote the file and, on the only pane, answered the caller
    // instead of quitting the app.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "subject!\n");
    assert!(!app.quit);
    let reply = client.join().unwrap().unwrap();
    assert_eq!(reply, "closed");
    std::fs::remove_dir_all(&dir).ok();
}

/// `kawoosh-edit`, the binary a terminal's `$EDITOR` is: a relative path
/// and a `+LINE` opened in the running instance, and the process still
/// there until the buffer closes — what git waits on.
#[test]
fn kawoosh_edit_is_edit_wait_as_one_program() {
    let dir = std::env::temp_dir().join(format!("kawoosh-edit-bin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let file = dir.join("COMMIT_EDITMSG");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    let sock = dir.join("k.sock");
    let mut app = Kawoosh::new("t", "");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let mut child = kawoosh_systems::spawn::spawn(
        std::process::Command::new(env!("CARGO_BIN_EXE_kawoosh-edit"))
            .args(["+2", "COMMIT_EDITMSG"])
            .current_dir(&dir)
            .env("KAWOOSH_SOCKET", &sock),
    )
    .unwrap();
    let mut tries = 0;
    while app.io.rx.is_empty() && tries < 500 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        tries += 1;
    }
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.path.as_deref(), Some(file.as_path()));
    assert_eq!(
        buf.line_of(app.ed.views[v].sels.primary().head),
        1,
        "at line 2"
    );
    assert!(
        child.try_wait().unwrap().is_none(),
        "the caller is still waiting"
    );
    d.keys(&mut app, ":wq");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(&dir).ok();
}

/// With no path, `kawoosh-edit` puts piped stdin in a scratch buffer and
/// still waits for that buffer to close.
#[test]
fn kawoosh_edit_opens_piped_stdin_in_a_scratch() {
    use std::io::Write;

    let dir = std::env::temp_dir().join(format!("kawoosh-edit-stdin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("k.sock");
    let mut app = Kawoosh::new("t", "");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let mut child = kawoosh_systems::spawn::spawn(
        std::process::Command::new(env!("CARGO_BIN_EXE_kawoosh-edit"))
            .env("KAWOOSH_SOCKET", &sock)
            .stdin(std::process::Stdio::piped()),
    )
    .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"one\ntwo\nthree\n")
        .unwrap();
    let mut tries = 0;
    while app.io.rx.is_empty() && tries < 500 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        tries += 1;
    }
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.name, "*stdin*");
    assert_eq!(buf.path, None);
    assert_eq!(buf.text(), "one\ntwo\nthree\n");
    assert!(
        child.try_wait().unwrap().is_none(),
        "the caller is still waiting"
    );
    d.keys(&mut app, ":q");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_program_that_asks_for_the_mouse_gets_clicks_drags_and_the_wheel() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    // The program turns on SGR mouse reporting with drag motion.
    app.feed_terminal(t, b"\x1b[?1002h\x1b[?1006h");
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    let at = |c: f32, r: f32| (cells.rect.x + (c + 0.5) * cw, cells.rect.y + (r + 0.5) * ch);
    let (x, y) = at(4.0, 2.0);
    d.input(
        &mut app,
        InputEvent::CursorMoved(kui_native::Vec2::new(x, y)),
    );
    d.input(&mut app, InputEvent::mouse_down(1));
    let (x2, y2) = at(6.0, 2.0);
    d.input(
        &mut app,
        InputEvent::CursorMoved(kui_native::Vec2::new(x2, y2)),
    );
    d.input(&mut app, InputEvent::mouse_up());
    d.frame(&mut app);
    let sent = app.terms.map.get_mut(&t).unwrap().take_sent();
    let sent = String::from_utf8_lossy(&sent).into_owned();
    assert!(
        sent.starts_with("\x1b[<0;5;3M"),
        "press at col 5 row 3: {sent:?}"
    );
    assert!(
        sent.contains("\x1b[<32;7;3M"),
        "motion while held: {sent:?}"
    );
    assert!(sent.ends_with("\x1b[<0;7;3m"), "release: {sent:?}");
    // The wheel becomes button 65 (down) reports.
    d.wheel(&mut app, x, y, 0.0, -40.0);
    let sent = app.terms.map.get_mut(&t).unwrap().take_sent();
    assert!(
        String::from_utf8_lossy(&sent).contains("\x1b[<65;5;3M"),
        "{sent:?}"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn terminals_start_in_the_working_directory_with_the_appearance() {
    let dir = std::env::temp_dir().join(format!("kawoosh-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let mut app = Kawoosh::new("t", "");
    posix_shell(&mut app);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, ":");
    d.keys(&mut app, &format!("cd {}", dir.display()));
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(app.cwd, dir);
    d.keys(&mut app, ":pwd");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(app.ed.message, dir.display().to_string());
    // A real shell, told to print its cwd and the appearance.
    d.keys(&mut app, ":term");
    d.keys(&mut app, " pwd; echo APPEARANCE=$TERM_APPEARANCE; sleep 1");
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    let mut seen = String::new();
    for _ in 0..300 {
        d.frame(&mut app);
        let term = &app.terms.map[&t];
        seen = (0..term.size().rows as usize)
            .map(|r| term.row_text(r).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        if seen.contains("APPEARANCE=") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // By the directory's own name: an MSYS shell on Windows spells the
    // temp directory `/tmp`.
    let there = dir.file_name().unwrap().to_string_lossy().into_owned();
    assert!(seen.contains(&there), "{seen}");
    assert!(seen.contains("APPEARANCE=dark"), "{seen}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn ctrl_w_ctrl_w_is_ctrl_w_w_and_f12_toggles_devtools() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.press(&mut app, "<C-w>");
    d.press(&mut app, "<C-v>");
    assert_eq!(app.layout.visible_panes().len(), 2, "<C-w><C-v> splits");
    let before = app.layout.focused();
    d.press(&mut app, "<C-w>");
    d.press(&mut app, "<C-w>");
    assert_ne!(app.layout.focused(), before, "<C-w><C-w> hops");
    // From a terminal pane too.
    let t = app.add_headless_terminal();
    assert!(matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t));
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.press(&mut app, "<C-k>");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    assert!(!app.devtools);
    d.key(&mut app, "f12", KeyMods::default());
    assert!(app.devtools);
    d.frame(&mut app);
    assert!(d.core.devtools());
    d.key(&mut app, "f12", KeyMods::default());
    d.frame(&mut app);
    assert!(!d.core.devtools());
}

/// A program in a pane asks the colours (`OSC 11 ; ?`) and gets the
/// theme's, in its base's sixteen; one that set mode 2031 is told when
/// `theme.appearance` flips the base — the palette reaches every
/// terminal each frame, so a shell in a hidden pane hears too.
#[test]
fn the_pane_answers_colour_questions_and_reports_a_flip() {
    let mut app = Kawoosh::new("t", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    let mut d = Drive::new(900.0, 500.0);
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    assert!(app.dark, "kui's default base");
    let dark_bg = app.pal.panel.to_hex();
    app.feed_terminal(t, b"\x1b]11;?\x1b\\\x1b[?2031h");
    let sent = String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap();
    let rgb = |hex: u32| {
        format!(
            "rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}",
            (hex >> 24) as u8,
            (hex >> 16) as u8,
            (hex >> 8) as u8
        )
    };
    assert_eq!(sent, format!("\x1b]11;{}\x1b\\", rgb(dark_bg)));
    let term = &app.terms.map[&t];
    assert_eq!(term.palette().ansi, app.ansi_for(true));
    assert!(term.palette().dark);
    // A light base from the settings (typed in the editor pane above —
    // the terminal has the keys): the report, the light sixteen, and
    // the question answered with the light panel.
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    d.keys(&mut app, ":");
    d.keys(&mut app, "set theme.appearance=light");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(!app.dark);
    let term = app.terms.map.get_mut(&t).unwrap();
    assert_eq!(term.take_sent(), b"\x1b[?997;2n");
    let light = app.ansi_for(false);
    let term = app.terms.map.get_mut(&t).unwrap();
    assert_eq!(term.palette().ansi, light);
    assert_ne!(dark_bg, app.pal.panel.to_hex());
    app.feed_terminal(t, b"\x1b]11;?\x07");
    let sent = String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap();
    assert_eq!(sent, format!("\x1b]11;{}\x07", rgb(app.pal.panel.to_hex())));
    // Back to dark: told again; a frame with nothing changed says nothing.
    d.keys(&mut app, ":");
    d.keys(&mut app, "set theme.appearance!");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        app.terms.map.get_mut(&t).unwrap().take_sent(),
        b"\x1b[?997;1n"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn scrollback_offers_search_after_a_pause_without_moving_the_return_button() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    app.feed_terminal(t, "event\r\n".repeat(120).as_bytes());
    d.press(&mut app, "<S-PageUp>");
    d.frame(&mut app);
    let back = d.rect("lines below").unwrap();
    assert!(d.rect("search output").is_none());
    d.advance(0.6);
    d.frame(&mut app);
    let hint = d.rect("search output").unwrap();
    assert!(hint.x + hint.w <= back.x);
    assert_eq!(d.rect("lines below").unwrap().x, back.x);
    d.click(&mut app, hint.x + hint.w / 2., hint.y + hint.h / 2.);
    d.frame(&mut app);
    assert!(d.rect("copy hint").is_some());
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).language.as_ref(), "scrollback");
    d.press(&mut app, "q");
    assert!(d.rect("copy hint").is_none());
    d.advance(1.);
    d.frame(&mut app);
    assert_eq!(app.term_of_focused(), Some(t));
    assert!(d.rect("search output").is_none());
    assert!(app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
}

#[test]
fn scrollback_hint_requires_room_and_a_live_shortcut() {
    for case in ["narrow", "raw", "remapped", "disabled"] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(if case == "narrow" { 300. } else { 980. }, 500.);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        d.frame(&mut app);
        d.frame(&mut app);
        app.feed_terminal(t, "event\r\n".repeat(120).as_bytes());
        d.press(&mut app, "<S-PageUp>");
        match case {
            "raw" => {
                app.terms.raw.insert(t, (None, true));
            }
            "remapped" => app.ed.keymap.bind(Mode::Normal, "<C-S-x>", "help"),
            "disabled" => app.shell_command("set", &["-whichkey".into()], None),
            _ => {}
        }
        d.frame(&mut app);
        d.advance(1.);
        d.frame(&mut app);
        assert!(d.rect("lines below").is_some(), "{case}");
        assert!(d.rect("search output").is_none(), "{case}");
    }
}

/// A shell that marks its prompts (OSC 133): ⌘↑ puts the prompt above
/// the view at its top, ⌘↓ back; `<C-S-o>` copies the last command's
/// output. Shift with the page keys moves through history; scrolled
/// away, the pane shows a scrollbar and what lies below, and a click on
/// that goes back to the prompt.
#[test]
fn prompts_output_and_the_view_through_history() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    let rows = app.terms.map[&t].size().rows as usize;
    let feed = |app: &mut Kawoosh, cmd: &str, out: usize| {
        app.feed_terminal(t, b"\x1b]133;A\x07$ \x1b]133;B\x07");
        app.feed_terminal(t, format!("{cmd}\r\n\x1b]133;C\x07").as_bytes());
        for i in 0..out {
            app.feed_terminal(t, format!("{cmd} {i}\r\n").as_bytes());
        }
        app.feed_terminal(t, b"\x1b]133;D;0\x07");
    };
    feed(&mut app, "first", rows);
    feed(&mut app, "second", rows);
    feed(&mut app, "last", 2);
    app.feed_terminal(t, b"\x1b]133;A\x07$ ");
    d.frame(&mut app);
    let top = |app: &Kawoosh| app.terms.map[&t].row_text(0).trim_end().to_string();
    d.press(&mut app, "<D-Up>");
    assert_eq!(top(&app), "$ second");
    d.press(&mut app, "<D-Up>");
    assert_eq!(top(&app), "$ first");
    d.press(&mut app, "<C-S-Down>");
    assert_eq!(top(&app), "$ second");
    d.frame(&mut app);
    assert!(d.rect("scrollbar").is_some(), "scrolled away, a scrollbar");
    let Rect { x, y, w, h } = d.rect("lines below").expect("the badge");
    d.click(&mut app, x + w / 2.0, y + h / 2.0);
    d.frame(&mut app);
    assert_eq!(app.terms.map[&t].display_offset(), 0, "back at the prompt");
    assert!(d.rect("lines below").is_none());
    assert_eq!(
        app.terms.map[&t].last_output().as_deref(),
        Some("last 0\nlast 1")
    );
    d.press(&mut app, "<C-S-o>");
    assert_eq!(app.ed.message, "the last command's output: 2 lines copied");
    d.frame(&mut app);
    assert_eq!(app.clipboard_last(), Some("last 0\nlast 1"));
    app.terms.spawned.entry(t).or_default().private = true;
    feed(&mut app, "demo_marker_42", 1);
    d.press(&mut app, "<C-S-o>");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "the last command's output: 1 line copied");
    assert_eq!(app.clipboard_last(), Some("last 0\nlast 1"));
    // Shift with the page keys: a page up, and the end back down.
    d.press(&mut app, "<S-PageUp>");
    assert_eq!(app.terms.map[&t].display_offset(), rows - 1);
    d.press(&mut app, "<S-End>");
    assert_eq!(app.terms.map[&t].display_offset(), 0);
    assert!(
        app.terms.map.get_mut(&t).unwrap().take_sent().is_empty(),
        "none of it reached the shell"
    );
    // `terminal.scrollback` caps the history.
    app.shell_command("set", &["terminal.scrollback=5".into()], None);
    d.frame(&mut app);
    assert_eq!(app.terms.map[&t].history_size(), 5);
}

/// The shell's directory: OSC 7 when it says, the process's own when it
/// does not; a session keeps a shell with where it is and a tool that
/// says `restore`, starts them again on the first frame, and drops a
/// `:term CMD`.
#[test]
fn a_session_starts_the_shells_again_where_they_were() {
    let dir = std::env::temp_dir().join(format!("kawoosh-shells-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    let db = dir.join("state.db");
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "");
    posix_shell(&mut app);
    // This checks session restoration; provider timing is covered by
    // the gated environment tests instead of the user's home config.
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "mise.enabled",
        kawoosh_editor::Setting::Bool(false),
    );
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.open_store(Some(&db));
    app.set_cwd(&dir);
    d.frame(&mut app);
    let shell = app.spawn_terminal(None, Some(&dir.join("sub"))).unwrap();
    app.layout
        .split(kawoosh::layout::SplitDir::V, Content::Terminal(shell));
    // The process's directory until the shell says otherwise.
    let mut cwd = None;
    for _ in 0..200 {
        d.frame(&mut app);
        cwd = app.terms.map.get(&shell).and_then(|term| term.cwd());
        if cwd.as_deref() == Some(dir.join("sub").as_path()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(cwd.as_deref(), Some(dir.join("sub").as_path()));
    app.run_lua_source(
        "t",
        r#"kawoosh.tool("sleeper", { cmd = "sleep 30", cwd = "root", restore = true })"#,
    );
    // From the terminal's pane `:` is the shell's: the commands run.
    app.shell_command("tool", &["sleeper".into()], None);
    app.shell_command("terminal", &["sleep".into(), "30".into()], None);
    d.frame(&mut app);
    let json = serde_json::to_string(&app.session_data()).unwrap();
    assert!(json.contains(r#""tool":"sleeper""#), "{json}");
    // Each twice: the tree, and the strip's columns beside it.
    assert_eq!(
        json.matches(r#""restore":true"#).count(),
        4,
        "the shell and the tool: {json}"
    );
    assert_eq!(
        json.matches(r#""restore":false"#).count(),
        2,
        "`:term CMD` is not: {json}"
    );
    app.save_session();
    drop(app);

    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "");
    posix_shell(&mut app);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "mise.enabled",
        kawoosh_editor::Setting::Bool(false),
    );
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.run_lua_source(
        "t",
        r#"kawoosh.tool("sleeper", { cmd = "sleep 30", cwd = "root", restore = true })"#,
    );
    app.open_store(Some(&db));
    assert!(app.restore_session());
    let pending: Vec<_> = app
        .terms
        .pending
        .iter()
        .map(|(_, p)| (p.cwd.clone(), p.tool.clone()))
        .collect();
    assert!(pending.contains(&(dir.join("sub"), None)), "{pending:?}");
    assert!(
        pending.iter().any(|(_, t)| t.as_deref() == Some("sleeper")),
        "{pending:?}"
    );
    assert_eq!(pending.len(), 2);
    d.frame(&mut app);
    assert!(app.terms.pending.is_empty());
    let terms: Vec<_> = app
        .layout
        .all_panes()
        .into_iter()
        .filter_map(|p| app.term_of(p))
        .collect();
    assert_eq!(terms.len(), 2);
    for _ in 0..300 {
        if terms.iter().all(|t| app.terms.map.contains_key(t)) {
            break;
        }
        d.frame(&mut app);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        terms.iter().all(|t| app.terms.map.contains_key(t)),
        "started"
    );
    assert!(
        app.terms
            .spawned
            .values()
            .any(|s| s.tool.as_deref() == Some("sleeper"))
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `:terminal shell NAME`: NAME is the pane's own process, started as
/// a shell is (`-l`), not a line run inside `terminal.shell`'s — and a
/// session starts it again as that shell, not as the default one.
#[cfg(unix)]
#[test]
fn terminal_shell_runs_the_named_shell_itself_and_a_session_keeps_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("kawoosh-named-shell-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let dir = kawoosh_systems::fs::canonicalize(&dir).unwrap();
    // A "shell" that says what it was started with: `-l` alone when it
    // is the pane's process, nothing when a shell ran it as a line.
    let sh = dir.join("kwsh");
    std::fs::write(&sh, "#!/bin/sh\necho \"KWSH[$*]\"\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sh = sh.display().to_string();
    let db = dir.join("state.db");
    let said = |d: &mut Drive, app: &mut Kawoosh, t| {
        let mut seen = String::new();
        for _ in 0..300 {
            d.frame(app);
            let term = &app.terms.map[&t];
            seen = (0..term.size().rows as usize)
                .map(|r| term.row_text(r).trim_end().to_string())
                .collect::<Vec<_>>()
                .join("\n");
            if seen.contains("KWSH[") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        seen
    };

    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "");
    app.jobs_inline = true;
    app.open_store(Some(&db));
    app.set_cwd(&dir);
    d.frame(&mut app);
    d.keys(&mut app, &format!(":terminal shell {sh}"));
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    let seen = said(&mut d, &mut app, t);
    assert!(seen.contains("KWSH[-l]"), "{seen}");
    assert_eq!(app.terms.spawned[&t].shell.as_deref(), Some(sh.as_str()));
    let json = serde_json::to_string(&app.session_data()).unwrap();
    assert!(
        json.contains(&format!(
            r#""restore":true,"cwd":"{}","shell":"{sh}""#,
            dir.display()
        )),
        "{json}"
    );
    app.save_session();
    drop(app);

    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "");
    app.jobs_inline = true;
    app.open_store(Some(&db));
    assert!(app.restore_session());
    let pending: Vec<_> = app
        .terms
        .pending
        .iter()
        .map(|(_, p)| p.shell.clone())
        .collect();
    assert_eq!(pending, [Some(sh.clone())]);
    d.frame(&mut app);
    let t = app
        .layout
        .all_panes()
        .into_iter()
        .find_map(|p| app.term_of(p))
        .expect("the shell's pane");
    let seen = said(&mut d, &mut app, t);
    assert!(seen.contains("KWSH[-l]"), "started again as itself: {seen}");
    assert_eq!(app.terms.spawned[&t].shell.as_deref(), Some(sh.as_str()));
    std::fs::remove_dir_all(&dir).ok();
}

/// A drag across the live pane selects its cells (kui's selectable
/// grid): the grid takes clicks only under ⌘ or ctrl, which would claim
/// the press first; a plain click still focuses the pane.
#[test]
fn a_drag_selects_in_the_live_pane() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"hello world\r\nsecond line\r\n");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let term_pane = app.layout.focused();
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    // The editor pane has the keys; a plain click on the terminal takes
    // them back.
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    assert_ne!(app.layout.focused(), term_pane);
    d.click(&mut app, cells.x + 40.0, cells.y + 30.0);
    d.frame(&mut app);
    assert_eq!(
        app.layout.focused(),
        term_pane,
        "a click focuses the terminal"
    );
    d.drag(
        &mut app,
        Vec2::new(cells.x + 2.0, cells.y + 5.0),
        Vec2::new(cells.x + 60.0, cells.y + 25.0),
    );
    d.frame(&mut app);
    assert_eq!(
        d.core.copy_selection().as_deref(),
        Some("hello world\nsecond")
    );
    let _ = t;
}

fn terminal_with_grid() -> (Drive, Kawoosh, kawoosh::terminals::TermId, kui_native::Key) {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"hello world\r\n");
    d.frame(&mut app);
    d.frame(&mut app);
    let grid = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    app.terms.map.get_mut(&t).unwrap().take_sent();
    (d, app, t, grid.key)
}

#[test]
fn esc_clears_select_all_before_reaching_the_shell() {
    let (mut d, mut app, t, grid) = terminal_with_grid();
    assert!(d.core.select_all_in(grid));
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();

    d.press(&mut app, r"<C-\><Esc>");
    assert!(d.core.cell_selection().is_some(), "cancel the prefix first");
    assert!(sent(&mut app).is_empty());
    d.press(&mut app, "<Esc>");
    assert!(d.core.cell_selection().is_none());
    assert!(sent(&mut app).is_empty());
    d.press(&mut app, "<Esc>");
    assert_eq!(sent(&mut app), b"\x1b");
}

#[test]
fn esc_leaves_another_terminals_selection_alone_before_repaint() {
    let (mut d, mut app, _, grid) = terminal_with_grid();
    assert!(d.core.select_all_in(grid));
    let other = app.add_headless_terminal();
    // Focus can change before the next frame rebuilds the key sinks.
    app.terms.map.get_mut(&other).unwrap().take_sent();
    d.press(&mut app, "<Esc>");
    assert_eq!(app.terms.map.get_mut(&other).unwrap().take_sent(), b"\x1b");
    assert_eq!(d.core.cell_selection().unwrap().node, grid);
}

#[test]
fn esc_passes_through_an_empty_block_selection() {
    use kui_native::{CellEnd, CellSelection};
    let (mut d, mut app, t, grid) = terminal_with_grid();
    d.core.set_cell_selection(
        CellSelection::new(grid, CellEnd::new(0, 2), CellEnd::new(1, 2)).block(true),
    );
    d.press(&mut app, "<Esc>");
    assert_eq!(app.terms.map.get_mut(&t).unwrap().take_sent(), b"\x1b");
}

/// ⌘C over a terminal is one thing: with a selection on screen it is
/// kui's copy of it, the program hearing nothing; with none, the
/// program's — as super-c, under kitty's keyboard protocol.
#[test]
fn cmd_c_copies_a_selection_or_reaches_the_program_never_both() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"\x1b[>3uhello world\r\n");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let sent = |app: &mut Kawoosh| {
        String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap()
    };
    sent(&mut app);
    d.key(&mut app, "c", KeyMods::NONE.with_super());
    assert_eq!(
        sent(&mut app),
        "\x1b[99;9u\x1b[99;9:3u",
        "nothing selected: the program's"
    );
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    d.drag(
        &mut app,
        Vec2::new(cells.x + 2.0, cells.y + 5.0),
        Vec2::new(cells.x + 40.0, cells.y + 5.0),
    );
    d.frame(&mut app);
    assert!(d.core.copy_selection().is_some_and(|s| !s.is_empty()));
    sent(&mut app);
    d.key(&mut app, "c", KeyMods::NONE.with_super());
    assert_eq!(sent(&mut app), "", "a selection: kui's copy alone");
}

/// `p` and the system clipboard: what another program — or a
/// terminal's selection — put there is read when the keys come back to
/// an editor pane and made the register's newest, so `p` puts it; what
/// `y` put there is no news.
#[test]
fn the_register_follows_the_system_clipboard() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    app.add_headless_terminal();
    d.frame(&mut app);
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    d.frame(&mut app);
    assert!(app.focused_view().is_some());
    // The host answers the look with what the clipboard holds.
    d.input(&mut app, InputEvent::Commit("from elsewhere".into()));
    d.frame(&mut app);
    assert_eq!(app.ed.memory.head().unwrap().text, "from elsewhere");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "abc", "a look is not a paste");
    d.keys(&mut app, "$p");
    assert_eq!(app.ed.buffer_of(v).text(), "abcfrom elsewhere");
}

/// A look at the clipboard claims only an ask of its own: with a paste
/// already out (a menu's Paste row asked it), kui drops a second ask, and
/// the answer that comes is that paste's — put in the text, not taken
/// into the register as the look's; and the text after it is typing.
#[test]
fn a_clipboard_look_claims_only_its_own_ask() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    app.add_headless_terminal();
    d.frame(&mut app);
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.core.request_paste();
    d.keys(&mut app, "k");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    d.keys(&mut app, "A");
    d.input(&mut app, InputEvent::Commit("pasted".into()));
    d.frame(&mut app);
    assert_eq!(
        app.ed.buffer_of(v).text(),
        "abcpasted",
        "the paste is the text's"
    );
    d.input(&mut app, InputEvent::Commit("é".into()));
    d.frame(&mut app);
    assert_eq!(
        app.ed.buffer_of(v).text(),
        "abcpastedé",
        "and a commit after it is typing"
    );
}

/// The pane focus leaving a terminal drawn before the pane it goes to
/// stays gone: kui still names the terminal's sink on that frame, and
/// the grid follows kui's focus only when a press moved it there — else
/// `<C-w>j`, `gf` and `$EDITOR` from a terminal on top left the keys in
/// the shell.
#[test]
fn focus_leaves_a_terminal_drawn_first() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    app.add_headless_terminal();
    d.frame(&mut app);
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "x");
    d.frame(&mut app);
    let panes = app.layout.all_panes();
    let term = panes
        .iter()
        .copied()
        .find(|p| matches!(app.layout.content(*p), Some(Content::Terminal(_))))
        .unwrap();
    let editor = panes.iter().copied().find(|p| *p != term).unwrap();
    assert_eq!(app.layout.focused(), term);
    assert!(
        app.layout.rects[&term].y < app.layout.rects[&editor].y,
        "the terminal on top"
    );
    app.layout.focus(editor);
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        app.layout.focused(),
        editor,
        "the focus stays on the editor"
    );
}

/// `:only` closing the pane a `--wait` caller's buffer was in answers
/// the caller, as `:close` does: every closed pane lets go of what it
/// showed through one door.
#[test]
fn only_answers_a_waiting_caller_whose_pane_it_closed() {
    use kawoosh_systems::io::{Request, send_request};
    let dir = std::env::temp_dir().join(format!("kawoosh-only-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("COMMIT_EDITMSG");
    std::fs::write(&file, "subject\n").unwrap();
    let sock = dir.join("k.sock");
    let mut app = Kawoosh::new("t", "");
    app.io.listen(&sock).unwrap();
    app.socket = Some(sock.clone());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let (sock2, file2) = (sock.clone(), file.clone());
    let client = std::thread::spawn(move || {
        send_request(
            &sock2,
            &Request::Open {
                path: file2.display().to_string(),
                wait: true,
                line: None,
                domain: None,
            },
        )
    });
    let mut tries = 0;
    while app.io.rx.is_empty() && tries < 200 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        tries += 1;
    }
    d.frame(&mut app);
    // A second pane on a new scratch, then `:only` from it.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "v");
    d.keys(&mut app, ":enew");
    d.key(&mut app, "enter", KeyMods::default());
    assert!(!client.is_finished(), "the file is still shown");
    d.keys(&mut app, ":only");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    let reply = client.join().unwrap().unwrap();
    assert_eq!(reply, "closed");
    std::fs::remove_dir_all(&dir).ok();
}

/// A terminal at a password prompt — echo off, the line discipline
/// canonical — says so in its title and asks for secure keyboard entry
/// while it has the keys (docs/design/secrets.md Decision 4), and
/// stops both when the program turns echo back on.
#[cfg(unix)]
#[test]
fn a_terminal_at_a_password_prompt_says_so() {
    // Echo stays off until the test makes `echo`, and the line lives on
    // until it makes `end`: no state is a window the frames must catch.
    let dir = std::env::temp_dir().join(format!("kawoosh-password-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (echo, end) = (dir.join("echo"), dir.join("end"));
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, ":term");
    d.keys(
        &mut app,
        &format!(
            " /bin/sh -c 'stty -echo; until [ -e {} ]; do sleep 0.01; done; \
             stty echo; until [ -e {} ]; do sleep 0.01; done'",
            echo.display(),
            end.display()
        ),
    );
    d.key(&mut app, "enter", KeyMods::default());
    let titled = |d: &Drive| {
        d.core
            .nodes()
            .iter()
            .filter_map(|n| n.text.as_deref())
            .any(|t| t.starts_with("password · "))
    };
    let mut seen = false;
    for _ in 0..300 {
        d.frame(&mut app);
        if titled(&d) {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(seen, "the title says a password is being asked for");
    // The frame after, as at the end: echo may have gone off between
    // the frame's look at it for secure entry and its title.
    d.frame(&mut app);
    assert!(
        d.core.secure_input(),
        "and asks for secure keyboard entry (kui F85)"
    );
    std::fs::write(&echo, "").unwrap();
    let mut gone = false;
    for _ in 0..300 {
        d.frame(&mut app);
        if !titled(&d) {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(gone, "and stops when echo is back");
    assert!(app.term_of_focused().is_some(), "the terminal still there");
    // The frame after: the prompt may have ended between the frame's
    // look at it for secure entry and its title.
    d.frame(&mut app);
    assert!(!d.core.secure_input(), "secure entry with it");
    std::fs::write(&end, "").unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

/// `:!CMD` runs the line in a terminal below, `%` the file quoted for
/// the shell (vim's `:!`), so a command that asks — a password — is
/// answered there.
#[test]
fn bang_runs_a_shell_line_with_percent_in_a_terminal() {
    let dir = std::env::temp_dir().join(format!("kawoosh-bang-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("it's here.txt");
    std::fs::write(&file, "x\n").unwrap();
    let mut app = Kawoosh::from_file(&file);
    posix_shell(&mut app);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, ":!echo BANG %:t; sleep 1");
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    let mut seen = String::new();
    for _ in 0..300 {
        d.frame(&mut app);
        let term = &app.terms.map[&t];
        seen = (0..term.size().rows as usize)
            .map(|r| term.row_text(r).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        if seen.contains("BANG") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(seen.contains("BANG it's here.txt"), "{seen}");
    std::fs::remove_dir_all(&dir).ok();
}

/// The command line owns the clipboard while open over a terminal,
/// including a program using kitty keys and bracketed paste.
#[test]
fn cmd_v_pastes_into_the_command_line_over_a_terminal() {
    for protocol in [false, true] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(900.0, 500.0);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        if protocol {
            app.feed_terminal(t, b"\x1b[>31u\x1b[?2004h");
        }
        d.frame(&mut app);
        d.press(&mut app, "<C-\\>");
        d.keys(&mut app, ":");
        let prompt = app.ed.prompt_view().expect("the command line has focus");
        d.frame(&mut app);
        app.terms.map.get_mut(&t).unwrap().take_sent();
        d.press(&mut app, "<D-v>");
        d.frame(&mut app);
        assert!(d.core.awaiting_paste());
        assert_eq!(app.ed.prompt_view(), Some(prompt));
        assert!(app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
        d.input(&mut app, InputEvent::Commit("echo hi".into()));
        d.frame(&mut app);
        assert!(
            app.terms.map.get_mut(&t).unwrap().take_sent().is_empty(),
            "clipboard text must not reach the terminal (protocol={protocol})"
        );
        assert_eq!(app.ed.buffer_of(prompt).text(), "echo hi");
        assert!(!d.core.awaiting_paste(), "the paste request is complete");
    }
}

/// `⌘v` in a terminal pane pastes the clipboard, as it does in insert
/// mode, and so does wezterm's `<C-S-v>`: both are chords the pane
/// takes past its pty, where `⌘v` typed a bare `v`. A ⌘ chord bound to
/// nothing reaches the shell as nothing — a pty has no use for ⌘.
#[test]
fn cmd_v_pastes_the_clipboard_into_a_terminal() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();
    sent(&mut app);
    for chord in ["<D-v>", "<C-S-v>"] {
        d.press(&mut app, chord);
        assert!(sent(&mut app).is_empty(), "{chord}: nothing typed");
        d.frame(&mut app);
        d.input(&mut app, InputEvent::Commit("echo hi".into()));
        d.frame(&mut app);
        assert_eq!(sent(&mut app), b"echo hi", "{chord} pastes");
        // Once: the answer ends the ask, where it had stayed open and
        // each frame after pasted the clipboard again.
        d.frame(&mut app);
        assert!(!d.core.awaiting_paste(), "{chord}: no second ask");
        d.frame(&mut app);
        assert!(sent(&mut app).is_empty(), "{chord}: pasted once");
    }
    d.press(&mut app, "<D-k>");
    assert!(
        sent(&mut app).is_empty(),
        "an unbound ⌘ chord is not a letter"
    );
    d.keys(&mut app, "v");
    assert_eq!(sent(&mut app), b"v", "a plain key is the shell's");
}

/// A press in a terminal's grid starts a selection — no handler hears
/// it — and takes kui's keyboard to the terminal's sink: the pane focus
/// follows it there (the sink's `on_focus`, by the pointer).
#[test]
fn a_press_in_a_terminals_grid_focuses_its_pane() {
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    app.add_headless_terminal();
    d.frame(&mut app);
    let panes = app.layout.all_panes();
    let term = panes
        .iter()
        .copied()
        .find(|p| matches!(app.layout.content(*p), Some(Content::Terminal(_))))
        .unwrap();
    let editor = panes.iter().copied().find(|p| *p != term).unwrap();
    app.layout.focus(editor);
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), editor);
    let r = app.layout.rects[&term];
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    d.drag(&mut app, Vec2::new(x, y), Vec2::new(x + 20.0, y));
    assert_eq!(app.layout.focused(), term, "the pane followed the press");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), term, "and stays");
}

/// The window back in front is when the clipboard is looked at (the
/// window's `focused` event): what another program put there is the
/// register's.
#[test]
fn the_window_back_in_front_looks_at_the_clipboard() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(!d.core.awaiting_paste());
    d.core.set_focused(false);
    d.frame(&mut app);
    assert!(!d.core.awaiting_paste(), "not while away");
    d.core.set_focused(true);
    d.frame(&mut app);
    assert!(d.core.awaiting_paste(), "a look, as the window came back");
    d.input(&mut app, InputEvent::Commit("from elsewhere".into()));
    d.frame(&mut app);
    assert_eq!(app.ed.memory.head().unwrap().text, "from elsewhere");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.buffer_of(v).text(), "abc", "a look is not a paste");
}

/// The other mouse buttons (roadmap step 55, kui's `on_button`): the
/// middle one pastes the clipboard into a terminal, and a program that
/// asked for mouse reports gets the middle and secondary buttons — the
/// press, the motion while held when it asked for drags, the release —
/// where the secondary one is otherwise the context menu's.
#[test]
fn the_other_buttons_paste_and_reach_a_reporting_program() {
    use kui_native::MouseButton;
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();
    sent(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    let (cw, ch) = app.cell_metrics();
    let at = |row: f32, col: f32| Vec2::new(cells.x + (col + 0.5) * cw, cells.y + (row + 0.5) * ch);
    let press = |d: &mut Drive, app: &mut Kawoosh, button: MouseButton| {
        d.input(app, InputEvent::MouseDown { button, clicks: 1 });
        d.frame(app);
    };
    let release = |d: &mut Drive, app: &mut Kawoosh, button: MouseButton| {
        d.input(app, InputEvent::MouseUp { button });
        d.frame(app);
    };
    // No reports asked for: the middle button pastes.
    d.input(&mut app, InputEvent::CursorMoved(at(2.0, 4.0)));
    d.frame(&mut app);
    press(&mut d, &mut app, MouseButton::Middle);
    release(&mut d, &mut app, MouseButton::Middle);
    assert!(sent(&mut app).is_empty(), "nothing reported");
    d.input(&mut app, InputEvent::Commit("from the clipboard".into()));
    d.frame(&mut app);
    assert_eq!(sent(&mut app), b"from the clipboard");
    // Reports asked for, in SGR with drags: every button is the
    // program's.
    app.feed_terminal(t, b"\x1b[?1002h\x1b[?1006h");
    d.frame(&mut app);
    press(&mut d, &mut app, MouseButton::Middle);
    d.input(&mut app, InputEvent::CursorMoved(at(2.0, 6.0)));
    d.frame(&mut app);
    release(&mut d, &mut app, MouseButton::Middle);
    assert_eq!(
        String::from_utf8(sent(&mut app)).unwrap(),
        "\x1b[<1;5;3M\x1b[<33;7;3M\x1b[<1;7;3m"
    );
    press(&mut d, &mut app, MouseButton::Secondary);
    release(&mut d, &mut app, MouseButton::Secondary);
    assert_eq!(
        String::from_utf8(sent(&mut app)).unwrap(),
        "\x1b[<2;7;3M\x1b[<2;7;3m",
        "the secondary button, not a context menu"
    );
    assert!(
        !d.core.awaiting_paste(),
        "a reporting program's middle is no paste"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A tool in a split is each tab's own (roadmap step 59, the todo's
/// "cant launch `:tool git` in a multiple tabs"): `:tool NAME` in a
/// second tab opens it there, where it jumped back to the first tab's;
/// again in either tab it goes to that tab's. A docked tool stays one,
/// the dock being every tab's.
#[test]
fn a_split_tool_is_each_tabs_and_a_docked_one_the_windows() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("*scratch*", "");
    posix_shell(&mut app);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    app.run_lua_source(
        "t",
        r#"kawoosh.tool("sleeper", { cmd = "sleep 30" })
           kawoosh.tool("docked", { cmd = "sleep 30", dock = true })"#,
    );
    let tools = |app: &Kawoosh, name: &str| -> Vec<u64> {
        let mut t: Vec<u64> = app
            .terms
            .spawned
            .iter()
            .filter(|(id, s)| s.tool.as_deref() == Some(name) && app.terms.map.contains_key(id))
            .map(|(id, _)| *id)
            .collect();
        t.sort();
        t
    };
    app.shell_command("tool", &["sleeper".into()], None);
    let t = app.term_of_focused().expect("the first tab's tool");
    drive::wait_for_terminal(&mut d, &mut app, t);
    let first = tools(&app, "sleeper");
    assert_eq!(first.len(), 1);
    app.shell_command("tool", &["sleeper".into()], None);
    d.frame(&mut app);
    assert_eq!(tools(&app, "sleeper"), first, "the same tab's, focused");
    app.shell_command("tab new", &[], None);
    d.frame(&mut app);
    assert_eq!(app.layout.tab, 1);
    app.shell_command("tool", &["sleeper".into()], None);
    let t = app.term_of_focused().expect("the second tab's tool");
    drive::wait_for_terminal(&mut d, &mut app, t);
    assert_eq!(app.layout.tab, 1, "not back to the first tab");
    let both = tools(&app, "sleeper");
    assert_eq!(both.len(), 2, "a second, this tab's");
    assert_eq!(
        app.term_of_focused(),
        both.iter().copied().find(|t| !first.contains(t))
    );
    app.shell_command("tab prev", &[], None);
    app.shell_command("tool", &["sleeper".into()], None);
    d.frame(&mut app);
    assert_eq!(app.layout.tab, 0);
    assert_eq!(app.term_of_focused(), Some(first[0]), "the first tab's own");
    assert_eq!(tools(&app, "sleeper").len(), 2);
    // Docked: one, from any tab.
    app.shell_command("tool", &["docked".into()], None);
    let t = app.term_of_focused().expect("the docked tool");
    drive::wait_for_terminal(&mut d, &mut app, t);
    app.shell_command("tab next", &[], None);
    app.shell_command("tool", &["docked".into()], None);
    d.frame(&mut app);
    assert_eq!(tools(&app, "docked").len(), 1);
}

/// A terminal's reserved identity already belongs to its tool while
/// the environment is pending: focusing/toggling it must not launch twice.
#[test]
fn a_pending_tools_pane_is_reused_before_its_process_starts() {
    let dir = std::env::temp_dir().join(format!(
        "kawoosh-pending-tool-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let gate = dir.join("release-provider");
    let provider = dir.join("provider.py");
    std::fs::write(&provider,
        "import pathlib, time\nwhile not pathlib.Path('release-provider').exists(): time.sleep(.01)\nprint('{}')\n"
    ).unwrap();
    let (python, args) = drive::python();
    let command = std::iter::once(python)
        .chain(args)
        .chain(std::iter::once(provider.display().to_string()))
        .collect();
    let mut app = Kawoosh::new("*scratch*", "");
    posix_shell(&mut app);
    let mut d = Drive::new(900.0, 500.0);
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    app.io.environments.register(
        "aaa-delayed-tool".into(),
        Some(kawoosh_systems::project_env::Provider {
            command,
            ..Default::default()
        }),
    );
    app.run_lua_source(
        "pending tools",
        r#"
      kawoosh.tool('pending-split', {cmd = 'sleep 30'})
      kawoosh.tool('pending-dock', {cmd = 'sleep 30', dock = true})
    "#,
    );
    app.shell_command("tool", &["pending-split".into()], None);
    let split = app.term_of_focused().expect("reserved split terminal");
    let split_pane = app.layout.focused();
    assert!(!app.terms.map.contains_key(&split));
    app.shell_command("tool", &["pending-split".into()], None);
    assert_eq!(app.term_of_focused(), Some(split));
    assert_eq!(app.layout.focused(), split_pane);
    app.shell_command("tool", &["pending-dock".into()], None);
    let dock = app.term_of_focused().expect("reserved dock terminal");
    assert!(app.layout.dock_open);
    app.shell_command("tool", &["pending-dock".into()], None);
    assert!(
        !app.layout.dock_open,
        "the existing pending dock toggles away"
    );
    app.shell_command("tool", &["pending-dock".into()], None);
    assert_eq!(app.term_of_focused(), Some(dock));
    assert!(!app.terms.map.contains_key(&dock));
    assert_eq!(app.terms.spawned.len(), 2, "one reserved terminal per tool");
    std::fs::write(&gate, "go").unwrap();
    for _ in 0..300 {
        d.frame(&mut app);
        if app.terms.map.contains_key(&split) && app.terms.map.contains_key(&dock) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        app.terms.map.len(),
        2,
        "each reserved tool starts exactly once"
    );
    assert!(app.terms.map.contains_key(&split) && app.terms.map.contains_key(&dock));
    drop(app);
    std::fs::remove_dir_all(dir).ok();
}

/// kitty's keyboard protocol (terminal-keys.md Decisions 5 and 6): once
/// the program pushes its flags a key reaches it whole — a chord the
/// legacy encoding had no room for, an unbound ⌘ chord as super, the
/// keypad as keys of its own, a release when asked, a modifier key alone
/// when every key is asked for — while the keys kawoosh keeps (the
/// escape, a bound chord) and their releases never do.
#[test]
fn a_program_that_pushed_kittys_flags_hears_the_key_whole() {
    use kui_native::{KeyCode, KeyLocation, KeyPress};
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| {
        String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap()
    };
    // Before any flags: the legacy bytes.
    d.key(&mut app, "c", KeyMods::NONE.with_ctrl());
    assert_eq!(sent(&mut app), "\x03");
    app.feed_terminal(t, b"\x1b[>1u");
    sent(&mut app);
    d.key(&mut app, "c", KeyMods::NONE.with_ctrl());
    assert_eq!(sent(&mut app), "\x1b[99;5u", "ctrl+c told apart");
    d.keys(&mut app, "a");
    assert_eq!(sent(&mut app), "a", "a key that types, types");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(sent(&mut app), "\x1b[27u");
    // An unbound ⌘ chord reaches the program as super.
    d.key(&mut app, "j", KeyMods::NONE.with_super());
    assert_eq!(sent(&mut app), "\x1b[106;9u");
    // The keypad's Enter is a key of its own.
    let kp_enter = KeyPress::new(KeyCode::Enter, KeyMods::NONE).with_location(KeyLocation::Numpad);
    d.input(&mut app, InputEvent::KeyDown(kp_enter.clone()));
    d.input(&mut app, InputEvent::KeyUp(kp_enter.released()));
    assert_eq!(sent(&mut app), "\x1b[57414u");
    // Kept: the escape and what follows it, and a bound chord.
    d.press(&mut app, "<C-\\>");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(sent(&mut app), "", "the escape is kawoosh's");
    // Event types: a release, only of what the program was pressed.
    app.feed_terminal(t, b"\x1b[>3u");
    sent(&mut app);
    d.keys(&mut app, "a");
    assert_eq!(sent(&mut app), "a\x1b[97;1:3u");
    d.press(&mut app, "<C-\\>");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(sent(&mut app), "", "no release of the escape's keys");
    // Every key: the modifier keys alone, with their side.
    app.feed_terminal(t, b"\x1b[>11u");
    sent(&mut app);
    let shift =
        KeyPress::new(KeyCode::Shift, KeyMods::NONE.with_shift()).with_location(KeyLocation::Left);
    d.input(&mut app, InputEvent::KeyDown(shift.clone()));
    assert_eq!(sent(&mut app), "\x1b[57441;2u");
    d.input(&mut app, InputEvent::KeyUp(shift.released()));
    assert_eq!(sent(&mut app), "\x1b[57441;2:3u");
    // Popped, all three: legacy again.
    app.feed_terminal(t, b"\x1b[<3u");
    sent(&mut app);
    assert_eq!(app.terms.map[&t].keyboard_flags(), 0);
    d.key(&mut app, "c", KeyMods::NONE.with_ctrl());
    assert_eq!(sent(&mut app), "\x03");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// Whether the status bar names the pane `RAW`.
fn shows_raw(d: &Drive) -> bool {
    d.core
        .nodes()
        .iter()
        .any(|n| n.text.as_deref() == Some("RAW"))
}

/// Raw (terminal-keys.md Decision 2): `<C-\>r` gives the program every
/// key but the escape and a bound ⌘ chord — the pane cluster's chords,
/// `<C-Tab>`, the history's page keys and F12 go to it — the status
/// says `RAW`, and `<C-\>r` again takes them back.
#[test]
fn raw_gives_the_program_every_key_but_the_escape_and_cmd() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| {
        String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap()
    };
    let on_term = |app: &Kawoosh| matches!(app.layout.focused_content(), Some(Content::Terminal(id)) if id == t);
    let shifted = KeyMods::NONE.with_shift().with_ctrl();
    sent(&mut app);
    assert!(!shows_raw(&d));
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "r");
    d.frame(&mut app);
    assert!(shows_raw(&d), "the status says RAW");
    assert!(app.ed.message.starts_with("raw: "), "{}", app.ed.message);
    // The pane cluster's chord is the program's: ctrl+K, as a pty reads
    // ctrl-shift-k.
    d.key(&mut app, "K", shifted);
    assert!(on_term(&app), "no pane move");
    assert_eq!(sent(&mut app), "\x0b");
    d.key(&mut app, "tab", KeyMods::NONE.with_ctrl());
    assert_eq!(sent(&mut app), "\t", "<C-Tab> no tab switch");
    d.key(&mut app, "pageup", KeyMods::NONE.with_shift());
    assert_eq!(sent(&mut app), "\x1b[5;2~", "the page keys the program's");
    assert!(!app.devtools);
    d.key(&mut app, "f12", KeyMods::default());
    assert!(!app.devtools, "F12 the program's");
    assert_eq!(sent(&mut app), "\x1b[24~");
    // Kept: a bound ⌘ chord, and the escape. The font's keys are ⌘ ones
    // on macOS alone (Ctrl elsewhere): elsewhere ⌘= is bound here.
    if !cfg!(target_os = "macos") {
        app.ed
            .keymap
            .bind(kawoosh_editor::Mode::Normal, "<D-=>", "font bigger");
    }
    d.press(&mut app, "<D-=>");
    assert!(
        app.ed.message.starts_with("font "),
        "⌘= kawoosh's: {}",
        app.ed.message
    );
    assert_eq!(sent(&mut app), "");
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "r");
    d.frame(&mut app);
    assert!(!shows_raw(&d));
    assert_eq!(app.ed.message, "raw off");
    d.key(&mut app, "K", shifted);
    assert!(!on_term(&app), "kept again: <C-S-k> moves up");
    assert_eq!(sent(&mut app), "");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `terminal.raw` names the programs a pane is raw for while one is in
/// front; `<C-\>r` overrides it for that program. On Windows the
/// program is `ping`, named as unix would name it (no `.exe`).
#[test]
fn terminal_raw_names_the_programs_that_make_a_pane_raw() {
    let (program, line) = if cfg!(windows) {
        ("ping", "ping -n 30 127.0.0.1")
    } else {
        ("sleep", "sleep 30")
    };
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.raw",
        kawoosh_editor::Setting::List(vec![kawoosh_editor::Setting::Str(program.into())]),
    );
    if !cfg!(windows) {
        posix_shell(&mut app);
    }
    let t = app.spawn_terminal(Some(line), None).expect("a process");
    let pane = app
        .layout
        .split(kawoosh::layout::SplitDir::V, Content::Terminal(t));
    app.layout.focus(pane);
    let mut raw = false;
    for _ in 0..100 {
        d.frame(&mut app);
        if shows_raw(&d) {
            raw = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(raw, "raw while `{program}` is in front");
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "r");
    d.frame(&mut app);
    assert!(!shows_raw(&d), "turned off by hand for it");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// After the escape another place's keys are not looked at: the
/// launcher's bare `z` (its query's own) left `<C-\>zz` saying
/// `launcher key z: only in the launcher pane's q field` while it was a
/// global binding gated off here; since local-maps.md the terminal's
/// lookup does not find it at all.
#[test]
fn the_escape_looks_past_a_binding_gated_off_here() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    app.add_headless_terminal();
    d.frame(&mut app);
    let pane = app.ed.pane_view();
    assert!(
        matches!(
            app.ed.lookup_keys(pane, Mode::Normal, &["z".to_string()]),
            Lookup::Prefix
        ),
        "the launcher's `z` is not found from a terminal"
    );
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "z");
    assert_eq!(
        app.terms.escape,
        Some(vec!["z".to_string()]),
        "`z` waits for `zz`: {}",
        app.ed.message
    );
    d.keys(&mut app, "z");
    assert!(app.terms.escape.is_none());
    assert!(app.layout.tab().is_scroll(), "a strip, where `zz` centres");
    assert_eq!(app.ed.message, "", "`zz` ran, quietly");
}

/// A tab hook may inspect any buffer the new pane snapshot advertises,
/// including a buffer created since the last frame and after tab closure.
#[test]
fn tab_hooks_read_the_buffers_in_the_layout_they_receive() {
    let mut app = Kawoosh::new("original", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    app.run_lua_source(
        "tab snapshot observer",
        r#"tab_names = {}
           kawoosh.on_tabs(function()
             local names = {}
             for _, pane in ipairs(kawoosh.panes()) do
               if pane.buffer then names[#names + 1] = kawoosh.buf.name(pane.buffer) end
             end
             tab_names[#tab_names + 1] = names
           end)"#,
    );
    let fresh = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::new("fresh tab buffer", "fresh"));
    let view = app.ed.add_view(fresh);
    app.layout.new_tab(Content::Editor(view));
    // No frame between creating the buffer and publishing the tab.
    app.run_lua_source("publish fresh tab", "");
    let rt = app.scripting.rt.as_ref().unwrap();
    assert_eq!(
        rt.eval("tab_names[#tab_names][1] == 'fresh tab buffer'")
            .unwrap(),
        "true"
    );
    app.shell_command("tab close", &[], None);
    app.run_lua_source("publish surviving tab", "");
    let rt = app.scripting.rt.as_ref().unwrap();
    assert_eq!(
        rt.eval("tab_names[#tab_names][1] == 'original'").unwrap(),
        "true"
    );
    assert_eq!(
        app.ed.message, "",
        "tab hooks can read every advertised buffer"
    );
}

/// `Z` is not a terminal's (asked 2026-10-11: "`Z` only available
/// from the editor"): after its escape `ZT` is bound to nothing and the
/// tab stays; from the editor pane above, `ZT` closes the tab.
#[test]
fn z_is_the_editors_and_zt_closes_the_tab() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    d.keys(&mut app, ":tabnew");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    app.add_headless_terminal();
    d.frame(&mut app);
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "ZT");
    assert_eq!(app.ed.message, "ZT: not bound");
    assert!(app.terms.escape.is_none());
    assert_eq!(app.layout.tabs.len(), 2, "the tab stays");
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    d.keys(&mut app, "ZT");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 1, "`ZT` closed the tab");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The text of terminal `t`'s screen, a line a row.
#[cfg(unix)]
fn screen_text(app: &Kawoosh, t: u64) -> String {
    let term = &app.terms.map[&t];
    (0..term.size().rows as usize)
        .map(|r| term.row_text(r).trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A flood of output is parsed a frame's budget at a time, the rest
/// left for the frames after (`pump_ptys`), and a kept pane's close
/// still comes after the last of it.
#[cfg(unix)]
#[test]
fn a_flood_of_output_is_parsed_over_frames_and_closes_after_it() {
    let mut app = Kawoosh::new("t", "editor text");
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.shell",
        kawoosh_editor::Setting::Str("/bin/sh".into()),
    );
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    // Some 14 MB from a file: `cat` writes faster than a terminal
    // parses, where `seq` would not.
    let file = std::env::temp_dir().join(format!("kawoosh-flood-{}", std::process::id()));
    let lines: String = (1..=2_000_000).map(|i| format!("{i}\n")).collect();
    std::fs::write(&file, lines).unwrap();
    d.keys(&mut app, &format!(":!cat {}", file.display()));
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    let (mut frames, mut left) = (0, 0);
    for _ in 0..3000 {
        d.frame(&mut app);
        frames += 1;
        if app.terms.flowing.contains(&t) {
            left += 1;
        }
        if app.terms.done.contains_key(&t) {
            break;
        }
        // A frame's worth apart: a Linux pty hands its reader a few KB
        // at a time, and frames a millisecond apart parsed all of it
        // each time (0 of 230 left any behind).
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.terms.done.contains_key(&t), "the line ended");
    assert!(
        left > 1,
        "frames left output to the next: {left} of {frames}"
    );
    std::fs::remove_file(&file).ok();
    let seen = screen_text(&app, t);
    assert!(seen.contains("1999999\n2000000\n\n[finished]"), "{seen}");
}

/// A `:!CMD` pane outlives its line: how it ended is printed under its
/// output, the status says `DONE`, and its keys are normal mode's — `r`
/// runs the line again where it ran, `q` closes the pane. A
/// `:terminal CMD` that ends still takes its pane with it.
#[cfg(unix)]
#[test]
fn a_bang_pane_stays_when_its_line_ends_and_r_runs_it_again() {
    let dir = std::env::temp_dir().join(format!("kawoosh-bang-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.set_cwd(&dir);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.shell",
        kawoosh_editor::Setting::Str("/bin/sh".into()),
    );
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let panes = app.layout.all_panes().len();
    d.keys(
        &mut app,
        ":!echo x >> runs; echo RUN $(wc -l < runs); exit 3",
    );
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    let wait_done = |d: &mut Drive, app: &mut Kawoosh, t: u64| {
        for _ in 0..300 {
            d.frame(app);
            if app.terms.done.contains_key(&t) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the line did not end: {}", screen_text(app, t));
    };
    wait_done(&mut d, &mut app, t);
    d.frame(&mut app);
    assert_eq!(app.term_of_focused(), Some(t), "the pane stayed");
    let seen = screen_text(&app, t);
    assert!(seen.contains("RUN 1"), "{seen}");
    assert!(seen.contains("[exited with 3]"), "{seen}");
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("DONE")),
        "the status says the line ended"
    );

    // `r`: the line again, in a new terminal in the same pane.
    d.keys(&mut app, "r");
    let again = app.term_of_focused().expect("still a terminal pane");
    assert_ne!(again, t, "a new terminal");
    assert!(!app.terms.map.contains_key(&t), "the old one let go of");
    wait_done(&mut d, &mut app, again);
    let seen = screen_text(&app, again);
    assert!(seen.contains("RUN 2"), "ran again where it ran: {seen}");
    assert_eq!(app.layout.all_panes().len(), panes + 1, "in the same pane");

    // `q`: the pane closed.
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert_eq!(app.layout.all_panes().len(), panes, "dismissed");
    assert!(app.term_of_focused().is_none());
    assert!(app.terms.map.is_empty() && app.terms.done.is_empty());

    // A `:terminal CMD` is not kept. The line runs until the test makes
    // `go`: one that ends at once may end before the frame after the key,
    // which then finds its pane already gone.
    d.keys(&mut app, ":terminal until [ -e go ]; do sleep 0.01; done");
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    assert_eq!(app.layout.all_panes().len(), panes + 1, "a pane of its own");
    std::fs::write(dir.join("go"), "").unwrap();
    for _ in 0..300 {
        d.frame(&mut app);
        if !app.terms.map.contains_key(&t) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.terms.map.contains_key(&t));
    assert_eq!(app.layout.all_panes().len(), panes, "its pane went with it");
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A `:!CMD` pane is titled for its line when its process sets no title,
/// and once it ends, whatever its process set: the next day it still
/// says what it ran.
#[cfg(unix)]
#[test]
fn a_bang_pane_is_titled_for_its_line() {
    let dir = std::env::temp_dir().join(format!("kawoosh-bang-title-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.set_cwd(&dir);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.shell",
        kawoosh_editor::Setting::Str("/bin/sh".into()),
    );
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    // Sets a title, then waits for `go`.
    d.keys(
        &mut app,
        ":!printf '\\033]0;busy\\007'; until [ -e go ]; do sleep 0.01; done",
    );
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    for _ in 0..300 {
        d.frame(&mut app);
        if app.terms.map[&t].title == "busy" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        app.term_title(t),
        "busy",
        "its process's title while it runs"
    );
    std::fs::write(dir.join("go"), "").unwrap();
    for _ in 0..300 {
        d.frame(&mut app);
        if app.terms.done.contains_key(&t) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.terms.done.contains_key(&t), "{}", screen_text(&app, t));
    assert_eq!(
        app.term_title(t),
        "terminal: printf '\\033]0;busy\\007'; until [ -e go ]; do sleep 0.01; done",
        "its line once it ended"
    );

    // One that sets none is its line throughout.
    d.keys(&mut app, ":!echo hi");
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    assert_eq!(app.term_title(t), "terminal: echo hi");
    d.frame(&mut app);
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("terminal: echo hi")),
        "the pane's title bar says it"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Where terminal `t`'s process is, once it is `want` (or the last seen).
fn cwd_once(
    d: &mut Drive,
    app: &mut Kawoosh,
    t: u64,
    want: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let mut cwd = None;
    for _ in 0..300 {
        d.frame(app);
        cwd = app.terms.map.get(&t).and_then(|t| t.cwd());
        if cwd.as_deref() == Some(want) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cwd
}

/// `<C-w>.` (`:terminal here`) starts where the pane in front is: a
/// file's directory, the directory a listing lists, the one `:du` is
/// on, a shell's own — not the working directory.
#[test]
fn a_terminal_here_starts_where_the_pane_in_front_is() {
    let root = std::env::temp_dir().join(format!("kawoosh-here-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b/big")).unwrap();
    std::fs::write(root.join("a/f.txt"), "x\n").unwrap();
    std::fs::write(root.join("b/big/blob"), vec![0u8; 5000]).unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    let mut app = Kawoosh::new("t", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    let mut d = Drive::new(1200.0, 600.0);
    d.extension("lua", ext).unwrap();
    app.set_cwd(&root);
    d.frame(&mut app);

    // A file: its directory.
    d.press(
        &mut app,
        &format!(":e {}<CR>", root.join("a/f.txt").display()),
    );
    let editor = app.layout.focused();
    d.press(&mut app, "<C-w>.");
    let t = app.term_of_focused().expect("a terminal pane");
    assert_eq!(
        cwd_once(&mut d, &mut app, t, &root.join("a")),
        Some(root.join("a"))
    );

    // From that terminal, another where its shell is.
    app.shell_command("terminal here", &[], None);
    let t2 = app.term_of_focused().expect("a terminal pane");
    assert_ne!(t, t2);
    assert_eq!(
        cwd_once(&mut d, &mut app, t2, &root.join("a")),
        Some(root.join("a"))
    );

    // A listing: the directory it lists.
    app.layout.focus(editor);
    d.press(&mut app, &format!(":dir {}<CR>", root.join("b").display()));
    d.frame(&mut app);
    d.press(&mut app, "<C-w>.");
    let t3 = app.term_of_focused().expect("a terminal pane");
    assert_eq!(
        cwd_once(&mut d, &mut app, t3, &root.join("b")),
        Some(root.join("b"))
    );

    // `:du`, gone into its largest directory: that one.
    app.layout.focus(editor);
    d.press(&mut app, &format!(":du {}<CR>", root.display()));
    d.frame(&mut app);
    d.frame(&mut app);
    d.press(&mut app, "l");
    d.frame(&mut app);
    d.press(&mut app, "<C-w>.");
    let t4 = app.term_of_focused().expect("a terminal pane");
    assert_eq!(
        cwd_once(&mut d, &mut app, t4, &root.join("b")),
        Some(root.join("b"))
    );
    std::fs::remove_dir_all(&root).ok();
}

/// Exercise the installed Nushell's default Windows shell integration.
/// Run with `cargo test -p kawoosh --test terminal nushell_cd -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore = "requires Nushell on PATH"]
fn nushell_cd_moves_all_three_here_commands() {
    // The launch directory is available before Nu is ready for input.
    fn wait_for_prompt(d: &mut Drive, app: &mut Kawoosh, t: u64) {
        for _ in 0..500 {
            d.frame(app);
            if app
                .terms
                .map
                .get(&t)
                .is_some_and(|term| term.at_empty_prompt())
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let term = app.terms.map.get_mut(&t).expect("Nushell terminal started");
        panic!(
            "Nushell did not report a prompt (running: {}, directory: {:?})",
            term.is_running(),
            term.cwd()
        );
    }

    let temp = tempfile::tempdir().unwrap();
    let root = kawoosh_systems::fs::canonicalize(temp.path()).unwrap();
    let sub = root.join("other folder");
    std::fs::create_dir(&sub).unwrap();
    let mut app = Kawoosh::new("t", "");
    app.jobs_inline = true;
    let mut d = Drive::new(1400.0, 600.0);
    d.extension("lua", app.attach_lua().unwrap()).unwrap();
    app.set_cwd(&root);
    // Launch Nu with flags through cmd so personal prompt settings cannot
    // mask a missing report, and the test never saves commands in history.
    // portable-pty rebuilds PATH from the registry. Resolve the runner's
    // Nu first. Have cmd read the path as UTF-8 and treat % literally.
    let nu = kawoosh_systems::io::program_path("nu").expect("Nushell on PATH");
    std::fs::write(
        root.join("run-nu.cmd"),
        format!(
            "@chcp 65001 >nul\r\n@\"{}\" --no-config-file --no-history\r\n",
            nu.to_string_lossy().replace('%', "%%")
        ),
    )
    .unwrap();
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "mise.enabled",
        kawoosh_editor::Setting::Bool(false),
    );
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.shell",
        kawoosh_editor::Setting::Str("cmd.exe".into()),
    );
    d.frame(&mut app);
    app.shell_command("term", &["run-nu.cmd".into()], None);
    let pane = app.layout.focused();
    let t = app.term_of_focused().unwrap();
    wait_for_prompt(&mut d, &mut app, t);
    assert_eq!(app.terms.map[&t].cwd().as_ref(), Some(&root));
    app.terms
        .map
        .get_mut(&t)
        .unwrap()
        .input(b"cd 'other folder'\r");
    assert_eq!(cwd_once(&mut d, &mut app, t, &sub).as_ref(), Some(&sub));

    app.shell_command("dir", &["here".into()], None);
    d.frame(&mut app);
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).name,
        format!("dir: {}", sub.display())
    );

    app.layout.focus(pane);
    app.shell_command("du", &["here".into()], None);
    d.frame(&mut app);
    let Some(Content::Lua(name)) = app.layout.focused_content() else {
        panic!("expected the disk usage pane");
    };
    let rt = app.scripting.rt.as_ref().unwrap();
    assert_eq!(
        rt.view_here(&name, app.layout.focused()).as_ref(),
        Some(&sub)
    );

    app.layout.focus(pane);
    app.shell_command("term", &["here".into(), r"..\run-nu.cmd".into()], None);
    let second = app.term_of_focused().unwrap();
    assert_ne!(second, t);
    wait_for_prompt(&mut d, &mut app, second);
    assert_eq!(app.terms.map[&second].cwd().as_ref(), Some(&sub));

    // Prove that the new shell really started in sub, and exercise its
    // hostname-bearing OSC 7 in isolation, without changing config.nu.
    app.terms.map.get_mut(&second).unwrap().input(
        b"$env.config.shell_integration.osc9_9 = false; $env.config.shell_integration.osc7 = true; cd ..\r",
    );
    assert_eq!(
        cwd_once(&mut d, &mut app, second, &root).as_ref(),
        Some(&root)
    );
}

/// ⌘'s text keys reach a shell as the readline keys they mean, as
/// iTerm's natural text editing and Ghostty send them: ⌘⌫ `^U`, ⌘⌦
/// `^K`, ⌘← `^A`, ⌘→ `^E` — the legacy encoding has no ⌘, so they
/// reached nothing. ⌥'s are Alt's own bytes: `ESC DEL`, xterm's
/// modified Delete and arrows. Another ⌘ chord still reaches nothing,
/// and a program that pushed kitty's protocol hears ⌘ whole.
#[test]
fn cmds_text_keys_reach_a_shell_as_readlines() {
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| {
        String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap()
    };
    sent(&mut app);
    for (keys, bytes) in [
        ("<D-BS>", "\x15"),
        ("<D-Del>", "\x0b"),
        ("<D-Left>", "\x01"),
        ("<D-Right>", "\x05"),
        ("<A-BS>", "\x1b\x7f"),
        ("<A-Del>", "\x1b[3;3~"),
        ("<A-Left>", "\x1b[1;3D"),
        ("<A-Right>", "\x1b[1;3C"),
        ("<D-Up>", ""),
        ("<D-j>", ""),
    ] {
        d.press(&mut app, keys);
        assert_eq!(sent(&mut app), bytes, "{keys}");
    }
    app.feed_terminal(t, b"\x1b[>1u");
    sent(&mut app);
    d.press(&mut app, "<D-BS>");
    let kitty = sent(&mut app);
    assert!(
        kitty.starts_with("\x1b[") && kitty.ends_with('u'),
        "{kitty:?}"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A Mac's Option that composes types what it composed into a shell, as
/// a terminal whose Option is not Meta does (kui F195): ⌥- sends `–`,
/// where its press carried no text and went as `ESC -`. An Option
/// `keys.option_as_alt` names is Meta: no text, the escape and the key.
#[test]
fn a_composing_option_types_its_character_into_a_shell() {
    use kui_native::{KeyCode, KeyPress};
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| {
        String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap()
    };
    sent(&mut app);
    let dash = KeyPress::new(KeyCode::Char('-'), KeyMods::NONE.with_alt()).with_text("–");
    d.input(&mut app, InputEvent::KeyDown(dash.clone()));
    d.input(&mut app, InputEvent::KeyUp(dash.released()));
    d.frame(&mut app);
    assert_eq!(sent(&mut app), "–");
    d.key(&mut app, "-", KeyMods::NONE.with_alt());
    assert_eq!(sent(&mut app), "\x1b-");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The grid fits its pane at every scale. Reported 2026-10-05: "Prompt
/// line in `cmd.exe` kinda is under the bottom row when I maximize" —
/// kui draws a cell on whole device pixels (a 23 px row at 125% is 29
/// of them, 23.2 px), the rows were counted by the line height unsnapped,
/// and over a tall pane the difference came to a row past its foot.
#[test]
fn the_grid_fits_its_pane_at_any_scale() {
    for scale in [1.0f32, 1.25, 1.5, 1.75, 2.175] {
        let mut app = Kawoosh::new("t", "editor text");
        let mut d = Drive::new(1400.0, 1100.0);
        d.scale = scale;
        d.frame(&mut app);
        app.add_headless_terminal();
        d.frame(&mut app);
        d.frame(&mut app); // the rect is known now, the grid is sized to it
        d.frame(&mut app);
        let nodes = d.core.nodes();
        let cells = nodes
            .iter()
            .find(|n| n.kind == kui_native::NodeKind::Cells)
            .unwrap();
        let (c, p) = (cells.rect, app.layout.rects[&app.layout.focused()]);
        assert!(
            c.y + c.h <= p.y + p.h + 0.01 && c.x + c.w <= p.x + p.w + 0.01,
            "the grid {c:?} inside its pane {p:?}, {scale}×"
        );
    }
}

/// The escape never reaches the program (terminal-keys.md Decision 1,
/// amended 2026-10-16): a `<C-\>` that came through was the tty's VQUIT
/// and SIGQUIT the job in front — a held escape's auto-repeat was read
/// as the escape twice, which typed the key. In every mode — kept, raw,
/// a program that pushed kitty's flags (event types, every key) — its
/// press, its repeats, its release and a second press write nothing;
/// `terminal send` is the one way to type it.
#[test]
fn the_escape_never_reaches_the_program() {
    use kui_native::{KeyCode, KeyPress};
    let mut app = Kawoosh::new("t", "editor text");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();
    let esc = KeyPress::new(KeyCode::Char('\\'), KeyMods::NONE.with_ctrl());
    let held = KeyPress {
        repeat: true,
        ..esc.clone()
    };
    let check = |app: &mut Kawoosh, d: &mut Drive, mode: &str| {
        sent(app);
        // Held: the press, the OS's repeats, the release.
        d.input(app, InputEvent::KeyDown(esc.clone()));
        for _ in 0..4 {
            d.input(app, InputEvent::KeyDown(held.clone()));
        }
        d.input(app, InputEvent::KeyUp(esc.clone().released()));
        assert_eq!(sent(app), b"", "{mode}: a held escape");
        assert_eq!(app.terms.escape, Some(Vec::new()), "{mode}: still open");
        // Twice: the second closes it.
        d.input(app, InputEvent::KeyDown(esc.clone()));
        d.input(app, InputEvent::KeyUp(esc.clone().released()));
        assert_eq!(sent(app), b"", "{mode}: the escape twice");
        assert!(app.terms.escape.is_none(), "{mode}: closed by the second");
        // A press with nothing after it, let go by `<Esc>`.
        d.input(app, InputEvent::KeyDown(esc.clone()));
        d.input(app, InputEvent::KeyUp(esc.clone().released()));
        d.key(app, "escape", KeyMods::default());
        assert_eq!(sent(app), b"", "{mode}: the escape let go");
    };
    check(&mut app, &mut d, "kept");
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "r");
    d.frame(&mut app);
    assert!(shows_raw(&d));
    check(&mut app, &mut d, "raw");
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, "r");
    d.frame(&mut app);
    assert!(!shows_raw(&d));
    app.feed_terminal(t, b"\x1b[>3u");
    check(&mut app, &mut d, "kitty, event types");
    app.feed_terminal(t, b"\x1b[>11u");
    check(&mut app, &mut d, "kitty, every key");
    app.feed_terminal(t, b"\x1b[<2u");
    assert_eq!(app.terms.map[&t].keyboard_flags(), 0);
    // The key itself, on purpose: `:terminal send`.
    sent(&mut app);
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, ":terminal send <C-\\>");
    d.key(&mut app, "enter", KeyMods::default());
    assert_eq!(sent(&mut app), b"\x1c");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A click on a terminal half off screen: the press focuses its pane and
/// the strip glides it into view while the button is still held, the
/// grid sliding under a pointer that did not move — and the click
/// selects nothing, where it had selected the cells the glide covered
/// (kui F173).
#[test]
fn a_click_on_a_terminal_the_strip_brings_into_view_selects_nothing() {
    stationary_terminal_click(false);
}

#[test]
fn a_stationary_private_click_does_not_copy_cells_under_a_sliding_pane() {
    stationary_terminal_click(true);
}

fn stationary_terminal_click(private: bool) {
    use kui_native::MouseButton;
    let mut app = Kawoosh::new("t", "a\nb");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let settle = |d: &mut Drive, app: &mut Kawoosh| {
        for _ in 0..12 {
            d.advance(0.05);
            d.frame(app);
        }
    };
    d.keys(&mut app, ":");
    d.keys(&mut app, "layout scroll");
    d.key(&mut app, "enter", KeyMods::default());
    // This regression needs a full column followed by a half column,
    // regardless of the user's default Auto character width or font.
    app.layout.tab_mut().strip_mut().unwrap().columns[0].width = kawoosh::layout::Width::Full;
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "layout.column_width",
        kawoosh_editor::Setting::Str("half".into()),
    );
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = private;
    app.feed_terminal(t, b"\x1b[>3u");
    app.feed_terminal(t, "0123456789".repeat(12).as_bytes());
    settle(&mut d, &mut app);
    let term = app
        .layout
        .all_panes()
        .into_iter()
        .find(|p| matches!(app.layout.content(*p), Some(Content::Terminal(_))))
        .unwrap();
    // The editor above the terminal split beside: a half column after
    // the full one, focused, and the terminal's half off the left edge.
    let editor = app
        .layout
        .all_panes()
        .into_iter()
        .find(|p| *p != term)
        .unwrap();
    app.layout.focus(editor);
    d.frame(&mut app);
    d.press(&mut app, "<C-w>");
    d.press(&mut app, "v");
    settle(&mut d, &mut app);
    let before = app.layout.rects[&term];
    assert!(before.x < -100.0, "half off screen: {before:?}");
    let cells = d
        .core
        .nodes()
        .into_iter()
        .filter(|n| n.kind == kui_native::NodeKind::Cells)
        .map(|n| n.rect)
        .find(|r| (r.x - before.x).abs() < 20.0)
        .expect("the terminal's grid");
    let (_, ch) = app.cell_metrics();
    // On the first row's text, where it shows.
    let left = cells.x.max(0.0);
    let right = (cells.x + cells.w).min(900.0);
    assert!(
        right - left > 100.0,
        "a visible part of the terminal: {cells:?}"
    );
    let at = Vec2::new((left + right) / 2.0, cells.y + ch / 2.0);
    d.input(&mut app, InputEvent::CursorMoved(at));
    d.frame(&mut app);
    d.input(
        &mut app,
        InputEvent::MouseDown {
            button: MouseButton::Primary,
            clicks: 1,
        },
    );
    settle(&mut d, &mut app);
    let after = app.layout.rects[&term];
    assert_eq!(app.layout.focused(), term, "the press focused the pane");
    assert!(
        after.x > before.x + 100.0,
        "and the strip brought it into view under the held button: {after:?}"
    );
    d.input(
        &mut app,
        InputEvent::MouseUp {
            button: MouseButton::Primary,
        },
    );
    d.frame(&mut app);
    if private {
        d.core.take_menu_actions();
        app.terms.map.get_mut(&t).unwrap().take_sent();
        d.key(&mut app, "c", KeyMods::NONE.with_super());
        assert!(!app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
        assert!(
            !d.core
                .take_menu_actions()
                .iter()
                .any(|a| matches!(a, kui_native::MenuAction::SetClipboardSecret { .. }))
        );
        return;
    }
    let sel = d.core.cell_selection().expect("the press placed both ends");
    assert_eq!(
        sel.anchor, sel.focus,
        "a click, not the cells the glide covered"
    );
    assert_eq!(d.core.copy_selection(), None);
}

/// Scrolled away, the scrollbar's thumb dragged to the foot of its track
/// is the prompt again: the bar's own message beside the drag
/// (`Msg::TermBar`, kui ADR 0047).
#[test]
fn the_scrollbar_dragged_down_comes_back_to_the_prompt() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    for i in 0..200 {
        app.feed_terminal(t, format!("line {i}\r\n").as_bytes());
    }
    app.feed_terminal(t, b"$ ");
    d.frame(&mut app);
    d.press(&mut app, "<S-PageUp>");
    d.press(&mut app, "<S-PageUp>");
    d.frame(&mut app);
    let away = app.terms.map[&t].display_offset();
    assert!(away > 0, "scrolled away");
    let bar = d.rect("scrollbar").expect("a scrollbar while away");
    let x = bar.x + bar.w / 2.0;
    d.drag(
        &mut app,
        Vec2::new(x, bar.y + bar.h / 2.0),
        Vec2::new(x, bar.y + bar.h + 40.0),
    );
    d.frame(&mut app);
    assert!(
        app.terms.map[&t].display_offset() < away,
        "the drag scrolled toward the prompt: {} of {away}",
        app.terms.map[&t].display_offset()
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The keys moved off a terminal stay where they went: the terminal's
/// focus going *out* is not a click on it (one message on its keys,
/// clicks, focus and wheel, told apart by the event — kui ADR 0047).
#[test]
fn the_keys_moved_off_a_terminal_stay_off_it() {
    let mut app = Kawoosh::new("t", "text\n");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let editor = app.layout.focused();
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    let term = app.layout.focused();
    assert_ne!(term, editor);
    assert_eq!(app.layout.focused_content(), Some(Content::Terminal(t)));
    // The terminal's escape, then the pane command (terminal-keys.md
    // Decision 1); the frames after it carry the terminal's focus out.
    d.press(&mut app, "<C-\\>");
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "k");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    assert_eq!(app.layout.focused(), editor, "the editor keeps the keys");
    // And a click on the terminal takes them back.
    let r = app.layout.rects[&term];
    d.click(&mut app, r.x + r.w / 2.0, r.y + r.h / 2.0);
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), term);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// What `less` shows of a byte it cannot print without a UTF-8 locale —
/// a git author's Cyrillic as `<D0><97>…` — is inverse video, and copy
/// mode's buffer draws it so: the background's colour on the
/// foreground's. It painted the text alone in the background's colour,
/// on the background, and the line read empty.
#[test]
fn inverse_text_reads_in_the_scrollback_buffer() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    // `git log` paged by `less` with no locale, as it printed.
    app.feed_terminal(
        t,
        b"Author: \x1b[7m<D0><97><D0><BE>\x1b[27m <z@x>\x1b[m\r\n$ ",
    );
    d.frame(&mut app);
    d.key(&mut app, "X", KeyMods::NONE.with_shift().with_ctrl());
    d.frame(&mut app);
    let v = app.focused_view().expect("copy mode");
    let bid = app.ed.views[v].buffer;
    assert!(
        app.ed.buffers[bid]
            .text()
            .starts_with("Author: <D0><97><D0><BE> <z@x>")
    );
    let pal = app.terms.map[&t].palette();
    let hex = |c: u32| format!("#{:06x}", c >> 8);
    let paints = app.scripting.paints[&bid]["terminal"].spans.clone();
    let inverse = 8..24;
    assert_eq!(
        paints,
        vec![
            (inverse.clone(), hex(pal.bg)),
            (inverse, format!("bg:1:{}", hex(pal.fg))),
        ],
        "the background's colour on the foreground's: {paints:?}"
    );
}

/// `:terminal record into FILE` records a new shell from its first byte
/// — what it drew, what was typed — until it ends; `:terminal replay
/// FILE` draws it again in a pane of no process, at the recording's
/// size, its keys normal mode's: `q` closes it. FILE has a space in
/// it, taken whole by both.
#[cfg(unix)]
#[test]
fn a_recorded_shell_replays_in_a_pane_of_its_own() {
    let dir = std::env::temp_dir().join(format!("kawoosh-record-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.set_cwd(&dir);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.shell",
        kawoosh_editor::Setting::Str("/bin/sh".into()),
    );
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let panes = app.layout.all_panes().len();
    d.keys(&mut app, ":terminal record into a shell.cast");
    d.key(&mut app, "enter", KeyMods::default());
    let t = app.term_of_focused().expect("a terminal pane");
    let file = dir.join("a shell.cast");
    assert!(
        app.ed.message.starts_with("recording to "),
        "{}",
        app.ed.message
    );
    assert!(
        app.term_title(t).ends_with(" · recording"),
        "{}",
        app.term_title(t)
    );
    // Wait for a prompt distinguishable from the PTY's input echo.
    // Sending the command first can put the prompt on the output line.
    drive::wait_for_terminal(&mut d, &mut app, t);
    d.keys(&mut app, "PS1=$((111*111))");
    d.key(&mut app, "enter", KeyMods::default());
    for _ in 0..500 {
        d.frame(&mut app);
        if screen_text(&app, t).contains("12321") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(screen_text(&app, t).contains("12321"));
    d.keys(&mut app, "echo Зобков; exit");
    d.key(&mut app, "enter", KeyMods::default());
    for _ in 0..300 {
        d.frame(&mut app);
        if !app.terms.map.contains_key(&t) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.terms.map.contains_key(&t), "the shell ended");
    assert!(
        app.ed.message.starts_with("recorded 0:0"),
        "{}",
        app.ed.message
    );
    let cast = kawoosh_term::cast::Cast::read(&file).unwrap();
    let typed: String = cast
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            kawoosh_term::cast::Kind::Input(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(typed, "PS1=$((111*111))\recho Зобков; exit\r");

    d.keys(&mut app, ":terminal replay a shell.cast");
    d.key(&mut app, "enter", KeyMods::default());
    let r = app.term_of_focused().expect("a replay pane");
    for _ in 0..300 {
        d.frame(&mut app);
        if app.term_title(r).starts_with("replay: a shell.cast 0:0")
            && !app.term_title(r).contains('/')
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let seen = screen_text(&app, r);
    assert!(seen.contains("\nЗобков"), "{seen}");
    let last = cast.events.iter().rev().find_map(|e| match e.kind {
        kawoosh_term::cast::Kind::Resize(s) => Some(s),
        _ => None,
    });
    assert_eq!(
        app.terms.map[&r].size(),
        last.unwrap_or(cast.size),
        "the recording's size"
    );
    assert!(
        d.core
            .nodes()
            .iter()
            .any(|n| n.text.as_deref() == Some("REPLAY")),
        "the status says it is a replay"
    );
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert_eq!(app.layout.all_panes().len(), panes, "closed");
    assert!(app.terms.replays.is_empty());
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn contextual_help_does_not_intercept_terminal_question_marks() {
    let mut d = Drive::new(920., 510.);
    let mut app = Kawoosh::new("t", "original");
    d.frame(&mut app);
    d.press(&mut app, ":set keys.hints<CR>");
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    app.terms.map.get_mut(&t).unwrap().take_sent();
    d.keys(&mut app, "?");
    assert_eq!(app.terms.map.get_mut(&t).unwrap().take_sent(), b"?");
    assert!(d.rect_labelled("whichkey").is_none());
}

#[test]
fn copy_hint_checks_editor_local_search_bindings_after_leaving_the_pty() {
    let mut d = Drive::new(950., 450.);
    let mut app = Kawoosh::new("t", "original");
    d.frame(&mut app);
    app.ed.keymap.bind_local(
        "editor",
        kawoosh_editor::Mode::Normal,
        "/",
        "echo remapped",
        &[],
    );
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    app.feed_terminal(t, b"output\r\n");
    d.press(&mut app, "<C-S-x>");
    assert!(app.focused_view().is_some());
    assert!(d.rect("copy hint").is_none());
}

#[test]
fn scrollback_hint_rechecks_the_terminal_and_its_shortcuts() {
    for reason in ["exit", "map", "off"] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(950., 450.);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        d.frame(&mut app);
        app.feed_terminal(t, b"output\r\n");
        d.press(&mut app, "<C-S-x>");
        assert!(d.rect("copy hint").is_some());
        match reason {
            "exit" => app.term_closed(t),
            "map" => app.ed.keymap.bind_local(
                "language:scrollback",
                kawoosh_editor::Mode::Normal,
                "q",
                "echo changed",
                &[],
            ),
            _ => {
                app.shell_command("set", &["-whichkey".into()], None);
            }
        }
        d.frame(&mut app);
        assert!(d.rect("copy hint").is_none(), "{reason}");
    }
}

#[test]
fn finished_output_keeps_scroll_keys_and_close() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
    app.terms.done.insert(t, None);
    d.press(&mut app, "<S-PageUp>");
    assert!(app.terms.map[&t].display_offset() > 0);
    d.press(&mut app, "<S-End>");
    assert_eq!(app.terms.map[&t].display_offset(), 0);
    d.press(&mut app, "q");
    assert_ne!(app.term_of_focused(), Some(t));
}

#[test]
fn finished_terminal_respects_direct_and_chord_scroll_overrides() {
    for keys in ["<S-Home>", "<leader><S-Home>"] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        d.frame(&mut app);
        d.frame(&mut app);
        app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
        app.terms.done.insert(t, None);
        app.ed
            .keymap
            .bind_local("exited", Mode::Normal, keys, "close", &[]);
        d.press(&mut app, keys);
        assert_ne!(app.term_of_focused(), Some(t), "{keys}");
    }
}

#[test]
fn bottom_badge_advertises_only_a_live_scroll_key() {
    for case in ["escape", "raw"] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        d.frame(&mut app);
        d.frame(&mut app);
        app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
        d.press(&mut app, "<S-PageUp>");
        let normal = d.rect("lines below").unwrap().w;
        if case == "raw" {
            app.terms.raw.insert(t, (None, true));
        } else {
            app.shell_command("set", &["terminal.escape=<S-End>".into()], None);
        }
        d.frame(&mut app);
        let r = d.rect("lines below").unwrap();
        assert!(r.w < normal, "{case}");
        d.click(&mut app, r.x + r.w / 2., r.y + r.h / 2.);
        assert_eq!(app.terms.map[&t].display_offset(), 0);
    }
}

#[test]
fn finished_terminal_badge_and_scroll_fallback_follow_active_mappings() {
    for gated in [false, true] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        d.frame(&mut app);
        d.frame(&mut app);
        app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
        app.terms.done.insert(t, None);
        d.press(&mut app, "<S-PageUp>");
        let width = d.rect("lines below").unwrap().w;
        let when = if gated {
            vec![kawoosh_editor::Cond::parse("!exited")]
        } else {
            vec![]
        };
        app.ed
            .keymap
            .bind_local("exited", Mode::Normal, "<S-End>", "close", &when);
        d.frame(&mut app);
        assert_eq!(d.rect("lines below").unwrap().w == width, gated);
        d.press(&mut app, "<S-End>");
        if gated {
            assert_eq!(app.terms.map[&t].display_offset(), 0);
        } else {
            assert_ne!(app.term_of_focused(), Some(t));
        }
    }
}

#[test]
fn disabled_terminal_continuation_leaves_scroll_and_close_available() {
    for gated in [true, false] {
        let mut app = Kawoosh::new("t", "");
        let mut d = Drive::new(960., 540.);
        d.frame(&mut app);
        let t = app.add_headless_terminal();
        d.frame(&mut app);
        d.frame(&mut app);
        app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
        app.terms.done.insert(t, None);
        d.press(&mut app, "<S-PageUp>");
        let width = d.rect("lines below").unwrap().w;
        let when = if gated {
            vec![kawoosh_editor::Cond::parse("!exited")]
        } else {
            vec![]
        };
        app.ed
            .keymap
            .bind_local("exited", Mode::Normal, "<S-End>x", "close", &when);
        d.frame(&mut app);
        assert_eq!(d.rect("lines below").unwrap().w == width, gated);
        d.press(&mut app, "<S-End>");
        assert_eq!(app.terms.map[&t].display_offset() == 0, gated);
        d.press(&mut app, if gated { "q" } else { "x" });
        assert_ne!(app.term_of_focused(), Some(t));
    }
}

#[test]
fn toast_focus_temporarily_hides_the_scroll_shortcut() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
    d.press(&mut app, "<S-PageUp>");
    let width = d.rect("lines below").unwrap().w;
    app.notify(kawoosh::notify::Level::Warn, "first");
    d.frame(&mut app);
    d.press(&mut app, r"<C-\><C-w>n");
    assert!(app.notes.focused().is_some());
    assert!(d.rect("lines below").unwrap().w < width);
    d.press(&mut app, "<Esc>");
    assert_eq!(d.rect("lines below").unwrap().w, width);
    d.press(&mut app, "<S-End>");
    assert_eq!(app.terms.map[&t].display_offset(), 0);
}

#[test]
fn finished_terminal_pass_through_still_scrolls_to_the_prompt() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
    app.terms.done.insert(t, None);
    app.terms.map.get_mut(&t).unwrap().scroll(8);
    app.ed.register("pass scroll", |ed, _| ed.pass());
    app.ed.keymap.bind_local(
        "exited",
        kawoosh_editor::Mode::Normal,
        "<S-End>",
        "pass scroll",
        &[],
    );
    d.frame(&mut app);
    assert!(app.terms.map[&t].display_offset() > 0);
    d.press(&mut app, "<S-End>");
    assert_eq!(app.terms.map[&t].display_offset(), 0);
}

#[test]
fn unavailable_exited_binding_reports_the_error_without_scrolling() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    app.feed_terminal(t, "line\r\n".repeat(120).as_bytes());
    app.terms.done.insert(t, None);
    app.terms.map.get_mut(&t).unwrap().scroll(8);
    app.ed
        .keymap
        .bind_local("exited", Mode::Normal, "<S-End>", "buffer next", &[]);
    d.frame(&mut app);
    let before = app.terms.map[&t].display_offset();
    assert!(before > 0);
    d.press(&mut app, "<S-End>");
    assert!(
        app.ed.message.contains("only in an editor pane"),
        "{}",
        app.ed.message
    );
    assert_eq!(app.terms.map[&t].display_offset(), before);
}

#[test]
fn explicit_paste_waits_for_a_separate_reply_after_focus_refresh() {
    let mut app = Kawoosh::new("t", "abc");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.core.set_focused(false);
    d.frame(&mut app);
    d.core.set_focused(true);
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.press(&mut app, "<C-w>vi");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    app.menu_edit("paste");
    d.frame(&mut app);
    d.input(
        &mut app,
        InputEvent::Paste {
            text: "previous".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(v).text(), "abc");
    assert!(d.core.awaiting_paste());
    d.input(
        &mut app,
        InputEvent::Paste {
            text: "new".into(),
            marks: Default::default(),
        },
    );
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(v).text(), "newabc");
}

#[test]
fn private_grid_selection_only_copies_through_the_concealed_clipboard() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(t, b"\x1b[>3udemo_marker_42\r\n");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    let (cw, ch) = app.grid_cell_metrics();
    let at = |col: f32| Vec2::new(cells.x + col * cw, cells.y + ch * 0.5);
    d.drag(&mut app, at(0.1), at(14.5));
    d.frame(&mut app);
    assert!(matches!(
        d.core.request_copy(),
        kui_native::CopyRequest::Nothing
    ));
    app.terms.map.get_mut(&t).unwrap().take_sent();
    d.core.take_menu_actions();
    d.key(&mut app, "c", KeyMods::NONE.with_super());
    d.frame(&mut app);
    assert!(d.core.take_menu_actions().iter().any(|a| matches!(a,
        kui_native::MenuAction::SetClipboardSecret { text } if text == "demo_marker_42")));
    assert_eq!(app.clipboard_last(), None);
    assert!(d.core.copy_selection().is_none());
    assert!(app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
    d.click(&mut app, at(0.1).x, at(0.1).y);
    d.key(&mut app, "c", KeyMods::NONE.with_super());
    assert!(!app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
}

#[test]
fn private_grid_double_click_keeps_word_selection_out_of_native_copy() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(t, b"first second\r\n");
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    let (cw, ch) = app.cell_metrics();
    d.double_click(&mut app, cells.x + cw * 8.5, cells.y + ch * 0.5);
    assert!(d.core.cell_selection().is_none());
    d.key(&mut app, "c", KeyMods::NONE.with_super());
    assert!(d.core.take_menu_actions().iter().any(|a| matches!(a,
        kui_native::MenuAction::SetClipboardSecret { text } if text=="second")));
}

fn private_drag(
    clicks: u8,
    row: f32,
    kitty: bool,
    raw: bool,
) -> (Drive, Kawoosh, kawoosh::terminals::TermId) {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    if kitty {
        app.feed_terminal(t, b"\x1b[>3u");
    }
    app.feed_terminal(t, b"hello brave world\r\n");
    for _ in 0..3 {
        d.frame(&mut app);
    }
    if raw {
        d.press(&mut app, r"<C-\>r");
    }
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    let (cw, ch) = app.cell_metrics();
    let at = |col: f32| Vec2::new(cells.x + col * cw, cells.y + (row + 0.5) * ch);
    for ev in [
        InputEvent::CursorMoved(at(2.5)),
        InputEvent::mouse_down(clicks),
        InputEvent::CursorMoved(at(8.1)),
        InputEvent::mouse_up(),
    ] {
        d.input(&mut app, ev);
    }
    d.frame(&mut app);
    assert!(d.core.copy_selection().is_none());
    app.terms.map.get_mut(&t).unwrap().take_sent();
    d.core.take_menu_actions();
    (d, app, t)
}

#[test]
fn esc_cancelling_a_shortcut_owns_repeats_and_release() {
    use kui_native::{KeyCode, KeyPress};
    let (mut d, mut app, t) = private_drag(1, 0., true, false);
    d.press(&mut app, r"<C-\>");
    assert!(app.terms.escape.is_some());
    let esc = KeyPress::new(KeyCode::Escape, KeyMods::NONE);
    d.input(&mut app, InputEvent::KeyDown(esc.clone()));
    assert!(app.terms.escape.is_none());
    d.input(
        &mut app,
        InputEvent::KeyDown(KeyPress {
            repeat: true,
            ..esc.clone()
        }),
    );
    d.input(&mut app, InputEvent::KeyUp(esc.released()));
    // The next press clears the selection, still without reaching kitty.
    d.press(&mut app, "<Esc>");
    assert!(app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
}

#[test]
fn esc_clears_a_private_selection_without_sending_a_kitty_release() {
    use kui_native::{KeyCode, KeyPress};
    for raw in [false, true] {
        let (mut d, mut app, t) = private_drag(1, 0., true, raw);
        let esc = KeyPress::new(KeyCode::Escape, KeyMods::NONE);
        d.input(&mut app, InputEvent::KeyDown(esc.clone()));
        d.input(
            &mut app,
            InputEvent::KeyDown(KeyPress {
                repeat: true,
                ..esc.clone()
            }),
        );
        d.input(&mut app, InputEvent::KeyUp(esc.released()));
        assert!(app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
        d.press(&mut app, "<Esc>");
        assert_eq!(
            app.terms.map.get_mut(&t).unwrap().take_sent(),
            b"\x1b[27u\x1b[27;1:3u"
        );
    }
}

#[test]
fn private_selection_preserves_the_terminal_interrupt_including_raw_mode() {
    use kui_native::Platform;
    for (platform, raw) in [Platform::Linux, Platform::Windows, Platform::MacOs]
        .into_iter()
        .flat_map(|platform| [(platform, false), (platform, true)])
    {
        let (mut d, mut app, t) = private_drag(1, 0., false, raw);
        d.core.set_platform(platform);
        d.frame(&mut app);
        d.key(&mut app, "c", KeyMods::NONE.with_ctrl());
        assert_eq!(app.terms.map.get_mut(&t).unwrap().take_sent(), b"\x03");
        assert!(
            !d.core
                .take_menu_actions()
                .iter()
                .any(|a| matches!(a, kui_native::MenuAction::SetClipboardSecret { .. }))
        );
    }
}

#[test]
fn private_drag_respects_word_and_line_click_counts() {
    for (clicks, expected) in [(1, "llo b"), (2, "hello brave"), (3, "hello brave world")] {
        let (mut d, mut app, _) = private_drag(clicks, 0., true, false);
        d.key(&mut app, "c", KeyMods::NONE.with_super());
        assert!(
            d.core.take_menu_actions().iter().any(
                |a| matches!(a,kui_native::MenuAction::SetClipboardSecret{text} if text==expected)
            ),
            "{clicks} clicks"
        );
        assert!(d.core.cell_selection().is_none());
    }
}

#[test]
fn blank_or_offscreen_private_selection_passes_cmd_c_to_the_program() {
    for offscreen in [false, true] {
        let (mut d, mut app, t) = private_drag(1, if offscreen { 0. } else { 1. }, true, false);
        if offscreen {
            app.feed_terminal(t, &b"\r\n".repeat(60));
            d.frame(&mut app);
        }
        d.key(&mut app, "c", KeyMods::NONE.with_super());
        assert!(!app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
        assert!(
            !d.core
                .take_menu_actions()
                .iter()
                .any(|a| matches!(a, kui_native::MenuAction::SetClipboardSecret { .. }))
        );
    }
}

#[test]
fn pc_copy_conceals_a_private_selection_and_respects_raw_mode() {
    use kui_native::{MenuAction, Platform};
    for platform in [Platform::Linux, Platform::Windows] {
        for raw in [false, true] {
            let (mut d, mut app, t) = private_drag(1, 0., false, raw);
            d.core.set_platform(platform);
            d.frame(&mut app);
            d.key(&mut app, "c", KeyMods::NONE.with_ctrl().with_shift());
            let copied = d
                .core
                .take_menu_actions()
                .iter()
                .any(|a| matches!(a,MenuAction::SetClipboardSecret{text} if text=="llo b"));
            assert_eq!(copied, !raw);
            assert_eq!(
                app.terms.map.get_mut(&t).unwrap().take_sent().is_empty(),
                !raw
            );
        }
    }
}

#[test]
fn remote_paste_rechecks_activity_and_confirms_an_unmarked_job() {
    let (mut d, mut app, t, _) = terminal_with_grid();
    app.terms
        .map
        .get_mut(&t)
        .unwrap()
        .set_domain("host", "host:/".into());
    let request = |d: &mut Drive, app: &mut Kawoosh| {
        d.press(app, "<C-S-v>");
        d.frame(app);
        assert!(d.core.awaiting_paste());
    };
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();

    request(&mut d, &mut app);
    d.press(&mut app, "<C-d>");
    assert_eq!(sent(&mut app), b"\x04");
    d.commit(&mut app, "late\n");
    assert!(app.confirm.is_none() && sent(&mut app).is_empty());

    request(&mut d, &mut app);
    d.commit(&mut app, "private\n");
    assert!(sent(&mut app).is_empty());
    assert!(!format!("{:?}", app.confirm.as_ref().unwrap()).contains("private"));
    d.frame(&mut app);
    d.press(&mut app, "y");
    assert_eq!(sent(&mut app), b"private\r");

    request(&mut d, &mut app);
    d.commit(&mut app, "stale\n");
    d.frame(&mut app);
    app.feed_terminal(t, b"\x1b]133;A\x07$ \x1b]133;B\x07");
    d.press(&mut app, "y");
    assert!(sent(&mut app).is_empty());

    request(&mut d, &mut app);
    app.feed_terminal(t, b"\x1b]133;A\x07$ \x1b]133;B\x07");
    d.commit(&mut app, "late\n");
    assert!(app.confirm.is_none() && sent(&mut app).is_empty());
    request(&mut d, &mut app);
    d.commit(&mut app, "fresh\n");
    assert_eq!(sent(&mut app), b"fresh\r");
}

#[test]
fn paste_requested_by_the_previous_terminal_session_is_cancelled() {
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    d.frame(&mut app);
    d.press(&mut app, "<C-S-v>");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    // A reconnect reuses the same pane and terminal ID.
    let size = app.terms.map[&t].size();
    app.terms.forget(t);
    app.terms
        .map
        .insert(t, kawoosh_term::Terminal::headless(size));
    d.input(&mut app, InputEvent::Commit("queued text".into()));
    assert!(app.terms.map.get_mut(&t).unwrap().take_sent().is_empty());
    d.press(&mut app, "<C-S-v>");
    d.frame(&mut app);
    d.input(&mut app, InputEvent::Commit("fresh".into()));
    assert_eq!(app.terms.map.get_mut(&t).unwrap().take_sent(), b"fresh");
}
#[cfg(unix)]
#[test]
fn delayed_paste_must_not_be_executed_by_the_shell_after_cat_exits() {
    let mut app = Kawoosh::new("t", "");
    drive::posix_shell(&mut app);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":terminal<CR>");
    let id = app.term_of_focused().unwrap();
    drive::wait_for_terminal(&mut d, &mut app, id);
    let wait_front = |d: &mut Drive, app: &mut Kawoosh, cat: bool| {
        for _ in 0..300 {
            d.frame(app);
            if let Some((pg, name)) = app.terms.map[&id].foreground_now()
                && (name == "cat") == cat
            {
                return pg;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("waiting for foreground change, cat={cat}");
    };
    wait_front(&mut d, &mut app, false);
    d.press(&mut app, "cat<CR>");
    let child = wait_front(&mut d, &mut app, true);
    d.press(&mut app, "<C-S-v>");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.press(&mut app, "<C-d>");
    let shell = wait_front(&mut d, &mut app, false);
    assert_ne!(child, shell);
    assert!(d.core.awaiting_paste());
    d.input(
        &mut app,
        InputEvent::Commit("echo delayed_$((44+55))\n".into()),
    );
    for _ in 0..50 {
        d.frame(&mut app);
        let screen = app.terms.map[&id].scrollback_text();
        assert!(
            !screen.contains("delayed_99"),
            "shell executed dropped job's input: {screen:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn private_copy_checks_the_current_raw_program_before_consuming_the_chord() {
    use kui_native::{MenuAction, Platform};
    use std::io::Read;
    use std::time::{Duration, Instant};
    let (mut d, mut app, t) = private_drag(1, 0., false, false);
    d.core.set_platform(Platform::Linux);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "terminal.raw",
        kawoosh_editor::Setting::List(vec![kawoosh_editor::Setting::Str("cat".into())]),
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ready"), "started\n").unwrap();
    let (mut term, mut output) = kawoosh_term::Terminal::spawn(
        Some("/bin/sh"),
        Some("read go; exec cat ready -"),
        Some(dir.path()),
        app.terms.map[&t].size(),
        &[],
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while term.foreground_now().is_none() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    // The screen still has a selection. Wait for cat without asking
    // the foreground cache about the new program.
    term.input(b"go\r");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let mut buf = [0; 128];
        while let Ok(n) = output.read(&mut buf) {
            if n == 0 {
                break;
            }
            text.extend_from_slice(&buf[..n]);
            if text.windows(7).any(|w| w == b"started") {
                let _ = tx.send(output);
                return;
            }
        }
    });
    let _reader = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    app.terms.map.insert(t, term);
    d.key(&mut app, "c", KeyMods::NONE.with_ctrl().with_shift());
    assert!(
        !d.core
            .take_menu_actions()
            .iter()
            .any(|a| matches!(a, MenuAction::SetClipboardSecret { .. }))
    );
}

#[cfg(unix)]
#[test]
fn paste_does_not_cross_pipelines_when_the_group_leaders_exit() {
    let mut app = Kawoosh::new("t", "");
    drive::posix_shell(&mut app);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":terminal<CR>");
    let id = app.term_of_focused().unwrap();
    drive::wait_for_terminal(&mut d, &mut app, id);
    let next = |d: &mut Drive, app: &mut Kawoosh, previous: &[i32]| {
        for _ in 0..500 {
            d.frame(app);
            if let Some((pg, _)) = app.terms.map[&id].paste_job()
                && pg > 0
                && !previous.contains(&pg)
            {
                return pg;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("waiting for another foreground group");
    };
    let shell = next(&mut d, &mut app, &[]);
    d.keys(&mut app, "true | cat </dev/tty; true | cat </dev/tty");
    d.press(&mut app, "<CR>");
    let first = next(&mut d, &mut app, &[shell]);
    d.press(&mut app, "<C-S-v>");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.press(&mut app, "<C-d>");
    next(&mut d, &mut app, &[shell, first]);
    d.commit(&mut app, "late input\n");
    d.keys(&mut app, "still here");
    d.press(&mut app, "<CR>");
    for _ in 0..300 {
        d.frame(&mut app);
        let screen = app.terms.map[&id].scrollback_text();
        assert!(!screen.contains("late input"), "{screen:?}");
        if screen.contains("still here") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("second pipeline did not receive keyboard input");
}
