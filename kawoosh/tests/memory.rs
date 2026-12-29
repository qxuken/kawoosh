//! The working memory (`:memory`, `<leader>p`): every yank, delete,
//! change and clipboard paste is a moment, newest first, the `"`
//! register its head; the pane puts an older one again, recalls it,
//! goes to where it came from, forgets it.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::layout::Content;
use kawoosh::memory::Row;
use kawoosh_editor::{Mode, Took};
use kawoosh_systems::store::MomentKey;
use kui_native::KeyMods;

fn text_of(app: &Kawoosh) -> String {
    app.ed.buffer_of(app.focused_view().unwrap()).text()
}

fn texts(d: &Drive) -> Vec<String> {
    d.core
        .nodes()
        .iter()
        .filter_map(|n| n.text.clone())
        .collect()
}

fn moments(app: &Kawoosh) -> Vec<(Took, String)> {
    app.ed
        .memory
        .moments()
        .iter()
        .map(|m| (m.took, m.text.clone()))
        .collect()
}

#[test]
fn the_memory_keeps_what_passed_and_the_pane_puts_it_again() {
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::new("t", "one\ntwo\nthree\nfour\n");
    d.frame(&mut app);
    // A yank, a delete, a change, each a moment; the same text yanked
    // again while it is the head is not remembered twice.
    d.keys(&mut app, "yy");
    d.keys(&mut app, "yy");
    d.keys(&mut app, "jdd");
    d.keys(&mut app, "jcwFOUR");
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(text_of(&app), "one\nthree\nFOUR\n");
    assert_eq!(
        moments(&app),
        [
            (Took::Yank, "one\n".into()),
            (Took::Delete, "two\n".into()),
            (Took::Change, "four".into()),
        ]
    );
    // `p` puts the head; the clipboard's text is a moment too.
    d.keys(&mut app, "p");
    assert_eq!(text_of(&app), "one\nthree\nFOURfour\n");
    let v = app.focused_view().unwrap();
    app.ed.paste_text(v, "clip\n");
    assert_eq!(
        moments(&app).last().unwrap(),
        &(Took::Clipboard, "clip\n".into())
    );
    assert_eq!(text_of(&app), "one\nthree\nFOURfour\nclip\n");
    // The pane: newest at the top, the cursor on it; `j` goes down,
    // older. `⏎` puts the cursor's moment after the caret's line in
    // the editor pane, which takes the keyboard, and the moment is the
    // register from then on.
    d.keys(&mut app, "gg");
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    let t = texts(&d);
    assert!(t.iter().any(|s| s.starts_with("4 texts")), "{t:?}");
    assert!(
        t.contains(&"clip".to_string()) && t.contains(&"two".to_string()),
        "{t:?}"
    );
    d.keys(&mut app, "jj");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(
        app.focused_view().is_some(),
        "the editor pane has the keyboard"
    );
    assert_eq!(text_of(&app), "one\ntwo\nthree\nFOURfour\nclip\n");
    assert_eq!(app.ed.memory.head().unwrap().text, "two\n");
    assert_eq!(app.ed.memory.len(), 4, "recalled, not copied");
    // `y` recalls without putting (`G` is the oldest); `x` forgets;
    // `o` goes to where a moment came from, its bytes carried through
    // the edits since — `three` was yanked on line 3 and is on line 3
    // still.
    d.keys(&mut app, "jyy");
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    d.keys(&mut app, "G");
    d.keys(&mut app, "y");
    assert_eq!(app.ed.memory.head().unwrap().text, "one\n");
    assert!(
        app.ed.message.starts_with("recalled: one"),
        "{}",
        app.ed.message
    );
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    assert_eq!(
        moments(&app)
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>(),
        ["four", "clip\n", "two\n", "three\n", "one\n"]
    );
    d.keys(&mut app, "jjj");
    d.keys(&mut app, "x");
    assert_eq!(
        moments(&app)
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>(),
        ["four", "two\n", "three\n", "one\n"]
    );
    // The cursor stays where it was, on the older neighbour; `k` twice
    // is `three`.
    d.keys(&mut app, "kk");
    d.keys(&mut app, "o");
    d.frame(&mut app);
    let v = app.focused_view().expect("the editor pane again");
    let head = app.ed.views[v].sels.primary().head;
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.line_of(head), 2, "on `three`");
    // `q` closes the pane.
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert_ne!(app.layout.focused_content(), Some(Content::Memory));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn the_memory_is_capped_and_an_origin_can_be_gone() {
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "a\nb\n");
    d.frame(&mut app);
    for i in 0..(kawoosh_editor::MEMORY_MAX + 5) {
        d.keys(&mut app, &format!("ccx{i}"));
        d.key(&mut app, "escape", KeyMods::default());
    }
    assert_eq!(app.ed.memory.len(), kawoosh_editor::MEMORY_MAX);
    // The line the head came from deleted: its bytes are gone, and `o`
    // says so.
    d.keys(&mut app, "yy");
    d.keys(&mut app, "dd");
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    d.keys(&mut app, "o");
    assert!(
        app.ed.message.starts_with("its text is gone from"),
        "{}",
        app.ed.message
    );
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
}

// ---------------------------------------------------------------- the
// memory as data (docs/design/memory.md): moments in the store.

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-moments-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

fn launch(db: &std::path::Path, path: &std::path::Path) -> (Drive, Kawoosh) {
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(path);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    // In the test's directory, which is no repository: the workspace
    // is the empty one, as the keys below spell it.
    app.set_cwd(db.parent().unwrap());
    app.open_store(Some(db));
    (d, app)
}

fn file_key(p: &std::path::Path) -> MomentKey {
    MomentKey::new("file", &p.display().to_string(), "")
}

/// A path as the inside of a Lua string literal: a Windows path's `\`
/// escaped.
fn lua_path(p: &std::path::Path) -> String {
    p.display().to_string().replace('\\', "\\\\")
}

/// Runs Lua that may `assert`, and fails the test when it did.
fn lua(app: &mut Kawoosh, src: &str) {
    app.run_lua_source("t", &format!("{src}\nkawoosh.echo('lua ok')"));
    assert_eq!(
        app.ed.message, "lua ok",
        "the Lua failed ({}): {src}",
        app.ed.message
    );
}

/// Dwell is time, not a happening: once an edit is flushed, the frames
/// that count dwell arm no flush, so nothing wakes the window a second
/// later to count more (a frame a second for a minute after every key,
/// which the frame ledger showed). And the time an idle window drew no
/// frame in is dwell all the same, counted by the next count.
#[test]
fn dwell_wakes_nothing_and_needs_no_frames() {
    let dir = tmp("dwell");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "one\ntwo\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    app.moments.quiet = std::time::Duration::from_millis(30);
    d.frame(&mut app);
    // An edit, flushed (the text it took with it at once); what an
    // alarm armed before it would bring has come by the reset.
    d.keys(&mut app, "x");
    std::thread::sleep(std::time::Duration::from_millis(60));
    d.frame(&mut app);
    std::thread::sleep(std::time::Duration::from_millis(60));
    // Every wake from here on, by the name it went under.
    let woke = std::sync::Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
    let w = woke.clone();
    app.wake_handle().set(std::sync::Arc::new(move |name| {
        w.lock().unwrap().push(name)
    }));
    // Frames with dwell only, then still.
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        d.frame(&mut app);
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let woke = woke.lock().unwrap().clone();
    assert!(!woke.contains(&"moments"), "dwell armed a flush: {woke:?}");
    // The still 200 ms is dwell, counted by the flush.
    let before = app
        .store
        .as_ref()
        .unwrap()
        .moment(&file_key(&a))
        .unwrap()
        .dwell_ms;
    app.flush_moments();
    let after = app
        .store
        .as_ref()
        .unwrap()
        .moment(&file_key(&a))
        .unwrap()
        .dwell_ms;
    assert!(after - before >= 250, "{before} → {after}");
}

/// A file focused is a visit and a ring row; edits and yanks count to
/// it; the flush writes increments, so two windows on one db each
/// adding a visit are both counted; a flush that meets the lock keeps
/// its deltas; the ring is capped; `x` in the pane forgets a row and
/// its ring rows; a burst of files walked once does not evict the one
/// attended daily.
#[test]
fn moments_are_counted_flushed_by_increments_and_capped_by_score() {
    let dir = tmp("count");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "one\ntwo\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    let (mut d2, mut app2) = launch(&db, &b);
    d.frame(&mut app);
    d2.frame(&mut app2);
    // Window 1: a visited, two edits, a yank; then b visited.
    d.keys(&mut app, "x");
    d.keys(&mut app, "x");
    d.keys(&mut app, "yy");
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    // Window 2: b visited, an edit.
    d2.keys(&mut app2, "x");
    d2.frame(&mut app2);
    app.flush_moments();
    app2.flush_moments();
    let store = app.store.clone().unwrap();
    let ra = store.moment(&file_key(&a)).unwrap();
    // Two deletes and a yank: three texts taken from a.
    assert_eq!((ra.visits, ra.edits, ra.yanks), (1, 2, 3), "{ra:?}");
    let rb = store.moment(&file_key(&b)).unwrap();
    assert_eq!(
        (rb.visits, rb.edits),
        (2, 1),
        "both windows' halves: {rb:?}"
    );
    assert!(ra.dwell_ms >= 0);
    // The caret line rides the row's meta; the ring has the visits in
    // order, newest first.
    assert_eq!(kawoosh_systems::store::meta_line(&ra.meta), 0);
    let ring = store.recent(10);
    assert_eq!(
        ring.iter()
            .filter(|r| r.key.kind == "file")
            .map(|r| r.key.subject.as_str())
            .collect::<Vec<_>>(),
        [
            b.display().to_string(),
            b.display().to_string(),
            a.display().to_string()
        ]
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>(),
        "{ring:?}"
    );
    // A flush that meets another connection's lock keeps its deltas.
    let other = rusqlite::Connection::open(&db).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    d.keys(&mut app, "x");
    d.frame(&mut app);
    app.flush_moments();
    assert!(app.moments.pending() > 0, "kept for the next tick");
    other.execute_batch("COMMIT").unwrap();
    app.flush_moments();
    assert_eq!(app.moments.pending(), 0);
    assert_eq!(store.moment(&file_key(&b)).unwrap().edits, 2);
    drop((d2, app2));
    // `x` in the pane on b: the row, its ring rows and its draft go,
    // the buffer reverted.
    app.sync_histories(true);
    ex(&mut d, &mut app, "memory files");
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    let rows = app.memory_pane.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(
        rows[0].key().unwrap().subject,
        b.display().to_string(),
        "newest first"
    );
    let drawn = texts(&d);
    assert!(drawn.iter().any(|s| s.starts_with("2 files")), "{drawn:?}");
    assert!(drawn.iter().any(|s| s.contains("2 visits")), "{drawn:?}");
    d.keys(&mut app, "x");
    assert!(
        app.ed.message.contains("forgotten, its buffer reverted"),
        "{}",
        app.ed.message
    );
    assert!(store.moment(&file_key(&b)).is_none());
    assert!(
        store
            .recent(10)
            .iter()
            .all(|r| r.key.subject != b.display().to_string())
    );
    d.keys(&mut app, "q");
    d.frame(&mut app);
    // A burst: two thousand files each visited once do not push out a
    // file with a week of attention behind it — the cap is by score.
    let daily = file_key(&dir.join("daily.rs"));
    store
        .flush_moments(
            &[(
                daily.clone(),
                kawoosh_systems::store::MomentDelta {
                    visits: 40,
                    edits: 20,
                    first_at: kawoosh_systems::store::now() - 7 * 86_400,
                    last_at: kawoosh_systems::store::now() - 86_400,
                    ..Default::default()
                },
            )],
            &[],
            1000,
        )
        .unwrap();
    let burst: Vec<(MomentKey, kawoosh_systems::store::MomentDelta)> = (0..5100)
        .map(|i| {
            (
                MomentKey::new("file", &format!("/burst/{i}.txt"), ""),
                kawoosh_systems::store::MomentDelta {
                    visits: 1,
                    first_at: kawoosh_systems::store::now(),
                    last_at: kawoosh_systems::store::now(),
                    ..Default::default()
                },
            )
        })
        .collect();
    store.flush_moments(&burst, &[], 1000).unwrap();
    app.evict_moments();
    assert!(
        store.moment(&daily).is_some(),
        "the daily file survives the burst"
    );
    let files = store.moments(&kawoosh_systems::store::MomentQuery {
        kind: Some("file"),
        ..Default::default()
    });
    assert!(files.len() <= 5000, "{}", files.len());
    assert!(
        app.notes
            .log
            .iter()
            .any(|e| e.text.contains("moments evicted")),
        "{:?}",
        app.notes
            .log
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
    );
    // Quiet: the log has it and the pane's head counts it; the corner
    // does not.
    assert!(
        app.notes
            .log
            .iter()
            .filter(|e| e.text.contains("moments evicted"))
            .all(|e| e.level == kawoosh::notify::Level::Debug)
    );
    assert!(app.moments.evicted > 0);
    // The ring at its cap: the flush of the burst added no ring rows,
    // so a thousand visits pushed through it keep the last thousand.
    let ring: Vec<kawoosh_systems::store::RingRow> = (0..1200)
        .map(|i| kawoosh_systems::store::RingRow {
            at: 5_000_000 + i,
            key: MomentKey::new("file", &format!("/ring/{i}"), ""),
        })
        .collect();
    store.flush_moments(&[], &ring, 1000).unwrap();
    assert_eq!(store.recent_len(), 1000);
    assert!(
        store
            .recent(1000)
            .iter()
            .all(|r| r.key.subject != "/ring/0"),
        "the oldest went"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A yank is a `text` row on disk before the next key, keyed by its
/// hash, and the register's past comes back after a restart; the
/// prompt's lines are `command` and `search` rows `<Up>` walks after
/// a restart; a text over the cap is the session's only;
/// `memory.text.max_mb = 0` writes no text; the register is held
/// while the texts are trimmed.
#[test]
fn texts_and_prompt_lines_survive_a_restart() {
    let dir = tmp("texts");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "one\ntwo\nthree\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    d.keys(&mut app, "yy");
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    let key = kawoosh::moments::text_key("one\n");
    let row = store.moment(&key).expect("on disk before the next key");
    assert_eq!(row.text_len, Some(4));
    assert_eq!(row.text_head.as_deref(), Some("one"));
    assert!(row.meta.contains("\"took\":\"yank\""), "{}", row.meta);
    // Yanked again while it is the head (past the second that makes
    // two visits one, on the test's clock): one row, attended twice.
    app.moments.expire_visit();
    d.keys(&mut app, "yy");
    d.frame(&mut app);
    app.flush_moments();
    assert_eq!(store.moment(&key).unwrap().visits, 2);
    d.keys(&mut app, "jdd");
    d.frame(&mut app);
    // The prompt: a command and a search.
    ex(&mut d, &mut app, "set tabstop=3");
    d.keys(&mut app, "/thr");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    // A text over the cap: remembered for the session, and no row at
    // all — not its hash, not where it came from.
    let big = "x".repeat(kawoosh::moments::TEXT_MAX + 1);
    let v = app.focused_view().unwrap();
    app.ed.paste_text(v, &big);
    d.frame(&mut app);
    d.keys(&mut app, "u");
    app.flush_moments();
    assert!(app.ed.memory.head().is_some_and(|m| m.text == big));
    assert!(store.moment(&kawoosh::moments::text_key(&big)).is_none());
    ex(&mut d, &mut app, "qa");
    d.frame(&mut app);
    drop(app);
    let texts_on_disk = store.moments(&kawoosh_systems::store::MomentQuery {
        kind: Some("text"),
        ..Default::default()
    });
    assert_eq!(texts_on_disk.len(), 2, "{texts_on_disk:?}");

    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    // The register's past, oldest first: one, two (the big one had no
    // bytes to come back with).
    assert_eq!(
        moments(&app),
        [(Took::Yank, "one\n".into()), (Took::Delete, "two\n".into())]
    );
    assert_eq!(app.ed.memory.head().unwrap().from, "a.txt");
    d.keys(&mut app, "p");
    assert_eq!(text_of(&app), "one\ntwo\nthree\n");
    // `<Up>` at the prompt walks last run's lines.
    assert_eq!(app.ed.cmd_history, ["set tabstop=3", "qa"]);
    assert_eq!(app.ed.search_history, ["thr"]);
    d.keys(&mut app, ":");
    d.key(&mut app, "up", KeyMods::default());
    let pv = app.ed.prompt_view().unwrap();
    assert_eq!(app.ed.field_text(pv).as_deref(), Some("qa"));
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    // Texts trimmed past `memory.text.max_mb`: with the cap at zero
    // nothing of a new text touches the disk — no row, no hash — and
    // the register still works; a text the store knows is attended.
    ex(&mut d, &mut app, "set memory.text.max_mb=0");
    d.keys(&mut app, "jyy");
    d.frame(&mut app);
    app.flush_moments();
    assert!(
        store
            .moment(&kawoosh::moments::text_key("three\n"))
            .is_none(),
        "nothing on disk: {:?} / head {:?} / {:?}",
        store.moment(&kawoosh::moments::text_key("three\n")),
        app.ed.memory.head().map(|m| m.text.clone()),
        app.ed.settings.int("memory.text.max_mb")
    );
    assert_eq!(app.ed.memory.head().unwrap().text, "three\n");
    app.moments.expire_visit();
    d.keys(&mut app, "ggyy");
    d.frame(&mut app);
    app.flush_moments();
    assert_eq!(
        store.moment(&key).unwrap().visits,
        3,
        "one known, attended again"
    );
    ex(&mut d, &mut app, "set memory.text.max_mb=8");
    d.keys(&mut app, "jjyy");
    d.frame(&mut app);
    app.flush_moments();
    assert!(
        store
            .moment(&kawoosh::moments::text_key("three\n"))
            .is_some_and(|r| r.text_len == Some(6)),
        "written once the cap allows"
    );
    // The text rows' cap: the register's text is held, the rest go
    // lowest score first.
    ex(&mut d, &mut app, "set memory.text.max_mb=1");
    let filler: Vec<(MomentKey, kawoosh_systems::store::MomentDelta)> = (0..3)
        .map(|i| {
            (
                MomentKey::new("text", &format!("filler{i}"), ""),
                kawoosh_systems::store::MomentDelta {
                    first_at: 1000 + i,
                    last_at: 1000 + i,
                    text: Some(vec![b'z'; 600 << 10]),
                    ..Default::default()
                },
            )
        })
        .collect();
    store.flush_moments(&filler, &[], 1000).unwrap();
    app.evict_moments();
    assert!(store.text_bytes() <= 1 << 20);
    assert!(
        store
            .moment(&kawoosh::moments::text_key("three\n"))
            .is_some(),
        "the register's"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A pin outranks any score in the picker and is exempt from
/// eviction; `<leader>ea` pins the buffer's file, `<leader>e1` opens
/// it, `:memory pins` lists in pin order; a plugin's `remember` adds
/// signals under its own kind; `kawoosh.memory { … }` reads rows and
/// the ring; a user's `rank` replaces the default.
#[test]
fn pins_the_picker_and_the_lua_side() {
    let dir = tmp("pins");
    let db = tmp("pins-db").join("state.db");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let c = dir.join("c.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    std::fs::write(&c, "ccc\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    app.set_cwd(&dir);
    d.frame(&mut app);
    // b: worked in — visits and edits. c: never opened.
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "w");
    ex(&mut d, &mut app, &format!("e {}", a.display()));
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    ex(&mut d, &mut app, &format!("e {}", a.display()));
    app.flush_moments();
    let store = app.store.clone().unwrap();
    // Pin c from Lua, then a from the keys.
    lua(
        &mut app,
        &format!("kawoosh.pin('file', '{}')", lua_path(&c)),
    );
    d.frame(&mut app);
    d.keys(&mut app, " ma");
    d.frame(&mut app);
    assert!(app.ed.message.contains("pinned #2"), "{}", app.ed.message);
    let pins = store.moments(&kawoosh_systems::store::MomentQuery {
        pinned: true,
        ..Default::default()
    });
    assert_eq!(
        pins.iter()
            .map(|r| r.key.subject.as_str())
            .collect::<Vec<_>>(),
        [c.display().to_string(), a.display().to_string()]
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    // The picker: pins first in pin order, then b (the most attended)
    // — a's open-buffer boost rides on its pin.
    d.keys(&mut app, " f");
    d.frame(&mut app);
    d.frame(&mut app);
    let r: Vec<String> = d
        .core
        .nodes()
        .iter()
        .filter_map(|n| n.label.as_deref()?.strip_prefix("row ").map(str::to_string))
        .collect();
    assert_eq!(r.len(), 3, "{r:?}");
    assert_eq!(&r[..3], ["c.txt", "a.txt", "b.txt"], "{r:?}");
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    // `<leader>e1` opens the first pin.
    d.press(&mut app, "<A-1>");
    d.frame(&mut app);
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .path
            .as_deref(),
        Some(c.as_path())
    );
    // `:memory pins` lists them in order; `m` there unpins.
    ex(&mut d, &mut app, "memory pins");
    let rows = app.memory_pane.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].key().unwrap().subject, c.display().to_string());
    d.keys(&mut app, "m");
    assert!(app.ed.message.contains("unpinned"), "{}", app.ed.message);
    assert_eq!(app.memory_pane.rows().len(), 1);
    d.keys(&mut app, "q");
    d.frame(&mut app);
    // A pinned row is never evicted: past the file cap with the pin
    // scored lowest, it stays.
    let burst: Vec<(MomentKey, kawoosh_systems::store::MomentDelta)> = (0..5100)
        .map(|i| {
            (
                MomentKey::new("file", &format!("/burst/{i}.txt"), ""),
                kawoosh_systems::store::MomentDelta {
                    visits: 3,
                    first_at: kawoosh_systems::store::now(),
                    last_at: kawoosh_systems::store::now(),
                    ..Default::default()
                },
            )
        })
        .collect();
    store.flush_moments(&burst, &[], 1000).unwrap();
    // The directory is a repository's root: the workspace
    // (workspaces.md Decision 4), under which `a` was pinned.
    let a_key = MomentKey::new("file", &a.display().to_string(), &dir.display().to_string());
    store.set_moment_last(&a_key, 1000).unwrap();
    app.evict_moments();
    assert!(store.moment(&a_key).is_some_and(|r| r.pinned > 0));
    // A plugin remembers under its own kind, and reads rows and the
    // ring back; a replaced `rank` orders the boosts.
    lua(
        &mut app,
        &format!(
            r#"
kawoosh.remember {{ kind = "dir.rename", subject = "{b}", signals = {{ visits = 1 }}, meta = {{ from = "old" }} }}
kawoosh.remember {{ kind = "file", subject = "{b}", signals = {{ edits = 5 }} }}
"#,
            b = lua_path(&b)
        ),
    );
    d.frame(&mut app);
    app.flush_moments();
    lua(
        &mut app,
        &format!(
            r#"
local r = kawoosh.memory {{ kind = "dir.rename", subject = "{b}" }}
assert(r.meta.from == "old", "meta back")
assert(r.visits == 1)
local f = kawoosh.memory {{ kind = "file", subject = "{b}" }}
assert(f.edits == 6, "5 added to the 1: " .. tostring(f.edits))
local rows = kawoosh.memory {{ kind = "file", limit = 3 }}
assert(#rows == 3)
local ring = kawoosh.memory {{ recent = true, limit = 5 }}
assert(#ring == 5 and ring[1].at >= ring[5].at, "newest first")
assert(ring[1].kind == "dir.rename" or ring[1].kind == "file" or ring[1].kind == "command")
local pinned = kawoosh.memory {{ pinned = true }}
assert(#pinned == 1 and pinned[1].subject == "{a}")
-- A user's rank: the file with the most yanks first.
kawoosh.memory_rank.rank = function(row, now) return row.edits end
local by = kawoosh.memory_rank.boosts("file", 6000)
assert(by["{b}"] == 0.5, "b has the edits: " .. tostring(by["{b}"]))
assert(by["{a}"] > 10, "pinned above any")
kawoosh.forget("dir.rename", "{b}")
"#,
            a = lua_path(&a),
            b = lua_path(&b)
        ),
    );
    d.frame(&mut app);
    assert!(
        store
            .moment(&MomentKey::new(
                "dir.rename",
                &b.display().to_string(),
                &dir.display().to_string()
            ))
            .is_none()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Under a `.kawoosh` root the moments carry the workspace, and a
/// history is the path's whatever root it was attended under: a
/// launch never twins a workspace's row with an empty one under none,
/// the pane's views, the pins, `oldfiles` and the boosts are the
/// workspace's with `:memory global` everything, and a path's history
/// lives as long as any of its rows.
#[test]
fn a_workspace_scopes_the_memory_and_a_history_is_the_paths() {
    let dir = tmp("ws");
    std::fs::create_dir_all(dir.join(".kawoosh")).unwrap();
    let db = tmp("ws-db").join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    let ws = dir.display().to_string();
    let in_ws = |p: &std::path::Path| MomentKey::new("file", &p.display().to_string(), &ws);
    // The app's cwd, which is not the process's (workspaces.md
    // Decision 2): the suite's other tests share the process and keep
    // theirs.
    let launch_in = |db: &std::path::Path, path: &std::path::Path| {
        let (d, mut app) = launch(db, path);
        app.set_cwd(&dir);
        (d, app)
    };
    let (mut d, mut app) = launch_in(&db, &a);
    d.frame(&mut app);
    // b edited and saved: a clean history; a edited, a draft.
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.keys(&mut app, "x");
    ex(&mut d, &mut app, "w");
    ex(&mut d, &mut app, &format!("e {}", a.display()));
    d.keys(&mut app, "x");
    d.frame(&mut app);
    app.sync_histories(true);
    app.flush_moments();
    let store = app.store.clone().unwrap();
    assert_eq!(app.moments.workspace(), ws);
    assert!(store.moment(&in_ws(&a)).is_some_and(|r| r.visits == 2));
    assert!(
        store.moment(&file_key(&a)).is_none(),
        "under the root, not none"
    );
    // Rows made elsewhere: another root's file, pinned, and a command.
    let z = MomentKey::new("file", "/other/z.txt", "/other");
    store
        .flush_moments(
            &[
                (
                    z.clone(),
                    kawoosh_systems::store::MomentDelta {
                        visits: 9,
                        first_at: kawoosh_systems::store::now(),
                        last_at: kawoosh_systems::store::now(),
                        ..Default::default()
                    },
                ),
                (
                    MomentKey::new("command", "other", "/other"),
                    kawoosh_systems::store::MomentDelta {
                        visits: 1,
                        first_at: kawoosh_systems::store::now(),
                        last_at: kawoosh_systems::store::now(),
                        ..Default::default()
                    },
                ),
            ],
            &[kawoosh_systems::store::RingRow {
                at: kawoosh_systems::store::now(),
                key: z.clone(),
            }],
            1000,
        )
        .unwrap();
    store.set_pinned(&z, 1).unwrap();
    // The pane: files, commands, recent and pins are the workspace's;
    // every kind under the global scope is everything.
    ex(&mut d, &mut app, "memory files");
    let subjects = |app: &Kawoosh| -> Vec<String> {
        app.memory_pane
            .rows()
            .iter()
            .filter_map(|r| r.key().map(|k| k.subject.clone()))
            .collect()
    };
    let s = subjects(&app);
    assert_eq!(s.len(), 2, "{s:?}");
    assert!(!s.contains(&z.subject), "{s:?}");
    assert!(
        texts(&d)
            .iter()
            .any(|t| t.contains("in ") && t.contains("2 files")),
        "{:?}",
        texts(&d)
    );
    ex(&mut d, &mut app, "memory recent");
    assert!(!subjects(&app).contains(&z.subject));
    ex(&mut d, &mut app, "memory commands");
    assert!(!subjects(&app).contains(&"other".to_string()));
    ex(&mut d, &mut app, "memory pins");
    assert!(subjects(&app).is_empty());
    ex(&mut d, &mut app, "memory all");
    ex(&mut d, &mut app, "memory global");
    let s = subjects(&app);
    assert!(
        s.contains(&z.subject) && s.contains(&"other".to_string()),
        "{s:?}"
    );
    ex(&mut d, &mut app, "memory workspace");
    d.keys(&mut app, "q");
    d.frame(&mut app);
    // `<leader>ea` pins a here; `<leader>e1` is a, not the other root's
    // first pin; Lua sees the same.
    d.keys(&mut app, " ma");
    d.frame(&mut app);
    assert!(app.ed.message.contains("pinned #2"), "{}", app.ed.message);
    ex(&mut d, &mut app, &format!("e {}", b.display()));
    d.press(&mut app, "<A-1>");
    d.frame(&mut app);
    assert_eq!(
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .path
            .as_deref(),
        Some(a.as_path())
    );
    lua(
        &mut app,
        &format!(
            r#"
local pins = kawoosh.memory {{ pinned = true, workspace = true }}
assert(#pins == 1 and pins[1].subject == "{a}", "the workspace's pin")
assert(#kawoosh.memory {{ pinned = true }} == 2, "every pin")
local here = kawoosh.oldfiles(10)
assert(#here == 2, "the workspace's files: " .. #here)
local all = kawoosh.oldfiles(10, true)
assert(#all == 3, "every file: " .. #all)
local by = kawoosh.memory_rank.boosts("file", 10)
assert(by["{a}"] > 10 and by["{b}"] and not by["/other/z.txt"], "boosts are the workspace's")
-- What is not flushed yet is folded in: a visit a frame ago counts.
local row = kawoosh.memory {{ kind = "file", subject = "{a}" }}
assert(row.visits >= 3, "pending folded: " .. tostring(row.visits))
"#,
            a = lua_path(&a),
            b = lua_path(&b)
        ),
    );
    // A restart: one row per path still, the pending flushed with the
    // session and the workspace read back from the cwd.
    ex(&mut d, &mut app, "qa!");
    d.frame(&mut app);
    drop(app);
    for p in [&a, &b] {
        let rows = store.moments(&kawoosh_systems::store::MomentQuery {
            subject: Some(&p.display().to_string()),
            ..Default::default()
        });
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].key.workspace, ws);
    }
    // b's history is the path's: a row for b under no workspace, aged
    // out at the next launch, leaves the history to the workspace's
    // row; once that row ages out too, the history goes.
    let bh = format!("file:{}", b.display());
    assert!(store.load_history(&bh).is_some(), "b's clean history");
    store
        .flush_moments(
            &[(
                file_key(&b),
                kawoosh_systems::store::MomentDelta {
                    first_at: 1000,
                    last_at: 1000,
                    ..Default::default()
                },
            )],
            &[],
            1000,
        )
        .unwrap();
    drop(store);
    let (mut d, mut app) = launch_in(&db, &a);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    assert!(store.moment(&file_key(&b)).is_none(), "aged out");
    assert!(
        store.moment(&in_ws(&b)).is_some(),
        "the workspace's row stays"
    );
    assert!(store.load_history(&bh).is_some(), "and owns the history");
    store.set_moment_last(&in_ws(&b), 1000).unwrap();
    ex(&mut d, &mut app, "qa!");
    d.frame(&mut app);
    drop(app);
    drop(store);
    let (mut d, mut app) = launch_in(&db, &a);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    assert!(store.moment(&in_ws(&b)).is_none());
    assert!(store.load_history(&bh).is_none(), "the last row took it");
    std::fs::remove_dir_all(&dir).ok();
}

/// The keyboard coming back to a file from the memory pane, a picker
/// or the dock is not a visit; a text forgotten at the head or
/// recalled is not a yank of its origin.
#[test]
fn a_round_trip_is_no_visit_and_a_recall_no_yank() {
    let dir = tmp("trip");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "one\ntwo\nthree\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    for _ in 0..2 {
        app.moments.expire_visit();
        d.keys(&mut app, " mm");
        d.frame(&mut app);
        assert_eq!(app.layout.focused_content(), Some(Content::Memory));
        d.keys(&mut app, "q");
        d.frame(&mut app);
        d.keys(&mut app, " f");
        d.frame(&mut app);
        d.key(&mut app, "escape", KeyMods::default());
        d.key(&mut app, "escape", KeyMods::default());
        d.frame(&mut app);
    }
    app.flush_moments();
    let row = store.moment(&file_key(&a)).unwrap();
    assert_eq!(row.visits, 1, "{row:?}");
    assert_eq!(
        store
            .recent(50)
            .iter()
            .filter(|r| r.key.kind == "file")
            .count(),
        1
    );
    // Two texts taken; `x` on the head and `y` (recall) on the other
    // leave the yanks at two, and the recall is the text attended.
    d.keys(&mut app, "yy");
    d.frame(&mut app);
    app.moments.expire_visit();
    d.keys(&mut app, "jyy");
    d.frame(&mut app);
    app.flush_moments();
    assert_eq!(store.moment(&file_key(&a)).unwrap().yanks, 2);
    let one = kawoosh::moments::text_key("one\n");
    assert_eq!(store.moment(&one).unwrap().visits, 1);
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    d.keys(&mut app, "x");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(app.ed.memory.head().unwrap().text, "one\n");
    app.moments.expire_visit();
    d.keys(&mut app, "y");
    d.frame(&mut app);
    d.frame(&mut app);
    app.flush_moments();
    assert_eq!(
        store.moment(&file_key(&a)).unwrap().yanks,
        2,
        "no yank for a forget or a recall"
    );
    assert_eq!(
        store.moment(&one).unwrap().visits,
        2,
        "the recall attended it"
    );
    assert!(store.moment(&kawoosh::moments::text_key("two\n")).is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// Round four: a `location` row per `path:line` jumped to (`]q`, with
/// the listing it came from and the line that named it), a `tool` row
/// per `:tool NAME` and per compile (with the command), a terminal
/// pane's dwell to its tool, `⏎` in the pane opening a location at
/// its line, and a run's row gone after thirty days whatever
/// `memory.keep_days` says.
#[test]
fn runs_are_remembered_as_tools_and_locations() {
    let dir = tmp("runs");
    let db = dir.join("state.db");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    let a = dir.join("src").join("a.rs");
    std::fs::write(&a, "one\ntwo\nthree\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    ex(
        &mut d,
        &mut app,
        "compile printf 'error at src/a.rs:3:1 boom\\n'; exit 1",
    );
    let mut done = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        d.frame(&mut app);
        if !app.compile.running() && app.compile.buffer().is_some() {
            done = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(done, "compile did not finish: {}", app.ed.message);
    d.keys(&mut app, "]q");
    d.frame(&mut app);
    app.flush_moments();
    let ws = app.moments.workspace().to_string();
    let loc = MomentKey::new("location", &format!("{}:3", a.display()), &ws);
    let row = store.moment(&loc).expect("the location row");
    assert_eq!(row.visits, 1);
    let meta: serde_json::Value = serde_json::from_str(&row.meta).unwrap();
    assert_eq!(meta["from"], "compile");
    assert!(
        meta["message"].as_str().unwrap().contains("boom"),
        "{}",
        row.meta
    );
    let compile = store
        .moment(&MomentKey::new("tool", "compile", &ws))
        .expect("the compile's tool row");
    assert!(
        compile.meta.contains("printf"),
        "the command: {}",
        compile.meta
    );
    // Flushed, a bare `:compile` reads it back from the store — the
    // command compiled last here, again, the next launch as well.
    ex(&mut d, &mut app, "compile?");
    assert!(
        app.ed
            .message
            .starts_with("printf 'error at src/a.rs:3:1 boom\\n'; exit 1 (again"),
        "{}",
        app.ed.message
    );
    // A tool: its row, and the terminal's dwell to it.
    lua(
        &mut app,
        r#"kawoosh.tool("catter", { cmd = "cat", dock = true })"#,
    );
    ex(&mut d, &mut app, "tool catter");
    d.frame(&mut app);
    assert!(
        matches!(app.layout.focused_content(), Some(Content::Terminal(_))),
        "the tool's terminal has the keys"
    );
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        d.frame(&mut app);
    }
    app.flush_moments();
    let tool = store
        .moment(&MomentKey::new("tool", "catter", &ws))
        .expect("the tool's row");
    assert_eq!(tool.visits, 1);
    assert!(tool.dwell_ms > 0, "dwell in the terminal: {tool:?}");
    assert!(tool.meta.contains("\"cmd\":\"cat\""), "{}", tool.meta);
    // `:memory all` lists both (from the terminal the command line is
    // `<C-\>:`); `⏎` on the location opens the file at its line.
    d.press(&mut app, "<C-\\>");
    d.keys(&mut app, ":memory all");
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    let rows = app.memory_pane.rows();
    let at = rows
        .iter()
        .position(|r| r.key().is_some_and(|k| k.kind == "location"))
        .unwrap_or_else(|| {
            panic!(
                "the location row in the pane: {:?} / view {:?} / focused {:?}",
                rows.iter()
                    .map(|r| r.key().map(|k| (k.kind.clone(), k.subject.clone())))
                    .collect::<Vec<_>>(),
                app.memory_pane.view,
                app.layout.focused_content()
            )
        });
    assert!(rows.iter().any(|r| {
        r.key()
            .is_some_and(|k| k.kind == "tool" && k.subject == "catter")
    }));
    for _ in 0..at {
        d.keys(&mut app, "j");
    }
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    let v = app.focused_view().expect("an editor pane");
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.path.as_deref(), Some(a.as_path()));
    assert_eq!(buf.line_of(app.ed.views[v].sels.primary().head), 2);
    // A run's row is stale in a month: thirty-one days on, gone at the
    // next launch, though `memory.keep_days` is ninety.
    store
        .set_moment_last(&loc, kawoosh_systems::store::now() - 31 * 86_400)
        .unwrap();
    ex(&mut d, &mut app, "qa!");
    d.frame(&mut app);
    drop(app);
    drop(store);
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    assert!(store.moment(&loc).is_none(), "aged out at thirty days");
    assert!(
        store
            .moment(&MomentKey::new("tool", "catter", &ws))
            .is_some(),
        "the tool's row, a day old, stays"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `/` in the pane filters the view: a field whose line narrows the
/// rows as it is typed, best match first, the header counting `n of
/// all`; the list keys move the cursor from the line, `<Esc>` twice
/// hands the keys back with the filter kept, `<Esc>` in the pane
/// clears it, `<CR>` in the field takes the cursor's row, and closing
/// the pane clears the filter.
#[test]
fn the_pane_filters_its_rows_from_a_field() {
    let mut d = Drive::new(1000.0, 600.0);
    let text: String = (1..=30).map(|i| format!("row {i}\n")).collect();
    let mut app = Kawoosh::new("t", &text);
    d.frame(&mut app);
    for _ in 0..30 {
        d.keys(&mut app, "yyj");
    }
    d.keys(&mut app, "G");
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    assert_eq!(app.memory_pane.rows().len(), 30);
    // `/` opens the field with the keys; the line narrows the rows.
    d.keys(&mut app, "/");
    d.frame(&mut app);
    assert!(app.memory_pane.filter_focused().is_some());
    assert_eq!(app.focused_mode(), Mode::Insert);
    d.keys(&mut app, "row 2");
    d.frame(&mut app);
    let rows = app.memory_pane.rows();
    assert!(rows.len() < 30 && rows.len() >= 11, "{}", rows.len());
    let first = match rows[0] {
        Row::Text(t) => app.ed.memory.moments()[t].text.clone(),
        _ => unreachable!(),
    };
    assert_eq!(first, "row 2\n", "the exact match first");
    assert!(
        texts(&d)
            .iter()
            .any(|s| s.starts_with(&format!("{} of 30 texts", rows.len()))),
        "{:?}",
        texts(&d)
    );
    // The list keys from the line.
    d.press(&mut app, "<C-n>");
    assert_eq!(app.memory_pane.cursor, 1);
    d.key(&mut app, "up", KeyMods::default());
    assert_eq!(app.memory_pane.cursor, 0);
    // `<Esc>` once: normal mode over the line, where `j` `k` `gg` `G`
    // walk the rows as `<C-n>` `<C-p>` do, and the line is still the
    // editor's (`A` appends).
    d.key(&mut app, "escape", KeyMods::default());
    assert_eq!(app.focused_mode(), Mode::Normal);
    d.keys(&mut app, "j");
    assert_eq!(app.memory_pane.cursor, 1);
    d.keys(&mut app, "k");
    assert_eq!(app.memory_pane.cursor, 0);
    d.keys(&mut app, "G");
    assert_eq!(app.memory_pane.cursor, app.memory_pane.rows().len() - 1);
    d.keys(&mut app, "gg");
    assert_eq!(app.memory_pane.cursor, 0);
    // A narrower line: fewer rows, the cursor back on the best.
    d.keys(&mut app, "A9");
    d.frame(&mut app);
    assert_eq!(app.memory_pane.rows().len(), 1);
    assert_eq!(app.memory_pane.cursor, 0);
    // `<Esc>` twice: the keys back to the pane, the filter kept.
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    assert!(app.memory_pane.filter_focused().is_none());
    assert!(app.memory_pane.filter.is_some());
    assert_eq!(app.focused_mode(), Mode::Pane);
    assert_eq!(app.memory_filter_text(), "row 29");
    // `<Esc>` in the pane clears it.
    d.key(&mut app, "escape", KeyMods::default());
    assert!(app.memory_pane.filter.is_none());
    d.frame(&mut app);
    assert_eq!(app.memory_pane.rows().len(), 30);
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    // `:memory filter QUERY` then `<CR>`: the cursor's row put in the
    // editor pane, the keys with it.
    ex(&mut d, &mut app, "memory filter row 17");
    d.frame(&mut app);
    assert!(app.memory_pane.filter_focused().is_some());
    d.key(&mut app, "enter", KeyMods::default());
    d.frame(&mut app);
    assert!(app.focused_view().is_some(), "the editor pane took the row");
    assert_eq!(app.ed.memory.head().unwrap().text, "row 17\n");
    assert!(text_of(&app).ends_with("row 17"), "{}", text_of(&app));
    // Closing the pane clears the filter with it.
    d.keys(&mut app, " mm");
    d.frame(&mut app);
    assert!(
        app.memory_pane.filter.is_some(),
        "kept while the pane is up"
    );
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert!(app.memory_pane.filter.is_none());
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// A pin opens in the pane that has the keyboard. `<A-N>` read the
/// pane the *memory pane* was last opened from instead, so from a
/// second column it put the file in the first, however long ago that
/// was (found in use 2026-09-22).
#[test]
fn a_pin_opens_in_the_pane_that_has_the_keyboard() {
    let dir = tmp("pin-here");
    let db = tmp("pin-here-db").join("state.db");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let c = dir.join("c.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    std::fs::write(&c, "ccc\n").unwrap();
    // No `set_cwd` here: it moves the process's own directory, which
    // the test beside this one is also using.
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    lua(
        &mut app,
        &format!("kawoosh.pin('file', '{}')", lua_path(&b)),
    );
    lua(
        &mut app,
        &format!("kawoosh.pin('file', '{}')", lua_path(&c)),
    );
    d.frame(&mut app);
    // The memory pane, opened and closed from the first pane: that is
    // what left `back` pointing at it.
    ex(&mut d, &mut app, "memory");
    ex(&mut d, &mut app, "memory");
    d.frame(&mut app);
    let first = app.layout.focused();
    // A second column, and a pin opened from it.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "v");
    d.frame(&mut app);
    let second = app.layout.focused();
    assert_ne!(second, first);
    d.press(&mut app, "<A-1>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), second, "the keyboard stayed");
    let name = |app: &Kawoosh, p: u64| match app.layout.content(p) {
        Some(kawoosh::layout::Content::Editor(v)) => app.ed.buffer_of(v).name.clone(),
        _ => String::new(),
    };
    assert_eq!(name(&app, second), "b.txt", "the pin opened here");
    assert_eq!(name(&app, first), "a.txt", "and not in the other pane");
    // The other pin, from the same pane, lands in the same pane.
    d.press(&mut app, "<A-2>");
    d.frame(&mut app);
    assert_eq!(name(&app, second), "c.txt");
    assert_eq!(name(&app, first), "a.txt");
    // Back in the first pane, a pin opens there.
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "h");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), first);
    d.press(&mut app, "<A-1>");
    d.frame(&mut app);
    assert_eq!(name(&app, first), "b.txt");
    assert_eq!(name(&app, second), "c.txt", "the other pane is untouched");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// Pins put in another order: `<A-k>` `<A-j>` in the pane move the
/// cursor's pin and the cursor with it, `:memory pin move` the
/// buffer's file's, `kawoosh.pin(kind, subject, N)` a plugin's — and
/// `<A-N>` opens the one now Nth.
#[test]
fn pins_move_in_order() {
    let dir = tmp("pin-move");
    let db = tmp("pin-move-db").join("state.db");
    let [a, b, c] = ["a.txt", "b.txt", "c.txt"].map(|n| dir.join(n));
    for p in [&a, &b, &c] {
        std::fs::write(p, "x\n").unwrap();
    }
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    for p in [&a, &b, &c] {
        lua(&mut app, &format!("kawoosh.pin('file', '{}')", lua_path(p)));
        d.frame(&mut app);
    }
    let order = |app: &Kawoosh| -> Vec<String> {
        let store = app.store.as_ref().unwrap();
        store
            .moments(&kawoosh_systems::store::MomentQuery {
                pinned: true,
                workspace: Some(""),
                ..Default::default()
            })
            .iter()
            .map(|r| {
                std::path::Path::new(&r.key.subject)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    };
    assert_eq!(order(&app), ["a.txt", "b.txt", "c.txt"]);
    // In the pane: the first pin down one, the cursor with it.
    ex(&mut d, &mut app, "memory pins");
    d.press(&mut app, "<A-j>");
    d.frame(&mut app);
    assert_eq!(
        order(&app),
        ["b.txt", "a.txt", "c.txt"],
        "{}",
        app.ed.message
    );
    assert!(app.ed.message.ends_with("pin 2 of 3"), "{}", app.ed.message);
    assert_eq!(app.memory_pane.cursor, 1, "the cursor went with it");
    assert_eq!(
        app.memory_pane.rows()[1].key().unwrap().subject,
        a.display().to_string()
    );
    // Past the end is the end; a count steps further.
    d.press(&mut app, "<A-j>");
    d.press(&mut app, "<A-j>");
    d.frame(&mut app);
    assert_eq!(order(&app), ["b.txt", "c.txt", "a.txt"]);
    d.keys(&mut app, "2");
    d.press(&mut app, "<A-k>");
    d.frame(&mut app);
    assert_eq!(order(&app), ["a.txt", "b.txt", "c.txt"]);
    d.keys(&mut app, "q");
    d.frame(&mut app);
    // From the editor: the buffer's file, here a, to the end.
    ex(&mut d, &mut app, "memory pin move last");
    assert_eq!(order(&app), ["b.txt", "c.txt", "a.txt"]);
    d.press(&mut app, "<A-3>");
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).name, "a.txt");
    // From Lua: c to the front.
    lua(
        &mut app,
        &format!("kawoosh.pin('file', '{}', 1)", lua_path(&c)),
    );
    d.frame(&mut app);
    assert_eq!(order(&app), ["c.txt", "b.txt", "a.txt"]);
    // What is not pinned has nowhere to move.
    std::fs::write(dir.join("d.txt"), "x\n").unwrap();
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("d.txt").display()),
    );
    ex(&mut d, &mut app, "memory pin move up");
    assert!(
        app.ed.message.ends_with("is not pinned"),
        "{}",
        app.ed.message
    );
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `<Tab>` walks the pane's views forward and `<S-Tab>` back, round
/// from the first to the last.
#[test]
fn shift_tab_walks_the_views_back() {
    use kawoosh::memory::View;
    let mut d = Drive::new(900.0, 500.0);
    let mut app = Kawoosh::new("t", "one");
    d.frame(&mut app);
    ex(&mut d, &mut app, "memory texts");
    d.frame(&mut app);
    assert_eq!(app.memory_pane.view, View::Texts);
    let shift = KeyMods::NONE.with_shift();
    d.key(&mut app, "tab", KeyMods::default());
    assert_eq!(app.memory_pane.view, View::Files);
    d.key(&mut app, "tab", shift);
    assert_eq!(app.memory_pane.view, View::Texts);
    d.key(&mut app, "tab", shift);
    assert_eq!(app.memory_pane.view, View::All, "round to the last");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// What the clipboard held when kawoosh looked is the register's, for
/// `p`, and is not written to disk: a password copied elsewhere is not
/// kept for having been there when the window came back. A clipboard
/// paste and a yank are.
#[test]
fn a_clipboard_looked_at_is_not_written() {
    let dir = tmp("seen");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "one\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    assert!(app.ed.adopt_clipboard("hunter2"));
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    app.ed.paste_text(v, "pasted");
    d.frame(&mut app);
    app.flush_moments();
    let store = app.store.clone().unwrap();
    let key = |t: &str| kawoosh::moments::text_key(t);
    assert!(
        store.moment(&key("hunter2")).is_none(),
        "a look is not written"
    );
    assert!(store.moment(&key("pasted")).is_some(), "a paste is");
    assert_eq!(
        moments(&app).first().unwrap(),
        &(Took::Seen, "hunter2".into())
    );
}

/// The pane is this workspace's memory or the global one, a toggle
/// apart: `<C-a>` in the pane flips `memory.scope` for the session,
/// every view but the texts (a yank is a yank anywhere) and the jumps
/// (the tab's) follows it, the head says which, `:memory global` and
/// `:memory workspace` open the pane on one, and `memory.scope` is the
/// default. `all` is every kind under the scope. Lua's ring reads under
/// a workspace as its rows do.
#[test]
fn the_pane_toggles_between_the_workspaces_memory_and_the_global_one() {
    use kawoosh::memory::View;
    use kawoosh_editor::{Layer, Setting};
    let dir = tmp("scope");
    std::fs::create_dir_all(dir.join(".kawoosh")).unwrap();
    let db = tmp("scope-db").join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    app.set_cwd(&dir);
    d.frame(&mut app);
    // A yank here, a file here; another root's file, pinned, a command
    // and a transition there.
    d.keys(&mut app, "yy");
    d.frame(&mut app);
    app.flush_moments();
    let store = app.store.clone().unwrap();
    let now = kawoosh_systems::store::now();
    let z = MomentKey::new("file", "/other/z.txt", "/other");
    let delta = |visits| kawoosh_systems::store::MomentDelta {
        visits,
        first_at: now,
        last_at: now,
        ..Default::default()
    };
    store
        .flush_moments(
            &[
                (z.clone(), delta(9)),
                (MomentKey::new("command", "other", "/other"), delta(1)),
            ],
            &[kawoosh_systems::store::RingRow {
                at: now,
                key: z.clone(),
            }],
            1000,
        )
        .unwrap();
    store.set_pinned(&z, 1).unwrap();
    let subjects = |app: &Kawoosh| -> Vec<String> {
        app.memory_pane
            .rows()
            .iter()
            .filter_map(|r| r.key().map(|k| k.subject.clone()))
            .collect()
    };
    let head = |d: &Drive, what: &str| texts(d).iter().any(|t| t.contains(what));
    let a_path = a.display().to_string();

    // The workspace's, by default.
    assert_eq!(app.ed.settings.str("memory.scope"), Some("workspace"));
    ex(&mut d, &mut app, "memory files");
    assert_eq!(subjects(&app), std::slice::from_ref(&a_path));
    assert!(head(&d, "1 files · in "), "{:?}", texts(&d));
    // `<C-a>`: the global one, for the session, in every view.
    d.press(&mut app, "<C-a>");
    d.frame(&mut app);
    assert_eq!(app.ed.settings.str("memory.scope"), Some("global"));
    assert_eq!(
        app.ed.settings.layer_value(Layer::Session, "memory.scope"),
        Some(&Setting::Str("global".into()))
    );
    let s = subjects(&app);
    assert!(s.contains(&z.subject) && s.contains(&a_path), "{s:?}");
    assert!(head(&d, "2 files · every workspace"), "{:?}", texts(&d));
    for (view, there) in [
        ("recent", z.subject.as_str()),
        ("commands", "other"),
        ("pins", z.subject.as_str()),
    ] {
        ex(&mut d, &mut app, &format!("memory {view}"));
        assert!(
            subjects(&app).iter().any(|s| s == there),
            "{view}: {:?}",
            subjects(&app)
        );
    }
    // `all` is every kind under the scope: here, the texts with the
    // workspace's rows and none of the other root's.
    ex(&mut d, &mut app, "memory all");
    assert!(subjects(&app).contains(&z.subject));
    d.press(&mut app, "<C-a>");
    d.frame(&mut app);
    assert_eq!(app.ed.settings.str("memory.scope"), Some("workspace"));
    let s = subjects(&app);
    assert!(s.contains(&a_path), "{s:?}");
    assert!(
        !s.contains(&z.subject) && !s.contains(&"other".to_string()),
        "{s:?}"
    );
    assert!(
        app.memory_pane
            .rows()
            .iter()
            .any(|r| r.key().is_some_and(|k| k.kind == "text")),
        "a text is under no workspace, and in every one"
    );
    // The texts are the same rows either way.
    ex(&mut d, &mut app, "memory texts");
    let n = app.memory_pane.rows().len();
    d.press(&mut app, "<C-a>");
    d.frame(&mut app);
    assert_eq!(app.memory_pane.rows().len(), n);
    assert!(n > 0);
    // From the command line: the pane opened on a scope, and a pane
    // focused already stays open with the scope changed.
    d.keys(&mut app, "q");
    d.frame(&mut app);
    assert_ne!(app.layout.focused_content(), Some(Content::Memory));
    ex(&mut d, &mut app, "memory workspace");
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    assert_eq!(app.ed.settings.str("memory.scope"), Some("workspace"));
    ex(&mut d, &mut app, "memory files");
    ex(&mut d, &mut app, "memory global");
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    assert_eq!(app.memory_pane.view, View::Files);
    assert!(subjects(&app).contains(&z.subject));
    // `memory.scope` from the user's settings is where the pane starts.
    app.ed.settings.unset(Layer::Session, "memory.scope");
    app.ed
        .settings
        .set(Layer::User, "memory.scope", Setting::Str("global".into()));
    d.frame(&mut app);
    assert!(subjects(&app).contains(&z.subject));
    app.ed.settings.set(
        Layer::User,
        "memory.scope",
        Setting::Str("workspace".into()),
    );
    d.frame(&mut app);
    assert!(!subjects(&app).contains(&z.subject));
    // Lua: the ring under the workspace, as the rows are.
    lua(
        &mut app,
        &format!(
            r#"
local here, every = {{}}, {{}}
for _, r in ipairs(kawoosh.memory {{ recent = true, workspace = true }}) do here[r.subject] = true end
for _, r in ipairs(kawoosh.memory {{ recent = true }}) do every[r.subject] = true end
assert(here["{a}"] and not here["/other/z.txt"], "the workspace's ring")
assert(every["{a}"] and every["/other/z.txt"], "the whole ring")
assert(kawoosh.opt("memory.scope") == "workspace")
"#,
            a = lua_path(&a),
        ),
    );
    // The workspace moving (a tab in another project) is another list,
    // with nothing else changed.
    let elsewhere = tmp("scope-else");
    std::fs::create_dir_all(elsewhere.join(".kawoosh")).unwrap();
    app.set_cwd(&elsewhere);
    d.frame(&mut app);
    d.frame(&mut app);
    assert!(subjects(&app).is_empty(), "{:?}", subjects(&app));
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&elsewhere).ok();
}

/// The pane's strip breaks its views and its scope onto another line in
/// a narrow pane rather than cutting each to a few letters: seen in a
/// window 2026-10-02, a 490 px pane drew `rece` `jum` `con` `sea` `wor`
/// once the scope's two words had joined the nine views. Each word is
/// as wide in a narrow pane as in a wide one, and they stand on two
/// lines.
#[test]
fn the_strip_breaks_onto_a_second_line_rather_than_cutting_its_words() {
    use kawoosh::memory::{Scope, View};
    let strip = |w: f32| {
        let db = tmp(&format!("strip-{w}")).join("state.db");
        let a = db.parent().unwrap().join("a.txt");
        std::fs::write(&a, "aaa\n").unwrap();
        let mut d = Drive::new(w, 600.0);
        let mut app = Kawoosh::from_file(&a);
        app.jobs_inline = true;
        let ext = app.attach_lua().unwrap();
        d.extension("lua", ext).unwrap();
        app.set_cwd(db.parent().unwrap());
        app.open_store(Some(&db));
        d.frame(&mut app);
        d.keys(&mut app, ":memory");
        d.key(&mut app, "enter", KeyMods::default());
        for _ in 0..3 {
            d.frame(&mut app);
        }
        let nodes = d.core.nodes();
        let label = |k: Option<_>| {
            nodes
                .iter()
                .find(|p| Some(p.key) == k)
                .and_then(|p| p.label.clone())
        };
        let words: Vec<(String, String)> = View::ALL
            .iter()
            .map(|v| (v.name().to_string(), v.name().to_string()))
            .chain(
                Scope::ALL
                    .iter()
                    .map(|s| (format!("@{}", s.name()), format!("scope {}", s.name()))),
            )
            .collect();
        words
            .into_iter()
            .map(|(text, row)| {
                let n = nodes
                    .iter()
                    .find(|n| {
                        n.text.as_deref() == Some(text.as_str())
                            && label(n.parent).as_deref() == Some(row.as_str())
                    })
                    .unwrap_or_else(|| panic!("{text} in the strip at {w} px"));
                (text, n.rect.w, n.rect.y)
            })
            .collect::<Vec<_>>()
    };
    let wide = strip(2400.0);
    let narrow = strip(1000.0);
    for ((text, w, _), (_, nw, _)) in wide.iter().zip(&narrow) {
        assert!(*nw >= w - 0.5, "{text} cut: {nw:.0} px of {w:.0}");
    }
    let lines = |s: &[(String, f32, f32)]| {
        let mut ys: Vec<i32> = s.iter().map(|(_, _, y)| y.round() as i32).collect();
        ys.dedup();
        ys.len()
    };
    assert_eq!(lines(&wide), 1, "{wide:?}");
    assert!(lines(&narrow) > 1, "{narrow:?}");
}

/// The views stand where they stood, whatever the view. Asked
/// 2026-10-05: "Tabs in memory jumps based on content in a titlebar" —
/// the count and its notes (`29 searches · in /a/long/workspace · 40
/// evicted`, `100 jumps · this tab's`) stood in the strip between the
/// scope and the views, and the strip wraps: a long head took a line and
/// sent the views to a third, a short one left some beside the scope, so
/// a `<Tab>` moved every word. The head has a line of its own under the
/// strip now, one line cut with an ellipsis, and the strip holds words
/// whose widths no view changes.
#[test]
fn the_views_stand_still_from_view_to_view() {
    use kawoosh::memory::View;
    // A workspace whose path is long, in a pane the head does not fit.
    let dir = tmp("views-still").join("a-workspace-with-a-long-name-of-its-own");
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(&a);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    app.open_store(Some(&db));
    d.frame(&mut app);
    let at = |d: &Drive| {
        let nodes = d.core.nodes();
        View::ALL
            .iter()
            .map(|v| {
                let r = nodes
                    .iter()
                    .find(|n| n.label.as_deref() == Some(v.name()))
                    .unwrap_or_else(|| panic!("no {} in the strip", v.name()))
                    .rect;
                (v.name(), r.x.round() as i32, r.y.round() as i32)
            })
            .collect::<Vec<_>>()
    };
    let mut first = None;
    for v in View::ALL {
        ex(&mut d, &mut app, &format!("memory {}", v.name()));
        for _ in 0..3 {
            d.frame(&mut app);
        }
        assert_eq!(app.memory_pane.view, v);
        let now = at(&d);
        let first = first.get_or_insert_with(|| now.clone());
        assert_eq!(&now, first, "the views moved in `{}`", v.name());
        // The head is one line, inside the pane.
        let nodes = d.core.nodes();
        let head = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("head"))
            .expect("the head's line");
        let pane = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("memory"))
            .unwrap();
        assert!(head.rect.x + head.rect.w <= pane.rect.x + pane.rect.w + 0.5);
        assert!(head.rect.y > first[0].2 as f32, "the head under the strip");
    }
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(dir.parent().unwrap()).ok();
}

/// The scope stands apart from the views. Asked 2026-10-02: "memory
/// scope needs to stand out from the strip of tabs": `workspace` and
/// `global`, after the views and a `·`, read as two more of them. The
/// scope is spelt as the settings pane spells its layers, `@workspace`
/// `@global`, on chips of their own — the one on filled with the accent,
/// the other on a ground of its own — at the strip's left, ahead of the
/// head, and the views keep its right. A click on a chip sets it, and
/// `:memory scope` takes the word as it is drawn.
#[test]
fn the_scope_is_drawn_as_at_chips_apart_from_the_views() {
    use kawoosh::memory::{Scope, View};
    let dir = tmp("scope-chips");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    // Wide enough for the strip to stand on one line.
    let mut d = Drive::new(2400.0, 600.0);
    let mut app = Kawoosh::from_file(&a);
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    app.open_store(Some(&db));
    d.frame(&mut app);
    ex(&mut d, &mut app, "memory");
    d.land(&mut app);
    let accent = d.core.theme().accent;
    // A chip: its words, its ground, where it is.
    let chip = |d: &Drive, s: Scope| {
        let nodes = d.core.nodes();
        let label = format!("scope {}", s.name());
        let n = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some(label.as_str()))
            .unwrap_or_else(|| panic!("no {label} in the strip"));
        let words = nodes
            .iter()
            .find(|t| t.parent == Some(n.key) && t.text.is_some())
            .and_then(|t| t.text.clone());
        (words, n.bg, n.rect)
    };
    let views_x = |d: &Drive| {
        let nodes = d.core.nodes();
        View::ALL
            .iter()
            .map(|v| {
                nodes
                    .iter()
                    .find(|n| n.label.as_deref() == Some(v.name()))
                    .unwrap_or_else(|| panic!("no {} in the strip", v.name()))
                    .rect
                    .x
            })
            .fold(f32::INFINITY, f32::min)
    };
    let (ws, ws_bg, ws_rect) = chip(&d, Scope::Workspace);
    let (gl, gl_bg, gl_rect) = chip(&d, Scope::Global);
    assert_eq!(ws.as_deref(), Some("@workspace"));
    assert_eq!(gl.as_deref(), Some("@global"));
    assert_eq!(ws_bg, accent, "the scope on is filled with the accent");
    assert!(
        gl_bg.a > 0.0 && gl_bg != accent,
        "the other on a ground of its own: {gl_bg:?}"
    );
    let first_view = views_x(&d);
    assert!(
        ws_rect.x + ws_rect.w < first_view
            && gl_rect.x + gl_rect.w < first_view
            && gl_rect.y == ws_rect.y,
        "the scope ahead of the views: {ws_rect:?} {gl_rect:?}, the first view at {first_view}"
    );
    // A click on `@global` sets it; the fill moves with it (the
    // pointer still on `@global`, lit as a hovered chip on is).
    d.click(
        &mut app,
        gl_rect.x + gl_rect.w / 2.0,
        gl_rect.y + gl_rect.h / 2.0,
    );
    d.frame(&mut app);
    assert_eq!(app.ed.settings.str("memory.scope"), Some("global"));
    assert_ne!(chip(&d, Scope::Global).1, gl_bg);
    assert_eq!(chip(&d, Scope::Workspace).1, gl_bg);
    // `:memory scope` takes the word as drawn, and the bare one.
    ex(&mut d, &mut app, "memory scope @workspace");
    assert_eq!(app.ed.settings.str("memory.scope"), Some("workspace"));
    ex(&mut d, &mut app, "memory scope global");
    assert_eq!(app.ed.settings.str("memory.scope"), Some("global"));
    assert_eq!(d.warnings(), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dismissed_suggestions_are_global_inside_and_outside_a_project() {
    use kawoosh::memory::Scope;
    let dir = tmp("dismissed-scope");
    let project = dir.join("project");
    std::fs::create_dir_all(project.join(".kawoosh")).unwrap();
    let file = dir.join("a.txt");
    std::fs::write(&file, "").unwrap();
    let (mut d, mut app) = launch(&dir.join("state.db"), &file);
    d.frame(&mut app);
    let key = MomentKey::new("dismissed", "grammar:zig", "");
    app.moments.add(key.clone(), 0, 0, 0, 0, None);
    app.flush_moments();
    let visible = |app: &Kawoosh| {
        app.memory_pane
            .rows()
            .iter()
            .any(|row| row.key() == Some(&key))
    };

    ex(&mut d, &mut app, "memory all");
    assert!(app.moments.workspace().is_empty());
    assert!(!visible(&app));
    ex(&mut d, &mut app, "memory dismissed");
    assert_eq!(app.memory_scope(), Scope::Global);
    assert!(visible(&app));
    d.press(&mut app, "<C-a>");
    d.frame(&mut app);
    assert_eq!(app.memory_scope(), Scope::Workspace);
    assert!(app.memory_filter_text().is_empty());
    assert!(!visible(&app));

    app.set_cwd(&project);
    d.frame(&mut app);
    assert!(!app.moments.workspace().is_empty());
    assert!(!visible(&app));
    ex(&mut d, &mut app, "memory global");
    assert!(visible(&app));
    ex(&mut d, &mut app, "memory dismissed");
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert_eq!(app.memory_scope(), Scope::Global);
    assert!(visible(&app));
    ex(&mut d, &mut app, "memory dismissed");
    let ws = d.rect("scope workspace").unwrap();
    d.click(&mut app, ws.x + ws.w / 2., ws.y + ws.h / 2.);
    d.frame(&mut app);
    assert_eq!(app.memory_scope(), Scope::Workspace);
    assert!(app.memory_filter_text().is_empty());
    assert!(!visible(&app));
    std::fs::remove_dir_all(&dir).ok();
}

/// The pane's pointer ways, each its node's own message (`msg.rs`, kui
/// ADR 0047): a click on the pane takes the keys to it, a view's word
/// shows that view, the filter's line gives the filter the keys, and a
/// row clicked is put as `⏎` puts it.
#[test]
fn the_pane_s_views_filter_and_rows_answer_clicks() {
    use kawoosh::memory::View;
    let mut d = Drive::new(1600.0, 600.0);
    let mut app = Kawoosh::new("t", "one\ntwo\nthree\n");
    d.frame(&mut app);
    d.keys(&mut app, "yy");
    d.keys(&mut app, "jyy");
    let editor = app.layout.focused();
    d.keys(&mut app, " mm");
    d.land(&mut app);
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    let click = |d: &mut Drive, app: &mut Kawoosh, label: &str| {
        let r = d
            .rect(label)
            .unwrap_or_else(|| panic!("no {label} drawn: {:?}", texts(d)));
        d.click(app, r.x + r.w / 2.0, r.y + r.h / 2.0);
        d.frame(app);
    };
    // The pane's head, from the editor: the keys come to the pane.
    app.layout.focus(editor);
    d.frame(&mut app);
    click(&mut d, &mut app, "head");
    assert_eq!(app.layout.focused_content(), Some(Content::Memory));
    // A view's word.
    click(&mut d, &mut app, View::Files.name());
    assert_eq!(app.memory_pane.view, View::Files);
    click(&mut d, &mut app, View::Texts.name());
    assert_eq!(app.memory_pane.view, View::Texts);
    // The filter's line, its keys given away and taken back by a click.
    d.keys(&mut app, "/");
    d.keys(&mut app, "o");
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    assert!(!app.memory_pane.filtering, "the rows have the keys");
    // Its `/`, the lowest: the title bar's legend hint has one too.
    let slash = d
        .core
        .nodes()
        .into_iter()
        .filter(|n| n.text.as_deref() == Some("/"))
        .max_by(|a, b| a.rect.y.total_cmp(&b.rect.y))
        .expect("the filter's line")
        .rect;
    d.click(&mut app, slash.x + slash.w / 2.0, slash.y + slash.h / 2.0);
    d.frame(&mut app);
    assert!(app.memory_pane.filtering, "the filter has the keys again");
    d.press(&mut app, "<C-u>");
    d.key(&mut app, "escape", KeyMods::default());
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    // The second row, put after the caret's line in the editor.
    let rows: Vec<_> = {
        let mut rows: Vec<_> = d
            .core
            .nodes()
            .into_iter()
            .filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("moment ")))
            .collect();
        rows.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y));
        rows
    };
    assert_eq!(rows.len(), 2, "the two texts");
    let want = match app.memory_pane.rows()[1] {
        Row::Text(t) => app.ed.memory.moments()[t].text.clone(),
        _ => unreachable!("a text"),
    };
    let second = rows[1].rect;
    d.click(&mut app, second.x + 20.0, second.y + second.h / 2.0);
    d.frame(&mut app);
    assert_eq!(
        app.layout.focused(),
        editor,
        "the put's pane takes the keys"
    );
    assert_eq!(text_of(&app), format!("one\ntwo\n{want}three\n"));
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `dwell` is seconds, and a fraction of one is the memory's own way of
/// saying it (`kawoosh.memory` gives it back so): `remember` keeps it to
/// the millisecond, where an integer read refused `1.5` (mlua 0.12.2).
#[test]
fn a_remembered_dwell_takes_a_fraction_of_a_second() {
    let dir = tmp("dwell-fraction");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "aaa\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    lua(
        &mut app,
        r#"kawoosh.remember { kind = "note", subject = "s", signals = { visits = 1, dwell = 1.5 } }"#,
    );
    d.frame(&mut app);
    app.flush_moments();
    let row = app
        .store
        .as_ref()
        .unwrap()
        .moment(&MomentKey::new("note", "s", ""))
        .expect("remembered");
    assert_eq!(row.dwell_ms, 1500);
    std::fs::remove_dir_all(&dir).ok();
}

/// The pane's lines that are not rows — the filter's line, a text's
/// own lines under the list — keep their ground under the pointer,
/// over their words as much as between them, while a row lights. kui
/// alpha.67 lights a `hover_bg` over the node's children too (its
/// F190), so a transparent one there would wash the filter's strip
/// and the second line's stripe out whole.
#[test]
fn the_pane_s_still_lines_keep_their_ground_under_the_pointer() {
    let mut d = Drive::new(1600.0, 600.0);
    let mut app = Kawoosh::new("t", "one\ntwo\nthree\n");
    d.frame(&mut app);
    d.keys(&mut app, "yj");
    d.keys(&mut app, " mm");
    d.keys(&mut app, "/");
    d.land(&mut app);
    assert!(app.memory_pane.filtering);
    // A node's ground as drawn, the pointer at the middle of `over`.
    let hover = |d: &mut Drive, app: &mut Kawoosh, over: kui_native::Rect| {
        d.input(
            app,
            kui_native::InputEvent::CursorMoved(kui_native::Vec2::new(
                over.x + over.w / 2.0,
                over.y + over.h / 2.0,
            )),
        );
        // The hover is known after the frame that lays it out.
        d.frame(app);
        d.frame(app);
    };
    let node = |d: &Drive, key| {
        d.core
            .nodes()
            .into_iter()
            .find(|n| n.key == key)
            .expect("the node, still drawn")
    };
    let lowest_text = |d: &Drive, text: &str| {
        d.core
            .nodes()
            .into_iter()
            .filter(|n| n.text.as_deref() == Some(text))
            .max_by(|a, b| a.rect.y.total_cmp(&b.rect.y))
            .unwrap_or_else(|| panic!("no {text} drawn: {:?}", texts(d)))
    };
    // The line a text sits on: its nearest ancestor as wide as the pane.
    let line_of = |d: &Drive, n: &kui_native::NodeInfo| {
        let pane = d
            .core
            .nodes()
            .into_iter()
            .find(|n| n.label.as_deref() == Some("memory"))
            .expect("the memory pane")
            .rect
            .w;
        let mut at = n.clone();
        while let Some(p) = at.parent {
            at = node(d, p);
            if at.rect.w >= pane {
                return at;
            }
        }
        panic!("no line under {:?}", n.text)
    };
    // Away from every line first, then over the `/` and over the line.
    let away = kui_native::Rect {
        x: 1599.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    hover(&mut d, &mut app, away);
    let filter = line_of(&d, &lowest_text(&d, "/"));
    assert!(
        filter.bg.a > 0.0,
        "the filter's strip while it has the keys"
    );
    let slash = lowest_text(&d, "/").rect;
    hover(&mut d, &mut app, slash);
    assert_eq!(node(&d, filter.key).bg, filter.bg, "over the `/`");
    hover(&mut d, &mut app, filter.rect);
    assert_eq!(node(&d, filter.key).bg, filter.bg, "over the line");
    // The text's second line, striped, over its words.
    d.key(&mut app, "escape", KeyMods::default());
    d.frame(&mut app);
    hover(&mut d, &mut app, away);
    let two = lowest_text(&d, "two");
    let second = line_of(&d, &two);
    assert!(second.bg.a > 0.0, "the second line's stripe");
    hover(&mut d, &mut app, two.rect);
    assert_eq!(node(&d, second.key).bg, second.bg, "over `two`");
    // A row lights, the hover itself working here.
    let row = d
        .core
        .nodes()
        .into_iter()
        .find(|n| n.label.as_deref().is_some_and(|l| l.starts_with("moment ")))
        .expect("the text's row");
    hover(&mut d, &mut app, away);
    let calm = node(&d, row.key).bg;
    hover(&mut d, &mut app, row.rect);
    assert_ne!(node(&d, row.key).bg, calm, "a hovered row lights");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

/// `:syntax` is remembered (memory.md, "Syntax"): a file the languages
/// know given another language keeps it by its path, a kind they do
/// not know (`*.kwx`) keeps it for every file of the kind — the open
/// ones still unread read so at once — both across a launch, held past
/// `memory.keep_days`; a file given back what the languages say, or a
/// kind given back `text`, is forgotten.
#[test]
fn a_syntax_given_is_remembered_for_the_file_or_its_kind() {
    let dir = tmp("syntax");
    let db = dir.join("state.db");
    let a = dir.join("a.rs");
    let b = dir.join("b.kwx");
    let c = dir.join("c.kwx");
    let e = dir.join("e.kwx");
    let start = dir.join("start.txt");
    let gone = dir.join("gone.rs");
    std::fs::write(&a, "fn main() {}\n").unwrap();
    std::fs::write(&gone, "fn main() {}\n").unwrap();
    for p in [&b, &c, &e] {
        std::fs::write(p, "fn x() {}\n").unwrap();
    }
    std::fs::write(&start, "start\n").unwrap();
    let file = |p: &std::path::Path| MomentKey::new("syntax", &p.display().to_string(), "");
    let kind = MomentKey::new("syntax", "*.kwx", "");
    let language = |app: &Kawoosh| -> String {
        app.ed
            .buffer_of(app.focused_view().unwrap())
            .language
            .to_string()
    };
    let (mut d, mut app) = launch(&db, &start);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    app.open(&a);
    d.frame(&mut app);
    assert_eq!(language(&app), "rust");
    ex(&mut d, &mut app, "syntax markdown");
    assert_eq!(app.ed.message, "syntax markdown");
    let row = store.moment(&file(&a)).expect("written at once");
    assert!(
        row.meta.contains("\"language\":\"markdown\""),
        "{}",
        row.meta
    );
    app.open(&gone);
    d.frame(&mut app);
    ex(&mut d, &mut app, "syntax markdown");
    assert!(store.moment(&file(&gone)).is_some());
    // Two files of a kind nobody knows: the one given a language gives
    // it to the other, and the kind is remembered, not the file.
    app.open(&b);
    d.frame(&mut app);
    app.open(&c);
    d.frame(&mut app);
    assert_eq!(language(&app), "text");
    ex(&mut d, &mut app, "setf rs");
    assert_eq!(
        app.ed.message,
        "syntax rust, and 1 more open file of its kind"
    );
    let b_id = app.ed.buffer_at(&b).unwrap();
    assert_eq!(&*app.ed.buffers[b_id].language, "rust");
    assert!(store.moment(&kind).is_some());
    assert!(
        store.moment(&file(&c)).is_none(),
        "the kind's, not the file's"
    );
    // Held: a year unattended, and the launch's sweep keeps both — but
    // not a file deleted since, which ages out as any row.
    let old = kawoosh_systems::store::now() - 365 * 86_400;
    store.set_moment_last(&file(&a), old).unwrap();
    store.set_moment_last(&kind, old).unwrap();
    store.set_moment_last(&file(&gone), old).unwrap();
    ex(&mut d, &mut app, "qa!");
    d.frame(&mut app);
    drop(app);
    drop(store);
    std::fs::remove_file(&gone).unwrap();

    let (mut d, mut app) = launch(&db, &start);
    d.frame(&mut app);
    let store = app.store.clone().unwrap();
    app.open(&a);
    d.frame(&mut app);
    assert_eq!(language(&app), "markdown", "the file's, across a launch");
    assert!(store.moment(&file(&a)).is_some() && store.moment(&kind).is_some());
    assert!(store.moment(&file(&gone)).is_none(), "its file is gone");
    app.open(&e);
    d.frame(&mut app);
    assert_eq!(
        language(&app),
        "rust",
        "the kind's, for a file never given it"
    );
    // The pane lists them among every kind.
    ex(&mut d, &mut app, "memory all");
    let t = texts(&d);
    assert!(t.iter().any(|s| s == "*.kwx"), "{t:?}");
    assert!(t.iter().any(|s| s == "as rust"), "{t:?}");
    // Given back what the languages say, the file is forgotten; the
    // kind given `text` is too.
    app.open(&a);
    d.frame(&mut app);
    ex(&mut d, &mut app, "syntax rust");
    assert!(store.moment(&file(&a)).is_none());
    app.open(&e);
    d.frame(&mut app);
    ex(&mut d, &mut app, "syntax text");
    assert!(store.moment(&kind).is_none());
    app.open(&b);
    d.frame(&mut app);
    assert_eq!(
        language(&app),
        "text",
        "the kind forgotten, a file of it opens unread"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn private_and_concealed_patterns_do_not_reach_either_history() {
    let dir = tmp("private-prompts");
    let db = dir.join("state.db");
    let a = dir.join("a.txt");
    std::fs::write(&a, "sample\n").unwrap();
    let (mut d, mut app) = launch(&db, &a);
    d.frame(&mut app);
    d.press(&mut app, "V<Space>vbp");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "concealed[".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    assert_eq!(app.ed.prompt_text().as_deref(), Some("concealed["));
    d.press(&mut app, "<CR><BS><CR><Esc><Esc>");
    let v = app.focused_view().unwrap();
    let id = app.ed.views[v].buffer;
    app.ed.buffers[id].private = true;
    d.press(&mut app, "gg0yiw/private-marker<CR>");
    app.ed.buffers[id].private = false;
    d.press(&mut app, "V<Space>vbp<Esc>p<CR><CR><Esc>");
    assert!(
        app.ed.search_history.is_empty(),
        "{:?}",
        app.ed.search_history
    );
    app.flush_moments();
    drop(app);
    let (_, app) = launch(&db, &a);
    assert!(
        app.ed.search_history.is_empty(),
        "{:?}",
        app.ed.search_history
    );
    assert!(
        app.store
            .as_ref()
            .unwrap()
            .moments(&kawoosh_systems::store::MomentQuery {
                kind: Some("search"),
                ..Default::default()
            })
            .is_empty()
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn concealed_search_cannot_be_replayed_into_history() {
    let dir = tmp("private-macro");
    let db = dir.join("state.db");
    let file = dir.join("sample");
    std::fs::write(&file, "abc").unwrap();
    let (mut d, mut app) = launch(&db, &file);
    d.frame(&mut app);
    d.press(&mut app, "qalq0qa/");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "hidden-test-marker".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    assert_eq!(app.ed.prompt_text().as_deref(), Some("hidden-test-marker"));
    assert!(!texts(&d).iter().any(|t| t.contains("q to stop")));
    d.press(&mut app, "q");
    assert_eq!(app.ed.prompt_text().as_deref(), Some("hidden-test-markerq"));
    d.press(&mut app, "<BS><CR>");
    assert!(app.ed.repeat.discarding());
    d.frame(&mut app);
    assert!(
        texts(&d).iter().any(|t| t == "Private · q to stop"),
        "{:?}",
        texts(&d)
    );
    app.ed
        .keymap
        .bind(kawoosh_editor::Mode::Normal, "q", "delete char");
    d.frame(&mut app);
    assert!(!texts(&d).iter().any(|t| t.contains("q to stop")));
    app.ed
        .keymap
        .bind(kawoosh_editor::Mode::Normal, "q", "macro record");
    d.press(&mut app, "q0@a");
    assert_eq!(
        app.ed.views[app.focused_view().unwrap()]
            .sels
            .primary()
            .head,
        1,
        "the old recording survives"
    );
    assert!(app.ed.search_history.is_empty());
    app.flush_moments();
    drop(app);
    let (_, app) = launch(&db, &file);
    assert!(app.ed.search_history.is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn paste_reaches_the_memory_filter_that_requested_it() {
    let mut app = Kawoosh::new("t", "a");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":memory<CR>/");
    d.frame(&mut app);
    d.press(&mut app, "m<C-S-v>");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "foo".into(),
            marks: Default::default(),
        },
    );
    d.frame(&mut app);
    assert_eq!(app.memory_filter_text(), "mfoo");
    app.menu_edit("paste");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "bar".into(),
            marks: Default::default(),
        },
    );
    d.frame(&mut app);
    assert_eq!(app.memory_filter_text(), "mfoobar");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "demo_marker_42".into(),
            marks: kui_native::ClipboardMarks::SECRET,
        },
    );
    d.frame(&mut app);
    assert_eq!(app.memory_filter_text(), "mfoobardemo_marker_42");
    assert!(!texts(&d).iter().any(|t| t.contains("demo_marker_42")));
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert!(!texts(&d).iter().any(|t| t.contains("demo_marker_42")));
}

#[test]
fn memory_filter_command_preserves_concealed_prompt_input() {
    let mut app = Kawoosh::new("t", "one\ntwo\n");
    let mut d = Drive::new(1000., 600.);
    d.frame(&mut app);
    d.press(&mut app, "yy:memory<CR>");
    d.frame(&mut app);
    d.press(&mut app, ":memory filter ");
    let field = app.ed.prompt_view().unwrap();
    app.ed.paste_text_marked(field, "demo_marker_42", true);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.memory_filter_text(), "demo_marker_42");
    assert!(!texts(&d).iter().any(|s| s.contains("demo_marker_42")));
}

#[test]
fn reseeding_the_memory_filter_cancels_its_outstanding_paste() {
    let mut app = Kawoosh::new("t", "a");
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    d.press(&mut app, ":memory<CR>/");
    d.frame(&mut app);
    d.press(&mut app, "old<C-S-v>");
    d.frame(&mut app);
    assert!(d.core.awaiting_paste());
    d.press(&mut app, "<CR>:memory filter new<CR>");
    d.frame(&mut app);
    assert_eq!(app.memory_filter_text(), "new");
    d.input(
        &mut app,
        kui_native::InputEvent::Paste {
            text: "X".into(),
            marks: Default::default(),
        },
    );
    d.frame(&mut app);
    assert_eq!(app.memory_filter_text(), "new");
}
