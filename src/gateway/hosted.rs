//! A gateway prompt taken as far as a console takes one.
//!
//! A prompt at the `light` level is one scheduler turn, run in this process. Anything further —
//! phases, a second seat, helpers, the persistent level's wake loop — is the console's, and
//! there is one console: `orochi host`. So this is a client of the conversation store exactly
//! as the desktop window is. It queues the prompt as a turn, makes sure a host runs the
//! thread, and reads back what the store records, as the session updates ACP has for them.
//! Nothing here decides how the work is done.
use crate::{
    activity::{Activity, Origin, Shared, share},
    config::Config,
    storage::Store,
    types::{Attachment, Level, Overrides},
};
use agent_client_protocol::{
    Client, ConnectionTo,
    schema::v1::{
        ContentBlock, ContentChunk, PermissionOptionKind, RequestPermissionOutcome,
        RequestPermissionRequest, SessionNotification, SessionUpdate, TextContent,
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

/// How often the store is read. A reply should reach the editor as it is written.
const POLL: Duration = Duration::from_millis(100);
/// How long a thread must stay quiet before its prompt is answered: the console opens the
/// turn that carries work on (a helper's report, a persistent round) a moment after the last
/// one ends, and a prompt answered in between would leave that turn with nobody listening.
const SETTLE: Duration = Duration::from_millis(1500);
/// A host that has not claimed the turn it was started for by now is not going to.
const CLAIM: Duration = Duration::from_secs(30);

pub(super) struct Hosted {
    pub config: Config,
    pub config_path: PathBuf,
    pub data: PathBuf,
    pub session: String,
    pub root: PathBuf,
    pub thread: Option<String>,
    pub level: Level,
    pub agent: Option<String>,
    pub text: String,
    pub attachments: Vec<Attachment>,
    /// The MCP servers the client asked for in this session.
    pub mcp: Vec<crate::config::McpServerConfig>,
}

pub(super) enum End {
    Done,
    Cancelled,
    Refusal,
    TurnLimit,
    RateLimit(Option<i64>),
    Authentication,
    Failed(String),
}

/// Only this turn's typed terminal note is authoritative. An unrelated
/// account can be asking for sign-in in another seat at the same time.
fn termination(store: &Shared, thread: &str, turn: &str, state: &str) -> End {
    let note = store
        .lock()
        .expect("activity store")
        .connection()
        .query_row(
            "SELECT key, data FROM items WHERE thread_id=?1 AND turn_id=?2
         AND attempt_id IS NULL AND status='failed'
         AND key IN ('login_required','refusal','turn_limit','rate_limit')
         ORDER BY id DESC LIMIT 1",
            [thread, turn],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .ok();
    match note.as_ref().map(|(key, _)| key.as_str()) {
        Some("login_required") => End::Authentication,
        Some("refusal") => End::Refusal,
        Some("turn_limit") => End::TurnLimit,
        Some("rate_limit") => {
            End::RateLimit(note.and_then(|(_, data)| {
                serde_json::from_str::<Value>(&data?).ok()?["resetAt"].as_i64()
            }))
        }
        _ if state == "interrupted" => End::Cancelled,
        _ => End::Failed("task incomplete; evaluator failed or eligible agents exhausted".into()),
    }
}

/// Where a session's own MCP servers wait for the thread's host, which is another process and
/// reads the same configuration file as everyone: `<data>/gateway/mcp/<thread>.json`. It can
/// hold what a server is started with, so it is the user's alone and goes when the gateway does.
pub fn servers_path(data: &Path, thread: &str) -> PathBuf {
    data.join("gateway")
        .join("mcp")
        .join(format!("{thread}.json"))
}
/// The servers a gateway session passed for a thread, for the host that runs it.
pub fn servers(data: &Path, thread: &str) -> Vec<crate::config::McpServerConfig> {
    std::fs::read(servers_path(data, thread))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
/// Adds them to a configuration. A name this machine configured keeps its own definition.
pub fn with_servers(config: &mut Config, data: &Path, thread: &str) {
    for server in servers(data, thread) {
        if !config.mcp.servers.iter().any(|s| s.name == server.name) {
            config.mcp.servers.push(server);
        }
    }
}
/// Writes them, and says whether a host already running was started with others.
fn pass_servers(hosted: &Hosted, thread: &str) -> anyhow::Result<bool> {
    let path = servers_path(&hosted.data, thread);
    if servers(&hosted.data, thread) == hosted.mcp {
        return Ok(false);
    }
    if hosted.mcp.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(true);
    }
    let directory = path.parent().expect("a file in a directory");
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    std::io::Write::write_all(&mut file, &serde_json::to_vec(&hosted.mcp)?)?;
    file.persist(path)?;
    Ok(true)
}

pub(super) fn store(config: &Config, data: &Path) -> anyhow::Result<Shared> {
    let retention = config.activity.retention_days;
    Ok(share(
        Activity::attach(data, retention).or_else(|_| Activity::open(data, retention))?,
    ))
}

/// Ends the hosts this gateway's sessions started: an editor that has gone is not coming
/// back for the answer, as a closed window might.
pub(super) fn stop(config: &Config, data: &Path, threads: &[String]) {
    if threads.is_empty() {
        return;
    }
    for thread in threads {
        let _ = std::fs::remove_file(servers_path(data, thread));
    }
    if let Ok(store) = store(config, data) {
        let db = store.lock().expect("activity store");
        for thread in threads {
            if crate::chat::host::running(&db, thread).unwrap_or(false) {
                let _ = db.control(thread, "stop", None);
            }
        }
    }
}

/// The thread this prompt is a turn of, opened if the session has none, with the session's
/// level and agent written where the host reads them.
fn place(hosted: &Hosted, store: &Shared) -> anyhow::Result<(String, bool)> {
    let overrides = Overrides {
        agent: hosted.agent.clone(),
        ..Overrides::default()
    };
    let db = store.lock().expect("activity store");
    let (thread, repinned) = match &hosted.thread {
        Some(thread) => {
            let before = db
                .thread_settings(thread)?
                .map(|(_, overrides, _)| overrides)
                .and_then(|text| serde_json::from_str::<Overrides>(&text).ok())
                .unwrap_or_default();
            let repinned = before.agent != overrides.agent;
            if repinned {
                db.set_overrides(thread, &overrides)?;
            }
            (thread.clone(), repinned)
        }
        None => {
            let telemetry = Store::open(&hosted.data)?;
            let project = db.project_for(&hosted.root, &telemetry.salt()?)?;
            let branch = crate::context::git(&hosted.root, &["rev-parse", "--abbrev-ref", "HEAD"])
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty() && b != "HEAD");
            let thread = db.create_thread(
                &project,
                &hosted.root,
                branch.as_deref(),
                &telemetry.repository_id(&hosted.root)?,
                Origin::Serve,
                &overrides,
                hosted.config.scheduler.permission.key(),
            )?;
            (thread, false)
        }
    };
    db.set_level(&thread, hosted.level)?;
    let passed = pass_servers(hosted, &thread)?;
    Ok((thread, repinned || passed))
}

/// Starts the thread's host. `host::spawn` waits a moment to see that it took, so this runs
/// off the task that is reading the store.
async fn host(config: PathBuf, data: PathBuf, thread: String) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || {
        let global = [
            "--config".into(),
            config.into_os_string(),
            "--data-dir".into(),
            data.as_os_str().to_owned(),
        ];
        crate::chat::host::spawn(&std::env::current_exe()?, &global, &data, &thread)
    })
    .await?
}

/// What of one item has already been sent.
#[derive(Default)]
struct Sent {
    text: usize,
    status: String,
    data: String,
    opened: bool,
}

struct Row {
    id: i64,
    kind: String,
    status: String,
    text: String,
    data: String,
    lead: bool,
    role: String,
    updated: i64,
}

/// Reads what the thread recorded since this prompt began and says it to the client.
struct Reader {
    session: String,
    thread: String,
    after: i64,
    watermark: i64,
    sent: BTreeMap<i64, Sent>,
    plan: String,
}

impl Reader {
    fn rows(&self, db: &Activity) -> rusqlite::Result<Vec<Row>> {
        let mut statement = db.connection().prepare_cached(
            "SELECT i.id, i.kind, COALESCE(i.status,''), i.text, COALESCE(i.data,''),
                    COALESCE(s.lead,1), COALESCE(s.role,''), i.updated_at
             FROM items i LEFT JOIN attempts a ON a.id=i.attempt_id
                          LEFT JOIN seats s ON s.id=a.seat_id
             WHERE i.thread_id=?1 AND i.id>?2 AND i.updated_at>=?3 ORDER BY i.id",
        )?;
        statement
            .query_map(
                rusqlite::params![self.thread, self.after, self.watermark],
                |r| {
                    Ok(Row {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        status: r.get(2)?,
                        text: r.get(3)?,
                        data: r.get(4)?,
                        lead: r.get::<_, i64>(5)? != 0,
                        role: r.get(6)?,
                        updated: r.get(7)?,
                    })
                },
            )?
            .collect()
    }

    fn patches(db: &Activity, item: i64) -> Vec<String> {
        db.connection()
            .prepare_cached("SELECT patch FROM patches WHERE item_id=?1 ORDER BY id")
            .and_then(|mut statement| {
                statement
                    .query_map([item], |r| r.get::<_, String>(0))?
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The updates the store's new rows amount to, oldest first.
    fn read(&mut self, store: &Shared) -> Vec<SessionUpdate> {
        let db = store.lock().expect("activity store");
        let mut updates = vec![];
        let thought = |text: String| {
            SessionUpdate::AgentThoughtChunk(ContentChunk::new(ContentBlock::Text(
                TextContent::new(text),
            )))
        };
        for row in self.rows(&db).unwrap_or_default() {
            self.watermark = self.watermark.max(row.updated);
            let sent = self.sent.entry(row.id).or_default();
            let data: Value = serde_json::from_str(&row.data).unwrap_or(Value::Null);
            match row.kind.as_str() {
                "agent_message" | "thought" => {
                    let Some(fresh) = row.text.get(sent.text..).filter(|t| !t.is_empty()) else {
                        continue;
                    };
                    // The lead's reply is the reply. What a seat beside it says is the team
                    // at work: shown, under its role, and never mistaken for the answer.
                    let reply = row.kind == "agent_message" && row.lead;
                    let mut text = fresh.to_owned();
                    if !row.lead && !sent.opened {
                        text = format!("\n[{}] {text}", row.role);
                    }
                    sent.opened = true;
                    sent.text = row.text.len();
                    updates.push(if reply {
                        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                            TextContent::new(text),
                        )))
                    } else {
                        thought(text)
                    });
                }
                "tool_call" => {
                    if sent.opened && sent.status == row.status && sent.data == row.data {
                        continue;
                    }
                    let mut update = json!({
                        "sessionUpdate": if sent.opened { "tool_call_update" } else { "tool_call" },
                        "toolCallId": format!("item-{}", row.id),
                    });
                    let title = data["title"].as_str().or(data["detail"].as_str());
                    let named = if row.lead {
                        title.map(str::to_owned)
                    } else {
                        title.map(|title| format!("[{}] {title}", row.role))
                    };
                    match named {
                        Some(title) => {
                            update["title"] = json!(crate::context::bounded(&title, 400))
                        }
                        None if !sent.opened => update["title"] = json!("tool"),
                        None => {}
                    }
                    if let Some(kind) = data["tool_kind"]
                        .as_str()
                        .filter(|kind| super::TOOL_KINDS.contains(kind))
                    {
                        update["kind"] = json!(kind);
                    }
                    if ["pending", "in_progress", "completed", "failed"]
                        .contains(&row.status.as_str())
                    {
                        update["status"] = json!(row.status);
                    }
                    if data["locations"].is_array() {
                        update["locations"] = data["locations"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|l| l["path"].is_string())
                            .map(|l| match l["line"].as_u64() {
                                Some(line) => json!({"path": l["path"], "line": line}),
                                None => json!({"path": l["path"]}),
                            })
                            .collect();
                    }
                    if matches!(row.status.as_str(), "completed" | "failed") {
                        let mut content: Vec<Value> = Self::patches(&db, row.id)
                            .into_iter()
                            .chain((!row.text.is_empty()).then(|| row.text.clone()))
                            .map(|text| {
                                json!({"type": "content", "content": {"type": "text",
                                    "text": crate::context::bounded(&text, 16_000)}})
                            })
                            .collect();
                        content.truncate(16);
                        if !content.is_empty() {
                            update["content"] = json!(content);
                        }
                    }
                    sent.opened = true;
                    sent.status = row.status.clone();
                    sent.data = row.data.clone();
                    updates.extend(serde_json::from_value::<SessionUpdate>(update).ok());
                }
                // The lead's own todo list; the plan the team is managed by is `plan` below.
                "plan" if row.lead && sent.data != row.data => {
                    sent.data = row.data.clone();
                    updates.extend(plan_update(data.as_array().into_iter().flatten().map(
                        |entry| {
                            (
                                entry["content"].as_str().unwrap_or_default(),
                                entry["status"].as_str().unwrap_or_default(),
                            )
                        },
                    )));
                }
                "route" if !sent.opened => {
                    sent.opened = true;
                    let level = data["reasoning"]
                        .as_str()
                        .map(|level| format!(" · {level}"))
                        .unwrap_or_default();
                    updates.push(thought(format!(
                        "\n[{}] {} · {}{level}\n",
                        if row.role.is_empty() {
                            "lead"
                        } else {
                            &row.role
                        },
                        data["agent"].as_str().unwrap_or("agent"),
                        data["model"].as_str().unwrap_or("default"),
                    )));
                }
                "unavailable" if !sent.opened => {
                    sent.opened = true;
                    updates.push(thought(format!(
                        "\n{} is unavailable: {}\n",
                        data["agent"].as_str().unwrap_or("agent"),
                        row.text
                    )));
                }
                "note" if !sent.opened && !row.text.is_empty() => {
                    sent.opened = true;
                    updates.push(thought(format!("\n{}\n", row.text)));
                }
                _ => {}
            }
        }
        // The plan the lead keeps for the team (`set_plan`), which is what the persistent
        // level works until done: the one view of the team's progress ACP has a shape for.
        let management = db
            .management(&self.thread)
            .ok()
            .flatten()
            .unwrap_or_default();
        if management != self.plan {
            self.plan = management;
            if let Ok(plan) = serde_json::from_str::<crate::chat::manager::Plan>(&self.plan)
                && !plan.plan.is_empty()
            {
                updates.extend(plan_update(
                    plan.plan
                        .iter()
                        .enumerate()
                        .map(|(index, step)| (step.as_str(), plan.status_of(index))),
                ));
            }
        }
        updates
    }

    fn open_prompts(&self, db: &Activity) -> Vec<(String, String, String)> {
        db.connection()
            .prepare_cached(
                "SELECT id, kind, request FROM prompts
                 WHERE thread_id=?1 AND answer IS NULL ORDER BY created_at",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([&self.thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A question the host left open, as the permission request ACP has for one.
    fn question(&self, kind: &str, request: &str) -> Option<RequestPermissionRequest> {
        let mut value: Value = serde_json::from_str(request).ok()?;
        match kind {
            "permission" => crate::acp::question_for_editor(&mut value),
            "apply" => {
                let lines: Vec<&str> = value["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                value = json!({
                    "toolCall": {
                        "toolCallId": format!("apply-{}", value["apply"].as_str().unwrap_or("trial")),
                        "title": format!("Write the merged work of {} into your working tree",
                            value["workspace"].as_str().unwrap_or("a helper")),
                        "kind": "edit",
                        "status": "pending",
                        "content": [{"type": "content", "content": {"type": "text",
                            "text": lines.join("\n")}}],
                    },
                    "options": [
                        {"optionId": "yes", "name": "Apply", "kind": "allow_once"},
                        {"optionId": "no", "name": "Do not apply", "kind": "reject_once"},
                    ],
                });
            }
            _ => return None,
        }
        value["sessionId"] = Value::String(self.session.clone());
        serde_json::from_value(value).ok()
    }

    /// Whether anything of the thread is still under way: a turn, a helper that outlives
    /// its turn, or a question. A seat's own row is not asked — one stopped with its turn is
    /// not always closed — so helpers are read where the host reads them.
    fn busy(&self, db: &Activity) -> bool {
        let pending = db
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1
                               AND state IN ('queued','running'))
                     OR EXISTS(SELECT 1 FROM prompts WHERE thread_id=?1 AND answer IS NULL)",
                [&self.thread],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false);
        pending
            || db.live_seats().is_ok_and(|seats| {
                seats
                    .iter()
                    .any(|seat| seat.thread_id == self.thread && seat.background)
            })
    }
}

fn plan_update<'a>(entries: impl Iterator<Item = (&'a str, &'a str)>) -> Option<SessionUpdate> {
    let entries: Vec<Value> = entries
        .filter(|(content, _)| !content.is_empty())
        .map(|(content, status)| {
            json!({"content": content, "priority": "medium", "status": match status {
                "completed" | "done" => "completed",
                "in_progress" | "doing" => "in_progress",
                // ACP has no word for blocked; it is said in the step, never shown as done.
                _ => "pending",
            }})
        })
        .collect();
    serde_json::from_value(json!({"sessionUpdate": "plan", "entries": entries})).ok()
}

pub(super) async fn run(
    cx: &ConnectionTo<Client>,
    hosted: Hosted,
    mut cancel: watch::Receiver<bool>,
    opened: impl FnOnce(&str),
) -> End {
    let fail = |error: anyhow::Error| End::Failed(format!("{error:#}"));
    let store = match store(&hosted.config, &hosted.data) {
        Ok(store) => store,
        Err(error) => return fail(error),
    };
    let (thread, repinned) = match place(&hosted, &store) {
        Ok(placed) => placed,
        Err(error) => return fail(error),
    };
    opened(&thread);
    let (after, turn) = {
        let db = store.lock().expect("activity store");
        // A host started under another agent, or with other servers, keeps them for its
        // session; the next one reads the thread again.
        if repinned && crate::chat::host::running(&db, &thread).unwrap_or(false) {
            let _ = db.control(&thread, "stop", None);
        }
        let after: i64 = db
            .connection()
            .query_row(
                "SELECT COALESCE(max(id),0) FROM items WHERE thread_id=?1",
                [&thread],
                |r| r.get(0),
            )
            .unwrap_or(0);
        match db.queue_turn(
            &thread,
            hosted.text.trim_end(),
            &hosted.attachments,
            "auto",
            "acp",
        ) {
            // The user's own message is the row after `after`; the client wrote it and is
            // not told it again.
            Ok(turn) => (after + 1, turn),
            Err(error) => return fail(error),
        }
    };
    let mut reader = Reader {
        session: hosted.session.clone(),
        thread: thread.clone(),
        after,
        watermark: 0,
        sent: BTreeMap::new(),
        plan: store
            .lock()
            .expect("activity store")
            .management(&thread)
            .ok()
            .flatten()
            .unwrap_or_default(),
    };
    let started = std::time::Instant::now();
    let mut quiet: Option<std::time::Instant> = None;
    let mut interrupted = false;
    let mut hosts = 0;
    loop {
        for update in reader.read(&store) {
            if cx
                .send_notification(SessionNotification::new(hosted.session.clone(), update))
                .is_err()
            {
                return End::Cancelled;
            }
        }
        let (state, running, busy, prompts) = {
            let db = store.lock().expect("activity store");
            let state: String = db
                .connection()
                .query_row("SELECT state FROM turns WHERE id=?1", [&turn], |r| r.get(0))
                .unwrap_or_else(|_| "withdrawn".into());
            (
                state,
                crate::chat::host::running(&db, &thread).unwrap_or(false),
                reader.busy(&db),
                reader.open_prompts(&db),
            )
        };
        if *cancel.borrow() && !interrupted {
            interrupted = true;
            let db = store.lock().expect("activity store");
            for (prompt, _, _) in &prompts {
                let _ = db.answer_prompt(prompt, None, "acp");
            }
            if state == "queued" {
                let _ = db.turn_state(&turn, crate::activity::TurnState::Withdrawn);
            }
            let _ = db.control(&thread, "interrupt", None);
            continue;
        }
        if !interrupted {
            for (prompt, kind, request) in prompts {
                let choice = match reader.question(&kind, &request) {
                    Some(request) => {
                        let allowed: Vec<String> = request
                            .options
                            .iter()
                            .filter(|o| o.kind == PermissionOptionKind::AllowOnce)
                            .map(|o| o.option_id.to_string())
                            .collect();
                        let response = tokio::select! {
                            result = cx.send_request(request).block_task() => result.ok(),
                            _ = cancel.wait_for(|v| *v) => None,
                        };
                        response
                            .and_then(|r| match r.outcome {
                                RequestPermissionOutcome::Selected(s) => {
                                    Some(s.option_id.to_string())
                                }
                                _ => None,
                            })
                            .filter(|id| allowed.contains(id))
                    }
                    // A question with no shape here is declined rather than left to hang.
                    None => None,
                };
                let _ = store.lock().expect("activity store").answer_prompt(
                    &prompt,
                    choice.as_deref(),
                    "acp",
                );
            }
        }
        if !running && state == "queued" {
            // Nobody runs the thread: start its host. One that will not stay up is said.
            if hosts >= 3 {
                let said =
                    std::fs::read_to_string(crate::chat::host::log_path(&hosted.data, &thread))
                        .unwrap_or_default();
                return End::Failed(format!(
                    "the conversation's host would not start: {}",
                    crate::context::bounded(said.trim(), 400)
                ));
            }
            hosts += 1;
            let begun = host(
                hosted.config_path.clone(),
                hosted.data.clone(),
                thread.clone(),
            )
            .await;
            if let Err(error) = begun
                && !crate::chat::host::running(&store.lock().expect("activity store"), &thread)
                    .unwrap_or(false)
            {
                return fail(error);
            }
        } else if running && state == "queued" && started.elapsed() > CLAIM {
            return End::Failed("the conversation's host did not take the prompt".into());
        }
        let over = matches!(
            state.as_str(),
            "completed" | "failed" | "interrupted" | "withdrawn"
        );
        if over && !busy {
            let since = *quiet.get_or_insert_with(std::time::Instant::now);
            if interrupted || !running || since.elapsed() >= SETTLE {
                for update in reader.read(&store) {
                    let _ = cx.send_notification(SessionNotification::new(
                        hosted.session.clone(),
                        update,
                    ));
                }
                return match state.as_str() {
                    _ if interrupted => End::Cancelled,
                    "completed" => End::Done,
                    "withdrawn" => End::Cancelled,
                    _ => termination(&store, &thread, &turn, &state),
                };
            }
        } else {
            quiet = None;
        }
        tokio::time::sleep(POLL).await;
    }
}
