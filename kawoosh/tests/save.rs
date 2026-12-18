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
fn save_as_preserves_a_draft_from_a_previous_launch() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "Alpha").unwrap();
    std::fs::write(&b, "Beta").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&b));
    h.press(&mut app, "x");
    app.sync_histories(true);
    drop(app);

    // An explicit launch on A leaves B's recovery row unclaimed.
    let (mut h, mut app) = launch(dir.path(), Some(&a));
    h.press(&mut app, "x");
    app.sync_histories(true);
    for cmd in ["w b.txt", "w! b.txt", "wq b.txt"] {
        ex(&mut h, &mut app, cmd);
        app.wait_for_jobs();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "Beta", "{cmd}");
        assert!(app.ed.message.contains("draft"), "{}", app.ed.message);
        assert_eq!(
            app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
            Some(&a)
        );
        assert!(!app.quit);
    }
    drop(app);

    let (mut h, mut app) = launch(dir.path(), Some(&b));
    assert_eq!(text(&app), "eta");
    h.press(&mut app, "u");
    assert_eq!(text(&app), "Beta");
    app.open(&a);
    h.frame(&mut app);
    assert_eq!(text(&app), "lpha");
}

#[test]
fn save_as_respects_the_volume_case_rules_for_a_missing_draft() {
    for (draft_name, target_name) in [
        ("Notes.txt", "notes.txt"),
        ("σ.txt", "ς.txt"),
        ("FILEſ.txt", "FILES.txt"),
        ("CAFÉ.txt", "cafe\u{301}.txt"),
        ("café.txt", "cafe\u{301}.txt"),
        ("I.txt", "ı.txt"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.txt");
        let draft = dir.path().join(draft_name);
        std::fs::write(&source, "replacement").unwrap();
        // Establish how this volume compares the two spellings, then
        // remove the evidence before asking the guard about missing files.
        let target = dir.path().join(target_name);
        std::fs::write(&draft, "probe").unwrap();
        let aliases = target.exists();
        std::fs::remove_file(&draft).unwrap();
        let (mut h, mut app) = launch(dir.path(), Some(&draft));
        h.press(&mut app, "iUNSAVED<Esc>:qa<CR>");
        assert!(app.quit);
        drop(app);

        let (mut h, mut app) = launch(dir.path(), Some(&source));
        ex(&mut h, &mut app, &format!("w! {target_name}"));
        app.wait_for_jobs();
        if aliases {
            assert!(!target.exists(), "{draft_name} aliases {target_name}");
            assert!(app.ed.message.contains("draft"), "{}", app.ed.message);
            let (mut h, mut alias) = launch(dir.path(), Some(&target));
            h.press(&mut alias, "ireplacement<Esc>:w<CR>");
            alias.wait_for_jobs();
            assert!(!target.exists(), "ordinary write via {target_name}");
            assert!(alias.ed.message.contains("draft"), "{}", alias.ed.message);
        } else {
            assert_eq!(std::fs::read_to_string(target).unwrap(), "replacement");
        }
        drop(app);
        let (_, restored) = launch(dir.path(), Some(&draft));
        assert_eq!(text(&restored), "UNSAVED");
    }
}

#[cfg(unix)]
#[test]
fn a_clean_history_does_not_own_a_later_draft_from_another_instance() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("real")).unwrap();
    std::os::unix::fs::symlink("real", dir.path().join("alias")).unwrap();
    let file = dir.path().join("real/a.txt");
    std::fs::write(&file, "Alpha").unwrap();
    let (mut h, mut first) = launch(dir.path(), Some(&file));
    h.press(&mut first, "x:w<CR>");
    first.wait_for_jobs();
    let (mut other, mut second) = launch(dir.path(), Some(&file));
    other.press(&mut second, "x");
    second.sync_histories(true);
    drop(second);
    ex(&mut h, &mut first, "w! alias/a.txt");
    first.wait_for_jobs();
    assert!(first.ed.message.contains("draft"), "{}", first.ed.message);
    drop(first);
    let (_, restored) = launch(dir.path(), Some(&file));
    assert_eq!(text(&restored), "pha");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "lpha");
}

#[cfg(unix)]
#[test]
fn save_as_checks_unopened_drafts_through_directory_aliases_in_both_directions() {
    for (opened, destination) in [("real", "alias"), ("alias", "real")] {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join(opened).join("b.txt");
        std::fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.path().join("alias")).unwrap();
        std::fs::write(&a, "Alpha").unwrap();
        std::fs::write(&b, "Beta").unwrap();
        let (mut h, mut app) = launch(dir.path(), Some(&b));
        h.press(&mut app, "x");
        app.sync_histories(true);
        drop(app);

        let (mut h, mut app) = launch(dir.path(), Some(&a));
        h.press(&mut app, "x");
        for cmd in ["w", "w!", "wq"] {
            ex(&mut h, &mut app, &format!("{cmd} {destination}/b.txt"));
            app.wait_for_jobs();
            assert_eq!(
                std::fs::read_to_string(&b).unwrap(),
                "Beta",
                "{cmd} {destination}"
            );
            assert!(app.ed.message.contains("draft"), "{}", app.ed.message);
            assert!(app.ed.message.contains(&format!("{opened}/b.txt")));
            assert!(!app.quit);
        }
        // A genuinely different file with that basename is still writable.
        ex(&mut h, &mut app, "w b.txt");
        app.wait_for_jobs();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
            "lpha"
        );
        drop(app);
        let (_, app) = launch(dir.path(), Some(&b));
        assert_eq!(text(&app), "eta", "{opened}");
    }
}

#[test]
fn save_as_keeps_a_draft_that_arrives_while_the_worker_writes() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "Alpha").unwrap();
    std::fs::write(&b, "Beta").unwrap();
    let (mut other_h, mut other) = launch(dir.path(), Some(&b));
    other_h.press(&mut other, "x");

    // Make publication asynchronous. Persist B after dispatch but before
    // A's app can handle the worker reply and move its recovery row.
    std::fs::File::create(&b)
        .unwrap()
        .set_len(kawoosh_editor::disk::TIDY_MAX as u64 + 1)
        .unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&a));
    h.press(&mut app, "x");
    app.sync_histories(true);
    ex(&mut h, &mut app, "w! b.txt");
    assert!(app.ed.writing_to(&b));
    other.sync_histories(true);
    drop(other);
    app.wait_for_jobs();
    h.frame(&mut app);
    app.sync_histories(true);
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "lpha");
    // Later edits cannot claim the other draft, even on quit.
    h.press(&mut app, "x");
    app.sync_histories(true);
    ex(&mut h, &mut app, "q");
    assert!(!app.quit);
    assert_eq!(text(&app), "pha");
    drop(app);

    let (mut h, mut app) = launch(dir.path(), Some(&b));
    assert_eq!(text(&app), "eta");
    h.press(&mut app, "u");
    assert_eq!(text(&app), "Beta");
    app.open(&a);
    h.frame(&mut app);
    assert_eq!(text(&app), "Alpha");
}

#[test]
fn save_as_preserves_both_open_files_and_their_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "Alpha").unwrap();
    std::fs::write(&b, "Beta").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&b));
    h.press(&mut app, "x");
    app.open(&a);
    h.frame(&mut app);
    h.press(&mut app, "x");
    assert_eq!(text(&app), "lpha");
    app.sync_histories(true);

    ex(&mut h, &mut app, "w b.txt");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "Beta");
    assert!(
        app.ed.message.contains("already open"),
        "{}",
        app.ed.message
    );
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).path.as_ref(),
        Some(&a)
    );
    drop(app); // No quit-time flush to repair a lost draft.

    let (mut h, mut app) = launch(dir.path(), Some(&b));
    assert_eq!(text(&app), "eta");
    app.open(&a);
    h.frame(&mut app);
    assert_eq!(text(&app), "lpha");
}

#[cfg(unix)]
#[test]
fn forced_save_as_respects_a_new_file_open_through_a_directory_link() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, dir.path().join("alias")).unwrap();
    let b = real.join("b.txt");
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "Alpha").unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&b));
    h.press(&mut app, "iBeta<Esc>");
    app.open(&a);
    h.frame(&mut app);
    ex(&mut h, &mut app, "w! alias/b.txt");
    assert!(!b.exists());
    assert!(
        app.ed.message.contains("already open"),
        "{}",
        app.ed.message
    );
}

#[test]
fn background_save_as_reserves_the_destination_until_publication() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "Alpha").unwrap();
    std::fs::File::create(&b)
        .unwrap()
        .set_len(kawoosh_editor::disk::TIDY_MAX as u64 + 1)
        .unwrap();
    let (mut h, mut app) = launch(dir.path(), Some(&a));
    h.press(&mut app, "x");
    let source = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(&mut h, &mut app, "w b.txt");
    app.open(&b);
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, source);
    assert!(app.ed.message.contains("in progress"), "{}", app.ed.message);

    app.wait_for_jobs();
    app.open(&b);
    assert_eq!(app.ed.views[app.focused_view().unwrap()].buffer, source);
    assert_eq!(app.ed.buffers[source].path.as_ref(), Some(&b));
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "lpha");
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
