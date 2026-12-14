//! A successful save owns both the file identity and its recovery row.
use kawoosh::{Kawoosh, harness::Harness};
use std::path::Path;

fn launch(dir: &Path, file: Option<&Path>) -> (Harness, Kawoosh) {
    let mut h = Harness::new(900.0, 500.0);
    let mut app = file.map_or_else(|| Kawoosh::new("*scratch*", ""), Kawoosh::from_file);
    app.set_cwd(dir);
    app.open_store(Some(&dir.join("state.db")));
    h.frame(&mut app);
    (h, app)
}
fn text(app: &Kawoosh) -> String {
    app.ed.buffer_of(app.focused_view().unwrap()).text()
}
fn ex(h: &mut Harness, app: &mut Kawoosh, line: &str) {
    h.keys(app, ":");
    h.keys(app, line);
    h.key(app, "enter", Default::default());
}
#[test]
fn latest_save_survives_immediate_close() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "ABC").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&file));
    h.press(&mut app, "x");
    app.sync_histories(true); // First pause with BC in the buffer.
    assert_eq!(text(&app), "BC");
    assert!(!app.store.as_ref().unwrap().history_rows()[0].clean);
    h.press(&mut app, "x:w<CR>:bd<CR>");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "C");
    assert!(app.ed.buffer_at(&file).is_none());
    app.open(&file);
    h.frame(&mut app);
    assert_eq!(text(&app), "C", "reopened buffer differs from saved file");
}
#[test]
fn saved_scratch_does_not_return_as_an_unsaved_copy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("named.txt");
    let (mut h, mut app) = launch(dir.path(), None);
    h.press(&mut app, "idraft<Esc>");
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys(), ["scratch:1"]);
    h.press(&mut app, "A!<Esc>");
    ex(&mut h, &mut app, &format!("w {}", file.display()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "draft!");
    h.press(&mut app, ":qa<CR>");
    h.frame(&mut app);
    assert!(app.quit);
    drop(app);
    let (mut h, mut app) = launch(dir.path(), None);
    assert!(app.restore_session());
    h.frame(&mut app);
    assert_eq!(text(&app), "draft!");
    let unsaved: Vec<_> = app
        .ed
        .buffers
        .values()
        .filter(|b| b.modified)
        .map(|b| b.text())
        .collect();
    assert!(unsaved.is_empty(), "unexpected restored drafts {unsaved:?}");
}
#[test]
fn failed_save_as_preserves_original_path() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("source.txt");
    std::fs::write(&file, "ABC").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&file));
    h.press(&mut app, "x");
    let bad = file.join("new.txt");
    ex(&mut h, &mut app, &format!("w {}", bad.display()));
    assert!(
        app.ed.message.contains("write failed"),
        "{}",
        app.ed.message
    );
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .path
            .as_deref(),
        Some(file.as_path())
    );
}
#[test]
fn growing_past_cap_and_saving_retires_old_draft() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "ABC").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&file));
    let limit = app.histories.max_text;
    h.press(&mut app, "x");
    app.sync_histories(true);
    assert_eq!(text(&app), "BC");
    let id = app.ed.views[app.focused_view().unwrap()].buffer;
    let extension = ("a".repeat(255) + "\n").repeat(limit / 256);
    assert!(app.ed.apply_edits(id, &[(2..2, extension)]));
    h.press(&mut app, ":w<CR>");
    assert_eq!(std::fs::metadata(&file).unwrap().len() as usize, limit + 2);
    app.sync_histories(true);
    h.press(&mut app, ":qa<CR>");
    h.frame(&mut app);
    assert!(app.quit);
    drop(app);
    let (_, app) = launch(dir.path(), Some(&file));
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).len(),
        limit + 2
    );
}

#[test]
fn rejected_write_preserves_in_flight_open() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("opening.txt");
    std::fs::write(&file, "original").unwrap();
    let (mut h, mut app) = launch(dir.path(), None);
    let id = app.open_on_io_thread(&file, 8);
    let view = app.focused_view().unwrap();
    app.ed.views[view].buffer = id;
    // Between request and first frame, as in tests/session.rs.
    app.ed.execute(
        view,
        &format!("w {}", dir.path().join("other.txt").display()),
    );
    assert_eq!(app.ed.message, "still opening");
    assert_eq!(app.ed.buffers[id].path.as_deref(), Some(file.as_path()));
    app.wait_for_open();
    h.frame(&mut app);
    let b = &app.ed.buffers[id];
    assert_eq!(
        b.text(),
        "original",
        "path={:?}, loading={:?}",
        b.path,
        b.loading()
    );
}

#[test]
fn asynchronous_open_restores_and_retires_the_same_draft_as_synchronous_open() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "ABC").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&file));
    h.press(&mut app, "x");
    app.sync_histories(true);
    drop(app);

    let (mut h, mut app) = launch(dir.path(), None);
    let id = app.open_on_io_thread(&file, 3);
    let view = app.focused_view().unwrap();
    app.ed.views[view].buffer = id;
    app.wait_for_open();
    h.frame(&mut app);
    assert_eq!(text(&app), "BC");
    assert!(app.ed.buffers[id].modified);
    h.press(&mut app, "x:w<CR>:bd<CR>");
    drop(app);
    let (_, app) = launch(dir.path(), Some(&file));
    assert_eq!(text(&app), "C");
    assert!(!app.ed.buffer_of(app.focused_view().unwrap()).modified);
}

#[test]
fn retrying_a_failed_initial_open_claims_its_draft_once() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("retry.txt");
    std::fs::write(&file, "ABC").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&file));
    h.press(&mut app, "x");
    app.sync_histories(true);
    drop(app);
    std::fs::remove_file(&file).unwrap();
    let (mut h, mut app) = launch(dir.path(), None);
    let id = app.open_on_io_thread(&file, 3);
    let view = app.focused_view().unwrap();
    app.ed.views[view].buffer = id;
    app.wait_for_open();
    assert!(app.ed.buffers[id].open_failed());
    std::fs::write(&file, "ABC").unwrap();
    ex(&mut h, &mut app, "e!");
    assert_eq!(text(&app), "BC");
    assert!(app.ed.buffers[id].modified);
    // A subsequent reload is a deliberate discard.
    ex(&mut h, &mut app, "e!");
    assert_eq!(text(&app), "ABC");
}
