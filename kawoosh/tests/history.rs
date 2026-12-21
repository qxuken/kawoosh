//! Histories (kui.md D11): what is unsaved — a scratch's text, a modified
//! file's — comes back after a restart with its undo tree, and a saved
//! file's tree comes back on open; `:q` keeps it, `:q!` discards it; a
//! file that moved on disk meanwhile says so; without a store, `:q`
//! refuses as before; the store is listed, aged and capped through
//! the memory (memory.md Decision 6).

mod drive;

use std::path::Path;
use std::time::Duration;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::layout::Content;
use kawoosh::memory::State;
use kawoosh_systems::store::{MomentKey, MomentQuery};
use kui_native::KeyMods;

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-history-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An app on `db`, with a fresh drive; a launch on `path` or bare.
fn launch(db: &Path, path: Option<&Path>) -> (Drive, Kawoosh) {
    let d = Drive::new(900.0, 500.0);
    let mut app = match path {
        Some(p) => Kawoosh::from_file(p),
        None => Kawoosh::new("*scratch*", ""),
    };
    // In the test's directory, which is no repository: the workspace
    // is the empty one, as the keys below spell it.
    app.set_cwd(db.parent().unwrap());
    app.open_store(Some(db));
    (d, app)
}

fn text_of(app: &Kawoosh) -> String {
    app.ed.buffer_of(app.focused_view().unwrap()).text()
}

fn focused_modified(app: &Kawoosh) -> bool {
    app.ed.buffer_of(app.focused_view().unwrap()).modified
}

#[test]
fn fresh_windows_keep_distinct_scratches_but_cannot_overwrite_a_shared_one() {
    let dir = tmp("two-windows");
    let db = dir.join("state.db");
    let (mut first, mut a) = launch(&db, None);
    let (mut second, mut b) = launch(&db, None);
    first.frame(&mut a);
    second.frame(&mut b);
    first.press(&mut a, "ifirst<Esc>:qa<CR>");
    assert!(a.quit, "{}", a.ed.message);
    second.press(&mut b, "isecond<Esc>:qa<CR>");
    assert!(b.quit, "{}", b.ed.message);
    drop((a, b));

    let (mut first, mut a) = launch(&db, None);
    let (mut second, mut b) = launch(&db, None);
    assert!(a.restore_session() && b.restore_session());
    first.frame(&mut a);
    second.frame(&mut b);
    assert_eq!(text_of(&a), "second");
    assert_eq!(text_of(&b), "second");
    assert!(a.ed.buffers.values().any(|buf| buf.text() == "first"));
    first.press(&mut a, "A!<Esc>:qa<CR>");
    assert!(a.quit);
    second.press(&mut b, "A?<Esc>:qa<CR>");
    assert!(!b.quit, "both recovered the same scratch");
    assert_eq!(text_of(&b), "second?");
    let store = b.store.as_ref().unwrap();
    assert_eq!(store.history_keys().len(), 2);
    assert_eq!(store.load_history("scratch:2").unwrap().0, b"second!");
    std::fs::remove_dir_all(dir).ok();
}

/// A scratch typed into survives `:qa` and a relaunch, in its pane,
/// modified, with each command's undo step; a second scratch beside it
/// keeps its own row.
#[test]
fn a_scratch_comes_back_with_its_history() {
    let dir = tmp("scratch");
    let db = dir.join("state.db");
    let (mut d, mut app) = launch(&db, None);
    // No write on its own here: every row is the quit's.
    app.histories.quiet = Duration::from_secs(3600);
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.commit(&mut app, "first");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "o");
    d.commit(&mut app, "second");
    d.key(&mut app, "escape", KeyMods::default());
    // A second scratch in a tab of its own, its own text.
    ex(&mut d, &mut app, "tabnew");
    d.keys(&mut app, "i");
    d.commit(&mut app, "other");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(app.ed.buffers.values().filter(|b| b.modified).count(), 2);
    // Nothing written yet: the buffers were not still for QUIET.
    d.frame(&mut app);
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    // `:qa` goes through — no "unsaved changes" — and writes both.
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit, "{}", app.ed.message);
    let keys = app.store.as_ref().unwrap().history_keys();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert!(keys.iter().all(|k| k.starts_with("scratch:")));
    drop(app);

    let (mut d, mut app) = launch(&db, None);
    assert!(app.restore_session());
    assert!(app.ed.message.contains("2 unsaved"), "{}", app.ed.message);
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    assert_eq!(text_of(&app), "other");
    assert!(focused_modified(&app));
    ex(&mut d, &mut app, "tabn");
    assert_eq!(text_of(&app), "first\nsecond");
    assert!(focused_modified(&app));
    assert_eq!(app.ed.buffers.values().filter(|b| b.modified).count(), 2);
    // The history: one step per command, back to empty and clean.
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "first");
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "");
    assert!(!focused_modified(&app));
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "", "nothing before the first step");
    // Redo brings it back; a new edit after it is drafted under the
    // same number, not a new row.
    d.press(&mut app, "<C-r>");
    d.press(&mut app, "<C-r>");
    assert_eq!(text_of(&app), "first\nsecond");
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys().len(), 2);
    assert_eq!(d.warnings(), Vec::<String>::new());
    // A branch: undo one, edit — the old "second" is a branch beside
    // the new text. After a relaunch `u` and `<C-r>` retrace the new
    // path, and `g-` reaches the branch.
    d.keys(&mut app, "u");
    d.keys(&mut app, "o");
    d.commit(&mut app, "third");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(text_of(&app), "first\nthird");
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    drop(app);
    let (mut d, mut app) = launch(&db, None);
    assert!(app.restore_session());
    d.frame(&mut app);
    assert_eq!(
        text_of(&app),
        "first\nthird",
        "the tab that had the keyboard"
    );
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "first");
    d.press(&mut app, "<C-r>");
    assert_eq!(text_of(&app), "first\nthird");
    d.keys(&mut app, "g-");
    assert_eq!(text_of(&app), "first\nsecond", "the branch, by time");
    std::fs::remove_dir_all(&dir).ok();
}

/// A modified file: `:qa` keeps the changes off the disk and in the
/// store; a launch on the file — no session — gets them back over the
/// disk text with the undo to it; `:w` ends the draft.
#[test]
fn a_modified_file_comes_back_over_the_disk_and_a_write_ends_it() {
    let dir = tmp("file");
    let db = dir.join("state.db");
    let file = dir.join("a.txt");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    d.keys(&mut app, "jx");
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit, "{}", app.ed.message);
    assert_eq!(
        app.store.as_ref().unwrap().history_keys(),
        [format!("file:{}", file.display())]
    );
    drop(app);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");

    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    assert_eq!(text_of(&app), "ne\nwo\n");
    assert!(focused_modified(&app));
    assert!(
        app.notes.shown.iter().all(|s| !s.toast),
        "no conflict: the disk did not move"
    );
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "ne\ntwo\n");
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "one\ntwo\n");
    assert!(!focused_modified(&app), "back on the disk text");
    // Clean, but with history: the row stays as history alone, its
    // text empty.
    app.sync_histories(true);
    let rows = app.store.as_ref().unwrap().history_rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].clean, "{rows:?}");
    let (text, _) = app
        .store
        .as_ref()
        .unwrap()
        .load_history(&rows[0].key)
        .unwrap();
    assert!(text.is_empty(), "a clean row carries no text");
    // Modified again, written: the row is history again, and the
    // history survives a relaunch on the file, as neovim's undofile
    // does — `u` undoes the saved change.
    d.press(&mut app, "<C-r>");
    app.sync_histories(true);
    assert!(!app.store.as_ref().unwrap().history_rows()[0].clean);
    ex(&mut d, &mut app, "w");
    d.frame(&mut app);
    assert!(app.ed.message.contains("written"), "{}", app.ed.message);
    app.sync_histories(true);
    assert!(app.store.as_ref().unwrap().history_rows()[0].clean);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "ne\ntwo\n");
    drop(app);
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    assert_eq!(text_of(&app), "ne\ntwo\n");
    assert!(!focused_modified(&app));
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "one\ntwo\n", "the saved change, undone");
    assert!(focused_modified(&app));
    d.press(&mut app, "<C-r>");
    assert!(!focused_modified(&app));
    // The disk moves under a clean row: the history is refused and the
    // row dropped, silently — the tree was of another text.
    drop(app);
    std::fs::write(&file, "ne\ntwo\nthree\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    assert_eq!(text_of(&app), "ne\ntwo\nthree\n");
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "ne\ntwo\nthree\n", "nothing to undo");
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    assert!(
        app.notes.shown.iter().all(|s| !s.toast),
        "no toast for a refused history"
    );
    // `:q!` discards the history along with the changes.
    d.keys(&mut app, "x");
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys().len(), 1);
    ex(&mut d, &mut app, "q!");
    d.frame(&mut app);
    assert!(app.quit);
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// Editing a file back to its saved text can leave a draft with an
/// undo tree. Restoring it finds no changes to recover.
#[test]
fn a_closed_diagram_matching_disk_keeps_only_its_undo_history() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let file = dir.path().join("diagram.kdraw");
    let notes = dir.path().join("notes.txt");
    std::fs::write(&file, "").unwrap();
    std::fs::write(&notes, "notes\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    d.press(&mut app, "<Tab>");
    d.keys(&mut app, "ia");
    d.key(&mut app, "escape", KeyMods::default());
    d.keys(&mut app, "x");
    assert_eq!(text_of(&app), "");
    assert!(focused_modified(&app));
    ex(&mut d, &mut app, &format!("e {}", notes.display()));
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit);
    assert!(!app.store.as_ref().unwrap().history_rows()[0].clean);
    drop(app);

    let (mut d, mut app) = launch(&db, None);
    assert!(app.restore_session());
    d.frame(&mut app);
    assert_eq!(text_of(&app), "notes\n");
    assert!(app.ed.buffer_at(&file).is_none(), "no hidden diagram");
    assert!(app.store.as_ref().unwrap().history_rows()[0].clean);
    app.open(&file);
    d.frame(&mut app);
    ex(&mut d, &mut app, "bd");
    assert!(app.ed.buffer_at(&file).is_none());
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    assert!(app.quit);
    drop(app);

    let (mut d, mut app) = launch(&db, None);
    assert!(app.restore_session());
    assert!(app.ed.buffer_at(&file).is_none(), "still closed after :bd");
    app.open(&file);
    d.frame(&mut app);
    assert!(!focused_modified(&app));
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "a", "the undo tree survived");
}

#[test]
fn an_empty_draft_over_a_nonempty_file_is_still_unsaved() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let file = dir.path().join("diagram.kdraw");
    std::fs::write(&file, "box a at 0,0\n").unwrap();
    let (_, mut app) = launch(&db, None);
    let key = format!("file:{}", file.display());
    app.store
        .as_ref()
        .unwrap()
        .save_history(&key, b"", "{}", false)
        .unwrap();
    app.restore_session();
    let id = app.ed.buffer_at(&file).expect("the unsaved deletion");
    assert!(app.ed.buffers[id].modified);
    assert!(app.ed.buffers[id].is_empty());
    assert!(!app.store.as_ref().unwrap().history_rows()[0].clean);
}

/// A buffer still for `quiet` is written without a quit: a frame after
/// the alarm's, the row is there; every frame while typing is not a
/// write.
#[test]
fn a_quiet_buffer_is_written_on_its_own() {
    let dir = tmp("quiet");
    let db = dir.join("state.db");
    let (mut d, mut app) = launch(&db, None);
    app.histories.quiet = Duration::from_millis(200);
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.commit(&mut app, "abc");
    d.frame(&mut app);
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    std::thread::sleep(Duration::from_millis(300));
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    assert_eq!(store.history_keys(), ["scratch:1"]);
    let (text, _) = store.load_history("scratch:1").unwrap();
    assert_eq!(text, b"abc");
    // Still in insert mode: the open checkpoint is the history's
    // newest, so a relaunch can undo the typing.
    d.commit(&mut app, "d");
    std::thread::sleep(Duration::from_millis(300));
    d.frame(&mut app);
    let (text, meta) = store.load_history("scratch:1").unwrap();
    assert_eq!(text, b"abcd");
    let meta: kawoosh::history::Meta = serde_json::from_str(&meta).unwrap();
    assert_eq!((meta.nodes.len(), meta.current), (2, 1));
    assert_eq!(meta.nodes[1].parent, Some(0));
    assert_eq!(
        (
            meta.nodes[1].start,
            meta.nodes[1].removed.as_str(),
            meta.nodes[1].inserted.as_str()
        ),
        (0, "", "abcd")
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `:q!` discards: the buffer is back on the disk text, the row gone,
/// and a relaunch finds the file as on disk. `:bd!` on a hidden
/// modified buffer does the same, and `<leader>bD` is `:bd!`.
#[test]
fn a_bang_discards_the_draft() {
    let dir = tmp("bang");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.keys(&mut app, "x");
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys().len(), 2);
    // `:bd` on the modified b refuses, and `<leader>bd` with it;
    // `<leader>bD`, `:bd!`, drops its draft.
    ex(&mut d, &mut app, "bd");
    assert!(app.ed.message.contains("unsaved"), "{}", app.ed.message);
    app.ed.message.clear();
    d.keys(&mut app, " bd");
    assert!(app.ed.message.contains("unsaved"), "{}", app.ed.message);
    d.keys(&mut app, " bD");
    assert_eq!(app.ed.buffers.len(), 1);
    assert_eq!(
        app.store.as_ref().unwrap().history_keys(),
        [format!("file:{}", a.display())]
    );
    // `:q!` on a: reverted, dropped, quit.
    assert_eq!(text_of(&app), "aa\n");
    ex(&mut d, &mut app, "q!");
    d.frame(&mut app);
    assert!(app.quit);
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    drop(app);
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    assert_eq!(text_of(&app), "aaa\n");
    assert!(!focused_modified(&app));
    std::fs::remove_dir_all(&dir).ok();
}

/// `:qa!` discards every buffer's changes at once.
#[test]
fn quit_all_with_a_bang_discards_everything() {
    let dir = tmp("qa-bang");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "tabnew");
    d.keys(&mut app, "i");
    d.commit(&mut app, "note");
    d.key(&mut app, "escape", KeyMods::default());
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys().len(), 2);
    ex(&mut d, &mut app, "qa!");
    d.frame(&mut app);
    assert!(app.quit);
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    assert!(app.ed.buffers.values().all(|b| !b.modified));
    std::fs::remove_dir_all(&dir).ok();
}

/// The window closed from outside, mid-typing, keeps the draft: the
/// teardown flushes it. A file left modified but hidden — no pane on it
/// — comes back with the session as a buffer without a pane. And a
/// file that changed on disk meanwhile gets its draft back with an
/// error toast.
#[test]
fn teardown_keeps_drafts_hidden_ones_return_and_a_moved_disk_is_said() {
    use kui_native::App;
    let dir = tmp("teardown");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    // b: modified, then hidden behind a.
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "b a.txt");
    assert_eq!(text_of(&app), "aa\n");
    assert_eq!(app.layout.visible_panes().len(), 1);
    app.teardown();
    assert_eq!(app.store.as_ref().unwrap().history_keys().len(), 2);
    drop(app);
    // a moves on disk in between.
    std::fs::write(&a, "aaa\nmore\n").unwrap();

    let (mut d, mut app) = launch(&db, None);
    assert!(app.restore_session());
    assert!(app.ed.message.contains("2 unsaved"), "{}", app.ed.message);
    d.frame(&mut app);
    assert_eq!(app.layout.visible_panes().len(), 1);
    assert!(matches!(
        app.layout.focused_content(),
        Some(Content::Editor(_))
    ));
    assert_eq!(text_of(&app), "aa\n", "the draft, over the moved disk");
    assert!(focused_modified(&app));
    let toast = app
        .notes
        .shown
        .iter()
        .find(|s| s.text.contains("a.txt: changed on disk"))
        .expect("a toast about the disk");
    assert!(toast.toast);
    // b is back as a hidden buffer, modified.
    let hidden = app
        .ed
        .buffers
        .values()
        .find(|bf| bf.path.as_deref() == Some(b.as_path()))
        .expect("b restored");
    assert!(hidden.modified);
    assert_eq!(hidden.text(), "bb\n");
    assert!(
        !app.notes.shown.iter().any(|s| s.text.contains("b.txt")),
        "b did not move"
    );
    // Undo on a goes to what it was loaded from now: the new disk text.
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "aaa\n");
    assert!(focused_modified(&app), "not the disk's text any more");
    std::fs::remove_dir_all(&dir).ok();
}

/// No store — nowhere to keep a draft — and `:q` refuses unsaved
/// changes as vim does, `:qa` too; `:q!` goes.
#[test]
fn without_a_store_quit_refuses_unsaved_changes() {
    let dir = tmp("nostore");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::from_file(&a);
    d.frame(&mut app);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "q");
    assert!(!app.quit);
    assert!(
        app.ed.message.contains("unsaved changes"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "qa");
    assert!(!app.quit);
    assert!(
        app.ed.message.contains("unsaved changes"),
        "{}",
        app.ed.message
    );
    ex(&mut d, &mut app, "q!");
    d.frame(&mut app);
    assert!(app.quit);
    std::fs::remove_dir_all(&dir).ok();
}

/// A buffer over the cap is not drafted, and says so once.
#[test]
fn a_buffer_over_the_cap_is_not_drafted() {
    let dir = tmp("cap");
    let db = dir.join("state.db");
    let (mut d, mut app) = launch(&db, None);
    app.histories.max_text = 8;
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.commit(&mut app, "twelve chars");
    d.key(&mut app, "escape", KeyMods::default());
    app.sync_histories(true);
    assert!(app.store.as_ref().unwrap().history_keys().is_empty());
    d.keys(&mut app, "x");
    app.sync_histories(true);
    assert_eq!(
        app.notes
            .log
            .iter()
            .filter(|e| e.text.contains("not kept"))
            .count(),
        1,
        "{:?}",
        app.notes
            .log
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The store is open, but this individual draft cannot be recovered.
#[test]
fn quit_preserves_a_draft_that_crosses_the_size_limit() {
    let dir = tmp("quit-cap");
    let (mut d, mut app) = launch(&dir.join("state.db"), None);
    app.histories.max_text = 8;
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.commit(&mut app, "12345678");
    d.key(&mut app, "escape", KeyMods::default());
    app.sync_histories(true);
    d.keys(&mut app, "A");
    d.commit(&mut app, "x");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(text_of(&app), "12345678x");
    for command in ["q", "qa"] {
        ex(&mut d, &mut app, command);
        assert!(!app.quit, "{command} must keep the draft open");
        assert_eq!(text_of(&app), "12345678x");
        assert!(app.ed.message.contains("unsaved changes"));
    }
    ex(&mut d, &mut app, "q!");
    assert!(app.quit);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_last_pane_checks_unsaved_changes_in_hidden_buffers() {
    let dir = tmp("quit-hidden-cap");
    let large = dir.join("large.txt");
    let small = dir.join("small.txt");
    std::fs::write(&large, "12345678").unwrap();
    std::fs::write(&small, "ok").unwrap();
    let (mut d, mut app) = launch(&dir.join("state.db"), Some(&large));
    d.frame(&mut app);
    app.wait_for_open();
    app.histories.max_text = 8;
    d.keys(&mut app, "A");
    d.commit(&mut app, "x");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(text_of(&app), "12345678x");
    ex(&mut d, &mut app, &format!("e {}", small.display()));
    app.wait_for_open();
    assert_eq!(text_of(&app), "ok");
    for command in ["q", "qa"] {
        ex(&mut d, &mut app, command);
        assert!(!app.quit);
        assert!(app.ed.message.contains("large.txt"));
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn quit_keeps_the_buffer_when_the_draft_write_fails() {
    let dir = tmp("quit-store-error");
    let db = dir.join("state.db");
    let (mut d, mut app) = launch(&db, None);
    rusqlite::Connection::open(&db).unwrap().execute_batch(
        "CREATE TRIGGER reject_draft BEFORE INSERT ON histories BEGIN SELECT RAISE(FAIL, 'draft rejected'); END;"
    ).unwrap();
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.commit(&mut app, "still here");
    d.key(&mut app, "escape", KeyMods::default());
    for command in ["q", "qa"] {
        ex(&mut d, &mut app, command);
        assert!(!app.quit);
        assert!(app.ed.message.contains("unsaved changes"));
        assert_eq!(text_of(&app), "still here");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// Rows with no session behind them — a crash before the first quit —
/// still come back on a bare launch, as buffers without a pane.
#[test]
fn drafts_come_back_without_a_session() {
    let dir = tmp("nosession");
    let db = dir.join("state.db");
    let (mut d, mut app) = launch(&db, None);
    d.frame(&mut app);
    d.keys(&mut app, "i");
    d.commit(&mut app, "kept");
    d.key(&mut app, "escape", KeyMods::default());
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys(), ["scratch:1"]);
    // No `:q`, no teardown: the process just went.
    drop(app);
    let (mut d, mut app) = launch(&db, None);
    assert!(!app.restore_session(), "no layout to restore");
    d.frame(&mut app);
    let back = app
        .ed
        .buffers
        .values()
        .find(|b| b.text() == "kept")
        .expect("the scratch is back");
    assert!(back.modified && back.path.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// `:e!` loads the disk's text over a draft as one undoable change —
/// clean on it, `u` brings the draft back, modified.
#[test]
fn a_bang_edit_loads_the_disk_and_undo_brings_the_draft_back() {
    let dir = tmp("reload");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    app.sync_histories(true);
    std::fs::write(&a, "aaa\nmore\n").unwrap();
    ex(&mut d, &mut app, "e!");
    assert!(
        app.ed.message.contains("loaded from disk"),
        "{}",
        app.ed.message
    );
    assert_eq!(text_of(&app), "aaa\nmore\n");
    assert!(!focused_modified(&app));
    app.sync_histories(true);
    assert!(
        app.store.as_ref().unwrap().history_rows()[0].clean,
        "clean, with the reload in its history"
    );
    d.keys(&mut app, "u");
    assert_eq!(text_of(&app), "aa\n");
    assert!(focused_modified(&app), "the draft, against the new disk");
    app.sync_histories(true);
    assert_eq!(app.store.as_ref().unwrap().history_keys().len(), 1);
    // A scratch has nothing to reload from; a path with the bang opens.
    ex(&mut d, &mut app, "tabnew");
    ex(&mut d, &mut app, "e!");
    assert!(app.ed.message.contains("no file"), "{}", app.ed.message);
    ex(&mut d, &mut app, &format!("e! {}", a.display()));
    assert_eq!(text_of(&app), "aa\n");
    std::fs::remove_dir_all(&dir).ok();
}

/// The memory lists every file and scratch with its draft
/// (`:memory files`, what `:history` was): a row held on show, a
/// file that is gone, a scratch nobody restored. `:memory forget` on
/// a held draft reverts its buffer; `:memory clear` keeps a draft
/// with unsaved changes and `:memory clear!` reverts it, either
/// vacuuming the db.
#[test]
fn drafts_are_listed_forgotten_and_cleared() {
    let dir = tmp("listing");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    // Two rows nobody holds, from a run before: a file that is gone,
    // and a scratch. The store's open gives each its moment.
    {
        let store = kawoosh_systems::store::Store::open(&db).unwrap();
        store
            .save_history("file:/nowhere/gone.txt", b"g", "{}", false)
            .unwrap();
        store.save_history("scratch:7", b"s", "{}", false).unwrap();
    }
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    app.sync_histories(true);
    let store = app.store.clone().unwrap();
    ex(&mut d, &mut app, "memory files");
    d.frame(&mut app);
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    let rows = app.memory_pane.rows();
    assert_eq!(rows.len(), 3, "{rows:?}");
    let state = |s: &str| {
        rows.iter()
            .find(|r| r.key().is_some_and(|k| k.subject.contains(s)))
            .and_then(|r| r.state())
    };
    assert_eq!(state("a.txt"), Some(State::OnShow));
    assert_eq!(state("gone.txt"), Some(State::FileGone));
    assert_eq!(state("scratch:7"), Some(State::NotRestored));
    d.keys(&mut app, "q");
    d.frame(&mut app);
    // `forget` on the row a buffer holds reverts it.
    ex(&mut d, &mut app, &format!("memory forget {}", a.display()));
    assert!(app.ed.message.contains("reverted"), "{}", app.ed.message);
    assert_eq!(text_of(&app), "aaa\n");
    assert!(!focused_modified(&app));
    assert_eq!(store.history_keys().len(), 2);
    ex(&mut d, &mut app, "memory forget nope");
    assert!(
        app.ed.message.contains("no file moment"),
        "{}",
        app.ed.message
    );
    // Modified again and held; `clear` keeps it, `clear!` reverts it.
    d.keys(&mut app, "x");
    app.sync_histories(true);
    assert_eq!(store.history_keys().len(), 3);
    // (The command lines typed here are `command` moments too, so the
    // count forgotten is theirs and the two histories'.)
    ex(&mut d, &mut app, "memory clear");
    assert!(
        app.ed
            .message
            .contains("moments forgotten, 1 with unsaved changes kept"),
        "{}",
        app.ed.message
    );
    assert_eq!(store.history_keys().len(), 1);
    // `clear!`: the held one and the `memory clear` line just typed.
    ex(&mut d, &mut app, "memory clear!");
    assert!(
        app.ed.message.contains("moments forgotten, db vacuumed"),
        "{}",
        app.ed.message
    );
    assert!(store.history_keys().is_empty());
    assert!(!focused_modified(&app));
    std::fs::remove_dir_all(&dir).ok();
}

/// Moments unattended for `memory.keep_days` go at the first frame,
/// their histories with them — a file left clean and closed — while a
/// row on show stays, and a hidden draft with unsaved text holds its
/// row; 0 keeps everything, and the histories' old key still reads. A
/// row whose meta cannot be read gives its text back; a key that is
/// not a draft's is dropped.
#[test]
fn old_moments_expire_and_broken_rows_degrade() {
    let dir = tmp("expire");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let c = dir.join("c.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    std::fs::write(&c, "ccc\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    // c: opened, saved with an edit (a clean history), and closed.
    ex(&mut d, &mut app, &format!("e {}", c.display()));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "w");
    app.sync_histories(true);
    ex(&mut d, &mut app, "bd");
    // b: modified, then hidden.
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.frame(&mut app);
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "b a.txt");
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    let old = kawoosh_systems::store::now() - 100 * 86_400;
    for r in store.moments(&MomentQuery {
        kind: Some("file"),
        ..Default::default()
    }) {
        store.set_moment_last(&r.key, old).unwrap();
    }
    store
        .save_history("scratch:5", b"kept", "not json", false)
        .unwrap();
    store.save_history("bogus", b"?", "{}", false).unwrap();
    drop(app);

    let (mut d, mut app) = launch(&db, None);
    assert!(app.restore_session());
    // Before the first frame both are back; b hidden.
    assert!(
        app.ed
            .buffers
            .values()
            .any(|bf| bf.path.as_deref() == Some(b.as_path()))
    );
    let kept = app
        .ed
        .buffers
        .values()
        .find(|bf| bf.text() == "kept")
        .expect("text without meta");
    assert_eq!(kept.name, "*scratch*");
    assert!(
        app.notes
            .log
            .iter()
            .any(|e| e.text.contains("history could not be read"))
    );
    assert!(
        !store.history_keys().iter().any(|k| k == "bogus"),
        "not a draft key: dropped"
    );
    d.frame(&mut app);
    // a is on show: kept. b is hidden with unsaved text: its draft
    // holds it. c was clean and closed: its moment and its history go.
    assert_eq!(text_of(&app), "aa\n");
    assert!(
        app.ed
            .buffers
            .values()
            .any(|bf| bf.path.as_deref() == Some(b.as_path()))
    );
    let keys = store.history_keys();
    assert!(
        keys.iter().any(|k| k == &format!("file:{}", a.display())),
        "{keys:?}"
    );
    assert!(
        keys.iter().any(|k| k == &format!("file:{}", b.display())),
        "{keys:?}"
    );
    assert!(
        !keys.iter().any(|k| k == &format!("file:{}", c.display())),
        "{keys:?}"
    );
    assert!(
        store
            .moment(&MomentKey::new("file", &c.display().to_string(), ""))
            .is_none()
    );
    assert!(
        app.notes.log.iter().any(|e| e
            .text
            .contains("forgotten: 1 moment unattended for 90 days")),
        "{:?}",
        app.notes
            .log
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
    );
    // The visit is a's row's now.
    app.flush_moments();
    let now = kawoosh_systems::store::now();
    let a_row = store
        .moment(&MomentKey::new("file", &a.display().to_string(), ""))
        .unwrap();
    assert!(a_row.last_at > now - 60 && a_row.visits >= 1, "{a_row:?}");
    // With the setting off — under the histories' old key, which still
    // reads while the memory's is unset — an old row stays.
    store
        .set_moment_last(&MomentKey::new("file", &a.display().to_string(), ""), old)
        .unwrap();
    drop(app);
    let (mut d, mut app) = launch(&db, None);
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "history.keep_days",
        kawoosh_editor::Setting::Int(0),
    );
    assert!(app.restore_session());
    d.frame(&mut app);
    assert!(
        store.history_keys().iter().any(|k| k.starts_with("file:")),
        "{:?}",
        store.history_keys()
    );
    assert!(
        store
            .moment(&MomentKey::new("file", &a.display().to_string(), ""))
            .is_some()
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unattended_drafts_survive_aging_and_storage_pressure() {
    let dir = tmp("unattended");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let original = "A large file\n".repeat(100_000);
    std::fs::write(&a, &original).unwrap();
    std::fs::write(&b, "small\n").unwrap();
    let (mut d, mut app) = launch(&db, Some(&a));
    d.frame(&mut app);
    d.press(&mut app, "iUNSAVED<Esc>:qa<CR>");
    assert!(app.quit);
    let store = app.store.clone().unwrap();
    let key = MomentKey::new("file", &a.display().to_string(), "");
    store.set_moment_last(&key, 1).unwrap();
    drop(app);

    let (mut d, mut app) = launch(&db, Some(&b));
    d.frame(&mut app);
    assert!(store.moment(&key).is_some(), "expired an unopened draft");
    d.press(&mut app, ":set memory.max_mb=1<CR>ichange<Esc>:qa<CR>");
    assert!(app.quit);
    assert!(store.moment(&key).is_some(), "evicted an unopened draft");
    assert!(
        app.notes
            .log
            .iter()
            .any(|entry| entry.text.contains("memory.max_mb") && entry.text.contains("draft"))
    );
    drop(app);
    let (_, restored) = launch(&db, Some(&a));
    assert_eq!(text_of(&restored), format!("UNSAVED{original}"));
    assert!(focused_modified(&restored));
    std::fs::remove_dir_all(dir).ok();
}

/// Past `memory.max_mb` (the histories' bytes counted) the
/// lowest-scored rows go after a flush, the longest unattended first
/// among equals, until the rest fit; a row held by a modified buffer
/// stays.
#[test]
fn the_store_is_capped_lowest_score_first() {
    let dir = tmp("cap-store");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    // Three rows of 600 KB nobody holds, from before, oldest first:
    // 1.8 MB, each with the moment the store's open gives it.
    let big = vec![b'x'; 600 << 10];
    {
        let store = kawoosh_systems::store::Store::open(&db).unwrap();
        for (i, key) in ["file:/old/1.txt", "file:/old/2.txt", "file:/old/3.txt"]
            .iter()
            .enumerate()
        {
            store.save_history(key, &big, "{}", true).unwrap();
            store.set_history_touched(key, 1_000 + i as i64).unwrap();
        }
    }
    let (mut d, mut app) = launch(&db, Some(&a));
    app.ed.settings.set(
        kawoosh_editor::Layer::Session,
        "memory.max_mb",
        kawoosh_editor::Setting::Int(1),
    );
    let store = app.store.clone().unwrap();
    // Attended a while ago, in order — recent enough not to age out.
    let now = kawoosh_systems::store::now();
    for (i, key) in ["file:/old/1.txt", "file:/old/2.txt", "file:/old/3.txt"]
        .iter()
        .enumerate()
    {
        let k = kawoosh_systems::store::moment_key_of_history(key).unwrap();
        store.set_moment_last(&k, now - 3_600 + i as i64).unwrap();
    }
    assert!(store.histories_bytes() > 1 << 20);
    d.frame(&mut app);
    // A flush brings the store under the cap: the two oldest go, the
    // third stays, a's stays.
    d.keys(&mut app, "x");
    app.sync_histories(true);
    app.flush_moments();
    let keys = store.history_keys();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert!(keys.iter().any(|k| k == "file:/old/3.txt"), "{keys:?}");
    assert!(keys.iter().any(|k| k.ends_with("a.txt")), "{keys:?}");
    assert!(store.histories_bytes() <= 1 << 20);
    assert!(
        app.notes
            .log
            .iter()
            .any(|e| e.text.contains("2 moments evicted")),
        "{:?}",
        app.notes
            .log
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
    );
    // A closed draft alone exceeds the cap. Both drafts stay.
    let huge = vec![b'y'; (1 << 20) + 10];
    store
        .save_history("file:/old/4.txt", &huge, "{}", false)
        .unwrap();
    store
        .flush_moments(
            &[(
                MomentKey::new("file", "/old/4.txt", ""),
                kawoosh_systems::store::MomentDelta {
                    first_at: now - 7_200,
                    last_at: now - 7_200,
                    ..Default::default()
                },
            )],
            &[],
            10,
        )
        .unwrap();
    d.keys(&mut app, "x");
    app.sync_histories(true);
    app.flush_moments();
    let keys = store.history_keys();
    assert!(keys.iter().any(|k| k == "file:/old/4.txt"), "{keys:?}");
    assert!(!keys.iter().any(|k| k == "file:/old/3.txt"), "{keys:?}");
    assert!(
        keys.iter().any(|k| k.ends_with("a.txt")),
        "a's draft is what keeps its changes"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn recovery_rehearsal_compares_without_flushing_then_retries_one_draft() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, mut app) = launch(&dir.path().join("state.db"), None);
    app.histories.quiet = Duration::from_secs(3600);
    d.frame(&mut app);
    d.press(&mut app, "ifirst<Esc>");
    app.sync_histories(true);
    d.press(&mut app, "A second<Esc>");
    let original = app.focused_view().unwrap();
    let hidden = app.ed.add_buffer(kawoosh_doc::Buffer::new("*scratch*", ""));
    app.ed.buffers[hidden].replace(0..0, "other");
    let private = app
        .ed
        .add_buffer(kawoosh_doc::Buffer::new("vault-name", ""));
    app.ed.buffers[private].private = true;
    app.ed.buffers[private].replace(0..0, "vault-body");
    ex(&mut d, &mut app, "recovery");
    let report = text_of(&app);
    assert!(
        report.contains("-first\n") && report.contains("+first second\n"),
        "{report}"
    );
    assert!(
        report.contains("same name") && report.contains("private"),
        "{report}"
    );
    assert!(!report.contains("vault"));
    let report_buffer = app.ed.buffer_of(app.focused_view().unwrap());
    assert!(report_buffer.read_only && report_buffer.private);
    assert_eq!(
        app.store
            .as_ref()
            .unwrap()
            .load_history("scratch:1")
            .unwrap()
            .0,
        b"first"
    );
    ex(&mut d, &mut app, "recovery retry 1");
    let store = app.store.as_ref().unwrap();
    assert_eq!(store.history_keys().len(), 1);
    assert_eq!(store.load_history("scratch:1").unwrap().0, b"first second");
    assert!(text_of(&app).contains("up to date"));
    assert_eq!(app.ed.buffer_of(original).text(), "first second");
    assert!(app.ed.buffer_of(original).modified);
}

#[test]
fn recovery_retry_will_not_replace_a_competing_revision() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, mut app) = launch(&dir.path().join("state.db"), None);
    app.histories.quiet = Duration::from_secs(3600);
    d.frame(&mut app);
    d.press(&mut app, "ifirst<Esc>");
    app.sync_histories(true);
    app.store
        .as_ref()
        .unwrap()
        .save_history("scratch:1", b"second", "{}", false)
        .unwrap();
    ex(&mut d, &mut app, "recovery");
    assert!(
        text_of(&app).contains("another revision"),
        "{}",
        text_of(&app)
    );
    ex(&mut d, &mut app, "recovery retry 1");
    assert_eq!(
        app.store
            .as_ref()
            .unwrap()
            .load_history("scratch:1")
            .unwrap()
            .0,
        b"second"
    );
}

#[test]
fn a_retried_draft_stays_current_in_a_second_window_until_the_next_edit() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let file = dir.path().join("source.txt");
    std::fs::write(&file, "source").unwrap();
    let (mut first, mut a) = launch(&db, Some(&file));
    a.histories.quiet = Duration::from_secs(3600);
    first.frame(&mut a);
    first.press(&mut a, "A draft<Esc>");
    ex(&mut first, &mut a, "recovery");
    ex(&mut first, &mut a, "recovery retry 1");
    let (mut second, mut b) = launch(&db, Some(&file));
    second.frame(&mut b);
    assert_eq!(text_of(&b), "source draft");
    ex(&mut second, &mut b, "recovery");
    assert!(text_of(&b).contains("up to date"));

    a.sync_histories(true);
    ex(&mut second, &mut b, "recovery");
    assert!(text_of(&b).contains("up to date"), "{}", text_of(&b));
    ex(&mut first, &mut a, "recovery retry 1");
    ex(&mut second, &mut b, "recovery");
    assert!(text_of(&b).contains("up to date"), "{}", text_of(&b));

    first.press(&mut a, "<C-w>hA!<Esc>");
    a.sync_histories(true);
    ex(&mut second, &mut b, "recovery");
    assert!(text_of(&b).contains("another revision"), "{}", text_of(&b));
}

#[test]
fn quitting_after_a_retry_keeps_the_readers_revision() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let file = dir.path().join("source.txt");
    std::fs::write(&file, "source").unwrap();
    let (mut first, mut a) = launch(&db, Some(&file));
    first.frame(&mut a);
    first.press(&mut a, "A draft<Esc>");
    ex(&mut first, &mut a, "recovery");
    ex(&mut first, &mut a, "recovery retry 1");
    let (mut second, mut b) = launch(&db, Some(&file));
    second.frame(&mut b);
    assert_eq!(text_of(&b), "source draft");
    ex(&mut first, &mut a, "qa");
    assert!(a.quit);
    drop(a);
    ex(&mut second, &mut b, "recovery");
    assert!(text_of(&b).contains("up to date"), "{}", text_of(&b));
}

#[test]
fn draft_restores_the_exact_offsets_for_split_undo() {
    let dir = tmp("split-draft");
    let db = dir.join("state.db");
    let file = dir.join("sample");
    std::fs::write(&file, "foo foo B").unwrap();
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    d.press(&mut app, "gg0ifoo <Esc>");
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    drop(app);
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    assert_eq!(text_of(&app), "foo foo foo B");
    d.press(&mut app, "gg0<C-w>vwviw<C-w>hu<C-w>lcX<Esc>");
    assert_eq!(text_of(&app), "X foo B");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn draft_keeps_undo_text_when_exact_offsets_exceed_the_budget() {
    let dir = tmp("offset-budget");
    let db = dir.join("state.db");
    let file = dir.join("sample");
    let original = "x".repeat(50_000);
    std::fs::write(&file, &original).unwrap();
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    let id = app.ed.views[app.focused_view().unwrap()].buffer;
    let edits = (0..original.len())
        .map(|i| (i..i + 1, "y".to_owned()))
        .collect::<Vec<_>>();
    app.ed.apply_edits(id, &edits);
    d.frame(&mut app);
    d.press(&mut app, "A!<Esc>:qa<CR>");
    d.frame(&mut app);
    drop(app);
    let (mut d, mut app) = launch(&db, Some(&file));
    d.frame(&mut app);
    assert!(text_of(&app).ends_with('!'));
    d.press(&mut app, "uu");
    assert_eq!(text_of(&app), original);
    std::fs::remove_dir_all(dir).ok();
}
