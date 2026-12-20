//! The scrolling tab (docs/design/scrolling-tab.md, roadmap step 11):
//! a strip of columns beside the tree, the viewport following the
//! focus, the tree's keys read on the strip's axis, and a session that
//! keeps the kind.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::layout::{Content, Width};
use kui_native::{KeyMods, Vec2};

fn fractional_app(name: &str, text: &str) -> Kawoosh {
    let mut app = Kawoosh::new(name, text);
    app.ed.settings.set(
        kawoosh_editor::Layer::User,
        "layout.column_width",
        kawoosh_editor::Setting::Str("half".into()),
    );
    app
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

fn ctrl_w(d: &mut Drive, app: &mut Kawoosh, then: &str) {
    d.press(app, "<C-w>");
    d.press(app, then);
}

/// Frames until the slides have run their course and the layout
/// events have landed: the harness's keys pass no time, so a test that
/// wants the rects a hand would see asks for the time between
/// keystrokes. A key needs none — kui hands it to the sink that holds
/// focus wherever the frame drew it (its F79), which
/// `a_key_reaches_a_column_the_glide_has_not_finished_moving` pins.
fn settle(d: &mut Drive, app: &mut Kawoosh) {
    for _ in 0..12 {
        d.advance(0.05);
        d.frame(app);
    }
}

/// The columns' panes, left to right, and each one's width.
fn columns(app: &Kawoosh) -> Vec<(Vec<u64>, Width)> {
    app.layout
        .tab()
        .strip()
        .expect("a strip")
        .columns
        .iter()
        .map(|c| {
            let mut ps = Vec::new();
            c.node.panes(&mut ps);
            (ps, c.width)
        })
        .collect()
}

/// Where the strip's columns were *drawn* last frame, left to right —
/// the eased position, which is what a glide moves and what kui hits
/// against, where `Layout::rects` is where layout put them.
fn drawn_columns(d: &Drive) -> Vec<(f32, f32)> {
    d.core
        .nodes()
        .iter()
        .filter(|n| {
            n.label
                .as_deref()
                .is_some_and(|l| l.starts_with("col") && l[3..].parse::<u64>().is_ok())
        })
        .map(|n| (n.rect.x, n.rect.w))
        .collect()
}

/// Whether the pane's rect, as drawn last frame, lies inside the
/// window's width.
fn in_view(d: &Drive, app: &Kawoosh, pane: u64, vw: f32) -> bool {
    let _ = d;
    let r = app.layout.rects.get(&pane).copied().expect("a drawn pane");
    r.x >= -1.0 && r.x + r.w <= vw + 1.0
}

#[test]
fn a_strip_scrolls_to_the_focus_and_reads_the_trees_keys_on_its_axis() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    assert!(app.layout.tab().is_scroll());
    assert!(
        app.ed.message.starts_with("a strip: 1 column"),
        "{}",
        app.ed.message
    );
    assert_eq!(columns(&app), [(vec![1], Width::Full)], "a lone pane fills");
    // Three splits beside: three new columns at the default half, the
    // ribbon two and a half windows wide; the fourth is focused and,
    // once the frame settles, drawn inside the window.
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    assert_eq!(app.layout.visible_panes(), [1, 2, 3, 4]);
    assert_eq!(app.layout.focused(), 4);
    assert_eq!(columns(&app)[3].1, Width::Half);
    settle(&mut d, &mut app);
    assert!(
        in_view(&d, &app, 4, vw),
        "the new column is revealed: {:?}",
        app.layout.rects[&4]
    );
    assert!(!in_view(&d, &app, 1, vw), "the first scrolled off");
    let r4 = app.layout.rects[&4];
    assert!((r4.w - vw / 2.0).abs() < 8.0, "a half: {r4:?}");
    // `<C-w>h` walks the columns by index, each revealed as it lands.
    ctrl_w(&mut d, &mut app, "h");
    assert_eq!(app.layout.focused(), 3);
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 3, vw), "{:?}", app.layout.rects[&3]);
    ctrl_w(&mut d, &mut app, "h");
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "h");
    assert_eq!(app.layout.focused(), 1);
    settle(&mut d, &mut app);
    assert!(
        in_view(&d, &app, 1, vw),
        "the first is back in view: {:?}",
        app.layout.rects[&1]
    );
    assert!(!in_view(&d, &app, 4, vw));
    ctrl_w(&mut d, &mut app, "h");
    assert_eq!(app.layout.focused(), 1, "the strip's edge");
    // A split below is a stack inside the column, and `<C-w>j` `<C-w>k`
    // move inside it.
    ctrl_w(&mut d, &mut app, "s");
    assert_eq!(columns(&app)[0].0, [1, 5]);
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "k");
    assert_eq!(app.layout.focused(), 1);
    // Beside from a stack: the column after takes the pane at this
    // pane's row, else its top.
    ctrl_w(&mut d, &mut app, "l");
    assert_eq!(app.layout.focused(), 2);
    settle(&mut d, &mut app);
    // `<C-w>L` moves the column along the strip, the keyboard on it.
    ctrl_w(&mut d, &mut app, "L");
    assert_eq!(app.layout.visible_panes(), [1, 5, 3, 2, 4]);
    assert_eq!(app.layout.focused(), 2);
    assert_eq!(app.ed.message, "column 3 of 4");
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "H");
    assert_eq!(app.layout.visible_panes(), [1, 5, 2, 3, 4]);
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "H");
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "H");
    assert_eq!(app.ed.message, "nowhere further left");
    settle(&mut d, &mut app);
    // `<C-w>>` steps the width through the presets, and says where it
    // landed; `<C-w><` steps it back.
    ctrl_w(&mut d, &mut app, ">");
    assert_eq!(columns(&app)[0].1, Width::TwoThirds);
    assert_eq!(app.ed.message, "column two-thirds");
    ctrl_w(&mut d, &mut app, ">");
    ctrl_w(&mut d, &mut app, ">");
    assert_eq!(columns(&app)[0].1, Width::Full);
    assert_eq!(app.ed.message, "column full already");
    d.press(&mut app, "3");
    ctrl_w(&mut d, &mut app, "<");
    assert_eq!(columns(&app)[0].1, Width::Third);
    settle(&mut d, &mut app);
    assert!((app.layout.rects[&2].w - vw / 3.0).abs() < 8.0);
    // A column widened at the right edge of the viewport comes wholly
    // into view rather than growing past it.
    ctrl_w(&mut d, &mut app, "l");
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "l");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.focused(), 3);
    let r = app.layout.rects[&3];
    assert!(
        r.x + r.w <= vw + 1.0 && r.x + r.w > vw - 40.0,
        "at the right edge: {r:?}"
    );
    ctrl_w(&mut d, &mut app, ">");
    assert_eq!(columns(&app)[2].1, Width::TwoThirds);
    settle(&mut d, &mut app);
    let r = app.layout.rects[&3];
    assert!((r.w - vw * 2.0 / 3.0).abs() < 8.0, "{r:?}");
    assert!(in_view(&d, &app, 3, vw), "widened into view: {r:?}");
    ctrl_w(&mut d, &mut app, "h");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.focused(), 1);
    ctrl_w(&mut d, &mut app, "h");
    settle(&mut d, &mut app);
    // Closing a column's last pane takes the column, the keyboard to
    // the column before.
    ctrl_w(&mut d, &mut app, "q");
    assert_eq!(app.layout.visible_panes(), [1, 5, 3, 4]);
    assert_eq!(app.layout.focused(), 1);
    settle(&mut d, &mut app);
    // Back to a tree and to a strip again: the stack survives both.
    ex(&mut d, &mut app, "layout tree");
    assert!(!app.layout.tab().is_scroll());
    assert_eq!(app.ed.message, "a tree: 4 panes");
    assert_eq!(app.layout.visible_panes(), [1, 5, 3, 4]);
    ex(&mut d, &mut app, "layout");
    assert!(app.layout.tab().is_scroll(), "bare :layout flips");
    assert_eq!(columns(&app)[0].0, [1, 5]);
    ex(&mut d, &mut app, "layout");
    assert!(!app.layout.tab().is_scroll());
    // In a tree the same key carries the pane past its neighbour
    // rather than a column along a ribbon, and the pane keeps the
    // keyboard.
    d.frame(&mut app);
    let before = app.layout.visible_panes();
    ctrl_w(&mut d, &mut app, "L");
    assert_eq!(app.layout.focused(), 1);
    assert_ne!(app.layout.visible_panes(), before, "the pane moved");
    // `zs` in a tree says what would make it a strip.
    d.press(&mut app, "zs");
    assert!(
        app.ed.message.contains(":layout scroll"),
        "{}",
        app.ed.message
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn the_gap_drags_a_columns_width_and_a_click_reveals_a_column() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    // The window opens as a strip (`layout.default`); a column beside
    // and the first made a half gives two columns side by side.
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "h");
    ctrl_w(&mut d, &mut app, "<");
    ctrl_w(&mut d, &mut app, "<");
    settle(&mut d, &mut app);
    let r1 = app.layout.rects[&1];
    let r2 = app.layout.rects[&2];
    assert!(r1.x.abs() < 1.0 && (r1.w - vw / 2.0).abs() < 8.0, "{r1:?}");
    assert!((r2.x - vw / 2.0).abs() < 8.0, "{r2:?}");
    // The gap after the first column dragged to a third of the window
    // leaves the column at that fraction, a ratio, the second column
    // following it.
    let gap_x = r1.x + r1.w + 2.0;
    let gap_y = r1.y + r1.h / 2.0;
    d.drag(
        &mut app,
        Vec2::new(gap_x, gap_y),
        Vec2::new(vw / 3.0, gap_y),
    );
    settle(&mut d, &mut app);
    let w = app.layout.tab().strip().unwrap().columns[0].width;
    assert!(
        matches!(w, Width::Ratio(r) if (r - 1.0 / 3.0).abs() < 0.03),
        "{w:?}"
    );
    assert!((app.layout.rects[&1].w - vw / 3.0).abs() < 8.0);
    assert!((app.layout.rects[&2].x - vw / 3.0).abs() < 12.0);
    // A preset key snaps the ratio to the nearest before it steps.
    ctrl_w(&mut d, &mut app, ">");
    assert_eq!(
        app.layout.tab().strip().unwrap().columns[0].width,
        Width::Half
    );
    // A click on the second column focuses it; a third column added
    // there and then a click back on the first reveals the first.
    d.click(&mut app, r2.x + 20.0, r2.y + 8.0);
    assert_eq!(app.layout.focused(), 2);
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 3, vw));
    assert!(!in_view(&d, &app, 1, vw), "{:?}", app.layout.rects[&1]);
    ctrl_w(&mut d, &mut app, "h");
    ctrl_w(&mut d, &mut app, "h");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.focused(), 1);
    assert!(in_view(&d, &app, 1, vw));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The last column has a handle too, at its right edge and inside its
/// width: a lone column is dragged narrower and wider by it, and the
/// last of a ribbon scrolled to its end keeps its place under the
/// pointer — the ribbon holds its length while the drag lasts, where a
/// shorter one would be scrolled back and each move measure a width
/// from an edge the move before had shifted.
#[test]
fn the_last_column_drags_by_its_right_edge() {
    use kui_native::InputEvent;
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    settle(&mut d, &mut app);
    let r = app.layout.rects[&1];
    assert!(
        r.x.abs() < 1.0 && r.x + r.w < vw - 3.0 && r.x + r.w > vw - 9.0,
        "a lone column, its handle after it: {r:?}"
    );
    let y = r.y + r.h / 2.0;
    d.drag(&mut app, Vec2::new(vw - 2.0, y), Vec2::new(vw / 2.0, y));
    settle(&mut d, &mut app);
    let w = app.layout.tab().strip().unwrap().columns[0].width;
    assert!(
        matches!(w, Width::Ratio(r) if (r - 0.5).abs() < 0.02),
        "{w:?}"
    );
    let r = app.layout.rects[&1];
    assert!((r.x + r.w - vw / 2.0).abs() < 8.0, "{r:?}");
    // And wider again.
    d.drag(
        &mut app,
        Vec2::new(vw / 2.0, y),
        Vec2::new(vw * 2.0 / 3.0, y),
    );
    settle(&mut d, &mut app);
    let w = app.layout.tab().strip().unwrap().columns[0].width;
    assert!(
        matches!(w, Width::Ratio(r) if (r - 2.0 / 3.0).abs() < 0.02),
        "{w:?}"
    );
    // Three halves, the keyboard on the last: the ribbon is at its end.
    ex(&mut d, &mut app, "set layout.column_width=half");
    app.layout.tab_mut().strip_mut().unwrap().columns[0].width = Width::Half;
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    let last = app.layout.focused();
    let r = app.layout.rects[&last];
    assert!((r.w - vw / 2.0).abs() < 8.0 && in_view(&d, &app, last, vw));
    // Its handle taken left in steps, a frame after each as a hand's
    // drag has: the column's left edge stays where it was and its
    // right edge is the pointer's.
    let from = r.x + r.w + 2.0;
    d.input(&mut app, InputEvent::CursorMoved(Vec2::new(from, y)));
    d.input(&mut app, InputEvent::mouse_down(1));
    for step in 1..=5 {
        let x = from - 40.0 * step as f32;
        d.input(&mut app, InputEvent::CursorMoved(Vec2::new(x, y)));
        d.frame(&mut app);
        d.frame(&mut app);
    }
    d.input(&mut app, InputEvent::mouse_up());
    settle(&mut d, &mut app);
    let after = app.layout.rects[&last];
    assert!((after.x - r.x).abs() < 2.0, "{r:?} then {after:?}");
    assert!(
        (after.x + after.w - (r.x + r.w - 200.0)).abs() < 8.0,
        "{r:?} then {after:?}"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_new_tab_follows_the_default_and_a_session_keeps_the_kind() {
    let dir = std::env::temp_dir().join(format!("kawoosh-strip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "1\n2\n3\n").unwrap();
    std::fs::write(&b, "x\ny\n").unwrap();
    let db = dir.join("state.db");

    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&a);
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.open_store(Some(&db));
    d.frame(&mut app);
    // `layout.default` is the strip, and it decided the window's own
    // first tab as well as what `:tabnew` opens; set to `tree` it
    // makes the next tab a tree, the strip beside it untouched.
    assert!(app.layout.tab().is_scroll(), "the window opened as a strip");
    ex(&mut d, &mut app, "set layout.default=tree");
    d.frame(&mut app);
    ex(&mut d, &mut app, "tabnew");
    assert!(!app.layout.tab().is_scroll());
    assert!(app.layout.tabs[0].is_scroll());
    ex(&mut d, &mut app, "tab close");
    ex(&mut d, &mut app, "set layout.default=scroll");
    ex(&mut d, &mut app, "set layout.column_width=third");
    d.frame(&mut app);
    ex(&mut d, &mut app, "tabnew");
    assert!(app.layout.tab().is_scroll());
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    ctrl_w(&mut d, &mut app, "v");
    ex(&mut d, &mut app, &format!("e {}", a.display()));
    ctrl_w(&mut d, &mut app, "s");
    // The split asks; `<CR>` is the same buffer.
    d.press(&mut app, "<CR>");
    ctrl_w(&mut d, &mut app, ">");
    assert_eq!(
        columns(&app).iter().map(|c| c.1).collect::<Vec<_>>(),
        [Width::Third, Width::Half]
    );
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit);
    drop(app);

    let mut d = Drive::new(900.0, 500.0);
    let mut app = fractional_app("*scratch*", "");
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.open_store(Some(&db));
    assert!(app.restore_session());
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    assert!(
        app.layout.tabs[0].is_scroll(),
        "the window's own tab, a strip"
    );
    assert_eq!(app.layout.tab, 1);
    assert!(app.layout.tab().is_scroll(), "the strip came back as one");
    let cols = columns(&app);
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0].0.len(), 1);
    assert_eq!(cols[1].0.len(), 2, "the stack");
    assert_eq!(cols[0].1, Width::Third);
    assert_eq!(cols[1].1, Width::Half);
    let name = |p: u64| match app.layout.content(p) {
        Some(Content::Editor(v)) => app.ed.buffer_of(v).name.clone(),
        _ => String::new(),
    };
    assert_eq!(name(cols[0].0[0]), "b.txt");
    assert_eq!(name(cols[1].0[0]), "a.txt");
    // A file from before the scrolling tab has no kind: a tree.
    let json = r#"{"tabs":[{"root":{"kind":"pane","content":"editor","path":"__A__","line":0,"col":0,"top":0},"focused":0}],"tab":0,"dock_open":false,"dock_ratio":0.3}"#
        .replace("__A__", &a.display().to_string().replace('\\', "\\\\"));
    let data: kawoosh::session::SessionData = serde_json::from_str(&json).unwrap();
    assert!(app.restore_session_data(&data));
    assert!(!app.layout.tab().is_scroll());
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn each_tab_keeps_its_own_strip_and_a_moved_tab_stays_in_view() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    // Tab 1: a strip scrolled to its third column.
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 3, vw));
    // Tab 2: a strip too, at its first column.
    ex(&mut d, &mut app, "set layout.default=scroll");
    d.frame(&mut app);
    ex(&mut d, &mut app, "tabnew");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "h");
    settle(&mut d, &mut app);
    let (t2a, t2b) = (app.layout.visible_panes()[0], app.layout.visible_panes()[1]);
    assert!(in_view(&d, &app, t2a, vw));
    // Back and forth: each tab's strip is where it was left.
    d.keys(&mut app, "gt");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.tab, 0);
    assert!(in_view(&d, &app, 3, vw), "{:?}", app.layout.rects[&3]);
    assert!(!in_view(&d, &app, 1, vw));
    d.keys(&mut app, "gt");
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, t2a, vw));
    // Two halves and the gap between: the second pane fits, its handle
    // past the edge.
    let r = app.layout.rects[&t2b];
    assert!((r.x + r.w - vw).abs() < 1.0, "{r:?}");
    // The tab moved along the tab strip keeps its focused column in
    // view under its new key.
    ctrl_w(&mut d, &mut app, "l");
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, t2b, vw));
    d.keys(&mut app, "[T");
    assert_eq!(app.layout.tab, 0);
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, t2b, vw), "{:?}", app.layout.rects[&t2b]);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

fn click_second_tab_close(d: &mut Drive, app: &mut Kawoosh) {
    let tab = d.rect("tab1").expect("the second tab");
    d.input(
        app,
        kui_native::InputEvent::CursorMoved(Vec2::new(tab.x + tab.w / 2.0, tab.y + tab.h / 2.0)),
    );
    d.frame(app);
    d.frame(app);
    let close = d
        .core
        .nodes()
        .iter()
        .filter(|n| n.label.as_deref() == Some("close"))
        .map(|n| n.rect)
        .find(|r| r.x >= tab.x && r.x < tab.x + tab.w)
        .expect("the hovered tab's close");
    d.click(app, close.x + close.w / 2.0, close.y + close.h / 2.0);
}

#[test]
fn closing_the_active_tab_by_mouse_drops_its_pending_character() {
    let mut app = Kawoosh::new("first", "alpha");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let b = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::new("second", "bravo"));
    let v = app.ed.add_view(b);
    app.layout.new_tab(Content::Editor(v));
    d.frame(&mut app);
    d.press(&mut app, "r");
    click_second_tab_close(&mut d, &mut app);
    assert_eq!(app.layout.tabs.len(), 1);
    d.press(&mut app, "j");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "alpha"
    );
}

/// A tab closed before a scrolled strip's, from its button, leaves the
/// strip where it is: the ribbon is the tab's, not its place's, so it
/// does not start over from the left edge and glide back to the focus.
#[test]
fn a_tab_closed_before_a_strip_leaves_its_ribbon_where_it_is() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "tabnew");
    ex(&mut d, &mut app, "tabnew");
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.tab, 2);
    let before = drawn_columns(&d);
    assert!(before[0].0 < 0.0, "scrolled to the focus: {before:?}");
    click_second_tab_close(&mut d, &mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    assert_eq!(app.layout.tab, 1, "the strip's tab, one place left");
    for _ in 0..12 {
        let now = drawn_columns(&d);
        assert_eq!(now.len(), before.len());
        for (a, b) in now.iter().zip(&before) {
            assert!(
                (a.0 - b.0).abs() < 1.0,
                "the ribbon moved: {before:?} -> {now:?}"
            );
        }
        d.advance(0.02);
        d.frame(&mut app);
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `zs` `ze` `zz` reach past the ribbon's ends: a lone column goes in
/// the middle or against the right edge, a half column centres with a
/// third beside it, and `layout.scroll.center = always` centres a lone
/// column too. Unasked, the ribbon starts at the viewport's left edge.
#[test]
fn an_alignment_has_room_past_the_ribbons_ends() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    app.layout.tab_mut().strip_mut().unwrap().columns[0].width = Width::Half;
    settle(&mut d, &mut app);
    let r = app.layout.rects[&1];
    assert!(r.x.abs() < 2.0, "flush left, unasked: {r:?}");
    d.press(&mut app, "zz");
    settle(&mut d, &mut app);
    // A last column's width holds its handle (`GAP` px, the divider's).
    const GAP: f32 = 4.0;
    let r = app.layout.rects[&1];
    assert!(
        (r.x - (vw - r.w - GAP) / 2.0).abs() < 2.0,
        "a lone column centred: {r:?}"
    );
    d.press(&mut app, "ze");
    settle(&mut d, &mut app);
    let r = app.layout.rects[&1];
    assert!(
        (r.x + r.w + GAP - vw).abs() < 2.0,
        "against the right edge: {r:?}"
    );
    d.press(&mut app, "zs");
    settle(&mut d, &mut app);
    let r = app.layout.rects[&1];
    assert!(r.x.abs() < 2.0, "and back to the left: {r:?}");
    // A third after it: the room was the lone column's, and goes.
    ex(&mut d, &mut app, "set layout.column_width=third");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    let (a, b) = (app.layout.rects[&1], app.layout.rects[&2]);
    assert!(a.x.abs() < 2.0, "the room went with the lone column: {a:?}");
    assert!((b.w + GAP - vw / 3.0).abs() < 4.0, "{b:?}");
    // The half centred, the third on its right.
    ctrl_w(&mut d, &mut app, "h");
    d.press(&mut app, "zz");
    settle(&mut d, &mut app);
    let (a, b) = (app.layout.rects[&1], app.layout.rects[&2]);
    assert!(
        (a.x - (vw - a.w) / 2.0).abs() < 2.0,
        "the half centred: {a:?}"
    );
    assert!(b.x > a.x + a.w, "the third on its right: {b:?}");
    // The walk keeps the room: the third comes into view beside it.
    ctrl_w(&mut d, &mut app, "l");
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 2, vw), "{:?}", app.layout.rects[&2]);
    // Centred always, a lone column too.
    ex(&mut d, &mut app, "set layout.scroll.center=always");
    ctrl_w(&mut d, &mut app, "q");
    settle(&mut d, &mut app);
    let r = app.layout.rects[&1];
    assert!((r.x - (vw - r.w - GAP) / 2.0).abs() < 2.0, "always: {r:?}");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn the_keyboard_jumps_to_a_column_moves_panes_and_aligns_the_view() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    for _ in 0..3 {
        ctrl_w(&mut d, &mut app, "v");
        settle(&mut d, &mut app);
    }
    assert_eq!(app.layout.visible_panes(), [1, 2, 3, 4]);
    // `<C-N>`: the Nth column, the last when there are fewer.
    d.press(&mut app, "<D-1>");
    assert_eq!(app.layout.focused(), 1);
    assert_eq!(app.ed.message, "column 1 of 4");
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 1, vw));
    d.press(&mut app, "<D-3>");
    assert_eq!(app.layout.focused(), 3);
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 3, vw));
    d.press(&mut app, "<D-9>");
    assert_eq!(app.layout.focused(), 4, "clamped to the last column");
    settle(&mut d, &mut app);
    // `zs` `ze` `zz`: the focused column against an edge, or centred.
    // A column in the middle of the ribbon; the ends have a test of
    // their own (`an_alignment_has_room_past_the_ribbons_ends`).
    d.press(&mut app, "<D-2>");
    settle(&mut d, &mut app);
    d.press(&mut app, "zs");
    settle(&mut d, &mut app);
    let r = app.layout.rects[&2];
    assert!(r.x.abs() < 2.0, "against the left edge: {r:?}");
    d.press(&mut app, "ze");
    settle(&mut d, &mut app);
    let r = app.layout.rects[&2];
    assert!(
        (r.x + r.w - vw).abs() < 2.0,
        "against the right edge: {r:?}"
    );
    d.press(&mut app, "zz");
    settle(&mut d, &mut app);
    let r = app.layout.rects[&2];
    assert!((r.x - (vw - r.w) / 2.0).abs() < 2.0, "in the middle: {r:?}");
    // `<C-w>HJKL` carry the pane: H and L the column along the ribbon,
    // J and K the pane inside its column's stack.
    d.press(&mut app, "<D-4>");
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "H");
    assert_eq!(app.layout.visible_panes(), [1, 2, 4, 3]);
    assert_eq!(app.ed.message, "column 3 of 4");
    settle(&mut d, &mut app);
    d.press(&mut app, "2");
    ctrl_w(&mut d, &mut app, "H");
    assert_eq!(app.layout.visible_panes(), [4, 1, 2, 3]);
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "s");
    assert_eq!(columns(&app)[0].0, [4, 5]);
    assert_eq!(app.layout.focused(), 5);
    ctrl_w(&mut d, &mut app, "K");
    assert_eq!(columns(&app)[0].0, [5, 4], "up the stack");
    assert_eq!(app.layout.focused(), 5, "the pane keeps the keyboard");
    ctrl_w(&mut d, &mut app, "K");
    assert_eq!(app.ed.message, "nothing above to trade with");
    ctrl_w(&mut d, &mut app, "J");
    assert_eq!(columns(&app)[0].0, [4, 5], "and back down");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_scroll_the_pointer_makes_is_followed_one_to_one() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    for _ in 0..3 {
        ctrl_w(&mut d, &mut app, "v");
        settle(&mut d, &mut app);
    }
    // A wheel over the ribbon moves it by the whole delta in the very
    // next frame: nothing tweens behind the pointer.
    // A wheel over a pane's title bar — the rows are the editor's own
    // horizontal scroll — moves the ribbon by the whole delta in the
    // very next frame: nothing tweens behind the pointer.
    let r = app.layout.rects[&3];
    let before = r.x;
    d.wheel(&mut app, r.x + 40.0, r.y + 8.0, 120.0, 0.0);
    d.frame(&mut app);
    let after = app.layout.rects[&3].x;
    assert!(
        (after - before - 120.0).abs() < 2.0,
        "the whole delta at once: {before} -> {after}"
    );
    // And it stays there: no reveal drags the focus back.
    settle(&mut d, &mut app);
    assert!(
        (app.layout.rects[&3].x - after).abs() < 2.0,
        "the swipe is not fought"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_column_far_off_the_ribbon_draws_no_rows_until_it_is_near() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    for _ in 0..7 {
        ctrl_w(&mut d, &mut app, "v");
        settle(&mut d, &mut app);
    }
    assert_eq!(columns(&app).len(), 8);
    let drawn = |d: &Drive| {
        d.line_rows()
            .iter()
            .filter(|r| r.as_str() == "alpha")
            .count()
    };
    // Eight columns, a handful on the ribbon's visible stretch: only
    // those shape their rows.
    let near = drawn(&d);
    assert!(
        (1..=6).contains(&near),
        "only the columns near the viewport draw rows: {near} of 8"
    );
    // Every pane still reports its rect, so the moves and the mouse
    // work off the ribbon as well as on it.
    assert_eq!(app.layout.rects.len(), 8, "every column is laid out");
    // The far end and back: the column the keyboard lands on has its
    // rows, and the ones left behind give theirs up.
    d.press(&mut app, "<D-1>");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.focused(), 1);
    let rows = d.line_rows();
    assert!(
        rows.iter().filter(|r| r.as_str() == "alpha").count() <= near + 1,
        "the far columns gave their rows up"
    );
    // The first column's own rows are among them: its rect is in view
    // and its text is drawn.
    assert!(in_view(&d, &app, 1, vw));
    assert!(rows.iter().any(|r| r.as_str() == "alpha"));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_key_reaches_a_column_the_animation_has_not_finished_moving() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    // A column beside, and a key in the same breath: no time has
    // passed, so the new column is still drawn a third of its width to
    // the right of where it will sit — partly outside the ribbon's
    // clip, nowhere a pointer could reach all of it.
    ctrl_w(&mut d, &mut app, "v");
    let cols = drawn_columns(&d);
    let (x, w) = *cols.last().unwrap();
    assert!(x + w > vw + 40.0, "still sliding in: {cols:?}");
    let view = app.focused_view().expect("the new column's pane");
    d.keys(&mut app, "j");
    let head = app.ed.views[view].sels.primary().head;
    assert_eq!(
        kawoosh_editor::motions::line_col(app.ed.buffer_of(view), head).0,
        1,
        "the key reached the pane mid-slide (kui's F79)"
    );
    // It lands where the reveal put it.
    settle(&mut d, &mut app);
    let cols = drawn_columns(&d);
    let (x, w) = *cols.last().unwrap();
    assert!(x >= -1.0 && x + w <= vw + 1.0, "slid into view: {cols:?}");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// The ribbon glides to the column a key reveals (kui's F80: a
/// `transition` on the scroll container), and a width step eases with
/// it over the same `layout.ribbon_ms`.
#[test]
fn the_ribbon_glides_to_a_key_and_a_width_eases_with_it() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    for _ in 0..2 {
        ctrl_w(&mut d, &mut app, "v");
        settle(&mut d, &mut app);
    }
    d.press(&mut app, "<D-1>");
    settle(&mut d, &mut app);
    // The keyboard to the far column: the ribbon has not moved on the
    // frame the key landed, is part of the way a moment later, and
    // arrives.
    let before = drawn_columns(&d);
    d.press(&mut app, "<D-3>");
    assert_eq!(drawn_columns(&d), before, "the leg starts where it was");
    d.advance(0.04);
    d.frame(&mut app);
    let midway = drawn_columns(&d)[2].0;
    assert!(
        midway < before[2].0 - 20.0 && midway > 450.0,
        "part of the way: {midway} from {}",
        before[2].0
    );
    settle(&mut d, &mut app);
    let (x, w) = drawn_columns(&d)[2];
    assert!(x + w <= vw + 1.0 && x + w > vw - 40.0, "landed: {x} + {w}");
    // A width step eases on the same clock: the columns after it have
    // not moved on the frame the key landed, are part of the way a
    // moment later, and arrive a third of the viewport over.
    d.press(&mut app, "<D-1>");
    settle(&mut d, &mut app);
    let before = drawn_columns(&d)[1].0;
    d.press(&mut app, "<A-S-h>");
    assert_eq!(columns(&app)[0].1, Width::TwoThirds);
    assert_eq!(
        drawn_columns(&d)[1].0,
        before,
        "the leg starts where it was"
    );
    d.advance(0.04);
    d.frame(&mut app);
    let midway = drawn_columns(&d)[1].0;
    assert!(
        midway < before - 20.0 && midway > before - vw / 3.0 + 20.0,
        "part of the way: {midway} from {before}"
    );
    settle(&mut d, &mut app);
    let after = drawn_columns(&d)[1].0;
    assert!(
        (after - (before - vw / 3.0)).abs() < 2.0,
        "a third of the viewport narrower: {before} -> {after}"
    );

    // The setting drives the same clock: at 160 ms, 40 ms is still
    // early in the reveal rather than the default duration's midpoint.
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "layout.ribbon_ms",
        kawoosh_editor::Setting::Int(160),
    );
    let before = drawn_columns(&d)[2].0;
    d.press(&mut app, "<D-3>");
    d.advance(0.04);
    d.frame(&mut app);
    let early = drawn_columns(&d)[2].0;
    assert!(
        early < before - 20.0 && early > 450.0,
        "configured duration: {early} from {before}"
    );
    settle(&mut d, &mut app);
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A column resized against the viewport's edge stays against it on
/// every frame of the step, narrower or wider: its width and the
/// ribbon's offset ease on one clock. The width had snapped while the
/// ribbon glided from a reveal measured on the frame before, so the
/// column jumped away from the edge, past where it was going, and
/// drifted back.
#[test]
fn a_column_resized_at_the_edge_keeps_to_it_while_it_eases() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    assert_eq!(columns(&app)[1].1, Width::Half);
    let right = |d: &Drive| {
        let (x, w) = drawn_columns(d)[1];
        x + w
    };
    let edge = right(&d);
    assert!(edge <= vw + 1.0 && edge > vw - 20.0, "at the edge: {edge}");
    for (key, width) in [("<A-S-h>", Width::Third), ("<A-S-l>", Width::Half)] {
        let from = drawn_columns(&d)[1];
        d.press(&mut app, key);
        assert_eq!(columns(&app)[1].1, width);
        let mut lefts = vec![from.0];
        for _ in 0..12 {
            d.advance(0.016);
            d.frame(&mut app);
            assert!(
                (right(&d) - edge).abs() < 1.5,
                "{key}: the right edge moved to {} from {edge}",
                right(&d)
            );
            lefts.push(drawn_columns(&d)[1].0);
        }
        settle(&mut d, &mut app);
        let to = drawn_columns(&d)[1];
        assert!((to.1 - vw * width.fraction()).abs() < 1.5, "{key}: {to:?}");
        assert!(
            (right(&d) - edge).abs() < 1.5,
            "{key}: landed at {}",
            right(&d)
        );
        // The left edge travels one way, never past where it lands.
        lefts.push(to.0);
        let down = to.0 < from.0;
        assert!(
            lefts.windows(2).all(|w| if down {
                w[1] <= w[0] + 0.5
            } else {
                w[1] >= w[0] - 0.5
            }),
            "{key}: {lefts:?}"
        );
        assert!(
            lefts
                .iter()
                .any(|x| (x - from.0).abs() > 1.0 && (x - to.0).abs() > 1.0),
            "{key}: eased, not snapped: {lefts:?}"
        );
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A width step taken while another is still easing carries on from
/// where the column is drawn, against the edge all the way: kui clamps
/// an eased offset, and its leg's start, to each frame's content, so a
/// ribbon whose length moves under a leg holds room past its end until
/// the leg is over.
#[test]
fn a_width_step_mid_ease_keeps_to_the_edge() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    let right = |d: &Drive| {
        let (x, w) = drawn_columns(d)[1];
        x + w
    };
    let edge = right(&d);
    assert!(edge <= vw + 1.0 && edge > vw - 20.0, "at the edge: {edge}");
    let mut lefts = vec![drawn_columns(&d)[1].0];
    for key in ["<A-S-l>", "<A-S-h>", "<A-S-h>"] {
        d.press(&mut app, key);
        for _ in 0..4 {
            d.advance(0.016);
            d.frame(&mut app);
            assert!(
                (right(&d) - edge).abs() < 1.5,
                "{key}: the right edge moved to {} from {edge}",
                right(&d)
            );
            lefts.push(drawn_columns(&d)[1].0);
        }
    }
    assert_eq!(columns(&app)[1].1, Width::Third);
    settle(&mut d, &mut app);
    assert!((right(&d) - edge).abs() < 1.5, "landed at {}", right(&d));
    lefts.push(drawn_columns(&d)[1].0);
    let steps: Vec<f32> = lefts.windows(2).map(|p| (p[1] - p[0]).abs()).collect();
    assert!(
        steps.iter().all(|s| *s < vw / 8.0),
        "no frame moves the column far: {lefts:?}"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A full column in the middle of a ribbon stays where it is while
/// the keyboard moves between its panes: kui's reveal keeps a margin at
/// both of a node's edges, which a column as wide as the viewport has
/// at neither, so each move took the ribbon a few pixels to the side.
#[test]
fn a_full_column_keeps_its_place_as_the_keyboard_moves_inside_it() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    for _ in 0..2 {
        ctrl_w(&mut d, &mut app, "v");
        settle(&mut d, &mut app);
    }
    d.press(&mut app, "<D-2>");
    for _ in 0..4 {
        if columns(&app)[1].1 == Width::Full {
            break;
        }
        d.press(&mut app, "<A-S-l>");
    }
    assert_eq!(columns(&app)[1].1, Width::Full);
    ctrl_w(&mut d, &mut app, "s");
    settle(&mut d, &mut app);
    assert_eq!(columns(&app)[1].0.len(), 2, "two panes in the column");
    for to in ["k", "j", "k", "j"] {
        ctrl_w(&mut d, &mut app, to);
        settle(&mut d, &mut app);
        let (x, w) = drawn_columns(&d)[1];
        assert_eq!((x, w), (0.0, vw), "the column is the viewport after {to}");
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_pane_leaves_its_stack_for_a_column_of_its_own() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    // A column of three, the keyboard on the middle one.
    ctrl_w(&mut d, &mut app, "s");
    ctrl_w(&mut d, &mut app, "s");
    settle(&mut d, &mut app);
    assert_eq!(columns(&app)[0].0, [1, 2, 3]);
    ctrl_w(&mut d, &mut app, "k");
    assert_eq!(app.layout.focused(), 2);
    // `<C-w>e` takes it out into a column of its own, after the one it
    // left, and the keyboard goes with it.
    ctrl_w(&mut d, &mut app, "e");
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![1, 3], vec![2]]
    );
    assert_eq!(app.layout.focused(), 2);
    assert_eq!(app.ed.message, "column 2 of 2");
    assert_eq!(columns(&app)[1].1, Width::Half);
    settle(&mut d, &mut app);
    assert!(in_view(&d, &app, 2, vw));
    // A pane that is a whole column has nothing to leave.
    ctrl_w(&mut d, &mut app, "e");
    assert_eq!(app.ed.message, "the pane is a column of its own already");
    assert_eq!(columns(&app).len(), 2);
    // The same by mouse, the other way: a title bar dragged onto a
    // pane's edge pulls it out of its stack (this is what `<C-w>e`
    // spells).
    d.press(&mut app, "<D-1>");
    settle(&mut d, &mut app);
    let r1 = app.layout.rects[&1];
    let r3 = app.layout.rects[&3];
    d.drag(
        &mut app,
        Vec2::new(r3.x + r3.w / 2.0, r3.y + 8.0),
        Vec2::new(r1.x + r1.w - 6.0, r1.y + r1.h / 2.0),
    );
    settle(&mut d, &mut app);
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![1], vec![3], vec![2]]
    );
    // In a tree it says what would make it a strip.
    ex(&mut d, &mut app, "layout tree");
    ctrl_w(&mut d, &mut app, "e");
    assert!(
        app.ed.message.contains(":layout scroll"),
        "{}",
        app.ed.message
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn the_digits_reach_a_column_from_a_terminal_pane() {
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    ctrl_w(&mut d, &mut app, "v");
    // Under the column's pane (pane-placement.md: a bare `:term` is a
    // column of its own), so the column has a stack to walk.
    ex(&mut d, &mut app, "set terminal.place=under");
    ex(&mut d, &mut app, "term");
    settle(&mut d, &mut app);
    let term = app.layout.focused();
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Terminal(_))
    ));
    // A plain `<C-1>` is the shell's, and is bound to nothing here.
    d.press(&mut app, "<C-1>");
    assert_eq!(app.layout.focused(), term, "the pty keeps <C-1>");
    // ⌘ and ctrl-shift are spellings no pty can use, so they reach a
    // column from a terminal pane (`Kawoosh::pane_chord`).
    d.press(&mut app, "<D-1>");
    assert_eq!(app.layout.focused(), 1, "⌘1 is the first column");
    assert_eq!(app.ed.message, "column 1 of 2");
    settle(&mut d, &mut app);
    // Back to the terminal's column, and down to the terminal itself.
    d.press(&mut app, "<D-2>");
    assert_eq!(app.layout.tab().column_of(app.layout.focused()), Some(1));
    ctrl_w(&mut d, &mut app, "j");
    assert_eq!(app.layout.focused(), term);
    settle(&mut d, &mut app);
    // The same with ctrl-shift, which is the spelling without a ⌘.
    d.press(&mut app, "<C-S-1>");
    assert_eq!(app.layout.focused(), 1, "ctrl-shift with the digit");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn a_column_is_consumed_into_the_stack_beside_it() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    // Three columns, the keyboard back on the first.
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    d.press(&mut app, "<D-1>");
    settle(&mut d, &mut app);
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![1], vec![2], vec![3]]
    );
    // `<C-w>i` takes the next column's pane under the focused one; the
    // column it emptied goes, and the keyboard stays put.
    ctrl_w(&mut d, &mut app, "i");
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![1, 2], vec![3]]
    );
    assert_eq!(app.layout.focused(), 1);
    assert_eq!(app.ed.message, "column 1 of 2, 2 panes");
    settle(&mut d, &mut app);
    // Again: the stack grows in the order the columns showed.
    ctrl_w(&mut d, &mut app, "i");
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![1, 3, 2]]
    );
    assert_eq!(app.ed.message, "column 1 of 1, 3 panes");
    // Nothing after it to take.
    ctrl_w(&mut d, &mut app, "i");
    assert_eq!(app.ed.message, "no column after this one to take from");
    // And `<C-w>e` is the way back out.
    ctrl_w(&mut d, &mut app, "e");
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![3, 2], vec![1]]
    );
    // A column with a stack gives up its top pane only.
    d.press(&mut app, "<D-1>");
    settle(&mut d, &mut app);
    assert_eq!(app.layout.focused(), 3);
    ctrl_w(&mut d, &mut app, "e");
    assert_eq!(
        columns(&app)
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [vec![2], vec![3], vec![1]]
    );
    // In a tree it says what would make it a strip.
    ex(&mut d, &mut app, "layout tree");
    ctrl_w(&mut d, &mut app, "i");
    assert!(
        app.ed.message.contains(":layout scroll"),
        "{}",
        app.ed.message
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A closed column fades where it stood; a tab switched away takes its
/// columns with it at once (kui DX19: an `exit` plays only under a
/// parent still declared, and the strip is the tab's).
#[test]
fn a_closed_column_fades_and_a_tab_switch_does_not() {
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    assert_eq!(d.core.depart.node_count(), 0);
    ctrl_w(&mut d, &mut app, "c");
    assert!(d.core.depart.node_count() > 0, "the closed column fades");
    settle(&mut d, &mut app);
    assert_eq!(d.core.depart.node_count(), 0, "and is gone");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "tab new");
    assert_eq!(
        d.core.depart.node_count(),
        0,
        "the tab left keeps its columns out of sight"
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A sideways swipe that starts over a terminal moves the strip (roadmap
/// step 62, the todo's "scroll hard stopped by terminal"): the grid
/// takes the wheel on its history's axis only (kui F107's
/// `scroll_axes`), and a gesture keeps the target it began on, so one
/// that began on the strip goes on over the terminal too.
#[test]
fn a_sideways_swipe_over_a_terminal_moves_the_strip() {
    use kui_native::InputEvent;
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    // The focused column (the fourth, on screen) becomes a terminal.
    let t = app
        .terms
        .add(kawoosh_term::Terminal::headless(kawoosh_term::TermSize {
            rows: 24,
            cols: 80,
        }));
    let pane = app.layout.focused();
    app.layout.panes.insert(pane, Content::Terminal(t));
    settle(&mut d, &mut app);
    let before = app.layout.rects[&pane];
    let over = Vec2::new(before.x + before.w / 2.0, before.y + before.h / 2.0);
    d.input(&mut app, InputEvent::CursorMoved(over));
    // Toward the strip's start: the columns move right.
    for (i, dx) in [30.0, 60.0, 60.0].into_iter().enumerate() {
        d.input(
            &mut app,
            InputEvent::ScrollGesture {
                delta: Vec2::new(dx, 0.0),
                begins: i == 0,
            },
        );
        d.frame(&mut app);
    }
    settle(&mut d, &mut app);
    let after = app.layout.rects[&pane];
    assert!(
        after.x > before.x + 50.0,
        "the strip moved: {before:?} → {after:?}"
    );
    // Up and down over it is still the terminal's: no column moves.
    let at = app.layout.rects[&pane];
    d.input(
        &mut app,
        InputEvent::ScrollGesture {
            delta: Vec2::new(0.0, 60.0),
            begins: true,
        },
    );
    settle(&mut d, &mut app);
    assert_eq!(app.layout.rects[&pane].x, at.x);
}

/// The strip's rect as drawn last frame: the ribbon the columns are in.
fn strip_rect(d: &Drive) -> kui_native::Rect {
    let nodes = d.core.nodes();
    let col = nodes
        .iter()
        .find(|n| n.label.as_deref().is_some_and(|l| l.starts_with("col")))
        .expect("a column");
    nodes
        .iter()
        .find(|n| Some(n.key) == col.parent)
        .map(|n| n.rect)
        .expect("the strip")
}

/// The strip's scrollbar has a band of its own under the columns while
/// the ribbon has anything to scroll: the panes end above it, a
/// sideways swipe there is the ribbon's even under an editor's column,
/// and its thumb drags the ribbon. One column, nothing to scroll: no
/// band, the pane down to the strip's foot.
#[test]
fn the_strips_scrollbar_has_a_band_of_its_own_under_the_columns() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    settle(&mut d, &mut app);
    let strip = strip_rect(&d);
    let lone = app.layout.rects[&1];
    assert!(
        (lone.y + lone.h - (strip.y + strip.h)).abs() < 2.0,
        "one column, no band: {lone:?} in {strip:?}"
    );
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    ctrl_w(&mut d, &mut app, "v");
    settle(&mut d, &mut app);
    let strip = strip_rect(&d);
    let pane = app.layout.focused();
    let before = app.layout.rects[&pane];
    let foot = strip.y + strip.h;
    assert!(
        before.y + before.h <= foot - 9.0,
        "the panes end above the band: {before:?} in {strip:?}"
    );
    // A swipe in the band, under the focused editor's column: the
    // ribbon's, where over the editor's rows it is the editor's own.
    let band = Vec2::new(before.x + before.w / 2.0, foot - 4.0);
    for (i, dx) in [30.0, 60.0, 60.0].into_iter().enumerate() {
        d.scroll_gesture(&mut app, band.x, band.y, Vec2::new(dx, 0.0), i == 0);
        d.frame(&mut app);
    }
    settle(&mut d, &mut app);
    let swiped = app.layout.rects[&pane];
    assert!(
        swiped.x > before.x + 50.0,
        "the swipe moved the ribbon: {before:?} → {swiped:?}"
    );
    // The thumb: a third of the track long, a swipe short of the
    // ribbon's end, so 100 px in from the right is on it. Dragged left.
    let thumb_y = foot - 5.0;
    let from = Vec2::new(strip.x + strip.w - 100.0, thumb_y);
    d.drag(&mut app, from, Vec2::new(from.x - 200.0, thumb_y));
    settle(&mut d, &mut app);
    assert!(
        app.layout.rects[&pane].x > swiped.x + 50.0,
        "the thumb moved the ribbon: {swiped:?} → {:?}",
        app.layout.rects[&pane]
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A sideways swipe over a code pane whose lines fit it moves the
/// strip: the text column scrolls sideways only while it has room that
/// way (kui F118), and the pane around it takes up and down alone.
#[test]
fn a_sideways_swipe_over_text_that_fits_moves_the_strip() {
    let vw = 900.0;
    let mut app = fractional_app("t", "alpha\nbeta\ngamma");
    let mut d = Drive::new(vw, 500.0);
    d.frame(&mut app);
    ex(&mut d, &mut app, "layout scroll");
    let code = app.layout.focused();
    ctrl_w(&mut d, &mut app, "v");
    d.press(&mut app, "<Esc>");
    ctrl_w(&mut d, &mut app, "h");
    assert_eq!(app.layout.focused(), code);
    settle(&mut d, &mut app);
    let before = app.layout.rects[&code];
    let over = (before.x + 200.0, before.y + 60.0);
    for (i, dx) in [-30.0, -60.0].into_iter().enumerate() {
        d.scroll_gesture(&mut app, over.0, over.1, Vec2::new(dx, 0.0), i == 0);
        d.frame(&mut app);
    }
    settle(&mut d, &mut app);
    let after = app.layout.rects[&code];
    assert!(
        after.x < before.x - 50.0,
        "the strip moved: {before:?} → {after:?}"
    );
}

#[test]
fn unfinished_input_stays_out_of_a_tab_selected_by_mouse() {
    let mut app = Kawoosh::new("first", "alpha");
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    let b = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::new("second", "bravo"));
    let v = app.ed.add_view(b);
    app.layout.new_tab(Content::Editor(v));
    d.frame(&mut app);
    d.press(&mut app, "r");
    let tab = d.rect("tab0").unwrap();
    d.click(&mut app, tab.x + 5., tab.y + tab.h / 2.);
    assert_eq!(app.layout.tab, 0);
    d.press(&mut app, "j");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "alpha"
    );
}

#[test]
fn resizing_a_column_preserves_pattern_input_and_restore() {
    let mut app = fractional_app("t", "a 1 b 2");
    let mut d = Drive::new(900., 500.);
    d.frame(&mut app);
    for key in ["v", "h", "<", "<"] {
        ctrl_w(&mut d, &mut app, key);
    }
    settle(&mut d, &mut app);
    let resize = |d: &mut Drive, app: &mut Kawoosh, x: f32| {
        let r = app.layout.rects[&1];
        let from = Vec2::new(r.x + r.w + 2., r.y + r.h * 0.5);
        d.drag(app, from, Vec2::new(x, from.y));
        settle(d, app);
        assert!((app.layout.rects[&1].w - r.w).abs() > 20.);
    };
    d.press(&mut app, "V<leader>vbp[0-9]");
    resize(&mut d, &mut app, 320.);
    assert_eq!(app.ed.prompt_text().as_deref(), Some("[0-9]"));
    d.press(&mut app, "<CR><CR>");
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].sels.len(), 2);
    resize(&mut d, &mut app, 460.);
    d.press(&mut app, "<leader>vb");
    assert!(app.ed.views[v].visual_linewise);
    assert_eq!(app.ed.views[v].sels.len(), 1);
}
