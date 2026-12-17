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
    assert_eq!(app.ed.message, "at the newest jump");
    d.press(&mut app, "<C-o>");
    d.frame(&mut app);
    assert_eq!(caret(&app).1, 0);
    assert_eq!(list(&app), vec!["a.txt:0", "a.txt:249"]);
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
        preview.contains("Location only · rebuild 3 selections · check #3"),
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
}
