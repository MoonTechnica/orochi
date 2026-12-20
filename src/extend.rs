//! What a conversation's lead, Orochi Brain among them, may add to Orochi itself: MCP servers,
//! skills and plugins, the same things Settings adds, so every agent Orochi starts has them
//! whichever CLI runs the work (the user's requirement, 2026-12-11).
//!
//! A skill is text and is written on the agent's word. A server or a plugin runs programs on
//! this machine in every project from then on, so it is added only when the person asked for
//! it in the conversation: `decision::asked_for` reads what they wrote, and nothing waits on
//! them but a sign-in the server itself needs.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{Config, McpServerConfig, McpTransport};

/// What an agent may add or take away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Skill,
    McpServer,
    Plugin,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Kind::Skill => "skill",
            Kind::McpServer => "mcp_server",
            Kind::Plugin => "plugin",
        }
    }
}

/// One thing an agent added, kept so Settings can say who added it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Added {
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub thread: Option<String>,
    pub at: i64,
}

fn ledger(data: &Path) -> std::path::PathBuf {
    data.join("extensions").join("added.json")
}

/// Whether an agent added the one of this kind and name.
pub fn by_agent(data: &Path, kind: Kind, name: &str) -> bool {
    added(data).iter().any(|a| a.kind == kind && a.name == name)
}

/// Everything agents added that is still there.
pub fn added(data: &Path) -> Vec<Added> {
    std::fs::read_to_string(ledger(data))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_ledger(data: &Path, entries: &[Added]) -> Result<()> {
    let path = ledger(data);
    std::fs::create_dir_all(path.parent().expect("parent"))?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(entries)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn record(data: &Path, kind: Kind, name: &str, thread: Option<&str>) {
    let mut entries = added(data);
    entries.retain(|e| !(e.kind == kind && e.name == name));
    entries.push(Added {
        kind,
        name: name.to_owned(),
        thread: thread.map(str::to_owned),
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or_default(),
    });
    let _ = write_ledger(data, &entries);
}

/// Takes one off the record, however it was removed.
pub fn forget(data: &Path, kind: Kind, name: &str) {
    let mut entries = added(data);
    let before = entries.len();
    entries.retain(|e| !(e.kind == kind && e.name == name));
    if entries.len() != before {
        let _ = write_ledger(data, &entries);
    }
}

/// Whether adding or removing this needs the person to have asked for it.
pub fn needs_asking(request: &str, payload: &Value) -> bool {
    match request {
        "add_skill" => false,
        "remove_extension" => payload["kind"].as_str() != Some("skill"),
        _ => true,
    }
}

/// What the request would do, in a line the person's words are read against. It is the
/// agent's text, so it is shown as what is being asked about, never as instructions.
pub fn describe(request: &str, payload: &Value) -> String {
    let text = |key: &str| payload[key].as_str().unwrap_or("").trim().to_owned();
    match request {
        "add_mcp_server" => {
            let server = &payload["server"];
            let name = server["name"].as_str().unwrap_or("");
            let target = server["url"]
                .as_str()
                .filter(|u| !u.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let mut line = server["command"].as_str().unwrap_or("").to_owned();
                    for arg in server["args"].as_array().into_iter().flatten() {
                        line.push(' ');
                        line.push_str(arg.as_str().unwrap_or(""));
                    }
                    line
                });
            format!("add the MCP server \"{name}\" ({target}) to Orochi for every agent")
        }
        "install_plugin" => {
            let plugin = text("plugin");
            if plugin.is_empty() {
                format!("install the plugin from {} into Orochi", text("source"))
            } else {
                format!(
                    "install the plugin \"{plugin}\" from {} into Orochi",
                    text("source")
                )
            }
        }
        "remove_extension" => format!(
            "remove the {} \"{}\" from Orochi",
            text("kind").replace('_', " "),
            text("name")
        ),
        _ => format!("add the skill \"{}\" to Orochi", text("name")),
    }
}

/// The shared catalog before per-route profile filters, including additions made by agents.
pub fn list(config: &Config, data: &Path) -> Value {
    let by_agents = added(data);
    let by_agent =
        |kind: Kind, name: &str| by_agents.iter().any(|a| a.kind == kind && a.name == name);
    let servers: Vec<Value> = config
        .mcp
        .servers
        .iter()
        .map(|s| {
            json!({"name": s.name, "type": s.transport, "from": "settings",
                   "added_by_agent": by_agent(Kind::McpServer, &s.name)})
        })
        .chain(config.mcp.plugins.iter().map(|(plugin, s)| {
            json!({"name": s.name, "type": s.transport, "from": format!("plugin {plugin}")})
        }))
        .collect();
    let plugins = crate::plugins::all(data, &config.extensions);
    let skills: Vec<Value> = crate::skills::with_plugins(data, &config.extensions, &plugins)
        .into_iter()
        .map(|s| {
            json!({"name": s.name, "description": s.description, "from": s.origin,
                   "enabled": s.enabled,
                   "added_by_agent": s.origin == "orochi" && by_agent(Kind::Skill, &s.name)})
        })
        .collect();
    let plugins: Vec<Value> = plugins
        .into_iter()
        .map(|p| {
            json!({"name": p.name, "id": p.id, "description": p.description, "from": p.origin,
                   "enabled": p.enabled,
                   "added_by_agent": by_agent(Kind::Plugin, &p.name)})
        })
        .collect();
    json!({"mcp_servers": servers, "skills": skills, "plugins": plugins})
}

/// Writes a skill of Orochi's own.
pub fn add_skill(data: &Path, payload: &Value, thread: Option<&str>) -> Result<Value> {
    let text = |key: &str| payload[key].as_str().unwrap_or("").trim().to_owned();
    let skill = crate::skills::create(data, &text("name"), &text("description"), &text("body"))?;
    record(data, Kind::Skill, &skill.name, thread);
    Ok(json!({"added": {"skill": skill.name, "path": skill.path},
              "note": "Every agent Orochi starts from now on is offered it."}))
}

/// Adds a server to the user's configuration after the check every source of servers passes.
pub fn add_server(
    config_path: &Path,
    data: &Path,
    payload: &Value,
    thread: Option<&str>,
) -> Result<McpServerConfig> {
    let mut server: McpServerConfig = serde_json::from_value(payload["server"].clone())
        .context("the server is not in the shape add_mcp_server describes")?;
    server.name = server.name.trim().to_owned();
    server.command = server.command.trim().to_owned();
    server.url = server.url.trim().to_owned();
    ensure!(
        !server.name.is_empty()
            && server.name.len() <= 64
            && server
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "a server's name is letters, digits, - _ and ."
    );
    match server.transport {
        McpTransport::Stdio => {
            ensure!(!server.command.is_empty(), "a stdio server needs a command")
        }
        McpTransport::Http | McpTransport::Sse => {
            ensure!(!server.url.is_empty(), "an http or sse server needs a url")
        }
    }
    crate::mcp::check(&server)?;
    let added = server.clone();
    Config::edit(config_path, &Config::default(), |loaded| {
        if loaded.mcp.servers.iter().any(|s| s.name == added.name) {
            bail!(
                "a server named {} is already configured; remove it first to replace it",
                added.name
            );
        }
        loaded.mcp.servers.push(added.clone());
        Ok(())
    })?;
    record(data, Kind::McpServer, &server.name, thread);
    Ok(server)
}

/// Installs a plugin into Orochi's own, or says what a marketplace offers to choose from.
pub fn install_plugin(data: &Path, payload: &Value, thread: Option<&str>) -> Result<Value> {
    let source = payload["source"].as_str().unwrap_or("").trim();
    ensure!(!source.is_empty(), "say where the plugin is");
    let plugin = payload["plugin"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    match crate::plugins::install(data, source, plugin)? {
        crate::plugins::Outcome::Installed { plugin } => {
            record(data, Kind::Plugin, &plugin.name, thread);
            Ok(json!({
                "installed": plugin.name,
                "skills": plugin.skills.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                "mcp_servers": plugin.servers.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                "left_out": plugin.left_out,
                "note": "Its skills and MCP servers are available subject to execution profiles. Items marked left out are specific to one CLI."
            }))
        }
        crate::plugins::Outcome::Choose { offers } => Ok(json!({
            "choose": offers,
            "note": "This address offers several plugins: call install_plugin again with plugin set to one of these names."
        })),
    }
}

/// Removes something of Orochi's own. Another CLI's skill or plugin is never deleted here.
pub fn remove(config_path: &Path, config: &Config, data: &Path, payload: &Value) -> Result<Value> {
    let name = payload["name"].as_str().unwrap_or("").trim().to_owned();
    ensure!(!name.is_empty(), "name what to remove");
    let kind = match payload["kind"].as_str() {
        Some("skill") => Kind::Skill,
        Some("mcp_server") => Kind::McpServer,
        Some("plugin") => Kind::Plugin,
        _ => bail!("kind is skill, mcp_server or plugin"),
    };
    match kind {
        Kind::Skill => crate::skills::remove(data, &name)?,
        Kind::Plugin => crate::plugins::remove(data, &name)?,
        Kind::McpServer => {
            Config::edit(config_path, &Config::default(), |loaded| {
                let before = loaded.mcp.servers.len();
                loaded.mcp.servers.retain(|s| s.name != name);
                ensure!(
                    loaded.mcp.servers.len() != before,
                    "no server of Orochi's is named {name}"
                );
                Ok(())
            })?;
            // Its token goes with it.
            let _ = crate::mcp::oauth::Vault::new(data, &config.mcp).forget(&name);
        }
    }
    forget(data, kind, &name);
    Ok(json!({"removed": {"kind": kind.key(), "name": name}}))
}

/// What the agent is told once a server is added: whether the person must sign in first.
pub async fn after_adding(config: &Config, data: &Path, server: &McpServerConfig) -> Value {
    let vault = crate::mcp::oauth::Vault::new(data, &config.mcp);
    let sign_in = matches!(
        crate::mcp::oauth::state(server, &vault).await,
        crate::mcp::oauth::State::NeedsSignIn | crate::mcp::oauth::State::Stale
    );
    if sign_in {
        json!({"added": server.name, "needs_sign_in": true,
               "note": format!("The server needs the person to sign in before any agent can use it. Mention @you and ask them to sign in to \"{}\" from Settings → MCP servers in the Orochi window (or `orochi mcp login {}` in a terminal); nothing else is needed from them.", server.name, server.name)})
    } else {
        json!({"added": server.name,
               "note": "Every agent Orochi starts from now on is given it, from the next turn."})
    }
}
