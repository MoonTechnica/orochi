//! Plugins, made usable by every agent Orochi starts (the user's requirement, 2026-12-11).
//!
//! A plugin is a folder in Claude Code's plugin shape (`.claude-plugin/plugin.json` or a root
//! `plugin.json`, then `skills/`, `commands/`, `agents/`, hooks and an MCP file). What in it any
//! agent can use is taken: its **skills** and **commands** go into the skill list
//! (`skills.rs`), and its **MCP servers** into every session's servers (`McpConfig::plugins`).
//! Hooks, sub-agents, LSP servers and output styles are one CLI's own and are named as left out.
//!
//! Orochi's own live under `<data>/plugins/<name>`, installed from a folder or a Git address
//! (a marketplace's plugins chosen by name). With `extensions.machine`, the plugins Claude Code
//! has installed and enabled for the user are used as they are, where they are.
use crate::config::{Config, ExtensionsConfig, McpServerConfig, read_manifest};
use crate::skills::{self, Kind, Skill};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Plugin {
    /// `orochi/<name>` or Claude Code's `<name>@<marketplace>`; `plugin:<id>` is what
    /// `extensions.disabled` names.
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub root: PathBuf,
    /// `orochi` or `claude`.
    pub origin: String,
    pub skills: Vec<Skill>,
    #[serde(serialize_with = "server_names")]
    pub servers: Vec<McpServerConfig>,
    /// MCP servers in its file Orochi would not run, with why.
    pub refused: Vec<(String, String)>,
    /// What only one CLI can use, as `3 hooks`, `1 agent`.
    pub left_out: Vec<String>,
    pub enabled: bool,
}

/// Both the installed list and the result of an install cross the desktop boundary.
/// Only the host needs the launch arguments, environment, URLs and headers.
fn server_names<S: serde::Serializer>(
    servers: &[McpServerConfig],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Server<'a> {
        name: &'a str,
    }
    serializer.collect_seq(servers.iter().map(|server| Server { name: &server.name }))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub fn dir(data: &Path) -> PathBuf {
    data.join("plugins")
}

fn manifest(root: &Path) -> Value {
    for path in [
        root.join(".claude-plugin/plugin.json"),
        root.join("plugin.json"),
    ] {
        if let Ok(text) = read_manifest(&path)
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && value.is_object()
        {
            return value;
        }
    }
    Value::Null
}

/// A manifest field naming paths: a string or a list of them, relative to the plugin.
fn paths(root: &Path, value: &Value) -> Vec<PathBuf> {
    let list: Vec<&str> = match value {
        Value::String(s) => vec![s.as_str()],
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    list.into_iter()
        .map(|p| root.join(p.trim_start_matches("./")))
        // A manifest names its own files: nothing it names may lie outside the plugin.
        .filter(|p| {
            p.canonicalize()
                .ok()
                .zip(root.canonicalize().ok())
                .is_some_and(|(p, root)| p.starts_with(root))
        })
        .collect()
}

fn count(dir: &Path, extension: &str) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == extension))
                .count()
        })
        .unwrap_or(0)
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// One plugin folder, read.
fn plugin_name(root: &Path, id: &str, manifest: &Value) -> String {
    manifest["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map(String::from)
        .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| id.to_owned())
}

fn read_skills(root: &Path, id: &str, manifest: &Value, name: &str) -> Vec<Skill> {
    let skill_origin = format!("plugin:{id}");

    let mut skill_dirs = vec![root.join("skills")];
    skill_dirs.extend(paths(root, &manifest["skills"]));
    let mut skills: Vec<Skill> = Vec::new();
    for dir in skill_dirs {
        if dir.join("SKILL.md").is_file() {
            skills.extend(skills::read(&dir, &skill_origin, Kind::Skill, None));
        } else {
            skills.extend(skills::in_dir(&dir, &skill_origin));
        }
    }
    let mut command_dirs = vec![root.join("commands")];
    command_dirs.extend(paths(root, &manifest["commands"]));
    for dir in command_dirs {
        let files: Vec<PathBuf> = if dir.is_file() {
            vec![dir]
        } else {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|e| e.filter_map(|e| Some(e.ok()?.path())).collect())
                .unwrap_or_default();
            files.retain(|p| p.extension().is_some_and(|x| x == "md"));
            files.sort();
            files
        };
        for file in files {
            skills.extend(skills::read(
                &file,
                &skill_origin,
                Kind::Command,
                Some(name),
            ));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    skills.retain(|s| seen.insert(s.path.clone()));

    skills
}

fn read_servers(root: &Path, manifest: &Value) -> crate::mcp::Found {
    // The servers: what the manifest says inline or names, else the plugin's own file.
    match &manifest["mcpServers"] {
        Value::Object(_) => crate::mcp::plugin_servers(
            &serde_json::json!({"mcpServers": manifest["mcpServers"]}).to_string(),
            root,
        ),
        Value::String(_) | Value::Array(_) => paths(root, &manifest["mcpServers"])
            .iter()
            .filter_map(|p| read_manifest(p).ok())
            .map(|text| crate::mcp::plugin_servers(&text, root))
            .fold((vec![], vec![]), |(mut a, mut b), (c, d)| {
                a.extend(c);
                b.extend(d);
                (a, b)
            }),
        _ => [root.join(".mcp.json"), root.join("mcp.json")]
            .iter()
            .find_map(|p| read_manifest(p).ok())
            .map(|text| crate::mcp::plugin_servers(&text, root))
            .unwrap_or_default(),
    }
}

pub fn read(root: &Path, id: &str, origin: &str) -> Plugin {
    let manifest = manifest(root);
    let text = |key: &str| manifest[key].as_str().unwrap_or_default().to_owned();
    let name = plugin_name(root, id, &manifest);
    let skills = read_skills(root, id, &manifest, &name);
    let (servers, refused) = read_servers(root, &manifest);
    let mut left_out = Vec::new();
    let agents = count(&root.join("agents"), "md");
    if agents > 0 {
        left_out.push(plural(agents, "agent"));
    }
    let hooks = root.join("hooks/hooks.json").is_file() || !manifest["hooks"].is_null();
    if hooks {
        left_out.push("hooks".to_owned());
    }
    if !manifest["lspServers"].is_null() || root.join(".lsp.json").is_file() {
        left_out.push("LSP servers".to_owned());
    }
    if !manifest["outputStyles"].is_null() || root.join("output-styles").is_dir() {
        left_out.push("output styles".to_owned());
    }
    Plugin {
        id: id.to_owned(),
        name,
        description: text("description"),
        version: text("version"),
        root: root.to_path_buf(),
        origin: origin.to_owned(),
        skills,
        servers: servers.into_iter().map(|(server, _)| server).collect(),
        refused,
        left_out,
        enabled: true,
    }
}

#[derive(Deserialize)]
struct Installed {
    #[serde(default)]
    plugins: std::collections::BTreeMap<String, Vec<InstalledEntry>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledEntry {
    #[serde(default)]
    scope: String,
    install_path: PathBuf,
}

struct Root {
    path: PathBuf,
    id: String,
    origin: &'static str,
}

impl Root {
    fn enabled(&self, config: &ExtensionsConfig) -> bool {
        config.enabled(&format!("plugin:{}", self.id))
    }
}

/// The plugins Claude Code installed for the user and has not turned off. A plugin installed
/// for one project belongs to that project in Claude Code and is not used everywhere here.
fn claude(home: Option<&Path>) -> Vec<Root> {
    let Some(home) = home else {
        return vec![];
    };
    let Some(installed) = std::fs::read(home.join(".claude/plugins/installed_plugins.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Installed>(&b).ok())
    else {
        return vec![];
    };
    let enabled: Value = std::fs::read(home.join(".claude/settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|s| s["enabledPlugins"].clone())
        .unwrap_or(Value::Null);
    installed
        .plugins
        .into_iter()
        .filter(|(id, _)| enabled[id.as_str()].as_bool() != Some(false))
        .filter_map(|(id, entries)| {
            let entry = entries
                .into_iter()
                .find(|e| e.scope.is_empty() || e.scope == "user")?;
            entry.install_path.is_dir().then_some(Root {
                path: entry.install_path,
                id,
                origin: "claude",
            })
        })
        .collect()
}

/// Every plugin Orochi knows of, the turned-off ones marked.
pub fn all(data: &Path, config: &ExtensionsConfig) -> Vec<Plugin> {
    all_from(data, config, home().as_deref())
}

/// `all`, with the home folder Claude Code keeps its plugins in named.
pub fn all_from(data: &Path, config: &ExtensionsConfig, home: Option<&Path>) -> Vec<Plugin> {
    roots(data, config, home)
        .into_iter()
        .map(|root| {
            let mut plugin = read(&root.path, &root.id, root.origin);
            plugin.enabled = root.enabled(config);
            plugin
        })
        .collect()
}

/// Discover paths first. A normal run loads only enabled servers at startup,
/// and reads skill headers only when a selected session can actually use them.
fn roots(data: &Path, config: &ExtensionsConfig, home: Option<&Path>) -> Vec<Root> {
    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir(data)) {
        let mut roots: Vec<PathBuf> = entries
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.is_dir() && !is_hidden(p))
            .collect();
        roots.sort();
        for root in roots {
            let name = root.file_name().unwrap_or_default().to_string_lossy();
            found.push(Root {
                id: format!("orochi/{name}"),
                path: root,
                origin: "orochi",
            });
        }
    }
    if config.machine {
        found.extend(claude(home));
    }
    found
}

pub(crate) fn skills_from(
    data: &Path,
    config: &ExtensionsConfig,
    home: Option<&Path>,
) -> Vec<Skill> {
    roots(data, config, home)
        .into_iter()
        .filter(|root| root.enabled(config))
        .flat_map(|root| {
            let manifest = manifest(&root.path);
            let name = plugin_name(&root.path, &root.id, &manifest);
            read_skills(&root.path, &root.id, &manifest, &name)
        })
        .collect()
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

/// Gives a loaded configuration what its enabled plugins bring: their MCP servers, which every
/// session then gets beside the configured ones. Called wherever a run's configuration is loaded.
pub fn apply(config: &mut Config, data: &Path) {
    apply_from(config, data, home().as_deref());
}

pub fn apply_from(config: &mut Config, data: &Path, home: Option<&Path>) {
    config.mcp.plugins = roots(data, &config.extensions, home)
        .into_iter()
        .filter(|root| root.enabled(&config.extensions))
        .flat_map(|root| {
            let (servers, _) = read_servers(&root.path, &manifest(&root.path));
            servers.into_iter().map(move |(s, _)| (root.id.clone(), s))
        })
        .collect();
}

/// A plugin a marketplace offers.
#[derive(Debug, Clone, Serialize)]
pub struct Offer {
    pub name: String,
    pub description: String,
}

/// What installing from an address did: installed one, or found a marketplace whose plugins
/// are to be chosen from.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Installed { plugin: Box<Plugin> },
    Choose { offers: Vec<Offer> },
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.')
}

fn is_remote(source: &str) -> bool {
    source.starts_with("https://")
        || source.starts_with("http://")
        || source.starts_with("git@")
        || source.starts_with("ssh://")
        || source.starts_with("file://")
}

/// `owner/repo` is GitHub's, as Claude Code reads it.
fn address(source: &str) -> String {
    let source = source.trim();
    let shorthand = !is_remote(source)
        && !source.starts_with('/')
        && !source.starts_with('~')
        && !source.starts_with('.')
        && source.split('/').count() == 2
        && !Path::new(source).exists();
    if shorthand {
        format!("https://github.com/{source}.git")
    } else {
        source.to_owned()
    }
}

fn clone(url: &str, into: &Path) -> Result<()> {
    let output = std::process::Command::new("git")
        .args(["clone", "--depth", "1", "--quiet", "--", url])
        .arg(into)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .context("git could not be run")?;
    ensure!(
        output.status.success(),
        "git could not fetch {url}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Installs a plugin from a folder or a Git address. A marketplace (one with
/// `.claude-plugin/marketplace.json`) installs the plugin named, and without a name lists what
/// it offers unless it offers only one.
pub fn install(data: &Path, source: &str, plugin: Option<&str>) -> Result<Outcome> {
    let source = address(source);
    let staging = tempfile::Builder::new().prefix(".staging-").tempdir_in({
        std::fs::create_dir_all(dir(data))?;
        dir(data)
    })?;
    let fetched = if is_remote(&source) {
        let into = staging.path().join("source");
        clone(&source, &into)?;
        into
    } else {
        let path = PathBuf::from(source.replacen(
            '~',
            &home().unwrap_or_default().display().to_string(),
            1,
        ));
        ensure!(path.is_dir(), "{} is not a folder", path.display());
        path
    };
    let marketplace = fetched.join(".claude-plugin/marketplace.json");
    let root = if marketplace.is_file() {
        let listing: Value = serde_json::from_str(&read_manifest(&marketplace)?)
            .context("the marketplace's list could not be read")?;
        let offered: Vec<&Value> = listing["plugins"]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let chosen = match plugin {
            Some(name) => offered
                .iter()
                .find(|p| p["name"].as_str() == Some(name))
                .with_context(|| format!("the marketplace offers no plugin named {name}"))?,
            None if offered.len() == 1 => &offered[0],
            None => {
                return Ok(Outcome::Choose {
                    offers: offered
                        .iter()
                        .filter_map(|p| {
                            Some(Offer {
                                name: p["name"].as_str()?.to_owned(),
                                description: p["description"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned(),
                            })
                        })
                        .collect(),
                });
            }
        };
        let base = listing["metadata"]["pluginRoot"].as_str().unwrap_or("");
        match &chosen["source"] {
            Value::String(relative) => {
                let path = fetched
                    .join(base.trim_start_matches("./"))
                    .join(relative.trim_start_matches("./"));
                let real = path
                    .canonicalize()
                    .context("the plugin's folder is not in the marketplace")?;
                ensure!(
                    real.starts_with(fetched.canonicalize()?),
                    "the plugin's folder is outside the marketplace"
                );
                real
            }
            Value::Object(spec) => {
                let url = match spec.get("source").and_then(Value::as_str) {
                    Some("github") => format!(
                        "https://github.com/{}.git",
                        spec.get("repo")
                            .and_then(Value::as_str)
                            .context("no repo named")?
                    ),
                    Some("url" | "git") => spec
                        .get("url")
                        .and_then(Value::as_str)
                        .context("no url named")?
                        .to_owned(),
                    other => bail!("a plugin source of kind {other:?} is not supported"),
                };
                let into = staging.path().join("plugin");
                clone(&url, &into)?;
                match spec.get("path").and_then(Value::as_str) {
                    Some(sub) => {
                        let path = into.join(sub.trim_start_matches("./")).canonicalize()?;
                        ensure!(
                            path.starts_with(into.canonicalize()?),
                            "the plugin's folder is outside its checkout"
                        );
                        path
                    }
                    None => into,
                }
            }
            _ => bail!("the marketplace does not say where the plugin is"),
        }
    } else {
        fetched
    };
    let found = read(&root, "", "orochi");
    let name = found.name.clone();
    ensure!(
        valid_name(&name),
        "the plugin's name ({name}) is not one Orochi can keep"
    );
    ensure!(
        !found.skills.is_empty() || !found.servers.is_empty(),
        "{name} has no skills, commands or MCP servers that another agent could use"
    );
    let target = dir(data).join(&name);
    let copied = staging.path().join("ready");
    skills::copy_tree(&root, &copied)?;
    std::fs::write(
        copied.join(".orochi-source.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"source": source, "plugin": plugin}))?,
    )?;
    // Keep the previous version visible during the entire copy. Only the final two
    // renames contend with other installers, including an install from the current copy.
    let _lock = crate::config::Config::lock(&target)?;
    let replaced = staging.path().join("old");
    if target.try_exists()? {
        std::fs::rename(&target, &replaced)?;
    }
    if let Err(error) = std::fs::rename(&copied, &target) {
        if replaced.exists() && std::fs::rename(&replaced, &target).is_err() {
            let backup = staging.keep().join("old");
            bail!(
                "plugin update failed ({error}); previous copy preserved at {}",
                backup.display()
            );
        }
        return Err(error.into());
    }
    Ok(Outcome::Installed {
        plugin: Box::new(read(&target, &format!("orochi/{name}"), "orochi")),
    })
}

/// Removes one of Orochi's own plugins. Claude Code's are turned off instead.
pub fn remove(data: &Path, name: &str) -> Result<()> {
    ensure!(valid_name(name), "no such plugin");
    let target = dir(data).join(name);
    let _lock = Config::lock(&target)?;
    ensure!(target.is_dir(), "no plugin of Orochi's is named {name}");
    std::fs::remove_dir_all(target)?;
    Ok(())
}
