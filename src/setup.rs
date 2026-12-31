//! First-run setup: what this machine has of what Orochi needs, and putting in what it lacks
//! without touching the system. Orochi drives the coding CLIs the user has, and every one of
//! them (the Claude and Codex ACP bridges, Gemini CLI, the CLIs themselves) runs on Node.js;
//! a window opened from Finder, with no shell `PATH`, found none of it. So two things live
//! here: the `PATH` everything Orochi starts is looked up on (`search_path`: its own
//! toolchain, the process's own, the login shell's where the process came from no shell, and
//! the places a user's tools go), and a toolchain of its own under `<data>/toolchain/`:
//! Node.js from nodejs.org, checked against the release's `SHASUMS256.txt`, and an agent's CLI
//! from the npm registry with install scripts disabled, reached through `<data>/toolchain/bin`.
//! The sandbox host is the other half: Lima from its GitHub release, checked against the
//! release's `SHA256SUMS`, under the same toolchain, and then `sandbox::setup::run` (what
//! `orochi init` does) for the VM, Incus and the image. Nothing is written outside the data
//! directory and nothing asks for root. `orochi setup` is the command; the desktop asks
//! `--check --json` when it opens and runs the same command in the background
//! (`sandbox::jobs::Request::Prepare`).
use crate::{
    config::{AgentConfig, Config},
    discovery,
    types::Provider,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
    time::Duration,
};

/// The Node.js line put in: the current LTS. The adapters ask for 22 or later.
pub const NODE_MAJOR: u64 = 24;
pub const NODE_MINIMUM: u64 = 22;
pub const NODE_DIST: &str = "https://nodejs.org/dist";
/// The Lima put in for the sandbox VM, pinned as the adapters are; `SHA256SUMS` beside the
/// release is what the archive is checked against.
pub const LIMA_VERSION: &str = "2.2.1";
pub const LIMA_RELEASES: &str = "https://github.com/lima-vm/lima/releases/download";
/// The GitHub CLI put in on every setup, pinned as Lima is and checked against the release's
/// `gh_<version>_checksums.txt`: it is what opens a pull request from a helper's worktree
/// (`workspaces.rs`), and a machine without it would have a worktree with nowhere to go.
pub const GH_VERSION: &str = "2.102.0";
pub const GH_RELEASES: &str = "https://github.com/cli/cli/releases/download";
/// Where the browser engine is published: this repository's own release of the version that is
/// running, so the engine and the CLI that speaks to it are always the same build.
pub const SERVO_RELEASES: &str = "https://github.com/MoonTechnica/orochi/releases/download";

/// The data directory this process works in, so a lookup that is given none (`locate`) still
/// finds the toolchain under it. Set once, by whoever resolved the paths.
static DATA: OnceLock<PathBuf> = OnceLock::new();
pub fn register_data(data: &Path) {
    let _ = DATA.set(data.to_path_buf());
    // The harnesses a person added are part of what this process knows from here on.
    crate::harness::load(data);
}

/// Where an agent's CLI comes from: the package its vendor publishes on npm, or Antigravity's
/// own two downloads (`install_antigravity`).
#[derive(Clone)]
enum Source {
    Npm(String),
    Antigravity,
}
/// What Orochi can put in for an agent, as its harness says (`Harness::install`). Gemini CLI
/// names no source: Antigravity is its successor, and that is the one offered.
#[derive(Clone)]
struct Package {
    agent: String,
    /// The command the agent is driven through: its CLI, or its ACP command where they are one.
    native: String,
    source: Source,
}
impl Package {
    fn describe(&self) -> String {
        match &self.source {
            Source::Npm(package) => package.clone(),
            Source::Antigravity => {
                format!("Antigravity CLI and its ACP server {ANTIGRAVITY_ACP_VERSION}")
            }
        }
    }
}
/// An agent Orochi knows the install of, by its harness.
fn package(agent: &AgentConfig) -> Option<Package> {
    let harness = crate::harness::of(agent)?;
    let source = match (&harness.install.npm, harness.install.installer.as_deref()) {
        (Some(package), _) => Source::Npm(package.clone()),
        (None, Some("antigravity")) => Source::Antigravity,
        _ => return None,
    };
    Some(Package {
        agent: harness.id.clone(),
        native: harness
            .native
            .as_ref()
            .map_or_else(|| harness.command.clone(), |native| native.command.clone()),
        source,
    })
}
/// Where an agent is installed from by hand.
fn docs(agent: &AgentConfig) -> Option<String> {
    crate::harness::of(agent)?.install.docs.clone()
}
/// The command that signs an agent in.
fn login(agent: &AgentConfig) -> Option<String> {
    crate::login::command(agent)
}

/// Antigravity, as its vendor ships it: the ACP server the ACP registry lists
/// (`antigravity-acp/agent.json`, a zip per platform under dl.google.com, pinned here with the
/// checksum of each as read on 2026-10-16, since the registry publishes none), and the `agy`
/// CLI its install script fetches (a manifest per platform naming the archive and its SHA-512,
/// which is what the script checks).
pub const ANTIGRAVITY_ACP_VERSION: &str = "1.4.0";
pub const ANTIGRAVITY_ACP_RELEASES: &str = "https://dl.google.com/agy-extensions/releases";
pub const ANTIGRAVITY_CLI_MANIFESTS: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
/// (os, arch) → the ACP archive's path under the releases, its SHA-256, and the CLI manifest.
const ANTIGRAVITY_BUILDS: [(&str, &str, &str, &str, &str); 4] = [
    (
        "macos",
        "aarch64",
        "macos/agy-acp-server-1.4.0-darwin-arm64.zip",
        "21a32eeab85b394a515510c84539bda4b2504bf2917e0a201f5c4130b13581a5",
        "darwin_arm64",
    ),
    (
        "macos",
        "x86_64",
        "macos/agy-acp-server-1.4.0-darwin-x86_64.zip",
        "407b6b8ef167bb207d1effdbd488bacf63ba7dab2b47d4a47d8ea3710a8c0f55",
        "darwin_amd64",
    ),
    (
        "linux",
        "x86_64",
        "linux/agy-acp-server-1.4.0-linux-x86_64.zip",
        "fbb2d54dd94fb897845308d3b6b46187c627f1c60078ded81adeeaf8b90c5d7a",
        "linux_amd64",
    ),
    (
        "linux",
        "aarch64",
        "linux/agy-acp-server-1.4.0-linux-arm64.zip",
        "3dc43a21f5402b23a4dba7b320a6745e9dbf4b6ead912ce9fc76011ea3a08a7e",
        "linux_arm64",
    ),
];
/// Where Antigravity is read from, and what its ACP archive must hash to; a test points
/// these at a server of its own.
#[derive(Debug, Clone)]
pub struct AntigravitySource {
    pub acp_releases: String,
    pub cli_manifests: String,
    /// The ACP archive's SHA-256 for this machine; `None` takes the pinned one.
    pub acp_sha256: Option<String>,
}
impl Default for AntigravitySource {
    fn default() -> Self {
        Self {
            acp_releases: ANTIGRAVITY_ACP_RELEASES.into(),
            cli_manifests: ANTIGRAVITY_CLI_MANIFESTS.into(),
            acp_sha256: None,
        }
    }
}
/// This machine's build: the ACP archive's path, its pinned SHA-256, the CLI manifest's name.
pub fn antigravity_build() -> Option<(&'static str, &'static str, &'static str)> {
    ANTIGRAVITY_BUILDS
        .iter()
        .find(|(os, arch, ..)| *os == std::env::consts::OS && *arch == std::env::consts::ARCH)
        .map(|(_, _, archive, sha, manifest)| (*archive, *sha, *manifest))
}

// --- Where things are looked for ---------------------------------------------------------------

pub fn toolchain(data: &Path) -> PathBuf {
    data.join("toolchain")
}
/// The CLIs Orochi installed, by their own names.
pub fn bin(data: &Path) -> PathBuf {
    toolchain(data).join("bin")
}
/// The Node.js Orochi installed; `current` is a link to the version in use.
pub fn node_bin(data: &Path) -> PathBuf {
    toolchain(data).join("node/current/bin")
}

/// The `PATH` everything Orochi starts is looked up on. Its own toolchain first, so an agent
/// installed here is the one found; then what the process was given; then, where the process
/// came from no shell (Finder, a launch agent), what the login shell would have had, read once;
/// then the places a user's own tools go whichever way it was started. Relative entries are
/// dropped, as `discovery` already drops them. An agent's own `env.PATH` still replaces all
/// of this.
pub fn search_path(data: Option<&Path>) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(data) = data.or_else(|| DATA.get().map(PathBuf::as_path)) {
        dirs.push(bin(data));
        dirs.push(node_bin(data));
    }
    dirs.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    dirs.extend(login_shell_path().iter().cloned());
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".npm-global/bin"));
        // Where `curl -fsSL https://opencode.ai/install | bash` puts the binary.
        dirs.push(home.join(".opencode/bin"));
    }
    // `OROCHI_SEARCH_DIRS` replaces these: a test that clears the environment to stand for a
    // machine with nothing installed cannot otherwise keep this machine's Homebrew out.
    match std::env::var_os("OROCHI_SEARCH_DIRS") {
        Some(given) => dirs.extend(std::env::split_paths(&given)),
        None => dirs
            .extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from)),
    }
    let mut seen = std::collections::HashSet::new();
    let dirs: Vec<PathBuf> = dirs
        .into_iter()
        .filter(|d| d.is_absolute() && seen.insert(d.clone()))
        .collect();
    std::env::join_paths(dirs).unwrap_or_default()
}

/// The login shell's `PATH`, asked of the shell the way an editor opened from the dock asks it:
/// interactive and login, so both `.zprofile` (where Homebrew writes) and `.zshrc` (where nvm
/// writes) have spoken. Only where this process came from no shell at all (`SHLVL` unset), and
/// only once per process; a hung shell is given five seconds and then left.
fn login_shell_path() -> &'static Vec<PathBuf> {
    static LOGIN: OnceLock<Vec<PathBuf>> = OnceLock::new();
    LOGIN.get_or_init(|| {
        if !cfg!(unix) || std::env::var_os("SHLVL").is_some() {
            return vec![];
        }
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
        let Ok(mut child) = std::process::Command::new(&shell)
            .args(["-ilc", "printf '__OROCHI__%s__OROCHI__' \"$PATH\""])
            .env("OROCHI_PROBE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return vec![];
        };
        let mut stdout = child.stdout.take();
        let reader = std::thread::spawn(move || {
            use std::io::Read;
            let mut out = String::new();
            if let Some(stdout) = stdout.as_mut() {
                let _ = stdout.read_to_string(&mut out);
            }
            out
        });
        let started = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        let out = reader.join().unwrap_or_default();
        let Some(start) = out.find("__OROCHI__") else {
            return vec![];
        };
        let rest = &out[start + "__OROCHI__".len()..];
        let Some(end) = rest.find("__OROCHI__") else {
            return vec![];
        };
        std::env::split_paths(&rest[..end]).collect()
    })
}

// --- What this machine has ------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Tool {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// Present and recent enough.
    pub ok: bool,
    /// The one Orochi installed, under its own data directory.
    pub managed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentState {
    pub id: String,
    pub provider: Provider,
    /// As `discovery::inspect` reports it: `ready`, `adapter_required`, `not_installed`, …
    pub status: String,
    pub native: Option<PathBuf>,
    /// Orochi knows how to install its CLI.
    pub installable: bool,
    pub package: Option<String>,
    /// Where to get it by hand.
    pub docs: Option<String>,
    /// What its own sign-in leaves behind is there; `None` where Orochi cannot tell.
    pub signed_in: Option<bool>,
    /// The command that signs it in, for a terminal.
    pub login: Option<String>,
    /// Installed and, as far as can be told, signed in: a route Orochi could take.
    pub usable: bool,
    pub detail: Option<String>,
}

/// The sandbox host: what a project's agents, tests and servers can be put in.
#[derive(Debug, Clone, Serialize)]
pub struct SandboxState {
    /// `lima` (a VM on this machine) or `incus` (a client for an Incus host).
    pub client: String,
    /// Orochi can set it up on this machine: Lima on macOS or Linux, local Incus on Linux.
    pub supported: bool,
    pub limactl: Option<PathBuf>,
    /// The Lima Orochi installed, under its own toolchain.
    pub managed: bool,
    /// The VM's state (`Running`, `Stopped`), `None` where it was never created.
    pub vm: Option<String>,
    /// The host exists: `orochi init` has been through once.
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub node: Tool,
    pub npm: Tool,
    pub git: Tool,
    /// The GitHub CLI: the one Orochi put in, or one already here.
    pub gh: Tool,
    pub config_file: bool,
    pub agents: Vec<AgentState>,
    pub sandbox: SandboxState,
    /// Some agent could be routed to, and what it runs on is there.
    pub ready: bool,
    pub toolchain: PathBuf,
}

/// What this machine has, the keychain asked where the platform keeps a sign-in there.
pub fn status(config: &Config, config_path: &Path, data: &Path) -> Status {
    status_with(config, config_path, data, cfg!(target_os = "macos"))
}

/// `keychain` is whether Claude Code's macOS keychain item may be looked for (attributes only,
/// never the secret). Tests pass `false`: no test touches the keychain of the machine it runs
/// on.
pub fn status_with(config: &Config, config_path: &Path, data: &Path, keychain: bool) -> Status {
    let path = search_path(Some(data));
    let node = tool("node", &path, data, |v| {
        major(v).is_some_and(|m| m >= NODE_MINIMUM)
    });
    let npm = tool("npm", &path, data, |_| true);
    let git = tool("git", &path, data, |_| true);
    let gh = tool("gh", &path, data, |_| true);
    let agents: Vec<AgentState> = config
        .agents
        .iter()
        .filter(|a| a.enabled && !a.routing_only)
        .map(|agent| {
            let availability = discovery::inspect(agent, &config.discovery, data);
            let package = package(agent);
            let signed_in = signed_in(agent, keychain, &path);
            let installed = matches!(availability.status, "ready" | "adapter_required");
            AgentState {
                id: agent.id.clone(),
                provider: agent.provider,
                status: availability.status.into(),
                native: availability.native_cli.or(availability.executable),
                installable: package.is_some(),
                package: package.as_ref().map(Package::describe),
                docs: docs(agent),
                signed_in,
                login: login(agent),
                usable: installed && signed_in != Some(false),
                detail: availability.detail,
            }
        })
        .collect();
    let ready = node.ok && agents.iter().any(|a| a.usable);
    Status {
        node,
        npm,
        git,
        gh,
        config_file: config_path.is_file(),
        agents,
        sandbox: sandbox_state(config, &path, data),
        ready,
        toolchain: toolchain(data),
    }
}

fn sandbox_state(config: &Config, path: &OsString, data: &Path) -> SandboxState {
    use crate::config::SandboxClient;
    let sandbox = &config.sandbox;
    let lima = sandbox.client == SandboxClient::Lima;
    let limactl = lima
        .then(|| discovery::find_in(&sandbox.limactl, path))
        .flatten();
    let vm = limactl
        .is_some()
        .then(|| crate::sandbox::ops::vm_status(sandbox).ok().flatten())
        .flatten();
    let local_incus = !lima && sandbox.remote.is_empty() && sandbox.incus == "incus";
    SandboxState {
        client: if lima { "lima" } else { "incus" }.into(),
        supported: (lima && cfg!(any(target_os = "macos", target_os = "linux")))
            || (local_incus && cfg!(target_os = "linux")),
        managed: limactl
            .as_ref()
            .is_some_and(|p| p.starts_with(toolchain(data))),
        limactl,
        ready: vm.is_some(),
        vm,
    }
}

fn tool(name: &str, path: &OsString, data: &Path, recent: impl Fn(&str) -> bool) -> Tool {
    let found = discovery::find_in(name, path);
    let version = found.as_ref().and_then(|exe| {
        let out = std::process::Command::new(exe)
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().next()?.trim();
        (!line.is_empty()).then(|| line.to_owned())
    });
    Tool {
        ok: found.is_some() && version.as_deref().is_none_or(&recent),
        managed: found
            .as_ref()
            .is_some_and(|p| p.starts_with(toolchain(data))),
        path: found,
        version,
    }
}
fn major(version: &str) -> Option<u64> {
    version
        .trim()
        .trim_start_matches('v')
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// Whether what the agent's own sign-in leaves behind is there: the files and variables its
/// documentation names (`sandbox::auth::recipe`), and for Claude Code the credentials file or
/// the keychain item it keeps a login in. For Antigravity, when `keychain` is allowed, a
/// zero exit status from `agy login --status` confirms a keychain-backed Google sign-in
/// without reading stdout or any secret. An agent whose sign-in leaves nothing Orochi knows
/// of is `None`, not `false`.
fn signed_in(agent: &AgentConfig, keychain: bool, path: &OsString) -> Option<bool> {
    let recipe = crate::sandbox::auth::recipe(agent);
    let harness = crate::harness::of(agent);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut files = recipe.files.clone();
    if let Some(harness) = &harness {
        files.extend(harness.signin.here.iter().cloned());
    }
    if files.is_empty() && recipe.env.is_empty() {
        return None;
    }
    let signin = harness.as_ref().map(|h| &h.signin);
    // A file carried into a sandbox for what it configures is not a sign-in: only a key is,
    // or a provider written into it that is reached without one.
    if let Some(signin) = signin {
        files.retain(|file| !signin.carried.contains(file));
    }
    let file = home.as_ref().is_some_and(|home| {
        files.iter().any(|f| home.join(f).is_file())
            || signin
                .and_then(|signin| signin.providers.as_ref())
                .is_some_and(|config| names_a_provider(&home.join(config)))
    });
    let variable = recipe.env.iter().any(|k| {
        agent.env.get(k).is_some_and(|v| !v.is_empty())
            || std::env::var_os(k).is_some_and(|v| !v.is_empty())
    });
    let item = keychain
        && (harness
            .as_ref()
            .and_then(|h| h.signin.keychain.as_deref())
            .is_some_and(keychain_item)
            || antigravity_login_status(agent, path));
    // An OAuth-capable CLI may keep all its state in an opaque, vendor-owned
    // store. Absence of its optional API key says nothing about a local login.
    if !variable
        && files.is_empty()
        && signin.is_some_and(|s| s.keychain.is_none() && s.login.is_some())
    {
        return None;
    }
    Some(file || variable || item)
}

const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

fn wait_bounded(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Whether `exe --help` advertises an `acp` subcommand. Asked at every load of the config, so a
/// program is run once and again only when its file changed: it is 300 MB, and an open window
/// started it several times a second.
pub fn antigravity_supports_acp(exe: &Path) -> bool {
    type Known = BTreeMap<PathBuf, (std::time::SystemTime, u64, bool)>;
    static KNOWN: std::sync::Mutex<Known> = std::sync::Mutex::new(BTreeMap::new());
    let stamp = std::fs::metadata(exe)
        .ok()
        .and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some((at, size)) = stamp
        && let Some(known) = KNOWN.lock().expect("known programs").get(exe)
        && (known.0, known.1) == (at, size)
    {
        return known.2;
    }
    let supports = ask_antigravity(exe);
    if let Some((at, size)) = stamp {
        KNOWN
            .lock()
            .expect("known programs")
            .insert(exe.to_path_buf(), (at, size, supports));
    }
    supports
}

/// Runs no server and reads no credentials.
fn ask_antigravity(exe: &Path) -> bool {
    let Ok(mut child) = std::process::Command::new(exe)
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return false;
    };
    fn read_output<R: std::io::Read + Send + 'static>(
        mut out: R,
    ) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = out.by_ref().take(64 * 1024).read_to_end(&mut buf);
            buf
        })
    }
    let readers = [
        child.stdout.take().map(read_output),
        child.stderr.take().map(read_output),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let Some(status) = wait_bounded(&mut child, PROBE_TIMEOUT) else {
        drop(readers);
        return false;
    };
    if !status.success() {
        return false;
    }
    readers
        .into_iter()
        .filter_map(|h| h.join().ok())
        .any(|out| {
            String::from_utf8_lossy(&out)
                .lines()
                .any(|line| line.split_whitespace().next() == Some("acp"))
        })
}

#[cfg(all(test, unix))]
mod antigravity_acp_tests {
    use super::antigravity_supports_acp;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn detects_subcommand_when_help_is_written_to_stderr() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let cli = dir.path().join("agy");
        std::fs::write(
            &cli,
            "#!/bin/sh\nprintf 'Available subcommands:\\n  acp  Start ACP\\n' >&2\n",
        )
        .expect("write fake CLI");
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))
            .expect("make CLI executable");

        assert!(antigravity_supports_acp(&cli));
    }

    #[test]
    fn a_program_is_asked_again_only_once_its_file_changed() {
        let dir = tempfile::tempdir().unwrap();
        let (cli, asked) = (dir.path().join("agy"), dir.path().join("asked"));
        let write = |says: &str| {
            std::fs::write(
                &cli,
                format!(
                    "#!/bin/sh\necho x >> '{}'\necho '{says}'\n",
                    asked.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let times = || std::fs::read_to_string(&asked).unwrap().lines().count();
        write("  acp  Start ACP");
        assert!((0..5).all(|_| antigravity_supports_acp(&cli)));
        assert_eq!(times(), 1);
        write("  another subcommand");
        assert!((0..5).all(|_| !antigravity_supports_acp(&cli)));
        assert_eq!(times(), 2);
    }
}

/// Switch default enabled Antigravity entries from the legacy standalone `agy_acp_server.par`
/// command to `agy acp` when the installed `agy` CLI advertises the `acp` subcommand.
/// Manually configured commands, arguments, providers, or harnesses are left untouched, and
/// older CLIs lacking `acp` fall back to the existing command.
pub fn upgrade_antigravity_acp(config: &mut Config, data: Option<&Path>) -> bool {
    let default_path = search_path(data);
    let mut changed = false;
    for agent in &mut config.agents {
        if !agent.enabled
            || agent.routing_only
            || agent.id != "antigravity"
            || agent.provider != crate::types::Provider::GOOGLE
            || agent.harness.is_some()
            || agent.command != "agy_acp_server.par"
            || !agent.args.is_empty()
        {
            continue;
        }
        let path = agent
            .env
            .get("PATH")
            .map(OsString::from)
            .unwrap_or_else(|| default_path.clone());
        if let Some(agy) = discovery::find_in("agy", &path)
            && antigravity_supports_acp(&agy)
        {
            agent.command = agy.display().to_string();
            agent.args = vec!["acp".into()];
            changed = true;
        }
    }
    changed
}

/// Check `agy login --status` exit code only when Antigravity OAuth lives in the OS keyring.
/// Never reads or logs stdout/stderr.
fn antigravity_login_status(agent: &AgentConfig, path: &OsString) -> bool {
    if agent.id != "antigravity" {
        return false;
    }
    let search = agent
        .env
        .get("PATH")
        .map(OsString::from)
        .unwrap_or_else(|| path.clone());
    let Some(agy) = discovery::find_in("agy", &search) else {
        return false;
    };
    let mut cmd = std::process::Command::new(agy);
    cmd.args(["login", "--status"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in &agent.env {
        cmd.env(k, v);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    wait_bounded(&mut child, PROBE_TIMEOUT).is_some_and(|s| s.success())
}
/// Whether opencode's own config names a provider of its own -- a local server (LM Studio,
/// Ollama, llama.cpp) or an endpoint with its key written in -- which is a model to run with
/// no sign-in at all. Read from `~/.config/opencode/opencode.json`, both the `provider` key
/// its documentation shows and the `providers` key the 2.x CLI writes.
pub fn opencode_has_provider(home: &Path) -> bool {
    names_a_provider(&home.join(".config/opencode/opencode.json"))
}
/// The same of any such file a harness's descriptor names (`signin.providers`).
fn names_a_provider(config: &Path) -> bool {
    let Ok(text) = std::fs::read(config) else {
        return false;
    };
    let Ok(config) = serde_json::from_slice::<serde_json::Value>(&text) else {
        return false;
    };
    ["provider", "providers"].iter().any(|key| {
        config
            .get(key)
            .and_then(|v| v.as_object())
            .is_some_and(|p| !p.is_empty())
    })
}
/// Whether a generic password item exists, read from its attributes alone: `-w` is what would
/// read the secret and bring up a prompt, and it is never passed.
fn keychain_item(service: &str) -> bool {
    std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The command that signs an agent in, for a terminal to run with Orochi's toolchain in front.
pub fn login_command(config: &Config, data: &Path, agent: &str) -> Result<String> {
    let agent = config
        .agents
        .iter()
        .find(|a| a.id == agent)
        .with_context(|| format!("no such agent: {agent}"))?;
    let login = login(agent).with_context(|| {
        format!(
            "{} signs in its own way; see {}",
            agent.id,
            docs(agent).as_deref().unwrap_or("its documentation")
        )
    })?;
    let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    Ok(format!(
        "PATH={}:{}:\"$PATH\" {}",
        quote(&bin(data)),
        quote(&node_bin(data)),
        login
    ))
}

// --- Putting in what is missing ----------------------------------------------------------------

/// What `orochi setup` was asked to do beyond what it always does.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// Agents whose CLI to install, by id.
    pub install: Vec<String>,
    /// Set up the sandbox host too: Lima, the VM, Incus and the image (`orochi init`).
    pub sandbox: bool,
}

/// One step of a run, as a window lists it: what it is, whether it is still to come, under way,
/// done, skipped (nothing to do) or failed, and when it began and ended, in milliseconds.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct Step {
    pub name: String,
    pub state: String,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub finished_at: Option<i64>,
    /// What came of it: a version, a path, or why it was skipped or failed.
    #[serde(default)]
    pub detail: Option<String>,
}

/// A run's steps, decided before the first one starts so what is still to come is listed
/// from the beginning, written to `<data>/setup/progress.json` on every change for a window
/// to follow. `job` is the background job it runs as (`OROCHI_JOB`), so a window can tell
/// this run's progress from an earlier one's.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct Progress {
    pub job: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub steps: Vec<Step>,
    #[serde(skip)]
    path: PathBuf,
}
impl Progress {
    fn new(data: &Path, names: Vec<String>) -> Result<Self> {
        let dir = data.join("setup");
        std::fs::create_dir_all(&dir)?;
        let progress = Self {
            job: std::env::var("OROCHI_JOB").ok(),
            started_at: now_ms(),
            finished_at: None,
            steps: names
                .into_iter()
                .map(|name| Step {
                    name,
                    state: "pending".into(),
                    started_at: None,
                    finished_at: None,
                    detail: None,
                })
                .collect(),
            path: dir.join("progress.json"),
        };
        progress.write()?;
        Ok(progress)
    }
    /// What the last run left, if any.
    pub fn read(data: &Path) -> Option<Self> {
        let path = data.join("setup/progress.json");
        let mut progress: Self = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
        progress.path = path;
        Some(progress)
    }
    fn write(&self) -> Result<()> {
        let fresh = self.path.with_extension("json.new");
        std::fs::write(&fresh, serde_json::to_vec(self)?)?;
        std::fs::rename(&fresh, &self.path)?;
        Ok(())
    }
    fn start(&mut self, index: usize) {
        println!("{}…", self.steps[index].name);
        self.steps[index].state = "running".into();
        self.steps[index].started_at = Some(now_ms());
        let _ = self.write();
    }
    fn end(&mut self, index: usize, state: &str, detail: Option<String>) {
        if let Some(detail) = &detail {
            println!("  {detail}");
        }
        self.steps[index].state = state.into();
        self.steps[index].finished_at = Some(now_ms());
        self.steps[index].detail = detail;
        if state == "failed" || self.steps.iter().all(|s| s.state != "pending") {
            self.finished_at = Some(now_ms());
        }
        let _ = self.write();
    }
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// What one step came to.
enum Outcome {
    Done(String),
    Skipped(String),
}

/// Puts in what is missing: the config file, Node.js where there is none or an old one, the
/// CLIs asked for, the ACP adapters of every CLI that is there, and with `plan.sandbox` the
/// sandbox host. The steps are decided first and reported as they go (`Progress`), each also
/// said on stdout, since a background job's log is all a terminal sees of it. `node_dist` is
/// where Node.js releases are read from (`NODE_DIST`, or a mirror), `lima_releases` where
/// Lima's are and `gh_releases` where the GitHub CLI's are.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    config: &Config,
    config_path: &Path,
    data: &Path,
    plan: &Plan,
    node_dist: &str,
    lima_releases: &str,
    gh_releases: &str,
    servo_releases: &str,
    antigravity: &AntigravitySource,
) -> Result<Status> {
    std::fs::create_dir_all(toolchain(data))?;
    let before = status_with(config, config_path, data, false);
    enum Todo {
        Config,
        Node,
        Gh,
        Cli(String),
        Adapter(String),
        Lima,
        Host,
        Image,
        Servo,
        Chrome,
        ServeSim,
    }
    let mut todo = vec![Todo::Config, Todo::Node, Todo::Gh];
    for id in &plan.install {
        let agent = config
            .agents
            .iter()
            .find(|a| &a.id == id)
            .with_context(|| format!("no such agent: {id}"))?;
        package(agent).with_context(|| {
            format!(
                "Orochi cannot install {id}; see {}",
                docs(agent).as_deref().unwrap_or("its documentation")
            )
        })?;
        todo.push(Todo::Cli(id.clone()));
    }
    for agent in config
        .agents
        .iter()
        .filter(|a| a.enabled && !a.routing_only)
    {
        let state = before.agents.iter().find(|a| a.id == agent.id);
        let installing = plan.install.contains(&agent.id);
        if state.is_some_and(|a| a.status == "adapter_required")
            || (installing && discovery::bridged(agent))
        {
            todo.push(Todo::Adapter(agent.id.clone()));
        }
    }
    if plan.sandbox {
        if before.sandbox.client == "lima" && before.sandbox.limactl.is_none() {
            ensure!(
                before.sandbox.supported,
                "Lima runs on macOS and Linux; on Windows use tools/windows/orochi.ps1 -Setup"
            );
            todo.push(Todo::Lima);
        }
        todo.push(Todo::Host);
        todo.push(Todo::Image);
    }
    // Last, and never fatal: the engine is large, a release may not carry one for this
    // machine, and Orochi runs without a browser.
    if servo_wanted(config) {
        todo.push(Todo::Servo);
    }
    if crate::browser::chrome::wanted(&config.browser) {
        todo.push(Todo::Chrome);
    }
    if serve_sim_wanted(config, data) {
        todo.push(Todo::ServeSim);
    }
    let names = todo
        .iter()
        .map(|step| match step {
            Todo::Config => "Writing the configuration file".to_owned(),
            Todo::Node => "Checking Node.js".to_owned(),
            Todo::Gh => "Checking the GitHub CLI".to_owned(),
            Todo::Cli(id) => format!("Installing {id}"),
            Todo::Adapter(id) => format!("Preparing the ACP adapter for {id}"),
            Todo::Lima => "Installing Lima".to_owned(),
            Todo::Host => "Preparing the sandbox VM and Incus".to_owned(),
            Todo::Image => "Building the container image".to_owned(),
            Todo::Servo => "Installing the browser engine".to_owned(),
            Todo::Chrome => "Installing Chrome for the built-in browser".to_owned(),
            Todo::ServeSim => "Installing serve-sim for the iOS Simulator".to_owned(),
        })
        .collect();
    let mut progress = Progress::new(data, names)?;
    for (index, step) in todo.iter().enumerate() {
        progress.start(index);
        let result: Result<Outcome> = match step {
            Todo::Config => {
                if config_path.is_file() {
                    Ok(Outcome::Skipped(format!(
                        "{} exists",
                        config_path.display()
                    )))
                } else {
                    write_config(config_path)
                        .map(|()| Outcome::Done(format!("wrote {}", config_path.display())))
                }
            }
            Todo::Node => {
                if before.node.ok {
                    Ok(Outcome::Skipped(format!(
                        "Node.js {} at {}",
                        before.node.version.as_deref().unwrap_or("?"),
                        before
                            .node
                            .path
                            .as_deref()
                            .unwrap_or(Path::new("?"))
                            .display()
                    )))
                } else {
                    progress.steps[index].name = "Installing Node.js".into();
                    install_node(data, node_dist).await.map(|version| {
                        Outcome::Done(format!(
                            "Node.js {version} installed under {}",
                            toolchain(data).join("node").display()
                        ))
                    })
                }
            }
            Todo::Gh => {
                if before.gh.ok {
                    Ok(Outcome::Skipped(format!(
                        "{} at {}",
                        before.gh.version.as_deref().unwrap_or("gh"),
                        before
                            .gh
                            .path
                            .as_deref()
                            .unwrap_or(Path::new("?"))
                            .display()
                    )))
                } else if gh_platform().is_none() {
                    // Not what routing needs, so a machine without a build is told, not failed.
                    Ok(Outcome::Skipped(
                        "no GitHub CLI build is published for this machine; install gh yourself to open pull requests".into(),
                    ))
                } else {
                    progress.steps[index].name = "Installing the GitHub CLI".into();
                    install_gh(data, gh_releases).await.map(|()| {
                        Outcome::Done(format!(
                            "GitHub CLI {GH_VERSION} under {}",
                            toolchain(data).join("gh").display()
                        ))
                    })
                }
            }
            Todo::Cli(id) => {
                let agent = config.agents.iter().find(|a| &a.id == id).expect("checked");
                let package = package(agent).expect("checked");
                match &package.source {
                    Source::Npm(_) => install_cli(data, &package).await,
                    Source::Antigravity => install_antigravity(data, antigravity).await,
                }
                .map(|()| {
                    Outcome::Done(format!(
                        "{} at {}",
                        package.describe(),
                        bin(data).join(&package.native).display()
                    ))
                })
            }
            Todo::Adapter(id) => {
                let agent = config.agents.iter().find(|a| &a.id == id).expect("listed");
                let availability = discovery::inspect(agent, &config.discovery, data);
                match availability.status {
                    "ready" => Ok(Outcome::Skipped("already prepared".into())),
                    "adapter_required" => discovery::prepare(agent, &config.discovery, data)
                        .await
                        .map(|launch| Outcome::Done(launch.command))
                        .map_err(|e| anyhow::anyhow!("{}", e.message)),
                    other => Err(anyhow::anyhow!(
                        "{}",
                        availability.detail.unwrap_or_else(|| other.to_owned())
                    )),
                }
            }
            Todo::Lima => install_lima(data, lima_releases).await.map(|()| {
                Outcome::Done(format!(
                    "Lima {LIMA_VERSION} under {}",
                    toolchain(data).join("lima").display()
                ))
            }),
            Todo::Servo => install_servo_step(config, data, servo_releases).await,
            Todo::Chrome => crate::browser::chrome::install(data)
                .await
                .map(|put| match put {
                    Some(version) => Outcome::Done(format!(
                        "Google Chrome {version} under {}",
                        crate::browser::chrome::home(data).display()
                    )),
                    None => Outcome::Skipped("Google Chrome is the current release".to_owned()),
                }),
            Todo::ServeSim => install_serve_sim(data).await.map(|()| {
                Outcome::Done(format!(
                    "serve-sim {SERVE_SIM_VERSION} under {}",
                    toolchain(data).join("serve-sim").display()
                ))
            }),
            Todo::Host | Todo::Image => {
                let host_only = matches!(step, Todo::Host);
                let (sandbox, data) = (config.sandbox.clone(), data.to_path_buf());
                tokio::task::spawn_blocking(move || {
                    crate::sandbox::setup::run(&sandbox, &data, host_only)
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r)
                .map(|()| Outcome::Done(String::new()))
            }
        };
        match result {
            Err(error) if matches!(step, Todo::Servo) => {
                progress.end(index, "failed", Some(format!("{error:#}")));
                eprintln!("orochi: the browser engine was not installed: {error:#}");
            }
            // Never fatal either: a Chrome on the machine is used until Orochi's own is in.
            Err(error) if matches!(step, Todo::Chrome) => {
                progress.end(index, "failed", Some(format!("{error:#}")));
                eprintln!("orochi: Chrome was not installed: {error:#}");
            }
            Err(error) if matches!(step, Todo::ServeSim) => {
                progress.end(index, "failed", Some(format!("{error:#}")));
                eprintln!("orochi: serve-sim was not installed: {error:#}");
            }
            Ok(Outcome::Done(detail)) => {
                progress.end(index, "done", (!detail.is_empty()).then_some(detail))
            }
            Ok(Outcome::Skipped(detail)) => progress.end(index, "skipped", Some(detail)),
            Err(error) => {
                progress.end(index, "failed", Some(format!("{error:#}")));
                return Err(error);
            }
        }
    }
    let after = status_with(config, config_path, data, cfg!(target_os = "macos"));
    for agent in &after.agents {
        println!(
            "{:<12} {:<18} {}",
            agent.id,
            agent.status,
            match agent.signed_in {
                Some(true) => "signed in",
                Some(false) => "not signed in",
                None => "sign-in unknown",
            }
        );
    }
    println!(
        "sandbox      {}",
        match &after.sandbox.vm {
            Some(state) => format!("VM {}", state.to_lowercase()),
            None => "not set up".to_owned(),
        }
    );
    println!(
        "{}",
        if after.ready {
            "Ready."
        } else {
            "Not ready yet: install or sign in to at least one agent."
        }
    );
    Ok(after)
}

/// The name Lima publishes this machine's build under.
pub fn lima_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("Darwin-arm64"),
        ("macos", "x86_64") => Some("Darwin-x86_64"),
        ("linux", "x86_64") => Some("Linux-x86_64"),
        ("linux", "aarch64") => Some("Linux-aarch64"),
        _ => None,
    }
}

/// What a sandbox of `tier` needs on this machine, put in the first time one is asked for
/// rather than at first launch: Lima (downloaded under the data directory), the VM with Incus,
/// and the tier's image. Each part already there is reused, so a machine that has them pays
/// one look. Only for the Lima client: an Incus host elsewhere, or this Linux machine's own,
/// is prepared with root, which Orochi never asks for on its own.
pub async fn sandbox_on_demand(
    config: &crate::config::SandboxConfig,
    data: &Path,
    tier: crate::sandbox::Mode,
    lima_releases: &str,
) -> Result<()> {
    use crate::{config::SandboxClient, sandbox};
    if config.client != SandboxClient::Lima {
        return Ok(());
    }
    if sandbox::setup::locate(&config.limactl).is_none() {
        ensure!(
            config.limactl == "limactl",
            "configured Lima executable {} was not found; correct sandbox.limactl",
            config.limactl
        );
        println!("Lima is not on this machine; downloading it once into Orochi's data directory…");
        install_lima(data, lima_releases).await?;
    }
    let image = sandbox::ops::image(tier);
    let has = |image: &str| {
        sandbox::Incus::new(config)
            .run(&["image", "show", image])
            .is_ok()
    };
    let config_owned = config.clone();
    let data_owned = data.to_path_buf();
    let created = sandbox::ops::vm_status(config)?.is_some();
    if !created || {
        sandbox::ops::ensure_vm(config, true)?;
        !has(sandbox::ops::image(sandbox::Mode::Container))
    } {
        if created {
            println!("The sandbox image is missing; building it once…");
        } else {
            println!("Creating the sandbox VM and its image once; this takes several minutes…");
        }
        tokio::task::spawn_blocking(move || sandbox::setup::run(&config_owned, &data_owned, false))
            .await??;
    }
    if tier == sandbox::Mode::Vm && !has(image) {
        println!("Building the VM image once…");
        let config = config.clone();
        tokio::task::spawn_blocking(move || sandbox::ops::build_image(&config, sandbox::Mode::Vm))
            .await??;
    }
    Ok(())
}

/// Lima into `<data>/toolchain/lima/<version>/` (its archive unpacks as `bin/` and `share/`,
/// which `limactl` finds beside itself), `current` pointing at it and `limactl` linked into
/// the toolchain's `bin`. The archive is checked against the release's SHA256SUMS before
/// anything is unpacked. The release binaries carry the virtualization entitlement, so no
/// Homebrew and no root.
pub async fn install_lima(data: &Path, releases: &str) -> Result<()> {
    let platform = lima_platform().context("no Lima build is published for this machine")?;
    let client = reqwest::Client::builder()
        .user_agent(format!("orochi/{}", env!("CARGO_PKG_VERSION")))
        .build()?;
    let archive = format!("lima-{LIMA_VERSION}-{platform}.tar.gz");
    let base = format!("{releases}/v{LIMA_VERSION}");
    println!("  downloading Lima {LIMA_VERSION} for {platform}");
    let sums = client
        .get(format!("{base}/SHA256SUMS"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = sums
        .lines()
        .find_map(|line| {
            let (sum, file) = line.split_once("  ")?;
            (file.trim() == archive).then(|| sum.trim().to_owned())
        })
        .context("the release lists no checksum for this build; refusing to install it")?;
    let bytes = client
        .get(format!("{base}/{archive}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    {
        use sha2::Digest;
        let actual = format!("{:x}", sha2::Sha256::digest(&bytes));
        ensure!(
            actual == expected,
            "the Lima download does not match its published checksum"
        );
    }
    let lima = toolchain(data).join("lima");
    std::fs::create_dir_all(&lima)?;
    let stage = tempfile::Builder::new()
        .prefix(".lima-")
        .tempdir_in(&lima)?;
    let file = stage.path().join(&archive);
    std::fs::write(&file, &bytes)?;
    let unpacked = stage.path().join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    let output = tokio::process::Command::new("tar")
        .arg("-xzf")
        .arg(&file)
        .arg("-C")
        .arg(&unpacked)
        .stdin(Stdio::null())
        .output()
        .await
        .context("unpacking needs `tar`")?;
    ensure!(
        output.status.success(),
        "unpacking Lima failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    ensure!(
        unpacked.join("bin/limactl").is_file(),
        "the Lima archive did not contain bin/limactl"
    );
    let destination = lima.join(LIMA_VERSION);
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(&unpacked, &destination)?;
    point(&lima.join("current"), Path::new(LIMA_VERSION))?;
    std::fs::create_dir_all(bin(data))?;
    for command in ["limactl", "lima"] {
        if destination.join("bin").join(command).is_file() {
            point(
                &bin(data).join(command),
                &lima.join("current/bin").join(command),
            )?;
        }
    }
    Ok(())
}

/// The name the GitHub CLI publishes this machine's build under, and the archive's extension:
/// a zip on macOS, a tarball on Linux (`tar` on macOS unpacks both).
pub fn gh_platform() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(("macOS_arm64", "zip")),
        ("macos", "x86_64") => Some(("macOS_amd64", "zip")),
        ("linux", "x86_64") => Some(("linux_amd64", "tar.gz")),
        ("linux", "aarch64") => Some(("linux_arm64", "tar.gz")),
        _ => None,
    }
}

/// The GitHub CLI into `<data>/toolchain/gh/<version>/` (its archive unpacks as one directory
/// holding `bin/gh` and `share/`), `current` pointing at it and `gh` linked into the
/// toolchain's `bin`. The archive is checked against the release's checksums file before
/// anything is unpacked. Signing in stays `gh auth login`, which takes a browser.
pub async fn install_gh(data: &Path, releases: &str) -> Result<()> {
    let (platform, extension) =
        gh_platform().context("no GitHub CLI build is published for this machine")?;
    let client = reqwest::Client::builder()
        .user_agent(format!("orochi/{}", env!("CARGO_PKG_VERSION")))
        .build()?;
    let archive = format!("gh_{GH_VERSION}_{platform}.{extension}");
    let base = format!("{releases}/v{GH_VERSION}");
    println!("  downloading the GitHub CLI {GH_VERSION} for {platform}");
    let sums = client
        .get(format!("{base}/gh_{GH_VERSION}_checksums.txt"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = sums
        .lines()
        .find_map(|line| {
            let (sum, file) = line.split_once("  ")?;
            (file.trim() == archive).then(|| sum.trim().to_owned())
        })
        .context("the release lists no checksum for this build; refusing to install it")?;
    let bytes = client
        .get(format!("{base}/{archive}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    {
        use sha2::Digest;
        let actual = format!("{:x}", sha2::Sha256::digest(&bytes));
        ensure!(
            actual == expected,
            "the GitHub CLI download does not match its published checksum"
        );
    }
    let gh = toolchain(data).join("gh");
    std::fs::create_dir_all(&gh)?;
    let stage = tempfile::Builder::new().prefix(".gh-").tempdir_in(&gh)?;
    let file = stage.path().join(&archive);
    std::fs::write(&file, &bytes)?;
    let unpacked = stage.path().join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    let output = tokio::process::Command::new("tar")
        .arg("-xf")
        .arg(&file)
        .arg("-C")
        .arg(&unpacked)
        .stdin(Stdio::null())
        .output()
        .await
        .context("unpacking needs `tar`")?;
    ensure!(
        output.status.success(),
        "unpacking the GitHub CLI failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    // One directory named after the archive holds everything; take whatever it is called.
    let top = std::fs::read_dir(&unpacked)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.join("bin/gh").is_file())
        .context("the GitHub CLI archive did not contain bin/gh")?;
    let destination = gh.join(GH_VERSION);
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(&top, &destination)?;
    point(&gh.join("current"), Path::new(GH_VERSION))?;
    std::fs::create_dir_all(bin(data))?;
    point(&bin(data).join("gh"), &gh.join("current/bin/gh"))?;
    Ok(())
}

/// serve-sim, the helper that carries touches to the iOS Simulator and reads its screen as text
/// (<https://github.com/EvanBacon/serve-sim>, Apache-2.0): pinned, and the registry's integrity
/// checked against the pin, since the package ships executables.
const SERVE_SIM_VERSION: &str = "0.1.49";
const SERVE_SIM_INTEGRITY: &str = "sha512-Q2SC29YDY30+qrfNA7Auv4etGqe++FYT3bionmpnKi3kd1xgisI/ohSyrrLqD9N5UsBMXjITcVecxMCQAV5sgg==";

/// Wanted on a Mac that has Xcode's simulator tools, where the simulator is on and serve-sim is
/// not already there. Never fatal: Orochi still screenshots, installs and reads logs without it.
fn serve_sim_wanted(config: &Config, data: &Path) -> bool {
    #[cfg(unix)]
    {
        config.simulator.enabled
            && cfg!(target_os = "macos")
            && cfg!(target_arch = "aarch64")
            && crate::simulator::find_serve_sim(&config.simulator, data).is_none()
            && crate::simulator::available(&config.simulator)
    }
    #[cfg(not(unix))]
    {
        let _ = (config, data);
        false
    }
}

/// serve-sim into `<data>/toolchain/serve-sim/`, install scripts off as for every package here.
pub async fn install_serve_sim(data: &Path) -> Result<()> {
    let path = search_path(Some(data));
    let npm = discovery::find_in("npm", &path).context("npm was not found")?;
    let root = toolchain(data);
    std::fs::create_dir_all(&root)?;
    let stage = tempfile::Builder::new()
        .prefix(".setup-")
        .tempdir_in(&root)?;
    // npm compares its prefix with the real working directory when writing lockfile keys.
    // Use the same path for both, including on macOS where /var points to /private/var.
    let prefix = stage.path().canonicalize()?;
    let output = tokio::process::Command::new(npm)
        .args(["install", "--prefix"])
        .arg(&prefix)
        .arg("--cache")
        .arg(root.join("npm-cache"))
        .args([
            "--registry=https://registry.npmjs.org",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
        ])
        .arg(format!("serve-sim@{SERVE_SIM_VERSION}"))
        .current_dir(&prefix)
        .env("PATH", &path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(
        output.status.success(),
        "npm install of serve-sim failed: {}",
        crate::context::bounded(&String::from_utf8_lossy(&output.stderr), 2000)
    );
    let lock: serde_json::Value = serde_json::from_slice(&std::fs::read(
        stage.path().join("node_modules/.package-lock.json"),
    )?)?;
    ensure!(
        lock["packages"]["node_modules/serve-sim"]["integrity"] == SERVE_SIM_INTEGRITY,
        "the serve-sim the registry served is not the pinned {SERVE_SIM_VERSION}"
    );
    ensure!(
        stage
            .path()
            .join("node_modules/serve-sim/dist/serve-sim.js")
            .is_file(),
        "serve-sim installed no dist/serve-sim.js"
    );
    let destination = root.join("serve-sim");
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(stage.keep(), &destination)?;
    Ok(())
}

/// The browser engine is wanted where the browser is on, the settings do not ask for Chrome
/// instead (or ask for it where Orochi puts none in), and a build is published for this machine.
fn servo_wanted(config: &Config) -> bool {
    cfg!(unix)
        && config.browser.enabled
        && (config.browser.engine != crate::config::BrowserEngine::Chromium
            || !crate::browser::chrome::wanted(&config.browser))
        && servo_target().is_some()
}

/// The target a release names the engine's build for this machine by.
pub fn servo_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        _ => None,
    }
}

async fn install_servo_step(config: &Config, data: &Path, releases: &str) -> Result<Outcome> {
    #[cfg(unix)]
    if let Some(found) = crate::browser::engine::find_servo(&config.browser, data) {
        return Ok(Outcome::Skipped(format!(
            "orochi-servo at {}",
            found.display()
        )));
    }
    let _ = config;
    install_servo(data, releases).await?;
    Ok(Outcome::Done(format!(
        "orochi-servo {} under {}",
        env!("CARGO_PKG_VERSION"),
        toolchain(data).join("servo").display()
    )))
}

/// The browser engine into `<data>/toolchain/servo/<version>/orochi-servo`, `current` pointing
/// at it, from this repository's release of the version that is running. The archive is
/// checked against the `.sha256` published beside it before anything is unpacked, as the CLI's
/// own `install.sh` checks its download. The engine is large (125 MB on macOS arm64), which
/// is why it is put in here, once, and is not carried in an app bundle.
pub async fn install_servo(data: &Path, releases: &str) -> Result<()> {
    let target = servo_target().context("no browser engine is published for this machine")?;
    let version = env!("CARGO_PKG_VERSION");
    let name = format!("orochi-servo-{version}-{target}");
    let base = format!("{releases}/v{version}");
    let client = reqwest::Client::builder()
        .user_agent(format!("orochi/{version}"))
        .build()?;
    println!("  downloading the browser engine {version} for {target}");
    let published = client
        .get(format!("{base}/{name}.tar.gz.sha256"))
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("release v{version} has no browser engine for {target}"))?
        .text()
        .await?;
    let expected = published
        .split_whitespace()
        .next()
        .context("the published checksum is empty; refusing to install the engine")?
        .to_owned();
    let bytes = client
        .get(format!("{base}/{name}.tar.gz"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    {
        use sha2::Digest;
        let actual = format!("{:x}", sha2::Sha256::digest(&bytes));
        ensure!(
            actual == expected,
            "the browser engine download does not match its published checksum"
        );
    }
    let servo = toolchain(data).join("servo");
    std::fs::create_dir_all(&servo)?;
    let stage = tempfile::Builder::new()
        .prefix(".servo-")
        .tempdir_in(&servo)?;
    let file = stage.path().join(format!("{name}.tar.gz"));
    std::fs::write(&file, &bytes)?;
    let output = tokio::process::Command::new("tar")
        .arg("-xzf")
        .arg(&file)
        .arg("-C")
        .arg(stage.path())
        .stdin(Stdio::null())
        .output()
        .await
        .context("unpacking needs `tar`")?;
    ensure!(
        output.status.success(),
        "unpacking the browser engine failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let unpacked = stage.path().join(&name).join("orochi-servo");
    ensure!(
        unpacked.is_file(),
        "the browser engine archive did not contain orochi-servo"
    );
    let destination = servo.join(version);
    std::fs::create_dir_all(&destination)?;
    let installed = destination.join("orochi-servo");
    std::fs::copy(&unpacked, destination.join("orochi-servo.new"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            destination.join("orochi-servo.new"),
            std::fs::Permissions::from_mode(0o755),
        )?;
    }
    std::fs::rename(destination.join("orochi-servo.new"), &installed)?;
    // `mise run servo` makes `current` a directory of its own; this makes it a link.
    let current = servo.join("current");
    if current.is_dir() && !current.is_symlink() {
        std::fs::remove_dir_all(&current)?;
    }
    point(&current, Path::new(version))?;
    Ok(())
}

/// The default configuration, as `orochi config init` writes it.
pub fn write_config(path: &Path) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(toml::to_string_pretty(&Config::default())?.as_bytes())?;
    Ok(())
}

/// The name nodejs.org publishes this machine's build under.
pub fn node_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

/// The newest release of the line put in, from the index nodejs.org publishes; falling back to
/// the newest LTS the adapters accept where the line is not listed.
fn choose(index: &[serde_json::Value]) -> Option<String> {
    let version = |entry: &serde_json::Value| entry["version"].as_str().map(str::to_owned);
    index
        .iter()
        .find(|e| version(e).and_then(|v| major(&v)) == Some(NODE_MAJOR))
        .or_else(|| {
            index.iter().find(|e| {
                e["lts"].as_str().is_some()
                    && version(e)
                        .and_then(|v| major(&v))
                        .is_some_and(|m| m >= NODE_MINIMUM)
            })
        })
        .and_then(version)
}

/// Node.js into `<data>/toolchain/node/<version>/`, `current` pointing at it. The archive is
/// checked against the release's SHASUMS256.txt before anything is unpacked.
async fn install_node(data: &Path, dist: &str) -> Result<String> {
    let platform = node_platform().context(
        "no Node.js build is published for this machine; install Node.js 22 or later yourself",
    )?;
    let client = reqwest::Client::builder()
        .user_agent(format!("orochi/{}", env!("CARGO_PKG_VERSION")))
        .build()?;
    let index: Vec<serde_json::Value> = serde_json::from_slice(
        &client
            .get(format!("{dist}/index.json"))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?,
    )
    .context("reading the Node.js release index")?;
    let version = choose(&index).context("no Node.js release the adapters accept is listed")?;
    let name = format!("node-{version}-{platform}");
    let archive = format!("{name}.tar.gz");
    println!("  downloading Node.js {version} for {platform}");
    let sums = client
        .get(format!("{dist}/{version}/SHASUMS256.txt"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = sums
        .lines()
        .find_map(|line| {
            let (sum, file) = line.split_once("  ")?;
            (file.trim() == archive).then(|| sum.trim().to_owned())
        })
        .context("the release lists no checksum for this build; refusing to install it")?;
    let bytes = client
        .get(format!("{dist}/{version}/{archive}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    {
        use sha2::Digest;
        let actual = format!("{:x}", sha2::Sha256::digest(&bytes));
        ensure!(
            actual == expected,
            "the Node.js download does not match its published checksum"
        );
    }
    let node = toolchain(data).join("node");
    std::fs::create_dir_all(&node)?;
    let stage = tempfile::Builder::new()
        .prefix(".node-")
        .tempdir_in(&node)?;
    let file = stage.path().join(&archive);
    std::fs::write(&file, &bytes)?;
    let unpacked = tokio::process::Command::new("tar")
        .arg("-xzf")
        .arg(&file)
        .arg("-C")
        .arg(stage.path())
        .stdin(Stdio::null())
        .output()
        .await
        .context("unpacking needs `tar`")?;
    ensure!(
        unpacked.status.success(),
        "unpacking Node.js failed: {}",
        String::from_utf8_lossy(&unpacked.stderr).trim()
    );
    let destination = node.join(&version);
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(stage.path().join(&name), &destination)?;
    ensure!(
        destination.join("bin/node").is_file(),
        "the Node.js archive did not contain bin/node"
    );
    point(&node.join("current"), Path::new(&version))?;
    Ok(version)
}

/// `link` → `target`, replaced atomically.
fn point(link: &Path, target: &Path) -> Result<()> {
    let fresh = link.with_extension("new");
    let _ = std::fs::remove_file(&fresh);
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, &fresh)?;
    #[cfg(not(unix))]
    std::os::windows::fs::symlink_dir(target, &fresh)?;
    std::fs::rename(&fresh, link)?;
    Ok(())
}

/// An agent's CLI from the npm registry into `<data>/toolchain/cli/<agent>/`, with install
/// scripts disabled as the adapters are, and its command linked into `<data>/toolchain/bin`.
async fn install_cli(data: &Path, package: &Package) -> Result<()> {
    let path = search_path(Some(data));
    let npm = discovery::find_in("npm", &path).context("npm was not found")?;
    let Source::Npm(spec) = &package.source else {
        unreachable!("npm installs npm packages")
    };
    let cli = toolchain(data).join("cli");
    std::fs::create_dir_all(&cli)?;
    std::fs::create_dir_all(bin(data))?;
    let stage = tempfile::Builder::new()
        .prefix(".setup-")
        .tempdir_in(&cli)?;
    let output = tokio::process::Command::new(npm)
        .args(["install", "--prefix"])
        .arg(stage.path())
        .arg("--cache")
        .arg(toolchain(data).join("npm-cache"))
        .args([
            "--registry=https://registry.npmjs.org",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
        ])
        .arg(format!("{spec}@latest"))
        .current_dir(stage.path())
        .env("PATH", &path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(
        output.status.success(),
        "npm install of {spec} failed: {}",
        crate::context::bounded(&String::from_utf8_lossy(&output.stderr), 2000)
    );
    let installed = stage.path().join("node_modules/.bin").join(&package.native);
    ensure!(
        installed.exists(),
        "{spec} installed no `{}` command",
        package.native
    );
    let destination = cli.join(&package.agent);
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(stage.keep(), &destination)?;
    point(
        &bin(data).join(&package.native),
        &destination.join("node_modules/.bin").join(&package.native),
    )?;
    Ok(())
}

/// Antigravity into `<data>/toolchain/antigravity/`: the ACP server's archive, checked against
/// the pinned SHA-256 before `unzip` touches it, unpacked whole (the server keeps a second
/// executable beside itself) and reached through a wrapper at `toolchain/bin/agy_acp_server.par`
/// that runs it in place — on Linux with the `--uid=` the registry lists; and the `agy` CLI
/// as its install script fetches it, the manifest's SHA-512 checked, placed at
/// `toolchain/bin/agy`. The script's shell-profile edits are left out: Orochi's own lookup
/// finds both.
pub async fn install_antigravity(data: &Path, source: &AntigravitySource) -> Result<()> {
    let (archive, pinned, manifest) =
        antigravity_build().context("Antigravity publishes no build for this machine")?;
    let expected = source.acp_sha256.as_deref().unwrap_or(pinned);
    let client = reqwest::Client::builder()
        .user_agent(format!("orochi/{}", env!("CARGO_PKG_VERSION")))
        .build()?;
    let root = toolchain(data).join("antigravity");
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(bin(data))?;
    let stage = tempfile::Builder::new()
        .prefix(".antigravity-")
        .tempdir_in(&root)?;

    println!("  downloading the ACP server {ANTIGRAVITY_ACP_VERSION}");
    let bytes = client
        .get(format!("{}/{archive}", source.acp_releases))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    {
        use sha2::Digest;
        let actual = format!("{:x}", sha2::Sha256::digest(&bytes));
        ensure!(
            actual == expected,
            "the Antigravity ACP server download does not match the checksum Orochi was built with; a newer Orochi may know the newer release"
        );
    }
    let zip = stage.path().join("acp.zip");
    std::fs::write(&zip, &bytes)?;
    drop(bytes);
    let unpacked = stage.path().join("acp");
    std::fs::create_dir_all(&unpacked)?;
    let output = tokio::process::Command::new("unzip")
        .arg("-q")
        .arg(&zip)
        .arg("-d")
        .arg(&unpacked)
        .stdin(Stdio::null())
        .output()
        .await
        .context("unpacking needs `unzip`")?;
    ensure!(
        output.status.success(),
        "unpacking the Antigravity ACP server failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let server = unpacked.join("agy_acp_server.par");
    ensure!(
        server.is_file(),
        "the Antigravity ACP server archive did not contain agy_acp_server.par"
    );
    let destination = root.join(ANTIGRAVITY_ACP_VERSION);
    if destination.exists() {
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(&unpacked, &destination)?;
    point(&root.join("current"), Path::new(ANTIGRAVITY_ACP_VERSION))?;
    let uid = if cfg!(target_os = "linux") {
        " --uid="
    } else {
        ""
    };
    let wrapper = bin(data).join("agy_acp_server.par");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\n# Written by orochi setup: runs the Antigravity ACP server where its files are.\nexec '{}'{uid} \"$@\"\n",
            root.join("current/agy_acp_server.par")
                .display()
                .to_string()
                .replace('\'', "'\\''")
        ),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
    }

    println!("  downloading the agy CLI");
    let manifest: serde_json::Value = serde_json::from_slice(
        &client
            .get(format!("{}/{manifest}.json", source.cli_manifests))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?,
    )
    .context("reading the Antigravity CLI manifest")?;
    let url = manifest["url"]
        .as_str()
        .context("the Antigravity CLI manifest names no archive")?;
    let sha512 = manifest["sha512"]
        .as_str()
        .context("the Antigravity CLI manifest carries no checksum; refusing to install it")?;
    let bytes = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    {
        use sha2::Digest;
        let actual = format!("{:x}", sha2::Sha512::digest(&bytes));
        ensure!(
            actual == sha512,
            "the Antigravity CLI download does not match its manifest's checksum"
        );
    }
    let cli = stage.path().join("cli");
    std::fs::create_dir_all(&cli)?;
    let agy = if url.contains(".tar.gz") {
        let tarball = stage.path().join("cli.tar.gz");
        std::fs::write(&tarball, &bytes)?;
        let output = tokio::process::Command::new("tar")
            .arg("-xzf")
            .arg(&tarball)
            .arg("-C")
            .arg(&cli)
            .arg("antigravity")
            .stdin(Stdio::null())
            .output()
            .await
            .context("unpacking needs `tar`")?;
        ensure!(
            output.status.success(),
            "unpacking the Antigravity CLI failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        cli.join("antigravity")
    } else {
        let file = cli.join("agy");
        std::fs::write(&file, &bytes)?;
        file
    };
    ensure!(
        agy.is_file(),
        "the Antigravity CLI archive did not contain `antigravity`"
    );
    let placed = bin(data).join("agy.new");
    std::fs::copy(&agy, &placed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&placed, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&placed, bin(data).join("agy"))?;
    Ok(())
}

/// What `orochi setup` prints without `--json`.
pub fn describe(status: &Status) -> String {
    let mut out = String::new();
    let line = |name: &str, tool: &Tool| {
        format!(
            "{:<12} {:<18} {}\n",
            name,
            match (&tool.path, tool.ok) {
                (Some(_), true) if tool.managed => "ready (orochi)",
                (Some(_), true) => "ready",
                (Some(_), false) => "too old",
                (None, _) => "not found",
            },
            tool.version
                .as_deref()
                .map(|v| v.to_owned())
                .or_else(|| tool.path.as_ref().map(|p| p.display().to_string()))
                .unwrap_or_default()
        )
    };
    out.push_str(&line("node", &status.node));
    out.push_str(&line("npm", &status.npm));
    out.push_str(&line("git", &status.git));
    out.push_str(&line("gh", &status.gh));
    for agent in &status.agents {
        out.push_str(&format!(
            "{:<12} {:<18} {}\n",
            agent.id,
            agent.status,
            match agent.signed_in {
                Some(true) => "signed in".to_owned(),
                Some(false) => format!(
                    "not signed in{}",
                    agent
                        .login
                        .as_deref()
                        .map(|l| format!(" (run `{l}`)"))
                        .unwrap_or_default()
                ),
                None => String::new(),
            }
        ));
        if !matches!(agent.status.as_str(), "ready" | "adapter_required") {
            if let Some(package) = &agent.package {
                out.push_str(&format!(
                    "  install with `orochi setup --install {}` ({package})\n",
                    agent.id
                ));
            } else if let Some(docs) = &agent.docs {
                out.push_str(&format!("  install by hand: {docs}\n"));
            }
        }
    }
    out.push_str(&format!(
        "{:<12} {:<18} {}\n",
        "sandbox",
        match (&status.sandbox.vm, status.sandbox.supported) {
            (Some(state), _) => format!("VM {}", state.to_lowercase()),
            (None, true) => "not set up".to_owned(),
            (None, false) => "unsupported here".to_owned(),
        },
        if status.sandbox.vm.is_none() && status.sandbox.supported {
            "set up with `orochi setup --sandbox`"
        } else {
            ""
        }
    ));
    out.push_str(if status.ready {
        "Ready.\n"
    } else {
        "Not ready: install or sign in to at least one agent.\n"
    });
    out
}
