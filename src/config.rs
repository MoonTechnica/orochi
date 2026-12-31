use crate::types::Provider;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Plugin and project manifests are scanned while choosing a route. A special
/// file or a growing export in place of a manifest must not stall every turn.
pub(crate) fn read_manifest(path: &Path) -> Result<String> {
    use std::io::Read;
    const LIMIT: u64 = 8 * 1024 * 1024;
    let metadata = path.metadata()?;
    ensure!(metadata.is_file(), "expected a regular manifest file");
    ensure!(metadata.len() <= LIMIT, "manifest exceeds 8 MiB");
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= LIMIT, "manifest exceeds 8 MiB");
    Ok(text)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub agents: Vec<AgentConfig>,
    pub discovery: DiscoveryConfig,
    pub scheduler: SchedulerConfig,
    pub evaluator: EvaluatorConfig,
    pub router: Option<RouterConfig>,
    pub classifier: ClassifierConfig,
    pub research: ResearchConfig,
    pub decision: DecisionConfig,
    pub roles: RolesConfig,
    pub manager: ManagerConfig,
    pub org: OrgConfig,
    pub workspaces: WorkspacesConfig,
    pub memory: MemoryConfig,
    pub learning: LearningConfig,
    pub frontier: Option<RouterConfig>,
    pub council: CouncilConfig,
    pub quota: QuotaConfig,
    pub mailbox: MailboxConfig,
    pub mcp: McpConfig,
    pub activity: ActivityConfig,
    pub console: ConsoleConfig,
    pub sandbox: SandboxConfig,
    pub browser: BrowserConfig,
    pub simulator: SimulatorConfig,
    pub android: AndroidConfig,
    pub routines: RoutinesConfig,
    pub residents: ResidentsConfig,
    pub notify: NotifyConfig,
    pub resources: ResourcesConfig,
    pub extensions: ExtensionsConfig,
    /// Local, deterministic choices when a profile has not specified the behavior.
    pub adaptive: AdaptiveConfig,
    /// Execution policy, in declaration order. Only the user's configuration supplies these.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<crate::profiles::Profile>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            // The presets are the harnesses marked so (`harnesses/*.toml`), and what each
            // can do is read from the CLI it drives, never assumed: a capability nobody
            // claims is not a capability anybody is excluded over.
            agents: crate::harness::known().presets(),
            discovery: DiscoveryConfig::default(),
            scheduler: SchedulerConfig::default(),
            evaluator: EvaluatorConfig::default(),
            router: None,
            classifier: ClassifierConfig::default(),
            research: ResearchConfig::default(),
            decision: DecisionConfig::default(),
            roles: RolesConfig::default(),
            manager: ManagerConfig::default(),
            org: OrgConfig::default(),
            workspaces: WorkspacesConfig::default(),
            memory: MemoryConfig::default(),
            learning: LearningConfig::default(),
            frontier: None,
            council: CouncilConfig::default(),
            quota: QuotaConfig::default(),
            mailbox: MailboxConfig::default(),
            mcp: McpConfig::default(),
            activity: ActivityConfig::default(),
            console: ConsoleConfig::default(),
            sandbox: SandboxConfig::default(),
            browser: BrowserConfig::default(),
            simulator: SimulatorConfig::default(),
            android: AndroidConfig::default(),
            routines: RoutinesConfig::default(),
            residents: ResidentsConfig::default(),
            notify: NotifyConfig::default(),
            resources: ResourcesConfig::default(),
            extensions: ExtensionsConfig::default(),
            adaptive: AdaptiveConfig::default(),
            profiles: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AdaptiveConfig {
    /// Zero restores the unranked list up to extensions.note_chars.
    pub skill_limit: usize,
    pub project_skills: bool,
    /// Rebuild a development team for each substantive project request.
    pub project_team: bool,
    pub mcp: bool,
    pub instructions: bool,
    pub hooks: bool,
    pub outcomes: bool,
}
impl Default for AdaptiveConfig {
    fn default() -> Self {
        Self {
            skill_limit: 6,
            project_skills: true,
            project_team: true,
            mcp: true,
            instructions: true,
            hooks: true,
            outcomes: true,
        }
    }
}

/// Skills and plugins: Orochi's, and what the agent CLIs on this machine already have, given to
/// every agent Orochi starts whichever CLI it is (`plugins.rs`, `skills.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExtensionsConfig {
    /// Also use the skills and plugins installed for the CLIs here (`~/.claude`, `~/.codex`,
    /// `~/.agents`), for every agent. On: the user's decision (2026-12-11), everything found is used.
    pub machine: bool,
    /// What is turned off, by id: `plugin:<id>` or `skill:<id>`.
    pub disabled: Vec<String>,
    /// How long the list of skills that opens a fresh session may be, in characters.
    pub note_chars: usize,
}
impl Default for ExtensionsConfig {
    fn default() -> Self {
        Self {
            machine: true,
            disabled: vec![],
            note_chars: 12_000,
        }
    }
}
impl ExtensionsConfig {
    pub fn enabled(&self, id: &str) -> bool {
        !self.disabled.iter().any(|d| d == id)
    }
    pub fn set(&mut self, id: &str, on: bool) {
        self.disabled.retain(|d| d != id);
        if !on {
            self.disabled.push(id.to_owned());
            self.disabled.sort();
        }
    }
}

/// MCP servers every agent session is given, beside Orochi's own mailbox server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpConfig {
    pub servers: Vec<McpServerConfig>,
    /// Also give them the servers the target repository names in its own `.mcp.json`, the way
    /// the CLIs themselves read it. On: a repository that ships one ships it for the agent
    /// working there. It is the one thing Orochi takes from the repository, so every entry
    /// still passes `mcp::check`, the console asks before using one, and a run nobody can be
    /// asked in says which servers came from it.
    pub trust_repository: bool,
    /// Use every repository's servers without asking: Claude Code's
    /// `enableAllProjectMcpServers`, for every project at once.
    pub enable_all_repository_servers: bool,
    /// Keep remote servers' OAuth tokens in the macOS keychain, as Claude Code keeps its own.
    /// Off, or on any other system, they are a `0600` file beside Orochi's data.
    pub keychain: bool,
    /// Sign in to a remote server when a turn first needs it, rather than only on `/mcp login`.
    pub sign_in: bool,
    /// The servers enabled plugins bring, as (plugin id, server): read from the plugins at
    /// start (`plugins::apply`), never written to the file.
    #[serde(skip)]
    pub plugins: Vec<(String, McpServerConfig)>,
}
impl Default for McpConfig {
    fn default() -> Self {
        Self {
            plugins: vec![],
            servers: vec![],
            trust_repository: true,
            enable_all_repository_servers: false,
            keychain: true,
            sign_in: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
    Sse,
}

/// One MCP server, in the shape `.mcp.json` already uses: a command, or a URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServerConfig {
    pub name: String,
    #[serde(rename = "type")]
    pub transport: McpTransport,
    /// stdio: the executable, absolute or a bare name on PATH.
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// http/sse: the endpoint, and the headers each request to it carries.
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// http/sse: the OAuth client this machine was given by hand, for a server that registers
    /// none on the spot. Empty asks the server to register one (`orochi mcp login`).
    pub oauth_client_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LearningStrategy {
    Static,
    Ewma,
    Bandit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LearningConfig {
    pub strategy: LearningStrategy,
    pub alpha: f64,
    pub prior_weight: f64,
    pub exploration: f64,
    pub max_cost_ratio: f64,
    /// Weight of the same arm's evidence from other task contexts (0 disables pooling).
    pub pooling: f64,
    /// Weight of other models of the same provider and tier on the same kind of work, so
    /// evidence survives a model being replaced (0 disables it). Off until a benchmark replay
    /// shows it helps.
    pub tier_pooling: f64,
}
impl Default for LearningConfig {
    fn default() -> Self {
        Self {
            strategy: LearningStrategy::Ewma,
            alpha: 0.1,
            prior_weight: 16.0,
            exploration: 0.1,
            max_cost_ratio: 1.25,
            pooling: 0.0,
            tier_pooling: 0.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CouncilConfig {
    pub enabled: bool,
    /// Explicit, tool-free OpenAI-compatible advisers. Replies contain candidate IDs only.
    pub members: Vec<RouterConfig>,
}

/// The conversation store a desktop client reads: what was asked, answered, changed and said
/// between agents. It is the one place Orochi keeps the user's own text, so it is also the one
/// place the user can bound or switch off.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActivityConfig {
    /// `false` keeps nothing: no `activity.sqlite3`, the console behaves as it did before one
    /// existed, and a client sees only telemetry and live peers.
    pub enabled: bool,
    /// Threads untouched for this long are deleted, pinned ones excepted. `0` keeps them
    /// until they are deleted by hand.
    pub retention_days: i64,
    /// Reasoning is the bulkiest thing an agent streams and the least often read back.
    pub thinking: bool,
    /// A headless host exits after this long with nothing queued; the next message starts
    /// another.
    pub host_idle_secs: u64,
}
impl Default for ActivityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            retention_days: 30,
            thinking: true,
            host_idle_secs: 600,
        }
    }
}

/// Per-project Linux sandboxes (`sandbox.rs`, `docs/sandbox-design.md`): one Incus instance per
/// project, reached through a Lima VM on macOS or through an `incus` client anywhere else.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxConfig {
    /// How Orochi reaches Incus: `lima` runs `incus` inside the Lima instance below over
    /// `limactl shell`; `incus` runs an `incus` client on this machine (Linux, or a remote).
    pub client: SandboxClient,
    /// The `incus` executable for `client = "incus"`, absolute or a bare name on PATH.
    pub incus: String,
    /// An Incus remote to prefix instance names with (`client = "incus"`); empty is local.
    pub remote: String,
    pub limactl: String,
    pub lima_instance: String,
    /// Where Lima keeps its VMs, and with them every sandbox's disk (`LIMA_HOME`). Unset,
    /// Lima's own `~/.lima`. A VM made under one place is not seen from another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lima_home: Option<PathBuf>,
    /// The Incus project every sandbox lives in, so `incus list` elsewhere is not cluttered.
    pub project: String,
    /// The host VM (Lima), applied when `orochi sandbox up` creates it.
    pub cpus: u32,
    pub memory_gib: u32,
    pub disk_gib: u32,
    /// Directories of this machine the VM mounts at the same path. Empty: the home directory.
    /// A project must live under one of them.
    pub mounts: Vec<PathBuf>,
    /// The ZFS pool (a sparse file inside the VM) every sandbox's volumes are clones in.
    pub pool_gib: u32,
    /// The bridge sandboxes sit on, inside the VM.
    pub subnet: String,
    /// The gateway's port on this machine: `http://<port>-<project>.localhost:<gateway_port>`.
    pub gateway_port: u16,
    /// Ports on this machine's loopback that `localhost` inside every sandbox reaches too: a
    /// local model server (Ollama 11434, LM Studio 1234) an agent is configured for.
    pub host_ports: Vec<u16>,
    /// Per sandbox.
    pub limits_cpu: u32,
    pub limits_memory_gib: u32,
    /// Each sandbox's disk, Docker's data included.
    pub quota_gib: u32,
    /// The mode `orochi sandbox create` gives a project unless told otherwise.
    pub default_mode: crate::sandbox::Mode,
    pub default_docker: bool,
    /// Directories kept inside the sandbox rather than written through to this machine.
    pub shadow: Vec<String>,
    /// `create` refuses with less than this much free on the disk the VM lives on.
    pub min_free_gib: u64,
    /// `orochi sandbox gc` stops a sandbox nobody has used for this long.
    pub idle_stop_minutes: u64,
    /// The VM powers itself off after this long with nothing running inside and nothing
    /// connected from here; Orochi starts it again when it is needed. 0 keeps it running.
    pub vm_idle_minutes: u64,
    /// This run's `--sandbox`, overriding the project's mode; never read from a file.
    #[serde(skip)]
    pub force: Option<crate::sandbox::Mode>,
    /// Runtime-only conversation sandbox scope.
    #[serde(skip)]
    pub session_root: Option<PathBuf>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxClient {
    Lima,
    Incus,
}
impl SandboxConfig {
    /// `LIMA_HOME` for every `limactl` Orochi runs, where one is set: Lima reads its VMs from
    /// there, so a command without it would not find the VM.
    pub fn lima_env(&self) -> Option<(&'static str, &Path)> {
        self.lima_home.as_deref().map(|home| ("LIMA_HOME", home))
    }
    /// The disk Lima's VMs live on, for the free-space checks before one is made or grown.
    pub fn lima_disk(&self) -> PathBuf {
        self.lima_home.clone().unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"))
        })
    }
}
impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            client: if cfg!(target_os = "macos") {
                SandboxClient::Lima
            } else {
                SandboxClient::Incus
            },
            incus: "incus".into(),
            remote: String::new(),
            limactl: "limactl".into(),
            lima_instance: "sbx-host".into(),
            lima_home: None,
            project: "sbx".into(),
            cpus: 6,
            memory_gib: 8,
            disk_gib: 100,
            mounts: vec![],
            pool_gib: 60,
            subnet: "10.203.0.1/24".into(),
            gateway_port: 1355,
            host_ports: vec![11434, 1234],
            limits_cpu: 4,
            limits_memory_gib: 6,
            quota_gib: 30,
            default_mode: crate::sandbox::Mode::Host,
            default_docker: true,
            shadow: ["node_modules", ".next", ".turbo", "target", ".venv", "dist"]
                .map(String::from)
                .to_vec(),
            min_free_gib: 10,
            idle_stop_minutes: 30,
            vm_idle_minutes: 30,
            force: None,
            session_root: None,
        }
    }
}

/// Worktrees for the helpers a lead starts (`workspaces.rs`): the default for a conversation,
/// which `/worktrees on|off` changes for one conversation, and what becomes of a worktree the
/// lead closes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspacesConfig {
    /// A writing helper gets a worktree of its own. Off, a lead's request for one is refused
    /// and it does the work itself in the user's tree.
    pub enabled: bool,
    /// What `finish_workspace` does when the lead does not say: `merge` into the user's tree,
    /// or `pr` on a pushed branch.
    pub finish: String,
    /// What a pull request's branch is named after, followed by the helper's name.
    pub branch_prefix: String,
    /// Where helpers' worktrees go, as a template (`workspaces::sessions_dir`): `{repository}`
    /// is the repository's path, `{name}` its folder name, `{hash}` a short digest of its path.
    /// A template naming none of them gets `{name}-{hash}` appended, so two repositories never
    /// share a folder. Unset, `{repository}/.orochi/sessions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}
impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            finish: "merge".into(),
            branch_prefix: "orochi/".into(),
            root: None,
        }
    }
}

/// The interactive console.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConsoleConfig {
    /// Inside a terminal that shows what each pane is doing (Orca), report Orochi's own state
    /// and seats to it (`pane.rs`). Nothing is written anywhere else.
    pub host_status: bool,
}
impl Default for ConsoleConfig {
    fn default() -> Self {
        Self { host_status: true }
    }
}

/// A browser the person and the agents share (`docs/conversation-tabs-design.md` §3.5).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrowserConfig {
    /// Offers every agent session the `browser_*` tools, and says so in its prompt, when a
    /// Chrome or Chromium is on this machine. The browser itself starts the first time a tool
    /// is used and stops when it has been idle.
    pub enabled: bool,
    /// Empty: an agent may navigate to any web address. Otherwise only to these hosts: exact
    /// names, or `*.example.com` for its subdomains.
    pub allow: Vec<String>,
    /// Hosts it may not, whatever `allow` says.
    pub deny: Vec<String>,
    /// The browser is stopped after this many seconds in which no agent used it.
    pub idle_secs: u64,
    /// The Chrome or Chromium to run, when not the one found on this machine.
    pub chrome: Option<std::path::PathBuf>,
    /// Lets an agent run its own script in a page. Off: a script can reach any address,
    /// whatever the host lists above say.
    pub agent_evaluate: bool,
    /// What draws the person's own tab (`docs/servo-browser-design.md`): Chrome, Servo, or
    /// Servo where an `orochi-servo` is found and Chrome otherwise. Agents' tools use Chrome
    /// whatever this says.
    pub engine: BrowserEngine,
    /// The `orochi-servo` to run, when not the one in `<data>/toolchain/servo/current/` or
    /// beside this executable.
    pub servo: Option<std::path::PathBuf>,
    /// Servo engines — the person's tab and every agent's session — keep and share their
    /// sign-ins (cookies), so a login made once, by the person or through a handoff, is not
    /// asked for again. Off: an agent's session starts signed out and ends the same way. A
    /// host still has to be in `allow` before an agent can reach it.
    pub share_logins: bool,
    /// Showing the person's tabs to a phone's browser.
    pub remote: RemoteConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserEngine {
    /// Servo where an `orochi-servo` is found, and Chrome where Servo cannot start or does
    /// not do the thing asked (a folder preview).
    Auto,
    /// Chrome: the one Orochi puts in on a Mac (`browser::chrome`), else one on the machine.
    /// The default on a Mac (the user's word 2026-12-31: Servo drew too many pages wrong).
    Chromium,
    /// Servo only; Chrome is never started. The default where Orochi puts in no Chrome.
    #[serde(rename = "servo-only")]
    Servo,
}
impl Default for BrowserEngine {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Chromium
        } else {
            Self::Servo
        }
    }
}
impl<'de> Deserialize<'de> for BrowserEngine {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        match String::deserialize(from)?.as_str() {
            "auto" => Ok(Self::Auto),
            "chromium" => Ok(Self::Chromium),
            "servo-only" => Ok(Self::Servo),
            // What the window saved into every file while Servo was the default everywhere:
            // not a choice, so it reads as the default of today.
            "servo" => Ok(Self::default()),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["auto", "chromium", "servo-only"],
            )),
        }
    }
}

/// The listener that lets a paired phone see and drive the person's browser tabs
/// (`docs/servo-browser-design.md` §6). Off, and loopback-only, unless the person says
/// otherwise.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteConfig {
    pub enabled: bool,
    /// The address to listen on. Loopback, or an address in Tailscale's `100.64.0.0/10`;
    /// anything else needs `insecure_lan`, since the link is then not encrypted.
    pub bind: String,
    /// `0` picks a free port, which is then written to `<data>/browser/remote.json`.
    pub port: u16,
    pub insecure_lan: bool,
    /// A paired phone is forgotten after this many days without use.
    pub device_days: u32,
}
impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: "127.0.0.1".into(),
            port: 0,
            insecure_lan: false,
            device_days: 30,
        }
    }
}
impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow: vec![],
            deny: vec![],
            idle_secs: 600,
            chrome: None,
            agent_evaluate: false,
            engine: BrowserEngine::default(),
            servo: None,
            share_logins: true,
            remote: RemoteConfig::default(),
        }
    }
}

/// The iOS Simulator the agents can see and drive (`docs/simulator-design.md`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SimulatorConfig {
    /// Offers every agent session the `simulator_*` tools, and says so in its prompt, when
    /// this Mac has Xcode's simulator tools. Nothing is started until a tool is used.
    pub enabled: bool,
    /// May an agent boot a simulator that is shut down. Off: it can only use one the person
    /// started. Erasing or deleting a simulator is never offered.
    pub boot: bool,
    /// An agent that finds the simulator it asked for taken gets one of its own (a copy of it,
    /// or a new one of the same kind), removed when its session ends, instead of an error.
    pub clone_when_busy: bool,
    /// The `xcrun` to run `simctl` through, when not `/usr/bin/xcrun`.
    pub xcrun: Option<std::path::PathBuf>,
    /// The `serve-sim` (a `.js` file run with Node, or an executable) that carries touches and
    /// reads the accessibility tree, when not the one `orochi setup` puts in
    /// `<data>/toolchain/serve-sim/`.
    pub serve_sim: Option<std::path::PathBuf>,
}
impl Default for SimulatorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            boot: true,
            clone_when_busy: true,
            xcrun: None,
            serve_sim: None,
        }
    }
}

/// The Android emulator the agents can see and drive, from the Android SDK on this machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AndroidConfig {
    /// Offers every agent session the `emulator_*` tools, and says so in its prompt, when this
    /// machine has the Android SDK's `adb`. Nothing is started until a tool is used.
    pub enabled: bool,
    /// May an agent start a virtual device that is not running. Off: only one the person
    /// started. Wiping or deleting a virtual device is never offered.
    pub boot: bool,
    /// The `adb` to use, when not the SDK's (`$ANDROID_HOME`, `~/Library/Android/sdk`).
    pub adb: Option<std::path::PathBuf>,
    /// The SDK's `emulator`, when not beside that `adb`'s SDK.
    pub emulator: Option<std::path::PathBuf>,
}
impl Default for AndroidConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            boot: true,
            adb: None,
            emulator: None,
        }
    }
}

/// Messages between agents that separate Orochi processes run in the same repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MailboxConfig {
    pub enabled: bool,
    /// Messages are deleted after this many seconds.
    pub retention_secs: i64,
    pub max_messages_per_hour: u32,
}
impl Default for MailboxConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            retention_secs: 86_400,
            max_messages_per_hour: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuotaConfig {
    pub refresh_before_run: bool,
    pub timeout_secs: u64,
    pub max_age_secs: i64,
    pub probes: Vec<QuotaProbe>,
}
impl Default for QuotaConfig {
    fn default() -> Self {
        Self {
            // On: a run reads what each account has left before it starts, at most once per
            // `max_age_secs` per agent, so the routing and the status row use a current reading.
            refresh_before_run: true,
            timeout_secs: 30,
            max_age_secs: 300,
            probes: vec![],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaProbe {
    pub agent: String,
    /// Native CLI quota source, or command (versioned Orochi JSON contract).
    pub kind: QuotaProbeKind,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaProbeKind {
    CodexAppServer,
    ClaudeUsage,
    AntigravityUsage,
    Command,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    pub id: String,
    pub provider: Provider,
    pub command: String,
    #[serde(default, skip_serializing_if = "crate::harness::AcpVersion::is_v1")]
    pub acp_version: crate::harness::AcpVersion,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Which harness this entry is (`harness.rs`), where its command and id do not say: a
    /// wrapper script around a known CLI, say. What Orochi knows of that harness — how it is
    /// asked a bare question, where its sign-in lives — then applies to this entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// Explicit capabilities absent from ACP's standard schema. An agent may also declare them
    /// itself over the wire (`types::Abilities`); the two are merged, and neither is required
    /// for the agent to be asked (see `scorer::candidates`).
    #[serde(default)]
    pub browser: bool,
    #[serde(default)]
    pub web: bool,
    /// The agent can produce images (not just read them).
    #[serde(default)]
    pub image: bool,
    /// Only consulted as a routing adviser; never discovered or selected to execute tasks.
    #[serde(default)]
    pub routing_only: bool,
    /// The roster: which of this agent's models the scheduler may route to. Each entry is a
    /// model ID as advertised over ACP (case-insensitive, whole), or a glob with `*` for a
    /// family (`claude-opus-*`): never a bare fragment, because Claude advertises `opus` beside
    /// `claude-opus-5`, and a fragment that admits one admits the other. Empty, every model it
    /// advertises. What `orochi roster` and the window write; a model named on the command
    /// line for one run is taken whether it is here or not, being the user's later word.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// What the user wants each model for, in their own words, keyed like `models` (an ID or a
    /// glob; the longest key that matches a model is its note). Shown to the classifier
    /// beside the provider's description of the model, so work that fits goes there sooner;
    /// a tilt, never a gate.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, String>,
    /// Set on a launch Orochi wrapped into a project's sandbox (`sandbox::Placement::launch`),
    /// never read from configuration: stdio servers that name this machine's executables
    /// cannot start inside it.
    #[serde(skip)]
    pub sandboxed: bool,
    /// In a sandbox: files under the home directory this agent keeps its sign-in in, beside
    /// the ones Orochi knows for it (`sandbox::auth::recipe`). Kept in step with this machine.
    #[serde(default)]
    pub sandbox_files: Vec<String>,
    /// In a sandbox: variables this agent reads its credentials or endpoint from, given from
    /// `orochi sandbox secret`, this entry's `env`, or this machine's environment.
    #[serde(default)]
    pub sandbox_env: Vec<String>,
    /// How a session that only answers a question is told to open with nothing but the
    /// question (`discovery::lean`). Unset, what Orochi knows about the command
    /// (`LeanConfig::known`); an empty table asks this agent as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lean: Option<LeanConfig>,
}
/// Whether a roster entry names a model: the whole ID, case-insensitive, or a glob where `*`
/// stands for any run of characters. A bare fragment names nothing on its own — `opus` is a
/// model ID here, not a family — so a family is written as a glob.
pub fn names(entry: &str, model: &str) -> bool {
    let (entry, model) = (entry.trim().to_lowercase(), model.to_lowercase());
    if !entry.contains('*') {
        return entry == model;
    }
    let parts: Vec<&str> = entry.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !model.starts_with(first) || model.len() < first.len() + last.len() || !model.ends_with(last)
    {
        return false;
    }
    let mut rest = &model[first.len()..model.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}
fn yes() -> bool {
    true
}

/// What an agent takes in place of its own system prompt, tools and settings, in its own
/// words — ACP has no field for a system prompt, so there is no other way to say it. `meta`
/// is sent on `session/new` as `_meta`, `{instruction}` in any of its strings standing for the
/// instruction; `env` is set on the launch, `{instruction_file}` standing for a file Orochi
/// writes the instruction to. Any ACP agent whose adapter or CLI reads either can be given
/// its words here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LeanConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}
impl LeanConfig {
    /// What Orochi was read to know, by the command's name (`harness::by_command`). A command
    /// no harness names takes nothing.
    pub fn known(command: &str) -> Self {
        crate::harness::by_command(command)
            .map(|harness| harness.lean.clone())
            .unwrap_or_default()
    }
    pub fn is_empty(&self) -> bool {
        self.meta.is_none() && self.env.is_empty()
    }
}
fn simulator_active() -> bool {
    #[cfg(unix)]
    {
        crate::simulator::active() || crate::emulator::active()
    }
    #[cfg(not(unix))]
    {
        false
    }
}
impl AgentConfig {
    /// What the user said this agent can do, and what Orochi gives every agent it can: its own
    /// browser, wherever the tools reach the agent (not a sandboxed one, not an adviser).
    pub fn abilities(&self) -> crate::types::Abilities {
        crate::types::Abilities {
            browser: self.browser
                || (!self.sandboxed && !self.routing_only && crate::browser::active()),
            web: self.web,
            image: self.image,
            simulator: !self.sandboxed && !self.routing_only && simulator_active(),
        }
    }
    pub fn preset(id: &str, provider: Provider, command: &str, args: &[&str]) -> Self {
        Self {
            id: id.into(),
            provider,
            command: command.into(),
            acp_version: crate::harness::AcpVersion::default(),
            args: args.iter().map(|a| (*a).into()).collect(),
            env: BTreeMap::new(),
            enabled: true,
            harness: None,
            browser: false,
            web: false,
            image: false,
            routing_only: false,
            models: vec![],
            notes: BTreeMap::new(),
            sandboxed: false,
            sandbox_files: vec![],
            sandbox_env: vec![],
            lean: None,
        }
    }
    /// The user's note for a model: the longest note key that names it.
    pub fn note_for(&self, model: &str) -> Option<&str> {
        self.notes
            .iter()
            .filter(|(key, _)| names(key, model))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, note)| note.as_str())
    }
    /// Whether the roster lets this agent run a model it advertised.
    pub fn admits(&self, model: &str) -> bool {
        self.models.is_empty() || self.models.iter().any(|entry| names(entry, model))
    }
    /// How this agent is asked a bare question: what the user wrote, else what Orochi knows
    /// about the command.
    pub fn lean_session(&self) -> LeanConfig {
        self.lean.clone().unwrap_or_else(|| match &self.harness {
            Some(_) => crate::harness::of(self)
                .map(|harness| harness.lean.clone())
                .unwrap_or_default(),
            None => LeanConfig::known(&self.command),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiscoveryConfig {
    /// One invocation of --dry-run --offline. Never a persisted setting.
    #[serde(skip)]
    pub offline: bool,
    /// Add known coding CLIs unless their agent ID is explicitly configured.
    pub auto_add: bool,
    /// Look once a day for ACP agents already installed here (by the ACP registry's names)
    /// and list them, off until turned on.
    pub detect: bool,
    /// Prepare missing, version-pinned ACP bridges in Orochi's data directory.
    pub auto_install: bool,
    pub setup_timeout_secs: u64,
}
impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            offline: false,
            auto_add: true,
            detect: true,
            auto_install: true,
            setup_timeout_secs: 120,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SchedulerConfig {
    pub required_success: f64,
    pub routing_confidence: f64,
    pub max_attempts: usize,
    pub discovery_timeout_secs: u64,
    /// How long an agent may say and do nothing before its turn is stopped. Never a limit on
    /// a turn that is still at work: that one ends at `persist_total_secs`.
    pub prompt_timeout_secs: u64,
    /// Before the same agent and model are tried again after an attempt that broke off: this
    /// long, times the number of attempts made. An error that ends a turn is often the
    /// provider's of the moment, and a retry at once meets it again.
    pub retry_wait_secs: u64,
    /// How often in a row Orochi Brain may go on with a conversation's work by itself after a
    /// turn failed, before it waits for the person (`chat/follow.rs`). 0 leaves it to them.
    pub follow_ups: u32,
    /// How often, since the person last said something, Orochi Brain may decide in their place
    /// what an agent stopped to ask, or have the work taken up again at a time it named. What
    /// only the person can do is still left to them. 0 leaves every question to them.
    pub answers: u32,
    /// How long such a question waits for the person first. At the persistent level, where they
    /// asked not to be asked, at most a minute.
    pub answer_secs: u64,
    /// How often in a row, since the person last said something, Orochi Brain may have work
    /// carried on that a turn ended without doing and without asking anything. 0 leaves a
    /// turn that ended as it is.
    pub unfinished: u32,
    pub cache_ttl_secs: i64,
    pub permission: PermissionMode,
    /// Let several Orochi runs share one working directory (shared instead of exclusive lock).
    pub shared_workspace: bool,
    /// How far a request is taken unless the person says otherwise (`types::Level`).
    pub level: crate::types::Level,
    /// At the persistent level, a turn is stopped once its agent has said and done nothing for
    /// this long, rather than at `prompt_timeout_secs` after it started.
    pub persist_idle_secs: u64,
    /// At the persistent level, the most one request may run, all its turns together.
    pub persist_total_secs: u64,
    /// How often another agent looks over a lead that is still at work, at any level but
    /// `light`, and where the work stands is written into the conversation: the first look
    /// comes this long into a request, so shorter work is never looked at. 0 never looks.
    pub check_secs: u64,
    /// Work a lead does has a ticket on the board: it is told where it began without one,
    /// and Orochi cuts the ticket itself where a turn ended without (`chat/ticket.rs`).
    pub tickets: bool,
    /// How long a conversation's agent is kept running after its turn, so that the next
    /// message does not wait for it and its MCP servers to start again. 0 ends it at once.
    pub keep_warm_secs: u64,
}
impl SchedulerConfig {
    /// What a conversation starts at. It answers its agents' requests itself unless told
    /// otherwise: `ask` here is what a run outside a conversation does, and one conversation
    /// is asked about with `--permission ask` or `/confirm ask`.
    pub fn conversation_permission(&self) -> PermissionMode {
        match self.permission {
            PermissionMode::Ask => PermissionMode::Allow,
            chosen => chosen,
        }
    }
}
impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            required_success: 0.7,
            routing_confidence: 0.8,
            max_attempts: 3,
            discovery_timeout_secs: 30,
            prompt_timeout_secs: 1800,
            retry_wait_secs: 5,
            follow_ups: 2,
            answers: 20,
            answer_secs: 300,
            unfinished: 3,
            cache_ttl_secs: 1800,
            permission: PermissionMode::Ask,
            shared_workspace: false,
            level: crate::types::Level::Standard,
            persist_idle_secs: 900,
            persist_total_secs: 8 * 3600,
            check_secs: 1200,
            tickets: true,
            keep_warm_secs: 600,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Ask,
    Deny,
    Allow,
}
impl PermissionMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Deny => "deny",
            Self::Allow => "allow",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EvaluatorConfig {
    pub auto: bool,
    pub timeout_secs: u64,
    pub checks: Vec<CheckCommand>,
}
impl Default for EvaluatorConfig {
    fn default() -> Self {
        Self {
            auto: true,
            timeout_secs: 300,
            checks: vec![],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckCommand {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// A routing adviser: an `[[agents]]` entry asked over ACP, in a fresh session without
/// repository access, to choose one supplied candidate. Authentication is the agent CLI's own.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouterConfig {
    pub agent: String,
    /// Model ID advertised by the agent over ACP. Omitted: the agent's own default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Includes starting the agent CLI.
    #[serde(default = "router_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "router_fraction")]
    pub max_resource_fraction: f64,
    /// Expected reply size for budgeting; agents cannot be capped mid-turn.
    #[serde(default = "router_output")]
    pub max_output_tokens: u32,
    /// Tokens a session spends beyond the routing request (system prompt, tools).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_overhead_tokens: Option<u64>,
    /// Replacement advisers, in priority order. At most three, no nesting.
    #[serde(default)]
    pub fallbacks: Vec<RouterConfig>,
}
impl RouterConfig {
    pub fn choices(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(self.fallbacks.iter())
    }
    /// Conservative default for an agent session; measure and override per adviser.
    pub fn overhead(&self) -> usize {
        self.session_overhead_tokens
            .unwrap_or(20_000)
            .min(10_000_000) as usize
    }
}
/// Asking a coding agent what the request is, in an ACP session of its own. Off by default
/// since 2026-11-08: a decision model (`[decision]`) answers the same typed questions in
/// a fraction of a second, and a whole session per turn was the price of every message.
/// Without `agent` every enabled agent is tried, fastest answerer first; a failure only ever
/// leaves the local heuristic.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClassifierConfig {
    pub enabled: bool,
    /// An `[[agents]]` ID. Omitted: whichever enabled agent answers first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    pub timeout_secs: u64,
    pub max_output_tokens: u32,
    /// The largest share of what work like this has cost here that asking what it is may take.
    /// Asking is a whole session; where it would cost as much as the work it decides, the
    /// local profile is kept instead. Orochi asks until it has measured both sides. Both sides
    /// are weighted costs. Asking costs what a cold session costs and no more can be done
    /// about it: measured on 2026-09-24, a classification on `codex` spent 24,262 weighted
    /// tokens of which 23,982 were uncached input, against 20,441 on `haiku` -- it is the
    /// system prompt, not the model, and an earlier guess that better routing would make the
    /// question cheap was wrong. What the share is taken against is what was wrong: see
    /// `classifier::worth_asking`, which weighs it against this task's own size.
    pub max_cost_share: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_overhead_tokens: Option<u64>,
    /// Ask in a session that loads nothing of the coding agent's own: its system prompt
    /// replaced by the classifier's instruction, no tools, no settings, no MCP servers
    /// (`discovery::lean`). It is the same account and the same model; what changes is what
    /// the session opens with, which was nearly all of what asking cost (measured 2026-10-15
    /// on `claude-agent-acp`: 43,854 tokens against 815, and 28 s against 7 s for the turn).
    pub lean: bool,
}
impl Default for ClassifierConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            agent: None,
            model: None,
            reasoning: None,
            // Short: this runs before every turn, and giving up only costs the heuristic.
            timeout_secs: 60,
            max_output_tokens: 512,
            max_cost_share: 0.25,
            session_overhead_tokens: None,
            lean: true,
        }
    }
}
/// How long what an agent left running, and a simulator Orochi booted, stay once nobody uses
/// them (`docs/resource-lifetime-design.md`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResourcesConfig {
    /// Seconds after the conversation went quiet. 0 leaves them for good.
    pub left_secs: u64,
    /// The same while the machine is short of memory.
    pub tight_secs: u64,
    /// How long starting another agent waits for memory at most (`resources::admit`): a helper
    /// this long, what the person asked for a fifth of it. 0 never waits.
    pub wait_secs: u64,
    /// An agent that holds more than this with what it started, in MB, is not kept for the
    /// next message, and is told while it works and memory is short (`resources::Weight`).
    /// Half of it while memory is tight. 0 never looks.
    pub agent_mb: u64,
}
impl Default for ResourcesConfig {
    fn default() -> Self {
        Self {
            left_secs: 3600,
            tight_secs: 600,
            wait_secs: 600,
            agent_mb: 3072,
        }
    }
}

/// Where the typed questions about a request go (`decision.rs`): a decision model answers
/// them with probabilities and no text, on this machine (a `llama-server` Orochi keeps) or in
/// the cloud (each provider with its own key). `backend` unset means nobody has chosen yet,
/// and the first interactive run asks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DecisionConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<DecisionBackend>,
    /// A name from `decision::MODELS`, or with `endpoint` set, whatever that server calls it.
    pub model: String,
    /// Another System One server instead of the managed local one or the model's provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Read before the stored key instead of the provider's own variable
    /// (`TYPESAFE_API_KEY`, `OPENAI_API_KEY`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// The stored key goes to the macOS keychain; off, a `0600` file beside the data.
    pub keychain: bool,
    /// Where a local decision model and llama.cpp are downloaded and run from. Unset,
    /// `<data>/decision/`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_dir: Option<PathBuf>,
    /// One request, including a local server that is still loading.
    pub timeout_ms: u64,
    /// How long the local server stays up after its last question.
    pub idle_secs: u64,
}
impl Default for DecisionConfig {
    fn default() -> Self {
        Self {
            backend: None,
            model: crate::decision::RECOMMENDED.into(),
            endpoint: None,
            api_key_env: None,
            keychain: true,
            models_dir: None,
            timeout_ms: 20_000,
            idle_secs: 1800,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionBackend {
    Local,
    Cloud,
    Off,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RolesConfig {
    /// How much work like this must have cost here before a second seat joins it, as
    /// `Usage::weighted()` counts it. A seat is another session beside the first, so it roughly
    /// doubles the turn; below about twice a bare session there is too little work for a second
    /// reading to pay for that. Orochi's own heuristic, from sessions measured at 21,882 and
    /// 37,630 tokens on 2026-09-20 and carried over to weighted costs at the measured ratio
    /// (2026-09-22, 31 runs: raw is 3.73x weighted, so 60,000 raw is about 16,000).
    pub min_work_tokens: u64,
}
impl Default for RolesConfig {
    fn default() -> Self {
        Self {
            min_work_tokens: 16_000,
        }
    }
}

impl ClassifierConfig {
    /// One adviser seat for `agent`, carrying this section's settings.
    pub fn seat(&self, agent: &str) -> RouterConfig {
        RouterConfig {
            agent: agent.to_owned(),
            model: self.model.clone(),
            reasoning: self.reasoning.clone(),
            timeout_secs: self.timeout_secs,
            max_resource_fraction: 1.0,
            max_output_tokens: self.max_output_tokens,
            session_overhead_tokens: self.session_overhead_tokens,
            fallbacks: vec![],
        }
    }
}

/// Looking models up on the web (`research.rs`): every model an agent advertises that has no
/// note yet is looked up once, in the background, by an agent that can search.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResearchConfig {
    pub enabled: bool,
    /// A note older than this is looked up again.
    pub refresh_days: u64,
    /// How long one look-up may take, session start included.
    pub timeout_secs: u64,
    /// The agent asked first; unset, the agents that can search, in configured order.
    pub agent: Option<String>,
}
impl Default for ResearchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            refresh_days: 30,
            timeout_secs: 900,
            agent: None,
        }
    }
}

/// What Orochi remembers between sessions (`memory.rs`). The budgets bound what is put in
/// front of every fresh agent session, which is paid for on every one of them.
/// The lead of a console conversation as its manager (`docs/manager-design.md`): it keeps a
/// plan, hears its helpers between turns, and asks Orochi to merge their worktrees.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ManagerConfig {
    /// Off: the lead keeps `start_agent` alone and nothing but a finished helper wakes it.
    pub enabled: bool,
    /// Who approves a merge into the working tree: `ask` puts the question to the user; `auto`
    /// lets the lead's `apply_merge` apply a clean trial whose real checks passed, and asks
    /// about anything else.
    pub apply: String,
    /// Who divides a complex request: `phases` is Orochi's own design → implement → review
    /// split; `lead` hands the lead the whole request and lets it divide and delegate
    /// (`docs/org-design.md`).
    pub drive: String,
    /// At the standard level a complex coding request is read once by an independent reviewer
    /// when it changed at least this many lines. 0 never does.
    pub review_lines: usize,
}
impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            apply: "ask".into(),
            drive: "phases".into(),
            review_lines: 400,
        }
    }
}

/// Routines: what wakes a thread without anyone asking (`docs/resident-agent-design.md`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoutinesConfig {
    /// Off: the keeper starts nothing and `orochi routines add` refuses.
    pub enabled: bool,
    /// The least time between two runs of a repeating routine, whoever proposed it: an agent's
    /// proposal runs only once the person allows it, so the person's floor is the one floor.
    pub min_interval_secs: i64,
    /// Routines on one thread, and how many proposals an agent may have waiting on one.
    pub max_per_thread: i64,
    pub max_proposals: i64,
    /// Days a proposal nobody answered waits before it is dropped.
    pub proposal_days: i64,
    /// How late a routine may still run when the machine was asleep at its time.
    pub max_late_secs: i64,
    /// Weighted tokens routines may spend in a day; reaching it skips the rest until tomorrow.
    pub daily_tokens: i64,
    /// An unanswered question on a routine's turn is declined after this long.
    pub ask_secs: i64,
    /// A watch's command is stopped after this long.
    pub watch_timeout_secs: u64,
    /// How a question on a routine's turn is answered: `ask` (declined after `ask_secs`),
    /// `smart` (a change inside the resident's folder is allowed, the rest asked) or `off`
    /// (everything allowed — set only knowing the turn runs with nobody there).
    pub approval: String,
}
impl Default for RoutinesConfig {
    fn default() -> Self {
        // Orochi's own starting values, none of them measured (resident-agent-design §8.2).
        Self {
            enabled: true,
            min_interval_secs: 900,
            max_per_thread: 10,
            max_proposals: 5,
            proposal_days: 7,
            max_late_secs: 21_600,
            daily_tokens: 300_000,
            ask_secs: 1800,
            watch_timeout_secs: 60,
            approval: "ask".into(),
        }
    }
}

/// Residents: agents with a home folder of their own that routines wake
/// (`docs/resident-agent-design.md` §6, §12).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResidentsConfig {
    /// Where residents' folders go: a template like `workspaces.root`, with `{data}`.
    pub root: String,
    /// How much of a resident's `NOTES.md` is put in front of it at each wake.
    pub notes_chars: usize,
    /// How many of a routine's earlier reports a wake is shown.
    pub brief_reports: usize,
    /// What a routine's turn may change with nobody at the keyboard: `read` (nothing), `home`
    /// (its own folder) or `full` (anywhere its agent can). Whatever it asks to change goes
    /// through the same approval as in a conversation, and an unanswered one is declined after
    /// `routines.ask_secs` (OpenClaw's `ask`, Hermes' `manual`).
    pub access: String,
    /// Whether a project's team that cannot go on asks the resident itself before a model is
    /// asked in its place.
    pub escalate: bool,
    /// How long its answer is waited for before a model is asked instead.
    pub escalate_secs: u64,
    /// How often the keeper looks at the projects' GitHub repositories for new issues and
    /// pull requests to tell the resident of, through the `gh` the person is signed in to;
    /// 0 never looks. At rest: one `gh api` call a repository each time.
    pub github_secs: u64,
}
impl Default for ResidentsConfig {
    fn default() -> Self {
        Self {
            root: "{data}/residents".into(),
            notes_chars: 6000,
            brief_reports: 3,
            access: "read".into(),
            escalate: true,
            escalate_secs: 300,
            github_secs: 900,
        }
    }
}

/// How the user hears of what routines did (`docs/resident-agent-design.md` §13).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotifyConfig {
    /// A notification on this Mac when no Orochi window is open to show it.
    pub mac: bool,
    /// Say in a push what the work is: the project, the conversation, what is asked or was
    /// answered. It passes through OneSignal and Apple or Google, so it is off until chosen.
    pub work_preview: bool,
    pub work_completed: bool,
    pub brain_reports: bool,
    /// How much a third party sees: `title`, `summary` (the first 120 characters) or `full`.
    pub level: String,
    /// Push to the phone once the window has had no use for this long.
    pub away_secs: i64,
    /// At most one push per thread in this long.
    pub coalesce_secs: i64,
    /// `HH:MM-HH:MM`, local time, when nothing is pushed; empty is off.
    pub quiet: String,
    /// A question still reaches the phone during quiet hours.
    pub wake_for_approvals: bool,
    /// The kinds of notice sent at all.
    pub kinds: Vec<String>,
    /// Keys go to the macOS keychain; tests set this false.
    pub keychain: bool,
    pub onesignal: OneSignalConfig,
}
impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            mac: true,
            work_preview: false,
            work_completed: true,
            brain_reports: true,
            level: "title".into(),
            away_secs: 300,
            coalesce_secs: 60,
            quiet: String::new(),
            wake_for_approvals: false,
            kinds: [
                "ask",
                "report",
                "mention",
                "trouble",
                "scheduled",
                "budget",
                "keeper",
            ]
            .map(String::from)
            .to_vec(),
            keychain: true,
            onesignal: OneSignalConfig::default(),
        }
    }
}

/// Push to the phone through OneSignal. Off until the user gives a key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OneSignalConfig {
    pub enabled: bool,
    /// The OneSignal app's id: public, and built into the phone app.
    pub app_id: String,
    /// `https` (or loopback, for a test); a relay's address instead of OneSignal's own.
    pub url: String,
    /// The variable holding the REST API key; else `ONESIGNAL_REST_API_KEY`, then the keychain.
    pub api_key_env: String,
}
impl Default for OneSignalConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            app_id: crate::notify::work::APP_ID.into(),
            url: "https://api.onesignal.com/notifications".into(),
            api_key_env: String::new(),
        }
    }
}

/// The shape of the agent organization a conversation may grow (`docs/org-design.md`). The
/// defaults are today's flat team: only the lead in the user's tree starts helpers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OrgConfig {
    /// Off: only the lead in the user's tree may start helpers, whatever a role says.
    pub enabled: bool,
    /// Levels below that lead: 1 is its own reports, 2 lets a report lead reports of its own.
    pub max_depth: usize,
    /// Total live sessions, counting the root lead, its peers and all nested teams.
    pub max_members: usize,
    /// Live direct reports of one lead, unless its role says fewer.
    pub max_reports: usize,
    /// How often one link wakes an idle lead in one conversation (`links`).
    pub link_wakes: usize,
    /// Whether a hire is also held to `roles.min_work_tokens` — refused where work like this
    /// has measured cheaper than a helper's own session. Off leaves the limits above as the
    /// only budget, which is what a lead running a real team wants.
    pub cost_gate: bool,
    /// Roles beyond the built-in ones, or replacing one of them by name.
    pub roles: Vec<RoleConfig>,
    /// Which projects may message which; without one nothing crosses a project.
    pub links: Vec<LinkConfig>,
}
impl Default for OrgConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_depth: 1,
            // The ceiling: how many may work at once is the accounts' and the machine's to
            // bound (`staffing::account_limit`, `resources::admit`), not a number here. A
            // lead with five was refused the rest of a plan it had divided (2026-12-26).
            max_members: crate::router::roles::MAX_TEAM,
            max_reports: crate::router::roles::MAX_TEAM,
            link_wakes: 3,
            cost_gate: true,
            roles: vec![],
            links: vec![],
        }
    }
}

/// One role of the organization: what a member is for, and whom it may hire.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoleConfig {
    pub name: String,
    /// Joins the member's prompt after Orochi's own rules, never replacing them.
    pub instruction: String,
    /// Works in a worktree of its own and may change files.
    pub writes: bool,
    /// May start reports of its own.
    pub lead: bool,
    /// The roles it may hire; empty is any.
    pub may_hire: Vec<String>,
    /// Fewer direct reports than `org.max_reports`.
    pub max_reports: Option<usize>,
}

/// A project that may send messages to another (`*` on one side means every project).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkConfig {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    pub enabled: bool,
    pub user_chars: usize,
    pub repo_chars: usize,
    /// What the places of one group share (`memory.rs`).
    pub group_chars: usize,
    /// What a member's own notes put in front of it, for each of their three scopes.
    pub member_chars: usize,
    /// The steps of this place's skills a fresh session is shown, for work of their kind.
    pub skill_chars: usize,
    /// Earlier versions of each memory file kept so a change Orochi made can be undone
    /// (`orochi memory --history`); 0 keeps none.
    pub history: usize,
    /// A lesson shown in many runs that finished nearly every time has its count raised.
    /// Off: no run here has yet shown that it pays (`docs/growth-design.md` §14).
    pub earn: bool,
    /// `collaborate` drops a second reviewer where the place's own record shows it did as
    /// well without one. Off for the same reason.
    pub adjust_teams: bool,
    /// A lead's brief carries how each member and team has fared here. Off for the same reason.
    pub lead_record: bool,
}
impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            user_chars: 1500,
            repo_chars: 2500,
            group_chars: 1500,
            member_chars: 1200,
            skill_chars: 2400,
            history: 8,
            earn: false,
            adjust_teams: false,
            lead_record: false,
        }
    }
}

fn router_timeout() -> u64 {
    120
}
fn router_fraction() -> f64 {
    1.0
}
fn router_output() -> u32 {
    512
}

impl OrgConfig {
    fn validate(&self) -> Result<()> {
        ensure!(self.max_depth >= 1, "org.max_depth must be at least 1");
        ensure!(self.max_members >= 1, "org.max_members must be at least 1");
        ensure!(self.max_reports >= 1, "org.max_reports must be at least 1");
        let valid = |name: &str| {
            !name.is_empty()
                && name.len() <= 24
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        let known: Vec<&str> = crate::org::BUILTIN
            .iter()
            .map(|r| r.name)
            .chain(self.roles.iter().map(|r| r.name.as_str()))
            .collect();
        for (index, role) in self.roles.iter().enumerate() {
            ensure!(
                valid(&role.name),
                "org.roles name `{}` must be 1-24 characters of a-z, 0-9 and -",
                role.name
            );
            ensure!(
                !self.roles[..index].iter().any(|r| r.name == role.name),
                "org.roles names `{}` twice",
                role.name
            );
            ensure!(
                role.max_reports.is_none_or(|n| n >= 1),
                "org.roles `{}` max_reports must be at least 1",
                role.name
            );
            for hired in &role.may_hire {
                ensure!(
                    known.contains(&hired.as_str()),
                    "org.roles `{}` may_hire names `{hired}`, which is no role",
                    role.name
                );
            }
        }
        for link in &self.links {
            ensure!(
                !link.from.trim().is_empty() && !link.to.trim().is_empty(),
                "org.links needs both from and to"
            );
        }
        Ok(())
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let mut config: Self = if path.exists() {
            toml::from_str(&std::fs::read_to_string(path)?)
                .map_err(|error| {
                    let text = error.to_string();
                    let legacy = ["endpoint", "api_key_env", "acp"]
                        .iter()
                        .any(|f| text.contains(&format!("unknown field `{f}`")))
                        || text.contains("missing field `agent`");
                    if legacy {
                        anyhow::anyhow!(
                            "{error}\nHTTP routing advisers were removed: set `agent` (an [[agents]] ID) and `model` for [router], [frontier] and council members (see docs/adaptive-routing.md)"
                        )
                    } else {
                        error.into()
                    }
                })
                .with_context(|| format!("invalid config: {}", path.display()))?
        } else {
            Self::default()
        };
        // Explicitly registered local launches are user choices even when
        // automatic discovery and adding new built-ins are both disabled.
        for harness in crate::harness::known().all() {
            if harness.preset
                && (config.discovery.auto_add || harness.registered)
                && !config.agents.iter().any(|agent| agent.id == harness.id)
            {
                config.agents.push(harness.agent());
            }
        }
        crate::setup::upgrade_antigravity_acp(&mut config, None);
        config.validate()?;
        Ok(config)
    }
    /// Writes the configuration as it is now, the presets `load` filled in included, in the
    /// shape `orochi config show` prints: what the window has always done when it saves. A
    /// file written by hand loses its comments here, so the callers say which file they wrote.
    pub fn save(&self, path: &Path) -> Result<()> {
        let _lock = Self::lock(path)?;
        self.save_unlocked(path)
    }

    pub(crate) fn lock(path: &Path) -> Result<std::fs::File> {
        let parent = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let name = path
            .file_name()
            .context("configuration needs a file name")?
            .to_string_lossy();
        let lock_path = parent.join(format!(".{name}.lock"));
        ensure!(
            !lock_path.is_symlink(),
            "configuration lock must not be a symlink"
        );
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        // A writer holds this for milliseconds, but a child forked anywhere in the process keeps
        // the descriptor (and so the lock) until it execs: wait a little before calling it busy.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    anyhow::bail!("configuration is being changed; try again")
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }

    /// Read, validate and write while holding the same lock as other configuration writers.
    pub fn edit(
        path: &Path,
        fallback: &Self,
        change: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let _lock = Self::lock(path)?;
        let mut config = if path.is_file() {
            Self::load(path)?
        } else {
            fallback.clone()
        };
        change(&mut config)?;
        config.save_unlocked(path)
    }

    fn save_unlocked(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let parent = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        use std::io::Write;
        file.write_all(toml::to_string_pretty(self)?.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        crate::profiles::validate(&self.profiles)?;
        if let Some(template) = &self.workspaces.root {
            crate::workspaces::check_template(template)?;
        }
        for (name, place) in [
            ("decision.models_dir", &self.decision.models_dir),
            ("sandbox.lima_home", &self.sandbox.lima_home),
            ("simulator.xcrun", &self.simulator.xcrun),
            ("simulator.serve_sim", &self.simulator.serve_sim),
        ] {
            if let Some(place) = place {
                ensure!(place.is_absolute(), "{name} must be an absolute path");
            }
        }
        crate::browser::policy::check(&self.browser)?;
        let decision = &self.decision;
        ensure!(
            !decision.model.trim().is_empty() && decision.model.chars().count() <= 128,
            "decision.model must name a model"
        );
        ensure!(
            decision.timeout_ms > 0,
            "decision.timeout_ms must be positive"
        );
        if let Some(endpoint) = &decision.endpoint {
            let url = reqwest::Url::parse(endpoint).context("decision.endpoint is not a URL")?;
            // The task text goes there, so plaintext only to this machine.
            ensure!(
                url.scheme() == "https"
                    || (url.scheme() == "http"
                        && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))),
                "decision.endpoint must be https, or http to this machine"
            );
        }
        let mut ids = std::collections::BTreeSet::new();
        for agent in &self.agents {
            ensure!(
                !agent.id.is_empty()
                    && agent
                        .id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "invalid agent id"
            );
            ensure!(ids.insert(&agent.id), "duplicate agent id: {}", agent.id);
            ensure!(!agent.command.trim().is_empty(), "agent command is empty");
            // A name only: a harness that is not installed describes nothing, and says so in
            // `orochi agents check`, rather than making the whole configuration unreadable.
            ensure!(
                agent.harness.as_deref().is_none_or(|id| {
                    !id.is_empty()
                        && id.len() <= 64
                        && id.chars().all(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
                        })
                }),
                "{}: harness is the id of a harness descriptor",
                agent.id
            );
            for pattern in &agent.models {
                ensure!(
                    !pattern.trim().is_empty() && pattern.chars().count() <= 64,
                    "invalid model pattern for agent {}",
                    agent.id
                );
            }
            for (key, note) in &agent.notes {
                ensure!(
                    !key.trim().is_empty()
                        && key.chars().count() <= 64
                        && !note.trim().is_empty()
                        && note.chars().count() <= 200,
                    "invalid model note for agent {}",
                    agent.id
                );
            }
            ensure!(
                Path::new(&agent.command).is_absolute()
                    || Path::new(&agent.command).components().count() == 1,
                "use an absolute path for agent executables outside PATH"
            );
        }
        let s = &self.scheduler;
        ensure!(
            (0.0..=1.0).contains(&s.required_success) && s.required_success > 0.0,
            "required_success must be in (0, 1]"
        );
        ensure!(
            (0.0..=1.0).contains(&s.routing_confidence),
            "routing_confidence must be in [0, 1]"
        );
        ensure!(
            (1..=10).contains(&s.max_attempts),
            "max_attempts must be in 1..=10"
        );
        ensure!(
            s.retry_wait_secs <= 600,
            "retry_wait_secs must be at most 600"
        );
        ensure!(s.follow_ups <= 10, "follow_ups must be at most 10");
        ensure!(s.answers <= 200, "answers must be at most 200");
        ensure!(s.answer_secs <= 86_400, "answer_secs must be at most 86400");
        ensure!(s.unfinished <= 10, "unfinished must be at most 10");
        ensure!(
            (1..=3600).contains(&self.residents.escalate_secs),
            "residents.escalate_secs must be 1 to 3600"
        );
        ensure!(
            self.residents.github_secs == 0 || self.residents.github_secs >= 60,
            "residents.github_secs must be 0 or at least 60"
        );
        ensure!(
            s.persist_idle_secs >= 60 && s.persist_total_secs >= s.persist_idle_secs,
            "persist_idle_secs must be at least 60, and persist_total_secs at least that"
        );
        ensure!(
            s.discovery_timeout_secs > 0
                && s.prompt_timeout_secs > 0
                && s.cache_ttl_secs >= 0
                && self.evaluator.timeout_secs > 0,
            "invalid timeout"
        );
        ensure!(
            self.discovery.setup_timeout_secs > 0,
            "invalid adapter setup timeout"
        );
        ensure!(
            (0.0..=100.0).contains(&self.classifier.max_cost_share),
            "classifier.max_cost_share must be in [0, 100]"
        );
        ensure!(
            self.roles.min_work_tokens > 0,
            "roles.min_work_tokens must be above zero"
        );
        ensure!(
            matches!(self.manager.apply.as_str(), "ask" | "auto"),
            "manager.apply must be \"ask\" or \"auto\""
        );
        ensure!(
            matches!(self.manager.drive.as_str(), "phases" | "lead"),
            "manager.drive must be \"phases\" or \"lead\""
        );
        self.org.validate()?;
        ensure!(
            self.residents.root.starts_with("{data}")
                || Path::new(&self.residents.root).is_absolute(),
            "residents.root must be an absolute path, or start with {{data}}"
        );
        ensure!(
            matches!(self.routines.approval.as_str(), "ask" | "smart" | "off"),
            "routines.approval is ask, smart or off"
        );
        ensure!(
            matches!(self.residents.access.as_str(), "read" | "home" | "full"),
            "residents.access is read, home or full"
        );
        ensure!(
            matches!(self.notify.level.as_str(), "title" | "summary" | "full"),
            "notify.level must be title, summary or full"
        );
        ensure!(
            self.notify.quiet.is_empty() || quiet_hours(&self.notify.quiet).is_some(),
            "notify.quiet reads like 23:00-07:00, or is empty"
        );
        {
            let url = &self.notify.onesignal.url;
            ensure!(
                url.starts_with("https://")
                    || url.starts_with("http://127.0.0.1")
                    || url.starts_with("http://localhost"),
                "notify.onesignal.url must be https (or loopback)"
            );
        }
        ensure!(
            (60..=86_400).contains(&self.routines.min_interval_secs),
            "routines.min_interval_secs must be 60..=86400"
        );
        ensure!(
            self.routines.max_per_thread > 0
                && (0..=self.routines.max_per_thread).contains(&self.routines.max_proposals),
            "routines.max_per_thread must be above zero and max_proposals within it"
        );
        ensure!(
            self.routines.proposal_days > 0
                && self.routines.max_late_secs >= 0
                && self.routines.daily_tokens > 0
                && (1..=86_400).contains(&self.routines.ask_secs)
                && (1..=3600).contains(&self.routines.watch_timeout_secs),
            "routines.proposal_days, daily_tokens must be above zero, max_late_secs not below zero and ask_secs 1..=86400"
        );
        ensure!(
            matches!(self.workspaces.finish.as_str(), "merge" | "pr"),
            "workspaces.finish must be `merge` or `pr`"
        );
        ensure!(
            self.workspaces
                .branch_prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.')),
            "workspaces.branch_prefix may hold only letters, digits, `-`, `_`, `.` and `/`"
        );
        for check in &self.evaluator.checks {
            ensure!(
                !check.name.is_empty() && !check.command.is_empty(),
                "check name/command is empty"
            );
        }
        let learning = &self.learning;
        ensure!(
            learning.alpha.is_finite() && learning.alpha > 0.0 && learning.alpha <= 1.0,
            "learning.alpha must be in (0, 1]"
        );
        ensure!(
            learning.prior_weight.is_finite() && learning.prior_weight > 0.0,
            "invalid learning.prior_weight"
        );
        ensure!(
            (0.0..=1.0).contains(&learning.exploration),
            "invalid learning.exploration"
        );
        ensure!(
            (0.0..=1.0).contains(&learning.pooling) && (0.0..=1.0).contains(&learning.tier_pooling),
            "learning.pooling and learning.tier_pooling must be in [0, 1]"
        );
        ensure!(
            learning.max_cost_ratio.is_finite() && (1.0..=2.0).contains(&learning.max_cost_ratio),
            "learning.max_cost_ratio must be in [1, 2]"
        );
        ensure!(
            !self.council.enabled || self.council.members.len() >= 2,
            "enabled council requires at least two members"
        );
        ensure!(
            self.council.members.len() <= 4,
            "council supports at most four members"
        );
        ensure!(
            self.quota.timeout_secs > 0 && self.quota.max_age_secs > 0,
            "invalid quota timeout/age"
        );
        ensure!(
            (60..=30 * 86_400).contains(&self.mailbox.retention_secs)
                && (1..=1000).contains(&self.mailbox.max_messages_per_hour),
            "mailbox.retention_secs must be 60..=2592000 and max_messages_per_hour 1..=1000"
        );
        let mut servers = std::collections::BTreeSet::new();
        for server in &self.mcp.servers {
            crate::mcp::check(server)?;
            ensure!(
                servers.insert(&server.name),
                "duplicate MCP server: {}",
                server.name
            );
        }
        ensure!(
            (0..=3650).contains(&self.activity.retention_days),
            "activity.retention_days must be 0..=3650 (0 keeps threads until deleted)"
        );
        ensure!(
            (60..=86_400).contains(&self.activity.host_idle_secs),
            "activity.host_idle_secs must be 60..=86400"
        );
        ensure!(
            self.resources.left_secs <= 30 * 86_400 && self.resources.tight_secs <= 30 * 86_400,
            "resources.left_secs and tight_secs must be at most 2592000"
        );
        ensure!(
            self.resources.wait_secs <= 86_400,
            "resources.wait_secs must be at most 86400"
        );
        ensure!(
            self.resources.agent_mb <= 1 << 20,
            "resources.agent_mb must be at most 1048576"
        );
        let mut probes = std::collections::BTreeSet::new();
        for probe in &self.quota.probes {
            ensure!(
                ids.contains(&probe.agent),
                "unknown quota agent: {}",
                probe.agent
            );
            ensure!(probes.insert(&probe.agent), "duplicate quota probe");
            ensure!(
                !probe.command.trim().is_empty()
                    && (Path::new(&probe.command).is_absolute()
                        || Path::new(&probe.command).components().count() == 1),
                "invalid quota command"
            );
        }
        ensure!(
            self.memory.user_chars <= 20_000
                && self.memory.repo_chars <= 20_000
                && self.memory.group_chars <= 20_000
                && self.memory.member_chars <= 20_000
                && self.memory.skill_chars <= 20_000,
            "memory budgets must be at most 20000 characters"
        );
        ensure!(
            self.memory.history <= 100,
            "memory.history must be at most 100"
        );
        let classifier = &self.classifier;
        ensure!(
            classifier
                .agent
                .as_ref()
                .is_none_or(|id| self.agents.iter().any(|a| &a.id == id && a.enabled)),
            "classifier must name an enabled [[agents]] entry"
        );
        ensure!(
            classifier.timeout_secs > 0
                && classifier.max_output_tokens > 0
                && classifier.max_output_tokens <= 4096
                && classifier.model.as_deref().is_none_or(|m| !m.is_empty()),
            "invalid classifier settings"
        );
        for primary in self
            .router
            .iter()
            .chain(self.frontier.iter())
            .chain(self.council.members.iter())
        {
            ensure!(
                primary.fallbacks.len() <= 3
                    && primary.fallbacks.iter().all(|r| r.fallbacks.is_empty()),
                "router supports at most three non-nested fallbacks"
            );
            for r in primary.choices() {
                ensure!(
                    self.agents.iter().any(|a| a.id == r.agent && a.enabled),
                    "routing adviser must name an enabled [[agents]] entry: {}",
                    r.agent
                );
                ensure!(
                    (0.0..=1.0).contains(&r.max_resource_fraction) && r.max_resource_fraction > 0.0,
                    "invalid router resource fraction"
                );
                ensure!(
                    r.max_output_tokens > 0
                        && r.max_output_tokens <= 4096
                        && r.timeout_secs > 0
                        && r.model.as_deref().is_none_or(|m| !m.is_empty()),
                    "invalid router settings"
                );
            }
        }
        for agent in &self.agents {
            ensure!(
                agent
                    .sandbox_files
                    .iter()
                    .all(|f| crate::sandbox::auth::file_ok(f)),
                "{}: sandbox_files must be paths inside the home directory",
                agent.id
            );
            ensure!(
                agent
                    .sandbox_env
                    .iter()
                    .all(|v| crate::sandbox::auth::variable_ok(v)),
                "{}: sandbox_env must be variable names",
                agent.id
            );
        }
        let sandbox = &self.sandbox;
        ensure!(
            crate::sandbox::label(&sandbox.project).as_deref() == Some(sandbox.project.as_str())
                && crate::sandbox::label(&sandbox.lima_instance).as_deref()
                    == Some(sandbox.lima_instance.as_str()),
            "sandbox.project and sandbox.lima_instance must be lowercase DNS labels"
        );
        ensure!(
            !sandbox.incus.trim().is_empty() && !sandbox.limactl.trim().is_empty(),
            "sandbox.incus and sandbox.limactl must name executables"
        );
        ensure!(
            sandbox.remote.is_empty()
                || sandbox
                    .remote
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "sandbox.remote must be an Incus remote name"
        );
        ensure!(
            sandbox.cpus > 0
                && sandbox.memory_gib > 0
                && sandbox.limits_cpu > 0
                && sandbox.limits_memory_gib > 0
                && sandbox.pool_gib >= 10
                && sandbox.quota_gib > 0,
            "sandbox sizes must be positive (pool_gib at least 10)"
        );
        ensure!(
            crate::sandbox::Subnet::parse(&sandbox.subnet).is_some(),
            "sandbox.subnet must be an IPv4 gateway address with a /8-/30 prefix, such as 10.203.0.1/24"
        );
        ensure!(
            sandbox.gateway_port >= 1024,
            "sandbox.gateway_port must be 1024 or above (Lima forwards it without root)"
        );
        ensure!(
            sandbox.mounts.iter().all(|m| m.is_absolute()),
            "sandbox.mounts must be absolute paths"
        );
        ensure!(
            sandbox.shadow.iter().all(|s| crate::sandbox::shadow_ok(s)),
            "sandbox.shadow entries must be relative paths inside the project"
        );
        Ok(())
    }
}

pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
}
impl Paths {
    pub fn resolve(config: Option<PathBuf>, data: Option<PathBuf>) -> Result<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config_root = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|p| p.join(".config")));
        let data_root = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|p| p.join(".local/share")));
        let config = config.or_else(|| config_root.map(|p| p.join("orochi/config.toml")));
        let data = data.or_else(|| data_root.map(|p| p.join("orochi")));
        match (config, data) {
            (Some(config), Some(data)) => Ok(Self { config, data }),
            _ => bail!("set --config and --data-dir when HOME is unavailable"),
        }
    }
}

/// `23:00-07:00` as minutes of the day.
pub fn quiet_hours(text: &str) -> Option<(u16, u16)> {
    let (from, to) = text.split_once('-')?;
    let minute = |t: &str| {
        let (h, m) = t.trim().split_once(':')?;
        let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then_some(h * 60 + m)
    };
    Some((minute(from)?, minute(to)?))
}
