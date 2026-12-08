//! 只追加一张 `events` 表。看见旧账本的派生表就拒绝打开。

use std::path::Path;

use rusqlite::{params, Connection};

use crate::event::Event;

#[derive(Debug)]
pub enum StoreError {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    OldSchema,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Sql(e) => write!(f, "sqlite: {e}"),
            StoreError::Json(e) => write!(f, "json: {e}"),
            StoreError::OldSchema => write!(
                f,
                "这个库还是旧账本（有 sessions 或 breaks 表）。不迁移，请换一个新文件"
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sql(e)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        StoreError::Json(e)
    }
}

pub struct Store {
    conn: Connection,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS events (
  id      INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms   INTEGER NOT NULL,
  payload TEXT    NOT NULL
);
"#;

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        Self::from_conn(conn)
    }

    pub fn memory() -> Result<Self, StoreError> {
        Self::from_conn(Connection::open_in_memory()?)
    }

    fn from_conn(conn: Connection) -> Result<Self, StoreError> {
        let old: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('sessions', 'breaks')",
            [],
            |r| r.get(0),
        )?;
        if old > 0 {
            return Err(StoreError::OldSchema);
        }
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    pub fn append(&mut self, ev: &Event) -> Result<(), StoreError> {
        let payload = serde_json::to_string(ev)?;
        self.conn.execute(
            "INSERT INTO events (at_ms, payload) VALUES (?1, ?2)",
            params![ev.at_ms, payload],
        )?;
        Ok(())
    }

    pub fn events(&self) -> Result<Vec<Event>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM events ORDER BY at_ms, id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }
}
