//! Settings → MCP servers, Skills and Plugins: what Orochi gives every agent it starts,
//! whichever CLI it is (`orochi::skills`, `orochi::plugins`, `orochi::mcp`). The window reads
//! and writes the same files the CLI does; nothing here is the window's own.
use anyhow::{Context, Result, bail};
use orochi::config::{Config, McpServerConfig, McpTransport};
use orochi::mcp::{Approval, Source};
use serde::{Deserialize, Serialize};
use std::path::Path;

const REDACTED: &str = "[redacted]";

#[derive(Debug, Serialize)]
pub struct McpRow {
    pub name: String,
    /// `config`, `plugin` or `repository`.
    pub from: String,
    /// The plugin that brings it, or the repository's folder.
    pub owner: Option<String>,
    #[serde(rename = "type")]
    pub transport: McpTransport,
    pub command: String,
    pub args: Vec<String>,
    pub url: String,
    /// Names only: values are secrets and are shown as `[redacted]`.
    pub env: Vec<String>,
    pub headers: Vec<String>,
    /// `stdio`, `configured`, `signed_in`, `stale`, `needs_sign_in`, `open`, `unreachable`.
    pub state: String,
    pub detail: Option<String>,
    /// For a repository's own server: `approved`, `pending` or `rejected`, and the definition
    /// an approval is for.
    pub approval: Option<String>,
    pub digest: Option<String>,
    /// An agent added it in a conversation (`orochi::extend`).
    pub by_agent: bool,
}

#[derive(Debug, Serialize)]
pub struct McpList {
    pub servers: Vec<McpRow>,
    pub notes: Vec<String>,
}

fn load(config: &Path, data: &Path) -> Config {
    let mut loaded = Config::load(config).unwrap_or_default();
    orochi::plugins::apply(&mut loaded, data);
    loaded
}

/// Every server a session in `root` would be given — configured, from plugins, and the
/// repository's own `.mcp.json` with what was decided about each — and whether it is signed in.
pub async fn mcp_list(config: &Path, data: &Path, root: Option<&Path>) -> Result<McpList> {
    let loaded = load(config, data);
    let (root, choices) = match root {
        Some(root) => {
            let store = orochi::storage::Store::open(data)?;
            let repository = store.repository_id(root)?;
            (root.to_path_buf(), orochi::mcp::choices(data, &repository))
        }
        // No project: only what is everyone's, never some folder's `.mcp.json`.
        None => (data.join("no-project"), Default::default()),
    };
    let (inventory, notes) = orochi::mcp::inventory(&loaded.mcp, &root, &choices);
    let vault = orochi::mcp::oauth::Vault::new(data, &loaded.mcp);
    let mut servers = Vec::new();
    for (server, source) in inventory {
        let state = orochi::mcp::oauth::state(&server, &vault).await;
        use orochi::mcp::oauth::State;
        let (state, detail) = match state {
            State::Stdio => ("stdio", None),
            State::Configured => ("configured", None),
            State::SignedIn { .. } => ("signed_in", None),
            State::Stale => ("stale", None),
            State::NeedsSignIn => ("needs_sign_in", None),
            State::Open => ("open", None),
            State::Unreachable(why) => ("unreachable", Some(why)),
        };
        let (from, owner, approval, digest) = match source {
            Source::Configured => ("config", None, None, None),
            Source::Plugin(id) => ("plugin", Some(id), None, None),
            Source::Repository { approval, digest } => (
                "repository",
                Some(root.display().to_string()),
                Some(
                    match approval {
                        Approval::Approved => "approved",
                        Approval::Pending => "pending",
                        Approval::Rejected => "rejected",
                    }
                    .to_owned(),
                ),
                Some(digest),
            ),
        };
        let by_agent = from == "config"
            && orochi::extend::by_agent(data, orochi::extend::Kind::McpServer, &server.name);
        servers.push(McpRow {
            name: server.name,
            from: from.to_owned(),
            owner,
            transport: server.transport,
            command: server.command,
            args: server.args,
            url: server.url,
            env: server.env.into_keys().collect(),
            headers: server.headers.into_keys().collect(),
            state: state.to_owned(),
            detail,
            approval,
            digest,
            by_agent,
        });
    }
    Ok(McpList { servers, notes })
}

/// A configured server as the form edits it: secrets as `[redacted]` unless the person typed
/// a new one.
#[derive(Debug, Deserialize, Serialize)]
pub struct McpForm {
    pub name: String,
    #[serde(rename = "type")]
    pub transport: McpTransport,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
}

/// One configured server, for the form: its values with every secret redacted.
pub fn mcp_get(config: &Path, name: &str) -> Result<McpForm> {
    let loaded = Config::load(config).unwrap_or_default();
    let server = loaded
        .mcp
        .servers
        .into_iter()
        .find(|s| s.name == name)
        .with_context(|| format!("no configured server is named {name}"))?;
    Ok(McpForm {
        name: server.name,
        transport: server.transport,
        command: server.command,
        args: server.args,
        env: server
            .env
            .into_keys()
            .map(|k| (k, REDACTED.to_owned()))
            .collect(),
        url: server.url,
        headers: server
            .headers
            .into_keys()
            .map(|k| (k, REDACTED.to_owned()))
            .collect(),
    })
}

/// Adds a server, or replaces the one named `original`, after the same check every source of
/// servers passes. A value left `[redacted]` keeps what the file had.
pub fn mcp_save(config: &Path, original: Option<&str>, form: McpForm) -> Result<()> {
    Config::edit(config, &Config::default(), |loaded| {
        let before =
            original.and_then(|o| loaded.mcp.servers.iter().find(|s| s.name == o).cloned());
        let keep = |pairs: Vec<(String, String)>,
                    old: Option<&std::collections::BTreeMap<String, String>>|
         -> Result<std::collections::BTreeMap<String, String>> {
            pairs
                .into_iter()
                .filter(|(k, _)| !k.trim().is_empty())
                .map(|(k, v)| {
                    let k = k.trim().to_owned();
                    if v == REDACTED {
                        let kept = old
                            .and_then(|o| o.get(&k).cloned())
                            .with_context(|| format!("type a value for {k}"))?;
                        Ok((k, kept))
                    } else {
                        Ok((k, v))
                    }
                })
                .collect()
        };
        let server = McpServerConfig {
            name: form.name.trim().to_owned(),
            transport: form.transport,
            command: form.command.trim().to_owned(),
            args: form.args.into_iter().filter(|a| !a.is_empty()).collect(),
            env: keep(form.env, before.as_ref().map(|b| &b.env))?,
            url: form.url.trim().to_owned(),
            headers: keep(form.headers, before.as_ref().map(|b| &b.headers))?,
            oauth_client_id: before.map(|b| b.oauth_client_id).unwrap_or_default(),
        };
        if server.name.is_empty() {
            bail!("name the server");
        }
        orochi::mcp::check(&server)?;
        let clash = loaded
            .mcp
            .servers
            .iter()
            .any(|s| s.name == server.name && Some(s.name.as_str()) != original);
        if clash {
            bail!("a server named {} is already configured", server.name);
        }
        match original.and_then(|o| loaded.mcp.servers.iter().position(|s| s.name == o)) {
            Some(at) => loaded.mcp.servers[at] = server,
            None => loaded.mcp.servers.push(server),
        }
        Ok(())
    })
}

pub fn mcp_remove(config: &Path, data: &Path, name: &str) -> Result<()> {
    let loaded = Config::load(config).unwrap_or_default();
    Config::edit(config, &Config::default(), |loaded| {
        let before = loaded.mcp.servers.len();
        loaded.mcp.servers.retain(|s| s.name != name);
        if loaded.mcp.servers.len() == before {
            bail!("no configured server is named {name}");
        }
        Ok(())
    })?;
    // Its token goes with it.
    let _ = orochi::mcp::oauth::Vault::new(data, &loaded.mcp).forget(name);
    Ok(())
}

fn find(config: &Path, data: &Path, name: &str) -> Result<(McpServerConfig, Config)> {
    let loaded = load(config, data);
    let server = loaded
        .mcp
        .servers
        .iter()
        .cloned()
        .chain(loaded.mcp.plugins.iter().map(|(_, s)| s.clone()))
        .find(|s| s.name == name)
        .with_context(|| format!("no server is named {name}"))?;
    Ok((server, loaded))
}

/// Signs in to a remote server in the browser; the token is Orochi's, for every agent.
pub async fn mcp_login(config: &Path, data: &Path, name: &str) -> Result<()> {
    let (server, loaded) = find(config, data, name)?;
    let vault = orochi::mcp::oauth::Vault::new(data, &loaded.mcp);
    let pending = orochi::mcp::oauth::begin(&server, &vault).await?;
    pending.open_browser();
    pending.finish(&vault).await
}

pub fn mcp_logout(config: &Path, data: &Path, name: &str) -> Result<bool> {
    let loaded = Config::load(config).unwrap_or_default();
    orochi::mcp::oauth::Vault::new(data, &loaded.mcp).forget(name)
}

/// Approves or refuses one of a repository's own servers, as the console asks.
pub fn mcp_decide(data: &Path, root: &Path, name: &str, digest: &str, use_it: bool) -> Result<()> {
    let store = orochi::storage::Store::open(data)?;
    let repository = store.repository_id(root)?;
    orochi::mcp::decide(
        data,
        &repository,
        name,
        digest,
        if use_it {
            orochi::mcp::Decision::Use
        } else {
            orochi::mcp::Decision::Refuse
        },
    )
}

/// Only the dedicated editor reads local instructions and hook arguments.
pub fn profiles(config: &Path) -> Result<Vec<orochi::profiles::Profile>> {
    Ok(Config::load(config)?.profiles)
}

/// Order is significant. Save just this section and reject a stale edit, including
/// one made in the CLI while the user had a form open.
pub fn save_profiles(
    config: &Path,
    expected: &[orochi::profiles::Profile],
    profiles: Vec<orochi::profiles::Profile>,
) -> Result<()> {
    Config::edit(config, &Config::default(), |loaded| {
        if loaded.profiles != expected {
            bail!("Execution profiles changed. Reload the profiles before saving.");
        }
        loaded.profiles = profiles;
        Ok(())
    })
}

#[derive(Default, Deserialize)]
pub struct PreviewRequest {
    pub root: std::path::PathBuf,
    pub task: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub mode: Option<String>,
    #[serde(default)]
    pub read_only: bool,
}

/// Only an offline CLI preview. Bind IDs to their flags and always end option
/// parsing before the task, even when an ID or pasted task starts with a dash.
pub fn preview_profile(
    binary: &Path,
    config: &Path,
    data: &Path,
    request: &PreviewRequest,
) -> Result<serde_json::Value> {
    if request.task.trim().is_empty() {
        bail!("Enter a task to preview");
    }
    let mut command = std::process::Command::new(binary);
    command
        .arg("--config")
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("--cwd")
        .arg(&request.root)
        .args(["--dry-run", "--offline", "--json"]);
    if let Some(agent) = &request.agent {
        command.arg(format!("--agent={agent}"));
    }
    if let Some(model) = &request.model {
        command.arg(format!("--model={model}"));
    }
    if let Some(level) = &request.reasoning {
        command.arg(format!("--reasoning={level}"));
    }
    if let Some(mode) = &request.mode {
        command.arg(format!("--mode={mode}"));
    }
    if request.read_only {
        command.arg("--preview-read-only");
    }
    let output = command
        .arg("--")
        .arg(&request.task)
        .stdin(std::process::Stdio::null())
        .output()
        .context("starting offline preview")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    serde_json::from_slice(&output.stdout).context("reading the offline plan")
}

#[derive(Debug, Serialize)]
pub struct Extensions {
    /// Whether this machine's CLIs' own skills and plugins are used.
    pub machine: bool,
    pub skills: Vec<orochi::skills::Skill>,
    pub plugins: Vec<orochi::plugins::Plugin>,
    /// What agents added, by `skill:<name>` / `plugin:<name>`.
    pub by_agent: Vec<String>,
}

pub fn extensions(config: &Path, data: &Path) -> Extensions {
    let loaded = Config::load(config).unwrap_or_default();
    let plugins = orochi::plugins::all(data, &loaded.extensions);
    Extensions {
        machine: loaded.extensions.machine,
        skills: orochi::skills::with_plugins(data, &loaded.extensions, &plugins),
        plugins,
        by_agent: orochi::extend::added(data)
            .into_iter()
            .filter_map(|a| match a.kind {
                orochi::extend::Kind::Skill => Some(format!("skill:{}", a.name)),
                orochi::extend::Kind::Plugin => Some(format!("plugin:{}", a.name)),
                orochi::extend::Kind::McpServer => None,
            })
            .collect(),
    }
}

/// Turns a skill or a plugin (`skill:…` / `plugin:…`) on or off.
pub fn toggle(config: &Path, id: &str, on: bool) -> Result<()> {
    if !(id.starts_with("skill:") || id.starts_with("plugin:")) {
        bail!("not a skill or a plugin");
    }
    Config::edit(config, &Config::default(), |loaded| {
        loaded.extensions.set(id, on);
        Ok(())
    })
}

pub fn set_machine(config: &Path, on: bool) -> Result<()> {
    Config::edit(config, &Config::default(), |loaded| {
        loaded.extensions.machine = on;
        Ok(())
    })
}
