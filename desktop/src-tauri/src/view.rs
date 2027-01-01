//! Everything the window is allowed to ask for.
//!
//! The app's claim is that a screen is a query. So this layer holds no state of its own beyond
//! a read cursor: it opens the conversation store, reads the `v_*` views through the same
//! typed functions `orochi threads` uses, and writes only the four things a client may write —
//! a queued turn, an answer, a control, and its own view state.
//!
//! It never speaks to a host, and there is no second protocol: a message sent from here is a
//! row, and the host that owns the thread finds it on its next look.

/// Starts `orochi host` for a thread; see `orochi::chat::host::spawn`, which the command line
/// shares so that a message sent from anywhere finds a host.
pub fn start_host(
    binary: &std::path::Path,
    config: &std::path::Path,
    data: &std::path::Path,
    thread: &str,
) -> Result<()> {
    let global = [
        "--config".into(),
        config.as_os_str().to_owned(),
        "--data-dir".into(),
        data.as_os_str().to_owned(),
    ];
    orochi::chat::host::spawn(binary, &global, data, thread)
}

/// A worktree of Orochi's own, removed when the last thread in it is deleted.
pub fn make_worktree(config: &Path, root: &Path) -> Result<std::path::PathBuf> {
    let root = root.canonicalize()?;
    let config = orochi::config::Config::load(config).unwrap_or_default();
    let main = orochi::worktrees::main_checkout(&root)?;
    let name = orochi::worktrees::fresh_name(&main);
    orochi::worktrees::create(&root, &name, &config.workspaces.branch_prefix)
}
mod routines;

use anyhow::{Context, Result, bail, ensure};
use orochi::activity::{Activity, FileRow, Origin, ProjectRow, Thread, VIEW_API};
use orochi::storage::Store;
use serde::Serialize;
use std::{collections::BTreeSet, path::Path};

/// The status marks of the sidebar, as `docs/desktop-app-design.md` §6.2 lists them.
pub fn mark(status: &str) -> &'static str {
    match status {
        "needs_you" => "!",
        "working" => "◉",
        "queued" => "⋯",
        "held" => "⧗",
        "interrupted" => "⏸",
        "failed" => "×",
        "unread" => "●",
        _ => "○",
    }
}

/// A question waiting for an answer, with the options the agent itself offered. The window
/// never invents one: refusing is the absence of a choice, not a choice of its own.
#[derive(Debug, Clone, Serialize)]
pub struct Prompt {
    pub id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub project: String,
    pub kind: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub role: Option<String>,
    pub title: String,
    pub detail: Option<String>,
    pub options: Vec<(String, String)>,
    pub created_at: i64,
    pub work_notification: bool,
    /// Asked by a seat that is not the lead, which reads only: the card says so, because what
    /// it wants to run can still write.
    pub read_only: bool,
    pub lead: bool,
    /// An `apply` question: the worktree whose merge trial is waiting, so the Work pane can
    /// put the buttons on that worktree's row.
    pub workspace: Option<String>,
    /// A question the agent asked the person (`acp::question_request`), whose options are its
    /// answers: saying no to it is skipping it.
    pub question: bool,
}

/// What the window puts before a project's id to name its own checkout, as it names a thread by
/// the thread's id: `ws:<project>` (`View::cwd`).
pub const WORKSPACE: &str = "ws:";

/// One commit of the history graph: its parents say where the lines go.
#[derive(Debug, Clone, Serialize)]
pub struct GitCommit {
    pub hash: String,
    pub parents: Vec<String>,
    /// Branches, tags and `HEAD` that point at it, as `git log --decorate` says them.
    pub refs: Vec<String>,
    pub subject: String,
    /// Seconds.
    pub at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitWorktree {
    pub path: String,
    pub head: String,
    pub branch: Option<String>,
    /// The folder the window is looking at.
    pub current: bool,
    /// The clone itself, which `git worktree list` names first.
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitBranch {
    pub name: String,
    pub head: String,
    pub current: bool,
    pub subject: String,
}

/// A checkout's git as one screen: where it is, what is changed, which worktrees and branches
/// there are, and the recent history to draw as a graph.
#[derive(Debug, Clone, Serialize)]
pub struct GitOverview {
    pub branch: Option<String>,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub worktrees: Vec<GitWorktree>,
    pub branches: Vec<GitBranch>,
    pub commits: Vec<GitCommit>,
}

/// A folder a thread can be started in: one the store already knows about.
#[derive(Debug, Clone, Serialize)]
pub struct Folder {
    pub name: String,
    pub root: String,
    pub threads: i64,
    pub updated_at: Option<i64>,
}

/// Where a folder's agents run (`host`, `container` or `vm`), for the new-thread dialog.
#[derive(Debug, Clone, Serialize)]
pub struct Placement {
    pub ask: bool,
    pub mode: String,
    /// What the folder's sandbox was made as, where it has one.
    pub tier: Option<String>,
    pub docker: bool,
    pub name: Option<String>,
    /// Where a conversation in this folder may run. A folder with a sandbox: this machine, the
    /// runner and what the sandbox was made as (`container` or `vm`); one without: every place,
    /// the sandboxed ones made the first time they are chosen.
    pub options: Vec<String>,
    /// Of `options`, the ones that need nothing made: a conversation can start in them now.
    pub ready: Vec<String>,
}

/// Records where a folder's agents run, creating or recreating its sandbox where the choice
/// needs one. Slow (an instance is made) and needs no window state, so the shell runs it off
/// the window's connection.
fn place_mode(mode: &str) -> Result<orochi::sandbox::Mode> {
    use orochi::sandbox::Mode;
    Ok(match mode {
        "host" => Mode::Host,
        "container" => Mode::Container,
        "vm" => Mode::Vm,
        "runner" => Mode::Runner,
        other => bail!("no such place to run: {other}"),
    })
}

/// What `place` needs on this machine before it can make a sandbox, put in the first time a
/// project is given one: Lima, the VM and the image (`orochi::setup::sandbox_on_demand`).
pub async fn prepare_place(config: &Path, data: &Path, mode: &str) -> Result<()> {
    use orochi::sandbox::Mode;
    let mode = place_mode(mode)?;
    if !mode.sandboxed() {
        return Ok(());
    }
    let config = orochi::config::Config::load(config)?;
    let tier = if mode == Mode::Vm {
        Mode::Vm
    } else {
        Mode::Container
    };
    orochi::setup::sandbox_on_demand(&config.sandbox, data, tier, orochi::setup::LIMA_RELEASES)
        .await
}

pub fn place(config: &Path, data: &Path, root: &Path, mode: &str, docker: bool) -> Result<()> {
    use orochi::sandbox::{State, ops};
    let mode = place_mode(mode)?;
    let root = root.canonicalize()?;
    let config = orochi::config::Config::load(config)?;
    let sandbox = &config.sandbox;
    let existing = State::load(data)?.exact(&root).cloned();
    match existing {
        Some(_) => {
            ops::set_mode(sandbox, data, &root, mode)?;
        }
        None if mode.sandboxed() => {
            ops::create(
                sandbox,
                data,
                &root,
                ops::Create {
                    mode,
                    docker,
                    shadow: sandbox.shadow.clone(),
                    ports: vec![],
                },
            )?;
        }
        None => {}
    }
    Ok(())
}

/// The Sandboxes screen: the host, every project's sandbox, and what was last asked of them.
#[derive(Debug, Clone, Serialize)]
pub struct Sandboxes {
    /// `lima` (a VM on this machine) or `incus` (a client for an Incus host elsewhere).
    pub client: String,
    pub local: bool,
    /// The Lima VM's state (`Running`, `Stopped`), `None` where it was never created or the
    /// client is `incus`.
    pub vm: Option<String>,
    /// Whether Incus answered; nothing below is current without it.
    pub reachable: bool,
    pub projects: Vec<SandboxRow>,
    pub jobs: Vec<orochi::sandbox::jobs::Job>,
    /// What each agent is signed in with inside, carried from this machine: names, never values.
    pub auth: Vec<orochi::sandbox::auth::Report>,
    /// Ports of this machine that `localhost` inside reaches (local model servers).
    pub host_ports: Vec<u16>,
}
#[derive(Debug, Clone, Serialize)]
pub struct SandboxRow {
    pub name: String,
    pub root: String,
    pub mode: String,
    pub tier: String,
    pub docker: bool,
    pub status: String,
    pub address: Option<String>,
    /// Where its HTTP services open here, as a pattern with `<port>` in it: the VM's gateway,
    /// which needs nothing configured on this machine.
    pub url: String,
    /// Ports at this machine's 127.0.0.1 while it is focused.
    pub focused: Vec<u16>,
    /// An operation on it is still running.
    pub busy: bool,
}

/// What a conversation started from an issue is named and opens with.
#[derive(Debug, Clone, Serialize)]
pub struct IssueDraft {
    pub title: String,
    pub text: String,
}

/// Why GitHub could not be read, with which of the two things the window can offer a way out
/// of: `no_gh` (it can put the GitHub CLI in) and `signed_out` (it can open the sign-in).
#[derive(Debug, Clone, Serialize)]
pub struct IssueError {
    pub kind: &'static str,
    pub message: String,
}

impl From<anyhow::Error> for IssueError {
    fn from(error: anyhow::Error) -> Self {
        use orochi::github::Trouble;
        Self {
            kind: match orochi::github::trouble(&error) {
                // Only where a build of it is published is there anything to offer.
                Some(Trouble::NoGh) if orochi::setup::gh_platform().is_some() => "no_gh",
                Some(Trouble::SignedOut { .. }) => "signed_out",
                _ => "other",
            },
            message: format!("{error:#}"),
        }
    }
}

/// `gh auth login` for the project's GitHub host, as a line for a terminal: the sign-in takes
/// a browser and a keyboard, as every agent's does.
pub fn github_login_command(data: &Path, root: &Path) -> Result<String> {
    let repo = issue_repository(root)?;
    Ok(orochi::github::login_command(
        &orochi::github::gh(data)?,
        &repo,
    ))
}

fn issue_repository(root: &Path) -> Result<orochi::github::Repo> {
    ensure!(root.is_dir(), "{} is not a folder", root.display());
    orochi::github::repository(root)
        .context("this project's remote is not a GitHub repository, so it has no issues to read")
}

/// The Issues page: the issues of the repository the project's remote names, and nothing wider
/// (no GitHub Project, no organization). Asked of GitHub through `gh` each time, so it runs off
/// the window's connection and nothing it reads is kept.
pub fn issues(data: &Path, root: &Path, state: &str) -> Result<orochi::github::Listing> {
    use orochi::github;
    let which = github::Which::parse(state)?;
    let repo = issue_repository(root)?;
    Ok(github::Listing {
        repository: repo.slug(),
        url: repo.url(),
        issues: github::list(&github::gh(data)?, &repo, which, github::PAGE)?,
    })
}

pub fn board_issues(
    data: &Path,
    root: &Path,
    link: Option<&str>,
) -> Result<orochi::github::BoardIssues> {
    use orochi::github;
    let repo = issue_repository(root)?;
    github::board_issues(&github::gh(data)?, &repo, link)
}

/// One issue and what was said under it.
pub fn issue(data: &Path, root: &Path, number: u64) -> Result<orochi::github::Issue> {
    use orochi::github;
    github::show(&github::gh(data)?, &issue_repository(root)?, number)
}

/// Says the person's words under the issue on GitHub, as the account `gh` is signed in to.
/// This is the one thing the page writes to GitHub, and only what was typed into it.
pub fn issue_comment(
    data: &Path,
    root: &Path,
    number: u64,
    body: &str,
) -> Result<orochi::github::Comment> {
    use orochi::github;
    github::comment(&github::gh(data)?, &issue_repository(root)?, number, body)
}

/// The draft a conversation started from an issue opens with. It is put in the composer, never
/// sent: an issue is someone else's text, and what to do about it is the person's to say.
pub fn issue_draft(data: &Path, root: &Path, number: u64) -> Result<IssueDraft> {
    use orochi::github;
    let repo = issue_repository(root)?;
    let issue = github::show(&github::gh(data)?, &repo, number)?;
    Ok(IssueDraft {
        title: github::title(&issue.row),
        text: github::brief(&repo, &issue),
    })
}

/// Opens the repository's issues, or one of them, on GitHub. The address is made here from the
/// folder's remote and a number: the window never names a page to open.
pub fn open_issue(root: &Path, number: Option<u64>) -> Result<()> {
    let repo = issue_repository(root)?;
    let url = match number {
        Some(number) => format!("{}/issues/{number}", repo.url()),
        None => format!("{}/issues", repo.url()),
    };
    open_in_browser(&url)
}

fn open_in_browser(url: &str) -> Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/bin/open")
    } else if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        std::process::Command::new("xdg-open")
    };
    command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("could not open the browser")?;
    Ok(())
}

/// Reads the Sandboxes screen. It asks Incus (through the VM), so it is slow enough to run off
/// the window's connection.
/// The side pane asks for one project and needs neither sign-in reports nor job logs.
pub fn sandboxes(config: &Path, data: &Path, project: Option<&str>) -> Result<Sandboxes> {
    use orochi::sandbox::{State, jobs, ops};
    let config = orochi::config::Config::load(config).unwrap_or_default();
    let sandbox = &config.sandbox;
    let lima = sandbox.client == orochi::config::SandboxClient::Lima;
    let vm = if lima {
        ops::vm_status(sandbox).ok().flatten()
    } else {
        None
    };
    let jobs = jobs::list(data, 8)?;
    let busy: Vec<&Path> = jobs
        .iter()
        .filter(|j| j.exit.is_none())
        .filter_map(|j| j.request.root())
        .collect();
    let state = State::load(data)?;
    let asked = !lima || vm.as_deref() == Some("Running");
    let rows = if asked {
        ops::statuses(sandbox, data)?
    } else {
        state
            .projects
            .iter()
            .map(|p| (p.clone(), "stopped".to_owned(), None))
            .collect()
    };
    let reachable = asked
        && orochi::sandbox::Incus::new(sandbox)
            .run(&["project", "show", &sandbox.project])
            .is_ok()
        && rows.iter().all(|(_, status, _)| status != "unreachable");
    Ok(Sandboxes {
        local: !lima && sandbox.remote.is_empty(),
        client: if lima { "lima" } else { "incus" }.into(),
        vm,
        reachable,
        projects: rows
            .into_iter()
            .filter(|(row, _, _)| project.is_none_or(|name| name == row.name))
            .map(|(project, status, address)| SandboxRow {
                focused: state
                    .focus
                    .as_ref()
                    .filter(|f| f.name == project.name)
                    .map(|f| f.ports.clone())
                    .unwrap_or_default(),
                busy: busy.contains(&project.root.as_path()),
                url: ops::url(sandbox, &project.name, None),
                name: project.name,
                root: project.root.to_string_lossy().into_owned(),
                mode: project.mode.key().into(),
                tier: project.tier.key().into(),
                docker: project.docker,
                status,
                address,
            })
            .collect(),
        jobs: if project.is_some() { vec![] } else { jobs },
        auth: config
            .agents
            .iter()
            .filter(|a| project.is_none() && a.enabled && !a.routing_only)
            .filter_map(|a| orochi::sandbox::auth::report(a, data, &config.mcp).ok())
            .collect(),
        host_ports: sandbox.host_ports.clone(),
    })
}

/// The Setup screen: what this machine has of what Orochi needs, and what was last asked to
/// be put in. Asked when the window opens, so a window that can route to nothing says so
/// first, and offers to install what is missing rather than showing an empty list.
#[derive(Debug, Clone, Serialize)]
pub struct Setup {
    #[serde(flatten)]
    pub status: orochi::setup::Status,
    /// Setup jobs, newest first: the one running, and what the last ones said.
    pub jobs: Vec<orochi::sandbox::jobs::Job>,
    /// The steps of the last run, as far as it got.
    pub progress: Option<orochi::setup::Progress>,
    /// The decision model: what is chosen and recommended, its download, and the jobs that
    /// chose it, newest first.
    pub decision: orochi::decision::Status,
    pub decision_download: Option<orochi::decision::local::Download>,
    pub decision_jobs: Vec<orochi::sandbox::jobs::Job>,
}

/// Reads the Setup screen. It runs `node --version` and looks for sign-ins, so it runs off
/// the window's connection.
pub fn setup(config: &Path, data: &Path) -> Result<Setup> {
    orochi::harness::load(data);
    let loaded = orochi::config::Config::load(config).unwrap_or_default();
    let status = orochi::setup::status(&loaded, config, data);
    let all = orochi::sandbox::jobs::list(data, 20)?;
    let jobs = all
        .iter()
        .filter(|j| matches!(j.request, orochi::sandbox::jobs::Request::Prepare { .. }))
        .take(3)
        .cloned()
        .collect();
    let decision_jobs = all
        .into_iter()
        .filter(|j| matches!(j.request, orochi::sandbox::jobs::Request::Decision { .. }))
        .take(3)
        .collect();
    let progress = orochi::setup::Progress::read(data);
    Ok(Setup {
        status,
        jobs,
        progress,
        decision: orochi::decision::status(&loaded.decision, data),
        decision_download: orochi::decision::local::Download::read(&orochi::decision::local::home(
            data,
            &loaded.decision,
        )),
        decision_jobs,
    })
}

/// Where the big things go: the Storage page. Reading the VM's state runs `limactl`.
pub fn places(config: &Path, data: &Path) -> Result<Vec<orochi::places::Place>> {
    let loaded = orochi::config::Config::load(config).unwrap_or_default();
    Ok(orochi::places::read(&loaded, data))
}

/// The simulators on this Mac, for the Simulator tab, as JSON so that the command compiles
/// where there is no simulator.
pub fn simulators(config: &Path) -> Result<serde_json::Value> {
    #[cfg(unix)]
    {
        let loaded = orochi::config::Config::load(config).unwrap_or_default();
        // Android emulators follow the iOS simulators; a machine with only one of the two
        // lists that one.
        let ios = orochi::simulator::devices(&loaded.simulator);
        let android = if loaded.android.enabled {
            orochi::emulator::devices(&loaded.android).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut listed = match ios {
            Ok(devices) => serde_json::to_value(devices)?,
            Err(_) if !android.is_empty() => serde_json::json!([]),
            Err(error) => return Err(error),
        };
        if let Some(all) = listed.as_array_mut() {
            for device in all.iter_mut() {
                device["platform"] = serde_json::json!("ios");
            }
            for device in android {
                all.push(serde_json::to_value(device)?);
            }
        }
        Ok(listed)
    }
    #[cfg(not(unix))]
    {
        let _ = config;
        Ok(serde_json::json!([]))
    }
}

/// The simulators on this Mac, each with the folder of the agent session driving it
/// (`driven_in`) and, given a conversation's folder, whether that session is the
/// conversation's own (`mine`): an emulator some other project booted is listed, but it is
/// not this conversation's to open a tab for.
pub fn simulators_for(
    config: &Path,
    data: &Path,
    root: Option<&Path>,
) -> Result<serde_json::Value> {
    let mut listed = simulators(config)?;
    let root = root.map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf()));
    if let Some(all) = listed.as_array_mut() {
        for device in all.iter_mut() {
            #[cfg(unix)]
            let driven = device["udid"].as_str().and_then(|udid| {
                if udid.starts_with("android") {
                    orochi::emulator::driver(data, udid)
                } else {
                    orochi::simulator::lease::driver(data, udid)
                }
                .and_then(|(_, cwd)| cwd)
            });
            #[cfg(not(unix))]
            let driven: Option<std::path::PathBuf> = {
                let _ = data;
                None
            };
            let mine = root
                .as_deref()
                .is_some_and(|r| belongs(driven.as_deref(), r));
            device["driven_in"] = serde_json::json!(driven);
            device["mine"] = serde_json::json!(mine);
        }
    }
    Ok(listed)
}

/// Whether something an agent works on in `at` belongs to the conversation in `root`: the
/// conversation's own folder, or a helper's worktree inside it.
pub fn belongs(at: Option<&Path>, root: &Path) -> bool {
    let Some(at) = at else { return false };
    let at = at.canonicalize().unwrap_or_else(|_| at.to_path_buf());
    at.starts_with(root)
}

/// Where to watch a booted simulator (its helper is started if none runs): looking only.
pub fn simulator_watch(
    config: &Path,
    data: &Path,
    device: Option<&str>,
) -> Result<serde_json::Value> {
    #[cfg(unix)]
    {
        let loaded = orochi::config::Config::load(config).unwrap_or_default();
        if device.is_some_and(|d| d.starts_with("android")) {
            return Ok(serde_json::json!({ "screenshots": true, "android": true }));
        }
        if orochi::simulator::find_serve_sim(&loaded.simulator, data).is_none() {
            return Ok(serde_json::json!({
                "screenshots": true,
                "can_install": cfg!(all(target_os = "macos", target_arch = "aarch64")),
            }));
        }
        Ok(serde_json::to_value(orochi::simulator::watch(
            &loaded.simulator,
            data,
            device,
        )?)?)
    }
    #[cfg(not(unix))]
    {
        let _ = (config, data, device);
        bail!("the iOS Simulator is only on a Mac")
    }
}

/// What the person at the window does on a simulator or an emulator of this computer.
#[cfg(unix)]
pub fn simulator_input(
    config: &orochi::config::Config,
    data: &std::path::Path,
    device: &str,
    input: orochi::simulator::phone::Input,
) -> Result<()> {
    orochi::simulator::phone::apply(config, data, device, "window", input)
}

#[cfg(not(unix))]
pub fn simulator_input(
    _config: &orochi::config::Config,
    _data: &std::path::Path,
    _device: &str,
    _input: serde_json::Value,
) -> Result<()> {
    anyhow::bail!("simulators are on a Mac")
}

pub fn simulator_screenshot(config: &Path, device: &str) -> Result<String> {
    #[cfg(unix)]
    {
        let loaded = orochi::config::Config::load(config).unwrap_or_default();
        if device.starts_with("android") {
            let bytes = orochi::emulator::screenshot(&loaded.android, device)?;
            return Ok(format!("data:image/png;base64,{}", base64(&bytes)));
        }
        let bytes = orochi::simulator::screenshot(&loaded.simulator, device)?;
        Ok(format!("data:image/jpeg;base64,{}", base64(&bytes)))
    }
    #[cfg(not(unix))]
    {
        let _ = (config, device);
        bail!("the iOS Simulator is only on a Mac")
    }
}

/// Stores the cloud decision model's key, from the Setup screen's field; it never reaches a
/// command line.
pub fn decision_key(config: &Path, data: &Path, provider: &str, key: &str) -> Result<()> {
    let loaded = orochi::config::Config::load(config).unwrap_or_default();
    orochi::decision::key::put(data, &loaded.decision, provider, key)
}

/// Stops a setup job the window started.
pub fn cancel_job(data: &Path, id: &str) -> Result<()> {
    orochi::sandbox::jobs::cancel(data, id)
}

/// The command that signs an agent in, for a terminal to run: every CLI's sign-in opens a
/// browser and takes something back at the keyboard, which a window cannot.
pub fn setup_login_command(config: &Path, data: &Path, agent: &str) -> Result<String> {
    ensure!(
        !agent.is_empty()
            && agent
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "no such agent: {agent}"
    );
    let loaded = orochi::config::Config::load(config).unwrap_or_default();
    orochi::setup::login_command(&loaded, data, agent)
}

/// Validate the entire selection before opening a window. Keep paths and
/// account names as separate arguments on systems with an argv interface.
pub fn login_invocation(
    binary: &Path,
    config: &Path,
    data: &Path,
    agent: Option<&str>,
) -> Result<std::process::Command> {
    use orochi::login::Selection;
    let mut command = std::process::Command::new(binary);
    command
        .arg("--config")
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("login");
    match agent.map(Selection::parse) {
        None => {}
        Some(Selection::Pending | Selection::PendingOne(_)) => anyhow::bail!("invalid agent name"),
        Some(Selection::Installed) => {
            command.arg("--all");
        }
        Some(Selection::Named(ids)) => {
            orochi::harness::load(data);
            let cfg = orochi::config::Config::load(config)?;
            for id in &ids {
                orochi::login::target(&cfg, id)?;
            }
            command.arg("--").args(ids);
        }
    }
    Ok(command)
}

/// Apple Terminal takes shell text. Quote every word that is not a plain
/// option or account name, including paths with spaces and apostrophes.
pub fn login_terminal_command(
    binary: &Path,
    config: &Path,
    data: &Path,
    agent: Option<&str>,
) -> Result<String> {
    let command = login_invocation(binary, config, data, agent)?;
    terminal_words(&command)
}

pub fn terminal_words(command: &std::process::Command) -> Result<String> {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|word| {
            let s = word.to_str().context("sign-in needs UTF-8 paths")?;
            ensure!(!s.chars().any(char::is_control), "invalid sign-in path");
            Ok(
                if !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                {
                    s.to_owned()
                } else {
                    format!("'{}'", s.replace('\'', "'\\''"))
                },
            )
        })
        .collect::<Result<Vec<_>>>()
        .map(|args| args.join(" "))
}

/// Whether an address in a message is one the person's own browser or mail program may be handed.
pub fn is_web(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    url.len() <= 4096
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && ["https://", "http://", "mailto:"]
            .iter()
            .any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len())
}

/// Allow only setup pages and compiled-in ACP references. A live registry
/// entry cannot supply a new URL for the window to open.
pub fn open_docs(config: &Path, url: &str) -> Result<()> {
    let known = orochi::harness::detect::catalog()
        .iter()
        .any(|row| row.docs == url)
        || {
            let loaded = orochi::config::Config::load(config).unwrap_or_default();
            orochi::setup::status_with(&loaded, config, Path::new("/nonexistent"), false)
                .agents
                .iter()
                .any(|a| a.docs.as_deref() == Some(url))
        };
    ensure!(
        url.starts_with("https://") && known,
        "not a page this window opens"
    );
    open_in_browser(url)
}

/// Opens a link the person clicked in another computer's conversation. An agent wrote it, so
/// nothing but a web address is handed to the system.
pub fn open_web(url: &str) -> Result<()> {
    ensure!(is_web(url), "not an address this window opens");
    if url.to_ascii_lowercase().starts_with("mailto:") {
        return open_in_browser(url);
    }
    open_in_browser(&web_address(url)?)
}

/// The address as a parser reads it, never as it was written.
pub fn web_address(url: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(url).context("not a web address")?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some(),
        "not a web address"
    );
    Ok(parsed.into())
}

/// Stores a value agents in sandboxes read (an API key), in this machine's keychain.
pub fn sandbox_secret(config: &Path, data: &Path, name: &str, value: &str) -> Result<()> {
    let config = orochi::config::Config::load(config).unwrap_or_default();
    orochi::sandbox::auth::Secrets::open(data, &config.mcp).set(name, value)
}

/// The command that signs an agent in for sandboxes, for a terminal to run: it is
/// interactive (a browser, then a token pasted back), which a window cannot be.
pub fn sandbox_login_command(
    binary: &Path,
    config: &Path,
    data: &Path,
    agent: &str,
) -> Result<String> {
    ensure!(
        !agent.is_empty()
            && agent
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "no such agent: {agent}"
    );
    let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    Ok(format!(
        "{} --config {} --data-dir {} sandbox login {agent}",
        quote(binary),
        quote(config),
        quote(data)
    ))
}

/// The command that carries a conversation on in a terminal: the same store, the thread's own
/// folder, and `--thread` naming it, so what was said here is what the terminal picks up.
pub fn terminal_command(
    binary: &Path,
    config: &Path,
    data: &Path,
    cwd: &Path,
    thread: &str,
) -> Result<String> {
    ensure!(
        !thread.is_empty() && thread.chars().all(|c| c.is_ascii_hexdigit() || c == '-'),
        "no such thread: {thread}"
    );
    let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    Ok(format!(
        "cd {} && {} --config {} --data-dir {} --thread {thread} chat",
        quote(cwd),
        quote(binary),
        quote(config),
        quote(data)
    ))
}

/// Starts one sandbox operation in the background, as `orochi sandbox …`.
/// A proposal, asked for through the CLI as `orochi roster suggest --json`: it starts an agent
/// and records what asking cost, which is the CLI's job (process supervision, the ledger), not
/// the window's. The proposal is written down as the decision before it comes back, as the
/// command does; the screen then shows the roster as it now is.
pub fn suggest_roster(
    binary: &Path,
    config: &Path,
    data: &Path,
) -> Result<orochi::roster::Suggestion> {
    let output = std::process::Command::new(binary)
        .args(["--config"])
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("--cwd")
        .arg(data)
        .args(["--json", "roster", "suggest"])
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("starting {}", binary.display()))?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout).context("the proposal could not be read")
}

/// Starts every agent once so the roster has its models to choose from; what each advertised
/// is kept by the core (`discovered.json`).
pub fn refresh_models(binary: &Path, config: &Path, data: &Path) -> Result<()> {
    let output = std::process::Command::new(binary)
        .args(["--config"])
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("--cwd")
        .arg(data)
        .args(["agents", "--discover"])
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("starting {}", binary.display()))?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// What the CLI printed for one `orochi agents …` command. Checking, the registry and adding
/// start agents, reach the network and install, which is the CLI's job as the roster's
/// proposal is; the window only shows what came back.
fn agents_command(binary: &Path, config: &Path, data: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = std::process::Command::new(binary)
        .args(["--config"])
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("--cwd")
        .arg(data)
        .arg("--json")
        .arg("agents")
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("starting {}", binary.display()))?;
    // A check that found an agent it could not ask exits 1 and still printed its report.
    ensure!(
        output.status.success() || !output.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

/// One agent's conformance check, without a prompt: nothing here spends quota.
pub fn check_agent(
    binary: &Path,
    config: &Path,
    data: &Path,
    agent: &str,
) -> Result<orochi::harness::check::Report> {
    let printed = agents_command(binary, config, data, &["check", agent])?;
    let reports: Vec<orochi::harness::check::Report> =
        serde_json::from_slice(&printed).context("the check could not be read")?;
    reports
        .into_iter()
        .next()
        .context("that agent is not installed, so there is nothing to ask")
}

/// Recheck an agent after Terminal sign-in and clear only the request that
/// was pending when the check began. A newer authentication failure survives, and so does one
/// of an agent that opens a session on an expired login: its clean check took the button away
/// from someone who had not signed in (2026-12-23). The finished sign-in command clears that
/// one, and so does the agent's next answer.
pub fn reconcile_login(
    binary: &Path,
    config: &Path,
    data: &Path,
    agent: &str,
) -> Result<orochi::harness::check::Report> {
    let store = orochi::storage::Store::open(data)?;
    let observed = store.login_requests()?.get(agent).copied();
    let report = check_agent(binary, config, data, agent)?;
    orochi::harness::load(data);
    let proves = !orochi::config::Config::load(config)?
        .agents
        .iter()
        .find(|a| a.id == agent)
        .and_then(orochi::harness::of)
        .is_some_and(|h| h.signin.refused_at_prompt);
    if let Some(observed) = observed
        && proves
        && report.failed.is_none()
        && !report.needs_login()
    {
        store.signed_in(agent, observed)?;
    }
    Ok(report)
}

/// A user-provided launch from the local settings screen. Do not accept a
/// shell line, extra global flags, environment variables or credential data.
pub fn register_agent(
    binary: &Path,
    config: &Path,
    data: &Path,
    request: &orochi::harness::Registration,
) -> Result<orochi::harness::check::Report> {
    request.validate()?;
    let name = request.name.as_ref().map(|s| format!("--name={s}"));
    let provider = request.provider.as_ref().map(|s| format!("--provider={s}"));
    let mut args = vec![
        "register",
        request.id.as_str(),
        "--protocol",
        request.protocol.label(),
    ];
    args.extend(name.as_deref());
    args.extend(provider.as_deref());
    args.push("--");
    args.extend(request.launch.iter().map(String::as_str));
    let response = agents_command(binary, config, data, &args)?;
    let report: orochi::harness::check::Report =
        serde_json::from_slice(&response).context("the local ACP check could not be read")?;
    ensure!(
        report.agent == request.id
            && report.acp_version == request.protocol
            && report.harness.as_deref() == Some(request.id.as_str())
            && (report.failed.is_none() || report.needs_login()),
        "unexpected local ACP registration result"
    );
    Ok(report)
}

/// The ACP registry as the CLI reads it: each agent and how Orochi would put it in.
pub fn agent_registry(binary: &Path, config: &Path, data: &Path) -> Result<serde_json::Value> {
    let printed = agents_command(binary, config, data, &["registry"])?;
    serde_json::from_slice(&printed).context("the registry could not be read")
}

/// A successful install may still require login. Keep the machine-readable
/// result separate from installation errors and human-readable CLI output.
pub fn change_agent(
    binary: &Path,
    config: &Path,
    data: &Path,
    id: &str,
    add: bool,
) -> Result<String> {
    ensure!(
        !id.is_empty()
            && !id.starts_with('-')
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)),
        "not an agent id"
    );
    if add {
        let printed = agents_command(binary, config, data, &["add", id])?;
        let result: serde_json::Value = serde_json::from_slice(&printed)
            .context("the installation result could not be read")?;
        let state = result["state"].as_str().unwrap_or_default();
        let local = orochi::harness::registry::bundled_id(id).unwrap_or(id);
        ensure!(
            result["id"] == local
                && matches!(state, "ready" | "needs_login" | "check_failed" | "manual"),
            "unexpected installation result for {id}"
        );
        return Ok(state.to_owned());
    }
    let output = std::process::Command::new(binary)
        .args(["--config"])
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("--cwd")
        .arg(data)
        .args(["agents", "remove", id])
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("starting {}", binary.display()))?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(said)
}

/// A harness Orochi knows on this machine and what it last answered when checked.
#[derive(Debug, Clone, Serialize)]
pub struct HarnessRow {
    pub id: String,
    pub name: String,
    pub provider: String,
    /// Written by `agents add` (or by hand) under the data directory, not bundled.
    pub added: bool,
    /// Found installed on this machine by its name, and off until turned on.
    pub detected: bool,
    pub registered: bool,
    pub acp_version: orochi::harness::AcpVersion,
    /// A documented local ACP command without a distribution in the registry.
    pub local_only: bool,
    /// The configured agents it describes.
    pub agents: Vec<String>,
    pub checked: Vec<orochi::harness::check::Report>,
}

pub fn sandbox_job(
    binary: &Path,
    config: &Path,
    data: &Path,
    request: orochi::sandbox::jobs::Request,
) -> Result<String> {
    orochi::sandbox::jobs::start(binary, config, data, request)
}

/// One line in the room: an agent's message, a person's note, or someone arriving or leaving.
#[derive(Debug, Clone, Serialize)]
pub struct Said {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_root: Option<String>,
    pub seq: i64,
    pub kind: String,
    pub who: String,
    pub whom: Option<String>,
    pub via: String,
    pub text: String,
    pub at: i64,
    pub role: Option<String>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub provider: Option<String>,
    /// The post this is a reply under, and the member whose thread it belongs to; neither for
    /// a post to the channel.
    pub parent: Option<i64>,
    pub member: Option<String>,
    /// Who the text mentions, `you` and `channel` included.
    pub mentions: Vec<String>,
    /// A reply that was also sent to the channel.
    pub broadcast: bool,
    /// What the team put on it: `{emoji, by, at}` each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<serde_json::Value>,
}

/// One message between agents, with where each end sits: the office draws it as a line from one
/// avatar to another, across rooms when the two work in different conversations of a project.
/// A message never crosses projects — the mailbox is scoped to one repository.
#[derive(Debug, Clone, Serialize)]
pub struct Talk {
    pub seq: i64,
    pub project_id: String,
    pub via: String,
    pub from: String,
    pub from_thread: Option<String>,
    pub from_role: Option<String>,
    pub to: String,
    pub to_thread: Option<String>,
    pub to_role: Option<String>,
    pub text: String,
    /// Milliseconds, as everything else the window reads.
    pub at: i64,
    pub mentions: Vec<String>,
    /// Whether the peer it was sent to has read it (its read position is past it, or it has
    /// left); none for a message addressed to no one in particular, which has no one to read it.
    pub read: Option<bool>,
}

/// What one look at a thread found: whether the agent running it has gone, and whether there
/// is work nobody has picked up.
#[derive(Debug, Clone, Serialize)]
pub struct Watch {
    /// A turn was left unfinished by a host that is no longer there. Said once: the turn is
    /// written down as interrupted, so the next look has nothing new to report.
    pub lost: bool,
    /// Work is queued and no host owns the thread, so one has to be started for it to run.
    pub queued: bool,
}

/// (bucket, remaining, reset, whether it is the account's allowance and so routes).
pub type QuotaWindow = (String, f64, Option<i64>, bool);

/// An agent's readiness, as `orochi status` reports it.
#[derive(Debug, Clone, Serialize)]
pub struct AgentRow {
    pub agent: String,
    pub model: String,
    pub status: String,
    pub cooling: i64,
    pub reset_at: Option<i64>,
    pub quota_estimate: Option<f64>,
    pub failures: i64,
    pub windows: Vec<QuotaWindow>,
    /// (Pool, provider-reported remaining credit balance).
    pub credits: Vec<(String, String)>,
}

/// What a route has actually done. Verified evidence and weak signals are separate columns
/// here for the same reason `calibrate` keeps them apart: one is measured, the other is a
/// guess about what the user meant by carrying on.
#[derive(Debug, Clone, Serialize)]
pub struct RouteStats {
    pub agent: String,
    pub model: String,
    pub task_type: String,
    pub reasoning: Option<String>,
    pub verified: i64,
    pub failures: i64,
    pub weak: i64,
    pub success_rate: f64,
    pub mean_tokens: f64,
    pub mean_duration_ms: f64,
    pub last_at: Option<i64>,
}

pub struct Client {
    activity: Activity,
    /// Telemetry, for the salt a project's identity is derived from — the same one the CLI
    /// uses, so a folder opened here and a run started in a terminal are one project.
    store: Store,
    /// Where this window has read the change feed up to.
    cursor: i64,
    /// The room's limits, as configured.
    mailbox: orochi::config::MailboxConfig,
    /// The configuration file this window reads and writes, and the data directory it was
    /// opened on (memory lives beside the databases, as plain Markdown).
    config: std::path::PathBuf,
    data: std::path::PathBuf,
    /// Each thread's tree state, as the Files pane last read it: one `git status` serves every
    /// directory the user opens until something says the tree may have moved.
    trees: std::collections::HashMap<String, crate::files::TreeState>,
}

/// What Orochi remembers, as the text it is. The window edits it as text because that is what
/// it is — the user's own words, which only Orochi writes and no agent ever does.
#[derive(Debug, Clone, Serialize)]
pub struct Remembered {
    pub user: String,
    pub path: String,
}

/// The same local scan as agents detect --offline. No model or adapter
/// needs to run to decide which installed programs to offer.
pub fn detect_installed(data: &Path) -> Result<orochi::harness::detect::Changes> {
    let changes = orochi::harness::detect::local(data)?;
    orochi::harness::load(data);
    Ok(changes)
}

/// A window can name a pending account and distinguish a later request
/// for the same account. Only the CLI needs the command and environment.
#[derive(Serialize)]
pub struct PendingLogin {
    pub agents: Vec<String>,
    pub observed_at: i64,
    /// Profiles sharing a login can be blocked in different conversations.
    pub observations: std::collections::BTreeMap<String, i64>,
}

impl Client {
    pub fn open(data: &Path) -> Result<Self> {
        orochi::setup::register_data(data);
        // The window is a front door as much as the CLI is: someone may install it before
        // ever running `orochi`, and an interrupted first run leaves a file that is not yet a
        // store. `open` sets either up. The version gate below is still the one a reader
        // makes — a store this build does not understand is refused, not half-rendered.
        let activity = Activity::open(data, 0)?;
        let api: i64 = activity
            .connection()
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            api == VIEW_API,
            "this window reads conversation store v{VIEW_API}, and found v{api}"
        );
        Ok(Self {
            activity,
            store: Store::open(data)?,
            cursor: 0,
            mailbox: orochi::config::MailboxConfig::default(),
            // `OROCHI_CONFIG`, as the CLI reads it, so a window started beside a terminal
            // (or by `scripts/dev-mobile.sh`) reads the same file.
            config: orochi::config::Paths::resolve(
                std::env::var_os("OROCHI_CONFIG").map(std::path::PathBuf::from),
                Some(data.to_path_buf()),
            )
            .map(|paths| paths.config)
            .unwrap_or_else(|_| data.join("config.toml")),
            data: data.to_path_buf(),
            trees: Default::default(),
        })
    }

    /// Points this window at a particular configuration file, as `--config` does.
    pub fn with_config(mut self, config: &Path) -> Self {
        self.config = config.to_path_buf();
        self
    }

    /// The settings, with `agent.env` values redacted: a window has no reason to read a
    /// secret, so it is never given one to display.
    pub fn settings(&self) -> Result<serde_json::Value> {
        let mut config = orochi::config::Config::load(&self.config)?;
        for agent in &mut config.agents {
            for value in agent.env.values_mut() {
                *value = "[redacted]".into();
            }
        }
        // The two dedicated editors own these sections. General settings do not
        // need the command arguments, credentials or prompt text.
        config.profiles.clear();
        config.mcp.servers.clear();
        Ok(serde_json::to_value(config)?)
    }

    /// Effective built-in and user-defined roles, after overrides.
    pub fn org_roles(&self) -> Result<serde_json::Value> {
        let config = orochi::config::Config::load(&self.config)?;
        Ok(serde_json::json!({
            "roles": orochi::org::roles(&config.org),
            "builtins": orochi::org::BUILTIN.iter().map(|role| role.name).collect::<Vec<_>>()
        }))
    }

    pub fn save_org_role(
        &self,
        operation: &str,
        role: &orochi::org::Role,
        expected: Option<&orochi::org::Role>,
    ) -> Result<()> {
        orochi::org::save_role(
            &self.config,
            operation,
            role,
            expected,
            &orochi::config::Config::default(),
        )
    }

    pub fn remove_org_role(&self, expected: &orochi::org::Role) -> Result<()> {
        orochi::org::remove_role(&self.config, expected)
    }

    pub fn save_org_team(
        &self,
        enabled: bool,
        max_depth: usize,
        max_members: Option<usize>,
        max_reports: Option<usize>,
    ) -> Result<()> {
        orochi::config::Config::edit(&self.config, &orochi::config::Config::default(), |config| {
            config.org.enabled = enabled;
            config.org.max_depth = max_depth;
            if let Some(n) = max_members {
                ensure!(
                    (1..=orochi::router::roles::MAX_TEAM).contains(&n),
                    "invalid live team limit"
                );
                config.org.max_members = n;
            }
            if let Some(n) = max_reports {
                ensure!(
                    (1..=orochi::router::roles::MAX_TEAM).contains(&n),
                    "invalid direct report limit"
                );
                config.org.max_reports = n;
            }
            Ok(())
        })
    }

    /// Writes settings back, through the same validation the CLI uses, so an invalid one is
    /// refused here rather than discovered at the next run. Redacted secrets are put back
    /// from the file, never written as the word `[redacted]`.
    pub fn save_settings(&self, settings: &serde_json::Value) -> Result<()> {
        let mut config: orochi::config::Config = serde_json::from_value(settings.clone())?;
        // Unreadable, the file is left as it is: its secrets could not be put back.
        orochi::config::Config::edit(
            &self.config,
            &orochi::config::Config::default(),
            |current| {
                for agent in &mut config.agents {
                    let Some(existing) = current.agents.iter().find(|a| a.id == agent.id) else {
                        continue;
                    };
                    for (key, value) in &mut agent.env {
                        if value == "[redacted]"
                            && let Some(kept) = existing.env.get(key)
                        {
                            *value = kept.clone();
                        }
                    }
                }
                config.profiles = std::mem::take(&mut current.profiles);
                config.mcp.servers = std::mem::take(&mut current.mcp.servers);
                *current = config;
                Ok(())
            },
        )
    }

    /// Every harness this machine knows, with the agents each describes and their last check.
    /// Reads files only: nothing is started.
    pub fn harnesses(&self) -> Result<Vec<HarnessRow>> {
        let set = orochi::harness::load(&self.data);
        let bundled = orochi::harness::Set::bundled();
        let config = orochi::config::Config::load(&self.config)?;
        Ok(set
            .all()
            .iter()
            .map(|harness| {
                let agents: Vec<String> = config
                    .agents
                    .iter()
                    .filter(|agent| !agent.routing_only)
                    .filter(|agent| set.of(agent).is_some_and(|of| of.id == harness.id))
                    .map(|agent| agent.id.clone())
                    .collect();
                HarnessRow {
                    id: harness.id.clone(),
                    name: harness.title().to_owned(),
                    provider: harness.provider.to_string(),
                    detected: harness.detected,
                    registered: harness.registered,
                    acp_version: harness.acp_version,
                    local_only: harness.detected
                        && harness.registry.is_none()
                        && bundled.get(&harness.id).is_none(),
                    added: orochi::harness::directory(&self.data)
                        .join(format!("{}.toml", harness.id))
                        .is_file(),
                    checked: agents
                        .iter()
                        .filter_map(|agent| orochi::harness::check::read(&self.data, agent))
                        .collect(),
                    agents,
                }
            })
            .collect())
    }

    /// The roster as the core sees it: every agent, what of it is on, and the models it last
    /// advertised here. The screen is this list as checkboxes.
    pub fn roster(&self) -> Result<orochi::roster::Listing> {
        // The background detector runs in another process after this
        // window opens. Include its new descriptors on the next visit.
        orochi::harness::load(&self.data);
        let config = orochi::config::Config::load(&self.config)?;
        let policies = orochi::policy::Registry::load(&self.data)?;
        Ok(orochi::roster::listing(&config, &policies, &self.data))
    }

    /// One agent's roster, set from the screen: the exact IDs that are checked, none for every
    /// model, `off` for an agent taken out of the field. Written through the same validation
    /// and the same whole-file save as the settings.
    pub fn set_roster(&self, agent: &str, models: &[String], off: bool) -> Result<()> {
        orochi::config::Config::edit(&self.config, &orochi::config::Config::default(), |config| {
            orochi::roster::set(config, agent, models, off)
        })
    }

    /// One place, from the Storage page; `None` puts it back to the default.
    pub fn set_place(&self, which: &str, path: Option<&str>, force: bool) -> Result<()> {
        let mut config = orochi::config::Config::load(&self.config)?;
        orochi::places::set(
            &mut config,
            &self.config,
            &self.data,
            orochi::places::Which::parse(which)?,
            path.map(str::to_owned),
            force,
        )
    }

    /// What the user wants one model for, from the screen; empty text removes it.
    pub fn set_roster_note(&self, agent: &str, model: &str, text: &str) -> Result<()> {
        orochi::config::Config::edit(&self.config, &orochi::config::Config::default(), |config| {
            orochi::roster::set_note(config, agent, model, text)
        })
    }

    pub fn memory(&self) -> Result<Remembered> {
        let path = self.data.join("memory/USER.md");
        Ok(Remembered {
            user: std::fs::read_to_string(&path).unwrap_or_default(),
            path: path.display().to_string(),
        })
    }

    pub fn save_memory(&self, text: &str) -> Result<()> {
        let path = self.data.join("memory/USER.md");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, text)?;
        Ok(())
    }

    /// Deletes every conversation. R4: delete means gone, and `secure_delete` means the text
    /// is overwritten rather than left in free pages.
    pub fn forget_all(&self) -> Result<usize> {
        let places = self.places("SELECT cwd FROM threads", None)?;
        let mut removed = 0;
        for thread in self.activity.all_threads()? {
            if self.activity.delete_thread(&thread)? {
                removed += 1;
            }
        }
        self.reclaim_after(places);
        Ok(removed)
    }

    /// The folders some conversations work in, read before their rows go.
    fn places(&self, query: &str, id: Option<&str>) -> Result<Vec<String>> {
        let mut statement = self.activity.connection().prepare(query)?;
        let rows: rusqlite::Result<Vec<String>> = match id {
            Some(id) => statement
                .query_map([id], |r| r.get::<_, String>(0))?
                .collect(),
            None => statement
                .query_map([], |r| r.get::<_, String>(0))?
                .collect(),
        };
        Ok(rows?)
    }

    /// Takes back what deleted conversations left on disk: their sandboxes, session
    /// directories and worktrees no other thread uses, looking also in `places`, which the
    /// store may no longer name. Deleting a sandbox can take a while, and the window is not
    /// held for it.
    pub(crate) fn reclaim_after(&self, places: Vec<String>) {
        self.reclaim_with(places, true);
    }

    /// The same when the window opens, for what conversations past their retention left: they
    /// are deleted wherever the store is opened, by nobody who then looks at the disk. It
    /// never starts the sandbox VM, since nobody asked for anything yet.
    pub fn reclaim_at_start(&self) {
        self.reclaim_with(vec![], false);
    }

    /// A deleted resident's folder and what was kept for it, off the window's thread.
    pub(crate) fn clear_resident(&self, home: String) {
        let (config, data) = self.paths();
        std::thread::spawn(move || {
            let config = orochi::config::Config::load(&config).unwrap_or_default();
            if let Ok(activity) =
                orochi::activity::Activity::open(&data, config.activity.retention_days)
            {
                let _ = orochi::resident::clear(&config, &data, &activity, &home, true);
            }
        });
    }

    fn reclaim_with(&self, places: Vec<String>, start_vm: bool) {
        let (config, data) = self.paths();
        std::thread::spawn(move || {
            let config = orochi::config::Config::load(&config).unwrap_or_default();
            if let Ok(activity) =
                orochi::activity::Activity::open(&data, config.activity.retention_days)
            {
                let _ = orochi::reclaim::reclaim_in(&config, &data, &activity, start_vm, &places);
            }
        });
    }

    // The sidebar's context menus. Each is one row changed, and the list redraws from the
    // view like any other change; nothing here is a state the window keeps for itself.

    /// The user's own name for a conversation, which an agent's title never replaces.
    pub fn rename_thread(&self, thread: &str, title: &str) -> Result<()> {
        ensure!(!title.trim().is_empty(), "a conversation needs a name");
        ensure!(self.known_thread(thread)?, "no thread {thread}");
        self.activity.title(thread, title, true)
    }

    pub fn pin_thread(&self, thread: &str, pinned: bool) -> Result<()> {
        ensure!(
            self.activity.pin_thread(thread, pinned)?,
            "no thread {thread}"
        );
        Ok(())
    }

    pub fn archive_thread(&self, thread: &str, archived: bool) -> Result<()> {
        ensure!(
            self.activity.archive_thread(thread, archived)?,
            "no thread {thread}"
        );
        Ok(())
    }

    /// One conversation, for good. A turn still running is refused rather than pulled out
    /// from under the agent running it: the window says to stop it first.
    pub fn delete_thread(&self, thread: &str) -> Result<()> {
        self.activity.reap_hosts()?;
        let running: bool = self.activity.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='running')",
            [thread],
            |r| r.get(0),
        )?;
        ensure!(!running, "stop the agent before deleting this conversation");
        let places = self.places("SELECT cwd FROM threads WHERE id=?1", Some(thread))?;
        ensure!(self.activity.delete_thread(thread)?, "no thread {thread}");
        self.reclaim_after(places);
        Ok(())
    }

    /// A thread worktree of Orochi's own, with every conversation working in it: the archived
    /// ones too, since one left behind would keep the worktree. Says which went.
    pub fn delete_worktree(&self, cwd: &str) -> Result<Vec<String>> {
        let folder = Path::new(cwd);
        let own = orochi::worktrees::main_checkout(folder)
            .is_ok_and(|main| folder.starts_with(orochi::worktrees::base(&main)));
        ensure!(own, "{cwd} is not a worktree Orochi made");
        self.activity.reap_hosts()?;
        let inside: Vec<String> = self
            .activity
            .places()?
            .threads
            .into_iter()
            .filter(|(_, at)| Path::new(at).starts_with(folder))
            .map(|(id, _)| id)
            .collect();
        for thread in &inside {
            let running: bool = self.activity.connection().query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='running')",
                [thread],
                |r| r.get(0),
            )?;
            ensure!(!running, "stop the agent before deleting this worktree");
        }
        for thread in &inside {
            self.activity.delete_thread(thread)?;
        }
        self.reclaim_after(vec![cwd.to_owned()]);
        Ok(inside)
    }

    pub fn rename_project(&self, project: &str, name: &str) -> Result<()> {
        ensure!(
            self.activity.rename_project(project, name)?,
            "no project {project}"
        );
        Ok(())
    }

    pub fn pin_project(&self, project: &str, pinned: bool) -> Result<()> {
        ensure!(
            self.activity.pin_project(project, pinned)?,
            "no project {project}"
        );
        Ok(())
    }

    pub fn hide_project(&self, project: &str, hidden: bool) -> Result<()> {
        ensure!(
            self.activity.hide_project(project, hidden)?,
            "no project {project}"
        );
        Ok(())
    }

    /// A project, for good, with everything Orochi made or kept for it: its conversations,
    /// their sandboxes, session directories and worktrees, its own sandbox, and what Orochi
    /// left in the repository or remembered of it (`reclaim::forget_project`). The folder is
    /// the person's and stays. A conversation still running is refused, as `delete_thread`
    /// refuses it.
    pub fn delete_project(&self, project: &str) -> Result<usize> {
        self.activity.reap_hosts()?;
        let (threads, running): (usize, bool) = self.activity.connection().query_row(
            "SELECT (SELECT count(*) FROM threads WHERE project_id=?1),
                    EXISTS(SELECT 1 FROM turns tn JOIN threads t ON t.id=tn.thread_id
                           WHERE t.project_id=?1 AND tn.state='running')",
            [project],
            |r| Ok((r.get::<_, i64>(0)? as usize, r.get(1)?)),
        )?;
        ensure!(!running, "stop the agents before deleting this project");
        // Read before the rows go: afterwards the store names none of these folders.
        let places = self.places(
            "SELECT root FROM projects WHERE id=?1
             UNION SELECT cwd FROM threads WHERE project_id=?1",
            Some(project),
        )?;
        let root: rusqlite::Result<String> = self.activity.connection().query_row(
            "SELECT root FROM projects WHERE id=?1",
            [project],
            |r| r.get(0),
        );
        let root = root.map_err(|_| anyhow::anyhow!("no project {project}"))?;
        ensure!(
            self.activity.delete_project(project)?,
            "no project {project}"
        );
        let (config, data) = self.paths();
        std::thread::spawn(move || {
            let config = orochi::config::Config::load(&config).unwrap_or_default();
            if let Ok(activity) =
                orochi::activity::Activity::open(&data, config.activity.retention_days)
            {
                let _ = orochi::reclaim::forget_project(
                    &config, &data, &activity, &root, &places, true,
                );
            }
        });
        Ok(threads)
    }

    /// Shows a project's or a thread's folder in the Finder.
    pub fn open_folder(&self, root: &str) -> Result<()> {
        crate::files::open(Path::new(root), "", false)
    }

    /// The command a terminal runs to carry a conversation on where this window left it.
    pub fn terminal_command(&self, binary: &Path, thread: &str) -> Result<String> {
        let cwd = self.cwd(thread)?;
        terminal_command(binary, &self.config, &self.data, &cwd, thread)
    }

    fn known_thread(&self, thread: &str) -> Result<bool> {
        Ok(self.activity.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
            [thread],
            |r| r.get(0),
        )?)
    }

    /// The folders this window offers: the projects already worked in, most recent first, so
    /// a repository used from a terminal is one click away.
    pub fn folders(&self) -> Result<Vec<Folder>> {
        let connection = self.activity.connection();
        let mut statement = connection.prepare(
            "SELECT name, root, threads, updated_at FROM v_projects
             WHERE hidden_at IS NULL ORDER BY pinned DESC, COALESCE(updated_at, 0) DESC, sort_key",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Folder {
                name: r.get(0)?,
                root: r.get(1)?,
                threads: r.get(2)?,
                updated_at: r.get(3)?,
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// Where a folder's agents run, and whether to ask: a folder nobody has worked in and no
    /// sandbox was made for is a new project, and where it runs is decided before its first
    /// thread (as Orca asks where a new worktree runs).
    /// The configuration file and data directory, for work done off this connection.
    pub fn paths(&self) -> (std::path::PathBuf, std::path::PathBuf) {
        (self.config.clone(), self.data.clone())
    }

    pub fn pending_logins(&self) -> Result<Vec<PendingLogin>> {
        let pending = self.store.login_requests()?;
        if pending.is_empty() {
            return Ok(vec![]);
        }
        orochi::harness::load(&self.data);
        let config = orochi::config::Config::load(&self.config)?;
        Ok(orochi::login::plan_from(
            &config,
            &self.data,
            &orochi::login::Selection::Pending,
            &pending,
        )?
        .into_iter()
        .map(|request| {
            let observations: std::collections::BTreeMap<_, _> = request
                .agents
                .iter()
                .filter_map(|id| pending.get(id).map(|at| (id.clone(), *at)))
                .collect();
            PendingLogin {
                observed_at: observations.values().copied().max().unwrap_or_default(),
                agents: request.agents,
                observations,
            }
        })
        .collect())
    }

    /// A chat button identifies a local activity row, never a command or agent
    /// supplied by a surface. Only a still-pending, enabled profile can launch.
    pub fn login_from_message(
        &self,
        binary: &Path,
        thread: &str,
        seq: i64,
    ) -> Result<Option<std::process::Command>> {
        use orochi::login::Notice;
        use rusqlite::OptionalExtension;
        let data: Option<String> = self
            .activity
            .connection()
            .query_row(
                "SELECT data FROM v_timeline WHERE thread_id=?1 AND seq=?2
                   AND kind='note' AND key=?3 AND status IS NULL AND attempt_id IS NULL
                   AND seat_id IS NOT NULL AND data IS NOT NULL",
                rusqlite::params![thread, seq, Notice::KEY],
                |row| row.get(0),
            )
            .optional()?;
        let Some(data) = data else { return Ok(None) };
        let notice: Notice = serde_json::from_str(&data)?;
        orochi::harness::load(&self.data);
        let config = orochi::config::Config::load(&self.config)?;
        if notice
            .pending_agent(&config, &self.store.login_requests()?)
            .is_none()
        {
            return Ok(None);
        }
        // A terminal can take time to open. The CLI repeats this check with
        // the login lock held, before starting any interactive command.
        let mut command = login_invocation(binary, &self.config, &self.data, None)?;
        command
            .arg("--pending-at")
            .arg(notice.observed_at.to_string())
            .arg("--")
            .arg(notice.agent);
        Ok(Some(command))
    }

    pub fn placement(&self, root: &Path) -> Result<Placement> {
        let root = root.canonicalize()?;
        let state = orochi::sandbox::State::load(&self.data)?;
        let config = orochi::config::Config::load(&self.config).unwrap_or_default();
        let known = self
            .folders()?
            .iter()
            .any(|f| Path::new(&f.root) == root.as_path());
        Ok(match state.project_for(&root) {
            Some(project) => Placement {
                ask: false,
                mode: project.mode.key().into(),
                tier: Some(project.tier.key().into()),
                docker: project.docker,
                name: Some(project.name.clone()),
                options: vec!["host".into(), "runner".into(), project.tier.key().into()],
                ready: vec!["host".into(), "runner".into(), project.tier.key().into()],
            },
            None => Placement {
                ask: !known,
                mode: config.sandbox.default_mode.key().into(),
                tier: None,
                docker: config.sandbox.default_docker,
                name: None,
                options: ["host", "runner", "container", "vm"]
                    .map(String::from)
                    .to_vec(),
                ready: vec!["host".into()],
            },
        })
    }

    /// Adds a folder as a project without starting anything in it: where conversations run is
    /// chosen when one is made, not when the project is opened. Returns the project's id.
    pub fn add_project(&self, root: &Path) -> Result<String> {
        ensure!(
            root.is_dir(),
            "{} is not a directory this window can work in",
            root.display()
        );
        let root = root.canonicalize()?;
        self.activity
            .project_for(&root, &self.store.salt()?)
            .context("could not identify the folder's project")
    }

    /// Starts a thread in a folder the user chose. The project is identified the way the
    /// mailbox identifies a room, so this thread and a terminal run in the same repository
    /// land in one section of the sidebar.
    pub fn new_thread(&self, root: &Path, worktree: bool, sandbox: Option<&str>) -> Result<String> {
        ensure!(
            root.is_dir(),
            "{} is not a directory this window can work in",
            root.display()
        );
        let mut root = root.canonicalize()?;
        if worktree {
            root = make_worktree(&self.config, &root)?;
        }
        let project = self
            .activity
            .project_for(&root, &self.store.salt()?)
            .context("could not identify the folder's project")?;
        let branch = orochi::context::git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .map(|b| b.trim().to_owned())
            .filter(|b| !b.is_empty() && b != "HEAD");
        // Where it runs was chosen when it was made, among what the folder's sandbox allows;
        // none chosen takes the project's own setting.
        let sandbox = match sandbox {
            Some(key) => {
                let placement = self.placement(&root)?;
                ensure!(
                    placement.options.iter().any(|o| o == key),
                    "this folder cannot run a conversation as `{key}` (it can: {})",
                    placement.options.join(", ")
                );
                // A sandbox the folder does not have yet is made first (`place`), not
                // assumed: a conversation recorded as running in one that is not there fails
                // later, where nobody is looking.
                ensure!(
                    placement.ready.iter().any(|o| o == key),
                    "this folder has no `{key}` sandbox yet; make it first"
                );
                Some(key)
            }
            None => None,
        };
        let id = self.activity.create_thread(
            &project,
            &root,
            branch.as_deref(),
            &self.store.repository_id(&root)?,
            Origin::Desktop,
            &orochi::types::Overrides::default(),
            // Auto, as a terminal console starts; the thread's approval control changes it.
            "allow",
        )?;
        if sandbox.is_some() {
            self.activity.set_thread_sandbox(&id, sandbox)?;
        }
        Ok(id)
    }

    /// What has been said in this thread's room, oldest first.
    pub fn room(&self, thread: &str) -> Result<Vec<Said>> {
        let connection = self.activity.connection();
        let mut statement = connection.prepare(
            "SELECT seq, kind, who, whom, via, text, at, role, model, agent, provider,
                    parent, member, mentions, broadcast, reactions,
                    CASE WHEN kind='message' THEN (SELECT reply_root FROM messages WHERE id=v_room.seq) END FROM v_room
             WHERE project_id = (SELECT project_id FROM threads WHERE id=?1)
               AND (thread_id IS NULL OR thread_id=?1)
             ORDER BY at, seq",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok(Said {
                reply_root: r.get(16)?,
                seq: r.get(0)?,
                kind: r.get(1)?,
                who: r.get(2)?,
                whom: r.get(3)?,
                via: r.get(4)?,
                text: r.get(5)?,
                // The mailbox keeps seconds and the store keeps milliseconds. A client reads
                // them as one conversation, so they leave here on one clock — taken as-is, a
                // message sorted before every item ever written.
                at: r.get::<_, i64>(6)? * 1000,
                role: r.get(7)?,
                model: r.get(8)?,
                agent: r.get(9)?,
                provider: r.get(10)?,
                parent: r.get(11)?,
                member: r.get(12)?,
                mentions: r
                    .get::<_, Option<String>>(13)?
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
                broadcast: r.get::<_, i64>(14)? != 0,
                reactions: r
                    .get::<_, Option<String>>(15)?
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// What agents said to each other since `since` (milliseconds), newest first, across every
    /// conversation: the person's own notes are the conversation's and are left out. Each end is
    /// placed by the seat its peer is running, so a message between two conversations of one
    /// project says which two.
    pub fn chatter(&self, since: i64, limit: usize) -> Result<Vec<Talk>> {
        let connection = self.activity.connection();
        let end = |peer: &str, what: &str| {
            format!(
                "(SELECT {what} FROM attempts a JOIN seats s ON s.id=a.seat_id
                  JOIN turns tn ON tn.id=s.turn_id WHERE a.peer_id={peer}
                  ORDER BY a.rowid DESC LIMIT 1)"
            )
        };
        let sql = format!(
            "SELECT m.id, m.project_id, m.via, m.sender_name, {ft}, {fr},
                    m.recipient_name, {tt}, {tr}, m.body, m.sent_at, m.mentions,
                    CASE WHEN m.recipient IN ('*', '') THEN NULL
                         ELSE COALESCE((SELECT p.last_read >= m.id OR p.left_at IS NOT NULL
                                          FROM peers p WHERE p.id = m.recipient), 1) END
             FROM messages m
             WHERE m.via <> 'user' AND m.sent_at >= ?1
             ORDER BY m.id DESC LIMIT ?2",
            ft = end("m.sender", "tn.thread_id"),
            fr = end("m.sender", "s.role"),
            tt = end("m.recipient", "tn.thread_id"),
            tr = end("m.recipient", "s.role"),
        );
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(rusqlite::params![since / 1000, limit as i64], |r| {
            Ok(Talk {
                seq: r.get(0)?,
                project_id: r.get(1)?,
                via: r.get(2)?,
                from: r.get(3)?,
                from_thread: r.get(4)?,
                from_role: r.get(5)?,
                to: r.get(6)?,
                to_thread: r.get(7)?,
                to_role: r.get(8)?,
                text: r.get(9)?,
                at: r.get::<_, i64>(10)? * 1000,
                mentions: r
                    .get::<_, Option<String>>(11)?
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
                read: r.get::<_, Option<i64>>(12)?.map(|v| v != 0),
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// The agents the lead works with in a conversation: one thread each in the channel.
    pub fn members(&self, thread: &str) -> Result<Vec<orochi::activity::Member>> {
        self.activity.members(thread)
    }

    pub fn rename_member(&self, thread: &str, member: &str, name: &str) -> Result<()> {
        self.activity.rename_member(thread, member, name)
    }

    /// What the agents have said to the user that they have not seen, across conversations.
    pub fn mentions(&self) -> Result<Vec<orochi::activity::Mention>> {
        self.activity.mentions(None)
    }

    /// The user has read this conversation's mentions.
    pub fn see_mentions(&self, thread: &str) -> Result<()> {
        self.activity.see_mentions(thread)
    }

    /// Leaves a note in the room, for one seat or for everyone. It reaches them when they next
    /// read their messages — a note on the table, not an interruption. `member` makes it a
    /// reply in that member's thread; `@name` in the text reaches whoever it names.
    pub fn say_in(
        &self,
        thread: &str,
        to: Option<&str>,
        text: &str,
        member: Option<&str>,
    ) -> Result<()> {
        self.say_with(thread, to, text, member, &[], false)
    }

    /// A post with files. A post is text an agent reads, so the files go in it as the paths
    /// they are, one a line, which every agent can open with its own tools.
    pub fn say_with(
        &self,
        thread: &str,
        to: Option<&str>,
        text: &str,
        member: Option<&str>,
        files: &[std::path::PathBuf],
        also_channel: bool,
    ) -> Result<()> {
        let project: String = self.activity.connection().query_row(
            "SELECT project_id FROM threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )?;
        let mut text = text.to_owned();
        for file in files {
            let attachment = orochi::chat::file_attachment(file)?;
            text.push_str(&format!(
                "\n[{}: {}]",
                if attachment.image { "image" } else { "file" },
                attachment.path.display()
            ));
        }
        let mailbox = orochi::mailbox::Mailbox::open(self.store.data_dir(), &self.mailbox)?;
        mailbox.speak_with_visibility(&project, to, &text, Some(thread), member, also_channel)?;
        Ok(())
    }

    /// Marks which of the broker's agents (`view_agents`, every conversation's on this machine)
    /// work in `thread`: `mine`, and the `thread` each belongs to where that is known. A session
    /// an older Orochi started does not say, so its folder decides.
    #[cfg(unix)]
    pub fn own_agents(&self, thread: &str, agents: &mut [serde_json::Value]) -> Result<()> {
        let cwd = self.cwd(thread)?;
        let root = cwd.canonicalize().unwrap_or(cwd);
        for agent in agents {
            let scope = agent["scope"].as_str().unwrap_or_default();
            let mine = match orochi::browser::scope_peer(scope) {
                Some(peer) => {
                    let of = self.activity.peer_thread(peer)?;
                    let mine = of.as_deref() == Some(thread);
                    agent["thread"] = serde_json::json!(of);
                    mine
                }
                None => belongs(agent["cwd"].as_str().map(Path::new), &root),
            };
            agent["mine"] = mine.into();
        }
        Ok(())
    }

    /// Leaves a note in the room, for one seat or for everyone.
    pub fn reply(&self, thread: &str, root: &str, text: &str) -> Result<()> {
        self.reply_with(thread, root, text, &[])
    }

    pub fn reply_with(
        &self,
        thread: &str,
        root: &str,
        text: &str,
        files: &[std::path::PathBuf],
    ) -> Result<()> {
        let attachments = self.attachments(thread, files)?;
        self.activity.reply_with(thread, root, text, &attachments)
    }

    pub fn say(&self, thread: &str, to: Option<&str>, text: &str) -> Result<()> {
        let project: String = self.activity.connection().query_row(
            "SELECT project_id FROM threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )?;
        let mailbox = orochi::mailbox::Mailbox::open(self.store.data_dir(), &self.mailbox)?;
        mailbox.speak(&project, to, text, Some(thread))?;
        Ok(())
    }

    /// Each agent's readiness and what is left of its quota.
    pub fn agents(&self) -> Result<Vec<AgentRow>> {
        let connection = self.store.connection();
        let mut windows: std::collections::BTreeMap<String, Vec<QuotaWindow>> = Default::default();
        let mut credits: std::collections::BTreeMap<String, Vec<(String, String)>> =
            Default::default();
        // A snapshot past its validity says what an account had, not what it has: the core
        // stops routing by it, and the window stops showing it. The last column says whether
        // the bucket is the account's (routing) or one model's allowance (Claude's Fable week).
        let mut statement = connection.prepare(
            "SELECT agent, bucket, remaining, reset_at, COALESCE(affects_routing, 0), balance
             FROM v_quota WHERE valid_until > unixepoch()",
        )?;
        for row in statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })? {
            let (agent, bucket, remaining, reset, routes, balance) = row?;
            if let Some(balance) = balance {
                credits.entry(agent).or_default().push((bucket, balance));
            } else {
                windows
                    .entry(agent)
                    .or_default()
                    .push((bucket, remaining, reset, routes));
            }
        }
        let mut statement = connection.prepare(
            "SELECT agent, model, status, cooling, reset_at, quota_estimate,
                    consecutive_failures
             FROM v_runtime
             UNION ALL
             SELECT DISTINCT quota.agent, '*', 'unknown', 0, NULL, NULL, 0
             FROM v_quota quota
             WHERE quota.valid_until > unixepoch()
               AND NOT EXISTS (SELECT 1 FROM v_runtime runtime WHERE runtime.agent = quota.agent)
             ORDER BY agent, model",
        )?;
        let rows = statement.query_map([], |r| {
            let agent: String = r.get(0)?;
            Ok(AgentRow {
                windows: windows.get(&agent).cloned().unwrap_or_default(),
                credits: credits.get(&agent).cloned().unwrap_or_default(),
                agent,
                model: r.get(1)?,
                status: r.get(2)?,
                cooling: r.get(3)?,
                reset_at: r.get(4)?,
                quota_estimate: r.get(5)?,
                failures: r.get(6)?,
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// What each route has actually done, best evidence first.
    pub fn insights(&self) -> Result<Vec<RouteStats>> {
        let connection = self.store.connection();
        let mut statement = connection.prepare(
            "SELECT agent, model, task_type, reasoning_level, verified, failures, weak,
                    success_rate, mean_tokens, mean_duration_ms, last_at
             FROM v_route_stats ORDER BY verified DESC, agent, model",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(RouteStats {
                agent: r.get(0)?,
                model: r.get(1)?,
                task_type: r.get(2)?,
                reasoning: r.get(3)?,
                verified: r.get(4)?,
                failures: r.get(5)?,
                weak: r.get(6)?,
                success_rate: r.get(7)?,
                mean_tokens: r.get(8)?,
                mean_duration_ms: r.get(9)?,
                last_at: r.get(10)?,
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// The scopes §6.5 offers over the working tree. `last turn` is the stored patches; these
    /// three are `git diff`, which is the authority for review — what a turn recorded is what
    /// the agent *said* it changed, and the tree may have moved on since.
    fn scope_args(scope: &str) -> Result<Vec<&'static str>> {
        Ok(match scope {
            "unstaged" => vec!["diff"],
            "staged" => vec!["diff", "--cached"],
            // Everything since this branch left the one it came from.
            "branch" => vec!["diff", "--merge-base", "HEAD@{upstream}"],
            other => anyhow::bail!("no diff scope called {other}"),
        })
    }

    /// The checkout's git, read from the disk: nothing here is kept. `thread` is a conversation or
    /// a project's own checkout (`ws:<project>`); either gives the folder.
    pub fn git_overview(&self, thread: &str) -> Result<GitOverview> {
        let cwd = self.cwd(thread)?;
        let git = |args: &[&str]| orochi::context::git(&cwd, args).unwrap_or_default();
        let lines = |text: &str| text.lines().filter(|l| !l.is_empty()).count();
        let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])
            .trim()
            .to_owned();
        let here = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
        let mut worktrees: Vec<GitWorktree> = vec![];
        for block in git(&["worktree", "list", "--porcelain"]).split("\n\n") {
            let mut entry = GitWorktree {
                path: String::new(),
                head: String::new(),
                branch: None,
                current: false,
                primary: worktrees.is_empty(),
            };
            for line in block.lines() {
                if let Some(path) = line.strip_prefix("worktree ") {
                    entry.path = path.to_owned();
                } else if let Some(head) = line.strip_prefix("HEAD ") {
                    entry.head = head.chars().take(7).collect();
                } else if let Some(name) = line.strip_prefix("branch ") {
                    entry.branch = Some(name.trim_start_matches("refs/heads/").to_owned());
                }
            }
            if entry.path.is_empty() {
                continue;
            }
            entry.current = std::path::Path::new(&entry.path)
                .canonicalize()
                .is_ok_and(|p| p == here);
            worktrees.push(entry);
        }
        let branches = git(&[
            "for-each-ref",
            "--format=%(refname:short)%09%(objectname:short)%09%(HEAD)%09%(contents:subject)",
            "refs/heads",
        ])
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            Some(GitBranch {
                name: fields.next()?.to_owned(),
                head: fields.next()?.to_owned(),
                current: fields.next()? == "*",
                subject: fields.next().unwrap_or("").to_owned(),
            })
        })
        .collect();
        // Orochi's own refs (`refs/orochi/kept/…`) are left out: they are what it keeps of a
        // deleted worktree, not part of the project's history.
        let commits = git(&[
            "log",
            "HEAD",
            "--branches",
            "--tags",
            "--remotes",
            "--topo-order",
            "-n",
            "60",
            "--format=%H%x09%P%x09%D%x09%ct%x09%s",
        ])
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\t');
            Some(GitCommit {
                hash: fields.next()?.to_owned(),
                parents: fields
                    .next()?
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
                refs: fields
                    .next()?
                    .split(", ")
                    .filter(|r| !r.is_empty())
                    .map(str::to_owned)
                    .collect(),
                at: fields.next()?.parse().unwrap_or(0),
                subject: fields.next().unwrap_or("").to_owned(),
            })
        })
        .collect();
        Ok(GitOverview {
            branch: (branch != "HEAD" && !branch.is_empty()).then_some(branch),
            staged: lines(&git(&["diff", "--cached", "--name-only"])),
            unstaged: lines(&git(&["diff", "--name-only"])),
            untracked: lines(&git(&["ls-files", "--others", "--exclude-standard"])),
            worktrees,
            branches,
            commits,
        })
    }

    /// One commit, as `git show` says it: who, when, the message, what changed and how. Cut at
    /// 200 KB, which is longer than anyone reads.
    pub fn git_show(&self, thread: &str, hash: &str) -> Result<String> {
        ensure!(
            (7..=40).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "not a commit"
        );
        let cwd = self.cwd(thread)?;
        let text = orochi::context::git(
            &cwd,
            &[
                "show",
                "--stat",
                "--patch",
                "-M",
                "--format=%H%n%an <%ae>%n%ad%n%n%B",
                hash,
            ],
        )
        .unwrap_or_default();
        Ok(orochi::context::bounded(&text, 200_000))
    }

    pub fn cwd(&self, thread: &str) -> Result<std::path::PathBuf> {
        // A project's own checkout is looked at without a conversation in it: the window names it
        // `ws:<project>`, and whatever needs a folder (a shell, the file tree, the changes) is
        // given the project's root as it would be given a thread's.
        if let Some(project) = thread.strip_prefix(WORKSPACE) {
            let root: String = self.activity.connection().query_row(
                "SELECT root FROM projects WHERE id=?1",
                [project],
                |r| r.get(0),
            )?;
            return Ok(std::path::PathBuf::from(root));
        }
        let cwd: String = self.activity.connection().query_row(
            "SELECT cwd FROM threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )?;
        Ok(std::path::PathBuf::from(cwd))
    }

    /// Reads the thread's tree state again: the pane was opened, the user asked, or a turn ended.
    pub fn tree_refresh(&mut self, thread: &str) -> Result<crate::files::TreeState> {
        let state = crate::files::read_state(&self.cwd(thread)?);
        self.trees.insert(thread.to_owned(), state.clone());
        Ok(state)
    }

    fn tree_state(&mut self, thread: &str) -> Result<&crate::files::TreeState> {
        if !self.trees.contains_key(thread) {
            self.tree_refresh(thread)?;
        }
        Ok(&self.trees[thread])
    }

    /// One directory of the thread's tree.
    pub fn tree_list(&mut self, thread: &str, dir: &str) -> Result<Vec<crate::files::Entry>> {
        let cwd = self.cwd(thread)?;
        let state = self.tree_state(thread)?;
        crate::files::list(&cwd, dir, state)
    }

    /// One file of it, bounded.
    pub fn tree_read(&mut self, thread: &str, path: &str) -> Result<crate::files::FileText> {
        let cwd = self.cwd(thread)?;
        let state = self.tree_state(thread)?;
        crate::files::read(&cwd, path, state)
    }

    /// Saves what the person typed over a file of the tree; the tree's state is read again.
    pub fn tree_write(
        &mut self,
        thread: &str,
        path: &str,
        text: &str,
        expect: Option<i64>,
    ) -> Result<crate::files::Saved> {
        let saved = crate::files::write(&self.cwd(thread)?, path, text, expect)?;
        self.trees.remove(thread);
        Ok(saved)
    }

    pub fn tree_create(&mut self, thread: &str, path: &str, folder: bool) -> Result<()> {
        crate::files::create(&self.cwd(thread)?, path, folder)?;
        self.trees.remove(thread);
        Ok(())
    }

    pub fn tree_rename(&mut self, thread: &str, from: &str, to: &str) -> Result<()> {
        crate::files::rename(&self.cwd(thread)?, from, to)?;
        self.trees.remove(thread);
        Ok(())
    }

    /// The committed (or staged) version of a file, for a side-by-side diff.
    pub fn tree_original(&self, thread: &str, path: &str, staged: bool) -> Result<Option<String>> {
        crate::files::original(&self.cwd(thread)?, path, staged)
    }

    /// The tree's state is stale after anything that changed what git says of it.
    pub fn tree_forget(&mut self, thread: &str) {
        self.trees.remove(thread);
    }

    /// A bounded timeline preview of a file in this thread.
    pub fn tree_media(&self, thread: &str, path: &str) -> Result<crate::files::Media> {
        crate::files::media(&self.cwd(thread)?, path)
    }

    /// Files by name or lines by content; `None` when content search has no repository.
    pub fn tree_find(
        &self,
        thread: &str,
        query: &str,
        by: &str,
        limit: usize,
    ) -> Result<Option<Vec<crate::files::Hit>>> {
        crate::files::find(
            &self.cwd(thread)?,
            query,
            crate::files::By::parse(by)?,
            limit,
        )
    }

    /// Opens a file of the thread's tree in the user's own program, or shows it in its folder.
    pub fn open_path(&self, thread: &str, path: &str, reveal: bool) -> Result<()> {
        crate::files::open(&self.cwd(thread)?, path, reveal)
    }

    /// What the working tree has in this scope, with its stats.
    pub fn tree_files(&self, thread: &str, scope: &str) -> Result<Vec<FileRow>> {
        let cwd = self.cwd(thread)?;
        let mut args = Self::scope_args(scope)?;
        args.push("--numstat");
        let out = orochi::context::git(&cwd, &args)
            // A branch with no upstream has nothing to compare against; that is not an error
            // worth a dialog, it is an empty list.
            .or_else(|| {
                (scope == "branch").then(|| {
                    orochi::context::git(&cwd, &["diff", "--numstat", "HEAD"]).unwrap_or_default()
                })
            })
            .unwrap_or_default();
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let added = fields.next()?;
                let removed = fields.next()?;
                let path = fields.next()?;
                Some(FileRow {
                    turn: String::new(),
                    path: path.to_owned(),
                    // `-` is git's way of saying binary.
                    change: "modify".into(),
                    added: added.parse().unwrap_or(0),
                    removed: removed.parse().unwrap_or(0),
                    latest_patch: 0,
                })
            })
            .collect())
    }

    /// One file's diff in that scope.
    pub fn tree_patch(&self, thread: &str, scope: &str, path: &str) -> Result<String> {
        let cwd = self.cwd(thread)?;
        let mut args = Self::scope_args(scope)?;
        args.push("--");
        args.push(path);
        Ok(orochi::context::git(&cwd, &args).unwrap_or_default())
    }

    /// Turns comments left on a diff into the next message. There is no review mechanism of
    /// its own here: it is a message, routed like any other, continuing the same thread.
    pub fn comment(&self, thread: &str, comments: &[(String, u64, String)]) -> Result<String> {
        ensure!(!comments.is_empty(), "there is nothing to say");
        let text = comments
            .iter()
            .map(|(path, line, note)| format!("{path}:{line} — {note}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.send(thread, &text)
    }

    /// What is open in every conversation of this computer (`Activity::boards`).
    pub fn boards(&self) -> Result<Vec<orochi::activity::board::ThreadBoard>> {
        self.activity.boards()
    }

    /// The work graph of a turn, when it has one.
    pub fn board(&self, thread: &str) -> Result<Vec<serde_json::Value>> {
        let connection = self.activity.connection();
        let mut statement = connection.prepare(
            "SELECT id, brief, paths, after, wave, state, strays, seat_id FROM v_board
             WHERE thread_id=?1 ORDER BY COALESCE(wave, 0), id",
        )?;
        let rows = statement.query_map([thread], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "brief": r.get::<_, String>(1)?,
                "paths": serde_json::from_str::<serde_json::Value>(&r.get::<_, String>(2)?)
                    .unwrap_or_default(),
                "after": serde_json::from_str::<serde_json::Value>(&r.get::<_, String>(3)?)
                    .unwrap_or_default(),
                "wave": r.get::<_, Option<i64>>(4)?,
                "state": r.get::<_, String>(5)?,
                "strays": r.get::<_, Option<i64>>(6)?,
                "seat": r.get::<_, Option<String>>(7)?,
            }))
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    pub fn artifact(
        &self,
        thread: &str,
        request: orochi::activity::artifacts::Action,
    ) -> Result<serde_json::Value> {
        let project = match thread.strip_prefix(WORKSPACE) {
            Some(id) => {
                self.cwd(thread)?;
                id.to_owned()
            }
            None => self.activity.thread_project(thread)?,
        };
        self.activity.artifact(&project, request)
    }

    /// The person's own tasks on a conversation's board (`docs/board-design.md`). An agent's
    /// ticket is the agent's to move; these are the person's.
    pub fn task_add(&self, thread: &str, title: &str) -> Result<i64> {
        self.activity.add_task(thread, title)
    }

    pub fn task_set(
        &self,
        thread: &str,
        n: i64,
        title: Option<&str>,
        status: Option<&str>,
    ) -> Result<()> {
        self.activity.set_task(thread, n, title, status)
    }

    pub fn task_delete(&self, thread: &str, n: i64) -> Result<()> {
        self.activity.delete_task(thread, n)
    }

    /// Hands a task to the team: it is the person's message, in their words (`text`), so it
    /// reaches a turn under way as any message typed meanwhile does and starts one otherwise.
    pub fn task_ask(&self, thread: &str, n: i64, text: &str) -> Result<String> {
        self.activity.ask_task(thread, n)?;
        self.send(thread, text)
    }

    pub fn sidebar(&self, limit: usize, archived: bool) -> Result<Vec<ProjectRow>> {
        self.activity.sidebar(limit, archived)
    }

    pub fn thread(&self, id: &str) -> Result<Option<Thread>> {
        self.activity.thread(id)
    }

    /// The conversation as the window draws it, or what changed since `since`. Read whole at
    /// every change, a long one was 22 MB each time and kept the page's memory in gigabytes.
    pub fn thread_since(
        &self,
        id: &str,
        since: Option<i64>,
    ) -> Result<Option<orochi::activity::Update>> {
        self.thread_span(id, since, orochi::activity::Span::default())
    }

    /// A part of a conversation, in whole turns (`Span`): the window opens a long one at its
    /// newest turns and asks for the ones before as they are scrolled to.
    pub fn thread_span(
        &self,
        id: &str,
        since: Option<i64>,
        span: orochi::activity::Span,
    ) -> Result<Option<orochi::activity::Update>> {
        let mut update = self.activity.thread_span(id, since, span)?;
        if let Some(update) = &mut update {
            // Rows that changed are few and are being looked at; only a whole reading is thinned.
            let mut steps = match update.base {
                Some(_) => usize::MAX,
                None => STEPS_WITH_OUTPUT,
            };
            for item in update.thread.items.iter_mut().rev() {
                crate::conversation::beginning(item);
                if matches!(item.kind.as_str(), "tool_call" | "thought") {
                    match steps.checked_sub(1) {
                        Some(left) => steps = left,
                        None => crate::conversation::without_output(item),
                    }
                }
            }
        }
        Ok(update)
    }

    /// One item's words in full, for a reader that was given them cut (`conversation`).
    pub fn item(&self, thread: &str, seq: i64) -> Result<Option<serde_json::Value>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .activity
            .connection()
            .query_row(
                "SELECT text, data, truncated FROM v_timeline WHERE thread_id=?1 AND seq=?2",
                rusqlite::params![thread, seq],
                |r| {
                    let data = r
                        .get::<_, Option<String>>(1)?
                        .and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok())
                        .unwrap_or_default();
                    Ok(serde_json::json!({
                        "text": r.get::<_, String>(0)?,
                        "title": data["title"].as_str(),
                        "detail": data["detail"].as_str(),
                        "truncated": r.get::<_, i64>(2)? != 0,
                    }))
                },
            )
            .optional()?)
    }

    /// The Work pane: the lead's plan, each helper's worktree with its seat and latest trial,
    /// and every merge trial, from `v_team` and `v_merges`.
    pub fn team(&self, thread: &str) -> Result<orochi::activity::Team> {
        self.activity.team(thread)
    }

    pub fn work_page(&self, thread: &str, section: &str, page: i64) -> Result<serde_json::Value> {
        if section == "board" {
            return Ok(serde_json::to_value(self.activity.team_board(thread)?)?);
        }
        self.activity.work_page(thread, section, page)
    }

    /// Pins the route a thread's next messages take (`agent[/model] [effort]`), or with `None`
    /// lets Orochi choose. The row says so at once; the host acts on it as `/model`.
    pub fn set_route(&self, thread: &str, route: Option<&str>) -> Result<()> {
        self.activity.set_route(thread, route)
    }

    /// Threads by name, then by what was said in them.
    pub fn search(&self, query: &str) -> Result<Vec<orochi::activity::SearchHit>> {
        self.activity.search(query, 20)
    }

    /// Every seat still working, across threads: the sidebar's rows under a thread and the
    /// Activity screen.
    pub fn live_seats(&self) -> Result<Vec<orochi::activity::LiveSeat>> {
        self.activity.live_seats()
    }

    /// Every agent a seat's own CLI runs inside a `Task` right now: the rows under a seat's.
    pub fn live_tasks(&self) -> Result<Vec<orochi::activity::LiveTask>> {
        self.activity.live_tasks()
    }

    pub fn patch(&self, id: i64) -> Result<Option<String>> {
        self.activity.patch_text(id)
    }

    /// Every question waiting anywhere, newest last, so one window can supervise many threads.
    pub fn open_prompts(&self) -> Result<Vec<Prompt>> {
        let connection = self.activity.connection();
        let mut statement = connection.prepare(
            "SELECT id, thread_id, thread_title, project, kind, request, agent, model, role,
                    created_at, read_only, lead,
                    EXISTS (SELECT 1 FROM work_notices w WHERE w.kind='action' AND w.target=p.id)
             FROM v_open_prompts p ORDER BY created_at",
        )?;
        let rows = statement.query_map([], |r| {
            let request: String = r.get(5)?;
            let request: serde_json::Value =
                serde_json::from_str(&request).unwrap_or(serde_json::Value::Null);
            let call = &request["toolCall"];
            let kind: String = r.get(4)?;
            // An apply question is the manager's, not an agent's: it names the worktree whose
            // clean trial waits, the lines the console would print, and one way to say yes.
            let apply = kind == "apply";
            let workspace = request["workspace"].as_str().map(str::to_owned);
            let lines: Vec<&str> = request["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|line| line.as_str())
                .collect();
            Ok(Prompt {
                id: r.get(0)?,
                thread_id: r.get(1)?,
                thread_title: r.get(2)?,
                project: r.get(3)?,
                work_notification: r.get(12)?,
                kind,
                agent: r.get(6)?,
                model: r.get(7)?,
                role: r.get(8)?,
                title: if apply {
                    format!(
                        "Apply `{}` to your tree?",
                        workspace.as_deref().unwrap_or("the worktree")
                    )
                } else {
                    call["title"].as_str().unwrap_or("Permission").to_owned()
                },
                detail: if apply {
                    Some(lines.join("\n")).filter(|d| !d.is_empty())
                } else {
                    call["rawInput"]["command"]
                        .as_str()
                        .or_else(|| call["rawInput"]["file_path"].as_str())
                        .or_else(|| {
                            request["orochi"]["detail"]
                                .as_str()
                                .filter(|d| !d.is_empty())
                        })
                        .map(str::to_owned)
                },
                options: if apply {
                    vec![("apply".to_owned(), "Apply".to_owned())]
                } else {
                    request["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|option| {
                            Some((
                                option["optionId"].as_str()?.to_owned(),
                                option["name"].as_str().unwrap_or("Allow").to_owned(),
                            ))
                        })
                        .collect()
                },
                created_at: r.get(9)?,
                read_only: r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
                lead: r.get::<_, Option<i64>>(11)?.unwrap_or(1) != 0,
                workspace,
                question: request["orochi"]["question"] == true,
            })
        })?;
        rows.map(|row| Ok(row?)).collect()
    }

    /// Answers one. `None` refuses. The row count is the race with a terminal that may be
    /// showing the same question, so this reports whether the answer was the one that counted.
    pub fn answer(&self, prompt: &str, option: Option<&str>) -> Result<bool> {
        self.activity.answer_prompt(prompt, option, "desktop")
    }

    /// Sends a message: a queued turn, which the thread's host takes next.
    pub fn send(&self, thread: &str, text: &str) -> Result<String> {
        self.send_with(thread, text, &[])
    }

    /// A message with files: each is attached as a path pasted into the console would be, so
    /// an image reaches the agent as an image and anything else as a file it can read.
    pub fn send_with(
        &self,
        thread: &str,
        text: &str,
        files: &[std::path::PathBuf],
    ) -> Result<String> {
        let attachments = self.attachments(thread, files)?;
        self.activity
            .queue_turn(thread, text, &attachments, "auto", "desktop")
    }

    fn attachments(
        &self,
        thread: &str,
        files: &[std::path::PathBuf],
    ) -> Result<Vec<orochi::types::Attachment>> {
        files
            .iter()
            .map(|path| {
                let whole = orochi::chat::file_attachment(path);
                if whole.is_ok() {
                    return whole;
                }
                // A picture over the limit goes smaller, under its own name.
                let Some(small) =
                    orochi::media::smaller(&self.data, thread, path, orochi::media::SENT_SIDE)
                else {
                    return whole;
                };
                let mut sent = orochi::chat::file_attachment(&small)?;
                sent.name = path
                    .with_extension("jpg")
                    .file_name()
                    .map_or(sent.name, |n| n.to_string_lossy().into_owned());
                Ok(sent)
            })
            .collect()
    }

    /// Whether a path is a file `keep_upload` kept for this conversation.
    pub fn is_upload(&self, thread: &str, path: &std::path::Path) -> bool {
        let dir = orochi::media::thread_dir(&self.data, thread).join("uploads");
        match (dir.canonicalize(), path.canonicalize()) {
            (Ok(dir), Ok(path)) => path.parent() == Some(dir.as_path()) && path.is_file(),
            _ => false,
        }
    }

    /// Bytes the person pasted (a screenshot has no file of its own) kept as a file the message
    /// can carry: beside the conversation's media, `0600`, named by their hash, and gone with
    /// the conversation.
    pub fn keep_upload(
        &self,
        thread: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<std::path::PathBuf> {
        use sha2::Digest;
        anyhow::ensure!(!bytes.is_empty(), "nothing was pasted");
        let limit = 8 * 1024 * 1024;
        let picture =
            orochi::media::sniff(bytes).is_some_and(|s| s.kind == orochi::media::Kind::Image);
        anyhow::ensure!(
            bytes.len() <= limit || (picture && cfg!(target_os = "macos")),
            "a pasted file is kept up to 8 MB"
        );
        let exists: bool = self.activity.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
            [thread],
            |r| r.get(0),
        )?;
        anyhow::ensure!(exists, "no such conversation");
        // The type is read from the bytes, as media's is; a name says nothing it can be trusted for.
        let extension = orochi::media::sniff(bytes)
            .map(|s| s.ext)
            .unwrap_or_else(|| {
                std::path::Path::new(name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()))
                    .unwrap_or("bin")
            });
        let dir = orochi::media::thread_dir(&self.data, thread).join("uploads");
        std::fs::create_dir_all(&dir)?;
        let digest = sha2::Sha256::digest(bytes);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let path = dir.join(format!("{hex}.{extension}"));
        if !path.exists() {
            let partial = dir.join(format!(".{hex}.partial"));
            {
                use std::io::Write;
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create(true).truncate(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                options.open(&partial)?.write_all(bytes)?;
            }
            std::fs::rename(&partial, &path)?;
        }
        if bytes.len() > limit {
            // A large screenshot is sent smaller; the whole one was only here to be read.
            let small = orochi::media::smaller(&self.data, thread, &path, orochi::media::SENT_SIDE);
            let _ = std::fs::remove_file(&path);
            let small =
                small.context("the pasted picture is over 8 MB and could not be made smaller")?;
            return self.keep_upload(thread, "pasted.jpg", &std::fs::read(small)?);
        }
        Ok(path)
    }

    /// Whether this thread has no living owner. A message to a thread a terminal is holding
    /// belongs to that terminal; one to a thread nobody owns needs a host started for it.
    /// Looked at on every poll, because a host can stop while the window stays open — its
    /// machine sleeps, it is killed, it crashes — and nothing else here would ever notice.
    pub fn watch(&self, thread: &str) -> Result<Watch> {
        let running: bool = self.activity.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='running')",
            [thread],
            |r| r.get(0),
        )?;
        self.activity.reap_hosts()?;
        let (still, queued): (bool, bool) = self.activity.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='running'),
                    EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='queued')
                    -- Each kind by its own index: asked of the conversation's, this read every
                    -- item of it at every pass (0.9 s for forty thousand).
                    OR EXISTS(SELECT 1 FROM items i INDEXED BY items_launches
                      LEFT JOIN prompts p ON p.item_id=i.id
                      WHERE i.thread_id=?1 AND i.kind='project_launch' AND
                        (i.status IN ('queued','preparing','running') OR
                          (i.status='awaiting_approval' AND
                            (p.answer IS NOT NULL OR p.expires_at<=?2))))
                    OR EXISTS(SELECT 1 FROM items i INDEXED BY items_actions
                      LEFT JOIN prompts p ON p.item_id=i.id
                      WHERE i.thread_id=?1 AND i.kind='brain_action' AND
                        (i.status IN ('queued','preparing','running') OR
                          (i.status='awaiting_approval' AND
                            (p.answer IS NOT NULL OR p.expires_at<=?2))))",
            rusqlite::params![thread, orochi::activity::millis()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Watch {
            lost: running && !still,
            queued,
        })
    }

    pub fn needs_host(&self, thread: &str) -> Result<bool> {
        self.activity.reap_hosts()?;
        let owned: bool = self.activity.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM hosts WHERE thread_id=?1)",
            [thread],
            |r| r.get(0),
        )?;
        Ok(!owned)
    }

    /// The level picker beside the composer: how far the thread takes each request. Its host
    /// reads the choice and moves its session there.
    pub fn set_level(&self, thread: &str, level: &str) -> Result<()> {
        let level = orochi::types::Level::parse(level)
            .ok_or_else(|| anyhow::anyhow!("unknown level {level}"))?;
        self.activity.set_level(thread, level)
    }

    pub fn interrupt(&self, thread: &str) -> Result<()> {
        self.activity.control(thread, "interrupt", None)
    }

    pub fn cancel_wait(&self, thread: &str, since: i64) -> Result<bool> {
        self.activity.cancel_hold(thread, Some(since))
    }

    pub fn stop(&self, thread: &str) -> Result<()> {
        self.activity.control(thread, "stop", None)
    }

    pub fn stop_request(&self, thread: &str, turn: &str) -> Result<bool> {
        self.activity.stop_request(thread, turn)
    }

    /// Stops one background seat, or with `None` every one the thread has. The lead's turn,
    /// if one runs, is left alone.
    pub fn stop_seat(&self, thread: &str, seat: Option<&str>) -> Result<()> {
        let payload = match seat {
            Some(seat) => serde_json::json!({"seat": seat}),
            None => serde_json::json!({"background": "all"}),
        };
        self.activity
            .control(thread, "stop", Some(&payload.to_string()))
    }

    /// The threads something has happened in since the last look.
    ///
    /// `PRAGMA data_version` says *whether* another connection committed; the feed says
    /// *what*. Reading the feed rather than the conversation is what lets the window poll at
    /// 100 ms without reading a megabyte to learn that nothing changed.
    pub fn changed(&mut self) -> Result<BTreeSet<String>> {
        let connection = self.activity.connection();
        let mut statement =
            connection.prepare("SELECT id, thread_id FROM changes WHERE id > ?1 ORDER BY id")?;
        let mut threads = BTreeSet::new();
        let mut last = self.cursor;
        for row in statement.query_map([self.cursor], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })? {
            let (id, thread) = row?;
            last = last.max(id);
            if let Some(thread) = thread {
                threads.insert(thread);
            }
        }
        self.cursor = last;
        Ok(threads)
    }

    /// Marks a thread read up to its last item, for the sidebar's unread mark.
    pub fn seen(&self, thread: &str, notifications: bool) -> Result<()> {
        let tx = self.activity.connection().unchecked_transaction()?;
        let now = orochi::activity::millis();
        tx.execute(
            "INSERT INTO ui_state (thread_id, last_seen_item, seen_at)
             VALUES (?1, COALESCE((SELECT max(id) FROM items WHERE thread_id=?1), 0), ?2)
             ON CONFLICT(thread_id) DO UPDATE SET last_seen_item=excluded.last_seen_item,
                 seen_at=excluded.seen_at",
            rusqlite::params![thread, now],
        )?;
        if notifications {
            tx.execute(
                "UPDATE notices SET read_at=?2 WHERE thread_id=?1 AND read_at IS NULL
                   AND (mac='sent' OR phone='accepted')
                   AND EXISTS (SELECT 1 FROM work_notices WHERE notice_id=notices.id)",
                rusqlite::params![thread, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// How many of the newest steps of a conversation read whole come with what they printed.
const STEPS_WITH_OUTPUT: usize = 300;

/// Where each vendor's own app keeps its icon, newest layout first. The icons are theirs: the
/// window shows the ones installed on this machine and ships none of its own.
const ICONS: &[(&str, &[&str])] = &[
    (
        "anthropic",
        &["/Applications/Claude.app/Contents/Resources/ion-dist/images/claude_app_icon.png"],
    ),
    (
        "openai",
        &[
            "/Applications/ChatGPT.app/Contents/Resources/icon-codex-dark-color.png",
            "/Applications/Codex.app/Contents/Resources/icon-codex-dark-color.png",
        ],
    ),
];

/// Each provider's icon as a small PNG data URL, for the providers whose app is installed.
/// Scaled down with the system's `sips`, so a 1024-pixel app icon does not travel to a
/// 16-pixel mark.
pub fn agent_icons(scratch: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    let mut icons = std::collections::BTreeMap::new();
    for (provider, paths) in ICONS {
        let Some(source) = paths.iter().map(std::path::Path::new).find(|p| p.is_file()) else {
            continue;
        };
        let small = scratch.join(format!("icon-{provider}.png"));
        let scaled = std::process::Command::new("/usr/bin/sips")
            .args(["-Z", "64"])
            .arg(source)
            .arg("--out")
            .arg(&small)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        let bytes = if scaled {
            std::fs::read(&small).ok()
        } else {
            std::fs::read(source).ok()
        };
        if let Some(bytes) = bytes {
            icons.insert(
                (*provider).to_owned(),
                format!("data:image/png;base64,{}", base64(&bytes)),
            );
        }
    }
    icons
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if index <= chunk.len() {
                TABLE[(n >> shift) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}
