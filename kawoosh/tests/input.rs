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
