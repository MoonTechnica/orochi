//! Resolve installed coding CLIs to ACP transports without requiring global adapters.
use crate::{
    agents::{AgentError, ErrorKind},
    config::{AgentConfig, DiscoveryConfig, LeanConfig},
    harness::{Adapter, Harness, name_of},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

/// A harness whose ACP command Orochi can put in itself (`Harness::adapter`), pinned, under
/// `<data>/adapters/`.
#[derive(Clone)]
struct Bridge(Arc<Harness>);
impl Bridge {
    fn adapter(&self) -> &Adapter {
        self.0.adapter.as_ref().expect("a bridge has an adapter")
    }
    fn binary(&self) -> &str {
        &self.0.command
    }
    fn native(&self) -> Option<&crate::harness::Native> {
        self.0.native.as_ref()
    }
    /// What is installed, as a person would name it.
    fn spec(&self) -> String {
        let adapter = self.adapter();
        adapter
            .spec()
            .or_else(|| adapter.requirement())
            .unwrap_or_else(|| format!("{} {}", self.binary(), adapter.version))
    }
    fn directory(&self, data: &Path) -> PathBuf {
        data.join("adapters")
            .join(format!("{}-{}", self.binary(), self.adapter().version))
    }
    fn binary_at(&self, directory: &Path) -> PathBuf {
        let adapter = self.adapter();
        match adapter.archive() {
            _ if adapter.pypi.is_some() => directory.join("bin").join(self.binary()),
            Some(archive) if adapter.npm.is_none() => {
                directory.join(archive.cmd.trim_start_matches("./"))
            }
            _ => directory.join("node_modules/.bin").join(self.binary()),
        }
    }
    /// Whether this machine can be given it: an npm package anywhere, an archive only where
    /// one was published for this platform.
    fn offered(&self) -> bool {
        let adapter = self.adapter();
        adapter.npm.is_some() || adapter.pypi.is_some() || adapter.archive().is_some()
    }
}

/// The advertised roster and the selectors of the models actually probed. A pinned run
/// never overwrites this with its single model. Roster exclusions keep their display names.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Known {
    pub models: Vec<String>,
    pub at: i64,
    /// The name and description each model was shown with, where the agent gave them: what a
    /// model no policy names is for, in the agent's words, is read from here by the classifier
    /// before this run has started any agent.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shown: std::collections::BTreeMap<String, Shown>,
    /// What each model offered (its reasoning levels and modes), so a session under way can
    /// be given another model without being switched through all of them to look.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<crate::acp::ModelCapabilities>,
    /// Every model it advertised then, including any it could not be switched to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offered: Vec<String>,
    /// Which ACP implementation supplied the selectors. Old files still serve the roster.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity: String,
    /// Configured launch before wrapping an adapter or sandbox. No arguments are stored.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub mcp: crate::mcp::Support,
    #[serde(default)]
    pub declared: crate::types::Abilities,
    #[serde(default)]
    pub sandboxed: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Shown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
fn known_path(data: &Path) -> PathBuf {
    data.join("discovered.json")
}
impl Known {
    /// The models of this agent worth telling apart: on the roster, the newest number of their
    /// family, and not an alias whose description is another listed model's name (`default`
    /// shown as `Opus 5.5`), which is that model again.
    pub fn current(&self, agent: &AgentConfig) -> Vec<(&str, Option<&Shown>)> {
        let admitted: Vec<&String> = self.models.iter().filter(|m| agent.admits(m)).collect();
        let shown = |m: &str| self.shown.get(m);
        let superseded = crate::versions::superseded(
            admitted
                .iter()
                .map(|m| (m.as_str(), shown(m).and_then(|s| s.name.as_deref()))),
        );
        let names: Vec<&str> = admitted
            .iter()
            .filter_map(|m| shown(m).and_then(|s| s.name.as_deref()))
            .collect();
        admitted
            .into_iter()
            .filter(|m| !superseded.contains(m.as_str()))
            .filter(|m| {
                shown(m)
                    .and_then(|s| s.description.as_deref())
                    .is_none_or(|d| !names.contains(&d.trim()))
            })
            .map(|m| (m.as_str(), shown(m)))
            .collect()
    }
}
pub fn known(data: &Path) -> std::collections::BTreeMap<String, Known> {
    std::fs::read(known_path(data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
/// Publish the roster and the corresponding selector snapshot together. Other workers
/// may have discovered different agents in the meantime, so merge under the same lock.
fn merge_known(
    data: &Path,
    entries: impl IntoIterator<Item = (String, Known)>,
) -> anyhow::Result<()> {
    let entries: Vec<_> = entries.into_iter().collect();
    if entries.is_empty() {
        return Ok(());
    }
    edit_known(data, |all| {
        all.extend(entries);
        true
    })
}

fn edit_known(
    data: &Path,
    edit: impl FnOnce(&mut std::collections::BTreeMap<String, Known>) -> bool,
) -> anyhow::Result<()> {
    let _lock = crate::config::Config::lock(&known_path(data))?;
    let mut all = known(data);
    if !edit(&mut all) {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(data)?;
    serde_json::to_writer_pretty(&mut file, &all)?;
    file.persist(known_path(data))?;
    Ok(())
}

fn source(agent: &AgentConfig) -> String {
    crate::context::hash(&[
        agent.provider.as_str().as_bytes(),
        agent.command.as_bytes(),
        &serde_json::to_vec(&agent.args).unwrap_or_default(),
        agent.harness.as_deref().unwrap_or_default().as_bytes(),
    ])
}

impl Known {
    /// Widening the roster requires fresh probes before those models are scored.
    pub(crate) fn covers(&self, agent: &AgentConfig, pinned: Option<&str>) -> bool {
        if !self.source.is_empty() && self.source != source(agent) {
            return false;
        }
        let probed = |model: &str| self.seen.iter().any(|m| m.model == model);
        match pinned {
            Some(model) => probed(model),
            None => self
                .models
                .iter()
                .all(|model| !agent.admits(model) || probed(model)),
        }
    }

    fn snapshot(models: &[crate::acp::ModelCapabilities], at: i64) -> Self {
        Self {
            models: models.iter().map(|m| m.model.clone()).collect(),
            at,
            seen: models.to_vec(),
            offered: Vec::new(),
            identity: String::new(),
            source: String::new(),
            mcp: Default::default(),
            declared: Default::default(),
            sandboxed: false,
            shown: models
                .iter()
                .filter(|m| m.name.is_some() || m.description.is_some())
                .map(|m| {
                    (
                        m.model.clone(),
                        Shown {
                            name: m.name.clone(),
                            description: m.description.clone(),
                        },
                    )
                })
                .collect(),
        }
    }
}

pub(crate) fn remember_clients(
    data: &Path,
    clients: &[crate::acp::Client],
    configured: &[AgentConfig],
    at: i64,
) -> anyhow::Result<()> {
    let entries = clients
        .iter()
        .filter(|client| !client.from_memory)
        .map(|client| {
            let mut snapshot = Known::snapshot(&client.capabilities.models, at);
            snapshot.offered.clone_from(&client.offered);
            if !client.unprobed.is_empty() {
                snapshot.models = client
                    .offered
                    .iter()
                    .filter(|model| {
                        client.unprobed.contains_key(*model) || snapshot.models.contains(model)
                    })
                    .cloned()
                    .collect();
                snapshot.shown.extend(client.unprobed.clone());
            }
            snapshot.identity = client.discovery_identity();
            if let Some(agent) = configured.iter().find(|agent| agent.id == client.config.id) {
                snapshot.source = source(agent);
            }
            snapshot.mcp = client.capabilities.mcp;
            snapshot.declared = client.capabilities.declared;
            snapshot.sandboxed = client.config.sandboxed;
            (client.config.id.clone(), snapshot)
        });
    merge_known(data, entries)
}

/// A live session can reject selectors on a non-default model even if the default
/// still looks identical. Keep the roster, but force fresh probes next time.
pub(crate) fn invalidate(data: &Path, client: &crate::acp::Client) {
    if !client.from_memory {
        return;
    }
    if let Err(error) = edit_known(data, |all| {
        let Some(snapshot) = all.get_mut(&client.config.id) else {
            return false;
        };
        if snapshot.identity != client.discovery_identity()
            || snapshot.seen != client.capabilities.models
        {
            return false;
        }
        snapshot.seen.clear();
        true
    }) {
        tracing::debug!(%error, "could not discard stale selectors");
    }
}

/// For callers that learn the advertised list after saving the available selectors.
pub fn remember_offered(data: &Path, agent: &str, offered: &[String]) -> anyhow::Result<()> {
    edit_known(data, |all| {
        let Some(entry) = all.get_mut(agent) else {
            return false;
        };
        entry.offered = offered.to_vec();
        true
    })
}

pub fn remember(
    data: &Path,
    agent: &str,
    models: &[crate::acp::ModelCapabilities],
    at: i64,
) -> anyhow::Result<()> {
    merge_known(data, [(agent.to_owned(), Known::snapshot(models, at))])
}

/// What an isolated session that only answers a question is given so it costs like one.
/// The coding agent's own system prompt, tools and settings are most of what such a session
/// costs — measured 2026-10-15: 43,854 tokens against 815 through `claude-agent-acp` 0.77.0,
/// and 20,587 against 14,645 on `codex` 0.160.1 with its base instructions replaced. ACP has
/// no field for any of it, so each agent is told in its own words (`LeanConfig`): `meta` goes
/// on `session/new` as `_meta`, with `{instruction}` filled in; `env` goes on the launch, with
/// `{instruction_file}` the path of a file holding the instruction, and a value that is a JSON
/// object merged into the JSON object already in that variable, so a session configuration
/// the user set keeps its other keys. An agent that takes neither is asked as it is, and
/// ignores a `_meta` it does not know, as ACP requires. The session's model is still chosen
/// afterwards, by the scorer, as for any adviser.
pub fn lean(
    launch: &mut AgentConfig,
    workspace: &Path,
    instruction: &str,
    lean: &LeanConfig,
) -> Option<Meta> {
    let mut file: Option<String> = None;
    for (key, template) in &lean.env {
        let value = if template.contains("{instruction_file}") {
            let path = match &file {
                Some(path) => path.clone(),
                None => {
                    let path = workspace.join("instructions.md");
                    // Without the file the variable would point at nothing: better not set.
                    if std::fs::write(&path, instruction).is_err() {
                        continue;
                    }
                    file.insert(path.to_string_lossy().into_owned()).clone()
                }
            };
            template.replace("{instruction_file}", &path)
        } else {
            template.clone()
        };
        let value = match (
            launch
                .env
                .get(key)
                .and_then(|text| serde_json::from_str::<Map<String, Value>>(text).ok()),
            serde_json::from_str::<Map<String, Value>>(&value).ok(),
        ) {
            (Some(mut existing), Some(added)) => {
                existing.extend(added);
                Value::Object(existing).to_string()
            }
            _ => value,
        };
        launch.env.insert(key.clone(), value);
    }
    instruction_meta(lean.meta.as_ref()?, instruction)
}

pub(crate) fn instruction_meta(template: &Value, instruction: &str) -> Option<Meta> {
    match fill(template, instruction) {
        Value::Object(map) => Some(map),
        _ => None,
    }
}
fn fill(value: &Value, instruction: &str) -> Value {
    match value {
        Value::String(text) => Value::String(text.replace("{instruction}", instruction)),
        Value::Array(items) => Value::Array(items.iter().map(|v| fill(v, instruction)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), fill(v, instruction)))
                .collect(),
        ),
        other => other.clone(),
    }
}
/// `_meta` on an ACP request: a JSON object.
pub type Meta = Map<String, Value>;

/// Whether this agent is a native CLI driven through one of the pinned ACP bridges.
pub fn bridged(agent: &AgentConfig) -> bool {
    bridge(agent).is_some()
}

fn bridge(agent: &AgentConfig) -> Option<Bridge> {
    // Existing custom ACP commands/arguments remain authoritative. Native commands
    // may also be configured by absolute path or under a custom agent ID.
    let harness = crate::harness::of(agent)?;
    harness.adapter.as_ref()?;
    (agent.provider == harness.provider
        && agent.args == harness.args
        && (agent.command == harness.command
            || harness
                .native
                .as_ref()
                .is_some_and(|native| name_of(&agent.command) == native.command)))
    .then(|| Bridge(harness))
    .filter(Bridge::offered)
}

/// Where this agent's executables are looked for: a `PATH` it was configured with, else
/// `setup::search_path` — Orochi's own toolchain, the process's `PATH`, and what a window
/// opened from Finder was never given.
pub(crate) fn effective_path(agent: &AgentConfig, data: &Path) -> OsString {
    agent
        .env
        .get("PATH")
        .map(OsString::from)
        .unwrap_or_else(|| crate::setup::search_path(Some(data)))
}
fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}
fn find(command: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let resolve = |candidate: PathBuf| {
        // The Windows registry entries use the same command names as Unix.
        // Prefer a native executable over a shell wrapper of the same name.
        #[cfg(windows)]
        if candidate.extension().is_none() {
            let exe = candidate.with_extension("exe");
            if executable(&exe) {
                return Some(exe);
            }
        }
        executable(&candidate).then_some(candidate)
    };
    let command = Path::new(command);
    if command.is_absolute() {
        return resolve(command.to_path_buf());
    }
    if command.components().count() != 1 {
        return None;
    }
    // Never auto-run a relative PATH entry from an untrusted target repository.
    std::env::split_paths(path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(command))
        .find_map(resolve)
}

/// What to run for this agent inside a project's sandbox, where the golden image installed the
/// pinned ACP bridges on its `PATH`: a native CLI becomes its bridge, and a path on this machine
/// becomes the bare name it has there.
pub fn inside(agent: &AgentConfig) -> (String, Vec<String>) {
    if let Some(bridge) = bridge(agent) {
        return (bridge.binary().to_owned(), agent.args.clone());
    }
    let command = Path::new(&agent.command)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| agent.command.clone());
    (command, agent.args.clone())
}

/// The pinned bridges, as `package@version`, for the image that runs them.
pub fn bridge_packages() -> Vec<String> {
    crate::harness::known()
        .all()
        .iter()
        // Only the bridges of CLIs the image carries: adding a harness here must not change
        // what a sandbox image is built from.
        .filter(|h| h.native.is_some())
        .filter_map(|h| h.adapter.as_ref().and_then(Adapter::spec))
        .collect()
}

/// An MCP server's command, resolved the way an agent's is: an absolute path as given, a bare
/// name from an absolute `PATH` entry, nothing else. ACP asks for an absolute path.
pub fn locate(command: &str) -> Option<PathBuf> {
    find(command, &crate::setup::search_path(None))
}
/// The same lookup on a given `PATH`.
pub fn find_in(command: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    find(command, path)
}

#[derive(Debug, Serialize)]
pub struct Availability {
    pub installed: bool,
    pub status: &'static str,
    pub native_cli: Option<PathBuf>,
    pub executable: Option<PathBuf>,
    pub adapter_package: Option<String>,
    pub detail: Option<String>,
    #[serde(skip)]
    pub(crate) launch: Option<AgentConfig>,
}

pub fn inspect(agent: &AgentConfig, config: &DiscoveryConfig, data: &Path) -> Availability {
    let path = effective_path(agent, data);
    let bridge = bridge(agent);
    let native_cli = bridge.as_ref().and_then(|b| {
        let native = b.native()?;
        let command = native
            .env
            .as_ref()
            .and_then(|variable| agent.env.get(variable))
            .map(String::as_str)
            .unwrap_or_else(|| {
                if name_of(&agent.command) == native.command {
                    &agent.command
                } else {
                    &native.command
                }
            });
        find(command, &path)
    });
    let mut resolved = if let Some(b) = &bridge {
        find(b.binary(), &path).or_else(|| {
            let cached = b.binary_at(&b.directory(data));
            executable(&cached).then_some(cached)
        })
    } else {
        find(&agent.command, &path)
    };
    // Older installs have a separate ACP server. A current CLI can supply
    // it itself. A configured path to a missing server is still authoritative.
    let mut direct_args = None;
    if bridge.is_none()
        && let Some(harness) = crate::harness::of(agent)
        && let Some(native) = &harness.native
        && let Some(args) = &native.acp_args
        && agent.provider == harness.provider
        && agent.args == harness.args
        && ((resolved.is_none() && agent.command == harness.command)
            || name_of(&agent.command) == native.command)
    {
        if agent.command == harness.command {
            resolved = find(&native.command, &path);
        }
        direct_args = Some(args.clone());
    }
    // An ACP command that is its own CLI needs nothing found first to be put in.
    let installable = native_cli.is_some() || bridge.as_ref().is_some_and(|b| b.native().is_none());
    let npm = bridge.as_ref().is_some_and(|b| b.adapter().npm.is_some());
    let mut status = if resolved.is_some() {
        "ready"
    } else if installable {
        "adapter_required"
    } else {
        "not_installed"
    };
    let mut detail = None;
    if status == "not_installed" {
        detail = Some(match bridge.as_ref().and_then(|b| Some((b.native()?, b))) {
            Some((native, b)) => format!(
                "neither {} nor {} was found; configure an absolute path if the CLI is outside PATH",
                native.command,
                b.binary()
            ),
            None => format!("executable not found: {}", agent.command),
        });
    } else if status == "adapter_required" {
        if !config.auto_install {
            status = "setup_disabled";
            detail = Some(
                "native CLI found, but adapter setup is disabled (discovery.auto_install = false)"
                    .into(),
            );
        } else if bridge.as_ref().is_some_and(|b| b.adapter().pypi.is_some())
            && find("uv", &path).is_none()
        {
            status = "setup_unavailable";
            detail = Some("`uv` is required to install this agent's Python package".into());
        } else if npm && (find("npm", &path).is_none() || find("node", &path).is_none()) {
            status = "setup_unavailable";
            detail = Some(
                "native CLI found; Node.js 22+ and npm are required to prepare its ACP adapter"
                    .into(),
            );
        }
    }
    let launch = resolved.as_ref().map(|executable| {
        let mut launch = agent.clone();
        launch.command = executable.to_string_lossy().into_owned();
        if let Some(args) = direct_args {
            launch.args = args;
        }
        // The bridges are `#!/usr/bin/env node` scripts: the process that runs one has to find
        // node where this lookup found it, which a window opened from Finder cannot otherwise.
        launch
            .env
            .entry("PATH".into())
            .or_insert_with(|| path.to_string_lossy().into_owned());
        if let (Some(variable), Some(native)) = (
            bridge.as_ref().and_then(|b| b.native()?.env.clone()),
            &native_cli,
        ) {
            launch
                .env
                .entry(variable)
                .or_insert_with(|| native.to_string_lossy().into_owned());
        }
        launch
    });
    Availability {
        installed: resolved.is_some() || native_cli.is_some(),
        status: if agent.enabled { status } else { "disabled" },
        native_cli,
        executable: resolved,
        adapter_package: bridge.as_ref().map(Bridge::spec),
        detail,
        launch,
    }
}

pub async fn prepare(
    agent: &AgentConfig,
    config: &DiscoveryConfig,
    data: &Path,
) -> Result<AgentConfig, AgentError> {
    let availability = inspect(agent, config, data);
    if availability.status == "ready" {
        return Ok(availability.launch.expect("ready launch"));
    }
    if availability.status != "adapter_required" {
        return Err(AgentError::new(
            ErrorKind::Unavailable,
            availability
                .detail
                .unwrap_or_else(|| availability.status.into()),
        ));
    }
    let bridge = bridge(agent).expect("adapter required only for a native bridge");
    // A bridge beside a CLI already here is a small package. An agent that is its own
    // download is the whole CLI — hundreds of megabytes, measured on the ACP registry's — and
    // the limit that suits a bridge only ever stopped it halfway.
    let whole = bridge.native().is_none();
    eprintln!(
        "Preparing {}: {}{}",
        agent.id,
        bridge.spec(),
        if whole { "" } else { " (native CLI detected)" }
    );
    let limit = if whole {
        config.setup_timeout_secs.max(WHOLE_AGENT_SECS)
    } else {
        config.setup_timeout_secs
    };
    tokio::time::timeout(Duration::from_secs(limit), install(&bridge, agent, data))
        .await
        .map_err(|_| {
            AgentError::new(
                ErrorKind::Timeout,
                if whole {
                    format!("{} was not installed within {limit} s", agent.id)
                } else {
                    format!(
                        "{} adapter setup timed out; native CLI remains detected",
                        agent.id
                    )
                },
            )
        })?
        .map_err(|error| {
            AgentError::new(
                ErrorKind::Configuration,
                format!("{} adapter setup failed: {error:#}", agent.id),
            )
        })?;
    inspect(agent, config, data).launch.ok_or_else(|| {
        AgentError::new(
            ErrorKind::Configuration,
            "adapter installation did not produce an executable",
        )
    })
}

#[cfg_attr(not(unix), allow(dead_code))]
struct InstallProcess(Option<u32>);
impl Drop for InstallProcess {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

async fn install(bridge: &Bridge, agent: &AgentConfig, data: &Path) -> anyhow::Result<()> {
    let adapters = data.join("adapters");
    std::fs::create_dir_all(&adapters)?;
    // Serialize setup across repositories, reusing an atomic completed install.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(adapters.join(format!(
            "{}-{}.lock",
            bridge.binary(),
            bridge.adapter().version
        )))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    let destination = bridge.directory(data);
    if executable(&bridge.binary_at(&destination)) {
        return Ok(());
    }
    let stage = tempfile::Builder::new()
        .prefix(".setup-")
        .tempdir_in(&adapters)?;
    match bridge.adapter().spec() {
        Some(spec) => install_package(&spec, stage.path(), &adapters, agent, data).await?,
        None if bridge.adapter().pypi.is_some() => {
            let requirement = bridge.adapter().requirement().expect("a PyPI package");
            install_python(&requirement, bridge.binary(), stage.path(), agent, data).await?
        }
        None => {
            let archive = bridge
                .adapter()
                .archive()
                .ok_or_else(|| anyhow::anyhow!("no build of it is published for this platform"))?;
            fetch_archive(archive, stage.path()).await?;
        }
    }
    anyhow::ensure!(
        executable(&bridge.binary_at(stage.path())),
        "what was installed did not provide {}",
        bridge.binary()
    );
    // Only our own pinned cache location is replaced, never a global installation.
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(stage.path(), &destination)?;
    Ok(())
}

async fn install_package(
    spec: &str,
    stage: &Path,
    adapters: &Path,
    agent: &AgentConfig,
    data: &Path,
) -> anyhow::Result<()> {
    let npm = find("npm", &effective_path(agent, data))
        .ok_or_else(|| anyhow::anyhow!("npm not found"))?;
    let mut command = tokio::process::Command::new(npm);
    command
        .args(["install", "--prefix"])
        .arg(stage)
        .args(["--cache"])
        .arg(adapters.join("npm-cache"))
        .args([
            "--registry=https://registry.npmjs.org",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--save-exact",
            "--engine-strict",
        ])
        .arg(spec)
        .current_dir(stage)
        .env("PATH", effective_path(agent, data))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn()?;
    let _process = InstallProcess(child.id());
    let output = child.wait_with_output().await?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        crate::context::bounded(&String::from_utf8_lossy(&output.stderr), 2000)
    );
    Ok(())
}

const WHOLE_AGENT_SECS: u64 = 900;

/// Installs a PyPI package at one version into `stage/site` and writes the launcher that
/// runs its command from wherever the folder ends up. Wheels only: a source distribution
/// builds by running its own code, which is what `--ignore-scripts` refuses of npm.
async fn install_python(
    requirement: &str,
    binary: &str,
    stage: &Path,
    agent: &AgentConfig,
    data: &Path,
) -> anyhow::Result<()> {
    let uv = find("uv", &effective_path(agent, data)).ok_or_else(|| {
        anyhow::anyhow!("uv not found; install it (https://docs.astral.sh/uv/) and try again")
    })?;
    let mut command = tokio::process::Command::new(uv);
    command
        .args(["pip", "install", "--quiet", "--no-config", "--target"])
        .arg(stage.join("site"))
        .arg("--no-cache")
        .args([
            "--index-url",
            "https://pypi.org/simple",
            "--only-binary",
            ":all:",
        ])
        .arg(requirement)
        .current_dir(stage)
        .env("PATH", effective_path(agent, data))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn()?;
    let _process = InstallProcess(child.id());
    let output = child.wait_with_output().await?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        crate::context::bounded(&String::from_utf8_lossy(&output.stderr), 2000)
    );
    anyhow::ensure!(
        executable(&stage.join("site/bin").join(binary)),
        "the package installed no command named {binary}"
    );
    let launcher = stage.join("bin").join(binary);
    std::fs::create_dir_all(stage.join("bin"))?;
    // The package's own script names its interpreter; all it lacks is where the package is.
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\nhere=$(cd \"$(dirname \"$0\")/..\" && pwd)\n\
             PYTHONPATH=\"$here/site${{PYTHONPATH:+:$PYTHONPATH}}\" exec \"$here/site/bin/{binary}\" \"$@\"\n"
        ),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The most an adapter's archive may weigh. The largest in the ACP registry is a few hundred
/// megabytes; anything past this is not an agent.
const MAX_ARCHIVE: u64 = 1 << 30;

/// Downloads an archive, checks it against its pinned SHA-256 before anything reads it, and
/// unpacks it into `stage`. A file that is no archive is the executable itself.
async fn fetch_archive(archive: &crate::harness::Archive, stage: &Path) -> anyhow::Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let name = archive
        .archive
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let download = tempfile::NamedTempFile::new_in(stage)?;
    let client = reqwest::Client::builder()
        .user_agent(concat!("orochi/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .build()?;
    let mut response = client
        .get(&archive.archive)
        .send()
        .await?
        .error_for_status()?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut file = download.as_file();
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len() as u64;
        anyhow::ensure!(size <= MAX_ARCHIVE, "the archive is larger than 1 GiB");
        hasher.update(&chunk);
        file.write_all(&chunk)?;
    }
    file.sync_all()?;
    anyhow::ensure!(
        format!("{:x}", hasher.finalize()) == archive.sha256.to_ascii_lowercase(),
        "the archive does not match its pinned checksum; nothing was installed"
    );
    let unpack = |program: &'static str, arguments: Vec<std::ffi::OsString>| async move {
        let output = tokio::process::Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|error| anyhow::anyhow!("unpacking needs `{program}`: {error}"))?;
        anyhow::ensure!(
            output.status.success(),
            "unpacking failed: {}",
            crate::context::bounded(&String::from_utf8_lossy(&output.stderr), 500)
        );
        Ok(())
    };
    let path = download.path().as_os_str().to_owned();
    if name.ends_with(".zip") {
        unpack(
            "unzip",
            vec!["-q".into(), path, "-d".into(), stage.as_os_str().to_owned()],
        )
        .await?;
    } else if [".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".tar"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        unpack(
            "tar",
            vec![
                "-xf".into(),
                path,
                "-C".into(),
                stage.as_os_str().to_owned(),
            ],
        )
        .await?;
    } else {
        let target = stage.join(archive.cmd.trim_start_matches("./"));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(download.path(), &target)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let target = stage.join(archive.cmd.trim_start_matches("./"));
        if target.is_file() {
            let mode = target.metadata()?.permissions().mode();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode | 0o755))?;
        }
    }
    Ok(())
}
