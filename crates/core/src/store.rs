//! 存储：事件日志为主，派生表为辅。
//!
//! 职责：`events` 表 append-only 是唯一事实来源；`sessions / breaks / skips /
//! postpones / ratings / hydration` 都是它的物化视图，随时可以用
//! `rebuild_derived()` 从事件流重建。
//!
//! 关键决策与为什么：
//! - **为什么不直接写派生表**：策略（repay_ratio、enforce、门槛）会变，人格也会变
//!   （换了判断口径）。只有保留事件流，才能"用今天的规矩重算昨天的曲线"，
//!   A1/A2 才可能被复核。
//! - **`credited_s` 在写派生表时按 policy 现算**：派生表是"当前策略下的投影"，
//!   不是事实。事实是 `away_s` / `confidence` / `actual_s`。
//! - **理由非空有双保险**：构造期（`Event::break_skipped_user`）+ 数据库
//!   `CHECK(length(reason_id) > 0)`。任何绕过构造器写库的路径也会被 SQLite 拦住。
//! - `:memory:` 是单测默认：账本与存储的行为不该依赖磁盘。
//!
//! 契约：`append()` 必须按时间非递减顺序调用（调用方保证；`events()` 回读时
//! 按 `at_ms, id` 排序）。`rebuild_derived()` 幂等。参见 docs/explanation/decisions.md。

use std::path::Path;

use rusqlite::{params, Connection};

use crate::clock::Clock;
use crate::event::{Event, EventKind};
use crate::ledger::{credit_for, reduce, Balance, LedgerPolicy, RestFacts};

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    Integrity(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sql(e) => write!(f, "sqlite: {e}"),
            Error::Json(e) => write!(f, "json: {e}"),
            Error::Integrity(m) => write!(f, "integrity: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sql(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// `breaks` 表里关心的一行：(outcome, credited_s, actual_s, away_s, idle_s, confidence)。
pub type BreakRow = (
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

/// 往 `breaks` 派生表 upsert 一行的补丁。`at_column` 只能是本文件里的字面量列名。
struct BreakUpsert<'a> {
    id: &'a str,
    tier: Option<&'a str>,
    planned_s: Option<i64>,
    min_s: Option<i64>,
    enforce: Option<crate::event::Enforce>,
    at_column: &'static str,
    at: i64,
}

const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS events (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms        INTEGER NOT NULL,
  kind         TEXT    NOT NULL,
  payload_json TEXT    NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_at   ON events(at_ms);
CREATE INDEX IF NOT EXISTS idx_events_kind ON events(kind);

CREATE TABLE IF NOT EXISTS sessions (
  id            TEXT PRIMARY KEY,
  started_at_ms INTEGER NOT NULL,
  ended_at_ms   INTEGER,
  active_s      INTEGER NOT NULL DEFAULT 0,
  max_streak_s  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS breaks (
  id                TEXT PRIMARY KEY,
  tier              TEXT,
  enforce           TEXT,
  planned_s         INTEGER,
  min_s             INTEGER,
  actual_s          INTEGER,
  away_s            INTEGER,
  idle_s            INTEGER,
  credited_s        INTEGER,
  confidence        TEXT,
  outcome           TEXT,
  scheduled_at_ms   INTEGER,
  rest_started_at_ms INTEGER,
  rest_ended_at_ms  INTEGER,
  settled_at_ms     INTEGER
);

-- reason_id NOT NULL + 非空：A3 的第二道防线（第一道在 Event 构造器里）
CREATE TABLE IF NOT EXISTS skips (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  break_id  TEXT NOT NULL,
  reason_id TEXT NOT NULL CHECK (length(reason_id) > 0),
  source    TEXT NOT NULL,
  at_ms     INTEGER NOT NULL
);

-- 计划外自发离席：与 breaks 分开，因为它没有"计划"可言
CREATE TABLE IF NOT EXISTS away_observed (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  occurrence_id TEXT NOT NULL UNIQUE,
  from_ms       INTEGER NOT NULL,
  to_ms         INTEGER NOT NULL,
  away_s        INTEGER NOT NULL,
  idle_s        INTEGER NOT NULL,
  confidence    TEXT NOT NULL,
  source        TEXT NOT NULL,
  -- 1 = 锁屏/显示器关闭（强证据）；0 = 屏幕亮着但空闲（只还债，不清连续段）
  strong        INTEGER NOT NULL DEFAULT 0
);

-- 提醒被抑制的时刻（全屏/演示/用户暂停）：用来解释"今天为什么只提醒了 N 次"
CREATE TABLE IF NOT EXISTS suppressions (
  id     INTEGER PRIMARY KEY AUTOINCREMENT,
  reason TEXT NOT NULL,
  at_ms  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS postpones (
  id       INTEGER PRIMARY KEY AUTOINCREMENT,
  break_id TEXT NOT NULL,
  seconds  INTEGER NOT NULL,
  at_ms    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ratings (
  id     INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms  INTEGER NOT NULL,
  eye    INTEGER NOT NULL,
  neck   INTEGER NOT NULL,
  energy INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hydration (
  id     INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms  INTEGER NOT NULL,
  ml     REAL NOT NULL,
  source TEXT
);
"#;

/// 可以直接从事件流重建的派生表（`rebuild_derived` 用）。
const DERIVED_TABLES: &[&str] = &[
    "sessions",
    "breaks",
    "skips",
    "postpones",
    "ratings",
    "hydration",
];

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        // 并发：selftest / report 可能在 gui 运行时打开同一个库。
        // WAL 让读写不互相阻塞，busy_timeout 避免瞬时 SQLITE_BUSY 直接失败。
        // 内存库不支持 WAL，失败时忽略（`:memory:` 只用于测试）。
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;");
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// 追加一条事件，并同步更新派生表。返回事件行号。
    pub fn append(&mut self, ev: &Event, policy: &LedgerPolicy) -> Result<i64> {
        let payload = serde_json::to_string(&ev.kind)?;
        self.conn.execute(
            "INSERT INTO events (at_ms, kind, payload_json) VALUES (?1, ?2, ?3)",
            params![ev.at_ms, ev.kind.name(), payload],
        )?;
        let rowid = self.conn.last_insert_rowid();
        self.apply_derived(ev, policy)?;
        Ok(rowid)
    }

    /// 按 `at_ms, id` 升序回读全部事件。
    pub fn events(&self) -> Result<Vec<Event>> {
        let mut stmt = self
            .conn
            .prepare("SELECT at_ms, payload_json FROM events ORDER BY at_ms ASC, id ASC")?;
        let rows = stmt.query_map([], |r| {
            let at_ms: i64 = r.get(0)?;
            let payload: String = r.get(1)?;
            Ok((at_ms, payload))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (at_ms, payload) = row?;
            let kind: EventKind = serde_json::from_str(&payload)?;
            out.push(Event::new(at_ms, kind));
        }
        Ok(out)
    }

    /// 用事件流 + 当前策略算余额（不读派生表）。
    pub fn balance(&self, policy: &LedgerPolicy, clock: &dyn Clock) -> Result<Balance> {
        Ok(reduce(&self.events()?, policy, clock))
    }

    /// 清空并从事件流重建所有派生表。幂等；换策略后调用即得"新规矩下的历史投影"。
    pub fn rebuild_derived(&mut self, policy: &LedgerPolicy) -> Result<()> {
        for t in DERIVED_TABLES {
            self.conn.execute(&format!("DELETE FROM {t}"), [])?;
        }
        let events = self.events()?;
        for ev in &events {
            self.apply_derived(ev, policy)?;
        }
        Ok(())
    }

    /// 自检用：证明这个目录真的能建库、能写、能读、能删，且不碰事件流。
    pub fn write_probe(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS __selftest (k TEXT PRIMARY KEY, v TEXT);
             INSERT OR REPLACE INTO __selftest (k, v) VALUES ('probe', 'ok');
             DELETE FROM __selftest WHERE k = 'probe';
             DROP TABLE IF EXISTS __selftest;",
        )?;
        Ok(())
    }

    /// 某个时刻之后的累计水量（毫升）。
    pub fn water_ml_since(&self, since_ms: i64) -> Result<f64> {
        let v: f64 = self.conn.query_row(
            "SELECT COALESCE(SUM(ml), 0) FROM hydration WHERE at_ms >= ?1",
            params![since_ms],
            |r| r.get(0),
        )?;
        Ok(v)
    }

    /// 被抑制的次数（自检与周报用）。
    pub fn suppression_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM suppressions", [], |r| r.get(0))?)
    }

    /// 记入的自发离席笔数（自检与周报用）。
    pub fn away_observed_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM away_observed", [], |r| r.get(0))?)
    }

    pub fn event_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?)
    }

    /// (break_id, reason_id, source) 列表，按时间升序。
    pub fn skip_rows(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT break_id, reason_id, source FROM skips ORDER BY at_ms ASC, id ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// break_id → (outcome, credited_s, actual_s, away_s, idle_s, confidence)。
    pub fn break_row(&self, break_id: &str) -> Result<Option<BreakRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT outcome, credited_s, actual_s, away_s, idle_s, confidence\n               FROM breaks WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![break_id])?;
        match rows.next()? {
            Some(r) => Ok(Some((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))),
            None => Ok(None),
        }
    }

    fn apply_derived(&self, ev: &Event, policy: &LedgerPolicy) -> Result<()> {
        let at = ev.at_ms;
        match &ev.kind {
            EventKind::WorkStarted { session_id } => {
                self.conn.execute(
                    "INSERT INTO sessions (id, started_at_ms, active_s, max_streak_s)
                     VALUES (?1, ?2, 0, 0)
                     ON CONFLICT(id) DO UPDATE SET started_at_ms = excluded.started_at_ms",
                    params![session_id, at],
                )?;
            }
            EventKind::WorkEnded { session_id } | EventKind::SessionClosed { session_id, .. } => {
                self.conn.execute(
                    "UPDATE sessions
                        SET ended_at_ms = ?2,
                            active_s = MAX(0, (?2 - started_at_ms) / 1000),
                            max_streak_s = MAX(max_streak_s, MAX(0, (?2 - started_at_ms) / 1000))
                      WHERE id = ?1",
                    params![session_id, at],
                )?;
            }
            EventKind::BreakScheduled {
                break_id,
                tier,
                planned_s,
            } => {
                self.upsert_break(BreakUpsert {
                    id: break_id,
                    tier: Some(tier.as_str()),
                    planned_s: Some(*planned_s),
                    min_s: None,
                    enforce: None,
                    at_column: "scheduled_at_ms",
                    at,
                })?;
            }
            EventKind::BreakRestStarted {
                break_id,
                tier,
                planned_s,
                min_s,
            } => {
                self.upsert_break(BreakUpsert {
                    id: break_id,
                    tier: Some(tier.as_str()),
                    planned_s: Some(*planned_s),
                    min_s: Some(*min_s),
                    enforce: Some(policy.tiers.get(*tier).enforce),
                    at_column: "rest_started_at_ms",
                    at,
                })?;
            }
            EventKind::BreakRestEnded { break_id } => {
                self.conn.execute(
                    "UPDATE breaks SET rest_ended_at_ms = ?2 WHERE id = ?1",
                    params![break_id, at],
                )?;
            }
            EventKind::BreakSettled {
                break_id,
                tier,
                outcome,
                actual_s,
                away_s,
                idle_s,
                confidence,
            } => {
                // 信用在这一刻按 policy 现算：派生表是"当前规矩下的投影"，不是事实。
                let tp = policy.tiers.get(*tier);
                let credited = credit_for(
                    tp,
                    RestFacts {
                        outcome: *outcome,
                        actual_s: *actual_s,
                        away_s: *away_s,
                        idle_s: *idle_s,
                        confidence: *confidence,
                    },
                    policy,
                );
                let outcome_str = match outcome {
                    crate::event::Outcome::Done => "done",
                    crate::event::Outcome::Partial => "partial",
                    crate::event::Outcome::Skipped => "skipped",
                };
                self.upsert_break(BreakUpsert {
                    id: break_id,
                    tier: Some(tier.as_str()),
                    planned_s: None,
                    min_s: None,
                    enforce: Some(tp.enforce),
                    at_column: "settled_at_ms",
                    at,
                })?;
                self.conn.execute(
                    "UPDATE breaks SET actual_s = ?2, away_s = ?3, idle_s = ?4,
                                       credited_s = ?5, confidence = ?6, outcome = ?7
                      WHERE id = ?1",
                    params![
                        break_id,
                        actual_s,
                        away_s,
                        idle_s,
                        credited,
                        confidence.as_str(),
                        outcome_str
                    ],
                )?;
            }
            EventKind::BreakSkipped {
                break_id,
                tier,
                reason,
            } => {
                // 第二道防线在 SQL 的 CHECK：这里若传空理由会直接报错。
                if reason.id().is_empty() {
                    return Err(Error::Integrity("empty skip reason".into()));
                }
                self.conn.execute(
                    "INSERT INTO skips (break_id, reason_id, source, at_ms) VALUES (?1, ?2, ?3, ?4)",
                    params![break_id, reason.id(), reason.source(), at],
                )?;
                self.upsert_break(BreakUpsert {
                    id: break_id,
                    tier: Some(tier.as_str()),
                    planned_s: None,
                    min_s: None,
                    enforce: Some(policy.tiers.get(*tier).enforce),
                    at_column: "settled_at_ms",
                    at,
                })?;
                self.conn.execute(
                    "UPDATE breaks SET outcome = 'skipped' WHERE id = ?1",
                    params![break_id],
                )?;
            }
            EventKind::BreakPostponed {
                break_id, seconds, ..
            } => {
                self.conn.execute(
                    "INSERT INTO postpones (break_id, seconds, at_ms) VALUES (?1, ?2, ?3)",
                    params![break_id, seconds, at],
                )?;
            }
            EventKind::Rating { eye, neck, energy } => {
                self.conn.execute(
                    "INSERT INTO ratings (at_ms, eye, neck, energy) VALUES (?1, ?2, ?3, ?4)",
                    params![at, eye, neck, energy],
                )?;
            }
            EventKind::Hydration { ml } => {
                self.conn.execute(
                    "INSERT INTO hydration (at_ms, ml, source) VALUES (?1, ?2, 'manual')",
                    params![at, ml],
                )?;
            }
            EventKind::AwayObserved {
                occurrence_id,
                from_ms,
                to_ms,
                away_s,
                idle_s,
                confidence,
                source,
                strong,
            } => {
                self.conn.execute(
                    "INSERT OR REPLACE INTO away_observed
                       (occurrence_id, from_ms, to_ms, away_s, idle_s, confidence, source, strong)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        occurrence_id,
                        from_ms,
                        to_ms,
                        away_s,
                        idle_s,
                        confidence.as_str(),
                        source,
                        *strong as i64
                    ],
                )?;
            }
            EventKind::BreakSuppressed { reason } => {
                self.conn.execute(
                    "INSERT INTO suppressions (reason, at_ms) VALUES (?1, ?2)",
                    params![reason, at],
                )?;
            }
            // 只进事件流，不建派生表：它们没有"当前状态"可言。
            EventKind::ThemeTimeout { .. } | EventKind::ConfigReloaded { .. } => {}
        }
        Ok(())
    }

    /// 派生表的"遇到新事件就补齐/更新一行"。
    /// 派生表里 "遇到新事件就补齐/更新一行 break"。
    fn upsert_break(&self, u: BreakUpsert<'_>) -> Result<()> {
        let enforce = u.enforce.map(|e| match e {
            crate::event::Enforce::None => "none",
            crate::event::Enforce::HoldKey => "hold_key",
            crate::event::Enforce::Away => "away",
        });
        // at_column 只来自本文件内的字面量常量，不存在注入面。
        let col = u.at_column;
        let sql = format!(
            "INSERT INTO breaks (id, tier, enforce, planned_s, min_s, {col})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               tier      = COALESCE(excluded.tier, breaks.tier),
               enforce   = COALESCE(excluded.enforce, breaks.enforce),
               planned_s = COALESCE(excluded.planned_s, breaks.planned_s),
               min_s     = COALESCE(excluded.min_s, breaks.min_s),
               {col} = COALESCE(excluded.{col}, breaks.{col})"
        );
        self.conn.execute(
            &sql,
            params![u.id, u.tier, enforce, u.planned_s, u.min_s, u.at],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{VirtualClock, MIN, SEC};
    use crate::event::{Confidence, Outcome, SkipReason, Tier};

    const T0: i64 = 1_700_000_000_000;

    fn seeded() -> (Store, LedgerPolicy) {
        let policy = LedgerPolicy::default();
        let mut s = Store::in_memory().unwrap();
        let ev = vec![
            Event::new(
                T0,
                EventKind::WorkStarted {
                    session_id: "s1".into(),
                },
            ),
            Event::new(
                T0 + 30 * MIN,
                EventKind::BreakScheduled {
                    break_id: "b1".into(),
                    tier: Tier::Short,
                    planned_s: 90,
                },
            ),
            Event::new(
                T0 + 30 * MIN + SEC,
                EventKind::BreakRestStarted {
                    break_id: "b1".into(),
                    tier: Tier::Short,
                    planned_s: 90,
                    min_s: 40,
                },
            ),
            Event::new(
                T0 + 30 * MIN + 91 * SEC,
                EventKind::BreakRestEnded {
                    break_id: "b1".into(),
                },
            ),
            Event::new(
                T0 + 30 * MIN + 91 * SEC,
                EventKind::BreakSettled {
                    break_id: "b1".into(),
                    tier: Tier::Short,
                    outcome: Outcome::Done,
                    actual_s: 90,
                    away_s: 0,
                    idle_s: 90,
                    confidence: Confidence::High,
                },
            ),
            Event::break_skipped_user(T0 + 60 * MIN, "b2", Tier::Short, "开会").unwrap(),
            Event::new(
                T0 + 70 * MIN,
                EventKind::Rating {
                    eye: 2,
                    neck: 1,
                    energy: 3,
                },
            ),
            Event::new(T0 + 71 * MIN, EventKind::Hydration { ml: 250.0 }),
        ];
        for e in &ev {
            s.append(e, &policy).unwrap();
        }
        (s, policy)
    }

    #[test]
    fn events_round_trip_in_order() {
        let (s, _) = seeded();
        assert_eq!(s.event_count().unwrap(), 8);
        let ev = s.events().unwrap();
        assert_eq!(ev.len(), 8);
        assert_eq!(ev.first().unwrap().kind.name(), "work_started");
        assert_eq!(ev.last().unwrap().kind.name(), "hydration");
    }

    #[test]
    fn skip_reason_is_persisted_with_source() {
        let (s, _) = seeded();
        let rows = s.skip_rows().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "开会");
        assert_eq!(rows[0].2, "user");
    }

    #[test]
    fn empty_reason_is_rejected_by_the_database_too() {
        // 绕过构造器直接写库，必须被 CHECK 拦住：A3 的第二道防线。
        let (s, _) = seeded();
        let r = s.conn.execute(
            "INSERT INTO skips (break_id, reason_id, source, at_ms) VALUES ('bx', '', 'user', 0)",
            [],
        );
        assert!(r.is_err(), "空理由不允许进入 skips 表");
    }

    #[test]
    fn credited_seconds_follow_policy_at_write_time() {
        let (s, policy) = seeded();
        let row = s.break_row("b1").unwrap().unwrap();
        assert_eq!(row.0.as_deref(), Some("done"));
        assert_eq!(
            row.1,
            Some(45),
            "idle 90 × 1/2 = 45（短休息采信 idle 证据）"
        );
        assert_eq!(row.4, Some(90), "idle_s 也落库");
        assert_eq!(row.5.as_deref(), Some("high"));

        // 换成"短休息不采信 idle 证据"的规矩重算：信用应变成 0（away_s = 0）。
        let mut strict = policy;
        strict.tiers.short.accepts_idle = false;
        let mut s2 = Store::in_memory().unwrap();
        let events = s.events().unwrap();
        for e in &events {
            s2.append(e, &strict).unwrap();
        }
        assert_eq!(s2.break_row("b1").unwrap().unwrap().1, Some(0));
    }

    #[test]
    fn rebuild_from_events_is_idempotent_and_matches_incremental() {
        let (mut s, policy) = seeded();
        let before = (s.skip_rows().unwrap(), s.break_row("b1").unwrap());
        s.rebuild_derived(&policy).unwrap();
        let after = (s.skip_rows().unwrap(), s.break_row("b1").unwrap());
        assert_eq!(before, after, "重建派生表必须与增量写入结果一致");
        s.rebuild_derived(&policy).unwrap();
        assert_eq!(s.event_count().unwrap(), 8, "重建不动事件流");
    }

    #[test]
    fn balance_from_store_equals_reduce_of_events() {
        let (s, policy) = seeded();
        let clock = VirtualClock::new(T0 + 71 * MIN);
        let via_store = s.balance(&policy, &clock).unwrap();
        let via_reduce = reduce(&s.events().unwrap(), &policy, &clock);
        assert_eq!(via_store, via_reduce);
        assert_eq!(via_store.taken, 1);
        assert_eq!(via_store.skipped, 1);
        // 工作一直开着（没有 WorkEnded）：信用在结算时刻抵债，之后继续累积。
        assert_eq!(via_store.debt_s, 39);
    }

    #[test]
    fn system_skip_lands_with_constant_reason() {
        let policy = LedgerPolicy::default();
        let mut s = Store::in_memory().unwrap();
        s.append(
            &Event::break_skipped_system(T0, "b9", Tier::Long, SkipReason::Forced),
            &policy,
        )
        .unwrap();
        let rows = s.skip_rows().unwrap();
        assert_eq!(rows[0].1, "forced");
        assert_eq!(rows[0].2, "forced");
    }
}
