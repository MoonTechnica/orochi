//! The last working group remains visible across intervening solo turns.
//! We project only route, delivery and verification facts. Never copy the
//! conversation, tool arguments, session credentials or peer mail to this view.
use super::Activity;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DevelopmentTeam {
    pub turn: String,
    pub ordinal: i64,
    pub state: String,
    pub routes: Vec<TeamRoute>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamRoute {
    pub seat_id: String,
    pub role: String,
    pub lead: bool,
    pub read_only: bool,
    pub background: bool,
    pub manager: Option<String>,
    pub org_role: Option<String>,
    pub workspace: Option<String>,
    pub state: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub outcome: Option<String>,
    pub error_kind: Option<String>,
    pub messages: usize,
    pub checks: usize,
    pub passed: usize,
    pub prior: bool,
}

impl DevelopmentTeam {
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("team · turn {} · {}", self.ordinal, self.state)];
        for route in &self.routes {
            let mut parts = vec![route.role.as_str()];
            if route.lead {
                parts.push("lead");
            }
            if route.read_only {
                parts.push("read only");
            }
            parts.extend(
                [
                    route.agent.as_deref(),
                    route.model.as_deref(),
                    route.reasoning.as_deref(),
                ]
                .into_iter()
                .flatten(),
            );
            if let Some(manager) = route.manager.as_deref() {
                parts.push(manager);
            }
            if let Some(org_role) = route.org_role.as_deref() {
                parts.push(org_role);
            }
            if let Some(workspace) = route.workspace.as_deref() {
                parts.push(workspace);
            }
            if route.prior {
                parts.push("handed over");
            }
            parts.push(
                route
                    .error_kind
                    .as_deref()
                    .or(route.outcome.as_deref())
                    .unwrap_or(&route.state),
            );
            let mut row = format!("  {} · {} messages", parts.join(" · "), route.messages);
            if route.checks > 0 {
                row.push_str(&format!(
                    " · {}/{} checks passed",
                    route.passed, route.checks
                ));
            }
            lines.push(row);
        }
        lines
    }
}

impl Activity {
    /// Restore the last deliberately assembled team, not an ad hoc review or a
    /// conversation panel. Count actual foreground seats, never requested helpers.
    pub fn project_team_size(&self, thread: &str) -> Result<Option<usize>> {
        Ok(self.connection.query_row(
            "SELECT max(2, (SELECT count(*) FROM seats s WHERE s.turn_id=t.id AND s.background=0))
             FROM turns t WHERE t.thread_id=?1 AND
               (t.origin IN ('project_launch','brain_team') OR
                (t.shape='seats' AND t.origin IS NULL AND t.steps='auto'
                 AND CASE WHEN json_valid(t.descriptor)
                   THEN json_extract(t.descriptor,'$.collaborative')=1
                     AND json_extract(t.descriptor,'$.task_type')<>'discussion' END
                 AND EXISTS(SELECT 1 FROM seats s WHERE s.turn_id=t.id AND s.lead=1 AND s.read_only=0)))
             ORDER BY t.ordinal DESC LIMIT 1",
            [thread], |row| row.get::<_,i64>(0),
        ).optional()?.map(|n| (n as usize).min(crate::router::roles::MAX_SEATS)))
    }

    pub fn development_team(&self, thread: &str) -> Result<Option<DevelopmentTeam>> {
        let Some((turn, ordinal, state)) = self
            .connection
            .query_row(
                "SELECT t.id, t.ordinal, t.state FROM turns t
             WHERE t.thread_id=?1 AND (t.shape='seats' OR
               EXISTS(SELECT 1 FROM seats h WHERE h.turn_id=t.id AND h.background=1 AND h.origin='lead' AND h.read_only=0))
               AND EXISTS(SELECT 1 FROM seats s WHERE s.turn_id=t.id AND s.lead=1 AND s.read_only=0)
             ORDER BY t.ordinal DESC LIMIT 1",
                [thread],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        // Applying commits the trial before the separate workspace close is recorded.
        let mut statement = self.connection.prepare(
            "WITH team AS (SELECT * FROM seats WHERE turn_id=?1 AND (background=0 OR origin='lead')), room AS (
               SELECT a.peer_id, count(m.id) AS sent
               FROM team s JOIN attempts a ON a.seat_id=s.id
               JOIN messages m ON m.sender=a.peer_id AND m.thread_id=?2
               WHERE (m.recipient='*' OR EXISTS(
                   SELECT 1 FROM attempts dest JOIN team d ON d.id=dest.seat_id
                   WHERE dest.peer_id=m.recipient AND d.id<>s.id))
               GROUP BY a.peer_id)
             SELECT s.role,s.lead,s.read_only,s.state,a.agent,a.model,a.reasoning,a.outcome,
                    a.error_kind,coalesce(room.sent,0),a.checks,
                    EXISTS(SELECT 1 FROM attempts next WHERE next.seat_id=s.id AND next.n>a.n),
                    s.background,s.manager,s.org_role,
                    (SELECT CASE WHEN w.state='open' AND
                                      (SELECT trial_state FROM v_team WHERE workspace_id=w.id)='applied' THEN 'applied'
                                 ELSE w.state END
                     FROM workspaces w WHERE w.thread_id=?2 AND w.seat_id=s.id
                     ORDER BY w.created_at DESC, w.rowid DESC LIMIT 1),
                    s.id
             FROM team s LEFT JOIN attempts a ON a.seat_id=s.id LEFT JOIN room ON room.peer_id=a.peer_id
             ORDER BY s.ordinal,s.started_at,s.id,a.n"
        )?;
        let routes: Vec<TeamRoute> = statement
            .query_map(params![turn, thread], |r| {
                let checks = r
                    .get::<_, Option<String>>(10)?
                    .and_then(|s| serde_json::from_str::<Vec<crate::types::CheckResult>>(&s).ok())
                    .unwrap_or_default();
                Ok(TeamRoute {
                    seat_id: r.get(16)?,
                    role: r.get(0)?,
                    lead: r.get(1)?,
                    read_only: r.get(2)?,
                    state: r.get(3)?,
                    agent: r.get(4)?,
                    model: r.get(5)?,
                    reasoning: r.get(6)?,
                    outcome: r.get(7)?,
                    error_kind: r.get(8)?,
                    messages: r.get::<_, i64>(9)? as usize,
                    checks: checks.len(),
                    passed: checks.iter().filter(|c| c.passed).count(),
                    prior: r.get(11)?,
                    background: r.get(12)?,
                    manager: r.get(13)?,
                    org_role: r.get(14)?,
                    workspace: r.get(15)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let state = if state == "completed"
            && routes.iter().any(|r| {
                r.background
                    && !r.prior
                    && !matches!(r.state.as_str(), "done" | "failed" | "cancelled")
            }) {
            "running".to_string()
        } else {
            state
        };
        Ok(Some(DevelopmentTeam {
            turn,
            ordinal,
            state,
            routes,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity::{Origin, SeatState},
        merge::{State, Trial},
        workspaces::{Closed, Workspace},
    };

    #[test]
    fn development_team_uses_applied_trial_while_workspace_close_is_unrecorded() {
        let dir = tempfile::tempdir().unwrap();
        let db = Activity::open(dir.path(), 30).unwrap();
        db.project("project", dir.path()).unwrap();
        let thread = db
            .create_thread(
                "project",
                dir.path(),
                None,
                "repo-hash",
                Origin::Console,
                &Default::default(),
                "ask",
            )
            .unwrap();
        let turn = db
            .queue_turn(&thread, "Implement", &[], "auto", "terminal")
            .unwrap();
        db.create_seat(&turn, 0, "lead", true, false, None, None)
            .unwrap();
        let helper = db
            .create_seat(&turn, 1, "engineer", false, false, None, None)
            .unwrap();
        db.seat_details(&helper, None, true, "lead").unwrap();
        db.seat_state(&helper, SeatState::Done).unwrap();
        let workspace = Workspace {
            id: None,
            parent_id: None,
            name: "engineer".into(),
            root: dir.path().join("engineer"),
            base: "base".into(),
            title: "Implement".into(),
            parent: None,
            paths: vec![],
        };
        db.open_workspace(&thread, &workspace, Some(&helper))
            .unwrap();
        let mut trial = Trial {
            id: "engineer-1".into(),
            workspace: workspace.name.clone(),
            n: 1,
            state: State::Clean,
            root: dir.path().join("trial"),
            worktree: dir.path().join("trial"),
            ours: "ours".into(),
            theirs: "theirs".into(),
            base: workspace.base,
            merged: "merged".into(),
            files: vec![],
            overlap: vec![],
            conflicts: vec![],
            checks: vec![],
            error: None,
        };
        let workspace_state = || {
            let team = db.development_team(&thread).unwrap().unwrap();
            team.routes
                .into_iter()
                .find(|r| r.seat_id == helper)
                .unwrap()
                .workspace
        };
        db.record_merge(&thread, &trial).unwrap();
        assert_eq!(workspace_state().as_deref(), Some("open"));
        trial.state = State::Applied;
        db.record_merge(&thread, &trial).unwrap();
        assert_eq!(workspace_state().as_deref(), Some("applied"));
        db.close_workspace(
            &thread,
            &Closed {
                name: workspace.name,
                how: "merge".into(),
                merged: vec!["src/lib.rs".into()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(workspace_state().as_deref(), Some("merged"));
    }
}
