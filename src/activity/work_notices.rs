//! Durable notifications for interactive work, recorded in the same transaction as the event.
use super::{Activity, millis, residents::Finished};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

pub(crate) const BRAIN_REPORT_COLUMN: &str = "INTEGER NOT NULL DEFAULT 0 CHECK (brain_report IN (0,1) AND (brain_report=0 OR kind='completed'))";

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS work_notices (
  notice_id INTEGER PRIMARY KEY REFERENCES notices(id) ON DELETE CASCADE,
  target TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('action','completed')),
  brain_report INTEGER NOT NULL DEFAULT 0 CHECK (brain_report IN (0,1) AND (brain_report=0 OR kind='completed')),
  UNIQUE(kind, target)
);
CREATE TABLE IF NOT EXISTS work_pushes (
  notice_id INTEGER NOT NULL REFERENCES work_notices(notice_id) ON DELETE CASCADE,
  subscription_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  next_at INTEGER NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  status TEXT,
  PRIMARY KEY(notice_id, subscription_id)
);
CREATE TRIGGER IF NOT EXISTS work_notice_prompt AFTER INSERT ON prompts
WHEN NEW.answer IS NULL AND NOT EXISTS (
  SELECT 1 FROM turns WHERE id=NEW.turn_id AND origin='routine'
)
BEGIN
  INSERT INTO notices(kind, thread_id, prompt_id, title, mac, phone, created_at)
  VALUES ('ask', NEW.thread_id, NEW.id, 'Action required', 'pending_work', 'pending_work', NEW.created_at);
  INSERT INTO work_notices(notice_id, target, kind) VALUES(last_insert_rowid(), NEW.id, 'action');
END;

-- A notice rides on the write that ends a turn and must never fail it: a turn ended without a
-- time is noticed at the moment it is seen. The first trigger took the time as given.
DROP TRIGGER IF EXISTS work_notice_turn;
CREATE TRIGGER IF NOT EXISTS work_notice_turn_ended AFTER UPDATE OF state ON turns
WHEN NEW.state='completed' AND OLD.state IN ('running','queued')
  AND COALESCE(NEW.origin, '') NOT IN ('routine','greeting','background','merge','mail')
  AND NOT EXISTS (SELECT 1 FROM work_notices WHERE kind='completed' AND target=NEW.id)
BEGIN
  INSERT INTO notices(kind, thread_id, title, mac, phone, created_at)
  VALUES ('report', NEW.thread_id, 'Work completed', 'pending_work', 'pending_work',
    COALESCE(NEW.ended_at, CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)));
  INSERT INTO work_notices(notice_id, target, kind) VALUES(last_insert_rowid(), NEW.id, 'completed');
END;
"#;

#[derive(Clone, Debug, Serialize)]
pub struct WorkNotice {
    pub id: i64,
    pub thread: String,
    pub target: String,
    pub kind: String,
    pub title: String,
    pub created_at: i64,
    pub read_at: Option<i64>,
    pub expires_at: i64,
    pub resolved: bool,
    pub desktop_status: String,
    pub phone_status: String,
}

impl WorkNotice {
    pub fn action(&self) -> bool {
        self.kind == "action"
    }

    pub fn brain(&self) -> bool {
        self.kind == "brain"
    }

    pub fn current(&self, now: i64) -> bool {
        !self.resolved && self.read_at.is_none() && self.expires_at > now
    }
}

const SELECT: &str = "SELECT n.id, n.thread_id, w.target,
    CASE WHEN w.brain_report=1 THEN 'brain' ELSE w.kind END,
    COALESCE(NULLIF(t.title,''), 'Orochi'), n.created_at, n.read_at,
    min(COALESCE(p.expires_at, n.created_at + 86400000),
        n.created_at + CASE WHEN w.kind='action' AND p.expires_at IS NULL
                            THEN 900000 ELSE 86400000 END),
    w.kind='action' AND (p.id IS NULL OR p.answer IS NOT NULL), n.mac, n.phone
  FROM work_notices w JOIN notices n ON n.id=w.notice_id JOIN threads t ON t.id=n.thread_id
  LEFT JOIN prompts p ON p.id=n.prompt_id";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkNotice> {
    Ok(WorkNotice {
        id: r.get(0)?,
        thread: r.get(1)?,
        target: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        created_at: r.get(5)?,
        read_at: r.get(6)?,
        expires_at: r.get(7)?,
        resolved: r.get(8)?,
        desktop_status: r.get(9)?,
        phone_status: r.get(10)?,
    })
}

impl Activity {
    /// Called inside the transaction that records the report and settles the firing.
    pub(crate) fn queue_brain_report_notice(
        &self,
        done: &Finished,
        kind: &str,
        body: &str,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO notices (kind, thread_id, routine_id, title, body, mac, phone, created_at)
             VALUES (?1,?2,?3,'Orochi Brain',?4,'pending_work','pending_work',?5)",
            params![kind, done.thread_id, done.routine_id, body, millis()],
        )?;
        self.connection.execute(
            "INSERT INTO work_notices (notice_id, target, kind, brain_report)
             VALUES (?1,?2,'completed',1)",
            params![self.connection.last_insert_rowid(), done.turn_id],
        )?;
        Ok(())
    }

    pub fn work_notice(&self, id: i64) -> Result<Option<WorkNotice>> {
        Ok(self
            .connection
            .query_row(&format!("{SELECT} WHERE n.id=?1"), [id], row)
            .optional()?)
    }

    pub fn work_notices(&self) -> Result<Vec<WorkNotice>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY n.id DESC LIMIT 50"))?;
        Ok(statement
            .query_map([], row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn pending_work_notices(&self, phone: bool) -> Result<Vec<WorkNotice>> {
        let sink = if phone { "phone" } else { "mac" };
        let mut statement = self.connection.prepare(&format!(
            "{SELECT} WHERE n.{sink}='pending_work' ORDER BY w.kind, n.id LIMIT 100"
        ))?;
        Ok(statement
            .query_map([], row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Mark only the notification whose content was presented.
    pub fn see_work_notice(&self, id: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE notices SET read_at=?2 WHERE id=?1 AND read_at IS NULL
              AND EXISTS (SELECT 1 FROM work_notices WHERE notice_id=?1)",
            params![id, millis()],
        )?;
        Ok(())
    }

    pub fn see_work_target(&self, thread: &str, target: &str, viewed_through: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE notices SET read_at=?3 WHERE thread_id=?1 AND read_at IS NULL AND created_at<=?4 AND id IN
             (SELECT notice_id FROM work_notices WHERE target=?2)",
            params![thread, target, millis(), viewed_through],
        )?;
        Ok(())
    }

    pub fn desktop_presence(&self, focused: bool) -> Result<()> {
        self.connection.execute(
            "INSERT INTO app_state(key,value) VALUES ('desktop_presence',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [if focused { millis() } else { -millis() }],
        )?;
        Ok(())
    }

    pub fn desktop_presence_at(&self) -> Result<i64> {
        Ok(self
            .connection
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM app_state WHERE key='desktop_presence'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Only one OS sink (the window or the macOS fallback) may claim a notification.
    pub fn claim_work_desktop(&self, id: i64, status: &str) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE notices SET mac=?2 WHERE id=?1 AND mac='pending_work'",
            params![id, status],
        )? == 1)
    }
}
