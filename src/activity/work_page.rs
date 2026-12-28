//! Bounded mobile views of work. Select the page before expanding worktree,
//! attempt and trial details. The desktop still uses the complete Team.
use super::*;
use serde_json::{Value, json};

const LIMIT: i64 = 10;

impl Activity {
    pub fn work_page(&self, thread: &str, section: &str, page: i64) -> Result<Value> {
        let tx = self.connection.unchecked_transaction()?;
        let history = match section {
            "workspaces" => false,
            "history" => true,
            _ => anyhow::bail!("unknown work tab"),
        };
        let total: i64 = tx.query_row(
            if history {
                "SELECT (SELECT count(*) FROM seats s JOIN turns t ON t.id=s.turn_id
                WHERE t.thread_id=?1 AND t.brain_check=0) +
                (SELECT count(*) FROM merges WHERE thread_id=?1)"
            } else {
                "SELECT count(*) FROM workspaces WHERE thread_id=?1"
            },
            [thread],
            |r| r.get(0),
        )?;
        let page = page.clamp(1, ((total + LIMIT - 1) / LIMIT).max(1));
        let offset = (page - 1) * LIMIT;
        let rows = if history {
            // Use the persistent id to break ties when a team is started together.
            let mut query = tx.prepare_cached(
                "SELECT kind,id,at FROM (
                    SELECT 'seat' AS kind,s.id,s.started_at AS at
                    FROM seats s JOIN turns t ON t.id=s.turn_id
                    WHERE t.thread_id=?1 AND t.brain_check=0
                    UNION ALL
                    SELECT 'trial',id,created_at FROM merges WHERE thread_id=?1
                ) ORDER BY at DESC,kind,id LIMIT ?2 OFFSET ?3",
            )?;
            let mut seats = tx.prepare_cached(
                "SELECT r.role,r.lead,r.read_only,r.state,r.agent,r.model,r.reasoning,
                 r.outcome,r.error_kind,r.manager,r.org_role,r.title,t.ordinal,a.checks,
                 (SELECT count(*) FROM messages WHERE sender=a.peer_id AND thread_id=t.thread_id),
                 (SELECT CASE WHEN w.state='open' AND
                       (SELECT trial_state FROM v_team WHERE workspace_id=w.id)='applied'
                       THEN 'applied' ELSE w.state END
                    FROM workspaces w WHERE w.thread_id=t.thread_id AND w.seat_id=r.seat_id
                    ORDER BY w.created_at DESC,w.rowid DESC LIMIT 1),r.background
                 FROM v_roster r JOIN turns t ON t.id=r.turn_id
                 LEFT JOIN attempts a ON a.id=r.attempt_id
                 WHERE r.seat_id=?1 AND r.thread_id=?2",
            )?;
            let mut trials = tx.prepare_cached(
                "SELECT workspace,n,state,json_array_length(files),json_array_length(overlap),
                        json_array_length(conflicts),checks,error
                 FROM v_merges WHERE merge_id=?1 AND thread_id=?2",
            )?;
            let mut rows = Vec::new();
            let mut ids = query.query(params![thread, LIMIT, offset])?;
            while let Some(row) = ids.next()? {
                let kind: String = row.get(0)?;
                let id: String = row.get(1)?;
                let at: i64 = row.get(2)?;
                let entry = if kind == "trial" {
                    trials.query_row(params![id, thread], |r| {
                        Ok(json!({
                            "kind": kind, "id": id, "at": at,
                            "workspace": r.get::<_, String>(0)?,
                            "n": r.get::<_, i64>(1)?,
                            "state": r.get::<_, String>(2)?,
                            "files": r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                            "overlap": r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                            "conflicts": r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                            "checks": decoded(r, 6)?,
                            "error": r.get::<_, Option<String>>(7)?
                        }))
                    })?
                } else {
                    seats.query_row(params![id, thread], |r| {
                        let field = |n: usize| r.get::<_, Option<String>>(n);
                        let checks = decoded(r, 13)?;
                        Ok(json!({
                            "kind": kind, "id": id, "at": at, "role": field(0)?,
                            "lead": r.get::<_, bool>(1)?, "read_only": r.get::<_, bool>(2)?,
                            "state": field(3)?, "agent": field(4)?, "model": field(5)?,
                            "reasoning": field(6)?, "outcome": field(7)?, "error_kind": field(8)?,
                            "manager": field(9)?, "org_role": field(10)?, "title": field(11)?,
                            "ordinal": r.get::<_, i64>(12)?, "checks": checks.len(),
                            "passed": checks.iter().filter(|c| c["passed"] == true).count(),
                            "messages": r.get::<_, i64>(14)?, "workspace": field(15)?,
                            "background": r.get::<_, bool>(16)?, "prior": false
                        }))
                    })?
                };
                rows.push(entry);
            }
            rows
        } else {
            tx.prepare_cached("SELECT workspace_id,name,title,state,created_at,seat_state,agent,model,doing,trial_id,trial_state
                 FROM v_team WHERE thread_id=?1
                 ORDER BY (state='open') DESC,created_at DESC,workspace_id LIMIT ?2 OFFSET ?3")?
                .query_map(params![thread, LIMIT, offset], |r| {
                    let field = |n: usize| r.get::<_, Option<String>>(n);
                    Ok(json!({
                        "kind": "workspace", "id": field(0)?, "name": field(1)?,
                        "title": field(2)?, "state": field(3)?, "at": r.get::<_, i64>(4)?,
                        "seat_state": field(5)?, "agent": field(6)?, "model": field(7)?,
                        "doing": field(8)?, "trial": field(9)?, "trial_state": field(10)?
                    }))
                })?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.commit()?;
        Ok(json!({"page":page,"limit":LIMIT,"total":total,"rows":rows}))
    }
}

fn decoded(row: &rusqlite::Row<'_>, n: usize) -> rusqlite::Result<Vec<Value>> {
    Ok(row
        .get::<_, Option<String>>(n)?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}
