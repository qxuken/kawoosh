//! A user's SQLite database, for the database pane
//! (docs/design/sqlite.md, `kawoosh/lua/sqlite.lua` over
//! `kawoosh.sqlite`): what tables it has, a query run, a value as it
//! is. Every call opens the file for itself and closes it after
//! (Decision 2) — nothing is held across frames, and what comes back
//! is what the file says now. Run on the io thread; a long query holds
//! that thread, not the frame.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};

/// What the file's first sixteen bytes say when it is a database.
const MAGIC: &[u8; 16] = b"SQLite format 3\0";
const BUSY: Duration = Duration::from_secs(1);

/// A value as SQLite holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    /// Displayed as bytes, but must retain TEXT affinity when rebound.
    RawText(Vec<u8>),
    Blob(Vec<u8>),
    /// A blob longer than the query's `blob_cap`: its first bytes and
    /// its whole length. Shown, never bound: a cut blob written back
    /// would lose the rest, so binding one is an error.
    Cut {
        raw_text: bool,
        head: Vec<u8>,
        size: usize,
        fingerprint: [u8; 32],
    },
}

/// Compare a displayed prefix with a later full read without retaining
/// every BLOB on the page.
pub fn blob_fingerprint(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

impl Value {
    /// A blob — or text that is not UTF-8, kept as bytes — `cap` bytes
    /// at most: a longer one [`Value::Cut`].
    fn of(v: ValueRef<'_>, cap: Option<usize>) -> Value {
        let bytes = match v {
            ValueRef::Blob(b) => b,
            ValueRef::Text(t) if std::str::from_utf8(t).is_err() => t,
            v => return Value::from(v),
        };
        match cap {
            Some(cap) if bytes.len() > cap => Value::Cut {
                raw_text: matches!(v, ValueRef::Text(_)),
                head: bytes[..cap].to_vec(),
                size: bytes.len(),
                fingerprint: blob_fingerprint(bytes),
            },
            _ => Value::from(v),
        }
    }
}

impl From<ValueRef<'_>> for Value {
    fn from(v: ValueRef<'_>) -> Self {
        match v {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(i) => Value::Integer(i),
            ValueRef::Real(r) => Value::Real(r),
            // Text that is not UTF-8 is kept as what it is: bytes.
            ValueRef::Text(t) => match std::str::from_utf8(t) {
                Ok(s) => Value::Text(s.to_string()),
                Err(_) => Value::RawText(t.to_vec()),
            },
            ValueRef::Blob(b) => Value::Blob(b.to_vec()),
        }
    }
}

impl rusqlite::ToSql for Value {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        use rusqlite::types::ToSqlOutput;
        Ok(match self {
            Value::Null => ToSqlOutput::Borrowed(ValueRef::Null),
            Value::Integer(i) => ToSqlOutput::Borrowed(ValueRef::Integer(*i)),
            Value::Real(r) => ToSqlOutput::Borrowed(ValueRef::Real(*r)),
            Value::Text(t) => ToSqlOutput::Borrowed(ValueRef::Text(t.as_bytes())),
            Value::RawText(t) => ToSqlOutput::Borrowed(ValueRef::Text(t)),
            Value::Blob(b) => ToSqlOutput::Borrowed(ValueRef::Blob(b)),
            Value::Cut { size, .. } => {
                return Err(rusqlite::Error::ToSqlConversionFailure(
                    format!(
                        "a blob of {size} bytes cut for showing is not bound: its whole is not here"
                    )
                    .into(),
                ));
            }
        })
    }
}

/// What a query gave: the columns and rows of the last statement that
/// had columns, how many rows every statement changed, whether the
/// rows were cut at the cap, and the time taken.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub truncated: bool,
    pub changes: usize,
    /// A batch may change row identities even if its final query is a SELECT.
    pub writable: bool,
    pub ms: f64,
}

/// A column of a table, as `PRAGMA table_xinfo` says, including generated columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    /// The declared type, `""` when none.
    pub kind: String,
    pub notnull: bool,
    /// Its place in the primary key, from 1; 0 when not in it.
    pub pk: i64,
    pub default: Option<String>,
}

/// A table or a view.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub name: String,
    /// `table` or `view`.
    pub kind: String,
    /// Its row count; `None` when the count could not be read (a
    /// view over something missing).
    pub rows: Option<i64>,
    pub without_rowid: bool,
    pub virtual_table: bool,
    pub rtree: bool,
    /// Conservative check for ON CONFLICT REPLACE, allowing SQL comments
    /// and arbitrary whitespace between the keywords.
    pub may_replace: bool,
    /// CREATE statement at browse time. A migration can change what rowid names.
    pub definition: String,
    pub columns: Vec<Column>,
}

/// What a database has: its tables and views in the order
/// `sqlite_master` lists them, and the file's size as its pages say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    pub tables: Vec<Table>,
    pub bytes: u64,
}

/// Whether the file's head says it is a database — sixteen bytes
/// read, the rest left alone.
pub fn is_sqlite(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 16];
    f.read_exact(&mut head).is_ok() && &head == MAGIC
}

/// Identity across renames and hard links. On Unix use stat because
/// closing a second descriptor can release SQLite's process locks.
pub fn file_id(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        Some(format!("{}:{}", m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        let file = std::fs::File::open(path).ok()?;
        let (volume, index) = crate::fs::file_identity(&file).ok()?;
        Some(format!("{volume}:{index}"))
    }
    #[cfg(not(any(unix, windows)))]
    None
}

fn open(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err(format!("{}: no such file", path.display()));
    }
    // Without CREATE: a path that is not there is an error, not a new
    // database. A file the user cannot write is opened read-only by
    // SQLite's own rule.
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    conn.busy_timeout(BUSY).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// `sql` run against the database at `path`: every statement in it in
/// turn, `params` bound by position to each, the rows of the last
/// statement with columns kept up to `cap` of them (`truncated` when
/// there were more), a blob longer than `blob_cap` cut ([`Value::Cut`]),
/// the changes summed. An error is SQLite's words.
pub fn query(
    path: &Path,
    sql: &str,
    params: &[Value],
    cap: usize,
    blob_cap: Option<usize>,
) -> Result<Rows, String> {
    query_file(path, sql, params, cap, blob_cap, None)
}

/// Recheck the grid's file on the worker after opening it, before any SQL.
pub fn query_file(
    path: &Path,
    sql: &str,
    params: &[Value],
    cap: usize,
    blob_cap: Option<usize>,
    expected: Option<&str>,
) -> Result<Rows, String> {
    run(path, sql, params, cap, blob_cap, expected, false)
}

/// Run the grid's edit, tracking triggers and readback under one writer
/// lock. Read the live schema here, since a trigger or a second table
/// could have changed since the grid opened.
pub fn edit_cell(
    path: &Path,
    sql: &str,
    params: &[Value],
    cap: usize,
    expected: Option<&str>,
) -> Result<Rows, String> {
    run(path, sql, params, cap, None, expected, true)
}

// An outer UPDATE OR ABORT would override an audit trigger's INSERT OR
// IGNORE. Count rows in every table with a REPLACE policy instead. With
// recursive triggers disabled, explicit inserts/deletes update the count
// but a REPLACE's implicit delete does not. This also covers cascades.
fn watch_replacements(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut tables = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT name, sql FROM main.sqlite_schema WHERE type='table' AND sql LIKE '%REPLACE%'",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if may_replace(&row.get::<_, String>(1)?) {
            tables.push(quote(&row.get::<_, String>(0)?));
        }
    }
    for (i, name) in tables.iter().enumerate() {
        conn.execute_batch(&format!(
            "CREATE TEMP TABLE kawoosh_count_{i} AS SELECT count(*) AS n FROM main.{name};
             CREATE TEMP TRIGGER count_insert_{i} AFTER INSERT ON main.{name}
               BEGIN UPDATE kawoosh_count_{i} SET n=n+1; END;
             CREATE TEMP TRIGGER count_delete_{i} AFTER DELETE ON main.{name}
               BEGIN UPDATE kawoosh_count_{i} SET n=n-1; END;"
        ))?;
    }
    Ok(tables)
}

fn run(
    path: &Path,
    sql: &str,
    params: &[Value],
    cap: usize,
    blob_cap: Option<usize>,
    expected: Option<&str>,
    cell: bool,
) -> Result<Rows, String> {
    let started = Instant::now();
    let conn = open(path)?;
    if expected.is_some() && file_id(path).as_deref() != expected {
        return Err("database changed · refresh before editing".into());
    }
    let tables = if cell {
        conn.execute_batch("PRAGMA recursive_triggers=OFF; BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        watch_replacements(&conn).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    let mut out = Rows::default();
    let mut batch = rusqlite::Batch::new(&conn, sql);
    let mut any = false;
    while let Some(mut stmt) = batch.next().map_err(|e| e.to_string())? {
        any = true;
        out.writable |= !stmt.readonly();
        let bound: Vec<&dyn rusqlite::ToSql> = params
            .iter()
            .take(stmt.parameter_count())
            .map(|v| v as &dyn rusqlite::ToSql)
            .collect();
        if stmt.column_count() == 0 {
            out.changes += stmt.execute(bound.as_slice()).map_err(|e| e.to_string())?;
            continue;
        }
        let columns: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
        let n = columns.len();
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut got = stmt.query(bound.as_slice()).map_err(|e| e.to_string())?;
        while let Some(row) = got.next().map_err(|e| e.to_string())? {
            if rows.len() >= cap {
                truncated = true;
                break;
            }
            let mut vals = Vec::with_capacity(n);
            for i in 0..n {
                vals.push(Value::of(
                    row.get_ref(i).map_err(|e| e.to_string())?,
                    blob_cap,
                ));
            }
            rows.push(vals);
        }
        drop(got);
        // A statement that writes through a RETURNING clause has rows
        // and changes both.
        out.changes += conn.changes() as usize * usize::from(!stmt.readonly());
        out.columns = columns;
        out.rows = rows;
        out.truncated = truncated;
    }
    if !any {
        return Err("nothing to run".into());
    }
    if cell {
        for (i, name) in tables.iter().enumerate() {
            let check = format!(
                "SELECT (SELECT count(*) FROM main.{name}) = (SELECT n FROM temp.kawoosh_count_{i})"
            );
            if !conn
                .query_row(&check, [], |r| r.get::<_, bool>(0))
                .map_err(|e| e.to_string())?
            {
                // Dropping the connection rolls back the edit and its triggers.
                return Err(format!("edit rolled back · implicit replacement in {name}"));
            }
        }
        conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
    }
    out.ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(out)
}

/// A name quoted as an identifier: `"a""b"`.
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

// An outer UPDATE OR ABORT also overrides a trigger's INSERT OR IGNORE.
// Look for the clause outside quoted names, strings and comments. Doubled
// quotes split a literal into adjacent opaque tokens, which works here too.
fn may_replace(definition: &str) -> bool {
    use std::sync::LazyLock;
    static TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"--[^\n]*|(?s:/\*.*?\*/)|'[^']*'|"[^"]*"|`[^`]*`|\[[^\]]*\]|[a-zA-Z0-9_$\x80-\x{10ffff}]+|\S"#,
        ).unwrap()
    });
    let (mut on, mut on_conflict) = (false, false);
    for token in TOKEN.find_iter(definition) {
        let word = token.as_str();
        if word.starts_with("--") || word.starts_with("/*") {
            continue;
        }
        if on_conflict && word.eq_ignore_ascii_case("REPLACE") {
            return true;
        }
        on_conflict = on && word.eq_ignore_ascii_case("CONFLICT");
        on = word.eq_ignore_ascii_case("ON");
    }
    false
}

/// The database's tables and views, each with its columns and its row
/// count, and the file's size.
pub fn schema(path: &Path) -> Result<Schema, String> {
    let conn = open(path)?;
    let mut out = Schema::default();
    let page: i64 = conn
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .unwrap_or(0);
    let count: i64 = conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap_or(0);
    out.bytes = (page.max(0) as u64) * (count.max(0) as u64);
    // A real table called pragma_table_list shadows the table-valued
    // function. Read the pragma directly, including RTree shadow tables.
    let metadata = conn
        .prepare("PRAGMA main.table_list")
        .map_err(|e| e.to_string())?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                (r.get::<_, String>(2)?, r.get::<_, bool>(4)?),
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<std::collections::HashMap<_, _>, _>>()
        .map_err(|e| e.to_string())?;
    let listed = conn
        .prepare(
            "SELECT type, name, coalesce(sql,'') FROM main.sqlite_master
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'
             ORDER BY type, name",
        )
        .map_err(|e| e.to_string())?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for (kind, name, definition) in listed {
        let Some((table_type, without_rowid)) = metadata.get(&name) else {
            return Err(format!("schema changed while reading {name}"));
        };
        let without_rowid = *without_rowid;
        let virtual_table = table_type == "virtual";
        let rtree = virtual_table
            && metadata
                .get(&format!("{name}_node"))
                .is_some_and(|(ty, _)| ty == "shadow");
        let rows = conn
            .query_row(&format!("SELECT count(*) FROM {}", quote(&name)), [], |r| {
                r.get::<_, i64>(0)
            })
            .ok();
        let mut columns = Vec::new();
        // Generated columns can shadow SQLite's built-in rowid aliases.
        if let Ok(mut info) = conn.prepare(&format!("PRAGMA table_xinfo({})", quote(&name))) {
            let got = info.query_map([], |r| {
                Ok(Column {
                    name: r.get(1)?,
                    kind: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    notnull: r.get::<_, i64>(3)? != 0,
                    default: r.get(4)?,
                    pk: r.get(5)?,
                })
            });
            if let Ok(got) = got {
                columns = got.flatten().collect();
            }
        }
        out.tables.push(Table {
            name,
            kind,
            rows,
            without_rowid,
            rtree,
            virtual_table,
            may_replace: may_replace(&definition),
            definition,
            columns,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_policy_matches_sql_keywords_only() {
        assert!(may_replace(
            "CREATE TABLE t (id PRIMARY KEY on/**/conflict -- c\nRePlace)"
        ));
        for body in [
            "conflict_count, replacement_count",
            "id PRIMARY KEY ON CONFLICT IGNORE, replacement TEXT",
            "id PRIMARY KEY /* ON CONFLICT REPLACE */",
            "name TEXT DEFAULT 'it''s ON CONFLICT REPLACE'",
            r#""ON CONFLICT REPLACE", [on conflict replace], `On Conflict Replace`"#,
        ] {
            assert!(!may_replace(&format!("CREATE TABLE t ({body})")), "{body}");
        }
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kawoosh-sqlite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT NOT NULL, age INTEGER, note);
             INSERT INTO people (name, age, note) VALUES ('ann', 31, NULL), ('bob', 44, x'0102');
             CREATE TABLE pairs (a TEXT, b TEXT, PRIMARY KEY (a, b)) WITHOUT ROWID;
             CREATE VIEW adults AS SELECT name FROM people WHERE age >= 40;",
        )
        .unwrap();
        path
    }

    #[test]
    fn queued_updates_refuse_a_different_file_at_the_same_path() {
        let path = fixture("queued-relink");
        let original = file_id(&path).unwrap();
        std::fs::rename(&path, path.with_extension("old")).unwrap();
        std::fs::copy(path.with_extension("old"), &path).unwrap();
        let result = query_file(
            &path,
            "CREATE TABLE unexpected(id)",
            &[],
            1,
            None,
            Some(&original),
        );
        assert!(result.unwrap_err().contains("database changed"));
        assert!(
            !schema(&path)
                .unwrap()
                .tables
                .iter()
                .any(|t| t.name == "unexpected")
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn schema_metadata_cannot_be_shadowed_by_a_user_table() {
        let path = fixture("schema-shadow");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE pragma_table_list(label TEXT);
             CREATE VIRTUAL TABLE places USING rtree(id, x0, x1);",
            )
            .unwrap();
        let s = schema(&path).unwrap();
        let table = |name| s.tables.iter().find(|t| t.name == name).unwrap();
        assert!(table("pairs").without_rowid);
        assert!(table("places").rtree);
        assert!(!table("pragma_table_list").virtual_table);
    }

    #[test]
    fn the_head_says_what_it_is_and_the_schema_lists_the_tables() {
        let path = fixture("schema");
        assert!(is_sqlite(&path));
        assert!(!is_sqlite(&path.with_file_name("none.db")));
        let s = schema(&path).unwrap();
        let names: Vec<(&str, &str, Option<i64>)> = s
            .tables
            .iter()
            .map(|t| (t.kind.as_str(), t.name.as_str(), t.rows))
            .collect();
        assert_eq!(
            names,
            vec![
                ("table", "pairs", Some(0)),
                ("table", "people", Some(2)),
                ("view", "adults", Some(1)),
            ]
        );
        let people = &s.tables[1];
        assert!(!people.without_rowid);
        assert!(s.tables[0].without_rowid);
        let cols: Vec<(&str, &str, i64)> = people
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.kind.as_str(), c.pk))
            .collect();
        assert_eq!(
            cols,
            vec![
                ("id", "INTEGER", 1),
                ("name", "TEXT", 0),
                ("age", "INTEGER", 0),
                ("note", "", 0)
            ]
        );
        assert!(people.columns[1].notnull);
        assert!(s.bytes > 0);
    }

    #[test]
    fn a_query_gives_typed_rows_runs_several_statements_and_is_capped() {
        let path = fixture("query");
        let r = query(
            &path,
            "SELECT id, name, age, note FROM people ORDER BY id",
            &[],
            10,
            None,
        )
        .unwrap();
        assert_eq!(r.columns, vec!["id", "name", "age", "note"]);
        assert_eq!(
            r.rows[0],
            vec![
                Value::Integer(1),
                Value::Text("ann".into()),
                Value::Integer(31),
                Value::Null
            ]
        );
        assert_eq!(r.rows[1][3], Value::Blob(vec![1, 2]));
        assert!(!r.truncated);
        assert_eq!(r.changes, 0);
        // The cap.
        let r = query(&path, "SELECT * FROM people", &[], 1, None).unwrap();
        assert_eq!(r.rows.len(), 1);
        assert!(r.truncated);
        // Several statements: the rows are the last one's with columns,
        // the changes every one's.
        let r = query(
            &path,
            "UPDATE people SET age = age + 1; SELECT age FROM people ORDER BY id; INSERT INTO people (name) VALUES ('cy')",
            &[],
            10,
            None,
        )
        .unwrap();
        assert_eq!(r.changes, 3);
        assert_eq!(
            r.rows,
            vec![vec![Value::Integer(32)], vec![Value::Integer(45)]]
        );
        // Parameters, and affinity typing a text into an INTEGER column.
        let r = query(
            &path,
            "UPDATE people SET age = ?1 WHERE rowid = ?2",
            &[Value::Text("50".into()), Value::Integer(1)],
            10,
            None,
        )
        .unwrap();
        assert_eq!(r.changes, 1);
        let r = query(&path, "SELECT age FROM people WHERE id = 1", &[], 10, None).unwrap();
        assert_eq!(r.rows[0][0], Value::Integer(50));
        // An error is SQLite's words; nothing to run is said.
        let e = query(&path, "SELEC 1", &[], 10, None).unwrap_err();
        assert!(e.contains("syntax error"), "{e}");
        assert_eq!(
            query(&path, "  ", &[], 10, None).unwrap_err(),
            "nothing to run"
        );
        // A path that is not there is not made.
        let gone = path.with_file_name("none.db");
        assert!(query(&gone, "SELECT 1", &[], 1, None).is_err());
        assert!(!gone.exists());
    }

    /// A blob past `blob_cap` comes back cut — its first bytes and its
    /// length — one within it whole; and a cut one is never bound, so
    /// it cannot be written back short.
    #[test]
    fn a_long_blob_is_cut_and_a_cut_one_is_not_bound() {
        let path = fixture("cut");
        query(
            &path,
            "UPDATE people SET note = zeroblob(10000) WHERE id = 1",
            &[],
            1,
            None,
        )
        .unwrap();
        let r = query(
            &path,
            "SELECT note FROM people ORDER BY id",
            &[],
            10,
            Some(4096),
        )
        .unwrap();
        assert_eq!(
            r.rows[0][0],
            Value::Cut {
                raw_text: false,
                head: vec![0; 4096],
                size: 10000,
                fingerprint: blob_fingerprint(&[0; 10000]),
            }
        );
        assert_eq!(
            r.rows[1][0],
            Value::Blob(vec![1, 2]),
            "within the cap, whole"
        );
        let cut = r.rows[0][0].clone();
        let e = query(
            &path,
            "UPDATE people SET note = ?1 WHERE id = 2",
            &[cut],
            1,
            None,
        )
        .unwrap_err();
        assert!(e.contains("not bound"), "{e}");
        let r = query(&path, "SELECT note FROM people WHERE id = 2", &[], 1, None).unwrap();
        assert_eq!(r.rows[0][0], Value::Blob(vec![1, 2]), "nothing written");
    }
}
