//! ACP agents already on this machine, found without being asked for (`orochi agents detect`).
//!
//! The ACP registry says what each agent's command is called. One whose command is on the
//! search path gets a descriptor that starts it where it is — nothing is installed — and is
//! listed with the presets, **off**: a program found by its name has not been chosen by
//! anyone, so it is routed to only once the person turns it on (`orochi roster set <id>`, the
//! window's checkbox). The harnesses bundled as presets are the ones on by default.
use super::{Harness, Listed, Set, registry};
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
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Found {
    pub command: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// A compact list of known ACP launch commands for the first offline scan.
/// Versions identify the source metadata, never a version of a local binary.
/// No downloads or package installation are possible from this list.
#[derive(Deserialize)]
struct Local {
    id: String,
    name: String,
    version: String,
    docs: Option<String>,
    #[serde(flatten)]
    launch: Found,
}

fn commands() -> &'static [Local] {
    static COMMANDS: OnceLock<Vec<Local>> = OnceLock::new();
    COMMANDS.get_or_init(|| {
        serde_json::from_str(include_str!("../../harnesses/acp-commands.json"))
            .expect("bundled ACP commands")
    })
}

fn plain(name: &str) -> Option<String> {
    let name = Path::new(name.trim_start_matches("./"))
        .file_name()?
        .to_string_lossy();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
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
    // A package or platform archive can be named differently from its
    // installed command (qwen-code → qwen, duo-darwin-arm64 → duo).
    let known = commands().iter().find(|local| local.id == entry.id);
    ways.into_iter().flatten().find_map(|(command, args, env)| {
        if let Some(local) = known
            && local.launch.args == *args
            && local.launch.command != command
            && installed(&local.launch.command)
        {
            return Some(Found {
                command: local.launch.command.clone(),
                args: args.clone(),
                env: env.clone(),
            });
        }
        installed(&command).then(|| Found {
            command,
            args: args.clone(),
            env: env.clone(),
        })
    })
}

/// The descriptor of an agent found here: started where it is, listed, and off.
pub fn describe(entry: &registry::Entry, found: Found) -> Result<Harness> {
    descriptor(
        &entry.id,
        &entry.name,
        &entry.version,
        entry.website.clone().or(entry.repository.clone()),
        found,
    )
}

fn descriptor(
    id: &str,
    name: &str,
    version: &str,
    docs: Option<String>,
    found: Found,
) -> Result<Harness> {
    let harness = Harness {
        id: id.into(),
        name: crate::context::bounded(name, 80),
        provider: registry::provider_for(id)?,
        command: found.command,
        args: found.args,
        env: found.env,
        preset: true,
        off: true,
        detected: true,
        install: super::Install {
            docs,
            ..Default::default()
        },
        registry: Some(Listed {
            id: id.into(),
            version: version.into(),
        }),
        sources: vec![registry::INDEX.into()],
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
        registry::bundled_id(id).is_some()
            || bundled.get(id).is_some()
            || on_disk(id)
            || state.dismissed.iter().any(|removed| removed == id)
    };
    // An offline scan must not postpone the next registry update.
    let Some(entries) = registry else {
        for local in commands() {
            if skip(&local.id) || !installed(&local.launch.command) {
                continue;
            }
            let harness = descriptor(
                &local.id,
                &local.name,
                &local.version,
                local.docs.clone(),
                local.launch.clone(),
            )?;
            super::save(data, &harness)?;
            changes.found.push(harness.id);
        }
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
