//! Foreground sign-in stays inside the agent. Only the pending agent IDs and
//! their observation times are stored. Matching native profiles sign in once.
mod acp;
pub(crate) use acp::safe_program;

use crate::{
    config::{AgentConfig, Config},
    discovery, harness,
    harness::name_of as basename,
    storage::Store,
    types::Provider,
};
use agent_client_protocol::schema::v1::AuthenticateRequest;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    io::IsTerminal,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Only the scheduler can attach a sign-in request to a seat. Keep the conversation
/// association in activity, separate from the account list in telemetry. No CLI
/// command, URL, or provider diagnostic becomes part of this message.
#[derive(serde::Deserialize, Serialize)]
pub struct Notice {
    pub agent: String,
    pub observed_at: i64,
}

impl Notice {
    pub const KEY: &'static str = "login_request";

    /// Check both in the window and after the terminal has taken the login lock.
    pub fn pending_agent<'a>(
        &self,
        config: &'a Config,
        pending: &BTreeMap<String, i64>,
    ) -> Option<&'a AgentConfig> {
        if self.observed_at <= 0 || pending.get(&self.agent) != Some(&self.observed_at) {
            return None;
        }
        config
            .agents
            .iter()
            .find(|a| a.enabled && a.id == self.agent)
    }

    pub(crate) fn record(
        seat: Option<&crate::activity::SeatRef>,
        agent: &str,
        observed_at: Option<i64>,
    ) {
        let (Some(seat), Some(observed_at)) = (seat, observed_at) else {
            return;
        };
        let notice = Self {
            agent: agent.to_owned(),
            observed_at,
        };
        if let Err(error) = notice.write(seat) {
            // A recording failure must not change the interruption or prevent /login.
            tracing::warn!(%error, "could not record sign-in notice");
        }
    }

    fn write(&self, seat: &crate::activity::SeatRef) -> Result<()> {
        let db = seat.store.lock().expect("activity store");
        let tx = db.connection().unchecked_transaction()?;
        let id = db.item(
            &seat.thread,
            &seat.turn,
            None,
            crate::activity::ItemKind::Note,
            None,
            Some(Self::KEY),
            "Sign-in required.",
            Some(&serde_json::to_string(self)?),
        )?;
        db.item_seat(id, &seat.seat)?;
        tx.commit()?;
        Ok(())
    }
}

/// Some ACP servers require a method selection on *every connection*, even
/// after their official login succeeded. Only a trusted descriptor may opt
/// into this. No terminal methods, token values or interactive prompts here.
pub(crate) fn stored(
    agent: &AgentConfig,
    methods: &serde_json::Value,
) -> Option<AuthenticateRequest> {
    let offered = methods.as_array().filter(|list| !list.is_empty())?;
    let descriptor = harness::of(agent)?;
    let stored = descriptor.signin.acp.iter().find(|stored| {
        let available = stored.requires_env.as_ref().is_none_or(|var| {
            agent.env.get(var).map_or_else(
                || !agent.sandboxed && std::env::var_os(var).is_some_and(|v| !v.is_empty()),
                |v| !v.is_empty(),
            )
        });
        available
            && offered.iter().any(|m| {
                m["id"] == stored.method && m.get("type").is_none_or(|kind| kind == "agent")
            })
    })?;
    let mut request = AuthenticateRequest::new(stored.method.clone());
    if stored.headless {
        request.meta = Some(serde_json::Map::from_iter([(
            "headless".to_owned(),
            true.into(),
        )]));
    }
    Some(request)
}

// Only credential locations apply to a native login. Other agent environment
// variables can contain secrets or launch hooks.
const DIRECTORIES: &[&str] = &[
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "OPENCODE_CONFIG_DIR",
    "GEMINI_CLI_HOME",
    "COPILOT_HOME",
    "KIMI_SHARE_DIR",
    "GROK_HOME",
    "HERMES_HOME",
    "OPENCLAW_HOME",
    "OPENCLAW_STATE_DIR",
    "OPENCLAW_CONFIG_PATH",
    "CURSOR_CONFIG_DIR",
    "GOOSE_PATH_ROOT",
    "VIBE_HOME",
    "PI_CODING_AGENT_DIR",
];
const FAST_AGENT: &str = "fast-agent auth provider login";

#[derive(Serialize)]
pub struct Request {
    pub agents: Vec<String>,
    pub command: Option<String>,
    #[serde(skip)]
    source: AgentConfig,
    #[serde(skip)]
    locations: BTreeMap<String, String>,
    #[serde(skip)]
    program: Option<PathBuf>,
}

// CLI names for agents installed separately or via the ACP registry. Prefer
// the harness's own recipe. A registered ID is not a shell command.
fn recipe(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" | "amp-acp" => "amp login",
        "ante" => "ante auth login",
        "auggie" => "auggie auth login",
        "autohand" => "autohand",
        "bob" => "bob",
        "cline" => "cline auth",
        "codebuddy" | "codebuddy-code" => "codebuddy",
        "command-code" => "command-code login",
        "copilot" | "github-copilot-cli" => "copilot login",
        "cortex" | "cortex-code" => "cortex auth login",
        "devin" => "devin auth login",
        "dexto" => "dexto login",
        "dim" | "dimcode" => "dim auth login",
        "dirac" | "dirac-cli" => "dirac auth",
        "droid" | "factory-droid" => "droid",
        "fast-agent" | "fast-agent-acp" => FAST_AGENT,
        "glab" | "gitlab-duo" => "glab auth login",
        "goose" => "goose configure",
        "hermes" => "hermes auth",
        "junie" => "junie",
        "junior" => "junior acp setup",
        "kilo" => "kilo account login",
        "kimchi" => "kimchi",
        "kimi" | "kimi-code" => "kimi login",
        "kiro-cli" | "kiro" => "kiro-cli login",
        "mcode" | "minimax-code" => "mcode login",
        "mercury" => "mercury acp --login",
        "mimo" => "mimo auth login",
        "muse" | "muse-code" => "muse login",
        "openclaw" => "openclaw models auth add",
        "openhands" => "openhands login",
        "palgu-agent" => "palgu-agent acp login",
        "pi" | "pi-acp" => "pi",
        "pool" | "poolside" => "pool login",
        "qodercli" | "qoder" => "qodercli login",
        "qwen" | "qwen-code" => "qwen",
        "tfa-cli" => "tfa-cli login",
        "traecli" => "traecli login",
        "vibe" | "vibe-acp" | "mistral-vibe" => "vibe --setup",
        "vtcode" => "vtcode",
        "wstack" | "wrongstack" => "wstack auth",
        // Older locally adopted descriptors may predate the bundled recipes.
        "grok" | "grok-build" => "grok login",
        "cursor-agent" => "cursor-agent login",
        _ => return None,
    })
}

fn executable(agent: &AgentConfig) -> &str {
    basename(&agent.command)
}

pub(crate) fn descriptor_command(h: &harness::Harness, line: &str) -> Option<String> {
    let native = h.native.as_ref().map_or(&h.command, |n| &n.command);
    let words: Vec<_> = line.split_ascii_whitespace().collect();
    let name = *words.first()?;
    (words.len() <= 33
        && (name == basename(native) || h.aliases.iter().any(|alias| alias == name))
        && acp::direct_command(native)
        && acp::direct_command(name)
        && words.iter().all(|s| {
            acp::sign_in_arg(s)
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        }))
    .then(|| words.join(" "))
}

/// A descriptor may name its own CLI with plain arguments. Never interpret
/// a provider error or an agent's response as a login command.
pub(crate) fn command(agent: &AgentConfig) -> Option<String> {
    let descriptor = harness::of(agent);
    if matches!(
        executable(agent),
        "claude" | "claude-agent-acp" | "claude-acp"
    ) || descriptor.as_ref().is_some_and(|h| h.id == "claude")
    {
        return Some("claude auth login".into());
    }
    // Never detect a CLI solely by the generic name 'agent'. An explicit
    // Cursor configuration can use its other official executable name.
    if executable(agent) == "agent"
        && (agent.id == "cursor" || agent.harness.as_deref() == Some("cursor"))
    {
        return Some("agent login".into());
    }
    if let Some(h) = descriptor.as_ref()
        && let Some(line) = h.signin.login.as_deref()
    {
        return descriptor_command(h, line);
    }
    if let Some(h) = descriptor.as_ref()
        && let Some(primary) = harness::detect::primary_for_alias(&h.id, executable(agent))
        && let Some(line) = recipe(primary)
        && line.split_ascii_whitespace().next() == Some(primary)
    {
        return Some(line.replacen(primary, executable(agent), 1));
    }
    let line = recipe(executable(agent)).or_else(|| {
        let h = descriptor.as_ref()?;
        recipe(&h.registry.as_ref()?.id)
    })?;
    if line == FAST_AGENT {
        match agent.provider.as_str() {
            "xai" | "grok" => return Some(format!("{line} xai")),
            "codex" => return Some(format!("{line} codex")),
            "copilot" => return Some(format!("{line} copilot")),
            _ => {}
        }
    }
    Some(line.to_owned())
}

/// A local account name from the composer or the terminal. Resolve it using
/// the same rules before opening Terminal and inside the foreground command.
pub fn target(config: &Config, id: &str) -> Result<AgentConfig> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "invalid agent name"
    );
    if let Some(agent) = config.agents.iter().find(|a| a.id == id) {
        return Ok(agent.clone());
    }
    // An explicitly requested native login can precede enabling the agent.
    // It never adds the agent to routing or downloads an adapter.
    let id = if id == "grock" {
        "grok"
    } else {
        harness::registry::local_id(id)
    };
    if let Some(agent) = config
        .agents
        .iter()
        .find(|a| harness::registry::local_id(&a.id) == id)
    {
        return Ok(agent.clone());
    }
    let known = harness::known();
    if let Some(h) = known.get(id).or_else(|| known.by_command(id)) {
        return Ok(config
            .agents
            .iter()
            .find(|a| a.id == h.id)
            .cloned()
            .unwrap_or_else(|| h.agent()));
    }
    let name = recipe(id)
        .and_then(|line| line.split_ascii_whitespace().next())
        .with_context(|| format!("no such agent: {id}"))?;
    Ok(AgentConfig::preset(
        id,
        Provider::new(name).context("invalid CLI name")?,
        name,
        &[],
    ))
}

impl Request {
    fn new(config: &Config, data: &Path, agent: &AgentConfig) -> Self {
        let mut command = command(agent);
        let mut locations: BTreeMap<_, _> = agent
            .env
            .iter()
            .filter(|(key, _)| DIRECTORIES.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if command.as_deref() == Some("mcode login")
            && let Some(profile) = agent
                .args
                .iter()
                .enumerate()
                .find_map(|(i, arg)| {
                    if arg == "--profile" {
                        agent.args.get(i + 1).map(String::as_str)
                    } else {
                        arg.strip_prefix("--profile=")
                    }
                })
                .or_else(|| agent.env.get("MINIMAX_PROFILE").map(String::as_str))
        {
            locations.insert("MINIMAX_PROFILE".to_owned(), profile.to_owned());
        }
        let program = command.as_deref().and_then(|line| {
            let name = line.split_ascii_whitespace().next()?;
            let path = discovery::effective_path(agent, data);
            // inspect().executable can be the ACP bridge even for an agent
            // configured using the absolute path of its native CLI.
            if let Some(native) = harness::of(agent).and_then(|h| h.native.clone())
                && basename(&native.command) == name
            {
                let cli = native
                    .env
                    .as_ref()
                    .and_then(|key| agent.env.get(key))
                    .unwrap_or(if name == executable(agent) {
                        &agent.command
                    } else {
                        &native.command
                    });
                return discovery::find_in(cli, &path);
            }
            if name == executable(agent) {
                // Includes standalone CLIs in Orochi's versioned cache.
                return discovery::inspect(agent, &config.discovery, data).executable;
            }
            discovery::find_in(name, &path)
        });
        // A separately installed bridge (e.g. vibe-acp) may be present
        // without a global copy of its CLI. Ask that agent for its methods.
        // A native-only descriptor such as Claude always stays on its CLI.
        if program.is_none()
            && command.is_some()
            && command.as_deref() != Some("claude auth login")
            && harness::of(agent).is_none_or(|h| h.signin.login.is_none() && h.native.is_none())
            && discovery::inspect(agent, &config.discovery, data)
                .launch
                .is_some()
        {
            command = None;
        }
        Self {
            agents: vec![agent.id.clone()],
            command,
            source: agent.clone(),
            locations,
            program,
        }
    }

    fn shared(&self, other: &Self) -> bool {
        if self.command.is_none() {
            // Custom ACP agents can put an account or an endpoint in any
            // argument or environment variable. Only merge exact launches.
            return other.command.is_none()
                && self.source.command == other.source.command
                && self.source.args == other.source.args
                && self.source.env == other.source.env
                && self.source.provider == other.source.provider
                && self.source.harness == other.source.harness;
        }
        self.command == other.command
            && self.program == other.program
            && self.locations == other.locations
    }
}

/// The same selection is understood by the terminal, desktop and CLI.
/// An explicit batch must be valid in full before starting the first CLI.
#[derive(Default)]
pub enum Selection {
    #[default]
    Pending,
    /// A member's sign-in button. Unlike a named /login this must never force
    /// renewal of a session that someone has already repaired.
    PendingOne(Notice),
    Installed,
    Named(Vec<String>),
}

impl Selection {
    pub fn parse(input: &str) -> Self {
        match input.trim() {
            "" => Self::Pending,
            "--all" => Self::Installed,
            names => Self::Named(names.split_ascii_whitespace().map(str::to_owned).collect()),
        }
    }
}

/// Without a target, act only on actual authentication failures. On an
/// explicit login, also clear matching pending profiles on success.
pub fn plan(config: &Config, store: &Store, selection: &Selection) -> Result<Vec<Request>> {
    plan_from(
        config,
        store.data_dir(),
        selection,
        &store.login_requests()?,
    )
}

/// Resolve profiles against one snapshot. A desktop view must use the same
/// observations both to group the accounts and to identify their notices.
pub fn plan_from(
    config: &Config,
    data: &Path,
    selection: &Selection,
    pending: &BTreeMap<String, i64>,
) -> Result<Vec<Request>> {
    let mut requests: Vec<Request> = Vec::new();
    let mut add = |agent: &AgentConfig, include: bool, installed: bool| {
        let request = Request::new(config, data, agent);
        if let Some(shared) = requests.iter_mut().find(|entry| entry.shared(&request)) {
            if !shared.agents.contains(&agent.id) {
                shared.agents.push(agent.id.clone());
            }
        } else if include || (installed && request.program.is_some()) {
            requests.push(request);
        }
    };
    match selection {
        Selection::Named(ids) => {
            for id in ids {
                add(&target(config, id)?, true, false);
            }
        }
        Selection::PendingOne(notice) => {
            let Some(agent) = notice.pending_agent(config, pending) else {
                return Ok(vec![]);
            };
            // Use the member's own profile as the source. Only exact matches
            // can join it when we check for shared credentials below.
            add(agent, true, false);
        }
        _ => {}
    }
    for agent in &config.agents {
        let waiting = agent.enabled && pending.contains_key(&agent.id);
        if waiting || matches!(selection, Selection::Installed) {
            // Do not start arbitrary servers just to find out if they might
            // support OAuth. Only pending or explicitly chosen ACP launches run.
            add(
                agent,
                waiting && matches!(selection, Selection::Pending | Selection::Installed),
                matches!(selection, Selection::Installed),
            );
        }
    }
    Ok(requests)
}

#[derive(Debug, thiserror::Error)]
#[error("sign-in cancelled")]
struct Cancelled;

fn finished(status: std::process::ExitStatus) -> Result<()> {
    if status.code().is_none() || status.code() == Some(130) {
        return Err(Cancelled.into());
    }
    ensure!(status.success(), "sign-in command failed");
    Ok(())
}

async fn native(request: &Request, line: &str, data: &Path) -> Result<()> {
    let mut words = line.split_ascii_whitespace();
    let name = words.next().context("empty sign-in command")?;
    let program = request
        .program
        .as_ref()
        .with_context(|| format!("{name} is not installed"))?;
    for (key, value) in &request.locations {
        if key == "MINIMAX_PROFILE" {
            ensure!(
                !value.is_empty()
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "invalid MiniMax profile"
            );
        } else {
            ensure!(
                Path::new(value).is_absolute(),
                "use absolute paths for sign-in directories"
            );
        }
    }
    let mut child = tokio::process::Command::new(program);
    child
        .args(words)
        .env("PATH", discovery::effective_path(&request.source, data))
        .envs(&request.locations);
    if line == FAST_AGENT {
        eprintln!("Choose the fast-agent provider · 1. xAI Grok  2. GitHub Copilot  3. Codex");
        let mut selection = String::new();
        std::io::stdin().read_line(&mut selection)?;
        child.arg(match selection.trim() {
            "1" | "xai" => "xai",
            "2" | "copilot" => "copilot",
            "3" | "codex" => "codex",
            _ => return Err(Cancelled.into()),
        });
    }
    // Avoid loading project-local hooks or instructions. No pipes, logging
    // of CLI streams, OAuth callback, credential parsing or token exchange.
    let scratch = tempfile::tempdir()?;
    let status = child
        .current_dir(scratch.path())
        .kill_on_drop(true)
        .status()
        .await
        .with_context(|| format!("could not start {name}"))?;
    finished(status)
}

pub(crate) async fn run(config: &Config, store: &Store, selection: &Selection) -> Result<()> {
    // Two windows may be looking at the same pending request. Own it until
    // the CLI exits. Closing the terminal also releases this advisory lock.
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.data_dir().join("login.lock"))?;
    lock.try_lock()
        .context("another sign-in is already open in Terminal")?;
    let requests = plan(config, store, selection)?;
    if requests.is_empty() {
        eprintln!("No pending sign-ins. Use /login <agent> or orochi login <agent> to choose one.");
        return Ok(());
    }
    ensure!(
        std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
            && std::io::stderr().is_terminal(),
        "sign-in requires a terminal · run orochi login there"
    );
    let mut unfinished = Vec::new();
    for request in requests {
        let names = request.agents.join(", ");
        let started = timestamp();
        let result = if let Some(line) = request.command.as_deref() {
            eprintln!("{names} · {line}");
            let action = match line {
                "droid" | "autohand" | "codebuddy" | "pi" | "kimchi" => Some("/login"),
                "qwen" | "gemini" | "vtcode" => Some("/auth"),
                _ => None,
            };
            if let Some(action) = action {
                eprintln!("If needed, enter {action} in this CLI. Exit it once signed in.");
            }
            native(&request, line, store.data_dir()).await
        } else {
            acp::run(
                config,
                &request.source,
                store.data_dir(),
                matches!(selection, Selection::Pending | Selection::PendingOne(_)),
            )
            .await
        };
        if let Err(error) = result {
            eprintln!("{names} · {error}");
            unfinished.push(names);
            if error.is::<Cancelled>() {
                break;
            }
            continue;
        }
        for id in &request.agents {
            store.signed_in(id, started)?;
        }
        eprintln!("{names} · the sign-in command finished. Continue when ready.");
    }
    ensure!(
        unfinished.is_empty(),
        "sign-in unfinished for {}",
        unfinished.join(", ")
    );
    Ok(())
}
