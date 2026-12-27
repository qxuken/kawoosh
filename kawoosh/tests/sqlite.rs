//! The database pane (`kawoosh/lua/sqlite.lua` over `kawoosh.sqlite`,
//! docs/design/sqlite.md): a file's tables listed with their counts,
//! a table browsed as a grid the keys walk cell by cell, a query run
//! from the line and its rows or its error shown, a cell changed by
//! one UPDATE and put back, a table sorted by a column — and a
//! database opened here rather than as bytes.

mod drive;

use drive::Drive;
use kawoosh::Kawoosh;
use kui_native::KeyMods;

fn ex(d: &mut Drive, app: &mut Kawoosh, line: &str) {
    d.keys(app, ":");
    d.keys(app, line);
    d.key(app, "enter", KeyMods::default());
}

fn lua(app: &mut Kawoosh, src: &str) -> String {
    app.run_lua_source("t", src);
    app.ed.message.clone()
}

/// `focus table row col` of the pane with the keyboard.
fn shown(app: &mut Kawoosh) -> String {
    lua(
        app,
        r#"local s = kawoosh.sqlite_pane.state()
           kawoosh.echo(s and string.format("%s %s %d %d", s.focus, tostring(s.table), s.cursor.row, s.cursor.col) or "nil")"#,
    )
}

fn field(app: &mut Kawoosh, name: &str) -> String {
    lua(
        app,
        &format!(
            r#"local s = kawoosh.sqlite_pane.state()
               kawoosh.echo(s and tostring(s.{name}) or "nil")"#
        ),
    )
}

/// The grid's rows as drawn, the header first, trailing blanks cut.
fn rows(app: &mut Kawoosh) -> Vec<String> {
    lua(
        app,
        r#"kawoosh.echo(table.concat(kawoosh.sqlite_pane.state().lines, "\n"))"#,
    )
    .lines()
    .map(|l| l.trim_end().to_string())
    .filter(|l| !l.is_empty())
    .collect()
}

fn fixture(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("kawoosh-sqlite-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let db = root.join("shop.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL, qty INTEGER, note);
         INSERT INTO items (name, price, qty, note) VALUES
           ('apple', 1.5, 10, NULL), ('pear', 2.25, 3, 'ripe'), ('fig', 4, 0, x'00ff');
         CREATE TABLE codes (a TEXT, b TEXT, v INTEGER, PRIMARY KEY (a, b)) WITHOUT ROWID;
         INSERT INTO codes VALUES ('x', 'y', 1);
         CREATE VIEW cheap AS SELECT name FROM items WHERE price < 3;",
    )
    .unwrap();
    drop(conn);
    std::fs::write(root.join("plain.txt"), "only text\n").unwrap();
    let root = kawoosh_systems::fs::canonicalize(&root).unwrap();
    (root.clone(), root.join("shop.db"))
}

/// Frames until the pane has read the file and browsed the first table.
fn settle(d: &mut Drive, app: &mut Kawoosh) {
    for _ in 0..12 {
        d.frame(app);
        if field(app, "rows") != "0" && field(app, "loading") == "false" {
            break;
        }
    }
    d.land(app);
}

fn open(name: &str) -> (Drive, Kawoosh, std::path::PathBuf, std::path::PathBuf) {
    let (root, db) = fixture(name);
    let mut app = Kawoosh::new("t", "");
    app.jobs_inline = true;
    let ext = app.attach_lua().unwrap();
    let mut d = Drive::new(1600.0, 700.0);
    d.extension("lua", ext).unwrap();
    app.open_store(Some(&root.join("state.db")));
    d.frame(&mut app);
    ex(&mut d, &mut app, &format!("sqlite {}", db.display()));
    settle(&mut d, &mut app);
    (d, app, root, db)
}

fn value(db: &std::path::Path, sql: &str) -> String {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row(sql, [], |r| {
        Ok(match r.get_ref(0).unwrap() {
            rusqlite::types::ValueRef::Null => "NULL".to_string(),
            rusqlite::types::ValueRef::Integer(i) => i.to_string(),
            rusqlite::types::ValueRef::Real(f) => f.to_string(),
            rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
            rusqlite::types::ValueRef::Blob(b) => format!("blob {}", b.len()),
        })
    })
    .unwrap()
}

#[test]
fn the_tables_are_listed_and_the_first_is_browsed_as_a_grid_the_keys_walk() {
    let (mut d, mut app, _root, _db) = open("walk");
    // The tables and the view, each counted; `codes` first by name.
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(table.concat(kawoosh.sqlite_pane.state().tables, " "))"#
        ),
        "codes items cheap"
    );
    assert_eq!(shown(&mut app), "tables codes 1 1");
    // Into the grid, down to items, browse it.
    d.press(&mut app, "j<CR>");
    settle(&mut d, &mut app);
    assert_eq!(shown(&mut app), "grid items 1 1");
    assert_eq!(field(&mut app, "total"), "3");
    let grid = rows(&mut app);
    assert_eq!(grid[0], "     id │ name  │ price │ qty │ note");
    assert_eq!(grid[1], "  1   1 │ apple │   1.5 │  10 │ NULL");
    assert_eq!(grid[2], "  2   2 │ pear  │  2.25 │   3 │ ripe");
    assert_eq!(grid[3], "  3   3 │ fig   │     4 │   0 │ x'00ff' 2 B");
    assert_eq!(grid.len(), 4, "the rowid column is kept, not shown");
    // Cells.
    d.press(&mut app, "l");
    assert_eq!(shown(&mut app), "grid items 1 2");
    assert_eq!(field(&mut app, "value"), "apple");
    d.press(&mut app, "jj");
    assert_eq!(field(&mut app, "value"), "fig");
    d.press(&mut app, "j");
    assert_eq!(shown(&mut app), "grid items 3 2", "not past the last row");
    d.press(&mut app, "$");
    assert_eq!(shown(&mut app), "grid items 3 5");
    d.press(&mut app, "0");
    assert_eq!(shown(&mut app), "grid items 3 1");
    d.press(&mut app, "gl");
    assert_eq!(shown(&mut app), "grid items 3 5", "helix's `gl`");
    d.press(&mut app, "gh");
    assert_eq!(shown(&mut app), "grid items 3 1", "helix's `gh`");
    d.press(&mut app, "gg");
    assert_eq!(shown(&mut app), "grid items 1 1");
    d.press(&mut app, "G");
    assert_eq!(shown(&mut app), "grid items 3 1");
    d.press(&mut app, "3l");
    assert_eq!(shown(&mut app), "grid items 3 4");
    // Back to the tables and down to the view.
    d.press(&mut app, "<Tab>");
    assert_eq!(shown(&mut app), "tables items 3 4");
    d.press(&mut app, "G<CR>");
    settle(&mut d, &mut app);
    assert_eq!(shown(&mut app), "grid cheap 1 1");
    assert_eq!(rows(&mut app)[1], "  1  apple");
    // A cell copied, a row copied.
    d.press(&mut app, "<Tab>k<CR>");
    settle(&mut d, &mut app);
    d.press(&mut app, "jly");
    assert_eq!(app.ed.message, "the cell copied");
    assert_eq!(app.ed.memory.head().unwrap().text, "pear");
    d.press(&mut app, "Y");
    assert_eq!(app.ed.memory.head().unwrap().text, "2\tpear\t2.25\t3\tripe");
}

#[test]
fn a_failed_query_leaves_the_previous_grid_navigable_and_read_only() {
    let (mut d, mut app, _root, db) = open("failed-query-grid");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite query SELEC nothing");
    settle(&mut d, &mut app);
    assert!(field(&mut app, "error").contains("syntax error"));
    d.press(&mut app, "jly");
    assert_eq!(app.ed.memory.head().unwrap().text, "pear");
    d.press(&mut app, "llx");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=2"), "3");
}

#[test]
fn a_query_runs_from_the_line_and_from_the_command_line_and_an_error_is_said() {
    let (mut d, mut app, _root, _db) = open("query");
    // From the command line.
    ex(
        &mut d,
        &mut app,
        "sqlite query SELECT name, qty * 2 AS twice FROM items WHERE qty > 0 ORDER BY name",
    );
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "table"), "nil");
    let grid = rows(&mut app);
    assert_eq!(grid[0], "     name  │ twice");
    assert_eq!(grid[1], "  1  apple │    20");
    assert_eq!(grid[2], "  2  pear  │     6");
    assert!(
        field(&mut app, "status").starts_with("2 rows · "),
        "{}",
        field(&mut app, "status")
    );
    // From the line: `i` puts the keys in it, Enter runs.
    d.press(&mut app, "i");
    d.frame(&mut app);
    d.keys(&mut app, "SELECT count(*) AS n FROM items");
    d.press(&mut app, "<CR>");
    settle(&mut d, &mut app);
    assert_eq!(rows(&mut app)[1], "  1  3");
    assert_eq!(shown(&mut app), "grid nil 1 1");
    // An error is SQLite's words, in the foot.
    ex(&mut d, &mut app, "sqlite query SELEC nothing");
    settle(&mut d, &mut app);
    assert!(
        field(&mut app, "error").contains("syntax error"),
        "{}",
        field(&mut app, "error")
    );
    // The lines run are kept: <C-p> walks them in the line.
    d.press(&mut app, "i<C-p>");
    d.frame(&mut app);
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(kawoosh.field_text("sqlite", "sql"))"#
        ),
        "SELEC nothing"
    );
    d.press(&mut app, "<C-p>");
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(kawoosh.field_text("sqlite", "sql"))"#
        ),
        "SELECT count(*) AS n FROM items"
    );
    d.press(&mut app, "<C-n><C-n>");
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(kawoosh.field_text("sqlite", "sql"))"#
        ),
        ""
    );
    // A statement without rows says its changes, and the table shown
    // before is read again with its count.
    d.press(&mut app, "<Esc><Esc>");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    ex(
        &mut d,
        &mut app,
        "sqlite query INSERT INTO items (name) VALUES ('kiwi')",
    );
    settle(&mut d, &mut app);
    assert!(
        field(&mut app, "status").starts_with("1 changed"),
        "{}",
        field(&mut app, "status")
    );
    assert_eq!(field(&mut app, "table"), "items");
    assert_eq!(field(&mut app, "total"), "4");
    assert_eq!(rows(&mut app)[4], "  4   4 │ kiwi  │  NULL │ NULL │ NULL");
}

#[test]
fn a_cell_is_changed_by_one_update_set_null_put_back_and_the_table_sorted() {
    let (mut d, mut app, _root, db) = open("edit");
    d.press(&mut app, "j<CR>");
    settle(&mut d, &mut app);
    // `c` puts the cell's value in the line; Enter writes it.
    d.press(&mut app, "jl");
    assert_eq!(field(&mut app, "value"), "pear");
    d.press(&mut app, "c");
    d.frame(&mut app);
    assert_eq!(field(&mut app, "editing"), "true");
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(kawoosh.field_text("sqlite", "sql"))"#
        ),
        "pear"
    );
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "plum");
    d.press(&mut app, "<CR>");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "editing"), "false");
    assert_eq!(value(&db, "SELECT name FROM items WHERE id = 2"), "plum");
    assert_eq!(rows(&mut app)[2], "  2   2 │ plum  │  2.25 │   3 │ ripe");
    assert_eq!(shown(&mut app), "grid items 2 2");
    assert_eq!(field(&mut app, "changes"), "1");
    // Text into an INTEGER column is typed by affinity.
    d.press(&mut app, "llc");
    d.frame(&mut app);
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "42");
    d.press(&mut app, "<CR>");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT typeof(qty) || qty FROM items WHERE id = 2"),
        "integer42"
    );
    // NULL, and the last change put back twice.
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id = 2"), "NULL");
    assert_eq!(rows(&mut app)[2], "  2   2 │ plum  │  2.25 │ NULL │ ripe");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id = 2"), "42");
    assert_eq!(shown(&mut app), "grid items 2 4");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id = 2"), "3");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT name FROM items WHERE id = 2"), "pear");
    d.press(&mut app, "u");
    assert_eq!(field(&mut app, "status"), "nothing to put back");
    // A table WITHOUT ROWID is keyed by its primary key.
    ex(&mut d, &mut app, "sqlite browse codes");
    settle(&mut d, &mut app);
    assert_eq!(rows(&mut app)[0], "     a │ b │ v");
    d.press(&mut app, "$c");
    d.frame(&mut app);
    d.press(&mut app, "<C-w>");
    d.keys(&mut app, "7");
    d.press(&mut app, "<CR>");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT v FROM codes WHERE a = 'x' AND b = 'y'"),
        "7"
    );
    assert_eq!(rows(&mut app)[1], "  1  x │ y │ 7");
    // A view's cell, and a query's, refuse.
    ex(&mut d, &mut app, "sqlite browse cheap");
    settle(&mut d, &mut app);
    d.press(&mut app, "c");
    assert_eq!(field(&mut app, "error"), "a view's rows cannot be changed");
    ex(&mut d, &mut app, "sqlite query SELECT * FROM items");
    settle(&mut d, &mut app);
    d.press(&mut app, "x");
    assert_eq!(
        field(&mut app, "error"),
        "a query's rows: browse the table to change one"
    );
    // Sorted by a column, again the other way.
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "llo");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "order"), "price");
    let grid = rows(&mut app);
    assert!(grid[0].contains("price ▴"), "{}", grid[0]);
    assert!(grid[1].contains("apple"), "{}", grid[1]);
    d.press(&mut app, "o");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "desc"), "true");
    assert!(rows(&mut app)[1].contains("fig"), "{}", rows(&mut app)[1]);
}

#[test]
fn a_database_opens_here_rather_than_as_bytes_and_t_opens_the_bytes() {
    let (mut d, mut app, root, db) = open("open");
    d.press(&mut app, "q");
    d.frame(&mut app);
    assert_eq!(shown(&mut app), "nil");
    ex(&mut d, &mut app, &format!("e {}", db.display()));
    settle(&mut d, &mut app);
    assert_eq!(shown(&mut app), "tables codes 1 1");
    assert_eq!(
        lua(&mut app, "kawoosh.echo(tostring(kawoosh.hex.state()))"),
        "nil",
        "not the bytes pane"
    );
    // `t`: the bytes after all.
    d.press(&mut app, "t");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_ne!(
        lua(&mut app, "kawoosh.echo(tostring(kawoosh.hex.state()))"),
        "nil"
    );
    // A text file is a buffer, as ever.
    ex(
        &mut d,
        &mut app,
        &format!("e {}", root.join("plain.txt").display()),
    );
    d.frame(&mut app);
    assert_eq!(
        lua(&mut app, "kawoosh.echo(kawoosh.buf.text())"),
        "only text\n"
    );
    // The setting off: the bytes pane takes it.
    ex(&mut d, &mut app, "set sqlite.open=false");
    ex(&mut d, &mut app, &format!("e {}", db.display()));
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(
        lua(&mut app, r#"kawoosh.echo(kawoosh.hex.state().path)"#),
        db.display().to_string()
    );
}

/// A table longer than a page pages in as the cursor nears its last
/// row fetched, and a page that is the table's last says so: the page
/// asked for one row past itself, which the cap leaves out. Before, a
/// page of `sqlite.rows` asked with that cap was never cut, so the grid
/// stopped at its first page.
#[test]
fn a_table_longer_than_a_page_pages_in_to_its_last_row() {
    let (mut d, mut app, _root, db) = open("pages");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE many (n INTEGER);
         WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 25)
         INSERT INTO many SELECT n FROM c;",
    )
    .unwrap();
    drop(conn);
    ex(&mut d, &mut app, "set sqlite.rows=10");
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    lua(&mut app, "kawoosh.sqlite_pane.browse('many')");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "rows"), "10", "a page");
    assert_eq!(field(&mut app, "more"), "true", "and more past it");
    if shown(&mut app).starts_with("tables") {
        d.press(&mut app, "<Tab>");
    }
    assert!(shown(&mut app).starts_with("grid many"));
    for _ in 0..6 {
        d.press(&mut app, "G");
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "rows"), "25", "every row, a page at a time");
    assert_eq!(field(&mut app, "more"), "false", "the last page says so");
    assert_eq!(field(&mut app, "value"), "25");
}

/// A blob past 4 KiB comes to the grid cut — its first bytes and its
/// size, not a megabyte a cell — and is read whole again where all of
/// it is wanted: `y` copies every byte, and `x` then `u` puts back the
/// whole blob, never the cut one.
#[test]
fn a_long_blob_is_shown_cut_and_copied_and_put_back_whole() {
    let (mut d, mut app, _root, db) = open("blob");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE files (id INTEGER PRIMARY KEY, data BLOB);
         INSERT INTO files (data) VALUES (zeroblob(10000));",
    )
    .unwrap();
    drop(conn);
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    lua(&mut app, "kawoosh.sqlite_pane.browse('files')");
    settle(&mut d, &mut app);
    if shown(&mut app).starts_with("tables") {
        d.press(&mut app, "<Tab>");
    }
    d.press(&mut app, "l");
    assert_eq!(shown(&mut app), "grid files 1 2");
    assert_eq!(field(&mut app, "value"), "x'0000000000000000…' 9.8 KB");
    d.press(&mut app, "y");
    d.frame(&mut app);
    d.frame(&mut app);
    assert_eq!(app.ed.message, "the cell copied");
    assert_eq!(
        app.ed.memory.head().unwrap().text,
        "0".repeat(20000),
        "every byte, in hex"
    );
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT data FROM files"), "NULL");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT data FROM files"),
        "blob 10000",
        "the whole blob put back"
    );
}

/// A click on the grid puts the cursor on the row under it: the cell is
/// the click's data, under its name (`ev.click.cell`, kui ADR 0047).
#[test]
fn a_click_on_a_cell_puts_the_cursor_there() {
    let (mut d, mut app, _root, _db) = open("click");
    d.press(&mut app, "j<CR>");
    settle(&mut d, &mut app);
    assert_eq!(shown(&mut app), "grid items 1 1");
    let pane = app.layout.focused();
    let grid = d
        .rect(&format!("sqlite grid {pane}"))
        .expect("the grid drawn");
    let lh = app.face.line_height;
    // Row 0 is the header: the third row of data is fig's.
    d.click(&mut app, grid.x + 4.0, grid.y + 3.5 * lh);
    d.frame(&mut app);
    assert_eq!(shown(&mut app), "grid items 3 1");
    assert_eq!(field(&mut app, "value"), "3", "fig's id");
}

/// Where a node showing `text` was laid out, last frame.
fn text_rect(d: &mut Drive, text: &str) -> kui_native::Rect {
    d.core
        .nodes()
        .into_iter()
        .find(|n| n.text.as_deref() == Some(text))
        .unwrap_or_else(|| panic!("no node shows {text:?}"))
        .rect
}

fn click_text(d: &mut Drive, app: &mut Kawoosh, text: &str) {
    let r = text_rect(d, text);
    d.click(app, r.x + r.w / 2.0, r.y + r.h / 2.0);
    settle(d, app);
}

/// The pointer's ways into the pane, each the message its node declared
/// (kui ADR 0047): a table's row clicked browses it, the line's `run`
/// runs what is typed, and the wheel over the grid moves its rows by
/// whole ones (`ev.scroll.lines`).
#[test]
fn a_table_clicked_is_browsed_run_runs_the_line_and_the_wheel_moves_the_rows() {
    let (mut d, mut app, _root, db) = open("pointer");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE many (n INTEGER);
         WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 300)
         INSERT INTO many SELECT n FROM c;",
    )
    .unwrap();
    drop(conn);
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    // A table's row.
    click_text(&mut d, &mut app, "items");
    assert!(
        shown(&mut app).starts_with("tables items"),
        "{}",
        shown(&mut app)
    );
    assert_eq!(field(&mut app, "total"), "3");
    // The line, typed into and left, then `run`.
    d.press(&mut app, "i");
    d.frame(&mut app);
    d.keys(&mut app, "SELECT 41 + 1 AS answer");
    d.press(&mut app, "<Esc>");
    d.frame(&mut app);
    click_text(&mut d, &mut app, "run");
    assert_eq!(rows(&mut app)[1], "  1      42", "{:?}", rows(&mut app));
    // The wheel over a long table's grid.
    click_text(&mut d, &mut app, "many");
    assert_eq!(field(&mut app, "top"), "0");
    let pane = app.layout.focused();
    let grid = d
        .rect(&format!("sqlite grid {pane}"))
        .expect("the grid drawn");
    let lh = app.face.line_height;
    d.wheel(
        &mut app,
        grid.x + grid.w / 2.0,
        grid.y + grid.h / 2.0,
        0.0,
        -lh * 5.0,
    );
    settle(&mut d, &mut app);
    let top: i64 = field(&mut app, "top").parse().unwrap();
    assert!(top > 0, "the rows moved: top {top}");
    assert_eq!(d.warnings(), Vec::<String>::new());
}

#[test]
fn private_sql_runs_without_entering_database_history() {
    let (mut d, mut app, _root, _db) = open("private-query");
    ex(&mut d, &mut app, "sqlite query SELECT 1");
    settle(&mut d, &mut app);
    for keys in [":sqlite query SELECT ", "iSELECT "] {
        d.press(&mut app, keys);
        let field = app.keyed_view().unwrap();
        app.ed.paste_text_marked(field, "987654", true);
        d.press(&mut app, "<CR>");
        settle(&mut d, &mut app);
        assert!(rows(&mut app)[1].contains("987654"));
    }
    d.press(&mut app, "i<C-p>");
    d.frame(&mut app);
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(kawoosh.field_text("sqlite","sql"))"#
        ),
        "SELECT 1"
    );
}

#[test]
fn cancelling_a_cell_edit_restores_the_query_privacy_with_its_text() {
    let (mut d, mut app, _root, _db) = open("private-query-restore");
    ex(&mut d, &mut app, "sqlite query SELECT 1");
    settle(&mut d, &mut app);
    d.press(&mut app, "iSELECT ");
    let field = app.keyed_view().unwrap();
    app.ed.paste_text_marked(field, "987654", true);
    d.press(&mut app, "<CR>");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-p><Esc><Esc>");
    d.frame(&mut app);
    d.press(&mut app, "i<CR>");
    settle(&mut d, &mut app);
    assert!(rows(&mut app)[1].contains("987654"));
    d.press(&mut app, "i<C-p>");
    d.frame(&mut app);
    assert_eq!(
        lua(
            &mut app,
            r#"kawoosh.echo(kawoosh.field_text("sqlite","sql"))"#
        ),
        "SELECT 1"
    );
}

#[test]
fn undo_targets_the_original_table_and_row_after_browsing_another_table() {
    let (mut d, mut app, _root, db) = open("undo-table");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "llx");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT price FROM items WHERE id=1"), "NULL");
    // Same visible column, different table and a composite primary key.
    ex(&mut d, &mut app, "sqlite browse codes");
    settle(&mut d, &mut app);
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT price FROM items WHERE id=1"), "1.5");
    assert_eq!(value(&db, "SELECT v FROM codes"), "1");
    assert_eq!(shown(&mut app), "grid codes 1 1");
    assert_eq!(rows(&mut app)[1], "  1  x │ y │ 1");

    // Sort the original row away from its old position before undoing.
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "jlllx");
    settle(&mut d, &mut app);
    d.press(&mut app, "o");
    settle(&mut d, &mut app);
    assert!(rows(&mut app)[1].contains("pear"));
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=2"), "3");
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=3"), "0");
}

#[test]
fn undo_follows_changed_rowids_and_composite_keys_across_refresh() {
    let (mut d, mut app, _root, db) = open("undo-keys");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "llx");
    settle(&mut d, &mut app);
    d.press(&mut app, "jhhc<C-w>99<CR>");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "value"), "99");
    ex(&mut d, &mut app, "sqlite browse codes");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-w>z<CR>");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "value"), "z");
    ex(&mut d, &mut app, "sqlite browse codes");
    settle(&mut d, &mut app);
    for _ in 0..3 {
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
    }
    assert_eq!(value(&db, "SELECT a FROM codes"), "x");
    assert_eq!(value(&db, "SELECT name FROM items WHERE id=2"), "pear");
    assert_eq!(value(&db, "SELECT price FROM items WHERE id=1"), "1.5");
}

#[test]
fn a_shadowed_rowid_cannot_turn_a_cell_write_into_a_batch() {
    let (mut d, mut app, _root, db) = open("shadow");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE ledger(rowid TEXT, amount INTEGER);
         INSERT INTO ledger VALUES('cash',120),('cash',330);
         CREATE TABLE computed(rowid INT AS (0), amount INT);
         INSERT INTO computed(amount) VALUES(15),(15);
         CREATE TABLE hidden(ROWID,oid,_rowid_,amount);
         INSERT INTO hidden VALUES(1,1,1,1),(1,1,1,2);",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse ledger");
    settle(&mut d, &mut app);
    d.press(&mut app, "lx");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT amount FROM ledger WHERE _rowid_=1"),
        "NULL"
    );
    assert_eq!(
        value(&db, "SELECT amount FROM ledger WHERE _rowid_=2"),
        "330"
    );
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT amount FROM ledger WHERE _rowid_=1"),
        "120"
    );
    ex(&mut d, &mut app, "sqlite browse computed");
    settle(&mut d, &mut app);
    d.press(&mut app, "lx");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT count(amount) FROM computed"), "1");
    ex(&mut d, &mut app, "sqlite browse hidden");
    settle(&mut d, &mut app);
    d.press(&mut app, "$x");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT sum(amount) FROM hidden"), "3");
    assert!(field(&mut app, "error").contains("key"));
}

#[test]
fn sqlite_undo_skips_conflicts_without_blocking_earlier_edits() {
    for change in [
        "UPDATE items SET qty=999 WHERE id=2",
        "DELETE FROM items WHERE id=2; INSERT INTO items(id,name,qty) VALUES(2,'new',999)",
        "DELETE FROM items WHERE id=2",
    ] {
        let (mut d, mut app, _root, db) = open("undo-conflict");
        ex(&mut d, &mut app, "sqlite browse items");
        settle(&mut d, &mut app);
        for k in ["lllx", "jx"] {
            d.press(&mut app, k);
            settle(&mut d, &mut app);
        }
        ex(&mut d, &mut app, "sqlite browse codes");
        settle(&mut d, &mut app);
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(change)
            .unwrap();
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(
            value(&db, "SELECT max(qty) FROM items WHERE id=2"),
            if change.contains("999") {
                "999"
            } else {
                "NULL"
            }
        );
        assert!(field(&mut app, "error").contains("changed"));
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "10");
    }
}

#[test]
fn sort_uses_the_visible_rowid_column() {
    let (mut d, mut app, _root, db) = open("sort-alias");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE labels(_rowid_ TEXT); INSERT INTO labels VALUES ('z'),('a');")
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse labels");
    settle(&mut d, &mut app);
    d.press(&mut app, "o");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "value"), "a");
}

#[test]
fn virtual_table_cell_edits_and_undo_read_back_the_stored_value() {
    let (mut d, mut app, _root, db) = open("fts-edit");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE VIRTUAL TABLE docs USING fts5(body); INSERT INTO docs VALUES ('before');",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse docs");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-w>after<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT body FROM docs"), "after");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT body FROM docs"), "before");
}

#[test]
fn undo_cannot_replace_the_new_owner_of_a_primary_key() {
    let (mut d, mut app, _root, db) = open("replace");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE ledger(id INTEGER PRIMARY KEY ON CONFLICT REPLACE, amount);
        INSERT INTO ledger VALUES(1,100);",
    )
    .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse ledger");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-w>99<CR>");
    settle(&mut d, &mut app);
    conn.execute_batch("INSERT INTO ledger VALUES(1,9000)")
        .unwrap();
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT amount FROM ledger WHERE id=1"), "9000");
    assert_eq!(value(&db, "SELECT amount FROM ledger WHERE id=99"), "100");
    assert_eq!(field(&mut app, "changes"), "0");
}

#[test]
fn undo_uses_the_post_trigger_value_and_the_new_rtree_id() {
    let (mut d, mut app, _root, db) = open("trigger");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE totals(amount REAL);
         INSERT INTO totals VALUES(2);
         CREATE TRIGGER rounded AFTER UPDATE OF amount ON totals BEGIN
            UPDATE totals SET amount=round(new.amount,2) WHERE rowid=new.rowid;
         END;
         CREATE VIRTUAL TABLE rt USING rtree(id,lo,hi);
         INSERT INTO rt VALUES(1,2,3);",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    for (table, sql, keys, after, before) in [
        (
            "totals",
            "SELECT amount FROM totals",
            "c<C-w>3.515<CR>",
            "3.52",
            "2",
        ),
        ("rt", "SELECT id FROM rt", "c<C-w>99<CR>", "99", "1"),
    ] {
        ex(&mut d, &mut app, &format!("sqlite browse {table}"));
        settle(&mut d, &mut app);
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
        assert_eq!(value(&db, sql), after);
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(value(&db, sql), before);
    }
}

#[test]
fn clearing_a_clipped_blob_rejects_an_unseen_replacement_even_with_the_same_prefix() {
    let (mut d, mut app, _root, db) = open("blob-conflict");
    let con = rusqlite::Connection::open(&db).unwrap();
    con.execute_batch(
        "CREATE TABLE files(id INTEGER PRIMARY KEY,data);
      INSERT INTO files VALUES(1,zeroblob(5000)),(2,zeroblob(5000));",
    )
    .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse files");
    settle(&mut d, &mut app);
    con.execute_batch(
        "UPDATE files SET data='approved' WHERE id=1;
      UPDATE files SET data=CAST(zeroblob(4999) || x'01' AS BLOB) WHERE id=2;",
    )
    .unwrap();
    for keys in ["lx", "jx"] {
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
        assert!(field(&mut app, "error").contains("changed"));
    }
    assert_eq!(value(&db, "SELECT data FROM files WHERE id=1"), "approved");
    assert_eq!(
        value(&db, "SELECT hex(substr(data,5000,1)) FROM files WHERE id=2"),
        "01"
    );
    assert_eq!(field(&mut app, "changes"), "0");
}

#[test]
fn undo_of_a_text_primary_key_uses_the_post_trigger_value() {
    let (mut d, mut app, _root, db) = open("trigger-text");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE accounts(account TEXT PRIMARY KEY);
         INSERT INTO accounts VALUES('OLD');
         CREATE TRIGGER normalize AFTER UPDATE OF account ON accounts BEGIN
           UPDATE accounts SET account=upper(new.account) WHERE rowid=new.rowid;
         END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse accounts");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-w>new<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT account FROM accounts"), "NEW");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT account FROM accounts"), "OLD");
}

#[test]
fn undo_skips_a_dropped_table_or_column_and_reaches_earlier_edits() {
    for ddl in [
        "DROP TABLE feb",
        "ALTER TABLE feb RENAME COLUMN amount TO gross",
    ] {
        let (mut d, mut app, _root, db) = open("undo-drop");
        let con = rusqlite::Connection::open(&db).unwrap();
        con.execute_batch(
            "CREATE TABLE feb(id INTEGER PRIMARY KEY, amount);
                       INSERT INTO feb VALUES(1,555)",
        )
        .unwrap();
        d.press(&mut app, "r");
        settle(&mut d, &mut app);
        for (table, key) in [("items", "lllx"), ("feb", "lx")] {
            ex(&mut d, &mut app, &format!("sqlite browse {table}"));
            settle(&mut d, &mut app);
            d.press(&mut app, key);
            settle(&mut d, &mut app);
        }
        assert_eq!(field(&mut app, "changes"), "2");
        con.execute_batch(ddl).unwrap();
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert!(field(&mut app, "error").contains("undo skipped"));
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "10");
    }
}

#[test]
fn invalid_rtree_ids_never_commit_an_unreported_change() {
    let (mut d, mut app, _root, db) = open("invalid-rtree");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE VIRTUAL TABLE rt USING
              rtree(id,lo,hi);
         INSERT INTO rt VALUES(1,2,3);",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse rt");
    settle(&mut d, &mut app);
    for bad in ["99.5", "abc", "9223372036854775808"] {
        d.press(&mut app, &format!("c<C-w>{bad}<CR>"));
        settle(&mut d, &mut app);
        assert_eq!(value(&db, "SELECT id FROM rt"), "1");
        assert!(field(&mut app, "error").contains("integer"));
        assert_eq!(field(&mut app, "changes"), "0");
    }
    d.press(&mut app, "c<C-w>-25<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT id FROM rt"), "-25");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT id FROM rt"), "1");
}

#[test]
fn descending_integer_primary_key_is_not_a_rowid_alias() {
    let (mut d, mut app, _root, db) = open("trigger-desc");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE invoices(id INTEGER PRIMARY KEY DESC);
         INSERT INTO invoices VALUES(1001);
         CREATE TRIGGER normalize AFTER UPDATE OF id ON invoices WHEN new.id<1000 BEGIN
           UPDATE invoices SET id=new.id+1000 WHERE rowid=new.rowid;
         END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-w>55<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT id FROM invoices"), "1055");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT id FROM invoices"), "1001");
}

#[test]
fn undo_tracks_the_row_rekeyed_by_a_trigger_not_the_new_owner_of_its_id() {
    for suffix in ["", " WITHOUT ROWID"] {
        let (mut d, mut app, _root, db) = open("trigger-key");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT){suffix};
             INSERT INTO invoices VALUES(1,100);
             CREATE TRIGGER normalize AFTER UPDATE OF id ON invoices WHEN new.id=99 BEGIN
               UPDATE invoices SET id=1099 WHERE id=99;
               INSERT INTO invoices VALUES(99,9000);
             END;"
            ))
            .unwrap();
        d.press(&mut app, "r");
        settle(&mut d, &mut app);
        ex(&mut d, &mut app, "sqlite browse invoices");
        settle(&mut d, &mut app);
        d.press(&mut app, "c<C-w>99<CR>");
        settle(&mut d, &mut app);
        assert_eq!(field(&mut app, "value"), "1099");
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(
            value(&db, "SELECT amount FROM invoices WHERE id=99"),
            "9000"
        );
        assert_eq!(value(&db, "SELECT amount FROM invoices WHERE id=1"), "100");
    }
}

#[test]
fn grid_undo_respects_the_audit_triggers_insert_or_ignore() {
    let (mut d, mut app, _root, db) = open("trigger-ignore");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE replacements(id INTEGER PRIMARY KEY, qty INT, conflict_count INT, replacement_count INT);
         INSERT INTO replacements(id, qty) VALUES(1,10);
         CREATE TABLE dirty(id INTEGER PRIMARY KEY);
         CREATE TRIGGER mark AFTER UPDATE ON replacements BEGIN
           INSERT OR IGNORE INTO dirty VALUES(new.id);
         END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse replacements");
    settle(&mut d, &mut app);
    for (keys, expected) in [("lc<C-w>200<CR>", "200"), ("u", "10")] {
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
        assert_eq!(
            value(&db, "SELECT qty FROM replacements WHERE id=1"),
            expected
        );
        assert_eq!(value(&db, "SELECT count(*) FROM dirty"), "1");
    }
    assert_eq!(field(&mut app, "changes"), "0");
}

#[test]
fn a_browse_during_a_blocked_undo_cannot_pop_the_same_entry_twice() {
    let (mut d, mut app, _root, db) = open("undo-busy");
    let conn = rusqlite::Connection::open(&db).unwrap();
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    for k in ["lllc<C-w>21<CR>", "jc<C-w>22<CR>"] {
        d.press(&mut app, k);
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "changes"), "2");
    app.jobs_inline = false;
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    d.press(&mut app, "u");
    d.frame(&mut app);
    assert_eq!(field(&mut app, "loading"), "true");
    // Complete just the read while the first undo is still pending.
    app.jobs_inline = true;
    ex(&mut d, &mut app, "sqlite browse items");
    d.frame(&mut app);
    app.jobs_inline = false;
    d.press(&mut app, "u");
    d.frame(&mut app);
    conn.execute_batch("ROLLBACK").unwrap();
    for _ in 0..4 {
        app.wait_for_jobs();
        d.frame(&mut app);
    }
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "10");
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=2"), "3");
    assert_eq!(field(&mut app, "changes"), "0");
}

fn invoice_edit(setup: &str, keys: &str, before_undo: &str) -> String {
    let (mut d, mut app, _root, db) = open("invoice-undo");
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute_batch(
        "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT);
        INSERT INTO invoices VALUES(1,100);",
    )
    .unwrap();
    c.execute_batch(setup).unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    let mut undos = String::new();
    for edit in keys.split('|') {
        d.press(&mut app, edit);
        settle(&mut d, &mut app);
        undos.push('u');
        assert_eq!(field(&mut app, "changes"), undos.len().to_string());
    }
    c.execute_batch(before_undo).unwrap();
    d.press(&mut app, &undos);
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "changes"), "0");
    value(
        &db,
        "SELECT group_concat(id || ':' || amount) FROM (SELECT * FROM invoices ORDER BY id)",
    )
}

#[test]
fn ignored_trigger_update_does_not_transfer_undo_to_the_conflicting_row() {
    let rows = invoice_edit(
        "INSERT INTO invoices VALUES(1099,9000);
        CREATE TRIGGER normalize AFTER UPDATE OF id ON invoices WHEN new.id=99 BEGIN
          UPDATE OR IGNORE invoices SET id=1099 WHERE id=99;
        END;",
        "c<C-w>99<CR>",
        "",
    );
    assert_eq!(rows, "1:100,1099:9000");
}

#[test]
fn amount_undo_follows_an_indirect_key_change() {
    let rows = invoice_edit(
        "CREATE TRIGGER normalize AFTER UPDATE OF amount ON invoices WHEN new.amount=200 BEGIN
          UPDATE invoices SET id=1099 WHERE id=new.id;
          INSERT INTO invoices VALUES(1,9000);
        END;",
        "lc<C-w>200<CR>",
        "",
    );
    assert_eq!(rows, "1:9000,1099:100");
}

#[test]
fn a_migration_to_replace_cannot_delete_an_invoice_during_undo() {
    let rows = invoice_edit(
        "",
        "c<C-w>99<CR>",
        "BEGIN;
        ALTER TABLE invoices RENAME TO original;
        CREATE TABLE invoices(id INTEGER PRIMARY KEY ON CONFLICT REPLACE, amount INT);
        INSERT INTO invoices SELECT * FROM original;
        DROP TABLE original;
        INSERT INTO invoices VALUES(1,9000); COMMIT;",
    );
    assert_eq!(rows, "1:9000,99:100");
}

#[test]
fn earlier_amount_undo_follows_the_row_past_a_reused_key() {
    let rows = invoice_edit(
        "CREATE TRIGGER move_invoice AFTER UPDATE OF amount ON invoices WHEN new.amount=200 BEGIN
          UPDATE invoices SET id=1099 WHERE id=new.id;
          INSERT INTO invoices VALUES(1,150);
        END;",
        "lc<C-w>150<CR>|c<C-w>200<CR>",
        "",
    );
    assert_eq!(rows, "1:150,1099:100");
}

#[test]
fn a_shadowed_rowid_cannot_retarget_an_amount_undo() {
    let rows = invoice_edit(
        "INSERT INTO invoices VALUES(2,200);",
        "lc<C-w>200<CR>",
        "BEGIN; ALTER TABLE invoices RENAME TO original;
         CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT, rowid INT);
         INSERT INTO invoices SELECT id, amount, 3-id FROM original;
         DROP TABLE original; COMMIT;",
    );
    assert_eq!(rows, "1:200,2:200");
}

#[test]
fn removing_the_rowid_retires_the_stale_undo() {
    let rows = invoice_edit(
        "",
        "lc<C-w>200<CR>",
        "BEGIN; ALTER TABLE invoices RENAME TO original;
        CREATE TABLE invoices(id INT PRIMARY KEY, amount INT) WITHOUT ROWID;
        INSERT INTO invoices SELECT * FROM original; DROP TABLE original; COMMIT;",
    );
    assert_eq!(rows, "1:200");
}

fn check_trigger_rollback(action: &str, during_undo: bool, suffix: &str) {
    let (mut d, mut app, _root, db) = open("trigger-rollback");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let when = if during_undo { 100 } else { 200 };
    conn.execute_batch(&format!(
        "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT){suffix};
         INSERT INTO invoices VALUES(1,100);
         CREATE TABLE audit(entry INT);
         CREATE TRIGGER normalize AFTER UPDATE OF amount ON invoices
         WHEN new.amount={when} BEGIN
           INSERT INTO audit VALUES(new.amount);
           {action}
         END;"
    ))
    .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    d.press(&mut app, "lc<C-w>200<CR>");
    settle(&mut d, &mut app);
    if during_undo {
        assert_eq!(field(&mut app, "changes"), "1");
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
    }
    let expected = if during_undo { "200" } else { "100" };
    assert_eq!(
        value(&db, "SELECT amount FROM invoices WHERE id=1"),
        expected
    );
    assert_eq!(value(&db, "SELECT count(*) FROM invoices"), "1");
    assert_eq!(value(&db, "SELECT count(*) FROM audit"), "0");
    assert_eq!(field(&mut app, "changes"), "0");
    assert!(field(&mut app, "error").contains(if during_undo {
        "undo skipped"
    } else {
        "rolled back"
    }));
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT amount FROM invoices WHERE id=1"),
        expected
    );
}

#[test]
fn deleting_and_reinserting_the_edited_row_rolls_back_the_trigger_and_edit() {
    for during_undo in [false, true] {
        check_trigger_rollback(
            "DELETE FROM invoices WHERE id=new.id; INSERT INTO invoices VALUES(new.id,9000);",
            during_undo,
            "",
        );
    }
}

#[test]
fn a_trigger_cannot_replace_the_undo_target_under_the_same_key() {
    for suffix in ["", " WITHOUT ROWID"] {
        for during_undo in [false, true] {
            check_trigger_rollback(
                "INSERT OR REPLACE INTO invoices VALUES(new.id,9000);",
                during_undo,
                suffix,
            );
            check_trigger_rollback(
                "INSERT INTO invoices VALUES(2,9000);
                 UPDATE OR REPLACE invoices SET id=new.id WHERE id=2;",
                during_undo,
                suffix,
            );
        }
    }
}

#[test]
fn an_ignored_trigger_insert_leaves_the_original_row_undoable() {
    let rows = invoice_edit(
        "CREATE TRIGGER audit AFTER UPDATE OF amount ON invoices BEGIN
          INSERT OR IGNORE INTO invoices VALUES(new.id,9000);
        END;",
        "lc<C-w>200<CR>",
        "",
    );
    assert_eq!(rows, "1:100");
}

#[test]
fn undo_follows_an_earlier_invoice_moved_by_a_different_invoices_trigger() {
    check_neighbor_undo(
        "UPDATE invoices SET id=3 WHERE id=1; INSERT INTO invoices VALUES(1,200,'Other');",
        "Other:200,Beta:150,Alpha:100",
    );
}

#[test]
fn undo_skips_an_earlier_invoice_replaced_by_another_rows_trigger() {
    for action in [
        "DELETE FROM invoices WHERE id=1; INSERT INTO invoices VALUES(1,200,'Other');",
        "INSERT OR REPLACE INTO invoices VALUES(1,200,'Other');",
    ] {
        check_neighbor_undo(action, "Other:200,Beta:150");
    }
}

fn check_neighbor_undo(action: &str, expected: &str) {
    let (mut d, mut app, _root, db) = open("move-neighbor");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT, owner TEXT);
         INSERT INTO invoices VALUES(1,100,'Alpha'), (2,150,'Beta');
         CREATE TRIGGER normalize AFTER UPDATE OF amount ON invoices
         WHEN new.amount=300 BEGIN
           {action}
         END;",
    ))
    .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    for keys in ["lc<C-w>200<CR>", "jc<C-w>300<CR>", "u", "u"] {
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    assert_eq!(
        value(
            &db,
            "SELECT group_concat(owner || ':' || amount, ',') FROM (SELECT * FROM invoices ORDER BY id)"
        ),
        expected
    );
    assert_eq!(field(&mut app, "changes"), "0");
}

#[test]
fn undo_tracks_moves_and_replacements_across_tables_with_different_keys() {
    for (action, expected) in [
        (
            "UPDATE invoices SET id=3 WHERE id=1; INSERT INTO invoices VALUES(1,200,'Other');",
            "Other:200,Alpha:100",
        ),
        (
            "INSERT OR REPLACE INTO invoices VALUES(1,200,'Other');",
            "Other:200",
        ),
    ] {
        let (mut d, mut app, _root, db) = open("cross-table-undo");
        rusqlite::Connection::open(&db).unwrap().execute_batch(&format!(
            "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT, owner TEXT);
             INSERT INTO invoices VALUES(1,100,'Alpha');
             CREATE TABLE batches(id INT, amount INT, tag TEXT, PRIMARY KEY(id,tag)) WITHOUT ROWID;
             INSERT INTO batches VALUES(2,150,'a');
             CREATE TRIGGER archive AFTER UPDATE OF amount ON batches WHEN new.amount=300 BEGIN {action} END;"
        )).unwrap();
        d.press(&mut app, "r");
        settle(&mut d, &mut app);
        for table in ["invoices", "batches"] {
            ex(&mut d, &mut app, &format!("sqlite browse {table}"));
            settle(&mut d, &mut app);
            d.press(
                &mut app,
                if table == "invoices" {
                    "lc<C-w>200<CR>"
                } else {
                    "lc<C-w>300<CR>"
                },
            );
            settle(&mut d, &mut app);
        }
        assert_eq!(field(&mut app, "changes"), "2");
        for _ in 0..2 {
            d.press(&mut app, "u");
            settle(&mut d, &mut app);
        }
        assert_eq!(value(&db, "SELECT amount FROM batches"), "150");
        assert_eq!(
            value(
                &db,
                "SELECT group_concat(owner || ':' || amount, ',') FROM (SELECT * FROM invoices ORDER BY id)"
            ),
            expected
        );
        assert_eq!(field(&mut app, "changes"), "0");
    }
}

#[test]
fn a_wide_key_does_not_consume_bind_parameters_for_each_earlier_edit() {
    let (mut d, mut app, _root, db) = open("wide-undo");
    // With 128 components, binding 256 separate keys in a single write
    // would pass SQLite's 32,766-parameter limit.
    let cols = (1..=128)
        .map(|i| format!("k{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let ones = ",1".repeat(127);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE entries(amount INT, {cols}, PRIMARY KEY ({cols})) WITHOUT ROWID;
         WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n < 256)
         INSERT INTO entries SELECT 100,n{ones} FROM numbers;"
        ))
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse entries");
    settle(&mut d, &mut app);
    for i in 0..256 {
        if i > 0 {
            d.press(&mut app, "j");
        }
        d.press(&mut app, "c<C-w>200<CR>");
        settle(&mut d, &mut app);
    }
    assert_eq!(
        value(&db, "SELECT count(*) FROM entries WHERE amount=200"),
        "256"
    );
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT count(*) FROM entries WHERE amount=200"),
        "255"
    );
}

#[test]
fn undo_does_not_confuse_invalid_text_with_identical_blob_bytes() {
    let (mut d, mut app, _root, db) = open("raw-key");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE records(k PRIMARY KEY, amount INT, owner TEXT) WITHOUT ROWID;
         INSERT INTO records VALUES ('ok',100,'me'),(X'80',200,'other');
         CREATE TRIGGER move_record AFTER UPDATE OF amount ON records WHEN NEW.k='ok'
         BEGIN UPDATE records SET k=CAST(X'80' AS TEXT) WHERE k='ok'; END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse records");
    settle(&mut d, &mut app);
    d.press(&mut app, "lc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT count(*) FROM records WHERE amount=200"),
        "2"
    );
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT amount FROM records WHERE owner='other'"),
        "200"
    );
    assert_eq!(
        value(&db, "SELECT amount FROM records WHERE owner='me'"),
        "100"
    );
}

#[test]
fn a_collation_equivalent_replacement_is_not_the_original_undo_target() {
    let (mut d, mut app, _root, db) = open("collated-key");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE people(k TEXT COLLATE NOCASE PRIMARY KEY, amount INT) WITHOUT ROWID;
         INSERT INTO people VALUES('a',100);
         CREATE TRIGGER replace_person AFTER UPDATE OF qty ON items WHEN NEW.qty=42
         BEGIN INSERT OR REPLACE INTO people VALUES('A',200); END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    for (table, keys) in [("people", "lc<C-w>200<CR>"), ("items", "lllc<C-w>42<CR>")] {
        ex(&mut d, &mut app, &format!("sqlite browse {table}"));
        settle(&mut d, &mut app);
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    for _ in 0..2 {
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
    }
    assert_eq!(value(&db, "SELECT k || amount FROM people"), "A200");
    assert!(field(&mut app, "error").contains("undo skipped"));
}

#[test]
fn dropping_an_earlier_table_does_not_block_a_later_undo() {
    let (mut d, mut app, _root, db) = open("drop-prior");
    for (table, keys) in [("codes", "llx"), ("items", "lllx")] {
        ex(&mut d, &mut app, &format!("sqlite browse {table}"));
        settle(&mut d, &mut app);
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "changes"), "2");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE codes")
        .unwrap();
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "10");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "changes"), "0");
}

#[test]
fn a_queued_undo_of_a_gone_row_never_carries_into_the_next_edit() {
    let (mut d, mut app, _root, db) = open("gone-queued");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TRIGGER lose_old AFTER UPDATE OF qty ON items WHEN NEW.qty=22
        BEGIN DELETE FROM items WHERE id=1; INSERT INTO items(id,name,qty) VALUES(1,'replacement',21);
        END;").unwrap();
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    for keys in ["lllc<C-w>21<CR>", "jc<C-w>22<CR>"] {
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "changes"), "2");
    app.jobs_inline = false;
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    d.press(&mut app, "uuu");
    d.frame(&mut app);
    conn.execute_batch("ROLLBACK").unwrap();
    for _ in 0..5 {
        app.wait_for_jobs();
        d.frame(&mut app);
    }
    app.jobs_inline = true;
    assert_eq!(field(&mut app, "changes"), "0");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "lllc<C-w>33<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "33");
}

#[test]
fn a_private_opener_refuses_a_vanished_file_without_naming_it() {
    let (_d, mut app, _root, _db) = open("vanished-private");
    for opener in ["sqlite_pane", "hex", "picture"] {
        let result = lua(
            &mut app,
            &format!("kawoosh.{opener}.open('demo_marker_42.missing', true)"),
        );
        assert_eq!(result, "private link unavailable", "{opener}");
        assert!(!app.notes.render_log().contains("demo_marker_42"));
    }
}

#[test]
fn an_unobservable_trigger_replacement_never_transfers_virtual_table_undo() {
    for trigger in [true, false] {
        let (mut d, mut app, _root, db) = open("virtual-cross");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE docs USING fts5(owner,body);
            INSERT INTO docs(rowid,owner,body) VALUES(1,'Alpha','orig');",
        )
        .unwrap();
        if trigger {
            conn.execute_batch(
                "CREATE TRIGGER replace_doc AFTER UPDATE OF qty ON items WHEN NEW.qty=42
                BEGIN INSERT OR REPLACE INTO docs(rowid,owner,body) VALUES(1,'Other','new'); END;",
            )
            .unwrap();
        }
        d.press(&mut app, "r");
        settle(&mut d, &mut app);
        for (table, keys) in [("docs", "lc<C-w>new<CR>"), ("items", "lllc<C-w>42<CR>")] {
            ex(&mut d, &mut app, &format!("sqlite browse {table}"));
            settle(&mut d, &mut app);
            d.press(&mut app, keys);
            settle(&mut d, &mut app);
        }
        for _ in 0..2 {
            d.press(&mut app, "u");
            settle(&mut d, &mut app);
        }
        assert_eq!(
            value(&db, "SELECT owner||':'||body FROM docs"),
            if trigger { "Other:new" } else { "Alpha:orig" }
        );
    }
}

#[test]
fn undo_refreshes_the_visible_table_after_a_trigger_reuses_a_displayed_key() {
    let (mut d, mut app, _root, db) = open("visible-move");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER move_item AFTER UPDATE OF v ON codes WHEN NEW.v=1
        BEGIN UPDATE items SET id=4 WHERE id=1;
        INSERT INTO items(id,name,qty) VALUES(1,'Other',200); END;",
    )
    .unwrap();
    for (table, keys) in [("items", "lllc<C-w>200<CR>"), ("codes", "llc<C-w>300<CR>")] {
        ex(&mut d, &mut app, &format!("sqlite browse {table}"));
        settle(&mut d, &mut app);
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "rows"), "3");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "rows"), "4");
    assert!(rows(&mut app).join("\n").contains("Other"));
    assert_eq!(field(&mut app, "value"), "4");
}

#[test]
fn readback_uses_the_exact_key_even_if_the_column_has_a_broader_collation() {
    let (mut d, mut app, _root, db) = open("collated-lookup");
    rusqlite::Connection::open(&db).unwrap().execute_batch(
        "CREATE TABLE people(k TEXT COLLATE NOCASE, amount INT, owner TEXT UNIQUE, PRIMARY KEY(k COLLATE BINARY)) WITHOUT ROWID;
         INSERT INTO people VALUES('a',100,'original'),('A',200,'other');
         CREATE TRIGGER replace_owner AFTER UPDATE OF amount ON people WHEN NEW.amount=200
         BEGIN INSERT OR REPLACE INTO people VALUES('B',300,'original'); END;"
    ).unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse people");
    settle(&mut d, &mut app);
    d.press(&mut app, "jlc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT k||amount FROM people WHERE owner='original'"),
        "a100"
    );
    assert!(field(&mut app, "error").contains("rolled back"));
}

#[test]
fn clipped_bytes_must_keep_their_sqlite_storage_class() {
    let (mut d, mut app, _root, db) = open("raw-preview");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE files(data);
        INSERT INTO files VALUES(CAST(x'FF' || zeroblob(5000) AS BLOB));",
    )
    .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse files");
    settle(&mut d, &mut app);
    conn.execute_batch("UPDATE files SET data=CAST(data AS TEXT)")
        .unwrap();
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT typeof(data) FROM files"), "text");
    assert_eq!(field(&mut app, "changes"), "0");
}

#[test]
fn only_read_only_query_batches_preserve_grid_undo() {
    for (sql, expected) in [
        ("SELECT 1", "apple:10"),
        ("UPDATE codes SET v=2", "Other:200"),
        ("UPDATE codes SET v=2; SELECT 1", "Other:200"),
        ("UPDATE codes SET v=2; SELECT * FROM missing", "Other:200"),
    ] {
        let (mut d, mut app, _root, db) = open("query-undo-target");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER archive AFTER UPDATE ON codes BEGIN
             UPDATE items SET id=4 WHERE id=1;
             INSERT INTO items(id,name,qty) VALUES(1,'Other',200); END;",
            )
            .unwrap();
        ex(&mut d, &mut app, "sqlite browse items");
        settle(&mut d, &mut app);
        d.press(&mut app, "lllc<C-w>200<CR>");
        settle(&mut d, &mut app);
        ex(&mut d, &mut app, &format!("sqlite query {sql}"));
        settle(&mut d, &mut app);
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(
            value(&db, "SELECT name||':'||qty FROM items WHERE id=1"),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn writes_in_another_tab_retire_undo_and_reload_the_original_grid() {
    for query in [true, false] {
        let (mut d, mut app, _root, db) = open("tabs-undo");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER replace_item AFTER UPDATE ON codes BEGIN
             INSERT OR REPLACE INTO items(id,name,qty) VALUES(1,'Other',200);
             INSERT INTO items(id,name,qty) VALUES(5,'Fifth',9); END;",
            )
            .unwrap();
        ex(&mut d, &mut app, "sqlite browse items");
        settle(&mut d, &mut app);
        d.press(&mut app, "lllc<C-w>200<CR>");
        settle(&mut d, &mut app);
        assert_eq!(field(&mut app, "changes"), "1");
        ex(&mut d, &mut app, "tab new");
        d.settle(&mut app);
        ex(&mut d, &mut app, &format!("sqlite {}", db.display()));
        settle(&mut d, &mut app);
        assert_eq!(
            lua(
                &mut app,
                "kawoosh.echo(tostring(#kawoosh.sqlite_pane.panes()))"
            ),
            "2"
        );
        if query {
            ex(&mut d, &mut app, "sqlite query UPDATE codes SET v=42");
        } else {
            ex(&mut d, &mut app, "sqlite browse codes");
            settle(&mut d, &mut app);
            d.press(&mut app, "llc<C-w>42<CR>");
        }
        settle(&mut d, &mut app);
        assert_eq!(value(&db, "SELECT name FROM items WHERE id=1"), "Other");
        ex(&mut d, &mut app, "tab goto 1");
        settle(&mut d, &mut app);
        assert_eq!(field(&mut app, "total"), "4");
        assert!(rows(&mut app).join("\n").contains("Other"));
        assert_eq!(field(&mut app, "changes"), "0");
        d.press(&mut app, "u");
        settle(&mut d, &mut app);
        assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "200");
        // A write from the other tab invalidates the selection as well.
        d.press(&mut app, "x");
        settle(&mut d, &mut app);
        assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "200");
        assert!(field(&mut app, "status").contains("select a cell"));

        ex(&mut d, &mut app, "tab goto 2");
        settle(&mut d, &mut app);
        ex(&mut d, &mut app, "sqlite query DROP TABLE items");
        settle(&mut d, &mut app);
        ex(&mut d, &mut app, "tab goto 1");
        settle(&mut d, &mut app);
        assert_eq!(field(&mut app, "rows"), "0");
        assert_eq!(field(&mut app, "table"), "nil");
    }
}

#[test]
fn a_refresh_cancels_cell_input_without_promoting_it_to_sql() {
    let (mut d, mut app, _root, db) = open("refresh-edit");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("UPDATE items SET name='DELETE FROM codes' WHERE id=1")
        .unwrap();
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    lua(
        &mut app,
        r#"kawoosh.field_set("sqlite","sql","SELECT 1",true)"#,
    );
    d.frame(&mut app);
    d.press(&mut app, "lc");
    d.settle(&mut app);
    assert_eq!(field(&mut app, "editing"), "true");
    lua(&mut app, "kawoosh.sqlite_pane.refresh()");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "editing"), "false");
    assert_eq!(
        lua(
            &mut app,
            r#"local f=kawoosh._field("lua:sqlite/sql"); kawoosh.echo(f.text .. tostring(f.private))"#
        ),
        "SELECT 1true"
    );
    // Enter now starts a new grid edit. It must never run the cell.
    d.press(&mut app, "<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT count(*) FROM codes"), "1");
    assert_eq!(field(&mut app, "editing"), "true");
}

#[test]
fn a_pending_peer_write_blocks_a_new_cell_edit() {
    let (mut d, mut app, _root, db) = open("blocked-peer");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "tab new");
    d.settle(&mut app);
    ex(&mut d, &mut app, &format!("sqlite {}", db.display()));
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse codes");
    settle(&mut d, &mut app);
    let conn = rusqlite::Connection::open(&db).unwrap();
    app.jobs_inline = false;
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    d.press(&mut app, "llc<C-w>42<CR>");
    d.frame(&mut app);
    assert_eq!(field(&mut app, "loading"), "true");
    ex(&mut d, &mut app, "tab goto 1");
    d.frame(&mut app);
    d.press(&mut app, "lc");
    d.frame(&mut app);
    let editing = field(&mut app, "editing");
    conn.execute_batch("ROLLBACK").unwrap();
    for _ in 0..5 {
        app.wait_for_jobs();
        d.frame(&mut app);
    }
    assert_eq!(field(&mut app, "table"), "items");
    assert_eq!(value(&db, "SELECT v FROM codes"), "42");
    assert_eq!(editing, "false");
}

fn alias_write(attach: bool) {
    let (mut d, mut app, root, db) = open("alias-write");
    let other = root.join("other.db");
    if attach {
        rusqlite::Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE log (id INTEGER)")
            .unwrap();
    } else {
        std::fs::hard_link(&db, &other).unwrap();
    }
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "lllc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "changes"), "1");
    ex(&mut d, &mut app, "tab new");
    d.settle(&mut app);
    ex(&mut d, &mut app, &format!("sqlite {}", other.display()));
    settle(&mut d, &mut app);
    let (prefix, table) = if attach {
        (
            format!(
                "AtTaCh '{}' AS peer; ",
                db.display().to_string().replace('\'', "''")
            ),
            "peer.items",
        )
    } else {
        (String::new(), "items")
    };
    let sql = format!("{prefix}INSERT OR REPLACE INTO {table}(id,name,qty) VALUES(1,'Other',200)");
    lua(&mut app, &format!("kawoosh.sqlite_pane.run([[{sql}]])"));
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT name FROM items WHERE id=1"), "Other");
    ex(&mut d, &mut app, "tab goto 1");
    settle(&mut d, &mut app);
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "200");
    assert_eq!(field(&mut app, "changes"), "0");
    assert!(rows(&mut app).join("\n").contains("Other"));
}

#[test]
fn a_hard_link_write_cannot_redirect_undo_to_a_replacement() {
    alias_write(false);
}

#[test]
fn an_attached_write_cannot_redirect_undo_to_a_replacement() {
    alias_write(true);
}

#[test]
fn a_peer_schema_change_updates_the_table_list_beside_query_results() {
    let (mut d, mut app, _root, db) = open("peer-schema");
    ex(&mut d, &mut app, "sqlite query SELECT 42");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "tab new");
    d.settle(&mut app);
    ex(&mut d, &mut app, &format!("sqlite {}", db.display()));
    settle(&mut d, &mut app);
    ex(
        &mut d,
        &mut app,
        "sqlite query CREATE TABLE fresh (name TEXT)",
    );
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "tab goto 1");
    settle(&mut d, &mut app);
    assert!(rows(&mut app).join("\n").contains("42"));
    assert!(
        lua(
            &mut app,
            r#"kawoosh.echo(table.concat(kawoosh.sqlite_pane.state().tables, ","))"#
        )
        .contains("fresh")
    );
}

#[test]
fn a_direct_pane_write_returns_to_the_browsed_table() {
    let (mut d, mut app, _root, _db) = open("direct-pane-write");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "lo");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "order"), "name");
    lua(
        &mut app,
        "kawoosh.sqlite_pane.run([[UPDATE items SET qty=123 WHERE id=1]])",
    );
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "table"), "items");
    assert_eq!(field(&mut app, "order"), "name");
    assert!(rows(&mut app).join("\n").contains("123"));
}

#[test]
fn audit_undo_on_table_with_unrelated_replace_policy() {
    let (mut d, mut app, _root, db) = open("books-audit");
    rusqlite::Connection::open(&db).unwrap().execute_batch(
        "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT UNIQUE, reference TEXT UNIQUE ON CONFLICT REPLACE, gross INT AS (amount * 2));
         INSERT INTO invoices VALUES(1,100,'ABC');
         CREATE TABLE dirty(id INTEGER PRIMARY KEY);
         CREATE TRIGGER mark AFTER UPDATE ON invoices BEGIN
           INSERT OR IGNORE INTO dirty VALUES(NEW.id);
         END;").unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    d.press(&mut app, "lc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT amount FROM invoices"), "200");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT amount FROM invoices"),
        "100",
        "{}",
        field(&mut app, "error")
    );
}

#[test]
fn edit_on_second_page_stays_on_the_invoice_with_audit() {
    let (mut d, mut app, _root, db) = open("books-page");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT);
         WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n<15)
         INSERT INTO invoices SELECT n, n*10 FROM c;
         CREATE TABLE audit(id INT);
         CREATE TRIGGER mark AFTER UPDATE ON invoices BEGIN
           INSERT INTO audit VALUES(NEW.id);
         END;",
        )
        .unwrap();
    ex(&mut d, &mut app, "set sqlite.rows=10");
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    for _ in 0..2 {
        d.press(&mut app, "G");
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "value"), "15");
    d.press(&mut app, "lc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT amount FROM invoices WHERE id=15"), "200");
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    let amounts = value(
        &db,
        "SELECT group_concat(id||'='||coalesce(amount,'NULL'),',') FROM invoices WHERE id IN (10,15)",
    );
    assert_eq!(amounts, "10=100,15=NULL");
}

#[test]
fn relinked_peer_cannot_undo_onto_replacement() {
    let (mut d, mut app, root, db) = open("books-peer");
    let other = root.join("other.db");
    std::fs::copy(&db, &other).unwrap();
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "lllc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "changes"), "1");
    ex(&mut d, &mut app, "tab new");
    d.settle(&mut app);
    ex(&mut d, &mut app, &format!("sqlite {}", other.display()));
    settle(&mut d, &mut app);
    std::fs::rename(&other, root.join("backup.db")).unwrap();
    std::fs::hard_link(&db, &other).unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(
        &mut d,
        &mut app,
        "sqlite query INSERT OR REPLACE INTO items(id,name,qty) VALUES(1,'Other',200)",
    );
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT name FROM items WHERE id=1"), "Other");
    ex(&mut d, &mut app, "tab goto 1");
    settle(&mut d, &mut app);
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT qty FROM items WHERE id=1"), "200");
}
#[test]
fn undo_after_an_audit_refresh_follows_the_sorted_invoice() {
    let (mut d, mut app, _root, db) = open("audit-sort");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT);
         INSERT INTO invoices VALUES(1,100),(2,150);
         CREATE TABLE audit(id INT);
         CREATE TRIGGER mark AFTER UPDATE ON invoices BEGIN
           INSERT INTO audit VALUES(NEW.id);
         END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    for keys in ["lo", "c<C-w>200<CR>", "u", "x"] {
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    assert_eq!(
        value(
            &db,
            "SELECT coalesce(amount,'NULL') FROM invoices WHERE id=1"
        ),
        "NULL"
    );
    assert_eq!(value(&db, "SELECT amount FROM invoices WHERE id=2"), "150");
}

#[test]
fn a_grid_edit_cannot_replace_a_row_in_a_trigger_target() {
    let (mut d, mut app, _root, db) = open("cross-replace");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT, reference TEXT UNIQUE ON CONFLICT REPLACE);
         INSERT INTO invoices VALUES(1,100,'INV-100'),(2,200,'INV-200');",
    )
    .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    // Even tables and triggers added since the browse must be covered.
    conn.execute_batch(
        "CREATE TABLE charges(id INTEGER PRIMARY KEY, value INT UNIQUE ON CONFLICT REPLACE);
         INSERT INTO charges VALUES(1,100),(2,200);
         CREATE TRIGGER mirror AFTER UPDATE OF amount ON invoices BEGIN
           UPDATE charges SET value=NEW.amount WHERE id=NEW.id;
         END;",
    )
    .unwrap();
    d.press(&mut app, "lc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert!(field(&mut app, "error").contains("rolled back"));
    assert_eq!(field(&mut app, "changes"), "0");
    assert_eq!(value(&db, "SELECT count(*) FROM charges"), "2");
    assert_eq!(value(&db, "SELECT value FROM charges WHERE id=1"), "100");
    assert_eq!(value(&db, "SELECT amount FROM invoices WHERE id=1"), "100");
}

#[test]
fn a_refresh_between_a_sorted_write_and_its_reply_keeps_the_row_key() {
    let (mut d, mut app, _root, db) = open("sorted-refresh");
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "llo");
    settle(&mut d, &mut app);
    d.press(&mut app, "j");
    assert_eq!(field(&mut app, "value"), "2.25");
    // Run the real SQL. Deliver the schema refresh before the write
    // reply, then deliver the stale refreshed page after the write.
    lua(
        &mut app,
        r#"local db = kawoosh.sqlite
           local query = db.query
           db.query = function(path, sql, params, opts, done)
             return query(path, sql, params, opts, function(...)
               local args = table.pack(...)
               local key = opts.cell_edit and "write_reply" or "page_reply"
               db[key] = function() done(table.unpack(args, 1, args.n)) end
               if key == "page_reply" then db.query = query end
             end)
           end"#,
    );
    d.press(&mut app, "xr");
    d.settle(&mut app);
    assert_eq!(value(&db, "SELECT price FROM items WHERE id=2"), "NULL");
    lua(
        &mut app,
        "kawoosh.sqlite.write_reply(); kawoosh.sqlite.page_reply()",
    );
    settle(&mut d, &mut app);
    assert_eq!(shown(&mut app), "grid items 1 3");
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT price FROM items WHERE id=1"), "1.5");
}

#[test]
fn a_trigger_cannot_silently_replace_another_invoice() {
    let (mut d, mut app, _root, db) = open("audit-replace");
    rusqlite::Connection::open(&db).unwrap().execute_batch(
        "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT, reference TEXT UNIQUE ON CONFLICT REPLACE);
         INSERT INTO invoices VALUES(1,100,'INV-100'),(2,200,'INV-200');
         CREATE TRIGGER reference AFTER UPDATE OF amount ON invoices BEGIN
           UPDATE invoices SET reference='INV-'||NEW.amount WHERE id=NEW.id;
         END;").unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    d.press(&mut app, "lc<C-w>200<CR>");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, "SELECT count(*) FROM invoices"), "2");
    assert_eq!(value(&db, "SELECT amount FROM invoices WHERE id=1"), "100");
}

#[test]
fn rekey_undo_follows_the_invoice_when_a_trigger_reuses_its_old_id() {
    let (mut d, mut app, _root, db) = open("rekey-undo-audit");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT);
         INSERT INTO invoices VALUES(1,100),(2,150);
         CREATE TABLE audit(id INT);
         CREATE TRIGGER mark AFTER UPDATE OF id ON invoices BEGIN
           INSERT INTO audit VALUES(NEW.id);
           INSERT INTO invoices SELECT OLD.id,999 WHERE NEW.id=1;
         END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    d.press(&mut app, "c<C-w>3<CR>");
    settle(&mut d, &mut app);
    assert_eq!(field(&mut app, "value"), "3");
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    let selected = field(&mut app, "value");
    d.press(&mut app, "lx");
    settle(&mut d, &mut app);
    let amounts = value(
        &db,
        "SELECT group_concat(id||'='||coalesce(amount,'NULL'),',' ORDER BY id) FROM invoices",
    );
    assert_eq!(
        (selected.as_str(), amounts.as_str()),
        ("1", "1=NULL,2=150,3=999")
    );
}

#[test]
fn undo_in_another_table_cannot_transfer_the_selection_to_a_replacement() {
    check_selection_after_replacement(false);
}

#[test]
fn queued_undo_keeps_watching_the_selection_while_its_page_is_pending() {
    check_selection_after_replacement(true);
}

fn check_selection_after_replacement(queued: bool) {
    let (mut d, mut app, db) = undo_with_trigger(queued, "DELETE FROM items WHERE id=1");
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT qty FROM items WHERE name='Other'"),
        "200"
    );
    assert!(field(&mut app, "status").contains("select a cell"));
    d.press(&mut app, "hlx");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT qty FROM items WHERE name='Other'"),
        "NULL"
    );
}

#[test]
fn queued_undo_follows_a_moved_row_when_its_key_is_reused() {
    let (mut d, mut app, db) = undo_with_trigger(true, "UPDATE items SET id=4 WHERE id=1");
    assert_eq!(field(&mut app, "value"), "10");
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(
        value(&db, "SELECT qty FROM items WHERE name='apple'"),
        "NULL"
    );
    assert_eq!(
        value(&db, "SELECT qty FROM items WHERE name='Other'"),
        "200"
    );
}

fn undo_with_trigger(queued: bool, action: &str) -> (Drive, Kawoosh, std::path::PathBuf) {
    let (mut d, mut app, _root, db) =
        open(&format!("replacement-{:?}", std::thread::current().id()));
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TRIGGER replace_item AFTER UPDATE OF v ON codes WHEN NEW.v=1 BEGIN
               {action};
               INSERT INTO items(id,name,qty) VALUES(1,'Other',200);
             END;"
        ))
        .unwrap();
    ex(&mut d, &mut app, "sqlite browse codes");
    settle(&mut d, &mut app);
    d.press(&mut app, "llc<C-w>300<CR>");
    settle(&mut d, &mut app);
    if queued {
        d.press(&mut app, "c<C-w>400<CR>");
        settle(&mut d, &mut app);
        assert_eq!(field(&mut app, "changes"), "2");
    }
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    if queued {
        // Force the second undo to queue before the first write completes.
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        app.jobs_inline = false;
        d.press(&mut app, "llluu");
        d.frame(&mut app);
        writer.execute_batch("ROLLBACK").unwrap();
        d.settle(&mut app);
        app.jobs_inline = true;
    } else {
        d.press(&mut app, "lllu");
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "changes"), "0");
    assert_eq!(
        value(&db, "SELECT qty FROM items WHERE name='Other'"),
        "200"
    );
    (d, app, db)
}

#[test]
fn a_trigger_replacing_a_virtual_row_requires_a_new_selection() {
    let (mut d, mut app, _root, db) = open("visible-fts");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE VIRTUAL TABLE docs USING fts5(owner,body);
         INSERT INTO docs(rowid,owner,body) VALUES(1,'Alpha','orig');
         CREATE TRIGGER replace_doc AFTER UPDATE OF qty ON items WHEN NEW.qty=10
         BEGIN INSERT OR REPLACE INTO docs(rowid,owner,body) VALUES(1,'Other','new'); END;",
        )
        .unwrap();
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse items");
    settle(&mut d, &mut app);
    d.press(&mut app, "lllc<C-w>42<CR>");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse docs");
    settle(&mut d, &mut app);
    d.press(&mut app, "lu");
    settle(&mut d, &mut app);
    let body = "SELECT body FROM docs WHERE owner='Other'";
    assert_eq!(value(&db, body), "new");
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, body), "new");
    assert!(field(&mut app, "status").contains("select a cell"));
    d.press(&mut app, "hlx");
    settle(&mut d, &mut app);
    assert_eq!(value(&db, body), "NULL");
}

#[test]
fn sorting_and_editing_across_a_page_boundary_keeps_each_row_once() {
    let (mut d, mut app, _root, db) = open("sorted-page");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE invoices(id INTEGER PRIMARY KEY, amount INT);
         WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n<15)
         INSERT INTO invoices SELECT n, n*10 FROM c;",
        )
        .unwrap();
    ex(&mut d, &mut app, "set sqlite.rows=10");
    d.press(&mut app, "r");
    settle(&mut d, &mut app);
    ex(&mut d, &mut app, "sqlite browse invoices");
    settle(&mut d, &mut app);
    for keys in ["l", "o", "c<C-w>200<CR>"] {
        d.press(&mut app, keys);
        settle(&mut d, &mut app);
    }
    assert_eq!(field(&mut app, "rows"), "10");
    assert_eq!(value(&db, "SELECT amount FROM invoices WHERE id=1"), "200");
    d.press(&mut app, "x");
    settle(&mut d, &mut app);
    assert!(field(&mut app, "status").contains("select a cell"));
    for _ in 0..2 {
        d.press(&mut app, "G");
        settle(&mut d, &mut app);
    }
    let amounts: Vec<_> = rows(&mut app)
        .iter()
        .skip(1)
        .map(|r| {
            r.split('│')
                .next_back()
                .unwrap()
                .trim()
                .parse::<i32>()
                .unwrap()
        })
        .collect();
    assert_eq!(
        amounts,
        (2..=15).map(|n| n * 10).chain([200]).collect::<Vec<_>>()
    );
    d.press(&mut app, "u");
    settle(&mut d, &mut app);
    assert_eq!(shown(&mut app), "grid invoices 1 2");
    assert_eq!(field(&mut app, "value"), "10");
}
