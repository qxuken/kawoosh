use kawoosh::{Kawoosh, harness::Harness};
use kui_native::InputEvent;

fn setup(text: &str) -> (Kawoosh, Harness) {
    let mut app = Kawoosh::new("t", text);
    let mut d = Harness::new(1200.0, 700.0);
    d.frame(&mut app);
    if d.core.awaiting_paste() {
        d.input(&mut app, InputEvent::Commit(String::new()));
        d.frame(&mut app);
    }
    (app, d)
}
#[test]
fn ime_after_replace() {
    let (mut app, mut d) = setup("hello");
    let view = app.focused_view().unwrap();
    d.press(&mut app, "r");
    assert!(app.ed.awaiting_typed_char() && !d.core.ime_off() && !d.core.awaiting_paste());
    d.input(&mut app, InputEvent::Commit("é".into()));
    d.frame(&mut app);
    let after = app.ed.buffer_of(view).text().to_string();
    let pending = app.ed.awaiting_typed_char();
    d.press(&mut app, "l");
    let next = app.ed.buffer_of(view).text().to_string();
    println!("After r + commit: {after:?}, waiting={pending}. After l: {next:?}");
    assert_eq!((&*after, pending, &*next), ("éello", false, "éello"));
}

#[test]
fn terminal_ime() {
    let (mut app, mut d) = setup("");
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"\x1b[?2004h");
    d.frame(&mut app);
    d.frame(&mut app);
    let sent = |app: &mut Kawoosh| {
        String::from_utf8(app.terms.map.get_mut(&t).unwrap().take_sent()).unwrap()
    };
    sent(&mut app);
    assert!(!d.core.ime_off() && !d.core.awaiting_paste());
    d.input(&mut app, InputEvent::Commit("界".into()));
    d.frame(&mut app);
    let typed = sent(&mut app);
    d.press(&mut app, "<D-v>");
    assert!(d.core.awaiting_paste());
    d.input(&mut app, InputEvent::Commit("界".into()));
    d.frame(&mut app);
    let pasted = sent(&mut app);
    println!("Input in bracketed mode: commit={typed:?}, paste={pasted:?}");
    assert_eq!(pasted, "\x1b[200~界\x1b[201~");
    assert_eq!(typed, "界");
}

#[test]
fn scroll_between_panes() {
    let (mut app, mut d) = setup(&"hello\n".repeat(180));
    let (a, va) = (app.layout.focused(), app.focused_view().unwrap());
    d.press(&mut app, "<C-w>s");
    d.land(&mut app);
    d.frame(&mut app);
    let (b, vb) = (app.layout.focused(), app.focused_view().unwrap());
    assert_ne!(va, vb);
    let mut tops = vec![];
    for pane in [a, b, b] {
        let rect = app.layout.rects[&pane];
        let dy = -0.6 * app.face_of(pane).face.line_height;
        d.wheel(&mut app, rect.x + rect.w / 2., rect.y + rect.h / 2., 0., dy);
        d.frame(&mut app);
        tops.push((app.ed.views[va].top, app.ed.views[vb].top));
    }
    println!("Top lines after 0.6 row on A then 0.6 twice on B: {tops:?}");
    assert_eq!(tops, [(0, 0), (0, 0), (0, 1)]);
}

#[test]
fn legacy_mouse() {
    let (mut app, mut d) = setup("");
    let t = app.add_headless_terminal();
    app.feed_terminal(t, b"\x1b[?1000h");
    d.frame(&mut app);
    d.land(&mut app);
    d.frame(&mut app);
    let r = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.kind == kui_native::NodeKind::Cells)
        .unwrap()
        .rect;
    let (cw, ch) = app.grid_cell_metrics();
    let sent = |app: &mut Kawoosh| app.terms.map.get_mut(&t).unwrap().take_sent();
    sent(&mut app);
    assert!(app.terms.map[&t].size().cols >= 96);
    for col in [94, 95] {
        d.input(
            &mut app,
            InputEvent::CursorMoved(kui_native::Vec2::new(
                r.x + (col as f32 + 0.5) * cw,
                r.y + 0.5 * ch,
            )),
        );
        d.input(&mut app, InputEvent::mouse_down(1));
        let output = sent(&mut app);
        println!("legacy mouse column {}: {output:02x?}", col + 1);
        d.input(&mut app, InputEvent::mouse_up());
        sent(&mut app);
        assert_eq!(output, vec![27, b'[', b'M', 32, col + 33, 33]);
    }
}

#[test]
fn empty_clipboard_leaves_yank_alone() {
    let (mut app, mut d) = setup("hello");
    let view = app.focused_view().unwrap();
    d.press(&mut app, "yy");
    assert_eq!(app.ed.memory.head().unwrap().text, "hello");
    app.menu_edit("paste");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.input(&mut app, InputEvent::Commit(String::new()));
    d.frame(&mut app);
    let register = app.ed.memory.head().unwrap().text.to_owned();
    d.press(&mut app, "p");
    let after = app.ed.buffer_of(view).text();
    println!("After empty clipboard reply: register={register:?}, after p={after:?}");
    assert_eq!((&*register, &*after), ("hello", "hello\nhello"));
}
