//! Jumps (docs/design/jumps.md): a big move — another buffer, a screen
//! or more away — or a move declared a jump puts the place left on the
//! tab's list; `<C-o>` goes back along it into the pane each place was
//! left in, `<C-i>` forward, in browser order.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kawoosh::jumps::JumpKey::{Active, Alternate, Present};
use kawoosh::memory::Row;
use kawoosh_editor::{Mode, Selection, Selections};
use kui_native::KeyMods;

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kawoosh-jumps-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    kawoosh_systems::fs::canonicalize(&dir).unwrap()
}

/// `n` numbered lines.
fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

/// A window on `a.txt` (300 lines) with `b.txt` (300 lines) beside it
/// on disk.
fn launch(tag: &str) -> (Drive, Kawoosh, std::path::PathBuf) {
    let dir = tmp(tag);
    std::fs::write(dir.join("a.txt"), lines(300)).unwrap();
    std::fs::write(dir.join("b.txt"), lines(300)).unwrap();
    std::fs::write(dir.join("short.txt"), lines(10)).unwrap();
    let mut d = Drive::new(1000.0, 600.0);
    let mut app = Kawoosh::from_file(&dir.join("a.txt"));
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    d.extension("lua", ext).unwrap();
    app.set_cwd(&dir);
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    (d, app, dir)
}

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
    d.frame(app);
}

/// The caret: its buffer's name and line from 0.
fn caret(app: &Kawoosh) -> (String, usize) {
    let v = app.focused_view().unwrap();
    let b = app.ed.buffer_of(v);
    (
        b.name.clone(),
        b.line_of(app.ed.views[v].sels.primary().head),
    )
}

/// The list's places as `name:line`, oldest first.
fn list(app: &Kawoosh) -> Vec<String> {
    app.jumps()
        .list
        .iter()
        .map(|j| {
            let name = j
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("{name}:{}", j.line)
        })
        .collect()
}

#[test]
fn a_move_of_a_screen_or_more_is_a_jump_and_a_step_is_not() {
    let (mut d, mut app, _dir) = launch("far");
    let rows = app.ed.views[app.focused_view().unwrap()].rows;
    assert!(rows > 5 && rows < 100, "rows {rows}");
    // Steps, a half page and a page are no jumps, one key at a time.
    d.press(&mut app, "jjj");
    d.press(&mut app, "<C-d>");
    d.press(&mut app, "<C-f>");
    d.press(&mut app, "<C-f>");
    d.frame(&mut app);
    assert!(list(&app).is_empty(), "{:?}", list(&app));
    let at = caret(&app).1;
    // A count that carries the caret past a screen is one.
    d.press(&mut app, &format!("{}j", rows + 5));
    d.frame(&mut app);
    assert_eq!(list(&app), vec![format!("a.txt:{at}")]);
    assert_eq!(caret(&app).1, at + rows + 5);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), at));
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), at + rows + 5));
    d.press(&mut app, "<C-i>");
    assert_eq!(app.ed.message, "at the newest jump");
}

#[test]
fn a_declared_jump_counts_on_one_screen() {
    let (mut d, mut app, dir) = launch("short");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("short.txt").display()),
    );
    // Opening it was a jump from a.txt.
    assert_eq!(list(&app), vec!["a.txt:0"]);
    d.press(&mut app, "5j");
    d.press(&mut app, "G");
    d.frame(&mut app);
    // The last line: the empty one after the last newline.
    assert_eq!(caret(&app), ("short.txt".into(), 10));
    assert_eq!(list(&app), vec!["a.txt:0", "short.txt:5"]);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("short.txt".into(), 5));
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 0));
    d.press(&mut app, "<C-o>");
    assert_eq!(app.ed.message, "at the oldest jump");
    d.press(&mut app, "2<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("short.txt".into(), 10));
}

#[test]
fn an_edit_that_carries_the_caret_is_no_jump() {
    let (mut d, mut app, _dir) = launch("edit");
    d.press(&mut app, "ix<Esc>");
    for _ in 0..6 {
        d.press(&mut app, "<C-f>");
    }
    d.frame(&mut app);
    let rows = app.ed.views[app.focused_view().unwrap()].rows;
    assert!(caret(&app).1 > 2 * rows);
    // The undo carries the caret back to its change: no jump.
    d.press(&mut app, "u");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    // Nor is a line typed at a time.
    d.press(&mut app, "o");
    for _ in 0..(rows + 5) {
        d.press(&mut app, "<CR>");
    }
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert!(list(&app).is_empty(), "{:?}", list(&app));
}

#[test]
fn the_search_is_judged_once_when_its_prompt_closes() {
    let (mut d, mut app, _dir) = launch("search");
    // Its preview walks the caret per key; `<Esc>` puts it back.
    d.press(&mut app, "/line 25");
    d.press(&mut app, "<Esc><Esc>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    assert!(list(&app).is_empty(), "{:?}", list(&app));
    // Submitted, one jump, however near.
    d.press(&mut app, "/line 3<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 3);
    assert_eq!(list(&app), vec!["a.txt:0"]);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
}

#[test]
fn another_buffer_is_a_jump_and_back_is_that_buffer() {
    let (mut d, mut app, dir) = launch("other");
    d.press(&mut app, "3j");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    ex(&mut d, &mut app, "120");
    assert_eq!(caret(&app), ("b.txt".into(), 119));
    assert_eq!(list(&app), vec!["a.txt:3", "b.txt:0"]);
    d.press(&mut app, "2<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 3));
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("b.txt".into(), 0));
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("b.txt".into(), 119));
}

#[test]
fn a_closed_file_opens_again_at_its_place() {
    let (mut d, mut app, dir) = launch("closed");
    d.press(&mut app, "7j");
    let a = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    app.ed.remove_buffer(a);
    d.frame(&mut app);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 7));
}

/// A file past `ASYNC_OPEN_BYTES` opens on the io thread (here forced
/// on a small one): the caret goes to the place once the text lands,
/// and the landing is no jump that cuts `<C-i>` off.
#[test]
fn a_file_still_arriving_is_gone_to_once_it_lands() {
    let (mut d, mut app, dir) = launch("arriving");
    d.press(&mut app, "7j");
    let a = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    app.ed.remove_buffer(a);
    d.frame(&mut app);
    let file = dir.join("a.txt");
    let len = std::fs::metadata(&file).unwrap().len() as usize;
    app.open_on_io_thread(&file, len);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 7));
    assert_eq!(list(&app), vec!["a.txt:7", "b.txt:0"]);
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("b.txt".into(), 0));
}

/// A terminal's `path:line:col` into a file still arriving lands at its
/// line once the text has, as a jump to one does — not at the top.
#[test]
fn a_link_into_a_file_still_arriving_lands_at_its_line() {
    let (mut d, mut app, dir) = launch("link-arriving");
    let a = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    app.ed.remove_buffer(a);
    d.frame(&mut app);
    let file = dir.join("a.txt");
    let len = std::fs::metadata(&file).unwrap().len() as usize;
    app.open_on_io_thread(&file, len);
    app.open_in_editor(&file, Some(8), Some(1));
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 7));
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("b.txt".into(), 0), "the link a jump");
}

#[test]
fn a_file_deleted_since_is_stepped_over() {
    let (mut d, mut app, dir) = launch("deleted");
    ex(&mut d, &mut app, "100");
    let a = app.ed.views[app.focused_view().unwrap()].buffer;
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    app.ed.remove_buffer(a);
    std::fs::remove_file(dir.join("a.txt")).unwrap();
    d.frame(&mut app);
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:99"]);
    // Not an empty new a.txt: both its places are dead.
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(app.ed.message, "at the oldest jump");
    assert_eq!(caret(&app), ("b.txt".into(), 0));
    assert!(app.ed.buffer_at(&dir.join("a.txt")).is_none());
}

#[test]
fn going_back_and_jumping_again_keeps_forward_on_the_active_route() {
    let (mut d, mut app, _dir) = launch("stack");
    ex(&mut d, &mut app, "100");
    ex(&mut d, &mut app, "200");
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:99"]);
    d.press(&mut app, "<C-o>");
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:99", "a.txt:199"]);
    ex(&mut d, &mut app, "250");
    // The old route is off the active list. Its fork at line 0 appears once.
    assert_eq!(list(&app), vec!["a.txt:0"]);
    d.press(&mut app, "<C-i>");
    assert_eq!(
        app.ed.message,
        "at the newest jump · :jumps shows the other route"
    );
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:249"]);
    d.press(&mut app, "2<C-i>");
    assert!(!app.ed.message.contains(":jumps"), "a forward stop remains");
    d.press(&mut app, "<C-i>");
    assert_eq!(caret(&app).1, 249);
    d.press(&mut app, "<C-i>");
    assert!(app.ed.message.contains(":jumps"));
}

#[test]
fn a_closed_alternate_does_not_advertise_a_fork() {
    let (mut d, mut app, dir) = launch("closed-fork-hint");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    let b = app.ed.views[app.focused_view().unwrap()].buffer;
    d.press(&mut app, "<C-o>");
    ex(&mut d, &mut app, "100");
    assert!(app.jumps().has_fork());
    app.ed.remove_buffer(b);
    d.press(&mut app, "<C-i>");
    assert_eq!(app.ed.message, "at the newest jump");
}

const DELAYS: &str = "25 a\n25 b\n25 c\n25 d\n25 e\n25 f\n";

/// Both leads go from a.txt into the same buffer. Choose alternate
/// occurrences with the ordinary selection commands on each visit.
fn fork(tag: &str) -> (Drive, Kawoosh) {
    let (mut d, mut app, dir) = launch(tag);
    let file = dir.join("delays.txt");
    std::fs::write(&file, DELAYS).unwrap();
    let open = format!("e {}", file.display());
    ex(&mut d, &mut app, &open);
    d.press(&mut app, "<C-S-n><leader>ve)o");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].sels, retries());
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 0));
    ex(&mut d, &mut app, &open);
    d.press(&mut app, "<Esc><Esc>2k0j<C-n><C-n><C-n><leader>ve");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].sels, interface(0));
    (d, app)
}

fn retries() -> Selections {
    Selections {
        items: vec![
            Selection::new(1, 0),
            Selection::new(11, 10),
            Selection::new(21, 20),
        ],
        primary: 1,
    }
}

// Replacing 25 with 500 grows the text once before the first UI
// delay and twice before the second.
fn interface(growth: usize) -> Selections {
    Selections {
        items: vec![
            Selection::new(5 + growth, 6 + growth),
            Selection::new(15 + 2 * growth, 16 + 2 * growth),
        ],
        primary: 1,
    }
}

#[test]
fn switching_routes_restores_visual_selections_without_replaying_edits() {
    let (mut d, mut app) = fork("retry");
    let v = app.focused_view().unwrap();
    let pane = app.layout.focused();
    ex(&mut d, &mut app, "jumps");
    // Present, alternate, shared origin. Previewing leaves the editor alone.
    let rows: Vec<_> = app
        .memory_pane
        .rows()
        .iter()
        .map(|row| {
            let Row::Jump { key, jump, text } = row else {
                panic!("expected a jump");
            };
            (*key, jump.selection_count(), text.trim())
        })
        .collect();
    assert_eq!(
        rows,
        [
            (Present, 2, "25 d"),
            (Alternate(0), 3, "25 c"),
            (Active(0), 1, "line 0"),
        ]
    );
    d.press(&mut app, "j");
    d.frame(&mut app);
    assert_eq!(
        d.texts_under("preview"),
        ["1", "25 a", "• 3", "25 c", "5", "25 e"]
    );
    assert_eq!(app.ed.views[v].sels, interface(0));
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert!(d.texts_under("preview").is_empty());
    assert_eq!(app.layout.focused(), pane);
    assert_eq!(app.ed.views[v].sels, interface(0));
    assert_eq!(app.ed.mode(v), Mode::Visual);

    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), pane);
    assert_eq!(app.ed.views[v].sels, retries());
    assert_eq!(app.ed.mode(v), Mode::Visual);
    d.press(&mut app, "c500<Esc>");
    d.frame(&mut app);
    let edited = "500 a\n25 b\n500 c\n25 d\n500 e\n25 f\n";
    assert_eq!(app.ed.buffer_of(v).text(), edited);

    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].sels, interface(1));
    assert_eq!(app.ed.mode(v), Mode::Visual);
    assert_eq!(app.ed.buffer_of(v).text(), edited);
    d.press(&mut app, "<Esc>u");
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(v).text(), DELAYS);
}

#[test]
fn opening_an_alternate_in_a_tab_shares_edits_but_keeps_both_selections() {
    let (mut d, mut app) = fork("fork-tab");
    let source = app.focused_view().unwrap();
    let history = app.jumps().clone();
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    assert_eq!(app.layout.tabs[0].jumps, history);
    let sibling = app.focused_view().unwrap();
    assert_ne!(source, sibling);
    assert_eq!(app.ed.views[source].buffer, app.ed.views[sibling].buffer);
    assert_eq!(app.ed.views[source].sels, interface(0));
    assert_eq!(app.ed.views[sibling].sels, retries());
    assert_eq!(app.ed.mode(sibling), Mode::Visual);
    assert_eq!(list(&app), ["a.txt:0", "delays.txt:2"]);
    assert!(app.jumps().list.iter().all(|j| j.view == Some(sibling)));
    d.press(&mut app, "<C-o><C-i>c500<Esc><C-Tab>");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(source));
    assert_eq!(app.ed.mode(source), Mode::Visual);
    assert_eq!(app.ed.views[source].sels, interface(1));
    assert_eq!(
        app.ed.buffer_of(source).text(),
        "500 a\n25 b\n500 c\n25 d\n500 e\n25 f\n"
    );
}

#[test]
fn a_new_fork_in_the_source_leaves_the_siblings_full_route_intact() {
    let (mut d, mut app, _) = launch("fork-middle");
    d.press(&mut app, "100G200G2<C-o>250G");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 1, "the present is not an alternate");
    d.press(&mut app, "2j<C-t>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 99);
    assert_eq!(list(&app), ["a.txt:0", "a.txt:99", "a.txt:199"]);
    assert_eq!(app.jumps().at, 1);
    d.press(&mut app, "gT<C-o>275G");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 274);
    assert!(app.jumps().has_fork());
    d.press(&mut app, "gt<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 199);
    d.press(&mut app, "2<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
}

#[test]
fn closing_the_source_keeps_the_siblings_unvisited_selections() {
    let (mut d, mut app, dir) = launch("fork-close");
    d.press(&mut app, "100G");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    let source = app.focused_view().unwrap();
    let file = app.ed.views[source].buffer;
    d.press(&mut app, "ve2<C-o>250G");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "2j<C-t>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 99));
    d.press(&mut app, "gT");
    ex(&mut d, &mut app, "tab close");
    assert_eq!(app.layout.tabs.len(), 1);
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].buffer, file);
    assert_eq!(app.ed.mode(v), Mode::Visual);
    assert_eq!(
        app.ed.views[v].sels,
        Selections::single(Selection::new(0, 3))
    );
}

#[test]
fn opening_a_filtered_alternate_in_a_tab_honors_stale_ranges() {
    let (mut d, mut app) = fork("fork-filter");
    d.press(&mut app, "<Esc><Esc>j0lr9");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "/alternate<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    assert_eq!(caret(&app), ("delays.txt".into(), 2));
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.mode(v), Mode::Normal);
    assert_eq!(
        app.ed.views[v].sels,
        Selections::single(Selection::point(10))
    );
    assert!(app.ed.message.contains("rebuild 3"), "{}", app.ed.message);
}

#[test]
fn changing_one_retry_allows_only_a_location_jump() {
    let (mut d, mut app) = fork("overlap");
    let v = app.focused_view().unwrap();
    // The second digit of the third retry was selected, even though
    // the reversed selection's head was on the first digit.
    d.press(&mut app, "<Esc><Esc>j0lr9");
    d.frame(&mut app);
    let edited = "25 a\n25 b\n25 c\n25 d\n29 e\n25 f\n";
    assert_eq!(app.ed.buffer_of(v).text(), edited);
    ex(&mut d, &mut app, "jumps");
    let Row::Jump {
        key: Alternate(0),
        jump,
        ..
    } = &app.memory_pane.rows()[1]
    else {
        panic!("expected the retry route");
    };
    assert!(jump.stale());
    assert_eq!(jump.selection_count(), 3);
    assert!(jump.selections().is_none());
    d.press(&mut app, "j");
    d.frame(&mut app);
    let preview = d.texts_under("memory").join(" ");
    assert!(
        preview.contains("Location only · rebuild 3 selections · check #3 (near L5)"),
        "{preview}"
    );
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("delays.txt".into(), 2));
    assert_eq!(app.ed.mode(v), Mode::Normal);
    assert_eq!(
        app.ed.views[v].sels,
        Selections::single(Selection::point(10))
    );
    assert!(app.ed.message.contains("rebuild 3"), "{}", app.ed.message);
    assert_eq!(app.ed.buffer_of(v).text(), edited);
}

#[test]
fn a_place_on_a_line_already_listed_moves_to_the_end() {
    let (mut d, mut app, _dir) = launch("dedupe");
    ex(&mut d, &mut app, "100");
    d.press(&mut app, "gg");
    ex(&mut d, &mut app, "100");
    d.frame(&mut app);
    assert_eq!(list(&app), vec!["a.txt:99", "a.txt:0"]);
}

#[test]
fn a_place_is_carried_through_the_edits_above_it() {
    let (mut d, mut app, _dir) = launch("carry");
    ex(&mut d, &mut app, "50");
    ex(&mut d, &mut app, "150");
    // Five lines put above line 49.
    d.press(&mut app, "gg");
    d.press(&mut app, "Oa<CR>b<CR>c<CR>d<CR>e<Esc>");
    d.frame(&mut app);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    // `gg` left line 149, now 154; `:150` line 49, now 54.
    assert_eq!(caret(&app).1, 154);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 54);
}

#[test]
fn back_goes_into_the_pane_the_place_was_left_in() {
    let (mut d, mut app, dir) = launch("panes");
    let left = app.layout.focused();
    // A split is a launcher; a file fills it.
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    let right = app.layout.focused();
    assert_ne!(left, right);
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("a.txt").display()),
    );
    assert_eq!(list(&app), vec!["b.txt:0"]);
    d.press(&mut app, "<C-w>h");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), left);
    // A pane gaining the keyboard is no jump.
    assert_eq!(list(&app), vec!["b.txt:0"]);
    ex(&mut d, &mut app, "100");
    assert_eq!(list(&app), vec!["b.txt:0", "a.txt:0"]);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), left);
    assert_eq!(caret(&app), ("a.txt".into(), 0));
    // The right pane's place: there, and back to b.txt in it.
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), right);
    assert_eq!(caret(&app), ("b.txt".into(), 0));
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), left);
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 99));
}

#[test]
fn a_tab_has_its_own_list() {
    let (mut d, mut app, dir) = launch("tabs");
    ex(&mut d, &mut app, "100");
    assert_eq!(list(&app), vec!["a.txt:0"]);
    d.press(&mut app, "<C-w>t");
    d.frame(&mut app);
    assert!(list(&app).is_empty(), "{:?}", list(&app));
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    ex(&mut d, &mut app, "200");
    d.press(&mut app, "gt");
    d.frame(&mut app);
    assert_eq!(list(&app), vec!["a.txt:0"]);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 0));
}

#[test]
fn a_mark_is_a_jump_however_near() {
    let (mut d, mut app, _dir) = launch("mark");
    d.press(&mut app, "2j");
    d.press(&mut app, "ma");
    d.press(&mut app, "5j");
    d.press(&mut app, "'a");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 2);
    assert_eq!(list(&app), vec!["a.txt:7"]);
}

#[test]
fn the_memory_pane_lists_the_tabs_jumps_and_goes_to_one() {
    let (mut d, mut app, dir) = launch("pane");
    ex(&mut d, &mut app, "100");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    ex(&mut d, &mut app, "50");
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:99", "b.txt:0"]);
    d.press(&mut app, "<leader>mj");
    d.frame(&mut app);
    let rows: Vec<(usize, usize)> = app
        .memory_pane
        .rows()
        .iter()
        .filter_map(|r| match r {
            Row::Jump {
                key: Active(index),
                jump,
                ..
            } => Some((*index, jump.line)),
            _ => None,
        })
        .collect();
    // Newest first.
    assert_eq!(rows, vec![(2, 0), (1, 99), (0, 0)]);
    // The second row: a.txt's line 99, in the pane the memory came
    // from; the present kept, so `<C-i>` comes back to it.
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("a.txt".into(), 99));
    assert_eq!(
        list(&app),
        vec!["a.txt:0", "a.txt:99", "b.txt:0", "b.txt:49"]
    );
    assert_eq!(app.jumps().at, 1);
    d.press(&mut app, "2<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app), ("b.txt".into(), 49));
    // `x` drops a row.
    d.press(&mut app, "<leader>mj");
    d.frame(&mut app);
    d.press(&mut app, "x");
    d.frame(&mut app);
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:99", "b.txt:0"]);
}

#[test]
fn lua_reads_the_list_and_declares_its_own_jumps() {
    let (mut d, mut app, _dir) = launch("lua");
    app.run_lua_source(
        "t",
        r#"
        kawoosh.command("down3", function()
          kawoosh.buf.set_cursor(21)
        end, { jump = true })
        kawoosh.command("down5", function()
          kawoosh.buf.set_cursor(35, nil, { jump = true })
        end)
        kawoosh.command("show jumps", function()
          local parts = {}
          for _, j in ipairs(kawoosh.memory { jumps = true }) do
            parts[#parts + 1] = j.path:match("[^/\\]+$") .. ":" .. j.line .. ":" .. j.col
              .. (j.current and "*" or "") .. (j.buffer and "" or "?")
          end
          kawoosh.echo(table.concat(parts, " "))
        end)
        "#,
    );
    d.frame(&mut app);
    ex(&mut d, &mut app, "down3");
    assert_eq!(caret(&app).1, 3);
    ex(&mut d, &mut app, "down5");
    assert_eq!(caret(&app).1, 5);
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:3"]);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    ex(&mut d, &mut app, "show jumps");
    assert_eq!(app.ed.message, "a.txt:6:1 a.txt:4:1* a.txt:1:1");
}

#[test]
fn a_session_keeps_each_tabs_list() {
    let (mut d, mut app, dir) = launch("session");
    ex(&mut d, &mut app, "100");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    let data = app.session_data();
    let json = serde_json::to_string(&data).unwrap();
    let data: kawoosh::session::SessionData = serde_json::from_str(&json).unwrap();
    let (mut d2, mut app2, _dir2) = launch("session2");
    assert!(app2.restore_session_data(&data));
    d2.frame(&mut app2);
    app2.wait_for_open();
    d2.frame(&mut app2);
    assert_eq!(list(&app2), vec!["a.txt:0", "a.txt:99", "b.txt:0"]);
    assert_eq!(app2.jumps().at, 1);
    d2.press(&mut app2, "<C-o>");
    d2.frame(&mut app2);
    assert_eq!(caret(&app2), ("a.txt".into(), 0));
    d2.press(&mut app2, "2<C-i>");
    d2.frame(&mut app2);
    app2.wait_for_open();
    d2.frame(&mut app2);
    assert_eq!(caret(&app2), ("b.txt".into(), 0));
    drop(d);
}

#[test]
fn the_node_around_is_a_jump_each_press() {
    let dir = tmp("node");
    let file = dir.join("u.rs");
    let src = "fn main() {\n    let x = f(1, 2);\n}\n";
    std::fs::write(&file, src).unwrap();
    let mut app = Kawoosh::from_file(&file);
    let mut d = Drive::new(900.0, 500.0);
    d.frame(&mut app);
    app.wait_for_syntax();
    d.frame(&mut app);
    let head = |app: &Kawoosh| {
        let v = app.focused_view().unwrap();
        app.ed.views[v].sels.primary().head
    };
    let at = |s: &str| src.find(s).unwrap();
    d.press(&mut app, "jf2");
    d.press(&mut app, "<A-u>");
    d.press(&mut app, "<A-u>");
    d.frame(&mut app);
    assert_eq!(head(&app), at("f(1"));
    // Each press left a place, on one line: the list keeps the last.
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(head(&app), at("(1, 2)"));
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(head(&app), at("2)"));
    d.press(&mut app, "<C-i><C-i>");
    d.frame(&mut app);
    assert_eq!(head(&app), at("f(1"));
}

#[test]
fn either_route_keeps_its_own_back_and_forward_order() {
    let (mut d, mut app, dir) = launch("tails");
    ex(&mut d, &mut app, "100");
    ex(&mut d, &mut app, "200");
    d.press(&mut app, "2<C-o>");
    ex(&mut d, &mut app, "250");
    assert!(app.jumps().has_fork());
    let session = app.session_data();
    assert_eq!(session.tabs[0].jumps.len(), 1);
    assert_eq!(session.tabs[0].jumps[0].line, 0);
    d.press(&mut app, "<C-w>t");
    d.frame(&mut app);
    assert!(!app.jumps().has_fork());
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    d.press(&mut app, "gt");
    d.frame(&mut app);
    ex(&mut d, &mut app, "jumps");
    // Resume in the middle of the old route.
    d.press(&mut app, "jj<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 99);
    assert_eq!(list(&app), ["a.txt:0", "a.txt:99", "a.txt:199"]);
    d.press(&mut app, "<C-o>2<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 199);
    // Fork a second time. The older 250 is gone, the new 200 can
    // be dropped without removing 100 or changing the current place.
    d.press(&mut app, "<C-o>");
    ex(&mut d, &mut app, "50");
    ex(&mut d, &mut app, "jumps");
    let rows = app.memory_pane.rows();
    assert_eq!(rows.len(), 4);
    assert!(matches!(&rows[1], Row::Jump { key: Alternate(0), jump, .. } if jump.line == 199));
    d.press(&mut app, "jx<Esc>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 49);
    assert!(!app.jumps().has_fork());
    assert_eq!(list(&app), ["a.txt:0", "a.txt:99"]);
}

#[test]
fn private_and_closed_buffers_cannot_be_resumed_as_alternates() {
    for private in [true, false] {
        let (mut d, mut app, dir) = launch(if private { "private" } else { "closed-alt" });
        ex(
            &mut d,
            &mut app,
            &format!("e {}", dir.join("b.txt").display()),
        );
        let b = app.ed.views[app.focused_view().unwrap()].buffer;
        if private {
            ex(&mut d, &mut app, "mask private on");
            assert!(app.ed.buffers[b].private);
        }
        d.press(&mut app, "ve<C-o>");
        d.frame(&mut app);
        assert_eq!(caret(&app), ("a.txt".into(), 0));
        assert_eq!(
            app.jumps().list.last().unwrap().selections().is_none(),
            private
        );
        ex(&mut d, &mut app, "100");
        if !private {
            assert!(app.jumps().has_fork());
            app.ed.remove_buffer(b);
        }
        ex(&mut d, &mut app, "jumps");
        assert!(!app.jumps().has_fork());
        assert_eq!(app.memory_pane.rows().len(), 1);
    }
}

#[test]
fn here_previews_and_keeps_the_live_primary_when_resuming() {
    let (mut d, mut app) = fork("primary");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>)");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let latest = app.ed.views[v].sels.clone();
    assert_ne!(latest.primary, retries().primary);
    ex(&mut d, &mut app, "jumps");
    let Row::Jump { jump, .. } = &app.memory_pane.rows()[0] else {
        panic!()
    };
    assert_eq!(jump.selections(), Some(&latest));
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(v));
    assert_eq!(app.ed.views[v].sels, latest);
}

#[test]
fn closing_the_current_file_keeps_a_plain_location() {
    let (mut d, mut app, dir) = launch("close-current");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    d.press(&mut app, "7j");
    ex(&mut d, &mut app, "bd");
    assert_eq!(caret(&app).0, "a.txt");
    d.press(&mut app, "<C-o>");
    app.wait_for_open();
    d.frame(&mut app);
    assert_eq!(caret(&app), ("b.txt".into(), 7));
}

#[test]
fn a_reopened_file_does_not_revive_an_alternate() {
    let (mut d, mut app, dir) = launch("reopen-alt");
    let open = format!("e {}", dir.join("b.txt").display());
    ex(&mut d, &mut app, &open);
    let b = app.ed.views[app.focused_view().unwrap()].buffer;
    d.press(&mut app, "ve<C-o>");
    app.ed.remove_buffer(b);
    ex(&mut d, &mut app, &open);
    assert!(!app.jumps().has_fork());
}

#[test]
fn dropping_the_current_jump_leaves_the_next_one_reachable() {
    let (mut d, mut app, _) = launch("gap");
    ex(&mut d, &mut app, "100");
    ex(&mut d, &mut app, "200");
    d.press(&mut app, "ve<C-o>");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "jx<Esc><C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 199);
    assert_eq!(list(&app), ["a.txt:0", "a.txt:199"]);
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Visual);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
}

#[test]
fn a_repeated_place_on_one_route_preserves_the_shared_origin() {
    let (mut d, mut app, _) = launch("shared");
    ex(&mut d, &mut app, "100");
    ex(&mut d, &mut app, "200");
    d.press(&mut app, "<C-o>gg2<C-o>");
    d.frame(&mut app);
    assert_eq!(app.jumps().at, 0);
    d.press(&mut app, "2<C-i>");
    d.frame(&mut app);
    assert_eq!(app.jumps().at, 2);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.jumps().at, 2);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 199);
    d.press(&mut app, "2<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
}

#[test]
fn submitting_a_filter_immediately_opens_the_matching_route() {
    let (mut d, mut app) = fork("filter");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "/alternate<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.views[app.focused_view().unwrap()].sels, retries());
}

#[test]
fn clicking_a_jump_closes_the_previous_insert_undo_entry() {
    let (mut d, mut app, _) = launch("click");
    ex(&mut d, &mut app, "100");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<Esc>iXYZ");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let edited = app.ed.buffer_of(v).text();
    let row = d.rect_labelled("jump 0").unwrap();
    d.click(&mut app, row.x + 15., row.y + row.h / 2.);
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    d.press(&mut app, "xu");
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(v).text(), edited);
}

#[test]
fn clicking_an_alternate_cancels_unfinished_input() {
    for key in ["d", "r"] {
        let (mut d, mut app) = fork(&format!("pending-{key}"));
        ex(&mut d, &mut app, "jumps");
        d.press(&mut app, &format!("<Esc><Esc><Esc>{key}"));
        d.frame(&mut app);
        let row = d.rect_labelled("jump alternate 0").unwrap();
        d.click(&mut app, row.x + 12., row.y + row.h / 2.);
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        assert_eq!(app.ed.views[v].sels, retries());
        d.press(&mut app, "j");
        d.frame(&mut app);
        assert_eq!(app.ed.buffer_of(v).text(), DELAYS);
    }
}

#[test]
fn drawing_jumps_during_a_search_does_not_save_the_preview() {
    let (mut d, mut app, _) = launch("prompt");
    ex(&mut d, &mut app, "100");
    d.press(&mut app, "<C-o>");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<Esc>v/line 25");
    d.frame(&mut app);
    assert_eq!(list(&app), ["a.txt:0", "a.txt:99"]);
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(list(&app), ["a.txt:0"]);
}

#[test]
fn choosing_the_oldest_shared_stop_at_capacity_preserves_its_successor() {
    let (mut d, mut app, _) = launch("capacity");
    for i in 2..=kawoosh::jumps::MAX {
        d.press(&mut app, &format!("{i}G"));
    }
    d.press(&mut app, "<C-o>201G");
    d.frame(&mut app);
    assert!(app.jumps().has_fork());
    assert_eq!(app.jumps().list.len(), kawoosh::jumps::MAX - 1);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "G<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    assert_eq!(app.jumps().list[app.jumps().at].line, 0);
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 1);
}

#[test]
fn clicking_a_route_cancels_incremental_search_before_saving_the_tip() {
    let (mut d, mut app) = fork("click-search");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<Esc>/25");
    d.frame(&mut app);
    assert!(app.ed.prompt_view().is_some());
    let row = d.rect_labelled("jump alternate 0").unwrap();
    d.click(&mut app, row.x + 12., row.y + row.h / 2.);
    d.frame(&mut app);
    assert!(app.ed.prompt_view().is_none());
    let v = app.focused_view().unwrap();
    assert_eq!(app.ed.views[v].sels, retries());
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].sels, interface(0));
}

#[test]
fn a_lost_journal_lands_at_a_grapheme_boundary() {
    let (mut d, mut app, dir) = launch("combining");
    let a = app.ed.views[app.focused_view().unwrap()].buffer;
    d.press(&mut app, "vl");
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    app.ed.buffers[a].set_text("a\u{301}b");
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    assert_eq!(
        app.ed.views[v].sels,
        Selections::single(Selection::point(0))
    );
    assert_eq!(app.ed.mode(v), Mode::Normal);
}

#[test]
fn a_closed_destination_split_uses_the_editor_that_opened_jumps() {
    let (mut d, mut app, dir) = launch("closed-split");
    let left = app.layout.focused();
    for name in ["b.txt", "a.txt"] {
        d.press(&mut app, "<C-w>v");
        d.frame(&mut app);
        ex(&mut d, &mut app, &format!("e {}", dir.join(name).display()));
    }
    ex(&mut d, &mut app, "100");
    d.press(&mut app, "ve<C-o>G");
    d.frame(&mut app);
    assert!(app.jumps().has_fork());
    d.press(&mut app, "<C-w>c");
    d.frame(&mut app);
    let middle = app.layout.focused();
    assert_ne!(middle, left);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), middle);
    assert_eq!(caret(&app), ("a.txt".into(), 99));
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Visual);
    // The active stop now belongs to the surviving pane. Dismissing
    // the selection there must survive a round trip.
    d.press(&mut app, "<Esc><C-o><C-i>");
    d.frame(&mut app);
    assert_eq!(app.ed.mode(app.focused_view().unwrap()), Mode::Normal);
}

#[test]
fn a_session_preserves_back_after_deleting_the_current_stop() {
    let (mut d, mut app, _) = launch("restart-gap");
    d.press(&mut app, "100G200G<C-o>");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "jx<Esc>");
    d.frame(&mut app);
    let json = serde_json::to_string(&app.session_data()).unwrap();
    let data = serde_json::from_str(&json).unwrap();
    let (mut d2, mut app2, _) = launch("restart-gap-b");
    assert!(app2.restore_session_data(&data));
    d2.frame(&mut app2);
    app2.wait_for_open();
    d2.frame(&mut app2);
    d2.press(&mut app2, "<C-o>");
    d2.frame(&mut app2);
    assert_eq!(caret(&app2).1, 0);
    d2.press(&mut app2, "<C-i>");
    d2.frame(&mut app2);
    assert_eq!(caret(&app2).1, 199);
    // Going forward directly from the restored gap must also work.
    assert!(app2.restore_session_data(&data));
    d2.frame(&mut app2);
    app2.wait_for_open();
    d2.frame(&mut app2);
    d2.press(&mut app2, "<C-i>");
    d2.frame(&mut app2);
    assert_eq!(caret(&app2).1, 199);
}

#[test]
fn a_split_edit_cannot_rearm_a_stale_visual_range() {
    let (mut d, mut app, dir) = launch("split-edit");
    let left = app.focused_view().unwrap();
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("a.txt").display()),
    );
    let right = app.focused_view().unwrap();
    assert_ne!(left, right);
    assert_eq!(app.ed.views[left].buffer, app.ed.views[right].buffer);
    d.press(&mut app, "<C-w>hvl");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("b.txt").display()),
    );
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    d.press(&mut app, "<C-w>llx<C-w>h");
    d.frame(&mut app);
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(
        app.ed.mode(left),
        Mode::Normal,
        "The other pane deleted part of the selection"
    );
    assert!(app.jumps().list[app.jumps().at].stale());
    // A fresh explicit selection at that stop is safe, even when
    // it has the same endpoints as the automatically carried one.
    d.press(&mut app, "0vl<C-i><C-o>");
    d.frame(&mut app);
    assert_eq!(app.ed.mode(left), Mode::Visual);
    assert_eq!(
        app.ed.views[left].sels,
        Selections::single(Selection::new(0, 1))
    );
}

#[test]
fn repeat_after_visual_restore_does_not_arm_a_delete() {
    for keys in ["100Gvld.", "100Gvl<C-o><C-i>d."] {
        let (mut d, mut app, _) = launch("restored-dot");
        d.press(&mut app, keys);
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        assert!(app.ed.pending_op.is_none());
        let buf = app.ed.buffer_of(v);
        assert_eq!(buf.slice(buf.line_range(99)), " 99", "{keys}");
        let before = app.ed.buffer_of(v).line_count();
        d.press(&mut app, "j");
        d.frame(&mut app);
        assert_eq!(before, app.ed.buffer_of(v).line_count());
    }
}

#[test]
fn dock_does_not_replace_the_active_tab_tip() {
    let (mut d, mut app) = fork("dock-fork");
    let v = app.focused_view().unwrap();
    ex(&mut d, &mut app, "jumps");
    let panel = app.layout.focused();
    let dock_view = app.ed.add_view(app.ed.views[v].buffer);
    let dock = app
        .layout
        .new_pane(kawoosh::layout::Content::Editor(dock_view));
    app.layout.set_dock(dock);
    app.layout.dock_open = true;
    app.layout.focus(dock);
    d.frame(&mut app);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(dock_view));
    app.layout.focus(panel);
    d.frame(&mut app);
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "j<CR>");
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].sels, interface(0));
}

#[test]
fn repeat_ignores_visual_shape_abandoned_by_a_jump() {
    let (mut d, mut app, _) = launch("abandoned-dot");
    d.press(&mut app, "2GVj<C-o>x");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let before = app.ed.buffer_of(v).line_count();
    d.press(&mut app, ".");
    d.frame(&mut app);
    assert_eq!(before, app.ed.buffer_of(v).line_count());
    assert_eq!(app.ed.buffer_of(v).slice(0..4), "ne 0");
}

#[test]
fn docked_list_opens_the_tab_stop_it_displayed() {
    let (mut d, mut app, _) = launch("docked-list");
    d.press(&mut app, "100G");
    ex(&mut d, &mut app, "jumps");
    let pane = app.layout.focused();
    d.press(&mut app, "<C-w>D");
    d.frame(&mut app);
    assert!(app.layout.in_dock(pane));
    d.press(&mut app, "<C-w>k");
    d.frame(&mut app);
    let row = d.rect_labelled("jump 0").unwrap();
    d.click(&mut app, row.x + 12., row.y + row.h / 2.);
    d.frame(&mut app);
    assert!(app.focused_view().is_some(), "{}", app.ed.message);
    assert_eq!(caret(&app).1, 0);
    // Moving focus to a tools-only dock should leave the same list.
    d.press(&mut app, "<C-w>j");
    d.frame(&mut app);
    assert_eq!(app.layout.focused(), pane);
    d.press(&mut app, "gg<CR>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 99);
}

#[test]
fn clicking_here_cancels_an_unfinished_operator() {
    let (mut d, mut app, _) = launch("click-present");
    d.press(&mut app, "2G<C-o>3G");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<Esc>d");
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let n = app.ed.buffer_of(v).line_count();
    let row = d.rect_labelled("jump present").unwrap();
    d.click(&mut app, row.x + 12., row.y + row.h / 2.);
    d.frame(&mut app);
    d.press(&mut app, "j");
    d.frame(&mut app);
    assert_eq!(app.ed.buffer_of(v).line_count(), n);
}

#[test]
fn mouse_jump_to_a_split_closes_the_previous_insert_undo_group() {
    let (mut d, mut app, dir) = launch("split-insert");
    ex(&mut d, &mut app, "layout tree");
    let a = app.focused_view().unwrap();
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("a.txt").display()),
    );
    let b = app.focused_view().unwrap();
    d.press(&mut app, "100G200G");
    d.frame(&mut app);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "<Esc><C-w>hiXYZ");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(a));
    let edited = app.ed.buffer_of(a).text();
    let row = d.rect_labelled("jump 1").unwrap();

    d.click(&mut app, row.x + 12., row.y + row.h / 2.);
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(b));
    d.press(&mut app, "xu");
    d.frame(&mut app);
    let result = app.ed.buffer_of(b).text();
    assert_eq!(result, edited);
}

#[test]
fn preview_distinguishes_linewise_from_characterwise() {
    let mut previews = Vec::new();
    let mut counts = Vec::new();
    for keys in ["100G0V<C-o>", "100G0v6lo<C-o>", "100G0v7lo<C-o>"] {
        let (mut d, mut app, _) = launch("compare-preview");
        d.press(&mut app, keys);
        d.frame(&mut app);
        ex(&mut d, &mut app, "jumps");
        let preview = d.texts_under("memory").join(" ");
        previews.push(preview);
        d.press(&mut app, "<CR>d");
        d.frame(&mut app);
        let v = app.focused_view().unwrap();
        counts.push(app.ed.buffer_of(v).line_count());
    }
    assert_eq!(counts, [300, 301, 300]);
    assert!(previews[0].contains("linewise"), "{}", previews[0]);
    assert!(previews[1].contains("characterwise"), "{}", previews[1]);
    assert!(!previews[1].contains("↵"));
    assert!(previews[2].contains("↵"), "{}", previews[2]);
}

#[test]
fn a_multiline_jump_preview_shows_both_ends() {
    let (mut d, mut app, _) = launch("two-ends");
    d.press(&mut app, "100G0vjl<C-o>");
    d.frame(&mut app);
    ex(&mut d, &mut app, "jumps");
    let preview = d.texts_under("preview").join(" ");
    assert!(
        preview.contains("line 99") && preview.contains("line 100"),
        "{preview}"
    );
}

#[test]
fn a_local_edit_or_undo_keeps_the_resulting_carets() {
    for change in ["x", "xu", "xu<C-r>"] {
        let (mut d, mut app, _) = launch("local-edit");
        let v = app.focused_view().unwrap();
        d.press(&mut app, &format!("100G<C-j>{change}"));
        d.frame(&mut app);
        let expected = app.ed.views[v].sels.clone();
        assert_eq!(expected.len(), 2);
        d.press(&mut app, "<C-o><C-i>");
        d.frame(&mut app);
        assert_eq!(app.ed.views[v].sels, expected, "{change}");
    }
}

#[test]
fn a_stale_live_tip_lands_with_one_caret() {
    let (mut d, mut app, dir) = launch("stale-here");
    let left = app.focused_view().unwrap();
    d.press(&mut app, "<C-w>v");
    d.frame(&mut app);
    ex(
        &mut d,
        &mut app,
        &format!("e {}", dir.join("a.txt").display()),
    );
    d.press(&mut app, "<C-w>h2G<C-o>3G0vl<C-w>ljjlx<C-w>h");
    d.frame(&mut app);
    ex(&mut d, &mut app, "jumps");
    assert!(
        matches!(&app.memory_pane.rows()[0], Row::Jump { key:Present, jump, .. } if jump.stale())
    );
    d.press(&mut app, "<CR>");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(left));
    assert_eq!(app.ed.mode(left), Mode::Normal);
    assert!(app.ed.views[left].sels.primary().is_empty());
}

#[test]
fn cancelling_input_on_here_also_clears_it_from_repeat() {
    for (pending, edit, expected) in [(":foo", "x.", "ne 2"), ("vlgsa", "d.", " 2")] {
        let (mut d, mut app, _) = launch("cancel-repeat");
        d.press(&mut app, "2G<C-o>3G");
        ex(&mut d, &mut app, "jumps");
        d.press(&mut app, &format!("<Esc>{pending}"));
        d.frame(&mut app);
        let row = d.rect_labelled("jump present").unwrap();
        d.click(&mut app, row.x + 12., row.y + row.h / 2.);
        d.frame(&mut app);
        d.press(&mut app, edit);
        d.frame(&mut app);
        assert!(app.ed.prompt_view().is_none());
        let buf = app.ed.buffer_of(app.focused_view().unwrap());
        assert_eq!(buf.slice(buf.line_range(2)), expected, "{pending}");
        let text = buf.text();
        d.press(&mut app, "j");
        assert_eq!(app.ed.buffer_of(app.focused_view().unwrap()).text(), text);
    }
}

#[test]
fn repeating_a_macro_at_the_newest_jump_never_arms_delete() {
    let (mut d, mut app, _) = launch("macro-end");
    d.press(&mut app, "2Gvl<C-o>qa<C-i>dq@a");
    d.frame(&mut app);
    assert!(app.ed.pending_op.is_none());
    let v = app.focused_view().unwrap();
    let before = app.ed.buffer_of(v).text();
    d.press(&mut app, "j");
    assert_eq!(app.ed.buffer_of(v).text(), before);
}

#[test]
fn retained_filter_hint_describes_the_next_escape() {
    let (mut d, mut app) = fork("filter-esc");
    ex(&mut d, &mut app, "set keys.legend=full");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "/alternate");
    d.frame(&mut app);
    assert!(d.texts_under("memory").join(" ").contains("↑/↓ preview"));
    d.press(&mut app, "<Esc><Esc>");
    d.frame(&mut app);
    let labels = d.texts_under("memory");
    assert!(labels.join(" ").contains("Esc clear"));
    assert!(labels.iter().any(|s| s == "clear"), "{labels:?}");
    assert!(!labels.iter().any(|s| s == "stay"));
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    assert!(d.texts_under("memory").join(" ").contains("Esc stay"));
}

#[test]
fn previewing_a_transient_visual_selection_does_not_move_history() {
    for visible in [false, true] {
        let (mut d, mut app, _) = launch("background-preview");
        d.press(&mut app, "100G200G<C-o>");
        if visible {
            ex(&mut d, &mut app, "jumps");
            d.press(&mut app, "<Esc>");
        }
        d.press(&mut app, "vj");
        d.frame(&mut app);
        d.press(&mut app, "<Esc><C-i><C-o>");
        d.frame(&mut app);
        assert_eq!(caret(&app).1, 99, "panel visible = {visible}");
    }
}

#[test]
fn replacing_a_restored_selection_with_the_mouse_replaces_its_repeat_shape() {
    use kui_native::Vec2;
    let (mut d, mut app, _) = launch("drag-repeat");
    let v = app.focused_view().unwrap();
    d.press(&mut app, "2G0v4l<C-o><C-i>");
    d.frame(&mut app);
    let rect = d.rect_labelled("lines").unwrap();
    let (cell, height) = app.cell_metrics();
    let pos = |col: f32| Vec2::new(rect.x + cell * (col + 0.2), rect.y + height * 0.5);
    d.drag(&mut app, pos(0.), pos(1.));
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].sels.primary(), Selection::new(0, 1));
    d.press(&mut app, "d.");
    d.frame(&mut app);
    let buf = app.ed.buffer_of(v);
    assert_eq!(buf.slice(buf.line_range(0)), " 0");
}

#[test]
fn opening_the_fork_finishes_typing_before_the_sibling_edits() {
    let (mut d, mut app, _) = launch("fork-insert");
    d.press(&mut app, "100G<C-o>250G");
    ex(&mut d, &mut app, "jumps");
    let memory = app.layout.focused();
    d.press(&mut app, "<Esc>iXYZ");
    d.frame(&mut app);
    let source = app.focused_view().unwrap();
    assert_eq!(app.ed.mode(source), Mode::Insert);
    let saved = app.ed.buffer_of(source).text();
    app.layout.focus(memory);
    d.frame(&mut app);
    d.press(&mut app, "/alternate<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    assert_eq!(app.ed.mode(source), Mode::Normal);
    d.press(&mut app, "xu");
    assert_eq!(app.ed.buffer_of(source).text(), saved);
}

#[test]
fn the_sibling_keeps_the_live_selection_at_the_shared_stop() {
    let (mut d, mut app, _) = launch("fork-live");
    d.press(&mut app, "100G200G<C-o>250G<C-o>ve");
    d.frame(&mut app);
    let source = app.focused_view().unwrap();
    let selected = app.ed.views[source].sels.clone();
    assert_eq!(app.ed.mode(source), Mode::Visual);
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "/alternate<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    d.press(&mut app, "<C-o>");
    let sibling = app.focused_view().unwrap();
    assert_eq!(app.ed.views[sibling].sels, selected);
    assert_eq!(app.ed.mode(sibling), Mode::Visual);
}

#[test]
fn sibling_keeps_the_visual_stop_at_the_same_coordinates_in_another_split() {
    let (mut d, mut app, _) = launch("fork-same-coordinate");
    d.press(&mut app, "<C-w>v");
    ex(&mut d, &mut app, "e a.txt");
    d.press(&mut app, "vl100G<Esc><C-w>hl200G2<C-o>250G");
    ex(&mut d, &mut app, "jumps");
    d.press(&mut app, "/alternate<C-t>");
    d.frame(&mut app);
    assert_eq!(app.layout.tabs.len(), 2);
    let sibling = app.focused_view().unwrap();
    assert_eq!(app.ed.mode(sibling), Mode::Normal);
    assert_eq!(app.ed.views[sibling].sels.primary().head, 1);
    // Recording a new stop must not deduplicate distinct selections.
    d.press(&mut app, "300G<C-o><C-o>");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(sibling));
    assert_eq!(app.ed.mode(sibling), Mode::Visual);
    assert_eq!(app.ed.views[sibling].sels.primary().anchor, 0);
    assert_eq!(app.ed.views[sibling].sels.primary().head, 1);
    d.press(&mut app, "<C-i>");
    d.frame(&mut app);
    assert_eq!(app.ed.mode(sibling), Mode::Normal);
    assert_eq!(app.ed.views[sibling].sels.primary().head, 1);

    // Once a sibling edit destroys that range, both stops would
    // restore a single Normal caret and should again count as one.
    d.press(&mut app, "<C-Tab>gg0rX<C-Tab>");
    d.frame(&mut app);
    assert_eq!(app.focused_view(), Some(sibling));
    d.press(&mut app, "<C-o>");
    assert!(app.jumps().list[0].stale());
    assert!(app.ed.message.contains("oldest jump"), "{}", app.ed.message);
}

#[test]
fn jump_back_keeps_the_surviving_word_selected_after_split_undo() {
    let dir = tmp("split-undo-repeated");
    std::fs::write(dir.join("a"), "foo foo B").unwrap();
    std::fs::write(dir.join("other"), "elsewhere").unwrap();
    let mut app = Kawoosh::from_file(&dir.join("a"));
    app.set_cwd(&dir);
    let mut d = Drive::new(960., 540.);
    d.frame(&mut app);
    app.wait_for_open();
    d.frame(&mut app);
    for keys in [
        "gg0ifoo <Esc>gg0<C-w>vwviw<C-w>hu<C-w>l",
        ":e other<CR>",
        "<C-o>",
    ] {
        d.press(&mut app, keys);
        app.wait_for_open();
        d.frame(&mut app);
    }
    assert_eq!(app.focused_mode(), Mode::Visual);
    d.press(&mut app, "cX<Esc>");
    assert_eq!(
        app.ed.buffer_of(app.focused_view().unwrap()).text(),
        "X foo B"
    );
}

#[test]
fn short_heading_jump_survives_landing_in_an_unfocused_pane() {
    let (mut d, mut app, dir) = launch("background-heading");
    let path = dir.join("report.md");
    std::fs::write(
        &path,
        format!(
            "[report](#summary)\n# Summary\n{}",
            "line\n".repeat(250_000)
        ),
    )
    .unwrap();
    app.open(&path);
    app.wait_for_open();
    d.frame(&mut app);
    d.press(&mut app, "<C-w>v");
    ex(&mut d, &mut app, "e report.md");
    d.press(&mut app, "<C-w>h");
    let v = app.focused_view().unwrap();
    let pane = app.layout.focused();
    d.press(&mut app, "<C-w>l");
    let other = app.layout.focused();
    app.layout.focus(pane);
    d.frame(&mut app);
    app.jobs_inline = false;
    d.press(&mut app, "llgx");
    app.layout.focus(other);
    app.wait_for_jobs();
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].sels.primary().head, 19);
    app.layout.focus(pane);
    d.frame(&mut app);
    d.press(&mut app, "<C-o>");
    assert_eq!(app.ed.views[v].sels.primary().head, 2);
}

#[test]
fn back_cancels_a_local_heading_without_stepping_past_the_link() {
    let (mut d, mut app, dir) = launch("local-heading");
    let path = dir.join("report.md");
    std::fs::write(
        &path,
        format!(
            "[report](#summary)\n{}# Summary\n",
            "line\n".repeat(250_000)
        ),
    )
    .unwrap();
    app.open(&path);
    app.wait_for_open();
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    let report = app.ed.views[v].buffer;
    assert_eq!(list(&app), ["a.txt:0"]);
    app.jobs_inline = false;
    d.press(&mut app, "llgx<C-o>");
    app.wait_for_jobs();
    d.frame(&mut app);
    assert_eq!(app.ed.views[v].buffer, report);
    assert_eq!(app.ed.views[v].sels.primary().head, 2);
    d.press(&mut app, "<C-o>");
    assert_eq!(caret(&app), ("a.txt".into(), 0));
    d.press(&mut app, "<C-i>");
    assert_eq!(app.ed.views[v].sels.primary().head, 2);
}

#[test]
fn back_before_the_heading_file_loads_cancels_the_landing() {
    let (mut d, mut app, dir) = launch("loading-heading");
    let source = dir.join("source.md");
    let dest = dir.join("report.md");
    std::fs::write(&source, "[report](report.md#summary)\n").unwrap();
    std::fs::write(&dest, "begin\n# Summary\n").unwrap();
    app.open(&source);
    app.wait_for_open();
    d.frame(&mut app);
    let v = app.focused_view().unwrap();
    // Hold the destination at the loading placeholder until after Back.
    let id = app.ed.add_buffer(kawoosh_doc::Buffer::opening(&dest, 16));
    d.press(&mut app, "llgx");
    assert_eq!(app.ed.views[v].buffer, id);
    d.press(&mut app, "<C-o>");
    assert_eq!(caret(&app), ("source.md".into(), 0));
    assert_eq!(app.ed.views[v].sels.primary().head, 2);
    app.ed.buffers[id] = kawoosh_doc::Buffer::from_file(&dest).unwrap();
    d.frame(&mut app);
    assert_eq!(caret(&app), ("source.md".into(), 0));
    d.press(&mut app, "<C-i>");
    assert_eq!(caret(&app), ("report.md".into(), 0));
}
