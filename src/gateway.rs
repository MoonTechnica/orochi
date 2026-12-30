//! Orochi as a stdio ACP v1 agent. Each prompt runs the existing scheduler on an isolated runtime.
//!
//! To the client this is one agent; behind it is whichever harness the scheduler routes each
//! prompt to. So what the client sees is what that harness did — its tool calls, its plan, its
//! thinking, forwarded as the session updates they arrived as — and a session can be loaded
//! again, because a session here is a thread in the conversation store and not a process.
pub mod hosted;

use crate::{
    acp::{ExecutionEvent, Progress},
    agents::ErrorKind,
    config::Config,
    policy::Registry,
    scheduler::{self, RunOptions},
    storage::{Store, workspace_lock},
    types::{Level, Overrides},
};
use agent_client_protocol::schema::{ProtocolVersion, v1::*};
use agent_client_protocol::{Agent, Client, ConnectionTo, Responder, Stdio};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot, watch};

struct Session {
    root: PathBuf,
    history: String,
    cancel: Option<watch::Sender<bool>>,
    /// The thread this session is in the conversation store, opened by its first prompt.
    thread: Option<String>,
    /// The MCP servers the client asked for, passed on to whichever agent runs each prompt.
    mcp: Vec<crate::config::McpServerConfig>,
    /// The harness the client pinned this session to; none is Orochi's own choice per prompt.
    agent: Option<String>,
    /// How far each prompt is taken. `light` is one scheduler turn in this process; anything
    /// further is the console's, run by the thread's host (`hosted`).
    level: Level,
}
type Sessions = Arc<Mutex<BTreeMap<String, Session>>>;
struct Running {
    sessions: Sessions,
    id: String,
    cancel: watch::Sender<bool>,
}
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        if let Some(session) = self.sessions.lock().unwrap().get_mut(&self.id) {
            session.cancel = None;
        }
    }
}
fn invalid() -> agent_client_protocol::Error {
    Error::invalid_params()
}

fn login_required() -> agent_client_protocol::Error {
    let mut error = Error::auth_required();
    error.message = "Sign in to the selected agent with orochi login, then continue.".into();
    error
}

/// Opens (or continues) the thread a gateway session is, and the turn this prompt is. A
/// failure to record never stops the prompt from running.
fn open_turn(
    config: &Config,
    store: &Store,
    root: &Path,
    thread: Option<String>,
    text: &str,
) -> Option<(crate::activity::Shared, crate::activity::SeatRef, String)> {
    if !config.activity.enabled {
        return None;
    }
    // The gateway joins prompt blocks with newlines; what is recorded is the message, not
    // that joining.
    let text = text.trim_end();
    let opened = (|| -> anyhow::Result<_> {
        let activity = crate::activity::share(crate::activity::Activity::open(
            store.data_dir(),
            config.activity.retention_days,
        )?);
        let repository_id = store.repository_id(root)?;
        let opened = activity.lock().expect("activity store");
        let (thread, turn, host) = match thread {
            Some(thread) => {
                let host = opened.register_host(Some(&thread), "serve")?;
                let turn = opened.queue_turn(&thread, text, &[], "solo", "acp")?;
                opened.claim_turn(&turn, &host)?;
                opened.turn_shape(&turn, Some("solo"), None)?;
                (thread, turn, host)
            }
            None => opened.start_thread(
                root,
                &store.salt()?,
                &repository_id,
                crate::activity::Origin::Serve,
                text,
                &[],
                &Overrides::default(),
                config.scheduler.permission.key(),
                "solo",
            )?,
        };
        let seat = opened.create_seat(&turn, 0, "implementer", true, false, None, None)?;
        drop(opened);
        Ok((
            activity.clone(),
            crate::activity::SeatRef {
                thread,
                turn,
                seat,
                store: activity,
            },
            host,
        ))
    })();
    opened
        .map_err(|error| tracing::debug!(%error, "gateway turn not recorded"))
        .ok()
}

/// Which thread each gateway session is, kept so a session can be loaded by a later process:
/// `<data>/gateway/sessions.json`, ids and the folder only, the newest `REMEMBERED` of them.
const REMEMBERED: usize = 500;
#[derive(serde::Serialize, serde::Deserialize)]
struct Remembered {
    session: String,
    thread: String,
    root: PathBuf,
}
fn remembered_path(data: &Path) -> PathBuf {
    data.join("gateway").join("sessions.json")
}
fn remembered(data: &Path) -> Vec<Remembered> {
    std::fs::read(remembered_path(data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
fn remember(data: &Path, session: &str, thread: &str, root: &Path) -> anyhow::Result<()> {
    let mut all = remembered(data);
    all.retain(|r| r.session != session);
    all.push(Remembered {
        session: session.to_owned(),
        thread: thread.to_owned(),
        root: root.to_path_buf(),
    });
    let extra = all.len().saturating_sub(REMEMBERED);
    all.drain(..extra);
    let path = remembered_path(data);
    let directory = path.parent().expect("a file in a directory");
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec(&all)?)?;
    file.persist(path)?;
    Ok(())
}

/// What a session that is loaded again said before, oldest first, from the thread it is.
fn recorded(
    config: &Config,
    data: &Path,
    session: &str,
) -> Option<(String, Vec<(String, String)>)> {
    if !config.activity.enabled {
        return None;
    }
    let thread = remembered(data)
        .into_iter()
        .find(|r| r.session == session)?
        .thread;
    let activity = crate::activity::Activity::open(data, config.activity.retention_days).ok()?;
    let transcript = activity.transcript(&thread).ok()?;
    (!transcript.is_empty()).then_some((thread, transcript))
}

const TOOL_KINDS: [&str; 10] = [
    "read",
    "edit",
    "delete",
    "move",
    "search",
    "execute",
    "think",
    "fetch",
    "switch_mode",
    "other",
];

/// What the harness behind this session did, as the session update it arrived as. The first
/// sighting of a tool call is a `tool_call`, the rest `tool_call_update`s, as the protocol has
/// it; an update this client's schema would refuse is left out rather than sent malformed.
fn update_of(progress: &Progress, seen: &mut BTreeSet<String>) -> Option<SessionUpdate> {
    use serde_json::json;
    let thought = |text: String| {
        Some(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new(text)),
        )))
    };
    match progress {
        Progress::Thinking(text) => thought(text.clone()),
        Progress::Tool(tool) if !tool.id.is_empty() => {
            let first = seen.insert(tool.id.clone());
            let mut update = json!({
                "sessionUpdate": if first { "tool_call" } else { "tool_call_update" },
                "toolCallId": tool.id,
            });
            if let Some(title) = tool.title.as_ref().or(tool.detail.as_ref()) {
                update["title"] = json!(crate::context::bounded(title, 400));
            } else if first {
                update["title"] = json!(tool.tool_name.as_deref().unwrap_or("tool"));
            }
            if let Some(kind) = tool.kind.as_deref().filter(|k| TOOL_KINDS.contains(k)) {
                update["kind"] = json!(kind);
            }
            if let Some(status) = tool
                .status
                .as_deref()
                .filter(|s| ["pending", "in_progress", "completed", "failed"].contains(s))
            {
                update["status"] = json!(status);
            }
            if !tool.locations.is_empty() {
                update["locations"] = tool
                    .locations
                    .iter()
                    .map(|(path, line)| match line {
                        Some(line) => json!({"path": path, "line": line}),
                        None => json!({"path": path}),
                    })
                    .collect();
            }
            let mut content: Vec<serde_json::Value> = tool
                .diffs
                .iter()
                .map(|diff| {
                    json!({"type": "diff", "path": diff.path, "oldText": diff.old, "newText": diff.new})
                })
                .collect();
            if let Some(output) = &tool.output {
                content.push(json!({"type": "content", "content": {
                    "type": "text", "text": crate::context::bounded(output, 16_000)}}));
            }
            if !content.is_empty() {
                update["content"] = json!(content);
            }
            serde_json::from_value(update).ok()
        }
        Progress::Plan(entries) => serde_json::from_value(json!({
            "sessionUpdate": "plan",
            "entries": entries.iter().map(|(status, content)| json!({
                "content": content,
                "priority": "medium",
                "status": match status.as_str() {
                    "completed" | "done" => "completed",
                    "in_progress" | "doing" => "in_progress",
                    _ => "pending",
                },
            })).collect::<Vec<_>>(),
        }))
        .ok(),
        // Which harness took the prompt is the one thing only Orochi can say.
        Progress::Route {
            agent,
            model,
            reasoning,
            ..
        } => thought(format!(
            "Orochi routed this to {agent} · {model}{}\n",
            reasoning
                .as_deref()
                .map(|level| format!(" · {level}"))
                .unwrap_or_default()
        )),
        Progress::Unavailable { agent, error } => {
            thought(format!("{agent} is unavailable: {error}\n"))
        }
        Progress::Note(note) | Progress::Again(note) => thought(format!("{note}\n")),
        _ => None,
    }
}

/// The one selector a gateway session has: which harness takes its prompts. `auto` is the
/// scheduler's choice, prompt by prompt; a named one is what `--agent` is on the command line.
const HARNESS: &str = "harness";
const AUTO: &str = "auto";
/// The other: how far a prompt is taken. A gateway session starts at `light`, the one pass a
/// gateway prompt always was; the levels above it need the conversation store, since it is
/// through the store that the console's work is read back.
const LEVEL: &str = "level";
fn selectors(config: &Config, current: Option<&str>, level: Level) -> Vec<SessionConfigOption> {
    let known = crate::harness::known();
    let mut options = vec![
        SessionConfigSelectOption::new(AUTO, "Auto")
            .description("Orochi chooses the agent and model for each prompt".to_owned()),
    ];
    options.extend(
        config
            .agents
            .iter()
            .filter(|agent| agent.enabled && !agent.routing_only)
            .map(|agent| {
                let name = known
                    .of(agent)
                    .map(|harness| harness.title().to_owned())
                    .unwrap_or_else(|| agent.id.clone());
                SessionConfigSelectOption::new(agent.id.clone(), name)
            }),
    );
    let mut selectors = vec![SessionConfigOption::select(
        HARNESS,
        "Harness",
        current.unwrap_or(AUTO).to_owned(),
        options,
    )];
    if config.activity.enabled {
        let levels: Vec<_> = Level::ALL
            .iter()
            .map(|level| {
                SessionConfigSelectOption::new(level.key(), level.key()).description(
                    match level {
                        Level::Light => "One agent, one pass",
                        Level::Standard => "Phases and a second seat where the work calls for them",
                        Level::Thorough => "Plan, do and review every time, with a reviewer beside",
                        Level::Persistent => "The team keeps going until everything asked is done",
                    }
                    .to_owned(),
                )
            })
            .collect();
        selectors.push(SessionConfigOption::select(
            LEVEL,
            "Level",
            level.key(),
            levels,
        ));
    }
    selectors
}

/// The most a prompt's images may weigh together, decoded.
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

fn bounded_bytes(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub async fn serve(config: Config, config_path: PathBuf, data: PathBuf) -> anyhow::Result<()> {
    let sessions: Sessions = Arc::new(Mutex::new(BTreeMap::new()));
    // A session can be loaded again only where it was recorded.
    let loads = config.activity.enabled;
    let load_init = Arc::new(AtomicBool::new(false));
    let (load_config, load_data, load_sessions) = (config.clone(), data.clone(), sessions.clone());
    let load_ready = load_init.clone();
    let initialized = Arc::new(AtomicBool::new(false));
    let init = initialized.clone();
    let new_init = initialized.clone();
    let new_sessions = sessions.clone();
    let hosted_threads: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let (hosted_in, stop_config, stop_data) =
        (hosted_threads.clone(), config.clone(), data.clone());
    let (set_sessions, set_config, new_config, loaded_config) = (
        sessions.clone(),
        config.clone(),
        config.clone(),
        config.clone(),
    );
    let prompt_sessions = sessions.clone();
    let cancel_sessions = sessions.clone();
    let workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
    let worker_handles = workers.clone();
    let result = Agent.builder().name("orochi")
        .on_receive_request(async move |request: InitializeRequest, responder, _cx| {
            init.store(true, Ordering::Release);
            load_init.store(true, Ordering::Release);
            // The editor launches the same program in a separate terminal.
            // No credentials or user-authored command strings travel on ACP.
            let mut methods = vec![];
            if request.client_capabilities.auth.terminal {
                methods.push(AuthMethod::Terminal(
                    AuthMethodTerminal::new("orochi-login", "Sign in to pending agents")
                        .args(vec!["--login".to_owned()]),
                ));
            }
            // Images and embedded text are taken whichever harness runs the prompt: one that
            // takes neither is given a link to the file instead (`acp::Client::prompt_with`).
            responder.respond(InitializeResponse::new(ProtocolVersion::V1)
                .auth_methods(methods)
                .agent_capabilities(AgentCapabilities::new()
                    .load_session(loads)
                    .prompt_capabilities(PromptCapabilities::new().image(true).embedded_context(true)))
                .agent_info(Implementation::new("orochi", env!("CARGO_PKG_VERSION"))))
        }, agent_client_protocol::on_receive_request!())
        .on_receive_request(async move |request: NewSessionRequest, responder, _cx| {
            if !new_init.load(Ordering::Acquire) || !request.cwd.is_absolute() || !request.additional_directories.is_empty() {
                return responder.respond_with_error(invalid());
            }
            // The client's own MCP servers are the session's, whichever agent Orochi picks for
            // each prompt. Only stdio, which is all Orochi advertises and all every agent owes.
            let Ok(mcp) = crate::mcp::forwarded(&request.mcp_servers) else {
                return responder.respond_with_error(invalid());
            };
            let root = match request.cwd.canonicalize() { Ok(p) if p.is_dir() => p, _ => return responder.respond_with_error(invalid()) };
            let mut sessions = new_sessions.lock().unwrap();
            if sessions.len() >= 128 { return responder.respond_with_internal_error("session limit reached; restart the gateway"); }
            let id = uuid::Uuid::new_v4().to_string();
            sessions.insert(id.clone(), Session { root, history: String::new(), cancel: None, thread: None, mcp, agent: None, level: Level::Light });
            responder.respond(NewSessionResponse::new(id).config_options(selectors(&new_config, None, Level::Light)))
        }, agent_client_protocol::on_receive_request!())
        .on_receive_request(async move |request: SetSessionConfigOptionRequest, responder, _cx| {
            let value = serde_json::to_value(&request.value).ok();
            let value = value.as_ref().and_then(|v| v.as_str().or_else(|| v["value"].as_str())).unwrap_or_default();
            let named = set_config.agents.iter().any(|agent| agent.id == value && agent.enabled && !agent.routing_only);
            let level = Level::ALL.into_iter().find(|level| level.key() == value).filter(|_| set_config.activity.enabled);
            let option = request.config_id.to_string();
            if !((option == HARNESS && (value == AUTO || named)) || (option == LEVEL && level.is_some())) {
                return responder.respond_with_error(invalid());
            }
            let mut sessions = set_sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&request.session_id.to_string()) else { return responder.respond_with_error(invalid()); };
            match level {
                Some(level) if option == LEVEL => session.level = level,
                _ => session.agent = named.then(|| value.to_owned()),
            }
            responder.respond(SetSessionConfigOptionResponse::new(selectors(&set_config, session.agent.as_deref(), session.level)))
        }, agent_client_protocol::on_receive_request!())
        .on_receive_request(async move |request: LoadSessionRequest, responder, cx: ConnectionTo<Client>| {
            if !load_ready.load(Ordering::Acquire) || !request.cwd.is_absolute() {
                return responder.respond_with_error(invalid());
            }
            let Ok(mcp) = crate::mcp::forwarded(&request.mcp_servers) else {
                return responder.respond_with_error(invalid());
            };
            let root = match request.cwd.canonicalize() { Ok(p) if p.is_dir() => p, _ => return responder.respond_with_error(invalid()) };
            let id = request.session_id.to_string();
            let Some((thread, transcript)) = recorded(&load_config, &load_data, &id) else {
                return responder.respond_with_error(invalid());
            };
            // The level the session was left at is the thread's, so it is the one it loads at.
            let level = hosted::store(&load_config, &load_data).ok()
                .and_then(|store| store.lock().expect("activity store").level(&thread).ok().flatten())
                .and_then(|level| Level::parse(&level))
                .unwrap_or(Level::Light);
            {
                let mut sessions = load_sessions.lock().unwrap();
                if sessions.get(&id).is_some_and(|s| s.cancel.is_some()) || (!sessions.contains_key(&id) && sessions.len() >= 128) {
                    return responder.respond_with_error(invalid());
                }
                let history = transcript.last().map(|(user, agent)| format!("User: {}\nAgent: {}", bounded_bytes(user, 8192), bounded_bytes(agent, 16384))).unwrap_or_default();
                sessions.insert(id.clone(), Session { root, history, cancel: None, thread: Some(thread), mcp, agent: None, level });
            }
            // The conversation so far, replayed to the client as the protocol asks of a load.
            for (user, agent) in transcript {
                if !user.is_empty() {
                    cx.send_notification(SessionNotification::new(id.clone(), SessionUpdate::UserMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(user))))))?;
                }
                if !agent.is_empty() {
                    cx.send_notification(SessionNotification::new(id.clone(), SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(agent))))))?;
                }
            }
            responder.respond(LoadSessionResponse::new().config_options(selectors(&loaded_config, None, level)))
        }, agent_client_protocol::on_receive_request!())
        .on_receive_notification(async move |request: CancelNotification, _cx| {
            if let Some(session) = cancel_sessions.lock().unwrap().get(&request.session_id.to_string())
                && let Some(cancel) = &session.cancel { let _ = cancel.send(true); }
            Ok(())
        }, agent_client_protocol::on_receive_notification!())
        .on_receive_request(async move |request: PromptRequest, responder: Responder<PromptResponse>, cx: ConnectionTo<Client>| {
            if !initialized.load(Ordering::Acquire) { return responder.respond_with_error(invalid()); }
            let mut text = String::new();
            // Images a client sent arrive as files of this prompt's own, gone when it ends.
            let mut images: Vec<(String, Vec<u8>)> = vec![];
            let mut image_bytes = 0usize;
            for block in request.prompt {
                match block {
                    ContentBlock::Text(content) => text.push_str(&content.text),
                    ContentBlock::ResourceLink(link) => { text.push_str("\nReferenced resource: "); text.push_str(&link.uri); }
                    ContentBlock::Resource(EmbeddedResource { resource: EmbeddedResourceResource::TextResourceContents(file), .. }) => {
                        text.push_str("\nAttached "); text.push_str(&file.uri); text.push_str(":\n"); text.push_str(&file.text);
                    }
                    ContentBlock::Image(image) => {
                        use base64::Engine;
                        let extension = match image.mime_type.as_str() { "image/png" => "png", "image/jpeg" => "jpg", "image/gif" => "gif", "image/webp" => "webp", _ => return responder.respond_with_error(invalid()) };
                        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(image.data.as_bytes()) else { return responder.respond_with_error(invalid()); };
                        image_bytes += bytes.len();
                        if image_bytes > MAX_IMAGE_BYTES || images.len() >= 8 { return responder.respond_with_error(invalid()); }
                        images.push((extension.to_owned(), bytes));
                        text.push_str(&format!("[Image #{}]", images.len()));
                    }
                    _ => return responder.respond_with_error(invalid()),
                }
                text.push('\n');
                if text.len() > 1_000_000 { return responder.respond_with_error(invalid()); }
            }
            if text.trim().is_empty() { return responder.respond_with_error(invalid()); }
            let id = request.session_id.to_string();
            let (cancel, cancellation) = watch::channel(false);
            let (root, history, thread, forwarded, pinned, level) = {
                let mut sessions = prompt_sessions.lock().unwrap();
                let Some(session) = sessions.get_mut(&id) else { return responder.respond_with_error(invalid()); };
                if session.cancel.is_some() { return responder.respond_with_error(invalid()); }
                session.cancel = Some(cancel.clone());
                (session.root.clone(), session.history.clone(), session.thread.clone(), session.mcp.clone(), session.agent.clone(), session.level)
            };
            let running = Running { sessions: prompt_sessions.clone(), id: id.clone(), cancel };
            // Past `light` the prompt is a turn the thread's host runs; and a thread a host is
            // still running is that host's at any level, since a thread has one owner.
            let owned = config.activity.enabled && thread.as_ref().is_some_and(|thread| hosted::store(&config, &data).is_ok_and(|store| crate::chat::host::running(&store.lock().expect("activity store"), thread).unwrap_or(false)));
            if config.activity.enabled && (level != Level::Light || owned) {
                let hosted = hosted::Hosted { config: config.clone(), config_path: config_path.clone(), data: data.clone(), session: id.clone(), root, thread, level, agent: pinned, text, attachments: vec![], mcp: forwarded };
                let (output, threads) = (cx.clone(), hosted_in.clone());
                cx.spawn(async move { forward_hosted(output, responder, running, cancellation, hosted, images, threads).await })?;
                return Ok(());
            }
            let task = if history.is_empty() { text.clone() } else { format!("Previous conversation (context):\n{history}\n\nCurrent user request:\n{text}") };
            let mut config = config.clone(); let data = data.clone(); let data_for_sessions = data.clone();
            // A forwarded server is one more server this run's configuration has; the name this
            // machine configured keeps its own server.
            for server in forwarded {
                if !config.mcp.servers.iter().any(|s| s.name == server.name) {
                    config.mcp.servers.push(server);
                }
            }
            let (events, receiver) = mpsc::unbounded_channel();
            let (finished, done) = oneshot::channel();
            let (opened_tx, opened_rx) = oneshot::channel();
            let prompt_text = text.clone();
            let mut worker_cancel = cancellation.clone();
            let worker = std::thread::Builder::new().name("orochi-acp-run".into()).spawn(move || {
                let mut turn = scheduler::Turn::default();
                let result = (|| -> anyhow::Result<u8> {
                    let sent = tempfile::Builder::new().prefix("orochi-serve-").tempdir()?;
                    let mut attachments = vec![];
                    for (index, (extension, bytes)) in images.iter().enumerate() {
                        let name = format!("image-{}.{extension}", index + 1);
                        let path = sent.path().join(&name);
                        std::fs::write(&path, bytes)?;
                        attachments.push(crate::types::Attachment { tag: format!("[Image #{}]", index + 1), path, name, bytes: bytes.len() as u64, image: true });
                    }
                    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                    runtime.block_on(async {
                        let store = Store::open(&data)?;
                        let _lock = workspace_lock(&data, &store.repository_id(&root)?, config.scheduler.shared_workspace)?;
                        let policies = Registry::load(&data)?;
                        // A session is a thread and each prompt a turn in it, as a console
                        // conversation is, so gateway work appears beside terminal work.
                        let recorded = open_turn(&config, &store, &root, thread, &prompt_text);
                        let _ = opened_tx.send(recorded.as_ref().map(|(_, seat, _)| seat.thread.clone()));
                        let options = RunOptions { refit: false, task, descriptor: None, routing_request: None, difficulty: None, overrides: Overrides { agent: pinned, ..Overrides::default() }, dry_run: false, json: false, resume: None, permission: config.scheduler.permission, interactive: false, attachments, peer: None, verify: true, read_only: false, place: None, seat: recorded.as_ref().map(|(_, seat, _)| seat.clone()), answerer: crate::activity::recorder::Answerer::Local(config.scheduler.permission), background: false, persist: false, steering: None };
                        let code = tokio::select! {
                            result = scheduler::run_tracked(&config, &policies, &store, &root, options, Some(events), &mut turn) => result,
                            _ = worker_cancel.wait_for(|v| *v) => Ok(130),
                        };
                        if let Some((activity, seat, host)) = &recorded {
                            let state = match &code {
                                Ok(0) => crate::activity::TurnState::Completed,
                                Ok(130) => crate::activity::TurnState::Interrupted,
                                _ => crate::activity::TurnState::Failed,
                            };
                            let _ = activity
                                .lock()
                                .expect("activity store")
                                .end_turn(seat, host, state);
                        }
                        code
                    })
                })();
                let end = match (result, turn.interruption) {
                    (Ok(0), _) => hosted::End::Done,
                    (Ok(130), Some(ErrorKind::Refusal)) => hosted::End::Refusal,
                    (Ok(130), Some(ErrorKind::TurnLimit)) => hosted::End::TurnLimit,
                    (Ok(130), _) => hosted::End::Cancelled,
                    (_, Some(ErrorKind::Authentication)) => hosted::End::Authentication,
                    (_, Some(ErrorKind::RateLimit)) => hosted::End::RateLimit(turn.quota_reset),
                    (Err(e), _) => hosted::End::Failed(e.to_string()),
                    _ => hosted::End::Failed("task incomplete; evaluator failed or eligible agents exhausted".into()),
                };
                let _ = finished.send(end);
            });
            match worker {
                Ok(worker) => {
                    let mut handles = worker_handles.lock().unwrap();
                    let mut pending = vec![];
                    for handle in handles.drain(..) {
                        if handle.is_finished() { let _ = handle.join(); } else { pending.push(handle); }
                    }
                    pending.push(worker); *handles = pending;
                },
                Err(error) => { drop(running); return responder.respond_with_internal_error(error); }
            }
            let output = cx.clone();
            let remember_in = data_for_sessions.clone();
            cx.spawn(async move { forward(output, responder, id, text, running, cancellation, receiver, done, opened_rx, remember_in).await })?;
            Ok(())
        }, agent_client_protocol::on_receive_request!())
        .connect_to(Stdio::new()).await;
    for session in sessions.lock().unwrap().values() {
        if let Some(cancel) = &session.cancel {
            let _ = cancel.send(true);
        }
    }
    hosted::stop(&stop_config, &stop_data, &hosted_threads.lock().unwrap());
    let handles = std::mem::take(&mut *workers.lock().unwrap());
    tokio::task::spawn_blocking(move || {
        for handle in handles {
            let _ = handle.join();
        }
    })
    .await?;
    result?;
    Ok(())
}

/// A prompt the thread's host runs: its images become files of its own for as long as it
/// lasts, and its answer is what the store says the turn came to.
async fn forward_hosted(
    cx: ConnectionTo<Client>,
    responder: Responder<PromptResponse>,
    running: Running,
    cancel: watch::Receiver<bool>,
    mut hosted: hosted::Hosted,
    images: Vec<(String, Vec<u8>)>,
    threads: Arc<Mutex<Vec<String>>>,
) -> agent_client_protocol::Result<()> {
    let request_cancel = responder.cancellation();
    let sent = tempfile::Builder::new()
        .prefix("orochi-serve-")
        .tempdir()
        .ok();
    for (index, (extension, bytes)) in images.iter().enumerate() {
        let Some(sent) = &sent else { break };
        let name = format!("image-{}.{extension}", index + 1);
        let path = sent.path().join(&name);
        if std::fs::write(&path, bytes).is_ok() {
            hosted.attachments.push(crate::types::Attachment {
                tag: format!("[Image #{}]", index + 1),
                path,
                name,
                bytes: bytes.len() as u64,
                image: true,
            });
        }
    }
    let (id, data, root) = (
        hosted.session.clone(),
        hosted.data.clone(),
        hosted.root.clone(),
    );
    let sessions = running.sessions.clone();
    let opened = |thread: &str| {
        threads.lock().unwrap().push(thread.to_owned());
        if let Some(session) = sessions.lock().unwrap().get_mut(&id)
            && session.thread.is_none()
        {
            if let Err(error) = remember(&data, &id, thread, &root) {
                tracing::debug!(%error, "gateway session not remembered");
            }
            session.thread = Some(thread.to_owned());
        }
    };
    let stop = running.cancel.clone();
    let end = tokio::select! {
        end = hosted::run(&cx, hosted, cancel, opened) => end,
        _ = async {
            request_cancel.cancelled().await;
            let _ = stop.send(true);
            std::future::pending::<()>().await
        } => unreachable!(),
    };
    drop(running);
    respond(responder, end)
}

fn respond(
    responder: Responder<PromptResponse>,
    end: hosted::End,
) -> agent_client_protocol::Result<()> {
    match end {
        hosted::End::Done => responder.respond(PromptResponse::new(StopReason::EndTurn)),
        hosted::End::Cancelled => responder.respond(PromptResponse::new(StopReason::Cancelled)),
        hosted::End::Refusal => responder.respond(PromptResponse::new(StopReason::Refusal)),
        hosted::End::TurnLimit => {
            responder.respond(PromptResponse::new(StopReason::MaxTurnRequests))
        }
        hosted::End::RateLimit(reset) => {
            let mut data = serde_json::json!({"status":429, "type":"rate_limit"});
            if let Some(at) = reset {
                data["resetAt"] = at.into();
            }
            responder.respond_with_error(Error::new(-32603, "Usage limit reached.").data(data))
        }
        hosted::End::Authentication => responder.respond_with_error(login_required()),
        hosted::End::Failed(error) => responder.respond_with_internal_error(error),
    }
}

#[allow(clippy::too_many_arguments)]
async fn forward(
    cx: ConnectionTo<Client>,
    responder: Responder<PromptResponse>,
    id: String,
    text: String,
    running: Running,
    mut cancel: watch::Receiver<bool>,
    mut events: mpsc::UnboundedReceiver<ExecutionEvent>,
    mut done: oneshot::Receiver<hosted::End>,
    opened_rx: oneshot::Receiver<Option<String>>,
    data: PathBuf,
) -> agent_client_protocol::Result<()> {
    let request_cancel = responder.cancellation();
    let mut tools = BTreeSet::new();
    let mut requested_cancel = false;
    let mut response_text = String::new();
    let end = loop {
        tokio::select! {
            biased;
            event = events.recv(), if !events.is_closed() || !events.is_empty() => {
                match event {
                    Some(ExecutionEvent::Text(text, _)) => {
                        if response_text.len() < 16384 { response_text.push_str(bounded_bytes(&text, 16384 - response_text.len())); }
                        cx.send_notification(SessionNotification::new(id.clone(), SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(text))))))?;
                    }
                    Some(ExecutionEvent::Permission(mut value, answer)) => {
                        crate::acp::question_for_editor(&mut value);
                        value["sessionId"] = serde_json::Value::String(id.clone());
                        let request: RequestPermissionRequest = serde_json::from_value(value).map_err(|_| invalid())?;
                        let allowed: Vec<_> = request.options.iter().filter(|o| o.kind == PermissionOptionKind::AllowOnce).map(|o| o.option_id.to_string()).collect();
                        let response = tokio::select! {
                            result = cx.send_request(request).block_task() => result.ok(),
                            _ = cancel.wait_for(|v| *v) => None,
                            _ = request_cancel.cancelled() => { let _ = running.cancel.send(true); None },
                        };
                        let choice = response.and_then(|r| match r.outcome { RequestPermissionOutcome::Selected(s) => Some(s.option_id.to_string()), _ => None }).filter(|id| allowed.contains(id));
                        let _ = answer.send(choice);
                    }
                    Some(ExecutionEvent::Progress(progress)) => {
                        if matches!(progress, Progress::Route { .. }) {
                            response_text.clear();
                            tools.clear();
                        }
                        if let Some(update) = update_of(&progress, &mut tools) {
                            cx.send_notification(SessionNotification::new(id.clone(), update))?;
                        }
                    }
                    Some(ExecutionEvent::Finished) | None => {}
                }
            }
            _ = request_cancel.cancelled(), if !requested_cancel => {
                requested_cancel = true; let _ = running.cancel.send(true);
            }
            result = &mut done => break result.unwrap_or_else(|_| hosted::End::Failed("scheduler worker stopped".into())),
        }
    };
    // The worker has finished, and with it everything the store had in flight; what it
    // forwarded last is still in the channel.
    while let Ok(event) = events.try_recv() {
        match event {
            ExecutionEvent::Text(text, _) => {
                if response_text.len() < 16384 {
                    response_text.push_str(bounded_bytes(&text, 16384 - response_text.len()));
                }
                cx.send_notification(SessionNotification::new(
                    id.clone(),
                    SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new(text),
                    ))),
                ))?;
            }
            ExecutionEvent::Progress(progress) => {
                if matches!(progress, Progress::Route { .. }) {
                    response_text.clear();
                    tools.clear();
                }
                if let Some(update) = update_of(&progress, &mut tools) {
                    cx.send_notification(SessionNotification::new(id.clone(), update))?;
                }
            }
            _ => {}
        }
    }
    let opened = opened_rx.await.ok().flatten();
    if let Some(session) = running.sessions.lock().unwrap().get_mut(&id) {
        if matches!(end, hosted::End::Done) {
            session.history = format!(
                "User: {}\nAgent: {}",
                bounded_bytes(&text, 8192),
                response_text
            );
        }
        // The first prompt opened the thread; the ones after it are turns in the same thread.
        if session.thread.is_none() {
            if let Some(thread) = &opened
                && let Err(error) = remember(&data, &id, thread, &session.root)
            {
                tracing::debug!(%error, "gateway session not remembered");
            }
            session.thread = opened;
        }
    }
    respond(responder, end)
}
