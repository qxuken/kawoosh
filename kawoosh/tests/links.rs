//! Links (roadmap step 49): one finder for a link under a point
//! (`links.rs`) — `gx` on a path with its line, a ⌘-click in an editor
//! pane as `gx`, and a URL in a terminal's ⌘-click as well as a path.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kui_native::{InputEvent, KeyMods, Vec2};

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

fn tree(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-links-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "l1\nl2\nl3\nl4\nl5\n").unwrap();
    std::fs::write(dir.join("notes/b.txt"), "beside\n").unwrap();
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

fn open(d: &mut Drive, app: &mut Kawoosh, path: &std::path::Path) {
    ex(d, app, &format!("e {}", path.display()));
    app.wait_for_open();
    d.frame(app);
}

fn focused(app: &Kawoosh) -> (String, usize) {
    let v = app.focused_view().unwrap();
    let buf = app.ed.buffer_of(v);
    (
        buf.name.clone(),
        buf.line_of(app.ed.views[v].sels.primary().head),
    )
}

/// `gx` on a path as the tools print one opens it at its line: looked
/// for beside the buffer's file first, then under the working directory.
#[test]
fn gx_follows_a_path_with_its_line() {
    let dir = tree("gx");
    std::fs::write(
        dir.join("notes/a.txt"),
        "the bug: src/lib.rs:4 and b.txt beside\n",
    )
    .unwrap();
    let mut app = Kawoosh::new("t", "");
    app.set_cwd(&dir);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    open(&mut d, &mut app, &dir.join("notes/a.txt"));
    // Under the working directory, at line 4.
    d.keys(&mut app, "/lib");
    d.key(&mut app, "enter", KeyMods::default());
    d.press(&mut app, "gx");
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(focused(&app), ("lib.rs".into(), 3), "{}", app.ed.message);
    // Beside the file.
    open(&mut d, &mut app, &dir.join("notes/a.txt"));
    d.keys(&mut app, "/b.txt");
    d.key(&mut app, "enter", KeyMods::default());
    d.press(&mut app, "gx");
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(focused(&app).0, "b.txt", "{}", app.ed.message);
    std::fs::remove_dir_all(&dir).ok();
}

/// With ⌘ (ctrl) held, a click in an editor pane is `gx` where it
/// lands: a URL handed to the OS, nothing selected.
#[test]
fn a_cmd_click_in_an_editor_pane_follows_the_link() {
    let mut app = Kawoosh::new("t", "docs at https://kawoosh.dev/docs today\n");
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let lines = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.label.as_deref() == Some("lines"))
        .unwrap();
    let (cw, lh) = app.cell_metrics();
    let at = |col: f32| (lines.rect.x + (col + 0.5) * cw, lines.rect.y + lh / 2.0);
    // A plain click only places the caret.
    let (x, y) = at(12.0);
    d.click(&mut app, x, y);
    assert_eq!(app.urls_opened.as_deref(), Some(&[][..]));
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_super()));
    d.click(&mut app, x, y);
    assert_eq!(
        app.urls_opened.as_deref(),
        Some(&["https://kawoosh.dev/docs".to_string()][..]),
        "{}",
        app.ed.message
    );
    let v = app.focused_view().unwrap();
    assert!(
        app.ed.views[v].sels.primary().is_empty(),
        "nothing selected"
    );
    // Off the link, it says so and opens nothing.
    let (x, y) = at(1.0);
    d.click(&mut app, x, y);
    assert_eq!(app.urls_opened.as_ref().map(Vec::len), Some(1));
    assert_eq!(app.ed.message, "no link under the caret");
}

/// A URL in a terminal is a link to ⌘-click as a path is: underlined
/// under the pointer while ⌘ is held, and handed to the OS.
#[test]
fn a_cmd_click_on_a_url_in_a_terminal_opens_it() {
    let mut app = Kawoosh::new("t", "");
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"see https://kawoosh.dev/x for more\r\n");
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    let at = |col: f32| Vec2::new(cells.rect.x + col * cw, cells.rect.y + 0.5 * ch);
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    d.frame(&mut app);
    d.input(&mut app, InputEvent::CursorMoved(at(10.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        d.core.cursor_shape(),
        kui_native::CursorShape::Pointer,
        "a URL is a link"
    );
    d.click(&mut app, at(10.5).x, at(10.5).y);
    assert_eq!(
        app.urls_opened.as_deref(),
        Some(&["https://kawoosh.dev/x".to_string()][..]),
        "{}",
        app.ed.message
    );
}

/// A URL a long line wrapped across the terminal's edge is one link: a
/// ⌘-click on either of its rows opens all of it, and the hover
/// underlines both.
#[test]
fn a_cmd_click_on_a_wrapped_url_in_a_terminal_opens_all_of_it() {
    let mut app = Kawoosh::new("t", "");
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    d.frame(&mut app);
    let cols = app.terms.map[&t].size().cols as usize;
    let url = format!("https://kawoosh.dev/{}", "x".repeat(cols));
    app.feed_terminal(t, format!("see {url} for more\r\n").as_bytes());
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    let at =
        |row: f32, col: f32| Vec2::new(cells.rect.x + col * cw, cells.rect.y + (row + 0.5) * ch);
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    d.frame(&mut app);
    d.input(&mut app, InputEvent::CursorMoved(at(1.0, 3.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        d.core.cursor_shape(),
        kui_native::CursorShape::Pointer,
        "the URL's second row is the link too"
    );
    d.click(&mut app, at(1.0, 3.5).x, at(1.0, 3.5).y);
    d.click(&mut app, at(0.0, 10.5).x, at(0.0, 10.5).y);
    assert_eq!(
        app.urls_opened.as_deref(),
        Some(&[url.clone(), url][..]),
        "{}",
        app.ed.message
    );
}

/// A link a program prints on purpose (OSC 8, roadmap step 54) is the
/// one ⌘-hover underlines and ⌘-click opens: its address, not its text,
/// shown at the grid's foot while hovered; a `file://` one opens in an
/// editor at its fragment's line, and one on another machine is said
/// to be, not opened.
#[test]
fn a_programs_link_in_a_terminal_opens_its_address() {
    let dir = tree("osc8");
    let mut app = Kawoosh::new("t", "");
    app.set_cwd(&dir);
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    // As a program writes the URL: `file:///C:/…` on Windows.
    let lib = dir.join("src/lib.rs").display().to_string();
    let lib = match cfg!(windows) {
        true => format!("/{}", lib.replace('\\', "/")),
        false => lib,
    };
    app.feed_terminal(
        t,
        format!(
            "see \x1b]8;;https://kawoosh.dev/docs\x1b\\the docs\x1b]8;;\x1b\\ now\r\n\
             \x1b]8;;file://{lib}#L4\x1b\\lib\x1b]8;;\x1b\\\r\n\
             \x1b]8;;file://far.example/etc/x\x1b\\far\x1b]8;;\x1b\\\r\n"
        )
        .as_bytes(),
    );
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    let at =
        |row: f32, col: f32| Vec2::new(cells.rect.x + col * cw, cells.rect.y + (row + 0.5) * ch);
    let shown = |d: &Drive| {
        d.core
            .nodes()
            .into_iter()
            .filter_map(|n| n.text)
            .any(|t| t == "https://kawoosh.dev/docs")
    };
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    d.frame(&mut app);
    d.input(&mut app, InputEvent::CursorMoved(at(0.0, 5.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(d.core.cursor_shape(), kui_native::CursorShape::Pointer);
    assert!(shown(&d), "the address, where the text says `the docs`");
    d.click(&mut app, at(0.0, 5.5).x, at(0.0, 5.5).y);
    assert_eq!(
        app.urls_opened.as_deref(),
        Some(&["https://kawoosh.dev/docs".to_string()][..]),
        "{}",
        app.ed.message
    );
    // Off the link, nothing is shown.
    d.input(&mut app, InputEvent::CursorMoved(at(0.0, 14.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(!shown(&d));
    // Another machine's file: said, not opened.
    d.click(&mut app, at(2.0, 1.5).x, at(2.0, 1.5).y);
    assert_eq!(
        app.ed.message,
        "file://far.example/etc/x: a file on another machine"
    );
    // This machine's: in an editor, at the fragment's line.
    d.click(&mut app, at(1.0, 1.5).x, at(1.0, 1.5).y);
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(focused(&app), ("lib.rs".into(), 3), "{}", app.ed.message);
    assert_eq!(app.urls_opened.as_ref().map(Vec::len), Some(1));
    std::fs::remove_dir_all(&dir).ok();
}

/// A ⌘-click is kawoosh's even while the program reports the mouse
/// (terminal-keys.md Decision 6): a report has no bit for ⌘, so it was a
/// plain click to the program and never the link. A ctrl-click, which a
/// report can carry, stays the program's then.
#[test]
fn a_cmd_click_opens_a_link_while_the_program_reports_the_mouse() {
    let mut app = Kawoosh::new("t", "");
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    // Click reports, SGR, as a full-screen program asks.
    app.feed_terminal(
        t,
        b"\x1b[?1000h\x1b[?1006hsee https://kawoosh.dev/x for more\r\n",
    );
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    let at = |col: f32| Vec2::new(cells.rect.x + col * cw, cells.rect.y + 0.5 * ch);
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();
    sent(&mut app);
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    d.frame(&mut app);
    d.click(&mut app, at(10.5).x, at(10.5).y);
    assert_eq!(
        app.urls_opened.as_deref(),
        Some(&[][..]),
        "ctrl: the program's"
    );
    assert!(
        String::from_utf8_lossy(&sent(&mut app)).contains("\x1b[<"),
        "the click reported"
    );
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_super()));
    d.frame(&mut app);
    d.input(&mut app, InputEvent::CursorMoved(at(10.5)));
    d.frame(&mut app);
    d.frame(&mut app);
    d.click(&mut app, at(10.5).x, at(10.5).y);
    assert_eq!(
        app.urls_opened.as_deref(),
        Some(&["https://kawoosh.dev/x".to_string()][..]),
        "⌘: kawoosh's"
    );
    assert!(sent(&mut app).is_empty(), "nothing reported under ⌘");
}

/// A `file://` URL in a terminal's text — as Node prints a stack
/// trace's frame, with the line after it — is a path to ⌘-click: it
/// opens in an editor at that line, never handed to the OS, the URL's
/// escapes read (`%20`).
#[test]
fn a_cmd_click_on_a_file_url_in_a_terminal_opens_it_at_its_line() {
    let dir = tree("file-url");
    std::fs::create_dir_all(dir.join("kui pkg")).unwrap();
    let js = dir.join("kui pkg/encoder.js");
    let text: String = (1..=700).map(|n| format!("line {n}\n")).collect();
    std::fs::write(&js, text).unwrap();
    let mut app = Kawoosh::new("t", "");
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    // As Node writes the URL: `file:///C:/…` on Windows.
    let url = js.display().to_string().replace(' ', "%20");
    let url = match cfg!(windows) {
        true => format!("/{}", url.replace('\\', "/")),
        false => url,
    };
    app.feed_terminal(
        t,
        format!("file://{url}:602\r\n          f[fi++] = PR.windowEvents.id;\r\n").as_bytes(),
    );
    d.frame(&mut app);
    d.frame(&mut app);
    let cells = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap();
    let (cw, ch) = app.cell_metrics();
    let at = Vec2::new(cells.rect.x + 10.5 * cw, cells.rect.y + 0.5 * ch);
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_super()));
    d.frame(&mut app);
    d.input(&mut app, InputEvent::CursorMoved(at));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        d.core.cursor_shape(),
        kui_native::CursorShape::Pointer,
        "a file URL is a link"
    );
    d.click(&mut app, at.x, at.y);
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(
        focused(&app),
        ("encoder.js".into(), 601),
        "{}",
        app.ed.message
    );
    assert_eq!(app.urls_opened.as_deref(), Some(&[][..]), "not the OS's");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn private_grid_links_keep_hidden_targets_out_of_previews_and_messages() {
    let mut app = Kawoosh::new("t", "");
    app.urls_opened = Some(Vec::new());
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(
        t,
        b"\x1b]8;;file://far.example/demo_marker_42\x1b\\far\x1b]8;;\x1b\\\r\n\
         \x1b]8;;https://example.com/demo_marker_42\x1b\\docs\x1b]8;;\x1b\\\r\n",
    );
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
    d.input(&mut app, InputEvent::Modifiers(KeyMods::NONE.with_ctrl()));
    d.frame(&mut app);
    for (row, message) in [
        (0., "private link unavailable"),
        (1., "opened private link"),
    ] {
        let point = Vec2::new(cells.x + cw * 1.5, cells.y + (row + 0.5) * ch);
        d.input(&mut app, InputEvent::CursorMoved(point));
        d.frame(&mut app);
        d.frame(&mut app);
        assert_eq!(d.core.cursor_shape(), kui_native::CursorShape::Pointer);
        assert!(
            !d.core
                .nodes()
                .iter()
                .filter_map(|n| n.text.as_deref())
                .any(|s| s.contains("demo_marker_42"))
        );
        d.click(&mut app, point.x, point.y);
        d.frame(&mut app);
        assert_eq!(app.ed.message, message);
        assert!(!app.notes.render_log().contains("demo_marker_42"));
    }
    assert_eq!(
        app.urls_opened.unwrap(),
        ["https://example.com/demo_marker_42"]
    );
}

#[test]
fn private_file_link_stays_hidden_through_async_open_completion() {
    private_async_open(false);
}

#[test]
fn private_scrollback_diagnostic_keeps_the_filename_out_of_completion() {
    private_async_open(true);
}

fn private_async_open(scrollback: bool) {
    use std::io::Write;
    let dir = tree(if scrollback {
        "private-scrollback"
    } else {
        "private-async"
    });
    let path = dir.join("demo_marker_42.txt");
    let mut file = std::fs::File::create(&path).unwrap();
    let block = ("a".repeat(1023) + "\n").repeat(64);
    for _ in 0..kawoosh::app::ASYNC_OPEN_BYTES.div_ceil(block.len()) {
        file.write_all(block.as_bytes()).unwrap();
    }
    drop(file);
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    if scrollback {
        app.feed_terminal(t, format!("{}:1: error\r\n", path.display()).as_bytes());
        d.frame(&mut app);
        d.frame(&mut app);
        app.scrollback_to_buffer(t);
        d.frame(&mut app);
        assert!(app.ed.buffer_of(app.focused_view().unwrap()).private);
        d.press(&mut app, "gg0<CR>");
    } else {
        let uri = path.to_string_lossy().replace('\\', "/");
        app.feed_terminal(
            t,
            format!(
                "\x1b]8;;file:///{}\x1b\\docs\x1b]8;;\x1b\\\r\n",
                uri.trim_start_matches('/')
            )
            .as_bytes(),
        );
        d.frame(&mut app);
        d.frame(&mut app);
        assert!(app.open_location_at(t, 0, 1));
    }
    let id = app.ed.buffer_at(&path).unwrap();
    assert!(app.ed.buffers[id].loading().is_some());
    app.wait_for_open();
    assert!(app.ed.buffers[id].loading().is_none());
    assert_eq!(app.ed.buffers[id].len(), kawoosh::app::ASYNC_OPEN_BYTES);
    assert_eq!(app.ed.message, "opened private link");
    d.frame(&mut app);
    assert!(!app.notes.render_log().contains("demo_marker_42"));
    drop(app);
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn private_scrollback_hides_immediate_read_errors() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tree("private-denied");
    let path = dir.join("demo_marker.txt");
    std::fs::write(&path, "private").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&path).is_ok() {
        // A privileged test runner can read even mode 000.
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(t, format!("{}:1: error\r\n", path.display()).as_bytes());
    d.frame(&mut app);
    d.frame(&mut app);
    app.scrollback_to_buffer(t);
    d.frame(&mut app);
    d.press(&mut app, "gg0<CR>");
    assert_eq!(app.ed.message, "private link unavailable");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_private_directory_listing_error_hides_its_path_after_open_returns() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tree("private-listing");
    let path = dir.join("demo_marker_42");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&path).is_ok() {
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    let mut app = Kawoosh::new("t", "");
    let mut d = Drive::new(900., 500.);
    d.extension("lua", app.attach_lua().unwrap()).unwrap();
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(
        t,
        format!(
            "\x1b]8;;file://{}\x1b\\docs\x1b]8;;\x1b\\\r\n",
            path.display()
        )
        .as_bytes(),
    );
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(app.open_location_at(t, 0, 1));
    d.settle(&mut app);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(app.ed.message, "private link unavailable");
    assert!(!app.notes.render_log().contains("demo_marker_42"));
}

#[test]
fn private_binary_refusal_hides_the_basename_in_both_message_and_log() {
    private_binary_refusal(false);
}

#[test]
fn the_only_scrollback_pane_does_not_preload_a_refused_private_binary() {
    private_binary_refusal(true);
}

fn private_binary_refusal(only: bool) {
    let path = tree(if only {
        "only-private-binary"
    } else {
        "private-binary"
    })
    .join("demo_marker.key");
    std::fs::write(&path, b"\0test binary\n").unwrap();
    let mut app = Kawoosh::new("t", "");
    let ext = app.attach_lua().unwrap();
    let mut d = Drive::new(960., 540.);
    d.extension("lua", ext).unwrap();
    d.frame(&mut app);
    let origin = app.layout.focused();
    let t = app.add_headless_terminal();
    if only {
        app.layout.close(origin);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(kawoosh::app::ASYNC_OPEN_BYTES as u64)
            .unwrap();
    }
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(t, format!("{}:1: error\r\n", path.display()).as_bytes());
    d.frame(&mut app);
    d.frame(&mut app);
    app.scrollback_to_buffer(t);
    d.frame(&mut app);
    d.press(&mut app, "gg0<CR>");
    d.settle(&mut app);
    assert!(
        app.ed.message.contains("bytes are not shown"),
        "{}",
        app.ed.message
    );
    assert!(app.ed.buffer_at(&path).is_none());
    assert!(!app.ed.message.contains("demo_marker"));
    assert!(!app.notes.render_log().contains("demo_marker"));
}

#[test]
fn private_link_draft_conflict_hides_destination() {
    private_draft(false);
}

#[test]
fn private_link_recovery_write_error_hides_destination() {
    private_draft(true);
}

fn private_draft(reject: bool) {
    use kui_native::App;
    let dir = tempfile::tempdir().unwrap();
    let root = kawoosh_systems::fs::canonicalize(dir.path()).unwrap();
    let db = root.join("state.db");
    let path = root.join("demo_marker_42.txt");
    std::fs::write(&path, "aaa\n").unwrap();
    {
        let mut a = Kawoosh::from_file(&path);
        a.set_cwd(&root);
        a.open_store(Some(&db));
        let mut d = Drive::new(900., 500.);
        d.frame(&mut a);
        d.keys(&mut a, "x");
        a.teardown();
        assert_eq!(a.store.as_ref().unwrap().history_keys().len(), 1);
    }
    std::fs::write(&path, if reject { "aa\n" } else { "aaa\nmore\n" }).unwrap();
    let mut app = Kawoosh::new("t", "");
    app.set_cwd(&root);
    app.open_store(Some(&db));
    if reject {
        app.log_sink =
            kawoosh::logger::Logger::install(app.wake_handle(), kawoosh::notify::Level::Debug);
        rusqlite::Connection::open(&db).unwrap().execute_batch(
            "CREATE TRIGGER reject_draft BEFORE INSERT ON histories BEGIN SELECT RAISE(FAIL, 'draft rejected'); END;"
        ).unwrap();
    }
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    let t = app.add_headless_terminal();
    app.terms.spawned.entry(t).or_default().private = true;
    app.feed_terminal(
        t,
        format!(
            "\x1b]8;;file:///{}\x1b\\report\x1b]8;;\x1b\\\r\n",
            path.to_string_lossy()
                .replace('\\', "/")
                .trim_start_matches('/')
        )
        .as_bytes(),
    );
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(!app.notes.render_log().contains("demo_marker_42"));
    assert!(app.open_location_at(t, 0, 1));
    d.frame(&mut app);
    assert_eq!(
        app.ed.buffers[app.ed.buffer_at(&path).unwrap()].text(),
        "aa\n"
    );
    let log = app.notes.render_log();
    assert!(!log.contains("demo_marker_42"), "{log}");
    let warning = if reject {
        "draft rejected"
    } else {
        "changed on disk"
    };
    assert!(log.contains(warning), "{log}");
}
