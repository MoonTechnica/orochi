//! The board (`docs/board-design.md`): where a conversation's work stands, as tickets in four
//! columns. Nothing here is a record of its own but the person's tasks. A ticket is the lead's
//! plan step, a member's assignment, a part the work was divided into, the lead's own
//! checklist where it kept no plan, or a task the person added, and each is moved by whoever
//! it belongs to: an agent's by the agent, the person's by the person or by the lead that took
//! it into its plan, whichever spoke last.
use super::{Activity, Member, millis};
use crate::chat::manager::{Plan, step_status};
use crate::prepared::Prepared;
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS tasks (
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  n INTEGER NOT NULL,
  title TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo','doing','done','blocked')),
  asked_at INTEGER,
  told_at INTEGER,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  PRIMARY KEY (thread_id, n));
CREATE TRIGGER IF NOT EXISTS ch_tasks_i AFTER INSERT ON tasks BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('tasks',new.n,new.thread_id,new.updated_at); END;
CREATE TRIGGER IF NOT EXISTS ch_tasks_u AFTER UPDATE ON tasks BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('tasks',new.n,new.thread_id,new.updated_at); END;
CREATE TRIGGER IF NOT EXISTS ch_tasks_d AFTER DELETE ON tasks BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('tasks',old.n,old.thread_id,old.updated_at); END;
"#;

/// A task as the person wrote it, at most.
pub const TASK_CHARS: usize = 2_000;
/// The person's tasks one conversation holds: a board, not a tracker.
pub const TASKS: usize = 200;
/// A table of its own in the list of added ones: beside `tasks` it was made only in a store
/// that had no `tasks` yet, and every board read of an older store failed.
pub(super) const CUT_TICKETS: &str = r#"
-- A ticket Orochi cut itself for a turn whose lead worked and cut none (`chat/ticket.rs`).
CREATE TABLE IF NOT EXISTS cut_tickets (
  turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  told_at INTEGER,
  created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS cut_tickets_thread ON cut_tickets (thread_id, created_at);
CREATE TRIGGER IF NOT EXISTS ch_cut_tickets_i AFTER INSERT ON cut_tickets BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('cut_tickets',new.rowid,new.thread_id,new.created_at); END;
"#;

/// Work the lead gave out while every member of the team was busy: it waits here, a ticket
/// nobody holds yet, until one of them is free. `host` is the console that holds the request.
pub(super) const WAITING: &str = r#"
CREATE TABLE IF NOT EXISTS waiting (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  host TEXT NOT NULL,
  title TEXT NOT NULL,
  created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS waiting_thread ON waiting(thread_id);
CREATE TRIGGER IF NOT EXISTS ch_waiting_i AFTER INSERT ON waiting BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('waiting',new.id,new.thread_id,new.created_at); END;
CREATE TRIGGER IF NOT EXISTS ch_waiting_d AFTER DELETE ON waiting BEGIN
  INSERT INTO changes (tbl,row,thread_id,at) VALUES ('waiting',old.id,old.thread_id,old.created_at); END;
"#;

/// What a helper that looks over running work is started for (`chat::look_over`). It is
/// Orochi's own check, not a piece of the work, so it is no ticket.
pub const LOOKING: &str = "Look over the work while it goes on";
/// The lead's last turns looked in for a checklist of its own.
const TURNS: usize = 3;
/// How many of the pieces members did before the one they are on are tickets.
const EARLIER: usize = 80;

/// How many of the tickets Orochi cut itself a board shows, the newest.
const CUT: usize = 30;

/// A task the person put on the board.
#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub n: i64,
    pub title: String,
    pub status: String,
    /// Handed to the team: sent as a message, so it is part of what was asked.
    pub asked: bool,
    pub created_at: i64,
    pub updated_at: i64,
    /// An agent has been told of it.
    #[serde(skip)]
    pub told: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Ticket {
    /// Cross-conversation boards have no roster on the client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<Assignee>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<crate::github::IssueLink>,
    /// Waiting for capacity, without an active owner.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    /// The same for the same ticket at every reading, so a client moves a card it has.
    pub id: String,
    pub title: String,
    /// `todo`, `doing`, `done` or `blocked`.
    pub status: String,
    /// Whose it is: `lead` (a plan step), `you` (the person's task), `member` (an assignment),
    /// `agent` (the lead's own checklist), or `part`.
    pub by: String,
    /// The member doing it, by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The person's task number, where it is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// When it came to its status, in milliseconds; 0 where nobody said.
    pub at: i64,
    /// Somebody is working on it now.
    pub live: bool,
    pub asked: bool,
    /// The owner's own checklist: entries done, and entries in all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<(usize, usize)>,
    /// The same checklist as progress, in the owner’s order (status, title).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checklist: Vec<(&'static str, String)>,
    /// What the owner is on, in its own words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// What waits on the person in the owner's thread (`Member::needs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wave: Option<i64>,
    /// What Orochi knows that the ticket does not say: `ended` (its owner is no longer
    /// working and the step was not moved) or `idle` (under way, and nobody is at work).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<String>,
    /// A step of the lead's plan.
    #[serde(skip)]
    pub step: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Assignee {
    pub role: String,
    pub display_name: Option<String>,
    pub agent: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Board {
    pub tickets: Vec<Ticket>,
    pub next_step: String,
    pub decisions: Vec<String>,
    pub open_questions: Vec<String>,
}

/// How far back a conversation at rest is still on the board of all of them.
pub const BOARDS_DAYS: i64 = 14;
/// How many conversations that board reads, the ones touched last first.
pub const BOARDS_MAX: usize = 40;

/// One conversation on the board of every conversation of this computer: what is still open in
/// it, and how much of it is done.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ThreadBoard {
    pub thread: String,
    pub title: String,
    pub project: String,
    pub status: String,
    pub updated_at: i64,
    pub done: usize,
    pub total: usize,
    /// The tickets not done, in the board's own order.
    pub tickets: Vec<Ticket>,
}

/// A title as it is compared: case, spacing and closing punctuation aside.
fn key(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '。', '!', '！'])
        .to_lowercase()
}

/// An agent's own checklist, as ACP's `plan` update gave it last.
struct Checklist(Vec<(String, String)>);

impl Checklist {
    fn status(word: &str) -> &'static str {
        match word {
            "completed" => "done",
            "in_progress" => "doing",
            other => step_status(other).unwrap_or("todo"),
        }
    }
    fn entries(self) -> Vec<(&'static str, String)> {
        self.0
            .into_iter()
            .map(|(status, title)| (Self::status(&status), title))
            .collect()
    }
    fn progress(&self) -> Option<(usize, usize)> {
        let done = self
            .0
            .iter()
            .filter(|(status, _)| Self::status(status) == "done")
            .count();
        (!self.0.is_empty()).then_some((done, self.0.len()))
    }
    fn doing(&self) -> Option<String> {
        self.0
            .iter()
            .find(|(status, _)| Self::status(status) == "doing")
            .map(|(_, content)| content.clone())
    }
}

impl Plan {
    /// The plan with the person's tasks that were asked for and that no step is, each as a
    /// step of its own: what the persistent level and a look over the work count as open.
    pub fn with_tasks(mut self, tasks: &[Task]) -> Self {
        for task in tasks.iter().filter(|t| t.asked) {
            let taken = self.plan.iter().enumerate().any(|(index, step)| {
                self.task_of(index) == Some(task.n) || key(step) == key(&task.title)
            });
            if !taken {
                self.status.resize(self.plan.len(), "todo".into());
                self.plan.push(format!(
                    "{} (the person's task #{} on the board)",
                    task.title, task.n
                ));
                self.status.push(task.status.clone());
            }
        }
        self
    }
}

impl Activity {
    /// The person's tasks, in the order they were added.
    pub fn tasks(&self, thread: &str) -> Result<Vec<Task>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT n, title, status, asked_at IS NOT NULL, created_at, updated_at,
                    told_at IS NOT NULL
             FROM tasks WHERE thread_id=?1 ORDER BY n",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok(Task {
                n: r.get(0)?,
                title: r.get(1)?,
                status: r.get(2)?,
                asked: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
                told: r.get(6)?,
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// A piece of work the lead gave out waits for a member to be free.
    pub fn wait_for_member(&self, thread: &str, id: &str, host: &str, title: &str) -> Result<()> {
        self.connection.run(
            "INSERT OR IGNORE INTO waiting (id, thread_id, host, title, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, thread, host, title, millis()],
        )?;
        Ok(())
    }

    /// It was given to someone, or will not be.
    pub fn waited(&self, id: &str) -> Result<()> {
        self.connection
            .run("DELETE FROM waiting WHERE id=?1", params![id])?;
        Ok(())
    }

    /// What was still waiting when another console held this conversation: that console is
    /// gone and its requests with it, so they are taken off the board and said to the lead.
    pub fn left_waiting(&self, thread: &str, host: &str) -> Result<Vec<String>> {
        let titles: Vec<String> = self
            .connection
            .prepare_cached(
                "SELECT title FROM waiting WHERE thread_id=?1 AND host<>?2 ORDER BY created_at",
            )?
            .query_map(params![thread, host], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if !titles.is_empty() {
            self.connection.run(
                "DELETE FROM waiting WHERE thread_id=?1 AND host<>?2",
                params![thread, host],
            )?;
        }
        Ok(titles)
    }

    /// Puts a task on the board and says its number: the next in this conversation, so the
    /// person and the lead can both say `#3`.
    pub fn add_task(&self, thread: &str, title: &str) -> Result<i64> {
        let title = title.trim();
        ensure!(!title.is_empty(), "a task needs a few words");
        ensure!(
            title.chars().count() <= TASK_CHARS,
            "a task is a line or two; put the rest in a message"
        );
        let at = millis();
        let added = self.connection.run(
            "INSERT INTO tasks (thread_id, n, title, created_at, updated_at)
             SELECT ?1, COALESCE(max(n), 0) + 1, ?2, ?3, ?3 FROM tasks WHERE thread_id=?1
             HAVING count(*) < ?4",
            params![thread, title, at, TASKS as i64],
        )?;
        ensure!(added > 0, "this board is full; clear what is done first");
        Ok(self.connection.one(
            "SELECT max(n) FROM tasks WHERE thread_id=?1",
            [thread],
            |r| r.get(0),
        )?)
    }

    /// Rewords a task, moves it to another column, or both.
    pub fn set_task(
        &self,
        thread: &str,
        n: i64,
        title: Option<&str>,
        status: Option<&str>,
    ) -> Result<()> {
        let title = title.map(str::trim);
        ensure!(
            title.is_none_or(|t| !t.is_empty() && t.chars().count() <= TASK_CHARS),
            "a task needs a few words, and no more than a line or two"
        );
        ensure!(
            status.is_none_or(|s| matches!(s, "todo" | "doing" | "done" | "blocked")),
            "a task is todo, doing, done or blocked"
        );
        let changed = self.connection.run(
            "UPDATE tasks SET title=COALESCE(?3, title), status=COALESCE(?4, status), updated_at=?5
             WHERE thread_id=?1 AND n=?2",
            params![thread, n, title, status, millis()],
        )?;
        ensure!(changed > 0, "that task is no longer on the board");
        Ok(())
    }

    pub fn delete_task(&self, thread: &str, n: i64) -> Result<()> {
        self.connection.run(
            "DELETE FROM tasks WHERE thread_id=?1 AND n=?2",
            params![thread, n],
        )?;
        Ok(())
    }

    /// Marks a task handed to the team, and returns it. One still to do is under way from now.
    pub fn ask_task(&self, thread: &str, n: i64) -> Result<Task> {
        let at = millis();
        self.connection.run(
            "UPDATE tasks SET asked_at=?3, told_at=NULL, updated_at=?3,
                    status=CASE status WHEN 'todo' THEN 'doing' ELSE status END
             WHERE thread_id=?1 AND n=?2",
            params![thread, n, at],
        )?;
        self.tasks(thread)?
            .into_iter()
            .find(|task| task.n == n)
            .ok_or_else(|| anyhow::anyhow!("that task is no longer on the board"))
    }

    /// What the agent taking the next turn is told, once, of the tasks the person asked for
    /// since it was last told: their numbers are how its plan names them.
    pub fn tell_tasks(&self, thread: &str) -> Result<Option<String>> {
        let lines: Vec<String> = self
            .connection
            .prepare_cached(
                "SELECT n, title FROM tasks WHERE thread_id=?1 AND asked_at IS NOT NULL
                   AND told_at IS NULL AND status NOT IN ('done','blocked') ORDER BY n",
            )?
            .query_map([thread], |r| {
                Ok(format!(
                    "  #{} {}",
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if lines.is_empty() {
            return Ok(None);
        }
        self.connection.run(
            "UPDATE tasks SET told_at=?2 WHERE thread_id=?1 AND asked_at IS NOT NULL AND told_at IS NULL",
            params![thread, millis()],
        )?;
        Ok(Some(format!(
            "Tasks the person put on this conversation's board and asked for (they see each as a ticket that moves):\n{}\nWhere you keep a plan with set_plan, each is a step carrying its number as `task`, with its status as it moves; mark it done only when it is.",
            lines.join("\n")
        )))
    }

    /// The ticket of a turn whose lead worked and cut none, named for the work by Orochi.
    pub fn cut_ticket(&self, thread: &str, turn: &str, title: &str) -> Result<()> {
        self.connection.run(
            "INSERT OR IGNORE INTO cut_tickets (turn_id, thread_id, title, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![turn, thread, title, millis()],
        )?;
        Ok(())
    }

    /// The tickets Orochi cut that the lead has not been told of, each told once.
    fn untold_cuts(&self, thread: &str, telling: bool) -> Result<Vec<String>> {
        let titles: Vec<String> = self
            .connection
            .prepare_cached(
                "SELECT title FROM cut_tickets WHERE thread_id=?1 AND told_at IS NULL
                 ORDER BY created_at",
            )?
            .query_map([thread], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if telling && !titles.is_empty() {
            self.connection.run(
                "UPDATE cut_tickets SET told_at=?2 WHERE thread_id=?1 AND told_at IS NULL",
                params![thread, millis()],
            )?;
        }
        Ok(titles)
    }

    /// What the board says that Orochi itself knows to be behind, in words for the lead: said
    /// in the answer to a saved plan and, with what was left under way, at the start of its
    /// next turn. Keeping the board true is not left to the lead's memory.
    pub fn behind(&self, thread: &str, starting: bool) -> Result<Option<String>> {
        let plan: Option<Plan> = self
            .management(thread)?
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok());
        let members = self.members(thread)?;
        let board = self.board(thread, plan.as_ref(), &members)?;
        let told: Vec<i64> = self
            .tasks(thread)?
            .iter()
            .filter(|task| task.told)
            .map(|task| task.n)
            .collect();
        let planned = board.tickets.iter().any(|t| t.step && t.by == "lead");
        let open = |t: &Ticket| matches!(t.status.as_str(), "todo" | "doing");
        let mut lines = vec![];
        for ticket in &board.tickets {
            let owner = ticket.owner.as_deref().unwrap_or("");
            let title: String = ticket.title.chars().take(120).collect();
            match (ticket.by.as_str(), ticket.behind.as_deref()) {
                (_, Some("ended")) => lines.push(format!(
                    "`{owner}` is no longer working and its step \"{title}\" still says {}",
                    ticket.status
                )),
                ("member", _) if planned && ticket.live => lines.push(format!(
                    "`{owner}` is working on \"{title}\" and no step names it as owner"
                )),
                ("you", _) if !ticket.step && ticket.asked && open(ticket) => {
                    let n = ticket.task.unwrap_or_default();
                    if planned {
                        lines.push(format!(
                            "the person's task #{n} \"{title}\" is no step of your plan"
                        ));
                    } else if starting && told.contains(&n) {
                        lines.push(format!(
                            "the person's task #{n} \"{title}\" still shows as {}",
                            ticket.status
                        ));
                    }
                }
                ("lead" | "you", Some("idle")) if starting => lines.push(format!(
                    "\"{title}\" was left as doing when the work last stopped"
                )),
                _ => {}
            }
        }
        for title in self
            .untold_cuts(thread, starting)?
            .into_iter()
            .filter(|_| starting)
        {
            let title: String = title.chars().take(120).collect();
            lines.push(format!(
                "you did \"{title}\" with no ticket, so Orochi cut that one itself: cut the ticket of what you start now before you change anything"
            ));
        }
        if lines.is_empty() {
            return Ok(None);
        }
        lines.truncate(12);
        Ok(Some(format!(
            "The board the person watches is behind what happened:\n  {}\nBring it up to date with set_plan before anything else: a helper's piece is a step with its owner, a task of the person's a step with its number as task, and a step is done only where it is.",
            lines.join("\n  ")
        )))
    }

    fn checklist(&self, seat: &str) -> Result<Option<Checklist>> {
        let data: Option<String> = self
            .connection
            .one(
                "SELECT data FROM items WHERE id=(SELECT max(i.id) FROM items i
                   JOIN attempts a ON a.id=i.attempt_id WHERE a.seat_id=?1 AND i.kind='plan')",
                [seat],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(data
            .and_then(|data| serde_json::from_str::<Vec<serde_json::Value>>(&data).ok())
            .map(|entries| {
                Checklist(
                    entries
                        .iter()
                        .filter_map(|e| {
                            Some((e["status"].as_str()?.into(), e["content"].as_str()?.into()))
                        })
                        .collect(),
                )
            })
            .filter(|list| !list.0.is_empty()))
    }

    /// What is open in every conversation here: the board a phone shows for a computer, and
    /// for all of them. Only conversations under way or touched within `BOARDS_DAYS`, at most
    /// `BOARDS_MAX`, and only those with something open or at work, so a client that asks at
    /// rest reads a handful of boards and not every conversation ever held.
    pub fn boards(&self) -> Result<Vec<ThreadBoard>> {
        let since = super::millis() - BOARDS_DAYS * 24 * 60 * 60 * 1000;
        let mut threads: Vec<(String, super::ThreadRow)> = self
            .sidebar(usize::MAX, false)?
            .into_iter()
            .flat_map(|project| {
                let name = project.name;
                project
                    .threads
                    .into_iter()
                    .map(move |thread| (name.clone(), thread))
            })
            .filter(|(_, thread)| {
                !thread.archived
                    && (thread.updated_at >= since
                        || matches!(
                            thread.status,
                            "working" | "needs_you" | "queued" | "background" | "held"
                        ))
            })
            .collect();
        threads.sort_by_key(|b| std::cmp::Reverse(b.1.updated_at));
        threads.truncate(BOARDS_MAX);
        let mut boards = vec![];
        for (project, thread) in threads {
            let plan: Option<Plan> = self
                .management(&thread.id)?
                .as_deref()
                .and_then(|m| serde_json::from_str(m).ok());
            let members = self.members(&thread.id)?;
            let board = self.board(&thread.id, plan.as_ref(), &members)?;
            let total = board.tickets.len();
            let mut tickets: Vec<Ticket> = board
                .tickets
                .into_iter()
                .filter(|ticket| ticket.status != "done")
                .collect();
            if tickets.is_empty() {
                continue;
            }
            // Reuse the sidebar and roster already loaded for this conversation.
            // The same role on another computer can be a different person.
            let lead = thread
                .agents
                .iter()
                .filter(|a| a.lead)
                .max_by_key(|a| (a.led_live > 0, a.led_at.unwrap_or(a.last_at)));
            for ticket in &mut tickets {
                let owner = ticket.owner.as_deref();
                if let Some(member) = owner
                    .and_then(|name| members.iter().find(|m| m.name.eq_ignore_ascii_case(name)))
                {
                    ticket.assignee = Some(Assignee {
                        role: member.role.clone(),
                        display_name: member.display_name.clone(),
                        agent: member.agent.clone(),
                        provider: member.provider.clone(),
                        model: member.model.clone(),
                    });
                } else if owner.is_some_and(|name| name.eq_ignore_ascii_case("lead"))
                    || (owner.is_none()
                        && !ticket.queued
                        && !ticket.id.starts_with("w:")
                        && !matches!(ticket.by.as_str(), "you" | "part"))
                {
                    ticket.assignee = Some(Assignee {
                        role: "lead".into(),
                        display_name: thread.names.get("lead").cloned(),
                        agent: lead
                            .map(|a| a.agent.clone())
                            .or_else(|| thread.agent.clone()),
                        provider: lead
                            .map(|a| a.provider.clone())
                            .or_else(|| thread.provider.clone()),
                        model: lead.map(|a| a.model.clone()),
                    });
                }
            }
            boards.push(ThreadBoard {
                thread: thread.id,
                title: thread.title,
                project,
                status: thread.status.to_owned(),
                updated_at: thread.updated_at,
                done: total - tickets.len(),
                total,
                tickets,
            });
        }
        Ok(boards)
    }

    /// The board of a thread, from the lead's plan as it saved it and the members as the
    /// channel has them.
    pub fn board(&self, thread: &str, plan: Option<&Plan>, members: &[Member]) -> Result<Board> {
        let tasks = self.tasks(thread)?;
        let mut tickets: Vec<Ticket> = vec![];
        let mut taken = vec![false; tasks.len()];
        let mut seated = vec![false; members.len()];
        // Two steps in the same words are two tickets.
        let unique = |tickets: &[Ticket], id: String| {
            let mut made = id.clone();
            let mut n = 1;
            while tickets.iter().any(|t| t.id == made) {
                n += 1;
                made = format!("{id}#{n}");
            }
            made
        };
        let member_of = |name: &str| {
            members.iter().position(|m| {
                m.name.eq_ignore_ascii_case(name)
                    || m.display_name
                        .as_deref()
                        .is_some_and(|shown| shown.eq_ignore_ascii_case(name))
            })
        };
        let steps = plan.map_or(&[][..], |p| p.plan.as_slice());
        let running: bool = self.connection.one(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='running')",
            [thread],
            |r| r.get(0),
        )?;
        let at_work = running || members.iter().any(|m| m.live);
        for (index, step) in steps.iter().enumerate() {
            let plan = plan.expect("a step has a plan");
            let mut ticket = Ticket {
                title: step.clone(),
                status: plan.status_of(index).to_owned(),
                by: "lead".into(),
                note: plan.note_of(index).map(str::to_owned),
                at: plan.at_of(index),
                step: true,
                ..Ticket::default()
            };
            let mine = tasks.iter().position(|task| {
                plan.task_of(index) == Some(task.n) || key(&task.title) == key(step)
            });
            match mine.filter(|at| !taken[*at]) {
                Some(at) => {
                    let task = &tasks[at];
                    taken[at] = true;
                    ticket.id = format!("t{}", task.n);
                    ticket.title = task.title.clone();
                    ticket.by = "you".into();
                    ticket.task = Some(task.n);
                    ticket.asked = true;
                    // Whoever moved it last is where it stands.
                    if task.updated_at > ticket.at {
                        ticket.status = task.status.clone();
                        ticket.at = task.updated_at;
                    }
                }
                None => {
                    let id: String = key(step).chars().take(80).collect();
                    ticket.id = unique(&tickets, format!("s:{id}"));
                }
            }
            // A step that names no owner and is an assignment word for word is that member's.
            let assigned = || {
                members.iter().position(|m| {
                    m.title
                        .as_deref()
                        .is_some_and(|t| t != LOOKING && key(t) == key(step))
                })
            };
            let holder = match plan.owner_of(index) {
                Some(name) => member_of(name),
                None => assigned(),
            };
            if let Some(at) = holder.filter(|at| !seated[*at]) {
                let member = &members[at];
                seated[at] = true;
                if !member.live && matches!(ticket.status.as_str(), "todo" | "doing") {
                    ticket.behind = Some("ended".into());
                }
                let list = self.checklist(&member.seat_id)?;
                ticket.owner = Some(member.name.clone());
                ticket.live = member.live && ticket.status == "doing";
                ticket.needs = member.needs.clone().filter(|_| member.live);
                ticket.progress = list.as_ref().and_then(Checklist::progress);
                ticket.doing = list
                    .as_ref()
                    .and_then(Checklist::doing)
                    .or_else(|| member.doing.clone())
                    .filter(|_| member.live);
                ticket.checklist = list.map(Checklist::entries).unwrap_or_default();
            } else {
                ticket.owner = plan.owner_of(index).map(str::to_owned);
                ticket.live = running && ticket.status == "doing";
                if ticket.status == "doing" && !at_work {
                    ticket.behind = Some("idle".into());
                }
            }
            tickets.push(ticket);
        }
        for (task, _) in tasks.iter().zip(&taken).filter(|(_, taken)| !**taken) {
            tickets.push(Ticket {
                id: format!("t{}", task.n),
                title: task.title.clone(),
                status: task.status.clone(),
                by: "you".into(),
                task: Some(task.n),
                at: task.updated_at,
                asked: task.asked,
                behind: (task.asked && task.status == "doing" && !at_work).then(|| "idle".into()),
                ..Ticket::default()
            });
        }
        // A member with an assignment is a ticket of its own unless a step named it.
        for (member, _) in members.iter().zip(&seated).filter(|(_, seated)| !**seated) {
            let Some(title) = member
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty() && *t != LOOKING)
            else {
                continue;
            };
            let (status, note) = match (member.live, member.state.as_str()) {
                (true, _) => ("doing", None),
                (_, "failed") => ("blocked", Some("failed")),
                (_, "cancelled") => ("blocked", Some("stopped")),
                _ => ("done", None),
            };
            let list = self.checklist(&member.seat_id)?;
            tickets.push(Ticket {
                id: format!("m:{}", member.name.to_lowercase()),
                title: title.to_owned(),
                status: status.into(),
                by: "member".into(),
                owner: Some(member.name.clone()),
                note: note.map(str::to_owned),
                at: member.ended_at.unwrap_or(member.started_at),
                live: member.live,
                progress: list.as_ref().and_then(Checklist::progress),
                doing: list
                    .as_ref()
                    .and_then(Checklist::doing)
                    .or_else(|| member.doing.clone())
                    .filter(|_| member.live),
                checklist: list.map(Checklist::entries).unwrap_or_default(),
                needs: member.needs.clone(),
                ..Ticket::default()
            });
        }
        // A member takes one piece after another, and each is a ticket: what it did before
        // the piece it is on stays where it ended.
        let earlier: Vec<(String, String, String, String, i64)> = self
            .connection
            .prepare_cached(
                "SELECT s.id, s.member, s.title, s.state, COALESCE(s.ended_at, s.started_at)
                 FROM seats s JOIN turns t ON t.id=s.turn_id
                 WHERE t.thread_id=?1 AND s.member IS NOT NULL AND s.background=1
                   AND s.origin='lead' AND s.title IS NOT NULL AND s.ended_at IS NOT NULL
                 ORDER BY s.started_at DESC LIMIT ?2",
            )?
            .query_map(params![thread, EARLIER as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut shown: Vec<(String, String)> = members
            .iter()
            .filter_map(|m| Some((m.name.to_lowercase(), key(m.title.as_deref()?))))
            .collect();
        for (seat, member, title, state, at) in earlier {
            let mark = (member.to_lowercase(), key(&title));
            let latest = members
                .iter()
                .any(|m| m.name.eq_ignore_ascii_case(&member) && m.seat_id == seat);
            if latest || title == LOOKING || title.trim().is_empty() || shown.contains(&mark) {
                continue;
            }
            shown.push(mark);
            let (status, note) = match state.as_str() {
                "failed" => ("blocked", Some("failed")),
                "cancelled" => ("blocked", Some("stopped")),
                _ => ("done", None),
            };
            tickets.push(Ticket {
                id: format!("m:{}:{seat}", member.to_lowercase()),
                title,
                status: status.into(),
                by: "member".into(),
                owner: Some(member),
                note: note.map(str::to_owned),
                at,
                ..Ticket::default()
            });
        }
        // What the lead gave out while every member was busy waits for one of them.
        let waiting: Vec<(String, String, i64)> = self
            .connection
            .prepare_cached(
                "SELECT id, title, created_at FROM waiting WHERE thread_id=?1 ORDER BY created_at",
            )?
            .query_map(params![thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, title, at) in waiting {
            // The first tickets correspond to the plan in order. A linked
            // local task can show a different title than its assignment.
            let mut open = steps
                .iter()
                .zip(tickets.iter_mut())
                .filter_map(|(name, t)| {
                    (name == &title && !t.queued && matches!(t.status.as_str(), "todo" | "doing"))
                        .then_some(t)
                });
            if let Some(step) = open.next()
                && open.next().is_none()
            {
                step.status = "todo".into();
                step.at = at;
                step.owner = None;
                step.behind = None;
                step.progress = None;
                step.checklist.clear();
                step.live = false;
                step.doing = None;
                step.needs = None;
                step.queued = true;
                step.note
                    .get_or_insert_with(|| "waiting for a free member".into());
                continue;
            }
            tickets.push(Ticket {
                id: format!("w:{id}"),
                queued: true,
                title,
                status: "todo".into(),
                by: "lead".into(),
                note: Some("waiting for a free member".into()),
                at,
                ..Ticket::default()
            });
        }
        // A lead that kept no plan still keeps a checklist, as most agents do unasked.
        // A plan that holds only the person's tasks is not the lead's account of its work.
        if !tickets.iter().any(|t| t.step && t.by == "lead") {
            let seats: Vec<(String, bool, i64)> = self
                .connection
                .prepare_cached(
                    "SELECT s.id, s.ended_at IS NULL, COALESCE(s.ended_at, s.started_at)
                     FROM turns t JOIN seats s ON s.turn_id=t.id
                     WHERE t.thread_id=?1 AND s.lead=1 ORDER BY t.ordinal DESC LIMIT ?2",
                )?
                .query_map(params![thread, TURNS as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (seat, live, at) in seats {
                let Some(list) = self.checklist(&seat)? else {
                    continue;
                };
                for (status, content) in &list.0 {
                    let status = Checklist::status(status);
                    let id: String = key(content).chars().take(80).collect();
                    tickets.push(Ticket {
                        id: unique(&tickets, format!("a:{id}")),
                        title: content.clone(),
                        status: status.into(),
                        by: "agent".into(),
                        at: if status == "todo" { 0 } else { at },
                        live: live && status == "doing",
                        behind: (status == "doing" && !live && !at_work).then(|| "idle".into()),
                        ..Ticket::default()
                    });
                }
                break;
            }
        }
        // Work a lead did with no ticket of its own: the one Orochi cut for that turn.
        let cut: Vec<(String, String, String, i64, Option<i64>)> = self
            .connection
            .prepare_cached(
                "SELECT c.turn_id, c.title, t.state, c.created_at, t.ended_at FROM cut_tickets c
                 JOIN turns t ON t.id=c.turn_id WHERE c.thread_id=?1
                 ORDER BY c.created_at DESC LIMIT ?2",
            )?
            .query_map(params![thread, CUT as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (turn, title, state, at, ended) in cut.into_iter().rev() {
            if tickets.iter().any(|t| key(&t.title) == key(&title)) {
                continue;
            }
            let (status, note) = match state.as_str() {
                "running" | "queued" => ("doing", None),
                "completed" => ("done", None),
                "failed" => ("blocked", Some("failed")),
                _ => ("blocked", Some("stopped")),
            };
            tickets.push(Ticket {
                id: format!("w:{turn}"),
                title,
                status: status.into(),
                by: "lead".into(),
                note: note.map(str::to_owned),
                at: ended.unwrap_or(at),
                live: status == "doing",
                ..Ticket::default()
            });
        }
        // The parts the newest divided turn was cut into.
        let parts: Vec<(String, String, String, Option<i64>)> = self
            .connection
            .prepare_cached(
                "SELECT pt.id, pt.brief, pt.state, pt.wave FROM parts pt
                 WHERE pt.turn_id=(SELECT p.turn_id FROM parts p JOIN turns t ON t.id=p.turn_id
                     WHERE t.thread_id=?1 ORDER BY t.ordinal DESC LIMIT 1)
                 ORDER BY COALESCE(pt.wave, 0), pt.id",
            )?
            .query_map([thread], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (id, brief, state, wave) in parts {
            let status = match state.as_str() {
                "waiting" | "ready" | "pending" => "todo",
                "merged" | "done" | "applied" | "completed" => "done",
                "failed" | "conflict" | "conflicts" | "blocked" | "cancelled" => "blocked",
                _ => "doing",
            };
            tickets.push(Ticket {
                id: format!("p:{id}"),
                title: brief,
                status: status.into(),
                by: "part".into(),
                note: Some(id),
                live: status == "doing",
                wave,
                ..Ticket::default()
            });
        }
        for ticket in &mut tickets {
            ticket.issue = crate::github::issue_link(&ticket.title);
        }
        Ok(Board {
            tickets,
            next_step: plan.map(|p| p.next_step.clone()).unwrap_or_default(),
            decisions: plan.map(|p| p.decisions.clone()).unwrap_or_default(),
            open_questions: plan.map(|p| p.open_questions.clone()).unwrap_or_default(),
        })
    }
}
