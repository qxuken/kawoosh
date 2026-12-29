//! The store (mvp.md Decision 7): SQLite via rusqlite, bundled. Sessions
//! (the layout as JSON), the memory (memory.md: a `moments` row per
//! subject attended and a `recent` ring of the transitions between
//! them), histories (a buffer's undo tree, and its unsaved text while
//! it has one, kui.md D11), and a namespaced KV table plugins get in
//! one line — `kawoosh.store("myplugin")`. Synchronous on the main
//! thread: every write is a row, and a row is microseconds — a
//! history's is its text, which the app keeps small. WAL, so a write
//! is one transaction that is on disk whole or not at all, and a crash
//! mid-write leaves the row as it was. Two windows on one db: a
//! moment's counters are written as increments (`flush_moments`), so
//! neither window loses the other's, and a writer that meets the lock
//! waits [`BUSY_MS`] and then gets `SQLITE_BUSY` back to try again
//! later with what it still holds.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

/// How long a write waits for another connection's lock before it
/// gives up with `SQLITE_BUSY` (memory.md Decision 3).
pub const BUSY_MS: u64 = 250;

/// How long an accepted completion is remembered unaccepted: past it,
/// halved some thirteen times, it weighs nothing.
const COMPLETION_KEEP_SECS: i64 = 90 * 86_400;

/// A stored command submission. A private or malformed marker blocks
/// replay even in a legacy store with no corresponding counter file.
#[derive(Default)]
pub struct ReplayToken {
    pub order: u64,
    pub digest: Option<String>,
}

pub struct Store {
    conn: Connection,
}

/// A moment's identity: its kind, its subject and the workspace it was
/// made under (memory.md Decision 1).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MomentKey {
    pub kind: String,
    pub subject: String,
    pub workspace: String,
}

impl MomentKey {
    pub fn new(kind: &str, subject: &str, workspace: &str) -> Self {
        Self {
            kind: kind.into(),
            subject: subject.into(),
            workspace: workspace.into(),
        }
    }
}

/// A moment's row as the store lists it: its header — never a text's
/// bytes, only their count and first line (memory.md Decision 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MomentRow {
    pub key: MomentKey,
    pub first_at: i64,
    pub last_at: i64,
    pub visits: i64,
    pub dwell_ms: i64,
    pub edits: i64,
    pub yanks: i64,
    /// 0 for not pinned; else the pin's ordinal (Decision 5).
    pub pinned: i64,
    /// JSON: what the kind carries besides.
    pub meta: String,
    /// A text moment's bytes, counted.
    pub text_len: Option<usize>,
    /// A text moment's first line, up to [`TEXT_HEAD`] bytes.
    pub text_head: Option<String>,
}

/// How much of a text's first line a row carries.
pub const TEXT_HEAD: usize = 200;

/// What happened to a subject since the last flush: counters to add,
/// and what to set (memory.md Decision 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MomentDelta {
    pub visits: i64,
    pub dwell_ms: i64,
    pub edits: i64,
    pub yanks: i64,
    /// When the subject was first and last attended in this delta.
    pub first_at: i64,
    pub last_at: i64,
    /// Set when given; the row keeps its own otherwise.
    pub meta: Option<String>,
    /// A text moment's bytes, written once.
    pub text: Option<Vec<u8>>,
}

/// One row of the ring: a visit, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingRow {
    pub at: i64,
    pub key: MomentKey,
}

/// What the memory holds that the store does not yet (memory.md
/// Decision 3): a delta per subject since the last flush, and the ring
/// rows pending, in order. Shared between the shell's `moments.rs`,
/// which writes it, and the Lua runtime, which folds it into what
/// `kawoosh.memory { … }` answers — so a file opened a moment ago has
/// its row before the flush.
#[derive(Clone, Debug, Default)]
pub struct PendingMoments {
    pub deltas: std::collections::HashMap<MomentKey, MomentDelta>,
    pub ring: Vec<RingRow>,
}

/// A query over the moments (`kawoosh.memory { … }`, the pane).
#[derive(Clone, Debug, Default)]
pub struct MomentQuery<'a> {
    pub kind: Option<&'a str>,
    /// `Some("")` for moments made outside any workspace; `None` for
    /// every workspace.
    pub workspace: Option<&'a str>,
    pub subject: Option<&'a str>,
    /// Rows attended since this time.
    pub since: Option<i64>,
    pub pinned: bool,
    pub limit: usize,
}

/// `$XDG_DATA_HOME/kawoosh/state.db`, else `~/.local/share/kawoosh/state.db`.
pub fn state_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("KAWOOSH_STATE") {
        return Some(PathBuf::from(p));
    }
    Some(crate::fs::data_dir()?.join("state.db"))
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_MS))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS kv (
                 ns TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
                 PRIMARY KEY (ns, key));
             CREATE TABLE IF NOT EXISTS session (
                 name TEXT PRIMARY KEY, json TEXT NOT NULL, saved_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS histories (
                 key TEXT PRIMARY KEY, text BLOB NOT NULL, meta TEXT NOT NULL,
                 saved_at INTEGER NOT NULL, clean INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS moments (
                 kind      TEXT    NOT NULL,
                 subject   TEXT    NOT NULL,
                 workspace TEXT    NOT NULL DEFAULT '',
                 first_at  INTEGER NOT NULL,
                 last_at   INTEGER NOT NULL,
                 visits    INTEGER NOT NULL DEFAULT 0,
                 dwell_ms  INTEGER NOT NULL DEFAULT 0,
                 edits     INTEGER NOT NULL DEFAULT 0,
                 yanks     INTEGER NOT NULL DEFAULT 0,
                 pinned    INTEGER NOT NULL DEFAULT 0,
                 meta      TEXT    NOT NULL DEFAULT '{}',
                 text      BLOB,
                 PRIMARY KEY (kind, subject, workspace));
             CREATE INDEX IF NOT EXISTS moments_last ON moments (kind, last_at);
             CREATE TABLE IF NOT EXISTS recent (
                 at        INTEGER NOT NULL,
                 kind      TEXT    NOT NULL,
                 subject   TEXT    NOT NULL,
                 workspace TEXT    NOT NULL DEFAULT '');
             CREATE INDEX IF NOT EXISTS recent_at ON recent (at);
             CREATE TABLE IF NOT EXISTS completion_accepts (
                 workspace TEXT    NOT NULL,
                 text      TEXT    NOT NULL,
                 score     REAL    NOT NULL,
                 at        INTEGER NOT NULL,
                 PRIMARY KEY (workspace, text));",
        )?;
        // A db from before the table's name (`drafts`) or before its
        // `clean` column: moved and added in place; one that is current
        // says so, which is not an error.
        let _ = conn.execute("ALTER TABLE drafts RENAME TO histories", []);
        let _ = conn.execute(
            "ALTER TABLE histories ADD COLUMN clean INTEGER NOT NULL DEFAULT 0",
            [],
        );
        // A db from before the memory (memory.md Decisions 2 and 6):
        // its `oldfiles` become `file` moments, one visit each at the
        // time they were opened with the line they were left at, and
        // the table goes; a history without a moment gets one, last
        // attended when its row was written. Both idempotent, so a db
        // that is current is left as it is — a history's moment may
        // live under a workspace (the shell keys a file by the root it
        // was opened under), so one under *any* workspace counts, else
        // every launch would twin it with an empty row under none.
        let _ = conn.execute(
            "INSERT OR IGNORE INTO moments (kind, subject, workspace, first_at, last_at, visits, meta)
             SELECT 'file', path, '', opened_at, opened_at, 1, json_object('line', line)
             FROM oldfiles",
            [],
        );
        let _ = conn.execute("DROP TABLE IF EXISTS oldfiles", []);
        conn.execute(
            "INSERT INTO moments (kind, subject, workspace, first_at, last_at, visits)
             SELECT h.kind, h.subject, '', h.saved_at, h.saved_at, 0
             FROM (SELECT CASE WHEN key LIKE 'file:%' THEN 'file' ELSE 'scratch' END AS kind,
                          CASE WHEN key LIKE 'file:%' THEN substr(key, 6) ELSE key END AS subject,
                          saved_at
                   FROM histories
                   WHERE key LIKE 'file:%' OR key LIKE 'scratch:%') AS h
             WHERE NOT EXISTS (SELECT 1 FROM moments m
                               WHERE m.kind = h.kind AND m.subject = h.subject)",
            [],
        )?;
        // Older builds saved dismissed downloads as key/value entries.
        // Move them atomically so forgetting a row stays effective.
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO moments (kind, subject, workspace, first_at, last_at)
             SELECT 'dismissed', key, '', ?1, ?1 FROM kv WHERE ns = 'dismissed-downloads'",
            [now()],
        )?;
        tx.execute("DELETE FROM kv WHERE ns = 'dismissed-downloads'", [])?;
        tx.commit()?;
        Ok(Self { conn })
    }

    // ---------------------------------------------------------------- kv

    pub fn get(&self, ns: &str, key: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT value FROM kv WHERE ns = ?1 AND key = ?2",
                params![ns, key],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn set(&self, ns: &str, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO kv (ns, key, value) VALUES (?1, ?2, ?3)
             ON CONFLICT (ns, key) DO UPDATE SET value = excluded.value",
            params![ns, key, value],
        )?;
        Ok(())
    }

    /// Conditional KV edit. The previous serialized value is the revision
    /// token. A missing token only permits creating a previously absent key.
    pub fn compare_exchange(
        &self,
        ns: &str,
        key: &str,
        previous: Option<&str>,
        next: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let changed = match (previous, next) {
            (None, Some(v)) => self.conn.execute(
                "INSERT INTO kv(ns,key,value) VALUES(?1,?2,?3) ON CONFLICT(ns,key) DO NOTHING",
                params![ns, key, v],
            )?,
            (Some(old), Some(v)) => self.conn.execute(
                "UPDATE kv SET value=?4 WHERE ns=?1 AND key=?2 AND value=?3",
                params![ns, key, old, v],
            )?,
            (Some(old), None) => self.conn.execute(
                "DELETE FROM kv WHERE ns=?1 AND key=?2 AND value=?3",
                params![ns, key, old],
            )?,
            (None, None) => {
                return self.conn.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM kv WHERE ns=?1 AND key=?2)",
                    params![ns, key],
                    |row| row.get(0),
                );
            }
        };
        Ok(changed == 1)
    }

    // Append one fixed marker per failed reservation, independently of the sequence
    // lock. The size is a generation number. Never remove a marker that
    // could have been written by a newer submission while we were waiting.
    const REPLAY_BLOCK: &[u8; 8] = b"KWBLK001";

    fn replay_blocks(path: &Path) -> std::io::Result<u64> {
        use std::io::Read;
        let mut f = match std::fs::File::open(path.with_added_extension("replay-block")) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let len = f.metadata()?.len();
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic)?;
        if len % 8 != 0 || &magic != Self::REPLAY_BLOCK {
            return Err(std::io::Error::other("unrecognized replay block"));
        }
        Ok(len)
    }

    pub fn block_unordered_replay(path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        Self::replay_blocks(path)?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path.with_added_extension("replay-block"))?
            .write_all(Self::REPLAY_BLOCK)
    }

    /// Absence alone permits falling back to the legacy replay flag.
    pub fn replay_token(&self) -> Option<ReplayToken> {
        self.read_replay_token()
            .unwrap_or_else(|_| Some(ReplayToken::default()))
    }

    fn read_replay_token(&self) -> rusqlite::Result<Option<ReplayToken>> {
        let Some(raw) = self
            .conn
            .query_row(
                "SELECT value FROM kv WHERE ns='prompt' AND key='replay-token'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let parsed = raw.split_once(':').and_then(|(order, digest)| {
            if order.len() != 20 || !order.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(ReplayToken {
                order: order.parse().ok()?,
                digest: (!digest.is_empty()).then(|| digest.to_owned()),
            })
        });
        Ok(Some(parsed.unwrap_or_default()))
    }

    /// Reserve an order before attempting a possibly blocked write. The
    /// counter must be shared by processes and independent of SQLite's
    /// writer lock. No command text or digest goes into the sidecar.
    pub fn reserve_replay_order(&self, path: &Path) -> std::io::Result<u64> {
        let blocks = Self::replay_blocks(path)?;
        let previous = self.replay_token().unwrap_or_default().order;
        Self::replay_counter(path, Some((previous, blocks)))
    }

    /// The most recent reservation, including a submission that could
    /// not yet write to SQLite. Older stores may have no counter.
    pub fn latest_replay_order(path: &Path) -> std::io::Result<u64> {
        Self::replay_counter(path, None)
    }

    fn replay_counter(path: &Path, previous: Option<(u64, u64)>) -> std::io::Result<u64> {
        use std::io::{Read, Seek, Write};
        let mut file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(previous.is_some())
            .truncate(false)
            .open(path.with_added_extension("replay-seq"))
        {
            Ok(file) => file,
            Err(e)
                if previous.is_none()
                    && e.kind() == std::io::ErrorKind::NotFound
                    && Self::replay_blocks(path)? == 0 =>
            {
                return Ok(0);
            }
            Err(e) => return Err(e),
        };
        // Submissions and startup reads run on the input thread. A
        // busy counter is an unknown order, just like an unreadable
        // counter. The caller blocks replay without delaying input.
        file.try_lock()?;
        // Do not overwrite an unrelated file with the same name.
        const MAGIC: &[u8; 8] = b"KWSEQ001";
        let mut record = [0u8; 24];
        let len = file.metadata()?.len();
        // Only the first reservation can initialize an empty file. On
        // restart an existing but empty counter may have lost a pending order.
        if len != 0 || previous.is_none() {
            if !matches!(len, 16 | 24) {
                return Err(std::io::Error::other("invalid replay counter size"));
            }
            file.read_exact(&mut record[..len as usize])?;
            if &record[..8] != MAGIC {
                return Err(std::io::Error::other("unrecognized replay counter"));
            }
        }
        let latest = u64::from_le_bytes(record[8..16].try_into().unwrap());
        let Some((previous, blocks)) = previous else {
            if u64::from_le_bytes(record[16..].try_into().unwrap()) != Self::replay_blocks(path)? {
                return Err(std::io::Error::other("unsequenced replay block"));
            }
            return Ok(latest);
        };
        let next = previous
            .max(latest)
            .checked_add(1)
            .ok_or_else(|| std::io::Error::other("replay sequence exhausted"))?;
        record[..8].copy_from_slice(MAGIC);
        record[8..16].copy_from_slice(&next.to_le_bytes());
        record[16..].copy_from_slice(&blocks.to_le_bytes());
        file.rewind()?;
        file.write_all(&record)?;
        Ok(next)
    }

    /// Order writes by submission time, even when two writers both
    /// have to retry. For an exact tie, a private block wins.
    pub fn set_command_replay(&self, submitted: u64, digest: Option<&str>) -> rusqlite::Result<()> {
        // The editor retains the newest marker for retry. Never spend a
        // writer timeout per keystroke or per iteration of a counted macro.
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let result = self.write_command_replay(submitted, digest);
        self.conn
            .busy_timeout(std::time::Duration::from_millis(BUSY_MS))?;
        result
    }

    fn write_command_replay(&self, submitted: u64, digest: Option<&str>) -> rusqlite::Result<()> {
        // Compare and update under one writer lock. A malformed token
        // blocks replay until the next successfully ordered submission.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let previous = self.read_replay_token()?;
        if previous
            .is_none_or(|t| submitted > t.order || (submitted == t.order && digest.is_none()))
        {
            let token = format!("{submitted:020}:{}", digest.unwrap_or_default());
            self.set("prompt", "replay-token", &token)?;
            self.set(
                "prompt",
                "replay-blocked",
                if digest.is_none() { "1" } else { "0" },
            )?;
        }
        tx.commit()
    }

    pub fn del(&self, ns: &str, key: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM kv WHERE ns = ?1 AND key = ?2",
            params![ns, key],
        )?;
        Ok(())
    }

    pub fn keys(&self, ns: &str) -> Vec<String> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT key FROM kv WHERE ns = ?1 ORDER BY key")
        else {
            return Vec::new();
        };
        stmt.query_map(params![ns], |r| r.get(0))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    // ---------------------------------------------------------------- sessions

    pub fn save_session(&self, name: &str, json: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO session (name, json, saved_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (name) DO UPDATE SET json = excluded.json, saved_at = excluded.saved_at",
            params![name, json, now()],
        )?;
        Ok(())
    }

    pub fn load_session(&self, name: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT json FROM session WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .ok()
    }

    // ------------------------------------------------------- completion

    /// The state db at `path` to read, on a thread of its own: no table
    /// made or moved, no write, the lock waited for as a write's is. A
    /// job's connection — completion's frecency and ring off the key
    /// path (completion.md, the round-1 review).
    pub fn open_read_only(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_MS))?;
        Ok(Self { conn })
    }

    /// The candidates accepted in `workspace` (docs/design/completion.md
    /// Decision 5): each text, its score when last accepted and when,
    /// none a season old.
    pub fn completion_accepts(&self, workspace: &str) -> Vec<(String, f64, i64)> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT text, score, at FROM completion_accepts WHERE workspace = ?1 AND at >= ?2",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![workspace, now() - COMPLETION_KEEP_SECS], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Accepted candidates — `(workspace, text, score, at)` each — in
    /// one transaction, and the rows a season old let go: batched with
    /// the memory's flush, never a write per key.
    pub fn set_completion_accepts(
        &self,
        rows: &[(String, String, f64, i64)],
    ) -> rusqlite::Result<()> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let done = (|| {
            let mut put = self.conn.prepare_cached(
                "INSERT INTO completion_accepts (workspace, text, score, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (workspace, text) DO UPDATE SET score = excluded.score, at = excluded.at",
            )?;
            for (ws, text, score, at) in rows {
                put.execute(params![ws, text, score, at])?;
            }
            self.conn.execute(
                "DELETE FROM completion_accepts WHERE at < ?1",
                params![now() - COMPLETION_KEEP_SECS],
            )?;
            Ok(())
        })();
        match done {
            Ok(()) => self.conn.execute_batch("COMMIT"),
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    // ---------------------------------------------------------------- moments

    /// Every delta as one upsert whose counters are increments and
    /// whose `meta` is merged over the row's (SQLite's `json_patch`, so
    /// the engine's caret line and a plugin's keys keep out of each
    /// other's way), the ring's new rows after them and the ring
    /// trimmed to `ring_max`, in one transaction: whole or nothing. A
    /// `SQLITE_BUSY` (another window held the lock past [`BUSY_MS`])
    /// comes back as the error, and the caller keeps its deltas for
    /// the next tick. Answers how many rows the flush made — the
    /// deltas whose key the table had not — since only a row made can
    /// bring a kind past its cap (memory.md Decision 4).
    pub fn flush_moments(
        &self,
        deltas: &[(MomentKey, MomentDelta)],
        ring: &[RingRow],
        ring_max: usize,
    ) -> rusqlite::Result<usize> {
        // The write lock first (`BEGIN IMMEDIATE`, waited for up to
        // [`BUSY_MS`]): a count read before it would open a read
        // transaction, and SQLite refuses to raise one to a write
        // while another window writes, at once and without waiting.
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let made = self.flush_moments_in(deltas, ring, ring_max);
        match made {
            Ok(made) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(made)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// [`Self::flush_moments`] inside its transaction.
    fn flush_moments_in(
        &self,
        deltas: &[(MomentKey, MomentDelta)],
        ring: &[RingRow],
        ring_max: usize,
    ) -> rusqlite::Result<usize> {
        let rows = || -> rusqlite::Result<i64> {
            self.conn
                .query_row("SELECT count(*) FROM moments", [], |r| r.get(0))
        };
        let before = rows()?;
        {
            let mut up = self.conn.prepare_cached(
                "INSERT INTO moments (kind, subject, workspace, first_at, last_at,
                                      visits, dwell_ms, edits, yanks, meta, text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, coalesce(?10, '{}'), ?11)
                 ON CONFLICT (kind, subject, workspace) DO UPDATE SET
                     first_at = min(first_at, excluded.first_at),
                     last_at  = max(last_at, excluded.last_at),
                     visits   = visits + excluded.visits,
                     dwell_ms = dwell_ms + excluded.dwell_ms,
                     edits    = edits + excluded.edits,
                     yanks    = yanks + excluded.yanks,
                     meta     = json_patch(meta, coalesce(?10, '{}')),
                     text     = coalesce(excluded.text, text)",
            )?;
            for (k, d) in deltas {
                up.execute(params![
                    k.kind,
                    k.subject,
                    k.workspace,
                    d.first_at,
                    d.last_at,
                    d.visits,
                    d.dwell_ms,
                    d.edits,
                    d.yanks,
                    d.meta,
                    d.text,
                ])?;
            }
            let mut ins = self.conn.prepare_cached(
                "INSERT INTO recent (at, kind, subject, workspace) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for r in ring {
                ins.execute(params![r.at, r.key.kind, r.key.subject, r.key.workspace])?;
            }
        }
        if !ring.is_empty() {
            self.conn.execute(
                "DELETE FROM recent WHERE rowid NOT IN
                     (SELECT rowid FROM recent ORDER BY at DESC, rowid DESC LIMIT ?1)",
                params![ring_max as i64],
            )?;
        }
        Ok((rows()? - before).max(0) as usize)
    }

    /// The rows a query names, last attended first.
    pub fn moments(&self, q: &MomentQuery<'_>) -> Vec<MomentRow> {
        self.read_moments(q, false).unwrap_or_default()
    }

    /// A failed read must not look like a user restoring all dismissals.
    pub fn try_moments(&self, q: &MomentQuery<'_>) -> rusqlite::Result<Vec<MomentRow>> {
        self.read_moments(q, true)
    }

    fn read_moments(&self, q: &MomentQuery<'_>, strict: bool) -> rusqlite::Result<Vec<MomentRow>> {
        let mut sql = String::from(
            "SELECT kind, subject, workspace, first_at, last_at, visits, dwell_ms, edits, yanks,
                    pinned, meta, length(text), substr(text, 1, ?1)
             FROM moments WHERE 1 = 1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(TEXT_HEAD as i64)];
        if let Some(k) = q.kind {
            sql.push_str(" AND kind = ?");
            args.push(Box::new(k.to_string()));
            sql.push_str(&args.len().to_string());
        }
        if let Some(w) = q.workspace {
            sql.push_str(" AND workspace = ?");
            args.push(Box::new(w.to_string()));
            sql.push_str(&args.len().to_string());
        }
        if let Some(s) = q.subject {
            sql.push_str(" AND subject = ?");
            args.push(Box::new(s.to_string()));
            sql.push_str(&args.len().to_string());
        }
        if let Some(t) = q.since {
            sql.push_str(" AND last_at >= ?");
            args.push(Box::new(t));
            sql.push_str(&args.len().to_string());
        }
        if q.pinned {
            sql.push_str(" AND pinned > 0 ORDER BY pinned");
        } else {
            sql.push_str(" ORDER BY last_at DESC, rowid DESC");
        }
        if q.limit > 0 {
            sql.push_str(" LIMIT ?");
            args.push(Box::new(q.limit as i64));
            sql.push_str(&args.len().to_string());
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|a| a.as_ref()).collect();
        let rows = stmt.query_map(refs.as_slice(), row_of)?;
        if strict {
            rows.collect()
        } else {
            Ok(rows.filter_map(Result::ok).collect())
        }
    }

    /// One row.
    pub fn moment(&self, key: &MomentKey) -> Option<MomentRow> {
        self.conn
            .query_row(
                "SELECT kind, subject, workspace, first_at, last_at, visits, dwell_ms, edits, yanks,
                        pinned, meta, length(text), substr(text, 1, ?4)
                 FROM moments WHERE kind = ?1 AND subject = ?2 AND workspace = ?3",
                params![key.kind, key.subject, key.workspace, TEXT_HEAD as i64],
                row_of,
            )
            .ok()
    }

    /// A text moment's bytes, read when they are wanted.
    pub fn moment_text(&self, key: &MomentKey) -> Option<Vec<u8>> {
        self.conn
            .query_row(
                "SELECT text FROM moments WHERE kind = ?1 AND subject = ?2 AND workspace = ?3",
                params![key.kind, key.subject, key.workspace],
                |r| r.get::<_, Option<Vec<u8>>>(0),
            )
            .ok()
            .flatten()
    }

    /// Sets when a row was last attended — a tool's, or a test's, way
    /// to age it.
    pub fn set_moment_last(&self, key: &MomentKey, at: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE moments SET last_at = ?4 WHERE kind = ?1 AND subject = ?2 AND workspace = ?3",
            params![key.kind, key.subject, key.workspace, at],
        )?;
        Ok(())
    }

    /// The user's word on a row: its pin ordinal, 0 for none.
    pub fn set_pinned(&self, key: &MomentKey, ordinal: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE moments SET pinned = ?4 WHERE kind = ?1 AND subject = ?2 AND workspace = ?3",
            params![key.kind, key.subject, key.workspace, ordinal],
        )?;
        Ok(())
    }

    /// Several rows' pin ordinals set in one transaction — pins put in
    /// a new order are in it whole or not at all.
    pub fn set_pins(&self, pins: &[(&MomentKey, i64)]) -> rusqlite::Result<()> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let set = pins
            .iter()
            .try_for_each(|(key, ordinal)| self.set_pinned(key, *ordinal));
        match set {
            Ok(()) => self.conn.execute_batch("COMMIT"),
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// The row and its ring rows gone. The history under a `file` or
    /// `scratch` subject goes with it (memory.md Decision 6) — once no
    /// row of the same subject under another workspace still owns it:
    /// a history is the path's, a moment the path's under a root.
    pub fn forget_moment(&self, key: &MomentKey) -> rusqlite::Result<()> {
        self.delete_moment(key, true).map(|_| ())
    }

    /// Age or evict a moment only if no draft holds it. Another window
    /// can publish a draft between scoring the moment and deleting it.
    pub fn evict_moment(&self, key: &MomentKey) -> rusqlite::Result<bool> {
        self.delete_moment(key, false)
    }

    fn delete_moment(&self, key: &MomentKey, explicit: bool) -> rusqlite::Result<bool> {
        let history = history_key_of(key);
        let tx = self.conn.unchecked_transaction()?;
        let deleted = tx.execute(
            "DELETE FROM moments WHERE kind = ?1 AND subject = ?2 AND workspace = ?3
             AND (?4 OR NOT EXISTS (SELECT 1 FROM histories WHERE key = ?5 AND clean = 0))",
            params![key.kind, key.subject, key.workspace, explicit, history],
        )?;
        if deleted == 0 && !explicit {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM recent WHERE kind = ?1 AND subject = ?2 AND workspace = ?3",
            params![key.kind, key.subject, key.workspace],
        )?;
        if let Some(hk) = history {
            tx.execute(
                "DELETE FROM histories WHERE key = ?1
                 AND NOT EXISTS (SELECT 1 FROM moments WHERE kind = ?2 AND subject = ?3)",
                params![hk, key.kind, key.subject],
            )?;
        }
        tx.commit()?;
        Ok(deleted != 0)
    }

    /// The ring, newest first.
    pub fn recent(&self, limit: usize) -> Vec<RingRow> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT at, kind, subject, workspace FROM recent
             ORDER BY at DESC, rowid DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![limit as i64], |r| {
            Ok(RingRow {
                at: r.get(0)?,
                key: MomentKey {
                    kind: r.get(1)?,
                    subject: r.get(2)?,
                    workspace: r.get(3)?,
                },
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// How many rows the ring holds.
    pub fn recent_len(&self) -> usize {
        self.conn
            .query_row("SELECT count(*) FROM recent", [], |r| r.get::<_, i64>(0))
            .map(|n| n as usize)
            .unwrap_or(0)
    }

    /// What the moments weigh: their texts, metas and subjects.
    pub fn moments_bytes(&self) -> usize {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(COALESCE(length(text), 0) + length(meta) + length(subject)), 0)
                 FROM moments",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .unwrap_or(0)
    }

    /// How many rows each kind has: the per-kind caps read off the
    /// index, without the rows.
    pub fn kind_counts(&self) -> Vec<(String, usize)> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT kind, count(*) FROM moments GROUP BY kind")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// What the text moments' bytes add up to.
    pub fn text_bytes(&self) -> usize {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(length(text)), 0) FROM moments WHERE kind = 'text'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .unwrap_or(0)
    }

    /// Every moment, ring row and history gone (`:memory clear`).
    pub fn clear_moments(&self) -> rusqlite::Result<()> {
        self.conn
            .execute_batch("DELETE FROM moments; DELETE FROM recent; DELETE FROM histories;")
    }

    // ---------------------------------------------------------------- histories

    /// A file draft's key keeps the spelling used when it was opened.
    /// Save As must check aliases too, without loading text or undo trees.
    pub fn file_draft_keys(&self) -> rusqlite::Result<Vec<(String, i64)>> {
        self.conn
            .prepare("SELECT key, rowid FROM histories WHERE clean = 0 AND key GLOB 'file:*'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Keeps `text` and `meta` under `key`, replacing what was there.
    /// `clean`: the row is a saved buffer's history alone, its text on
    /// disk and not here.
    pub fn save_history(
        &self,
        key: &str,
        text: &[u8],
        meta: &str,
        clean: bool,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO histories (rowid, key, text, meta, saved_at, clean)
             VALUES (random(), ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (key) DO UPDATE SET rowid = excluded.rowid,
             text = excluded.text, meta = excluded.meta,
             saved_at = excluded.saved_at, clean = excluded.clean",
            params![key, text, meta, now(), clean],
        )?;
        Ok(())
    }

    /// Keep the counter even after a draft has been forgotten. A live
    /// pane or older session can still refer to the discarded number.
    /// The first statement takes the write lock before reading the
    /// pre-counter rows, so concurrent windows cannot reserve the same ID.
    pub fn create_scratch(&self, text: &[u8], meta: &str) -> rusqlite::Result<(u64, i64)> {
        let tx = self.conn.unchecked_transaction()?;
        let n: i64 = tx.query_row(
            "INSERT INTO kv (ns, key, value)
             VALUES ('history', 'scratch', 1 + COALESCE((
                 SELECT MAX(CAST(substr(name, 9) AS INTEGER))
                 FROM (SELECT key AS name FROM histories WHERE key GLOB 'scratch:*'
                       UNION ALL SELECT subject FROM moments WHERE kind = 'scratch')
             ), 0))
             ON CONFLICT(ns, key) DO UPDATE SET value = max(value + 1, CAST(excluded.value AS INTEGER))
             RETURNING CAST(value AS INTEGER)",
            [],
            |row| row.get(0),
        )?;
        let revision = tx.query_row(
            "INSERT INTO histories (rowid, key, text, meta, saved_at, clean)
             VALUES (random(), 'scratch:' || ?1, ?2, ?3, ?4, 0) RETURNING rowid",
            params![n, text, meta, now()],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok((n as u64, revision))
    }

    /// Each publication assigns a fresh rowid, including updates within
    /// the same second. A key alone cannot identify a draft another
    /// instance may have replaced since we loaded it. Touches keep it.
    pub fn replace_history(
        &self,
        old: Option<&(String, i64)>,
        key: &str,
        text: &[u8],
        meta: &str,
        clean: bool,
    ) -> rusqlite::Result<Option<i64>> {
        let tx = if let Some((source, revision)) = old.filter(|(source, _)| source != key) {
            let tx = self.conn.unchecked_transaction()?;
            self.drop_history_revision(source, *revision)?;
            Some(tx)
        } else {
            None
        };
        let revision = old.filter(|(source, _)| source == key).map(|(_, r)| r);
        let written = self
            .conn
            .query_row(
                "INSERT INTO histories (rowid, key, text, meta, saved_at, clean)
             VALUES (random(), ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (key) DO UPDATE SET rowid = excluded.rowid,
             text = excluded.text, meta = excluded.meta,
             saved_at = excluded.saved_at, clean = excluded.clean
             WHERE histories.clean = 1 OR histories.rowid = ?6
             RETURNING rowid",
                params![key, text, meta, now(), clean, revision],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(written)
    }

    pub fn drop_history_revision(&self, key: &str, revision: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM histories WHERE key = ?1 AND rowid = ?2",
            params![key, revision],
        )?;
        Ok(())
    }

    /// The history under `key`: its text and meta.
    pub fn load_history(&self, key: &str) -> Option<(Vec<u8>, String)> {
        self.history_revision(key)
            .map(|(text, meta, _)| (text, meta))
    }

    /// Read only the unsaved text recovery would put over the disk.
    /// A read failure is distinct from a buffer with no draft.
    pub fn draft_snapshot(
        &self,
        key: &str,
        expected: Option<i64>,
        limit: usize,
    ) -> rusqlite::Result<Option<DraftSnapshot>> {
        self.conn
            .query_row(
                "SELECT rowid, length(text),
                    CASE WHEN rowid = ?2 AND length(text) <= ?3 THEN text END
                 FROM histories WHERE key = ?1 AND clean = 0",
                params![key, expected, limit as i64],
                |row| {
                    Ok(DraftSnapshot {
                        revision: row.get(0)?,
                        bytes: row.get::<_, i64>(1)? as usize,
                        text: row.get(2)?,
                    })
                },
            )
            .optional()
    }

    pub fn history_revision(&self, key: &str) -> Option<(Vec<u8>, String, i64)> {
        self.conn
            .query_row(
                "SELECT text, meta, rowid FROM histories WHERE key = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()
    }

    pub fn drop_history(&self, key: &str) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM histories WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Every history's key, oldest touched first.
    pub fn history_keys(&self) -> Vec<String> {
        self.history_rows().into_iter().map(|r| r.key).collect()
    }

    /// Every history — key, the row's size (text and meta), when it was
    /// last written or claimed, whether it is history alone — oldest
    /// first.
    pub fn history_rows(&self) -> Vec<HistoryRow> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT key, length(text) + length(meta), saved_at, clean FROM histories
             ORDER BY saved_at, key",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok(HistoryRow {
                key: r.get(0)?,
                bytes: r.get::<_, i64>(1)? as usize,
                touched_at: r.get(2)?,
                clean: r.get::<_, i64>(3)? != 0,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// What every row adds up to, text and meta.
    pub fn histories_bytes(&self) -> usize {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(length(text) + length(meta)), 0) FROM histories",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .unwrap_or(0)
    }

    /// Sets when the row was written — a tool's, or a test's, way to
    /// age a row. (A history's age for keeping is its moment's
    /// `last_at`, memory.md Decision 6; this is the row's own stamp.)
    pub fn set_history_touched(&self, key: &str, at: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE histories SET saved_at = ?2 WHERE key = ?1",
            params![key, at],
        )?;
        Ok(())
    }

    /// Gives the file's free pages back: after a clear, so the db does
    /// not stay at its high-water mark.
    pub fn vacuum(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch("VACUUM")
    }
}

/// `rows` (a query's answer) with the pending deltas folded in for the
/// subjects `q` names — so a file opened a moment ago is listed before
/// the flush, by the pane and by `kawoosh.memory` alike. The order and
/// the limit are re-applied after.
pub fn fold_pending(rows: &mut Vec<MomentRow>, pending: &PendingMoments, q: &MomentQuery<'_>) {
    for (k, d) in &pending.deltas {
        if q.kind.is_some_and(|kind| kind != k.kind)
            || q.workspace.is_some_and(|w| w != k.workspace)
            || q.subject.is_some_and(|s| s != k.subject)
            || q.pinned
        {
            continue;
        }
        match rows.iter_mut().find(|r| r.key == *k) {
            Some(r) => {
                r.visits += d.visits;
                r.edits += d.edits;
                r.yanks += d.yanks;
                r.dwell_ms += d.dwell_ms;
                r.last_at = r.last_at.max(d.last_at);
                if let Some(m) = &d.meta {
                    r.meta = merge_meta(&r.meta, m);
                }
            }
            None => {
                if q.since.is_some_and(|t| d.last_at < t) {
                    continue;
                }
                rows.push(MomentRow {
                    key: k.clone(),
                    first_at: d.first_at,
                    last_at: d.last_at,
                    visits: d.visits,
                    dwell_ms: d.dwell_ms,
                    edits: d.edits,
                    yanks: d.yanks,
                    pinned: 0,
                    meta: d.meta.clone().unwrap_or_else(|| "{}".into()),
                    text_len: d.text.as_ref().map(Vec::len),
                    text_head: d.text.as_ref().map(|t| {
                        String::from_utf8_lossy(t)
                            .lines()
                            .next()
                            .unwrap_or("")
                            .to_string()
                    }),
                });
            }
        }
    }
    if !q.pinned {
        rows.sort_by_key(|r| std::cmp::Reverse(r.last_at));
    }
    if q.limit > 0 {
        rows.truncate(q.limit);
    }
}

/// `patch`'s keys written over `meta`'s (what `json_patch` does in the
/// flush), both JSON objects; a side that is not one is taken whole.
pub fn merge_meta(meta: &str, patch: &str) -> String {
    let base: serde_json::Value = serde_json::from_str(meta).unwrap_or_default();
    let over: serde_json::Value = serde_json::from_str(patch).unwrap_or_default();
    match (base, over) {
        (serde_json::Value::Object(mut b), serde_json::Value::Object(o)) => {
            b.extend(o);
            serde_json::Value::Object(b).to_string()
        }
        (_, over) if over.is_object() => over.to_string(),
        (base, _) => base.to_string(),
    }
}

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<MomentRow> {
    let text_len = r.get::<_, Option<i64>>(11)?.map(|n| n as usize);
    let head = r.get::<_, Option<Vec<u8>>>(12)?;
    Ok(MomentRow {
        key: MomentKey {
            kind: r.get(0)?,
            subject: r.get(1)?,
            workspace: r.get(2)?,
        },
        first_at: r.get(3)?,
        last_at: r.get(4)?,
        visits: r.get(5)?,
        dwell_ms: r.get(6)?,
        edits: r.get(7)?,
        yanks: r.get(8)?,
        pinned: r.get(9)?,
        meta: r.get(10)?,
        text_len,
        text_head: head.map(|h| {
            let s = String::from_utf8_lossy(&h);
            s.lines().next().unwrap_or("").to_string()
        }),
    })
}

/// A file row's `meta.line` (the caret line it was left at), 0 when
/// it has none.
pub fn meta_line(meta: &str) -> usize {
    serde_json::from_str::<serde_json::Value>(meta)
        .ok()
        .and_then(|v| v.get("line")?.as_u64())
        .unwrap_or(0) as usize
}

/// The history row a `file` or `scratch` moment owns (memory.md
/// Decision 6): `file:<path>`, or the scratch's own subject.
pub fn history_key_of(key: &MomentKey) -> Option<String> {
    match key.kind.as_str() {
        "file" => Some(format!("file:{}", key.subject)),
        "scratch" => Some(key.subject.clone()),
        _ => None,
    }
}

/// The moment a history row belongs to.
pub fn moment_key_of_history(key: &str) -> Option<MomentKey> {
    if let Some(p) = key.strip_prefix("file:") {
        Some(MomentKey::new("file", p, ""))
    } else if key.starts_with("scratch:") {
        Some(MomentKey::new("scratch", key, ""))
    } else {
        None
    }
}

/// The stored draft's identity and size, with text only for the expected
/// revision within budget. No undo metadata needs decoding.
pub struct DraftSnapshot {
    pub revision: i64,
    pub bytes: usize,
    pub text: Option<Vec<u8>>,
}

/// A history as [`Store::history_rows`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub key: String,
    /// Text and meta together.
    pub bytes: usize,
    /// Unix seconds: when the row was last written or claimed.
    pub touched_at: i64,
    /// History alone: the buffer was saved, its text is on disk.
    pub clean: bool,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_recovers_after_a_malformed_order_but_never_displaces_a_newer_block() {
        let store = Store::in_memory().unwrap();
        store
            .set("prompt", "replay-token", "99999999999999999999:broken")
            .unwrap();
        store.set_command_replay(4, Some("fresh")).unwrap();
        assert_eq!(
            store.replay_token().unwrap().digest.as_deref(),
            Some("fresh")
        );
        store.set_command_replay(5, None).unwrap();
        for n in [4, 5] {
            store.set_command_replay(n, Some("stale")).unwrap();
            assert!(store.replay_token().unwrap().digest.is_none());
        }
    }

    #[test]
    fn replay_counter_leaves_an_unrelated_file_untouched() {
        let dir = std::env::temp_dir().join(format!("kawoosh-sequence-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("state.db");
        let sidecar = db.with_added_extension("replay-seq");
        std::fs::write(&sidecar, "unrelated record").unwrap();
        let store = Store::in_memory().unwrap();
        assert!(store.reserve_replay_order(&db).is_err());
        assert_eq!(
            std::fs::read_to_string(&sidecar).unwrap(),
            "unrelated record"
        );
        std::fs::remove_file(sidecar).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_reservation_in_progress_cannot_acknowledge_a_later_timeout() {
        let dir = std::env::temp_dir().join(format!("kawoosh-overlap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("state.db");
        let store = Store::in_memory().unwrap();
        for _ in 0..2 {
            let observed = Store::replay_blocks(&db).unwrap();
            Store::block_unordered_replay(&db).unwrap();
            Store::replay_counter(&db, Some((0, observed))).unwrap();
            assert!(Store::latest_replay_order(&db).is_err());
            let latest = store.reserve_replay_order(&db).unwrap();
            assert_eq!(Store::latest_replay_order(&db).unwrap(), latest);
        }
        std::fs::remove_file(db.with_added_extension("replay-block")).unwrap();
        std::fs::remove_file(db.with_added_extension("replay-seq")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn stale_drafts_cannot_overwrite_or_remove_a_newer_value() {
        let store = Store::in_memory().unwrap();
        let exchange = |old, new| store.compare_exchange("hex", "file", old, new).unwrap();
        assert!(exchange(None, Some("first")));
        assert!(!exchange(None, Some("second")));
        assert!(exchange(Some("first"), Some("second")));
        assert!(!exchange(Some("first"), Some("stale")));
        assert!(!exchange(Some("first"), None));
        assert!(!exchange(None, None));
        assert_eq!(store.get("hex", "file").as_deref(), Some("second"));
        assert!(exchange(Some("second"), None));
        assert!(exchange(None, None));
    }

    #[test]
    fn kv_session_oldfiles() {
        let s = Store::in_memory().unwrap();
        s.set("todo", "k", "v1").unwrap();
        s.set("todo", "k", "v2").unwrap();
        s.set("todo", "a", "x").unwrap();
        assert_eq!(s.get("todo", "k").as_deref(), Some("v2"));
        assert_eq!(s.get("other", "k"), None);
        assert_eq!(s.keys("todo"), ["a", "k"]);
        s.del("todo", "a").unwrap();
        assert_eq!(s.keys("todo"), ["k"]);
        s.save_session("default", "{\"x\":1}").unwrap();
        assert_eq!(s.load_session("default").as_deref(), Some("{\"x\":1}"));
    }

    fn visit(kind: &str, subject: &str, at: i64) -> (MomentKey, MomentDelta) {
        (
            MomentKey::new(kind, subject, ""),
            MomentDelta {
                visits: 1,
                first_at: at,
                last_at: at,
                ..Default::default()
            },
        )
    }

    /// A flush upserts by increments, so two connections' halves add
    /// up; the ring keeps its cap; a query reads headers, never a
    /// text's bytes; forgetting takes the ring rows and the history.
    #[test]
    fn moments_add_up_and_the_ring_is_capped() {
        let dir = std::env::temp_dir().join(format!("kawoosh-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("m.db");
        let _ = std::fs::remove_file(&db);
        let a = Store::open(&db).unwrap();
        let b = Store::open(&db).unwrap();
        let ring = |at: i64, subject: &str| RingRow {
            at,
            key: MomentKey::new("file", subject, ""),
        };
        a.flush_moments(&[visit("file", "/x", 10)], &[ring(10, "/x")], 3)
            .unwrap();
        b.flush_moments(
            &[
                visit("file", "/x", 12),
                (
                    MomentKey::new("file", "/y", ""),
                    MomentDelta {
                        edits: 2,
                        dwell_ms: 500,
                        first_at: 11,
                        last_at: 11,
                        meta: Some("{\"line\":4}".into()),
                        ..Default::default()
                    },
                ),
            ],
            &[ring(11, "/y"), ring(12, "/x")],
            3,
        )
        .unwrap();
        let x = a.moment(&MomentKey::new("file", "/x", "")).unwrap();
        assert_eq!((x.visits, x.first_at, x.last_at), (2, 10, 12));
        let y = a.moment(&MomentKey::new("file", "/y", "")).unwrap();
        assert_eq!(
            (y.edits, y.dwell_ms, y.meta.as_str()),
            (2, 500, "{\"line\":4}")
        );
        // A delta with no meta keeps the row's.
        a.flush_moments(&[visit("file", "/y", 13)], &[ring(13, "/y")], 3)
            .unwrap();
        let y = a.moment(&MomentKey::new("file", "/y", "")).unwrap();
        assert_eq!((y.visits, y.meta.as_str()), (1, "{\"line\":4}"));
        // The ring: four rows pushed, the cap is three, the oldest went.
        let r = a.recent(10);
        assert_eq!(
            r.iter().map(|r| r.at).collect::<Vec<_>>(),
            [13, 12, 11],
            "{r:?}"
        );
        // A text: its bytes in the row, its header out of a query.
        a.flush_moments(
            &[(
                MomentKey::new("text", "h1", ""),
                MomentDelta {
                    first_at: 20,
                    last_at: 20,
                    text: Some(b"first line\nsecond\n".to_vec()),
                    ..Default::default()
                },
            )],
            &[],
            3,
        )
        .unwrap();
        let rows = a.moments(&MomentQuery {
            kind: Some("text"),
            ..Default::default()
        });
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text_len, Some(18));
        assert_eq!(rows[0].text_head.as_deref(), Some("first line"));
        assert_eq!(
            a.moment_text(&MomentKey::new("text", "h1", "")).as_deref(),
            Some(&b"first line\nsecond\n"[..])
        );
        assert_eq!(a.text_bytes(), 18);
        // Newest first across kinds; a kind, a subject, a since.
        let all = a.moments(&MomentQuery::default());
        assert_eq!(
            all.iter()
                .map(|r| r.key.subject.as_str())
                .collect::<Vec<_>>(),
            ["h1", "/y", "/x"]
        );
        assert_eq!(
            a.moments(&MomentQuery {
                since: Some(13),
                ..Default::default()
            })
            .len(),
            2
        );
        assert_eq!(
            a.moments(&MomentQuery {
                subject: Some("/x"),
                limit: 5,
                ..Default::default()
            })
            .len(),
            1
        );
        // Pinned: the ordinal orders the pins.
        a.set_pinned(&MomentKey::new("file", "/x", ""), 2).unwrap();
        a.set_pinned(&MomentKey::new("file", "/y", ""), 1).unwrap();
        let pins = a.moments(&MomentQuery {
            pinned: true,
            ..Default::default()
        });
        assert_eq!(
            pins.iter()
                .map(|r| r.key.subject.as_str())
                .collect::<Vec<_>>(),
            ["/y", "/x"]
        );
        a.set_pins(&[
            (&MomentKey::new("file", "/x", ""), 1),
            (&MomentKey::new("file", "/y", ""), 2),
        ])
        .unwrap();
        let pins = a.moments(&MomentQuery {
            pinned: true,
            ..Default::default()
        });
        assert_eq!(
            pins.iter()
                .map(|r| r.key.subject.as_str())
                .collect::<Vec<_>>(),
            ["/x", "/y"]
        );
        // Forgetting a file moment takes its ring rows and its history.
        a.save_history("file:/x", b"draft", "{}", false).unwrap();
        a.forget_moment(&MomentKey::new("file", "/x", "")).unwrap();
        assert!(a.moment(&MomentKey::new("file", "/x", "")).is_none());
        assert!(a.recent(10).iter().all(|r| r.key.subject != "/x"));
        assert!(a.load_history("file:/x").is_none());
        assert!(a.moments_bytes() > 0);
        a.clear_moments().unwrap();
        assert!(a.moments(&MomentQuery::default()).is_empty());
        assert_eq!(a.recent_len(), 0);
        drop((a, b));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A db from before: its `oldfiles` become `file` moments with
    /// their line and the table goes; a history without a moment gets
    /// one at its `saved_at`; both once.
    #[test]
    fn an_old_db_migrates() {
        let dir = std::env::temp_dir().join(format!("kawoosh-store-mig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("old.db");
        let _ = std::fs::remove_file(&db);
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE oldfiles (path TEXT PRIMARY KEY, opened_at INTEGER NOT NULL, line INTEGER NOT NULL);
                 INSERT INTO oldfiles VALUES ('/old/a.rs', 1000, 7);
                 CREATE TABLE histories (key TEXT PRIMARY KEY, text BLOB NOT NULL, meta TEXT NOT NULL,
                     saved_at INTEGER NOT NULL, clean INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO histories VALUES ('file:/old/b.rs', X'62', '{}', 2000, 0);
                 INSERT INTO histories VALUES ('scratch:3', X'73', '{}', 3000, 0);",
            )
            .unwrap();
        }
        let s = Store::open(&db).unwrap();
        let a = s.moment(&MomentKey::new("file", "/old/a.rs", "")).unwrap();
        assert_eq!(
            (a.visits, a.last_at, a.meta.as_str()),
            (1, 1000, "{\"line\":7}")
        );
        let b = s.moment(&MomentKey::new("file", "/old/b.rs", "")).unwrap();
        assert_eq!((b.visits, b.last_at), (0, 2000));
        let c = s
            .moment(&MomentKey::new("scratch", "scratch:3", ""))
            .unwrap();
        assert_eq!(c.last_at, 3000);
        assert!(
            s.conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'oldfiles'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap()
                == 0
        );
        // Opened again: nothing doubles.
        drop(s);
        let s = Store::open(&db).unwrap();
        assert_eq!(s.moments(&MomentQuery::default()).len(), 3);
        assert_eq!(
            s.moment(&MomentKey::new("file", "/old/a.rs", ""))
                .unwrap()
                .visits,
            1
        );
        // A history whose moment lives under a workspace is not
        // twinned with an empty row under none at the next open.
        s.forget_moment(&MomentKey::new("file", "/old/b.rs", ""))
            .unwrap();
        s.save_history("file:/old/b.rs", b"b", "{}", false).unwrap();
        s.flush_moments(&[visit("file", "/old/b.rs", 5000)], &[], 10)
            .unwrap();
        let ws = MomentKey::new("file", "/old/b.rs", "/old");
        s.flush_moments(
            &[(
                ws.clone(),
                MomentDelta {
                    visits: 1,
                    first_at: 6000,
                    last_at: 6000,
                    ..Default::default()
                },
            )],
            &[],
            10,
        )
        .unwrap();
        s.forget_moment(&MomentKey::new("file", "/old/b.rs", ""))
            .unwrap();
        assert!(
            s.load_history("file:/old/b.rs").is_some(),
            "the workspace's row still owns the history"
        );
        drop(s);
        let s = Store::open(&db).unwrap();
        let b = s.moments(&MomentQuery {
            subject: Some("/old/b.rs"),
            ..Default::default()
        });
        assert_eq!(b.len(), 1, "{b:?}");
        assert_eq!(b[0].key.workspace, "/old");
        // The last row of the subject takes the history with it.
        s.forget_moment(&ws).unwrap();
        assert!(s.load_history("file:/old/b.rs").is_none());
        drop(s);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A flush merges a delta's meta over the row's: the engine's caret
    /// line and a plugin's keys keep out of each other's way.
    #[test]
    fn meta_is_merged_not_replaced() {
        let s = Store::in_memory().unwrap();
        let k = MomentKey::new("file", "/m", "");
        let delta = |meta: &str| MomentDelta {
            first_at: 1,
            last_at: 1,
            meta: Some(meta.into()),
            ..Default::default()
        };
        s.flush_moments(&[(k.clone(), delta("{\"from\":\"/old\"}"))], &[], 10)
            .unwrap();
        s.flush_moments(&[(k.clone(), delta("{\"line\":4}"))], &[], 10)
            .unwrap();
        let meta: serde_json::Value = serde_json::from_str(&s.moment(&k).unwrap().meta).unwrap();
        assert_eq!(meta["from"], "/old");
        assert_eq!(meta["line"], 4);
        assert_eq!(meta_line(&meta.to_string()), 4);
        assert_eq!(
            merge_meta("{\"a\":1,\"b\":2}", "{\"b\":3}"),
            "{\"a\":1,\"b\":3}"
        );
        assert_eq!(merge_meta("bad", "{\"b\":3}"), "{\"b\":3}");
    }

    /// A writer that meets another connection's lock gets `SQLITE_BUSY`
    /// after [`BUSY_MS`], not a hang and not a partial write.
    #[test]
    fn a_locked_db_says_busy() {
        let dir = std::env::temp_dir().join(format!("kawoosh-store-busy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("busy.db");
        let _ = std::fs::remove_file(&db);
        let s = Store::open(&db).unwrap();
        let other = Connection::open(&db).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let t = std::time::Instant::now();
        let r = s.flush_moments(&[visit("file", "/x", 1)], &[], 10);
        assert!(r.is_err(), "busy");
        assert!(t.elapsed() >= std::time::Duration::from_millis(BUSY_MS - 50));
        other.execute_batch("COMMIT").unwrap();
        assert_eq!(
            s.flush_moments(&[visit("file", "/x", 1)], &[], 10).unwrap(),
            1,
            "the row made"
        );
        assert_eq!(
            s.moment(&MomentKey::new("file", "/x", "")).unwrap().visits,
            1
        );
        assert_eq!(
            s.flush_moments(&[visit("file", "/x", 2)], &[], 10).unwrap(),
            0,
            "a visit to a row the table has makes none"
        );
        assert_eq!(
            s.flush_moments(&[visit("file", "/x", 3), visit("file", "/y", 3)], &[], 10)
                .unwrap(),
            1
        );
        drop((s, other));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_forgotten_scratch_number_cannot_alias_a_new_draft() {
        let store = Store::in_memory().unwrap();
        store
            .save_history("scratch:7", b"older", "{}", false)
            .unwrap();
        let (first, revision) = store.create_scratch(b"first", "{}").unwrap();
        assert_eq!(first, 8);
        store.drop_history_revision("scratch:8", revision).unwrap();
        let (second, _) = store.create_scratch(b"second", "{}").unwrap();
        assert!(second > first);
    }

    #[test]
    fn recovery_reads_only_metadata_for_unowned_or_replaced_drafts() {
        let s = Store::in_memory().unwrap();
        let (_, revision) = s.create_scratch(b"first", "{}").unwrap();
        s.save_history("scratch:1", b"another window", "{}", false)
            .unwrap();
        for expected in [None, Some(revision)] {
            let draft = s
                .draft_snapshot("scratch:1", expected, 256 * 1024)
                .unwrap()
                .unwrap();
            assert_ne!(draft.revision, revision);
            assert_eq!(draft.bytes, 14);
            assert!(draft.text.is_none());
        }
    }

    #[test]
    fn rehearsing_large_drafts_leaves_text_in_the_store() {
        let s = Store::in_memory().unwrap();
        let (_, revision) = s.create_scratch(b"unsaved", "{}").unwrap();
        let draft = s
            .draft_snapshot("scratch:1", Some(revision), 6)
            .unwrap()
            .unwrap();
        assert_eq!(
            (draft.revision, draft.bytes, draft.text),
            (revision, 7, None)
        );
        assert_eq!(
            s.draft_snapshot("scratch:1", Some(revision), 7)
                .unwrap()
                .unwrap()
                .text
                .unwrap(),
            b"unsaved"
        );
        s.save_history("file:/a", b"", "{}", true).unwrap();
        assert!(s.draft_snapshot("file:/a", None, 7).unwrap().is_none());
    }

    #[test]
    fn histories_round_trip_and_drop() {
        let s = Store::in_memory().unwrap();
        assert!(s.history_keys().is_empty());
        s.save_history("file:/a", b"one\n", "{}", false).unwrap();
        s.save_history("scratch:1", "два\n".as_bytes(), "{\"n\":1}", false)
            .unwrap();
        s.save_history("file:/a", b"one two\n", "{\"v\":2}", false)
            .unwrap();
        assert_eq!(
            s.load_history("file:/a"),
            Some((b"one two\n".to_vec(), "{\"v\":2}".to_string()))
        );
        assert_eq!(s.history_keys().len(), 2);
        s.drop_history("file:/a").unwrap();
        assert_eq!(s.load_history("file:/a"), None);
        assert_eq!(s.history_keys(), ["scratch:1"]);
        s.drop_history("nothing").unwrap();
        let rows = s.history_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].key.as_str(), rows[0].bytes, rows[0].clean),
            ("scratch:1", 7 + 7, false)
        );
        assert_eq!(s.histories_bytes(), 14);
        assert!(rows[0].touched_at > 0);
        s.save_history("file:/h", b"", "{}", true).unwrap();
        assert!(
            s.history_rows()
                .iter()
                .any(|r| r.key == "file:/h" && r.clean)
        );
        s.set_history_touched("scratch:1", 1).unwrap();
        assert_eq!(s.history_rows()[0].touched_at, 1);
        s.vacuum().unwrap();
    }
}
