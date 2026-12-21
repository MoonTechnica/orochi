//! ACP agents already on this machine, found without being asked for (`orochi agents detect`).
//!
//! The ACP registry says what each agent's command is called. One whose command is on the
//! search path gets a descriptor that starts it where it is — nothing is installed — and is
//! listed with the presets, **off**: a program found by its name has not been chosen by
//! anyone, so it is routed to only once the person turns it on (`orochi roster set <id>`, the
//! window's checkbox). The harnesses bundled as presets are the ones on by default.
use super::{AcpVersion, Harness, Listed, Set, registry};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const EVERY_SECS: i64 = 24 * 60 * 60;

/// When the machine was last looked over, and what the person removed: an agent taken out by
/// hand is not put back by the next look.
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    at: i64,
    #[serde(default)]
    dismissed: Vec<String>,
}
fn state_path(data: &Path) -> PathBuf {
    super::directory(data).join("detected.json")
}
fn state(data: &Path) -> State {
    std::fs::read(state_path(data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
fn keep(data: &Path, state: &State) -> Result<()> {
    std::fs::create_dir_all(super::directory(data))?;
    std::fs::write(state_path(data), serde_json::to_vec_pretty(state)?)?;
    Ok(())
}
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A detected agent the person removed stays removed.
pub fn dismiss(data: &Path, id: &str) -> Result<()> {
    let mut state = state(data);
    if !state.dismissed.iter().any(|d| d == id) {
        state.dismissed.push(id.to_owned());
    }
    keep(data, &state)
}

/// How an entry's agent is started where it is already installed.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Found {
    pub command: String,
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "AcpVersion::is_v1")]
    pub acp_version: AcpVersion,
}

/// A compact list of known ACP launch commands for the first offline scan.
/// Versions identify the source metadata, never a version of a local binary.
/// No downloads or package installation are possible from this list.
#[derive(Deserialize)]
struct Local {
    id: String,
    name: String,
    // Only a registry entry has a release pin. The additional commands
    // have upstream setup instructions and are for local discovery only.
    version: Option<String>,
    docs: String,
    #[serde(default)]
    alternate_commands: Vec<String>,
    #[serde(default)]
    variants: Vec<Found>,
    #[serde(default)]
    platform_commands: BTreeMap<String, String>,
    #[serde(flatten)]
    launch: Found,
}

impl Local {
    fn alternatives(&self) -> impl Iterator<Item = &String> {
        self.alternate_commands
            .iter()
            .chain(super::platform().and_then(|platform| self.platform_commands.get(&platform)))
    }

    fn find(&self, installed: &dyn Fn(&str) -> bool) -> Option<Found> {
        let command = std::iter::once(&self.launch.command)
            .chain(self.alternatives())
            .find(|name| installed(name));
        let Some(command) = command else {
            return self
                .variants
                .iter()
                .find(|v| installed(&v.command))
                .cloned();
        };
        Some(Found {
            command: command.clone(),
            ..self.launch.clone()
        })
    }
}

fn commands() -> &'static [Local] {
    static COMMANDS: OnceLock<Vec<Local>> = OnceLock::new();
    COMMANDS.get_or_init(|| {
        let mut commands: Vec<Local> =
            serde_json::from_str(include_str!("../../harnesses/acp-commands.json"))
                .expect("bundled ACP commands");
        let additional: Vec<Local> =
            serde_json::from_str(include_str!("../../harnesses/acp-agents.json"))
                .expect("additional ACP agent commands");
        commands.extend(additional);
        commands
    })
}

/// A reviewed alias that points at exactly the same native CLI. This lets a
/// login use the very same executable the user detected, even when the other
/// name is absent from PATH.
pub(crate) fn primary_for_alias(id: &str, name: &str) -> Option<&'static str> {
    let row = commands().iter().find(|c| c.id == id)?;
    row.alternatives()
        .any(|alias| alias == name)
        .then_some(row.launch.command.as_str())
}

/// A reviewed command, independent of what has been found, installed or
/// checked on this machine. Only the live registry provides install pins.
#[derive(Debug, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    /// The searchable name from the ACP manual setup directory. It can
    /// differ from both a registry name and the local executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_name: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub alternate_commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Found>,
    #[serde(default)]
    pub acp_version: AcpVersion,
    /// An incomplete command is a setup template, never a detection rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    #[serde(default)]
    pub registry_ids: Vec<String>,
    pub docs: String,
}

impl CatalogEntry {
    pub(crate) fn launch(&self) -> String {
        std::iter::once(&self.command)
            .chain(&self.args)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        [&self.id, &self.name, &self.launch()]
            .into_iter()
            .chain(self.directory_name.iter())
            .chain(&self.alternate_commands)
            .chain(&self.registry_ids)
            .any(|name| name.to_lowercase().contains(&query))
            || self.variants.iter().any(|v| {
                format!("{} {}", v.command, v.args.join(" "))
                    .to_lowercase()
                    .contains(&query)
            })
    }
}

/// The same offline list for the terminal and desktop. Never includes a
/// user-supplied command, environment, path or credential.
pub fn catalog() -> Vec<CatalogEntry> {
    let mut rows: Vec<_> = Set::bundled()
        .all()
        .iter()
        .map(|h| CatalogEntry {
            id: h.id.clone(),
            name: h.title().into(),
            directory_name: None,
            command: h.command.clone(),
            args: h.args.clone(),
            acp_version: h.acp_version,
            variants: Vec::new(),
            setup: None,
            alternate_commands: h.aliases.clone(),
            registry_ids: registry::published_ids(&h.id),
            docs: h
                .install
                .docs
                .as_ref()
                .or(h.sources.first())
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    rows.extend(commands().iter().map(|local| CatalogEntry {
        id: local.id.clone(),
        name: local.name.clone(),
        directory_name: None,
        command: local.launch.command.clone(),
        args: local.launch.args.clone(),
        acp_version: local.launch.acp_version,
        variants: local.variants.clone(),
        setup: None,
        alternate_commands: local.alternatives().cloned().collect(),
        registry_ids: if local.version.is_some() {
            registry::published_ids(&local.id)
        } else {
            vec![]
        },
        docs: local.docs.clone(),
    }));
    let templates: Vec<CatalogEntry> =
        serde_json::from_str(include_str!("../../harnesses/acp-configured.json"))
            .expect("bundled ACP setup templates");
    rows.extend(templates);
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let directory: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../../harnesses/acp-directory.json"))
            .expect("bundled ACP manual directory");
    for (name, id) in directory {
        if let Ok(index) = rows.binary_search_by(|row| row.id.cmp(&id)) {
            rows[index].directory_name = Some(name);
        }
    }
    rows
}

fn plain(name: &str) -> Option<String> {
    let name = Path::new(name.trim_start_matches("./"))
        .file_name()?
        .to_string_lossy();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    // A shell, interpreter or package runner on PATH says nothing about
    // which agent or module is installed behind it.
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "agent"
            | "cmd"
            | "sh"
            | "zsh"
            | "bash"
            | "pwsh"
            | "powershell"
            | "python"
            | "python3"
            | "node"
            | "npm"
            | "npx"
            | "uv"
            | "uvx"
            | "docker"
    ) {
        return None;
    }
    (!name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)))
    .then(|| name.to_owned())
}

/// The command an entry's agent would be on this machine, with the arguments its distribution
/// starts it with: the executable its archive holds, else the command named after its package.
/// `installed` answers whether a command of that name is on the search path.
pub fn find(entry: &registry::Entry, installed: &dyn Fn(&str) -> bool) -> Option<Found> {
    // A package name is not necessarily an executable (e.g. qwen-code).
    // A reviewed local invocation takes precedence over guessing names or
    // importing agent-specific environment overrides from the network.
    if let Some(known) = commands()
        .iter()
        .find(|c| c.id == registry::local_id(&entry.id))
    {
        return known.find(installed);
    }
    let distribution = &entry.distribution;
    let binary = super::platform()
        .and_then(|platform| distribution.binary.get(&platform))
        .or_else(|| distribution.binary.values().next());
    let named = |package: &str| {
        let package = package.split("==").next().unwrap_or(package);
        let package = match package.rfind('@') {
            Some(at) if at > 0 => &package[..at],
            _ => package,
        };
        plain(package.split('[').next().unwrap_or(package))
    };
    let ways = [
        binary.and_then(|b| Some((plain(&b.cmd)?, &b.args, &b.env))),
        distribution
            .npx
            .as_ref()
            .and_then(|p| Some((named(&p.package)?, &p.args, &p.env))),
        distribution
            .uvx
            .as_ref()
            .and_then(|p| Some((named(&p.package)?, &p.args, &p.env))),
    ];
    ways.into_iter().flatten().find_map(|(command, args, env)| {
        installed(&command).then(|| Found {
            command,
            args: args.clone(),
            env: env.clone(),
            acp_version: AcpVersion::default(),
        })
    })
}

/// The descriptor of an agent found here: started where it is, listed, and off.
pub fn describe(entry: &registry::Entry, found: Found) -> Result<Harness> {
    descriptor(
        registry::local_id(&entry.id),
        &entry.name,
        Some(Listed {
            id: entry.id.clone(),
            version: entry.version.clone(),
        }),
        entry.website.clone().or(entry.repository.clone()),
        found,
    )
}

fn descriptor(
    id: &str,
    name: &str,
    listing: Option<Listed>,
    docs: Option<String>,
    found: Found,
) -> Result<Harness> {
    let sources = if listing.is_some() {
        vec![registry::INDEX.into()]
    } else {
        docs.iter().cloned().collect()
    };
    let harness = Harness {
        id: id.into(),
        name: crate::context::bounded(name, 80),
        provider: registry::provider_for(id)?,
        command: found.command,
        acp_version: found.acp_version,
        args: found.args,
        env: found.env,
        preset: true,
        off: true,
        detected: true,
        install: super::Install {
            docs,
            ..Default::default()
        },
        registry: listing,
        sources,
        ..Harness::blank()
    };
    harness.validate()?;
    Ok(harness)
}

/// What one look over the machine changed.
#[derive(Debug, Default, Serialize)]
pub struct Changes {
    /// Agents newly listed (off).
    pub found: Vec<String>,
    /// Detected agents whose command is no longer here, taken off the list.
    pub gone: Vec<String>,
}

/// Brings the detected descriptors in step with the machine. Only descriptors this wrote are
/// ever removed, and nothing bundled, added or written by hand is replaced.
pub fn sync(
    data: &Path,
    entries: &[registry::Entry],
    installed: &dyn Fn(&str) -> bool,
) -> Result<Changes> {
    scan(data, Some(entries), installed)
}

fn scan(
    data: &Path,
    registry: Option<&[registry::Entry]>,
    installed: &dyn Fn(&str) -> bool,
) -> Result<Changes> {
    let mut changes = Changes::default();
    let mut state = state(data);
    let bundled = Set::bundled();
    let on_disk = |id: &str| super::directory(data).join(format!("{id}.toml")).is_file();
    for harness in Set::read(data).all() {
        if harness.detected && on_disk(&harness.id) && !installed(&harness.command) {
            super::remove(data, &harness.id)?;
            changes.gone.push(harness.id.clone());
        }
    }
    // A harness Orochi describes but does not list by default is listed the
    // same way where its command is here: what is known of it stays, and it starts off.
    for known in bundled.all() {
        if known.preset
            || on_disk(&known.id)
            || state.dismissed.contains(&known.id)
            || !installed(&known.command)
        {
            continue;
        }
        let mut harness = (**known).clone();
        harness.preset = true;
        harness.off = true;
        harness.detected = true;
        super::save(data, &harness)?;
        changes.found.push(harness.id);
    }
    let skip = |id: &str| {
        let local = registry::local_id(id);
        registry::bundled_id(id).is_some()
            || bundled.get(local).is_some()
            || on_disk(local)
            || registry::aliases(local).any(on_disk)
            || state
                .dismissed
                .iter()
                .any(|removed| registry::local_id(removed) == local)
    };
    // On a live scan the index supplies its own metadata. Commands documented
    // outside the registry must also work when the network is available.
    for local in commands() {
        if (registry.is_some() && local.version.is_some()) || skip(&local.id) {
            continue;
        }
        let Some(found) = local.find(installed) else {
            continue;
        };
        let listing = local.version.as_ref().map(|version| Listed {
            id: local.id.clone(),
            version: version.clone(),
        });
        let harness = descriptor(
            &local.id,
            &local.name,
            listing,
            Some(local.docs.clone()),
            found,
        )?;
        super::save(data, &harness)?;
        changes.found.push(harness.id);
    }
    // An offline scan must not postpone the next registry update.
    let Some(entries) = registry else {
        return Ok(changes);
    };
    for entry in entries {
        if skip(&entry.id) {
            continue;
        }
        let Some(found) = find(entry, installed) else {
            continue;
        };
        // An entry that cannot be a descriptor (an id that is no provider name) is passed over.
        let Ok(harness) = describe(entry, found) else {
            continue;
        };
        super::save(data, &harness)?;
        changes.found.push(harness.id);
    }
    state.at = now();
    keep(data, &state)?;
    Ok(changes)
}

/// Only inspect commands on the local search path. Run no CLI and make no
/// registry request, even on a first launch without a cache.
pub fn local(data: &Path) -> Result<Changes> {
    let path = crate::setup::search_path(Some(data));
    scan(data, None, &|command| {
        crate::discovery::find_in(command, &path).is_some()
    })
}

/// Whether the daily look is due.
pub fn due(data: &Path) -> bool {
    now() - state(data).at >= EVERY_SECS
}

/// Reads the registry and looks over this machine.
pub async fn run(data: &Path) -> Result<Changes> {
    // Stamped first: a registry that cannot be read is asked again tomorrow, not every run.
    let mut stamped = state(data);
    stamped.at = now();
    keep(data, &stamped)?;
    let entries = match registry::fetch().await {
        Ok(entries) => entries,
        Err(error) => {
            let changes = local(data)?;
            if changes.found.is_empty() && changes.gone.is_empty() {
                return Err(error);
            }
            eprintln!("Registry unavailable. Only installed commands were checked.");
            return Ok(changes);
        }
    };
    let path = crate::setup::search_path(Some(data));
    sync(data, &entries, &|command| {
        crate::discovery::find_in(command, &path).is_some()
    })
}

static LAUNCH: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();

/// Set by the command line, which alone knows the configuration file: a library caller never
/// has the registry read behind its back.
pub fn launch(config: &Path, data: &Path) {
    let _ = LAUNCH.set((config.to_path_buf(), data.to_path_buf()));
}

/// Starts `orochi agents detect --background` on its own when the daily look is due. Never
/// waits and never fails the caller. With `discovery.auto_add` off nothing found would be
/// listed, so nothing is looked for.
pub fn spawn_if_due(config: &crate::config::Config, data: &Path) {
    let Some((config_path, launched_data)) = LAUNCH.get() else {
        return;
    };
    if launched_data != data || !config.discovery.detect || !config.discovery.auto_add || !due(data)
    {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(exe);
    command
        .args(["agents", "detect", "--background"])
        .env("OROCHI_CONFIG", config_path)
        .env("OROCHI_DATA_DIR", data)
        .current_dir(data)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let _ = command.spawn();
}
