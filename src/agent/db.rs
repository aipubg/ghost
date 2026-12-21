//! One SQLite file for memory, turns, tasks, monitors and token usage.

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;
use std::sync::Mutex;

pub struct Db {
    conn: Mutex<Connection>,
    pub fts: bool,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening agent database {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let db = Self::init(conn)?;
        super::ensure_module_tables(&db);
        Ok(db)
    }

    pub fn in_memory() -> Result<Self> {
        let db = Self::init(Connection::open_in_memory()?)?;
        super::ensure_module_tables(&db);
        Ok(db)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        // Safe migration for existing databases: add `verified` column to `turns`.
        let has_verified: bool = {
            let mut st = conn.prepare("PRAGMA table_info(turns)")?;
            let cols: Vec<String> = st
                .query_map([], |r| r.get::<_, String>(1))?
                .filter_map(|r| r.ok())
                .collect();
            cols.iter().any(|c| c == "verified")
        };
        if !has_verified {
            let _ = conn.execute(
                "ALTER TABLE turns ADD COLUMN verified INTEGER NOT NULL DEFAULT 1",
                [],
            );
        }
        // `attempts` counts every run; `failures` only those in a row since the last success.
        let has_failures = {
            let mut st = conn.prepare("PRAGMA table_info(tasks)")?;
            let cols: Vec<String> = st
                .query_map([], |r| r.get::<_, String>(1))?
                .filter_map(|r| r.ok())
                .collect();
            cols.iter().any(|c| c == "failures")
        };
        if !has_failures {
            let _ = conn.execute(
                "ALTER TABLE tasks ADD COLUMN failures INTEGER NOT NULL DEFAULT 0",
                [],
            );
        }
        let has_hash = {
            let mut st = conn.prepare("PRAGMA table_info(idx_files)")?;
            let cols: Vec<String> = st
                .query_map([], |r| r.get::<_, String>(1))?
                .filter_map(|r| r.ok())
                .collect();
            cols.iter().any(|c| c == "hash")
        };
        if !has_hash {
            let _ = conn.execute(
                "ALTER TABLE idx_files ADD COLUMN hash TEXT NOT NULL DEFAULT ''",
                [],
            );
        }
        let fts = conn
            .execute_batch(
                "CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(text, kind UNINDEXED, ref UNINDEXED);
                 CREATE VIRTUAL TABLE IF NOT EXISTS idx_fts USING fts5(text, path UNINDEXED, folder UNINDEXED, line UNINDEXED);",
            )
            .is_ok();
        if !fts {
            tracing::warn!("SQLite FTS5 unavailable; memory search falls back to LIKE");
        }
        Ok(Self {
            conn: Mutex::new(conn),
            fts,
        })
    }

    /// Run a closure with the connection. Keep closures short: never hold across `.await`.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut conn)
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS turns (
    id       INTEGER PRIMARY KEY,
    ts       INTEGER NOT NULL,
    request  TEXT NOT NULL,
    answer   TEXT NOT NULL,
    workflow TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS memories (
    id     INTEGER PRIMARY KEY,
    ts     INTEGER NOT NULL,
    text   TEXT NOT NULL,
    source TEXT NOT NULL,
    hash   TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS search_like (
    id   INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    kind TEXT NOT NULL,
    ref  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tasks (
    id            TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    title         TEXT NOT NULL,
    prompt        TEXT NOT NULL,
    status        TEXT NOT NULL,
    lease         TEXT,
    lease_until   INTEGER,
    interval_secs INTEGER,
    next_run_at   INTEGER,
    attempts      INTEGER NOT NULL DEFAULT 0,
    failures      INTEGER NOT NULL DEFAULT 0,
    result        TEXT,
    error         TEXT,
    state         TEXT NOT NULL DEFAULT '{}',
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS task_events (
    id      INTEGER PRIMARY KEY,
    task_id TEXT NOT NULL,
    lease   TEXT,
    ts      INTEGER NOT NULL,
    text    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS plans (
    id      TEXT PRIMARY KEY,
    goal    TEXT NOT NULL,
    data    TEXT NOT NULL,
    ts      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS knowledge (
    key     TEXT PRIMARY KEY,
    value   TEXT NOT NULL,
    ts      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS usage (
    id            INTEGER PRIMARY KEY,
    ts            INTEGER NOT NULL,
    provider      TEXT NOT NULL,
    model         TEXT NOT NULL,
    input_tokens  INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    cache_read    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS goals (
    id          TEXT PRIMARY KEY,
    title       TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL DEFAULT 'active',
    created_at  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS milestones (
    goal_id TEXT NOT NULL,
    idx     INTEGER NOT NULL,
    title   TEXT NOT NULL,
    done    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (goal_id, idx)
);
CREATE TABLE IF NOT EXISTS idx_files (
    path   TEXT PRIMARY KEY,
    folder TEXT NOT NULL,
    mtime  INTEGER NOT NULL,
    size   INTEGER NOT NULL,
    chunks INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS patterns (
    id       INTEGER PRIMARY KEY,
    ts       INTEGER NOT NULL,
    last_ts  INTEGER NOT NULL,
    request  TEXT NOT NULL,
    terms    TEXT NOT NULL,
    chain    TEXT NOT NULL,
    success  INTEGER NOT NULL DEFAULT 0,
    failure  INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS verified_patterns (
    id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, last_ts INTEGER NOT NULL,
    request TEXT NOT NULL, terms TEXT NOT NULL, chain TEXT NOT NULL,
    success INTEGER NOT NULL DEFAULT 0, failure INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS verified_patterns_chain ON verified_patterns(chain);
CREATE TABLE IF NOT EXISTS last_replies (
    channel     TEXT PRIMARY KEY,
    observation TEXT,
    ts          INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS learning_observations (
    id TEXT PRIMARY KEY, ts INTEGER NOT NULL, request TEXT NOT NULL,
    trail TEXT NOT NULL, eligible INTEGER NOT NULL, reward INTEGER
);
CREATE TABLE IF NOT EXISTS rl_policy (
    intent_key TEXT NOT NULL,
    tool       TEXT NOT NULL,
    q_value    REAL NOT NULL DEFAULT 0.0,
    visits     INTEGER NOT NULL DEFAULT 0,
    successes  INTEGER NOT NULL DEFAULT 0,
    failures   INTEGER NOT NULL DEFAULT 0,
    avg_ms     REAL NOT NULL DEFAULT 0.0,
    last_ts    INTEGER NOT NULL,
    PRIMARY KEY (intent_key, tool)
);
CREATE TABLE IF NOT EXISTS rl_pitfalls (
    id       INTEGER PRIMARY KEY,
    ts       INTEGER NOT NULL,
    last_ts  INTEGER NOT NULL,
    request  TEXT NOT NULL,
    terms    TEXT NOT NULL,
    chain    TEXT NOT NULL,
    reason   TEXT NOT NULL,
    failures INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS rl_pitfalls_chain ON rl_pitfalls(chain);
CREATE TABLE IF NOT EXISTS ideas (
    id     TEXT PRIMARY KEY,
    ts     INTEGER NOT NULL,
    title  TEXT NOT NULL,
    body   TEXT NOT NULL,
    stage  TEXT NOT NULL DEFAULT 'idea',
    source TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS turns_ts ON turns(ts);
CREATE INDEX IF NOT EXISTS tasks_status ON tasks(status, next_run_at);
CREATE INDEX IF NOT EXISTS patterns_chain ON patterns(chain);
CREATE INDEX IF NOT EXISTS ideas_stage ON ideas(stage);
"#;
