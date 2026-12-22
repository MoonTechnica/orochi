use super::{Activity, millis};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS stop_requests (
  turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
  notified INTEGER NOT NULL DEFAULT 0
);";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnStop {
    Lead,
    Team,
}

pub(crate) enum StopSeats {
    One(String),
    AllBackground,
}

impl StopSeats {
    pub(crate) fn parse(payload: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(payload).ok()?;
        let fields = value.as_object()?;
        if fields.len() != 1 {
            return None;
        }
        match (fields.get("seat"), fields.get("background")) {
            (Some(seat), None) => Some(Self::One(seat.as_str()?.to_owned())),
            (None, Some(background)) if background.as_str() == Some("all") => {
                Some(Self::AllBackground)
            }
            _ => None,
        }
    }
}

impl Activity {
    /// The host may already have delivered a key. The recorded target is
    /// authoritative until the owner closes this turn.
    pub(crate) fn pending_stop(&self, thread: &str, turn: &str) -> Result<Option<TurnStop>> {
        if self.request_stop_pending(thread, turn)? {
            Ok(Some(TurnStop::Team))
        } else if self.interrupt_pending(thread, turn)? {
            Ok(Some(TurnStop::Lead))
        } else {
            Ok(None)
        }
    }

    /// Serialize acceptance and completion so a successful stop always fences
    /// the next automatic turn, even if the last agent response raced the host.
    pub(crate) fn finish_chat_turn(
        &self,
        thread: &str,
        turn: &str,
        state: super::TurnState,
        reserve: bool,
    ) -> Result<Option<TurnStop>> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let stop = self.pending_stop(thread, turn)?;
        let state = if stop.is_some() {
            self.apply_interrupt(thread, turn)?;
            super::TurnState::Interrupted
        } else {
            state
        };
        self.write_turn_state(turn, state)?;
        if reserve && stop.is_none() && state == super::TurnState::Completed {
            tx.execute(
                "UPDATE turns SET wake_reserved=1 WHERE thread_id=?1 AND id=?2",
                params![thread, turn],
            )?;
        }
        tx.commit()?;
        if state == super::TurnState::Completed {
            crate::notify::work::wake_remembered(&self.data);
        }
        Ok(stop)
    }

    /// Called after the next automatic turn is claimed, or with no successor
    /// when a request ends. Retarget a stop even if the host already took its key.
    pub(crate) fn release_wake(
        &self,
        thread: &str,
        previous: &str,
        successor: Option<&str>,
    ) -> Result<bool> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE turns SET wake_reserved=0 WHERE thread_id=?1 AND id=?2 AND wake_reserved=1",
            params![thread, previous],
        )? == 0
        {
            return Ok(false);
        }
        let stopped = if let Some(next) = successor {
            tx.execute(
                "UPDATE controls SET interrupt_turn=?3
                 WHERE thread_id=?1 AND kind='interrupt' AND interrupt_turn=?2 AND applied_at IS NULL
                   AND EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND id=?3 AND state='running')",
                params![thread, previous, next],
            )? > 0
        } else if self.apply_interrupt(thread, previous)? {
            self.write_turn_state(previous, super::TurnState::Interrupted)?;
            true
        } else {
            false
        };
        tx.commit()?;
        Ok(stopped)
    }

    /// Register a stop only for the thread's current running turn. The row remains available
    /// for the runtime to check at dispatch boundaries independently of host notification.
    pub fn stop_request(&self, thread: &str, turn: &str) -> Result<bool> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        if running_turn(&tx, thread)?.as_deref() != Some(turn) {
            return Ok(false);
        }
        let added = tx.execute(
            "INSERT INTO stop_requests (turn_id) VALUES (?1) ON CONFLICT DO NOTHING",
            [turn],
        )? == 1;
        tx.commit()?;
        Ok(added)
    }

    /// Also true after the host has queued the key, including during the gap before receipt.
    /// A runtime that still owns this turn can fence its follow-up work after the turn closes.
    pub fn request_stop_pending(&self, thread: &str, turn: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM stop_requests s JOIN turns t ON t.id=s.turn_id
             WHERE t.thread_id=?1 AND t.id=?2)",
            params![thread, turn],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn take_request_stop(&self, thread: &str, host: &str) -> Result<Option<String>> {
        let turn: Option<String> = self
            .connection
            .query_row(
                "SELECT s.turn_id FROM stop_requests s JOIN turns t ON t.id=s.turn_id
             WHERE s.notified=0 AND t.thread_id=?1 AND t.host_id=?2 AND t.state='running'
             ORDER BY t.ordinal LIMIT 1",
                params![thread, host],
                |row| row.get(0),
            )
            .optional()?;
        let Some(turn) = turn else {
            return Ok(None);
        };
        let notified = self.connection.execute(
            "UPDATE stop_requests SET notified=1 WHERE notified=0 AND turn_id=?1",
            [&turn],
        )? == 1;
        Ok(notified.then_some(turn))
    }

    pub(super) fn queue_interrupt(&self, thread: &str) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        if !self.cancel_hold_in_transaction(thread, None)? {
            let turn = match running_turn(&tx, thread)? {
                Some(turn) => Some(turn),
                None => reserved_wake(&tx, thread)?,
            };
            tx.execute(
                "INSERT INTO controls (thread_id, kind, interrupt_turn, created_at)
                 VALUES (?1,'interrupt',?2,?3)",
                params![thread, turn, millis()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A turn-bound Esc stays visible until the session applies it, even after a client host
    /// has taken its control row. The same operation may only be applied once.
    pub fn interrupt_pending(&self, thread: &str, turn: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM controls
             WHERE thread_id=?1 AND kind='interrupt' AND interrupt_turn=?2 AND applied_at IS NULL)",
            params![thread, turn],
            |row| row.get(0),
        )?)
    }

    pub fn apply_interrupt(&self, thread: &str, turn: &str) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE controls SET applied_at=?3, consumed_at=COALESCE(consumed_at,?3)
             WHERE thread_id=?1 AND kind='interrupt' AND interrupt_turn=?2 AND applied_at IS NULL",
            params![thread, turn, millis()],
        )? > 0)
    }

    pub(super) fn queue_seat_stop(&self, thread: &str, payload: &str) -> Result<()> {
        let Some(target) = StopSeats::parse(payload) else {
            return Ok(());
        };
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        if let StopSeats::One(seat) = target
            && !self.background_seat_running(thread, &seat)?
        {
            return Ok(());
        }
        tx.execute(
            "INSERT INTO controls (thread_id, kind, payload, created_at)
             SELECT id,'stop',?2,?3 FROM threads WHERE id=?1",
            params![thread, payload, millis()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn background_seat_running(&self, thread: &str, seat: &str) -> Result<bool> {
        let owner = self
            .connection
            .query_row(
                "SELECT h.pid,h.start FROM seats s JOIN turns t ON t.id=s.turn_id
             JOIN hosts h ON h.thread_id=t.thread_id AND h.id=t.host_id
             WHERE t.thread_id=?1 AND s.id=?2 AND s.background=1 AND s.ended_at IS NULL
               AND s.state IN ('choosing','starting','working','asking','checking')",
                params![thread, seat],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(owner.is_some_and(|(pid, start)| crate::process::owner_alive(pid, start)))
    }
}

fn reserved_wake(connection: &Connection, thread: &str) -> Result<Option<String>> {
    let row = connection.query_row(
        "SELECT t.id,h.pid,h.start FROM turns t JOIN hosts h ON h.id=t.host_id AND h.thread_id=t.thread_id
         WHERE t.thread_id=?1 AND t.wake_reserved=1 AND t.state='completed'
         ORDER BY t.ordinal DESC LIMIT 1",
        [thread],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    Ok(row.and_then(|(turn, pid, start)| crate::process::owner_alive(pid, start).then_some(turn)))
}

fn running_turn(connection: &Connection, thread: &str) -> Result<Option<String>> {
    let running = connection
        .query_row(
            "SELECT t.id,h.pid,h.start FROM turns t
         LEFT JOIN hosts h ON h.thread_id=t.thread_id AND h.id=t.host_id
         WHERE t.thread_id=?1 AND t.state='running'
         ORDER BY t.ordinal LIMIT 1",
            [thread],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    Ok(running
        .and_then(|(turn, pid, start)| crate::process::owner_alive(pid?, start?).then_some(turn)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{activity::Origin, types::Overrides};

    #[test]
    fn a_consumed_interrupt_between_rounds_only_stops_the_reserved_wake() {
        use crate::activity::TurnState;
        let root = tempfile::tempdir().unwrap();
        let db = Activity::open(root.path(), 30).unwrap();
        let client = Activity::attach(root.path(), 30).unwrap();
        let (thread, first, host) = db
            .start_thread(
                root.path(),
                "salt",
                "repo",
                Origin::Console,
                "continue",
                &[],
                &Overrides::default(),
                "ask",
                "solo",
            )
            .unwrap();
        let begin = |text| {
            let next = db
                .queue_turn(&thread, text, &[], "auto", "terminal")
                .unwrap();
            assert!(db.claim_turn(&next, &host).unwrap());
            next
        };
        db.finish_chat_turn(&thread, &first, TurnState::Completed, true)
            .unwrap();
        assert!(!client.stop_request(&thread, &first).unwrap());
        client.control(&thread, "interrupt", None).unwrap();
        let (_, _, target) = db.take_host_control(&thread).unwrap().unwrap();
        assert_eq!(target.as_deref(), Some(first.as_str()));
        let second = begin("automatic wake");
        assert!(db.release_wake(&thread, &first, Some(&second)).unwrap());
        assert_eq!(
            db.pending_stop(&thread, &second).unwrap(),
            Some(TurnStop::Lead)
        );
        assert_eq!(
            db.finish_chat_turn(&thread, &second, TurnState::Completed, true)
                .unwrap(),
            Some(TurnStop::Lead)
        );

        let other = begin("different request");
        assert_eq!(db.pending_stop(&thread, &other).unwrap(), None);
        db.finish_chat_turn(&thread, &other, TurnState::Completed, true)
            .unwrap();
        client.control(&thread, "interrupt", None).unwrap();
        assert!(db.release_wake(&thread, &other, None).unwrap());
        let fresh = begin("another request");
        assert_eq!(db.pending_stop(&thread, &fresh).unwrap(), None);
        db.finish_chat_turn(&thread, &fresh, TurnState::Completed, false)
            .unwrap();
        client.control(&thread, "interrupt", None).unwrap();
        assert!(db.take_host_control(&thread).unwrap().unwrap().2.is_none());
    }

    #[test]
    fn taking_the_host_notification_leaves_the_request_stop_visible() {
        let root = tempfile::tempdir().unwrap();
        let db = Activity::open(root.path(), 30).unwrap();
        let (thread, turn, host) = db
            .start_thread(
                root.path(),
                "salt",
                "repo",
                Origin::Console,
                "check",
                &[],
                &Overrides::default(),
                "ask",
                "solo",
            )
            .unwrap();

        assert!(db.stop_request(&thread, &turn).unwrap());
        assert_eq!(db.take_request_stop(&thread, "other").unwrap(), None);
        assert_eq!(
            db.take_request_stop(&thread, &host).unwrap(),
            Some(turn.clone())
        );
        assert_eq!(db.take_request_stop(&thread, &host).unwrap(), None);
        assert!(db.request_stop_pending(&thread, &turn).unwrap());
    }
}
