//! What a harness does here, asked of the harness itself (`orochi agents check`).
//!
//! Everything Orochi manages a harness through is optional in ACP or outside it — loading a
//! session, choosing a model, an effort axis, session modes, remote MCP servers, a token
//! figure — and each was once learned by hand, from one adapter at a time. The check asks the
//! same questions of any ACP agent and says, for each answer, what Orochi then does: that is
//! the whole of what "supported" means for a harness nobody has written a line about.
//!
//! Looking costs nothing: it starts the agent, opens a session in an empty folder with every
//! permission refused, and reads what it advertises — what a discovery does. `prompt` is the
//! part that spends: one short question, to see what a turn reports, whether `session/cancel`
//! is honoured, and whether the session it made can be loaded again.
use super::Covers;
use crate::{
    acp::{Client, ExecutionEvent},
    agents::ErrorKind,
    config::{AgentConfig, Config},
    effort,
    types::Usage,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// One thing learned, and what follows from it. `gap` is something Orochi works around;
/// `note` is worth knowing; `ok` is the capability it would rather have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub level: Level,
    /// A stable name for the thing asked (`session_load`), for whoever reads the report.
    pub key: String,
    pub what: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Note,
    Gap,
}
impl Level {
    fn mark(self) -> &'static str {
        match self {
            Self::Ok => "ok  ",
            Self::Note => "note",
            Self::Gap => "gap ",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Effort {
    /// The models that offer this vocabulary.
    pub models: Vec<String>,
    /// Each level in the agent's own word, and the rung Orochi reads it as.
    pub levels: Vec<(String, Option<u8>)>,
    /// A level that keeps working rather than thinking deeper, where one is offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Turn {
    /// The question was answered and the turn ended on its own.
    pub replied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_reply_ms: Option<u64>,
    pub total_ms: u64,
    pub usage: Usage,
    /// `session/cancel` during a turn: whether the turn then ended as cancelled, and how soon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<Cancel>,
    /// Whether the session the question made could be loaded by a fresh process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<bool>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cancel {
    pub honoured: bool,
    pub ms: u64,
    #[serde(default)]
    pub timed_out: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub agent: String,
    /// The descriptor that applied, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    pub at: i64,
    /// The Orochi that asked: a report is what one version read.
    pub orochi: String,
    /// The agent's own name and version, from `agentInfo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Set when it could not be started or would not open a session; nothing below was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    pub start_ms: u64,
    pub auth_methods: Vec<String>,
    pub load_session: bool,
    /// `_meta.steering.supported`: a message can be handed to a turn that is running.
    #[serde(default)]
    pub steers: bool,
    pub prompt_image: bool,
    pub prompt_audio: bool,
    pub prompt_embedded: bool,
    #[serde(default)]
    pub acp_version: super::AcpVersion,
    #[serde(default = "default_stdio")]
    pub mcp_stdio: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
    /// What else it advertises about sessions (`sessionCapabilities`), by key.
    pub session: Vec<String>,
    /// How a model is chosen: `config_option`, `legacy` (`session/set_model`) or `none`.
    pub model_selector: String,
    pub models: Vec<String>,
    pub efforts: Vec<Effort>,
    pub modes: Vec<String>,
    pub declared: crate::types::Abilities,
    /// What its descriptor says a reported token figure covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_covers: Option<Covers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
    pub findings: Vec<Finding>,
}

fn default_stdio() -> bool {
    true
}

impl Report {
    /// A bridge may require sign-in either on startup or on the first real turn.
    pub fn needs_login(&self) -> bool {
        let auth = Some(ErrorKind::Authentication.key());
        self.failed.as_deref() == auth
            || self.turn.as_ref().and_then(|turn| turn.error.as_deref()) == auth
    }
}

pub fn path(data: &Path, agent: &str) -> PathBuf {
    super::directory(data)
        .join("checked")
        .join(format!("{agent}.json"))
}
/// The last report kept for an agent.
pub fn read(data: &Path, agent: &str) -> Option<Report> {
    serde_json::from_slice(&std::fs::read(path(data, agent)).ok()?).ok()
}
pub(super) fn keep(data: &Path, report: &Report) -> anyhow::Result<()> {
    anyhow::ensure!(
        !report.agent.is_empty()
            && report
                .agent
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            && !report.agent.starts_with('.'),
        "an agent id that is no file name is not kept"
    );
    let path = path(data, &report.agent);
    let directory = path.parent().expect("a file in a directory");
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec_pretty(report)?)?;
    file.persist(path)?;
    Ok(())
}

/// The question a spending check asks. It names no project and wants no tool.
const QUESTION: &str = "Reply with the single word OK and nothing else. Do not use any tools.";
/// Long enough to be stopped in the middle of, and still nothing but text.
const LONG_QUESTION: &str = "Count from 1 to 400, one number per line, with no other text. \
                             Do not use any tools.";
/// How long a cancelled turn is given to end before the process is ended instead.
const CANCEL_WAIT: Duration = Duration::from_secs(20);

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["id"].as_str().or_else(|| v.as_str()))
        .map(str::to_owned)
        .collect()
}

/// Reads what a started client advertised into a report.
fn advertised(report: &mut Report, client: &Client) {
    let info = &client.advertised["agentInfo"];
    report.name = info["title"]
        .as_str()
        .or_else(|| info["name"].as_str())
        .map(|name| crate::context::bounded(name, 80));
    report.version = info["version"]
        .as_str()
        .map(|version| crate::context::bounded(version, 40));
    report.auth_methods = strings(&client.advertised["authMethods"]);
    let capabilities = &client.advertised["agentCapabilities"];
    report.load_session = client.capabilities.load_session;
    report.steers = client.steers();
    report.prompt_image = client.capabilities.image;
    report.prompt_embedded = client.capabilities.embedded;
    report.prompt_audio = capabilities["promptCapabilities"]["audio"]
        .as_bool()
        .unwrap_or(false);
    report.acp_version = client.config.acp_version;
    report.mcp_stdio = client.capabilities.mcp.stdio;
    report.mcp_http = client.capabilities.mcp.http;
    report.mcp_sse = client.capabilities.mcp.sse;
    report.session = capabilities["sessionCapabilities"]
        .as_object()
        .map(|map| {
            map.iter()
                .filter(|(key, value)| *key != "_meta" && !value.is_null())
                .map(|(key, _)| key.clone())
                .collect()
        })
        .unwrap_or_default();
    report.model_selector = if client.capabilities.model_selector.is_some() {
        "config_option"
    } else if client.capabilities.legacy_models {
        "legacy"
    } else {
        "none"
    }
    .into();
    report.models = client
        .capabilities
        .models
        .iter()
        .map(|m| m.model.clone())
        .collect();
    report.declared = client.capabilities.declared;
    for model in &client.capabilities.models {
        let values = model
            .reasoning
            .as_ref()
            .map(|s| s.values.clone())
            .unwrap_or_default();
        if !values.is_empty() {
            let ladder = effort::Ladder::new(&values);
            let levels: Vec<(String, Option<u8>)> = values
                .iter()
                .map(|value| (value.clone(), ladder.placed(value)))
                .collect();
            match report.efforts.iter_mut().find(|e| e.levels == levels) {
                Some(same) => same.models.push(model.model.clone()),
                None => report.efforts.push(Effort {
                    models: vec![model.model.clone()],
                    persistent: effort::persistent(&values).map(str::to_owned),
                    levels,
                }),
            }
        }
        for mode in model.modes.iter().flat_map(|s| &s.values) {
            if !report.modes.contains(mode) {
                report.modes.push(mode.clone());
            }
        }
    }
}

/// What each answer means for how Orochi manages this harness.
fn findings(report: &Report, agent: &AgentConfig) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut say = |level, key: &str, what: String| {
        out.push(Finding {
            level,
            key: key.into(),
            what,
        })
    };
    let harness = super::of(agent);
    if report.steers {
        say(
            Level::Ok,
            "steering",
            "takes a message into a turn that is running: what is said to it while it works \
             reaches it then"
                .into(),
        );
    } else {
        say(
            Level::Note,
            "steering",
            "does not take a message into a running turn: what the person sends waits for the \
             turn's end, and mail for the agent to read it"
                .into(),
        );
    }
    if report.load_session {
        say(
            Level::Ok,
            "session_load",
            "loads its own sessions: a conversation continues in the session it began in".into(),
        );
    } else {
        say(
            Level::Gap,
            "session_load",
            "does not load sessions: a continued conversation is given its earlier turns as \
             bounded text"
                .into(),
        );
    }
    match report.model_selector.as_str() {
        "none" => say(
            Level::Gap,
            "models",
            "offers no model to choose: Orochi routes to the agent and it picks its own model"
                .into(),
        ),
        "legacy" => say(
            Level::Note,
            "models",
            format!(
                "{} models through the older `session/set_model`",
                report.models.len()
            ),
        ),
        _ => say(
            Level::Ok,
            "models",
            format!("{} models to route between", report.models.len()),
        ),
    }
    if report.efforts.is_empty() {
        say(
            Level::Gap,
            "effort",
            "no effort axis: harder work and \"think harder\" can only move the model".into(),
        );
    } else {
        let unread: Vec<&str> = report
            .efforts
            .iter()
            .flat_map(|e| &e.levels)
            .filter(|(value, _)| effort::rank(value).is_none() && !effort::persists(value))
            .map(|(value, _)| value.as_str())
            .collect();
        if unread.is_empty() {
            say(
                Level::Ok,
                "effort",
                "an effort axis in words Orochi reads".into(),
            );
        } else {
            say(
                Level::Note,
                "effort",
                format!(
                    "effort words Orochi places only by their order: {}",
                    unread.join(", ")
                ),
            );
        }
        if let Some(level) = report.efforts.iter().find_map(|e| e.persistent.as_deref()) {
            say(
                Level::Ok,
                "persistent",
                format!("`{level}` keeps working: the persistent level takes it"),
            );
        }
    }
    if report.modes.is_empty() {
        say(
            Level::Note,
            "modes",
            "no session modes: a seat that only reads is held by refusing its permission \
             requests"
                .into(),
        );
    } else {
        say(
            Level::Ok,
            "modes",
            format!("session modes: {}", report.modes.join(", ")),
        );
    }
    if !report.prompt_image {
        say(
            Level::Note,
            "images",
            "takes no images in a prompt: one is sent as a link to its file".into(),
        );
    }
    if !report.prompt_embedded {
        say(
            Level::Note,
            "embedded",
            "takes no embedded context: an attached text file is sent as a link".into(),
        );
    }
    if !report.mcp_stdio {
        say(
            Level::Note,
            "mcp_stdio",
            "no stdio MCP support advertised. Local tools and the mailbox are omitted".into(),
        );
    } else if !report.mcp_http {
        say(
            Level::Note,
            "mcp_remote",
            "takes stdio MCP servers only: remote ones are left out for this agent".into(),
        );
    }
    if agent.lean_session().is_empty() {
        say(
            Level::Gap,
            "lean",
            "no known way to ask it a bare question: as an adviser it costs a whole session \
             (write its words under [agents.lean])"
                .into(),
        );
    } else {
        say(
            Level::Ok,
            "lean",
            "a bare question is asked in its own words".into(),
        );
    }
    match report.usage_covers {
        Some(Covers::Turn) => say(
            Level::Ok,
            "usage",
            "its token figure covers the turn".into(),
        ),
        Some(Covers::Request) => say(
            Level::Gap,
            "usage",
            "its token figure covers one model request: a turn's cost is a lower bound".into(),
        ),
        None => say(
            Level::Note,
            "usage",
            "what its token figure covers is not written down: compare it with other agents \
             with care"
                .into(),
        ),
    }
    let signin = harness.as_ref().map(|h| &h.signin);
    let carried = signin.is_some_and(|s| !s.files.is_empty() || !s.env.is_empty())
        || !agent.sandbox_files.is_empty()
        || !agent.sandbox_env.is_empty();
    if !carried {
        say(
            Level::Note,
            "signin",
            "where its sign-in lives is not known: a sandbox cannot be given it (list \
             `sandbox_files` or `sandbox_env`)"
                .into(),
        );
    }
    if harness.as_ref().is_none_or(|h| h.quota.is_none()) {
        say(
            Level::Note,
            "quota",
            "no reading of what its account has left: a limit is learned when it refuses".into(),
        );
    }
    if let Some(turn) = &report.turn {
        if !turn.replied {
            say(
                Level::Gap,
                "turn",
                format!(
                    "did not answer a one-word question{}",
                    turn.error
                        .as_deref()
                        .map(|e| format!(" ({e})"))
                        .unwrap_or_default()
                ),
            );
        } else if turn.usage.total().is_none() {
            say(
                Level::Gap,
                "usage_reported",
                "reports no token usage: it is ranked on outcomes and time alone".into(),
            );
        } else if turn.usage.cached_tokens.is_none() && turn.usage.cache_creation_tokens.is_none() {
            say(
                Level::Note,
                "usage_reported",
                "reports tokens with no cache breakdown: a cached run is priced as a fresh one"
                    .into(),
            );
        } else {
            say(
                Level::Ok,
                "usage_reported",
                "reports tokens with their cache breakdown".into(),
            );
        }
        match &turn.cancel {
            Some(cancel) if cancel.honoured => say(
                Level::Ok,
                "cancel",
                format!("stops on `session/cancel` ({} ms)", cancel.ms),
            ),
            Some(cancel) if cancel.timed_out => say(
                Level::Gap,
                "cancel",
                "the turn did not end after cancellation and the process was stopped".into(),
            ),
            Some(_) => say(
                Level::Gap,
                "cancel",
                "cancellation was not acknowledged. A fast reply may have finished first".into(),
            ),
            None => {}
        }
        match turn.loaded {
            Some(true) => say(
                Level::Ok,
                "session_load_measured",
                "a session it made was loaded by a fresh process".into(),
            ),
            Some(false) => say(
                Level::Gap,
                "session_load_measured",
                if report.acp_version.is_v1() {
                    "the session could not be loaded with `session/load`"
                } else {
                    "the session could not be resumed with `session/resume`"
                }
                .into(),
            ),
            None => {}
        }
    }
    out
}

async fn first_text(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<ExecutionEvent>,
) -> Option<()> {
    loop {
        match events.recv().await? {
            ExecutionEvent::Text(text, _) if !text.trim().is_empty() => return Some(()),
            // Nobody is here to answer; the session refuses everything anyway.
            ExecutionEvent::Permission(_, answer) => {
                let _ = answer.send(None);
            }
            _ => {}
        }
    }
}

/// The spending part: one question, then one stopped in the middle, then the session loaded.
async fn turn(launch: &AgentConfig, timeout: Duration, room: &Path) -> Turn {
    let mut turn = Turn::default();
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let mut client =
        match Client::start_probe(launch.clone(), room, timeout, Some(events), None).await {
            Ok(client) => client,
            Err(error) => {
                turn.error = Some(error.kind.key().into());
                return turn;
            }
        };
    let started = Instant::now();
    let mut first = None;
    let result = {
        let asked = client.prompt(QUESTION.into(), timeout);
        tokio::pin!(asked);
        loop {
            tokio::select! {
                result = &mut asked => break result,
                Some(()) = first_text(&mut received), if first.is_none() => {
                    first = Some(started.elapsed().as_millis() as u64);
                }
            }
        }
    };
    turn.total_ms = started.elapsed().as_millis() as u64;
    turn.first_reply_ms = first;
    match result {
        Ok(ended) => turn.replied = ended,
        Err(error) => turn.error = Some(error.kind.key().into()),
    }
    turn.usage = client.usage();
    let session = client.capabilities.session_id.clone();
    if turn.replied {
        // Stopped once it has begun to answer: a cancel that arrives before the model has
        // said anything measures the adapter's queue, not the turn.
        let cancel = client.canceller();
        let mut sent: Option<Instant> = None;
        let outcome = {
            let asked = client.prompt(LONG_QUESTION.into(), timeout);
            tokio::pin!(asked);
            loop {
                tokio::select! {
                    result = &mut asked => break Some(result),
                    Some(()) = first_text(&mut received), if sent.is_none() => {
                        cancel();
                        sent = Some(Instant::now());
                    }
                    _ = tokio::time::sleep(CANCEL_WAIT), if sent.is_some() => break None,
                }
            }
        };
        if let Some(sent) = sent {
            turn.cancel = Some(Cancel {
                honoured: matches!(
                    &outcome,
                    Some(Err(error)) if error.kind == ErrorKind::Cancelled
                ),
                ms: sent.elapsed().as_millis() as u64,
                timed_out: outcome.is_none(),
            });
        }
    }
    let loads = client.capabilities.load_session;
    client.stop().await;
    if turn.replied && loads {
        let loaded = Client::start_probe(launch.clone(), room, timeout, None, Some(&session)).await;
        turn.loaded = Some(loaded.as_ref().is_ok_and(Client::resumed));
        if let Ok(mut client) = loaded {
            client.stop().await;
        }
    }
    turn
}

/// Require a real handshake and session, without executing a prompt, even
/// when the launch was provided explicitly. A signed-out server can be saved
/// only after successful negotiation and a session-level auth challenge.
pub(super) async fn registration(
    config: &Config,
    data: &Path,
    harness: &super::Harness,
) -> anyhow::Result<Report> {
    use anyhow::Context;
    let mut agent = harness.agent();
    agent.enabled = true;
    let search = crate::discovery::effective_path(&agent, data);
    agent
        .env
        .insert("PATH".into(), search.to_string_lossy().into_owned());
    let room = tempfile::Builder::new()
        .prefix("orochi-register-")
        .tempdir()?;
    let root = room.path().canonicalize()?;
    let timeout = Duration::from_secs(config.scheduler.discovery_timeout_secs.clamp(1, 60));
    let started = Instant::now();
    let mut client = Client::for_registration(agent.clone(), &root, timeout)
        .await
        .map_err(|err| {
            anyhow::anyhow!(
                "no ACP {} handshake ({}). Check the command and protocol version",
                agent.acp_version.label(),
                err.kind.key()
            )
        })?;
    let result = tokio::time::timeout(timeout, client.new_session(&root)).await;
    let mut report = Report {
        agent: agent.id.clone(),
        harness: agent.harness.clone(),
        at: crate::types::now(),
        orochi: env!("CARGO_PKG_VERSION").into(),
        start_ms: started.elapsed().as_millis() as u64,
        ..Report::default()
    };
    advertised(&mut report, &client);
    let disconnected = client.disconnected();
    client.stop().await;
    if let Err(error) = result.context("ACP session/new timed out")? {
        anyhow::ensure!(
            error.kind == ErrorKind::Authentication,
            "ACP session/new failed ({}). Check the agent settings",
            error.kind.key()
        );
        report.failed = Some(ErrorKind::Authentication.key().into());
    } else {
        anyhow::ensure!(
            !disconnected,
            "agent disconnected while opening the ACP session"
        );
        report.findings = findings(&report, &agent);
    }
    Ok(report)
}

/// Asks one agent. Never fails: an agent that cannot be started is a report that says so.
pub async fn check(config: &Config, data: &Path, agent: &AgentConfig, prompt: bool) -> Report {
    let harness = super::of(agent);
    let mut report = Report {
        agent: agent.id.clone(),
        acp_version: agent.acp_version,
        harness: harness.as_ref().map(|h| h.id.clone()),
        at: crate::types::now(),
        orochi: env!("CARGO_PKG_VERSION").into(),
        usage_covers: harness.as_ref().and_then(|h| h.usage.covers),
        ..Report::default()
    };
    let timeout = Duration::from_secs(config.scheduler.discovery_timeout_secs);
    // Only a named, prompt-free check can reach a disabled, detected CLI.
    // Resolve the existing program without installing anything or changing
    // its roster entry. Bulk checks continue to skip disabled agents.
    let preview;
    let discovery;
    let (agent, settings) = if !agent.enabled
        && !prompt
        && harness
            .as_ref()
            .is_some_and(|h| (h.detected || h.registered) && h.id == agent.id)
    {
        preview = AgentConfig {
            enabled: true,
            ..agent.clone()
        };
        discovery = crate::config::DiscoveryConfig {
            auto_install: false,
            ..config.discovery.clone()
        };
        (&preview, &discovery)
    } else {
        (agent, &config.discovery)
    };
    let launch = match crate::discovery::prepare(agent, settings, data).await {
        Ok(launch) => launch,
        Err(error) => {
            report.failed = Some(error.message);
            return report;
        }
    };
    // A folder of its own: the agent is looked at, and is shown no project to look at.
    let room = match tempfile::Builder::new().prefix("orochi-check-").tempdir() {
        Ok(room) => room,
        Err(error) => {
            report.failed = Some(format!("no folder to ask it in: {error}"));
            return report;
        }
    };
    let root = room
        .path()
        .canonicalize()
        .unwrap_or(room.path().to_path_buf());
    let started = Instant::now();
    let opened = tokio::time::timeout(
        timeout.saturating_mul(2),
        Client::start_probe(launch.clone(), &root, timeout, None, None),
    )
    .await
    .unwrap_or_else(|_| {
        Err(crate::agents::AgentError::new(
            ErrorKind::Timeout,
            "it did not open a session in time",
        ))
    });
    report.start_ms = started.elapsed().as_millis() as u64;
    let mut client = match opened {
        Ok(client) => client,
        Err(error) => {
            report.failed = Some(match error.kind {
                ErrorKind::Other | ErrorKind::Timeout | ErrorKind::Unavailable => error.message,
                kind => kind.key().into(),
            });
            return report;
        }
    };
    advertised(&mut report, &client);
    client.stop().await;
    if prompt {
        let prompt_timeout = Duration::from_secs(config.scheduler.prompt_timeout_secs.min(300));
        report.turn = Some(turn(&launch, prompt_timeout.max(timeout), &root).await);
    }
    report.findings = findings(&report, agent);
    report
}

/// Checks the named agents (every enabled one when none is named), a few at a time, and keeps
/// each report that read anything.
pub async fn run(config: &Config, data: &Path, only: &[String], prompt: bool) -> Vec<Report> {
    use futures::StreamExt;
    let agents: Vec<&AgentConfig> = config
        .agents
        .iter()
        .filter(|a| {
            if only.is_empty() {
                a.enabled
                    && crate::discovery::inspect(a, &config.discovery, data).status
                        != "not_installed"
            } else {
                only.contains(&a.id)
            }
        })
        .collect();
    let mut reports: Vec<Report> = futures::stream::iter(
        agents
            .into_iter()
            .map(|agent| check(config, data, agent, prompt)),
    )
    .buffer_unordered(4)
    .collect()
    .await;
    reports.sort_by(|a, b| a.agent.cmp(&b.agent));
    for report in &reports {
        if report.failed.is_none()
            && let Err(error) = keep(data, report)
        {
            tracing::debug!(%error, agent = %report.agent, "check not kept");
        }
    }
    reports
}

/// A report as lines for a terminal.
pub fn render(report: &Report) -> String {
    let mut out = String::new();
    let title = match (&report.name, &report.version) {
        (Some(name), Some(version)) => format!("{} — {name} {version}", report.agent),
        (Some(name), None) => format!("{} — {name}", report.agent),
        _ => report.agent.clone(),
    };
    out.push_str(&title);
    out.push('\n');
    if report.needs_login() {
        out.push_str(&format!(
            "  Sign in with `orochi login {}` or `/login {}` in Orochi.\n",
            report.agent, report.agent
        ));
    }
    if let Some(failed) = &report.failed {
        out.push_str(&format!("  could not be asked: {failed}\n"));
        return out;
    }
    out.push_str(&format!(
        "  opened a session in {} ms{}\n",
        report.start_ms,
        match &report.harness {
            Some(harness) => format!("; described by harnesses/{harness}.toml"),
            None => "; no descriptor (ACP only)".into(),
        }
    ));
    if let Some(turn) = &report.turn {
        let usage = match turn.usage.total() {
            Some(total) => format!(
                "{total} tokens in {} report{}",
                turn.usage.requests.unwrap_or(0),
                if turn.usage.requests == Some(1) {
                    ""
                } else {
                    "s"
                }
            ),
            None => "no usage".into(),
        };
        out.push_str(&format!(
            "  one question: {} in {} ms{}, {usage}\n",
            if turn.replied {
                "answered"
            } else {
                "not answered"
            },
            turn.total_ms,
            turn.first_reply_ms
                .map(|ms| format!(" (first words at {ms} ms)"))
                .unwrap_or_default(),
        ));
    }
    for finding in &report.findings {
        out.push_str(&format!("  {} {}\n", finding.level.mark(), finding.what));
    }
    out
}
