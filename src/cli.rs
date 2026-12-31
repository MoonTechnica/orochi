mod catalog;
use crate::{
    config::{Config, Paths, PermissionMode},
    policy::Registry,
    scheduler::{self, RunOptions},
    storage::{Store, workspace_lock},
    types::{Overrides, now},
};
use anyhow::{Context, Result, bail, ensure};
pub use catalog::CatalogCommand;
use clap::{Parser, Subcommand};

/// The thread an argument names, accepting the short id `orochi threads` prints.
fn named(activity: &crate::activity::Activity, id: &str) -> Result<String> {
    activity
        .resolve_thread(id)?
        .with_context(|| format!("no thread {id}"))
}

use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io::{IsTerminal, Write},
    path::PathBuf,
    time::Duration,
};

#[derive(Debug, Parser)]
#[command(
    name = "orochi",
    version,
    about = "Adaptive agent and model scheduler for ACP coding agents",
    subcommand_precedence_over_arg = true
)]
pub struct Cli {
    /// Task to execute. Quote the entire task as one argument.
    pub task: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
    /// User configuration file (never read from the target repository automatically).
    #[arg(long, global = true, env = "OROCHI_CONFIG")]
    pub config: Option<PathBuf>,
    #[arg(long, global = true, env = "OROCHI_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    #[arg(short = 'C', long, global = true, default_value = ".")]
    pub cwd: PathBuf,
    /// JSON output for inspection commands or --dry-run.
    #[arg(long, global = true)]
    pub json: bool,
    /// Shortcut for `orochi status` (local agent inventory and saved runtime state).
    #[arg(long, conflicts_with_all = ["task", "agent", "model", "reasoning", "mode", "dry_run", "resume", "permission", "no_eval"])]
    pub status: bool,
    #[arg(long)]
    pub agent: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub reasoning: Option<String>,
    #[arg(long)]
    pub mode: Option<String>,
    /// Discover and score candidates without sending a task prompt.
    #[arg(long)]
    pub dry_run: bool,
    /// Preview with saved capabilities and local profiling only. Starts no agent or model.
    #[arg(long, requires_all = ["dry_run", "task"], conflicts_with = "worktree")]
    pub offline: bool,
    /// Preview how a read-only seat would be routed.
    #[arg(long, requires_all = ["dry_run", "task"])]
    pub preview_read_only: bool,
    /// Resume a locally recorded ACP session belonging to this repository (without a task: in a conversation).
    #[arg(long)]
    pub resume: Option<String>,
    /// Continue the most recent recorded session in this directory.
    #[arg(short = 'c', long = "continue", conflicts_with = "resume")]
    pub continue_last: bool,
    /// Continue one recorded conversation, by the id `orochi threads` lists, in its own folder.
    /// Not global: `orochi host` has a `--thread` of its own.
    #[arg(long, value_name = "ID", conflicts_with_all = ["continue_last", "resume"])]
    pub thread: Option<String>,
    /// Work in a worktree of Orochi's own under `.orochi/worktrees/`, on its own branch: a new
    /// one, or the one called NAME (`--worktree=NAME`). It is removed once every thread that
    /// works in it has been deleted.
    #[arg(long, global = true, value_name = "NAME", num_args = 0..=1, require_equals = true,
          default_missing_value = "")]
    pub worktree: Option<String>,
    /// How to answer ACP permission requests; defaults to ask (denies without a TTY).
    #[arg(long, value_enum)]
    pub permission: Option<PermissionMode>,
    /// Allow every permission request once without asking (same as --permission allow).
    #[arg(long, visible_alias = "yolo", conflicts_with = "permission")]
    pub always_approve: bool,
    #[arg(long)]
    pub no_eval: bool,
    /// How far to take the request: light, standard, thorough or persistent (keep the team
    /// working until everything asked is done). Defaults to `scheduler.level`.
    #[arg(long, value_enum, global = true)]
    pub level: Option<crate::types::Level>,
    /// Ask configured council members to deliberate about routing in two rounds.
    #[arg(long)]
    pub council: bool,
    /// Name other agents see for this run in the repository mailbox.
    #[arg(long, global = true, env = "OROCHI_PEER_NAME")]
    pub peer_name: Option<String>,
    /// Run this time on this machine (`--sandbox=host`) or in the project's sandbox, whatever
    /// its mode. Written with `=`: `host` alone would be read as the `host` command.
    #[arg(long, value_enum, require_equals = true)]
    pub sandbox: Option<crate::sandbox::Mode>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check what this machine has of what Orochi needs and put in what it lacks, under
    /// Orochi's own data directory: Node.js, the ACP adapters, and with --install an agent's CLI.
    Setup {
        /// Only report; install nothing.
        #[arg(long)]
        check: bool,
        /// Install this agent's CLI (claude, codex or gemini) from the npm registry.
        #[arg(long, value_name = "AGENT")]
        install: Vec<String>,
        /// Also set up the sandbox host: Lima if missing, then the VM, Incus and the image.
        #[arg(long)]
        sandbox: bool,
    },
    /// Initialize the sandbox environment: install Lima, prepare Incus and the container image.
    Init {
        /// Prepare just the host; defer the golden image's downloads.
        #[arg(long)]
        host_only: bool,
    },
    /// Converse interactively; the default when `orochi` starts on a terminal without a task.
    Chat,
    /// Expose Orochi as an ACP v1 agent over stdin/stdout.
    Serve {
        /// Handle pending sign-ins in the editor's foreground terminal, then exit.
        #[arg(long)]
        login: bool,
    },
    /// Implement, review and integrate through independent ACP sessions.
    Collaborate {
        task: String,
        /// Team to run. Omitted: derived from the task, as `--dry-run` prints it.
        #[arg(long)]
        plan: Option<PathBuf>,
        #[arg(long, required_unless_present = "dry_run")]
        output: Option<PathBuf>,
        /// Merge a verified result into the working tree, resolving conflicts in a session.
        #[arg(long)]
        apply: bool,
        /// Print the team that would run, as a plan file, and stop.
        #[arg(long)]
        dry_run: bool,
    },
    /// Continue a saved collaboration without repeating completed stages.
    CollaborateResume {
        #[arg(long)]
        output: PathBuf,
        /// Also apply a verified result to the working tree (may follow a finished run).
        #[arg(long)]
        apply: bool,
    },
    /// List all agents, readiness, saved quota, and the last execution route.
    Status {
        /// Verify ACP connections and list current models (may prepare adapters).
        #[arg(long)]
        discover: bool,
    },
    /// Show configured adapters; --discover starts their ACP processes.
    Agents {
        #[command(subcommand)]
        command: Option<AgentsCommand>,
        #[arg(long)]
        discover: bool,
    },
    /// Sign in through the original CLI or the agent's own ACP authentication flow.
    Login {
        /// Sign in to these agents in order. By default only pending requests are handled.
        agents: Vec<String>,
        /// Include installed native CLIs on the roster, even if they have no outstanding request.
        #[arg(long, conflicts_with = "agents")]
        all: bool,
        /// Show the requested sign-ins without running any CLI.
        #[arg(long)]
        list: bool,
        // The desktop rechecks an individual message again after acquiring
        // the terminal lock. It must never fall through to a named renewal.
        #[arg(long, hide = true, conflicts_with = "all")]
        pending_at: Option<i64>,
    },
    /// Show the MCP servers agents are given here, and sign in to the remote ones.
    Mcp {
        #[command(subcommand)]
        command: Option<McpCommand>,
    },
    /// List agents Orochi is running in this repository (all worktrees) and their messages.
    Peers {
        #[arg(long)]
        messages: bool,
        /// Leave a note in the room. An agent that is working and takes messages into a running
        /// turn is handed it within a few seconds; any other finds it when it next reads its
        /// messages.
        #[arg(long, value_name = "TEXT")]
        say: Option<String>,
        /// Leave it for one agent instead of everyone.
        #[arg(long, value_name = "NAME", requires = "say")]
        to: Option<String>,
    },
    /// Run a thread with no terminal, for a client that reads the store. Hidden: a client
    /// starts it, and `orochi chat` is what a person runs.
    #[command(hide = true)]
    Host {
        #[arg(long)]
        thread: String,
    },
    /// Read the conversation store: the same views a desktop client renders.
    Threads {
        #[command(subcommand)]
        command: Option<ThreadCommand>,
        /// Include archived threads.
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=1000))]
        limit: u16,
    },
    /// List sessions recorded for this repository.
    Sessions {
        #[arg(long)]
        all: bool,
    },
    /// Things that wake a thread on a schedule: a morning brief, a check every few hours.
    Routines {
        #[command(subcommand)]
        command: crate::routines::cli::RoutinesCommand,
    },
    /// Residents: agents with a folder of their own that routines wake.
    Resident {
        #[command(subcommand)]
        command: crate::resident::cli::ResidentCommand,
    },
    /// What routines and residents have told you, and whether it reached you.
    Notices {
        #[command(subcommand)]
        command: Option<crate::resident::cli::NoticesCommand>,
        #[arg(long)]
        unread: bool,
    },
    /// Where notices go: this Mac, and phones through OneSignal.
    Notify {
        #[command(subcommand)]
        command: crate::resident::cli::NotifyCommand,
    },
    /// The process that keeps time for routines.
    Keeper {
        #[command(subcommand)]
        command: crate::routines::cli::KeeperCommand,
    },
    /// The iOS Simulator the agents drive: list simulators, where to watch one, and repair
    /// one whose touches stopped arriving.
    #[cfg(unix)]
    Simulator {
        #[command(subcommand)]
        command: Option<SimulatorCommand>,
    },
    /// The worktrees Orochi's conversations opened for their helpers under this repository's
    /// `.orochi/sessions/`, and the patches of closed ones.
    Workspaces {
        #[command(subcommand)]
        command: Option<WorkspacesCommand>,
    },
    /// Inspect local execution telemetry.
    Runs {
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=1000))]
        limit: u16,
    },
    /// Ingest the official Claude Code statusline JSON from stdin (only quota fields are saved).
    QuotaIngest {
        #[arg(long, default_value = "claude")]
        agent: String,
    },
    /// Fetch quota through configured read-only CLI probes.
    Quota {
        #[arg(long)]
        refresh: bool,
    },
    /// Show what Orochi remembers about you and this repository.
    Memory {
        /// Remove one item by its id (`u1`, `r3`) as the listing shows it.
        #[arg(long)]
        forget: Option<String>,
        /// Write a line of your own: a preference, a convention, a decision. It never expires.
        #[arg(long, value_name = "TEXT")]
        add: Option<String>,
        /// With --add: keep it for this repository only, not for every project.
        #[arg(long)]
        repo: bool,
        /// Look at, add to or forget from what members of this role have learned.
        #[arg(long, value_name = "ROLE")]
        role: Option<String>,
        /// What members learned lately, and what the work that used their notes came to.
        #[arg(long)]
        growth: bool,
        /// What Orochi changed in what it remembers, newest first, each with an id.
        #[arg(long)]
        history: bool,
        /// Take one change back (an id from --history); what it replaces is kept in turn.
        #[arg(long, value_name = "ID")]
        restore: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List, enable or disable execution profiles in the user configuration.
    Profiles {
        #[command(subcommand)]
        command: Option<CatalogCommand>,
    },
    /// List local skills and plugins, or turn one on or off by its full ID.
    Extensions {
        #[command(subcommand)]
        command: Option<CatalogCommand>,
    },
    /// Which of each agent's models the scheduler may use: shown, set by hand, or proposed.
    #[command(subcommand)]
    Roster(RosterCommand),
    /// The decision model that reads each request: shown, chosen, its key, its local server.
    #[command(subcommand)]
    Decision(DecisionCommand),
    /// This repository's GitHub issues, or one of them with its comments (read through `gh`).
    Issues {
        /// The issue to show; without it they are listed.
        number: Option<u64>,
        /// Which to list: open, closed or all.
        #[arg(long, default_value = "open")]
        state: String,
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
        /// With a number: print what a conversation started from the issue opens with.
        #[arg(long, requires = "number")]
        brief: bool,
        /// With a number: say this under the issue on GitHub, as the account gh is signed in to.
        #[arg(long, requires = "number", conflicts_with = "brief")]
        comment: Option<String>,
    },
    /// What Orochi and its agents hold of this machine: memory, processor, and when each ends.
    Resources {
        #[command(subcommand)]
        command: Option<ResourcesCommand>,
    },
    /// Where helpers' worktrees, a local decision model and the sandbox VM are kept.
    Places {
        #[command(subcommand)]
        command: Option<PlacesCommand>,
    },
    /// Compare frozen predictions with local observed outcomes.
    Calibrate {
        #[arg(long, default_value_t = 10000, value_parser = clap::value_parser!(u32).range(1..=100000))]
        limit: u32,
    },
    /// Replay paired measured outcomes without contacting agents or changing learning history.
    Benchmark {
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, default_value_t = 100000.0)]
        failure_penalty: f64,
    },
    /// Tune learning coefficients on a training prefix and report a held-out suffix.
    BenchmarkTune {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        training_cases: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, default_value_t = 100000.0)]
        failure_penalty: f64,
    },
    /// Per-project Linux sandboxes with Docker inside, where agents and checks run.
    #[command(subcommand)]
    Sandbox(SandboxCommand),
    #[command(subcommand)]
    Config(ConfigCommand),
    #[command(subcommand)]
    Policy(PolicyCommand),
}
#[derive(Debug, Subcommand)]
pub enum SandboxCommand {
    /// Create or start the sandbox host VM and prepare Incus in it.
    Up,
    /// Stop the sandbox host VM (every sandbox stops with it).
    Down,
    /// Every project's sandbox, its mode, state and address.
    Status,
    /// Create this directory's sandbox from the golden image. The tree is mounted, not copied.
    Create {
        path: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "container")]
        mode: crate::sandbox::Mode,
        /// No Docker daemon inside: no nesting, a tighter sandbox.
        #[arg(long)]
        no_docker: bool,
        /// Ports focus always puts at 127.0.0.1, beside the ones found listening.
        #[arg(long, value_delimiter = ',')]
        ports: Vec<u16>,
    },
    /// Where this project's agents run from now on: host, container or vm.
    Mode {
        #[arg(value_enum)]
        mode: crate::sandbox::Mode,
        path: Option<PathBuf>,
        /// Recreate without asking when the tier changes.
        #[arg(long)]
        yes: bool,
    },
    /// A shell inside this project's sandbox, in its tree.
    Enter { path: Option<PathBuf> },
    /// Run a command in this project's sandbox, in the current directory's place there.
    Exec {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Put this project's listening ports at this machine's 127.0.0.1 (one project at a time).
    Focus {
        path: Option<PathBuf>,
        /// Keep following ports as they open and close, until interrupted.
        #[arg(long)]
        watch: bool,
    },
    /// Take the focused project's ports off 127.0.0.1.
    Unfocus,
    /// Snapshot this project's sandbox and its Docker data (the tree is not in it).
    Snapshot {
        path: Option<PathBuf>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Put this project's sandbox back to a snapshot; the tree is not touched.
    Restore { name: String, path: Option<PathBuf> },
    /// Recreate this project's sandbox from the current image; the tree is kept.
    Reset {
        path: Option<PathBuf>,
        #[arg(long)]
        yes: bool,
    },
    /// Delete this project's sandbox and its Docker data; the tree is kept.
    Rm {
        path: Option<PathBuf>,
        #[arg(long)]
        yes: bool,
    },
    /// Stop sandboxes idle longer than sandbox.idle_stop_minutes.
    Gc,
    /// What this project's sandbox listens on, and the address each opens at here.
    Ports { path: Option<PathBuf> },
    /// What each agent is signed in with inside a sandbox, carried from this machine.
    Auth,
    /// Use the authentication method the agent supports inside a sandbox.
    Login { agent: String },
    /// Values agents in sandboxes read (API keys, tokens), kept in this machine's keychain.
    #[command(subcommand)]
    Secret(SecretCommand),
    /// Build the golden image every sandbox is created from.
    Image {
        /// Build the VM tier's image instead.
        #[arg(long)]
        vm: bool,
    },
    /// Print the script that prepares a Linux machine as an Incus sandbox host.
    HostScript,
}
#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    /// Store a value, typed or pasted without echo, or piped in.
    Set {
        name: String,
    },
    Rm {
        name: String,
    },
    /// The names stored, never the values.
    List,
}
#[derive(Debug, Subcommand)]
pub enum ResourcesCommand {
    /// End one of them, by the id the listing gives. An app is asked to quit.
    Stop { id: String },
}
#[derive(Debug, Subcommand)]
pub enum PlacesCommand {
    /// Put one of them in a directory: worktrees, models or vm. For worktrees this is a
    /// template: `{repository}`, `{name}` and `{hash}` are filled in per repository.
    Set {
        which: String,
        path: String,
        /// Move the VM's home even though a VM exists under the current one; it stays there.
        #[arg(long)]
        force: bool,
    },
    /// Put one back where it goes by default.
    Reset {
        which: String,
        #[arg(long)]
        force: bool,
    },
}
#[derive(Debug, Subcommand)]
pub enum DecisionCommand {
    /// What is chosen, what is downloaded, whether the local server is up and a key is stored.
    Status,
    /// Choose interactively, as the first run asks.
    Setup,
    /// Choose without asking: `local` downloads the model now, `cloud` needs the model's
    /// provider's key, stored with `orochi decision key <provider>` or in its variable.
    Use {
        #[arg(value_parser = ["local", "cloud", "off"])]
        backend: String,
        /// A model from `orochi decision status`; omitted, the one configured.
        #[arg(long)]
        model: Option<String>,
    },
    /// Store a cloud provider's API key (typesafe, openai), read from the terminal without
    /// echo or from stdin.
    Key {
        provider: String,
        /// Forget the stored key instead.
        #[arg(long)]
        forget: bool,
    },
    /// Stop the local decision model server; the next request starts it again.
    Stop,
}
#[derive(Debug, Subcommand)]
pub enum RosterCommand {
    /// Every agent, what of it is on the roster, and the models it last advertised here.
    Show,
    /// Set one agent's roster with model IDs or * globs. Omit IDs to allow all models.
    Set {
        agent: String,
        /// Case-insensitive whole model IDs or * globs. See `orochi roster show`.
        models: Vec<String>,
        /// Take the agent out of the field altogether.
        #[arg(long)]
        off: bool,
    },
    /// What you want one model for, in your words; no text removes the note.
    Note {
        agent: String,
        /// The model ID, or a fragment of it as `orochi roster show` lists them.
        model: String,
        text: Vec<String>,
    },
    /// Look each current model up on the web — its benchmarks and how people use it — and
    /// keep what was found; without --all only models with no note yet (or a stale one).
    Research {
        /// Look every current model up again.
        #[arg(long)]
        all: bool,
        /// Show the notes kept and look nothing up.
        #[arg(long)]
        show: bool,
        /// Started by Orochi itself: print nothing.
        #[arg(long, hide = true)]
        background: bool,
    },
    /// Ask an agent to propose a roster from what each model is for and what it has measured
    /// here, write it down as the decision, and show it; adjust it with `set` afterwards.
    Suggest {
        /// Show the proposal and change nothing.
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    Init,
    Show,
    Path,
}
#[derive(Debug, Subcommand)]
pub enum PolicyCommand {
    Status,
    /// Install validated bundled policies, a local registry, or a pinned HTTPS registry.
    Update {
        #[arg(long, conflicts_with = "url")]
        from: Option<PathBuf>,
        #[arg(long, requires = "sha256", conflicts_with = "from")]
        url: Option<String>,
        #[arg(long, requires = "url")]
        sha256: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentsCommand {
    /// Ask each agent what it supports over ACP and say what Orochi does about each answer.
    /// Starts the agents and opens a session; sends nothing unless --prompt is given.
    Check {
        /// The agents to ask (installed, enabled agents by default). A named,
        /// detected CLI can be checked before enabling it without --prompt.
        agents: Vec<String>,
        /// Also ask one short question, to see what a turn reports, whether it stops when
        /// cancelled, and whether its session loads again. Spends a little of the account.
        #[arg(long)]
        prompt: bool,
    },
    /// The harness descriptors Orochi knows, or one of them with what was last measured.
    Show { id: Option<String> },
    /// Reviewed local ACP launch commands, including agents outside the registry.
    /// Reads no registry, installs nothing and starts no agents.
    Catalog {
        /// Match an id, name, registry alias or executable.
        query: Option<String>,
    },
    /// The agents the ACP registry lists, and how each would be put in here.
    Registry {
        /// Only entries whose id or name contains this.
        query: Option<String>,
    },
    /// Take an agent from the ACP registry: write its descriptor, install its pinned ACP
    /// command, and check it.
    Add {
        /// The agent's id in the registry.
        id: String,
        /// The provider its models are priced and learned under (default: its own id).
        #[arg(long)]
        provider: Option<String>,
        /// Write the descriptor only.
        #[arg(long)]
        no_install: bool,
    },
    /// Check and register a trusted local ACP stdio command. No prompt is sent.
    /// Arguments are stored locally. Keep credentials in the agent's own login.
    Register(crate::harness::Registration),
    /// Forget an added harness: its descriptor, its measurements and its installed command.
    Remove { id: String },
    /// Look for ACP agents already installed on this machine and list them, turned off
    Detect {
        /// Look for known ACP commands locally without contacting the registry.
        #[arg(long, conflicts_with = "background")]
        offline: bool,
        /// Only when the daily look is due, saying nothing
        #[arg(long, hide = true)]
        background: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Show every server, where it came from, and whether it is signed in.
    List,
    /// Sign in to a remote server in a browser; the token is Orochi's, for every agent.
    Login {
        name: String,
        /// Print the authorization URL and take the address the browser ended up at, for a
        /// session whose browser is on another machine.
        #[arg(long)]
        no_browser: bool,
    },
    /// Forget one server's token.
    Logout { name: String },
    /// Forget which of this repository's `.mcp.json` servers were approved or refused, so the
    /// next console session asks again (as `claude mcp reset-project-choices`).
    ResetProjectChoices,
}

#[cfg(unix)]
#[derive(Debug, Subcommand)]
pub enum SimulatorCommand {
    /// The simulators on this Mac (the default).
    Devices,
    /// Start the screen stream of a booted simulator and print where it is: open it in a
    /// browser to watch what an agent is doing. Looking only.
    Watch { device: Option<String> },
    /// Reconnect a simulator's touch input after Xcode 27's Device Hub dropped it. This
    /// restarts SpringBoard, which closes the apps running in that simulator.
    RepairInput { device: Option<String> },
}

#[derive(Debug, Subcommand)]
pub enum WorkspacesCommand {
    /// Close every worktree of every conversation no process is running any more, keeping each
    /// one's changes as a patch, and remove session directories left with nothing in them.
    Prune,
}

#[derive(Debug, Subcommand)]
pub enum ThreadCommand {
    /// Show one thread's timeline, seats and changed files; with `--member`, one member's
    /// thread of the conversation (what it and the others said to each other, and its work).
    Show {
        id: String,
        #[arg(long)]
        member: Option<String>,
    },
    /// Show one thread's team: the lead's plan, each helper's worktree and what became of
    /// it, and every merge trial — the same rows the desktop's Work pane draws.
    Team { id: String },
    /// Start a thread in this directory without running it; `orochi host` picks it up.
    New,
    /// Queue a message in a thread. A running host takes it next; otherwise start one. A
    /// message that mentions a member (`@implementer …`), or is sent `--thread <member>`,
    /// reaches that member directly instead, continuing it if it had finished.
    Send {
        id: String,
        text: String,
        /// Reply in this member's thread.
        #[arg(long)]
        thread: Option<String>,
        /// Only queue the message; start no host, for whoever runs the thread itself.
        #[arg(long)]
        no_host: bool,
    },
    /// What the agents have said to you with `@you` that you have not seen.
    Mentions,
    /// The pictures, sound and video a thread produced; `--save <dir>` writes them out under
    /// their names, which is how a terminal sees what the window's gallery shows.
    Media {
        id: String,
        #[arg(long)]
        save: Option<std::path::PathBuf>,
    },
    /// Stop the turn a host is running, as Esc does in the console.
    Interrupt {
        id: String,
        /// Stop all work on this exact running turn, including its background seats.
        #[arg(long, value_name = "RUNNING_TURN")]
        team: Option<String>,
    },
    /// How far the thread takes each request, as `/level` sets it in the console.
    Level {
        id: String,
        #[arg(value_enum)]
        level: crate::types::Level,
    },
    /// End the host running a thread. The thread and its history stay.
    Stop { id: String },
    /// Delete a thread and everything under it. This cannot be undone.
    Delete {
        id: String,
        /// Delete every thread instead of one.
        #[arg(long, conflicts_with = "id")]
        all: bool,
    },
}

pub async fn execute(mut cli: Cli) -> Result<u8> {
    // Counted from the start, so an interrupt is never lost between two waits.
    crate::interrupt::listen().await;
    if cli.always_approve {
        cli.permission = Some(PermissionMode::Allow);
    }
    if cli.status {
        ensure!(
            cli.command.is_none(),
            "--status cannot be combined with a subcommand"
        );
        cli.command = Some(Command::Status { discover: false });
    }
    ensure!(
        cli.task.is_none() || cli.command.is_none(),
        "a task and subcommand cannot be used together"
    );
    if cfg!(unix)
        && cli.command.is_none()
        && cli.task.is_none()
        && !cli.dry_run
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        cli.command = Some(Command::Chat);
    }
    // The offline catalog is bundled. It should work before setup, with a
    // broken config, or with no writable home, without waking any routines.
    if let Some(Command::Agents {
        command: Some(AgentsCommand::Catalog { query }),
        ..
    }) = &cli.command
    {
        ensure!(cli.worktree.is_none(), "--worktree starts a conversation");
        let mut rows = crate::harness::detect::catalog();
        if let Some(query) = query {
            rows.retain(|entry| entry.matches(query));
        }
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&rows)?);
        } else {
            for row in rows {
                let launch = row.launch();
                let source = if row.setup.is_some() {
                    "setup required".to_owned()
                } else if row.registry_ids.is_empty() {
                    "local only".to_owned()
                } else {
                    row.registry_ids.join(", ")
                };
                println!(
                    "{:<22} {:<3} {:<44} {:<25} {}",
                    row.id,
                    row.acp_version.label(),
                    launch,
                    source,
                    row.name
                );
                if let Some(setup) = row.setup {
                    println!("    {setup}\n    {}", row.docs);
                }
            }
        }
        return Ok(0);
    }
    let paths = Paths::resolve(cli.config, cli.data_dir)?;
    crate::setup::register_data(&paths.data);
    crate::notify::work::configure(&paths.config, &paths.data);
    match &cli.command {
        Some(Command::Roster(
            command
            @ (RosterCommand::Show | RosterCommand::Set { .. } | RosterCommand::Note { .. }),
        )) => {
            return catalog::roster(&paths, command, cli.json);
        }
        Some(Command::Profiles { command }) => {
            return catalog::run(&paths, true, command.as_ref(), cli.json);
        }
        Some(Command::Extensions { command }) => {
            return catalog::run(&paths, false, command.as_ref(), cli.json);
        }
        _ => {}
    }
    if let Some(Command::Config(command)) = &cli.command {
        match command {
            ConfigCommand::Path => println!("{}", paths.config.display()),
            ConfigCommand::Init => {
                ensure!(
                    !paths.config.exists(),
                    "config already exists: {}",
                    paths.config.display()
                );
                if let Some(parent) = paths.config.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&paths.config)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
                }
                file.write_all(toml::to_string_pretty(&Config::default())?.as_bytes())?;
                println!("Created {}", paths.config.display());
            }
            ConfigCommand::Show => {
                let mut config = Config::load(&paths.config)?;
                for agent in &mut config.agents {
                    for value in agent.env.values_mut() {
                        *value = "[redacted]".into();
                    }
                }
                for server in &mut config.mcp.servers {
                    for value in server.env.values_mut().chain(server.headers.values_mut()) {
                        *value = "[redacted]".into();
                    }
                }
                for profile in &mut config.profiles {
                    if !profile.system_prompt.is_empty() {
                        profile.system_prompt = "[redacted]".into();
                    }
                    for hook in &mut profile.hooks {
                        hook.command = "[redacted]".into();
                        hook.args.fill("[redacted]".into());
                    }
                }
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&config)?);
                } else {
                    println!("{}", toml::to_string_pretty(&config)?);
                }
            }
        }
        return Ok(0);
    }
    if let Some(Command::Policy(command)) = &cli.command {
        match command {
            PolicyCommand::Status => {
                let registry = Registry::load(&paths.data)?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&registry)?);
                } else {
                    for p in registry.policies {
                        println!("{}  v{}  updated {}", p.provider, p.version, p.updated_at);
                        for source in p.source {
                            println!("  {source}");
                        }
                    }
                }
            }
            PolicyCommand::Update { from, url, sha256 } => {
                let registry: Registry = if let Some(path) = from {
                    if path.is_dir() {
                        // Every policy in the directory, not three names: a provider Orochi
                        // ships nothing for has a policy file like any other.
                        let mut files: Vec<_> = std::fs::read_dir(path)?
                            .filter_map(|entry| Some(entry.ok()?.path()))
                            .filter(|p| p.extension().is_some_and(|e| e == "json"))
                            .collect();
                        files.sort();
                        ensure!(!files.is_empty(), "no policy files in {}", path.display());
                        let policies = files
                            .iter()
                            .map(|file| {
                                let bytes = std::fs::read(file)?;
                                ensure!(bytes.len() <= 1_048_576, "policy file too large");
                                serde_json::from_slice(&bytes)
                                    .with_context(|| format!("invalid policy: {}", file.display()))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        Registry {
                            schema_version: 1,
                            policies,
                        }
                    } else {
                        ensure!(path.metadata()?.len() <= 1_048_576, "policy file too large");
                        serde_json::from_slice(&std::fs::read(path)?)?
                    }
                } else if let Some(url) = url {
                    let url = reqwest::Url::parse(url)?;
                    ensure!(
                        url.scheme() == "https"
                            && url.username().is_empty()
                            && url.password().is_none(),
                        "policy URL must be HTTPS without credentials"
                    );
                    let expected = sha256
                        .as_deref()
                        .context("remote policy requires --sha256")?;
                    ensure!(
                        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
                        "invalid SHA-256 digest"
                    );
                    let client = reqwest::Client::builder()
                        .timeout(Duration::from_secs(20))
                        .redirect(reqwest::redirect::Policy::none())
                        .build()?;
                    let mut response = client.get(url).send().await?.error_for_status()?;
                    let mut bytes = Vec::new();
                    while let Some(chunk) = response.chunk().await? {
                        ensure!(
                            bytes.len() + chunk.len() <= 1_048_576,
                            "policy registry exceeds 1 MiB"
                        );
                        bytes.extend_from_slice(&chunk);
                    }
                    ensure!(
                        format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(expected),
                        "policy checksum mismatch; previous registry preserved"
                    );
                    serde_json::from_slice(&bytes)?
                } else {
                    Registry::bundled()?
                };
                registry.validate()?;
                registry.install(&paths.data)?;
                println!(
                    "Installed policy registry: {}",
                    paths.data.join("policies.json").display()
                );
            }
        }
        return Ok(0);
    }
    let root = cli
        .cwd
        .canonicalize()
        .context("--cwd must be an existing directory")?;
    ensure!(root.is_dir(), "--cwd must be a directory");
    let mut config = Config::load(&paths.config)?;
    crate::plugins::apply(&mut config, &paths.data);
    crate::resources::configure(&config);
    if cli.council {
        config.council.enabled = true;
        config.validate()?;
    }
    if cli.no_eval {
        config.evaluator.auto = false;
        config.evaluator.checks.clear();
    }
    if let Some(permission) = cli.permission {
        config.scheduler.permission = permission;
    }
    config.sandbox.force = cli.sandbox;
    config.discovery.offline = cli.offline;
    let sign_in = match &cli.command {
        Some(Command::Login {
            agents,
            list,
            all,
            pending_at,
        }) => {
            use crate::login::Selection;
            ensure!(
                cli.agent.is_none() || (!*all && agents.is_empty()),
                "choose agents after login or use --agent, not both"
            );
            let selected = if let Some(observed_at) = *pending_at {
                ensure!(
                    agents.len() == 1 && observed_at > 0,
                    "expected one pending agent"
                );
                Selection::PendingOne(crate::login::Notice {
                    agent: agents[0].clone(),
                    observed_at,
                })
            } else if *all {
                Selection::Installed
            } else if !agents.is_empty() {
                Selection::Named(agents.clone())
            } else if let Some(id) = &cli.agent {
                Selection::Named(vec![id.clone()])
            } else {
                Selection::Pending
            };
            Some((selected, *list))
        }
        Some(Command::Serve { login: true }) => Some((crate::login::Selection::Pending, false)),
        _ => None,
    };
    if let Some((selection, list)) = sign_in {
        let store = Store::open(&paths.data)?;
        if list || cli.dry_run || cli.json {
            let requests = crate::login::plan(&config, &store, &selection)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&requests)?);
            } else if requests.is_empty() {
                println!("No pending sign-ins.");
            } else {
                for request in requests {
                    println!(
                        "{} · {}",
                        request.agents.join(", "),
                        request
                            .command
                            .as_deref()
                            .unwrap_or("ask the agent via ACP")
                    );
                }
            }
        } else {
            crate::login::run(&config, &store, &selection).await?;
        }
        return Ok(0);
    }
    if let Some(Command::Init { host_only }) = cli.command {
        crate::sandbox::setup::run(&config.sandbox, &paths.data, host_only)?;
        return Ok(0);
    }
    if let Some(Command::Setup {
        check,
        install,
        sandbox,
    }) = cli.command
    {
        let status = if check {
            crate::setup::status(&config, &paths.config, &paths.data)
        } else {
            let dist = std::env::var("OROCHI_NODE_DIST")
                .unwrap_or_else(|_| crate::setup::NODE_DIST.to_owned());
            let lima = std::env::var("OROCHI_LIMA_RELEASES")
                .unwrap_or_else(|_| crate::setup::LIMA_RELEASES.to_owned());
            let gh = std::env::var("OROCHI_GH_RELEASES")
                .unwrap_or_else(|_| crate::setup::GH_RELEASES.to_owned());
            let servo = std::env::var("OROCHI_SERVO_RELEASES")
                .unwrap_or_else(|_| crate::setup::SERVO_RELEASES.to_owned());
            let plan = crate::setup::Plan { install, sandbox };
            let mut antigravity = crate::setup::AntigravitySource::default();
            if let Ok(releases) = std::env::var("OROCHI_ANTIGRAVITY_RELEASES") {
                antigravity.acp_releases = releases;
            }
            if let Ok(manifests) = std::env::var("OROCHI_ANTIGRAVITY_MANIFESTS") {
                antigravity.cli_manifests = manifests;
            }
            tokio::select! {
                status = crate::setup::run(&config, &paths.config, &paths.data, &plan, &dist, &lima, &gh, &servo, &antigravity) => status?,
                _ = tokio::signal::ctrl_c() => return Ok(130),
            }
        };
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&status)?);
        } else if check {
            print!("{}", crate::setup::describe(&status));
        }
        return Ok(0);
    }
    if let Some(Command::Resources { command }) = cli.command {
        if let Some(ResourcesCommand::Stop { id }) = command {
            crate::resources::stop(&config, &paths.data, &id)?;
            return Ok(0);
        }
        let held = crate::resources::read(&config, &paths.data);
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&held)?);
        } else {
            print!("{}", crate::resources::describe(&held));
        }
        return Ok(0);
    }
    if let Some(Command::Places { command }) = cli.command {
        return places(&mut config, &paths.config, &paths.data, command, cli.json);
    }
    if let Some(Command::Issues {
        number,
        state,
        limit,
        brief,
        comment,
    }) = cli.command
    {
        if let (Some(number), Some(body)) = (number, comment) {
            let repo = crate::github::repository(&root).context(
                "this folder's remote is not a GitHub repository, so it has no issues to comment on",
            )?;
            let made =
                crate::github::comment(&crate::github::gh(&paths.data)?, &repo, number, &body)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&made)?);
            } else {
                println!("commented on {}#{number}: {}", repo.slug(), made.url);
            }
            return Ok(0);
        }
        return issues(&root, &paths.data, number, &state, limit, brief, cli.json);
    }
    #[cfg(unix)]
    if let Some(Command::Simulator { command }) = cli.command {
        return simulator(&config, &paths.data, command, cli.json);
    }
    if let Some(Command::Decision(command)) = cli.command {
        return decision(&mut config, &paths.config, &paths.data, command, cli.json).await;
    }
    // The first conversation or task typed at a terminal asks which decision model to use;
    // nothing that runs unattended stops to ask, and keeps the keyword profile until then.
    if config.decision.backend.is_none()
        && !cli.json
        && !cli.dry_run
        && (matches!(cli.command, Some(Command::Chat))
            || (cli.command.is_none() && cli.task.is_some()))
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
    {
        tokio::select! {
            asked = crate::decision::choose::interactive(&mut config, &paths.config, &paths.data) => { asked?; }
            _ = tokio::signal::ctrl_c() => return Ok(130),
        }
    }
    if let Some(Command::Sandbox(command)) = cli.command {
        return sandbox(&config, &paths.data, &root, command).await;
    }
    let root = match cli.worktree.take() {
        Some(name) => {
            ensure!(
                cli.thread.is_none(),
                "--thread continues a conversation where it already works; --worktree starts one"
            );
            ensure!(
                matches!(
                    cli.command,
                    None | Some(Command::Chat)
                        | Some(Command::Threads {
                            command: Some(ThreadCommand::New),
                            ..
                        })
                ),
                "--worktree starts a conversation: `orochi`, `orochi chat`, a task, or `orochi threads new`"
            );
            ensure!(
                config.activity.enabled,
                "a worktree Orochi makes lasts as long as the threads working in it, and with activity.enabled = false no thread is recorded"
            );
            let main = crate::worktrees::main_checkout(&root)?;
            let name = if name.is_empty() {
                crate::worktrees::fresh_name(&main)
            } else {
                name
            };
            let inside = crate::worktrees::create(&root, &name, &config.workspaces.branch_prefix)?;
            eprintln!(
                "Working in {} on branch {}{name}",
                inside.display(),
                config.workspaces.branch_prefix
            );
            inside
        }
        None => root,
    };
    // Working in a thread worktree holds it, so it is not taken while this runs even before
    // a thread records it. Looking at threads or deleting them does not.
    let _worktree_held = match (&cli.command, crate::worktrees::owning(&root)) {
        (Some(Command::Threads { .. } | Command::Workspaces { .. }), _) | (_, None) => None,
        (_, Some(worktree)) => Some(crate::worktrees::hold(&worktree)?),
    };
    let store = Store::open(&paths.data)?;
    // Looking at the inventory cannot change the state of running agents.
    // Checks and installations still supervise the processes they start.
    #[cfg(unix)]
    let inventory_only = matches!(
        cli.command,
        Some(Command::Agents {
            command: Some(
                AgentsCommand::Detect { .. }
                    | AgentsCommand::Registry { .. }
                    | AgentsCommand::Show { .. }
            ),
            ..
        })
    );
    // Routines waiting with nobody keeping time for them (after a restart, say) are picked up
    // by whichever command runs first. Asking is a lookup and a lock; never fatal.
    if !cli.dry_run
        && !matches!(
            cli.command,
            Some(
                // Managing or checking an agent must not run unrelated queued work.
                Command::Agents {
                    command: Some(_),
                    ..
                } | Command::Keeper { .. }
                    | Command::Routines { .. }
                    | Command::Resident { .. }
                    | Command::Notices { .. }
                    | Command::Notify { .. }
            )
        )
    {
        let _ = crate::keeper::ensure(&config, &paths.config, &paths.data);
    }
    #[cfg(unix)]
    if !cli.offline && !inventory_only {
        let leases = paths.data.join("processes");
        crate::process::enable(std::env::current_exe()?, leases.clone())?;
        crate::leftovers::register(std::env::current_exe()?, &paths.data, &config.resources);
        if !cli.dry_run
            && !matches!(
                cli.command,
                Some(Command::Agents {
                    command: Some(_),
                    ..
                })
            )
        {
            crate::research::launch(&paths.config, &paths.data);
            crate::harness::detect::launch(&paths.config, &paths.data);
        }
        let reaped = crate::process::reap(&leases);
        if reaped > 0 {
            eprintln!(
                "Stopped {reaped} agent process(es) left running by an interrupted Orochi run"
            );
        }
    }
    // `--continue` picks up the conversation as well as the session: its turns belong in the
    // thread that already holds them.
    let mut continued_thread = None;
    if cli.continue_last && config.activity.enabled && !cli.dry_run {
        continued_thread =
            crate::activity::Activity::open(&paths.data, config.activity.retention_days)
                .and_then(|activity| activity.latest_thread(&store.repository_id(&root)?))
                .unwrap_or_default();
    }
    if cli.continue_last {
        let repo = store.repository_id(&root)?;
        match store.sessions(Some(&repo))?.into_iter().next() {
            Some(session) => cli.resume = Some(session.session_id),
            None if cli.task.is_none() => {
                eprintln!("No earlier conversation in this directory; starting a new one.")
            }
            None => bail!("--continue found no recorded session in this repository"),
        }
    }
    // `--thread` names the conversation outright, as a desktop window hands one to a terminal.
    // The thread knows its own folder, so running it anywhere else is refused rather than
    // carrying its turns on in the wrong tree.
    if let Some(id) = &cli.thread {
        ensure!(
            matches!(cli.command, Some(Command::Chat)),
            "--thread continues a conversation in `orochi chat`"
        );
        ensure!(
            config.activity.enabled,
            "activity.enabled is false, so no conversation is recorded"
        );
        let activity =
            crate::activity::Activity::open(&paths.data, config.activity.retention_days)?;
        let id = named(&activity, id)?;
        let (cwd, ..) = activity
            .thread_settings(&id)?
            .with_context(|| format!("no thread {id}"))?;
        let there = PathBuf::from(&cwd);
        ensure!(
            there.canonicalize().ok() == root.canonicalize().ok(),
            "thread {} works in {cwd}; run from there (or with -C)",
            &id[..8.min(id.len())]
        );
        continued_thread = Some(id);
    }
    let shared = config.scheduler.shared_workspace;
    let joins = matches!(
        cli.command,
        Some(
            Command::Chat
                | Command::Host { .. }
                | Command::Collaborate { .. }
                | Command::CollaborateResume { .. }
        )
    ) || (cli.command.is_none() && cli.task.is_some() && !cli.dry_run);
    // The room lives in the conversation store, so that store has to exist before anything
    // joins the room.
    if joins && config.activity.enabled {
        let _ = crate::activity::Activity::open(&paths.data, config.activity.retention_days)
            .map_err(|error| tracing::debug!(%error, "conversation store unavailable"));
    }
    // The browser's tools are offered to the sessions this process starts.
    #[cfg(unix)]
    if joins && config.browser.enabled {
        // No tools for a browser that is not there: an orochi-servo, or, where the settings
        // ask for Chrome (`chromium`, `auto`), a Chrome or Chromium on this machine or the one
        // `browser.chrome` names.
        use crate::config::BrowserEngine;
        let engine = config.browser.engine;
        let servo = engine != BrowserEngine::Chromium
            && crate::browser::engine::find_servo(&config.browser, &paths.data).is_some();
        let chrome = engine != BrowserEngine::Servo
            && crate::browser::find_chrome(&config.browser, &paths.data).is_ok();
        if servo || chrome {
            crate::browser::register(&paths.data, std::env::current_exe()?, &config.browser)?;
        } else {
            tracing::debug!("no browser for the agents (build orochi-servo with `mise run servo`)");
        }
    }
    // The iOS Simulator's tools, where this Mac has Xcode's simulator tools.
    #[cfg(unix)]
    if joins && config.simulator.enabled && crate::simulator::available(&config.simulator) {
        crate::simulator::register(&paths.data, std::env::current_exe()?, &config.simulator);
    }
    // The Android emulator's, where this machine has the Android SDK.
    #[cfg(unix)]
    if joins && config.android.enabled && crate::emulator::available(&config.android) {
        crate::emulator::register(&paths.data, std::env::current_exe()?, &config.android);
    }
    let _membership =
        if joins && config.mailbox.enabled && !matches!(cli.command, Some(Command::Host { .. })) {
            let membership = crate::mailbox::join(
                std::env::current_exe()?,
                &paths.data,
                &config.mailbox,
                &root,
                &store.salt()?,
                cli.peer_name.as_deref(),
            )?;
            if !matches!(cli.command, Some(Command::Chat))
                && let Some(name) = crate::mailbox::name_prefix()
            {
                eprintln!("Mailbox peer: {name}");
            }
            Some(membership)
        } else {
            None
        };
    match cli.command {
        Some(Command::Chat) => {
            console_available()?;
            ensure!(
                !cli.json && !cli.dry_run,
                "--json and --dry-run need a task"
            );
            check_overrides(&config, &cli.agent, &cli.model, &cli.reasoning)?;
            return crate::chat::run(
                &config,
                &paths.data,
                &store,
                &root,
                crate::chat::Options {
                    opening: None,
                    host: None,
                    overrides: Overrides {
                        agent: cli.agent,
                        model: cli.model,
                        reasoning: cli.reasoning,
                        mode: cli.mode,
                    },
                    resume: cli.resume,
                    config_path: Some(paths.config.clone()),
                    // The chat answers permission requests itself unless asked to stop and
                    // ask; Shift-Tab and /confirm change it while it runs.
                    permission: cli
                        .permission
                        .unwrap_or(config.scheduler.conversation_permission()),
                    thread: continued_thread,
                    level: cli.level,
                    request: None,
                },
            )
            .await;
        }
        Some(Command::Mcp { command }) => {
            let repository = store.repository_id(&root)?;
            let choices = crate::mcp::choices(&paths.data, &repository);
            let (inventory, notes) = crate::mcp::inventory(&config.mcp, &root, &choices);
            let vault = crate::mcp::oauth::Vault::new(&paths.data, &config.mcp);
            match command.unwrap_or(McpCommand::List) {
                McpCommand::List => {
                    let mut rows = Vec::new();
                    for (server, source) in &inventory {
                        rows.push((server, source, mcp_row(server, source, &vault).await));
                    }
                    if cli.json {
                        let rows: Vec<_> = rows
                            .iter()
                            .map(|(server, source, state)| {
                                let from = match source {
                                    crate::mcp::Source::Configured => "config".to_owned(),
                                    crate::mcp::Source::Plugin(plugin) => {
                                        format!("plugin:{plugin}")
                                    }
                                    crate::mcp::Source::Repository { .. } => ".mcp.json".to_owned(),
                                };
                                json!({"name": server.name, "from": from, "state": state})
                            })
                            .collect();
                        println!(
                            "{}",
                            serde_json::to_string_pretty(
                                &json!({"servers": rows, "notes": notes})
                            )?
                        );
                    } else {
                        if inventory.is_empty() {
                            println!("No MCP servers are configured for this directory.");
                        }
                        for (server, source, state) in &rows {
                            let from = match source {
                                crate::mcp::Source::Configured => String::new(),
                                crate::mcp::Source::Plugin(plugin) => format!(" (plugin {plugin})"),
                                crate::mcp::Source::Repository { .. } => " (.mcp.json)".to_owned(),
                            };
                            println!("{:<28} {state}", format!("{}{from}", server.name));
                        }
                        for note in notes {
                            println!("{note}");
                        }
                    }
                }
                McpCommand::Login { name, no_browser } => {
                    let (server, _) = inventory
                        .iter()
                        .find(|(s, _)| s.name == name)
                        .with_context(|| {
                            format!("no MCP server {name}; `orochi mcp` lists them")
                        })?;
                    let pending = crate::mcp::oauth::begin(server, &vault).await?;
                    if no_browser {
                        // The browser is on another machine, so nothing will reach this
                        // loopback socket; the address it ends up at comes back by hand.
                        println!("Open this to sign in to {name}:\n{}", pending.url());
                        print!("\nPaste the address the browser ended up at: ");
                        std::io::stdout().flush()?;
                        let mut pasted = String::new();
                        std::io::stdin().read_line(&mut pasted)?;
                        let code = pending.pasted(&pasted)?;
                        pending.redeem(code, &vault).await?;
                    } else {
                        println!(
                            "Opening the browser to sign in to {name}. If it did not open:\n{}",
                            pending.url()
                        );
                        pending.open_browser();
                        pending.finish(&vault).await?;
                    }
                    println!("Signed in to {name}.");
                }
                McpCommand::Logout { name } => match vault.forget(&name)? {
                    true => println!("Forgot the token for {name}."),
                    false => println!("Nothing stored for {name}."),
                },
                McpCommand::ResetProjectChoices => {
                    match crate::mcp::reset(&paths.data, &repository)? {
                        true => println!(
                            "Forgot every choice about this repository's .mcp.json servers; \
                             the next console session asks again."
                        ),
                        false => println!("Nothing was chosen about this repository's servers."),
                    }
                }
            }
            return Ok(0);
        }
        Some(Command::Peers { messages, say, to }) => {
            let mailbox = crate::mailbox::Mailbox::open(&paths.data, &config.mailbox)?;
            let channel = crate::mailbox::channel(&root, &store.salt()?);
            if let Some(text) = say {
                let sent = mailbox.speak(&channel, to.as_deref(), &text, None)?;
                println!(
                    "Left for {}; a working agent that takes messages mid-turn is handed it, any other sees it when it next reads its messages.",
                    sent.to
                );
                return Ok(0);
            }
            let peers = mailbox.peers(&channel)?;
            let history = if messages {
                mailbox.history(&channel, 50)?
            } else {
                vec![]
            };
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"peers": peers, "messages": history}))?
                );
            } else {
                if peers.is_empty() {
                    println!("No Orochi agents are running in this repository.");
                }
                for peer in &peers {
                    println!(
                        "{:<24} {:<28} {}",
                        peer.name,
                        peer.route.as_deref().unwrap_or("-"),
                        peer.worktree
                    );
                    if !peer.status.is_empty() {
                        println!("  {}", peer.status);
                    }
                }
                for message in &history {
                    println!(
                        "\n[{}] {} -> {}\n{}",
                        message.id, message.from, message.to, message.body
                    );
                }
            }
        }
        Some(Command::Status { discover }) => {
            let mut capabilities = std::collections::BTreeMap::new();
            let mut failures = Vec::new();
            if discover {
                let repo = store.repository_id(&root)?;
                let _lock = workspace_lock(&paths.data, &repo, shared)?;
                let (mut clients, discovered_failures) = tokio::select! {
                    result = scheduler::discover(&config, &root, &store, None, PermissionMode::Deny) => result?,
                    _ = tokio::signal::ctrl_c() => return Ok(130),
                };
                failures = discovered_failures;
                for client in &mut clients {
                    capabilities.insert(
                        client.config.id.clone(),
                        serde_json::to_value(&client.capabilities)?,
                    );
                    client.stop().await;
                }
            }
            let runtime = store.runtime()?;
            let time = now();
            let mut agents = inventory(&config, &paths.data);
            for agent in &mut agents {
                let id = agent["agent"].as_str().expect("inventory agent ID");
                let failure = failures.iter().find(|failure| failure.agent == id);
                let capability = capabilities.get(id);
                let account = runtime.get(&(id.into(), "*".into()));
                let status = agent["availability"]["status"]
                    .as_str()
                    .unwrap_or("unknown");
                let status = if matches!(status, "ready" | "adapter_required") {
                    if account.is_some_and(|state| !state.available(time)) {
                        "cooldown"
                    } else if failure.is_some() {
                        "connection_failed"
                    } else if capability.is_some() {
                        "connected"
                    } else {
                        status
                    }
                } else {
                    status
                };
                let status = status.to_owned();
                agent["discovery_checked"] = json!(discover && agent["enabled"] == true);
                agent["capabilities"] = capability.cloned().unwrap_or(serde_json::Value::Null);
                agent["connection_error"] = json!(failure.map(|failure| &failure.error));
                agent["runtime_status"] = json!(account.map(|state| state.effective_status(time)));
                agent["status"] = json!(status);
            }
            let states: Vec<_> = runtime.values().map(|s| json!({"agent":s.agent,"model":s.model,"status":s.effective_status(now()),"quota_estimate":s.quota_estimate,"reset_at":s.reset_at,"cooldown_until":s.cooldown_until,"consecutive_failures":s.consecutive_failures})).collect();
            let last = store
                .recent_runs(100)?
                .into_iter()
                .find(|r| r.purpose == "execution");
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"runtime":states,"last_run":last,"configured_agents":agents,"discovered":discover,"discovery_failures":failures})
                    )?
                );
            } else {
                println!("Agents");
                println!("{:<16} {:<12} {:<20} CLI", "AGENT", "PROVIDER", "STATUS");
                for agent in &agents {
                    let availability = &agent["availability"];
                    println!(
                        "{:<16} {:<12} {:<20} {}",
                        agent["agent"].as_str().unwrap_or(""),
                        agent["provider"].as_str().unwrap_or(""),
                        agent["status"].as_str().unwrap_or(""),
                        availability["native_cli"]
                            .as_str()
                            .or(availability["executable"].as_str())
                            .or(agent["command"].as_str())
                            .unwrap_or("")
                    );
                    if let Some(detail) = agent["connection_error"]
                        .as_str()
                        .or(availability["detail"].as_str())
                    {
                        println!("  {detail}");
                    }
                    if let Some(models) = agent["capabilities"]["models"].as_array() {
                        println!(
                            "  Models: {}",
                            models
                                .iter()
                                .filter_map(|model| model["model"].as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                    }
                }
                if !discover {
                    println!(
                        "\nready = local executable found; adapter_required = automatic setup pending."
                    );
                    println!(
                        "Authentication and connections are unchecked. Run `orochi status --discover` to verify and list models."
                    );
                }
                if !runtime.is_empty() {
                    println!("\nSaved runtime state");
                    println!("{:<16} {:<28} {:<14} QUOTA", "AGENT", "MODEL", "STATUS");
                }
                for s in runtime.values() {
                    println!(
                        "{:<16} {:<28} {:<14} {}",
                        s.agent,
                        s.model,
                        serde_json::to_value(s.effective_status(now()))?
                            .as_str()
                            .unwrap_or("unknown"),
                        s.quota_estimate
                            .map(|q| format!("{:.0}% remaining", q * 100.0))
                            .unwrap_or_else(|| "unknown".into())
                    );
                }
                if let Some(last) = last {
                    println!(
                        "\nLast route: {} / {} / {} ({:?})",
                        last.candidate.agent,
                        last.candidate.model,
                        last.candidate
                            .reasoning_level
                            .as_deref()
                            .unwrap_or("agent-default"),
                        last.outcome
                    );
                    for reason in last.candidate.reasons {
                        println!("  - {reason}");
                    }
                }
            }
        }
        Some(Command::Agents {
            command: Some(command),
            ..
        }) => {
            return agents_command(command, &config, &paths, &store, cli.json).await;
        }
        Some(Command::Agents {
            discover,
            command: None,
        }) => {
            if discover {
                let repo = store.repository_id(&root)?;
                let _lock = workspace_lock(&paths.data, &repo, shared)?;
                let (clients, failures) = tokio::select! {
                    result = scheduler::discover(&config, &root, &store, None, PermissionMode::Deny) => result?,
                    _ = tokio::signal::ctrl_c() => return Ok(130),
                };
                let values: Vec<_> = clients.iter().map(|c| json!({"agent":c.config.id,"provider":c.config.provider,"capabilities":c.capabilities})).collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"agents":values,"failures":failures,"inventory":inventory(&config, &paths.data)})
                    )?
                );
            } else if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&inventory(&config, &paths.data))?
                );
            } else {
                for agent in &config.agents {
                    let availability =
                        crate::discovery::inspect(agent, &config.discovery, &paths.data);
                    println!(
                        "{:<16} {:<18} {}",
                        agent.id,
                        availability.status,
                        availability
                            .native_cli
                            .as_deref()
                            .or(availability.executable.as_deref())
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| agent.command.clone())
                    );
                    if let Some(detail) = availability.detail {
                        println!("  {detail}");
                    }
                }
            }
        }
        Some(Command::Sessions { all }) => {
            let repo = store.repository_id(&root)?;
            let sessions = store.sessions(if all { None } else { Some(&repo) })?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&sessions)?);
            } else {
                for s in sessions {
                    println!(
                        "{}  {} / {}  {:?}",
                        s.session_id, s.agent, s.model, s.outcome
                    );
                }
            }
        }
        Some(Command::Routines { command }) => {
            return crate::routines::cli::run_routines(command, &config, &paths, cli.json);
        }
        Some(Command::Resident { command }) => {
            return crate::resident::cli::run_resident(command, &config, &paths, cli.json);
        }
        Some(Command::Notices { command, unread }) => {
            return crate::resident::cli::run_notices(command, unread, &config, &paths, cli.json);
        }
        Some(Command::Notify { command }) => {
            return crate::resident::cli::run_notify(command, &config, &paths, cli.json).await;
        }
        Some(Command::Keeper { command }) => {
            return crate::routines::cli::run_keeper(command, &paths, cli.json);
        }
        Some(Command::Workspaces { command }) => {
            let tools = crate::workspaces::Tools {
                gh: crate::discovery::find_in("gh", &crate::setup::search_path(Some(&paths.data))),
                branch_prefix: config.workspaces.branch_prefix.clone(),
            };
            match command {
                Some(WorkspacesCommand::Prune) => {
                    // Deleted threads first: what they left is removed whole, not kept as a
                    // patch for a conversation nobody can open again.
                    if config.activity.enabled
                        && let Ok(activity) = crate::activity::Activity::open(
                            &paths.data,
                            config.activity.retention_days,
                        )
                    {
                        let reclaimed =
                            crate::reclaim::reclaim(&config, &paths.data, &activity, true)?;
                        for line in reclaimed.lines() {
                            eprintln!("{line}");
                        }
                    }
                    let report = crate::workspaces::prune(&config.workspaces, &root, &tools)?;
                    // The conversations these belonged to are not known here; their rows are,
                    // by the worktree's path.
                    if config.activity.enabled
                        && let Ok(activity) = crate::activity::Activity::open(
                            &paths.data,
                            config.activity.retention_days,
                        )
                    {
                        for (dir, closed) in &report {
                            for item in closed {
                                let _ = activity.close_workspace_at(&dir.join(&item.name), item);
                            }
                        }
                    }
                    if cli.json {
                        let rows: Vec<serde_json::Value> = report
                            .iter()
                            .map(|(dir, closed)| {
                                serde_json::json!({"session": dir, "closed": closed})
                            })
                            .collect();
                        println!("{}", serde_json::to_string_pretty(&rows)?);
                    } else if report.is_empty() {
                        println!("Nothing to prune: no conversation left a worktree behind.");
                    } else {
                        for (dir, closed) in &report {
                            println!("{}", dir.display());
                            for item in closed {
                                println!("  {}", item.describe());
                            }
                        }
                    }
                }
                None => {
                    let mut rows = vec![];
                    for sessions in crate::workspaces::sessions_dirs(&config.workspaces, &root) {
                        let Ok(entries) = std::fs::read_dir(&sessions) else {
                            continue;
                        };
                        for entry in entries.filter_map(|e| e.ok()) {
                            let dir = entry.path();
                            let manifest = dir.join("workspaces.json");
                            let Ok(bytes) = std::fs::read(&manifest) else {
                                continue;
                            };
                            let Ok(state) =
                                serde_json::from_slice::<crate::workspaces::Workspaces>(&bytes)
                            else {
                                continue;
                            };
                            let live = matches!(crate::workspaces::hold(&dir), Ok(None));
                            let patches: Vec<String> = std::fs::read_dir(&dir)
                                .into_iter()
                                .flatten()
                                .filter_map(|e| e.ok())
                                .map(|e| e.path())
                                .filter(|p| p.extension().is_some_and(|x| x == "patch"))
                                .map(|p| p.display().to_string())
                                .collect();
                            rows.push(serde_json::json!({
                                "session": dir,
                                "live": live,
                                "worktrees": state.workspaces.iter().map(|w| serde_json::json!({"name": w.name, "root": w.root})).collect::<Vec<_>>(),
                                "patches": patches,
                            }));
                        }
                    }
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rows)?);
                    } else if rows.is_empty() {
                        println!(
                            "No conversation has opened a worktree under {}.",
                            root.display()
                        );
                    } else {
                        for row in &rows {
                            println!(
                                "{}  {}",
                                row["session"].as_str().unwrap_or(""),
                                if row["live"].as_bool().unwrap_or(false) {
                                    "(in use)"
                                } else {
                                    "(no process; `orochi workspaces prune` closes it)"
                                }
                            );
                            for w in row["worktrees"].as_array().into_iter().flatten() {
                                println!(
                                    "  {} · {}",
                                    w["name"].as_str().unwrap_or(""),
                                    w["root"].as_str().unwrap_or("")
                                );
                            }
                            for p in row["patches"].as_array().into_iter().flatten() {
                                println!("  patch · {}", p.as_str().unwrap_or(""));
                            }
                        }
                    }
                }
            }
        }
        Some(Command::Host { thread }) => {
            ensure!(
                config.activity.enabled,
                "activity.enabled is false, so there is no thread to host"
            );
            let (named, sandbox) = {
                let activity =
                    crate::activity::Activity::open(&paths.data, config.activity.retention_days)?;
                let named = activity
                    .resolve_thread(&thread)?
                    .with_context(|| format!("no thread {thread}"))?;
                let sandbox = activity.thread_sandbox(&named)?;
                (named, sandbox)
            };
            // Where this conversation was made to run, unless this run was told otherwise.
            if config.sandbox.force.is_none() {
                config.sandbox.force = sandbox.as_deref().and_then(crate::sandbox::Mode::parse);
            }
            // A gateway session's own servers, which only the gateway process was told of.
            crate::gateway::hosted::with_servers(&mut config, &paths.data, &named);
            return crate::chat::host::run(
                &config,
                &paths.config,
                &paths.data,
                &named,
                cli.peer_name.as_deref(),
            )
            .await;
        }
        Some(Command::Threads {
            command,
            all,
            limit,
        }) => {
            ensure!(
                config.activity.enabled,
                "activity.enabled is false, so no conversation is recorded"
            );
            let activity =
                crate::activity::Activity::open(&paths.data, config.activity.retention_days)?;
            match command {
                None => {
                    let projects = activity.sidebar(limit as usize, all)?;
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "projects": projects
                            }))?
                        );
                    } else {
                        for project in projects {
                            println!("{}  {}", project.name, project.root);
                            for thread in project.threads {
                                println!(
                                    "  {}  {}  {}  {}",
                                    thread_mark(thread.status),
                                    &thread.id[..8],
                                    thread.title,
                                    thread.status
                                );
                            }
                        }
                    }
                }
                Some(ThreadCommand::Show {
                    id,
                    member: Some(member),
                }) => {
                    let id = named(&activity, &id)?;
                    let lines = activity.member_thread(&id, &member)?;
                    ensure!(
                        !lines.is_empty(),
                        "no member named {member} in this conversation"
                    );
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&lines)?);
                    } else {
                        for line in lines {
                            let text = crate::context::bounded(&line.text.replace('\n', " "), 200);
                            println!("  {:<12} {:<7} {}", line.who, line.kind, text);
                        }
                    }
                    activity.see_mentions(&id)?;
                }
                Some(ThreadCommand::Media { id, save }) => {
                    let id = named(&activity, &id)?;
                    let rows = activity.media(&id)?;
                    if let Some(dir) = &save {
                        std::fs::create_dir_all(dir)?;
                        for (n, row) in rows.iter().filter(|r| r.kept).enumerate() {
                            let Some(from) = crate::media::file(&paths.data, &id, &row.sha) else {
                                continue;
                            };
                            // A name an agent chose is a label, never a path.
                            let label: String = std::path::Path::new(&row.name)
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let ext = from.extension().and_then(|e| e.to_str()).unwrap_or("bin");
                            let stem = std::path::Path::new(&label).file_stem().map_or_else(
                                || "media".into(),
                                |s| s.to_string_lossy().into_owned(),
                            );
                            let to = dir.join(format!("{:03}-{stem}.{ext}", n + 1));
                            std::fs::copy(&from, &to)?;
                            println!("{}", to.display());
                        }
                    } else if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rows)?);
                    } else {
                        for row in rows {
                            println!(
                                "{}  {:<5}  {:<16}  {:>8} B  {}{}",
                                &row.sha[..8],
                                row.kind,
                                row.mime,
                                row.bytes,
                                row.name,
                                if row.kept { "" } else { "  (no longer kept)" }
                            );
                        }
                    }
                }
                Some(ThreadCommand::Mentions) => {
                    let mentions = activity.mentions(None)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&mentions)?);
                    } else {
                        for mention in mentions {
                            println!(
                                "{}  {}  {}{}  {}",
                                &mention.thread_id[..8.min(mention.thread_id.len())],
                                mention.thread_title,
                                mention.who,
                                mention
                                    .member
                                    .as_ref()
                                    .map(|m| format!(" in {m}'s thread"))
                                    .unwrap_or_default(),
                                crate::context::bounded(&mention.text.replace('\n', " "), 160)
                            );
                        }
                    }
                }
                Some(ThreadCommand::Show { id, member: None }) => {
                    let id = named(&activity, &id)?;
                    let thread = activity
                        .thread(&id)?
                        .with_context(|| format!("no thread {id}"))?;
                    let members = activity.members(&id)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&thread)?);
                    } else {
                        println!("{}  ({})", thread.thread.title, thread.thread.status);
                        for member in &members {
                            println!(
                                "  thread {}  {}  {} replies{}{}",
                                member.name,
                                member.state,
                                member.replies,
                                member
                                    .needs
                                    .as_ref()
                                    .map(|n| format!("  · {n}"))
                                    .unwrap_or_default(),
                                member
                                    .doing
                                    .as_ref()
                                    .map(|d| format!("  · {}", d.lines().next().unwrap_or("")))
                                    .unwrap_or_default()
                            );
                        }
                        for seat in &thread.seats {
                            println!(
                                "  seat {} {}{}  {}",
                                seat.ordinal,
                                seat.role,
                                if seat.read_only { " (read-only)" } else { "" },
                                seat.model.as_deref().unwrap_or("choosing")
                            );
                            // The agents the seat's own CLI is running right now, under it.
                            for task in activity
                                .live_tasks()?
                                .iter()
                                .filter(|t| t.seat_id == seat.seat_id)
                            {
                                println!(
                                    "    sub-agent  {}  {} calls{}",
                                    task.title.as_deref().unwrap_or("Task"),
                                    task.calls,
                                    task.doing
                                        .as_ref()
                                        .map(|d| format!("  {d}"))
                                        .unwrap_or_default()
                                );
                            }
                        }
                        for item in &thread.items {
                            let text = item.text.lines().next().unwrap_or("");
                            println!("  {:<14} {}", item.kind, crate::context::bounded(text, 100));
                        }
                        for file in &thread.files {
                            println!("  {} +{} -{}", file.path, file.added, file.removed);
                        }
                    }
                    activity.see_mentions(&id)?;
                }
                Some(ThreadCommand::Team { id }) => {
                    let id = named(&activity, &id)?;
                    let team = activity.team(&id)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&team)?);
                    } else {
                        if let Some(plan) = &team.plan {
                            for (index, step) in
                                plan["plan"].as_array().into_iter().flatten().enumerate()
                            {
                                println!(
                                    "plan {}. [{}] {}",
                                    index + 1,
                                    plan["status"][index].as_str().unwrap_or("todo"),
                                    step.as_str().unwrap_or("")
                                );
                            }
                            if let Some(next) = plan["next_step"].as_str().filter(|n| !n.is_empty())
                            {
                                println!("next · {next}");
                            }
                        }
                        // The board's other tickets: the plan's steps are the lines above.
                        for ticket in team.board.tickets.iter().filter(|t| t.by != "lead") {
                            println!(
                                "board [{}] {}{}  {}{}",
                                ticket.status,
                                ticket.task.map(|n| format!("#{n} ")).unwrap_or_default(),
                                ticket.title,
                                ticket.by,
                                ticket
                                    .owner
                                    .as_ref()
                                    .map(|o| format!(" · {o}"))
                                    .unwrap_or_default(),
                            );
                        }
                        if let Some(group) = &team.development {
                            for row in group.lines() {
                                println!("{row}");
                            }
                        }
                        let chart = team.chart();
                        if team
                            .members
                            .iter()
                            .any(|m| m.manager.is_some() || m.org_role.is_some())
                        {
                            for line in &chart {
                                println!("{line}");
                            }
                        }
                        for workspace in &team.workspaces {
                            println!(
                                "{}  {}  {}  {}{}",
                                workspace.name,
                                workspace.title,
                                workspace.state,
                                workspace.root,
                                workspace
                                    .trial
                                    .as_ref()
                                    .map(|t| format!(
                                        "  trial {t} {}",
                                        workspace.trial_state.as_deref().unwrap_or("")
                                    ))
                                    .unwrap_or_default()
                            );
                        }
                        for merge in &team.merges {
                            println!(
                                "trial {}  {}  {}  {} files  {} overlap  {} conflicts{}",
                                merge.id,
                                merge.workspace,
                                merge.state,
                                merge.files.len(),
                                merge.overlap.len(),
                                merge.conflicts.len(),
                                merge
                                    .error
                                    .as_ref()
                                    .map(|e| format!("  {e}"))
                                    .unwrap_or_default()
                            );
                        }
                        if team.plan.is_none()
                            && team.workspaces.is_empty()
                            && team.merges.is_empty()
                        {
                            println!("No plan, worktrees or merge trials in this conversation");
                        }
                    }
                }
                Some(ThreadCommand::New) => {
                    let project = activity.project_for(&root, &store.salt()?)?;
                    let branch = crate::context::git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])
                        .map(|b| b.trim().to_owned())
                        .filter(|b| !b.is_empty() && b != "HEAD");
                    let id = activity.create_thread(
                        &project,
                        &root,
                        branch.as_deref(),
                        &store.repository_id(&root)?,
                        crate::activity::Origin::Desktop,
                        &Overrides {
                            agent: cli.agent.clone(),
                            model: cli.model.clone(),
                            reasoning: cli.reasoning.clone(),
                            mode: cli.mode.clone(),
                        },
                        // A thread is a console's, which starts on auto unless told to ask.
                        cli.permission
                            .unwrap_or(config.scheduler.conversation_permission())
                            .key(),
                    )?;
                    if let Some(mode) = cli.sandbox {
                        activity.set_thread_sandbox(&id, Some(mode.key()))?;
                    }
                    if cli.json {
                        println!("{}", json!({ "thread": id }));
                    } else {
                        println!("{id}");
                    }
                }
                Some(ThreadCommand::Send {
                    id,
                    text,
                    thread,
                    no_host,
                }) => {
                    let id = named(&activity, &id)?;
                    // A member's name in the text, or the thread it is sent in, makes it a
                    // note to that member rather than a message for the lead.
                    let names: Vec<String> = activity
                        .members(&id)?
                        .into_iter()
                        .map(|member| member.name)
                        .collect();
                    let mentioned = crate::mailbox::mentions_in(&text, &names)
                        .into_iter()
                        .find(|name| names.iter().any(|n| n == name));
                    // `--thread` writes in that member's thread; a mention alone is a post in
                    // the channel, which reaches the member without becoming its thread's.
                    let in_thread = match &thread {
                        Some(name) => Some(
                            names
                                .iter()
                                .find(|n| n.eq_ignore_ascii_case(name))
                                .cloned()
                                .with_context(|| {
                                    format!("no member named {name} in this conversation")
                                })?,
                        ),
                        None => None,
                    };
                    if let Some(member) = in_thread.clone().or(mentioned) {
                        let project = activity.thread_project(&id)?;
                        let mailbox = crate::mailbox::Mailbox::open(&paths.data, &config.mailbox)?;
                        let said = mailbox.speak_in(
                            &project,
                            None,
                            &text,
                            Some(&id),
                            in_thread.as_deref(),
                        )?;
                        if cli.json {
                            println!("{}", json!({ "member": member, "message": said.id }));
                        }
                    } else {
                        let turn = activity.queue_turn(&id, &text, &[], "auto", "desktop")?;
                        // A running host takes the message next; with none, this starts one,
                        // since nothing else will and the turn would sit queued.
                        let hosted = if no_host || crate::chat::host::running(&activity, &id)? {
                            false
                        } else {
                            let global = [
                                "--config".into(),
                                paths.config.as_os_str().to_owned(),
                                "--data-dir".into(),
                                paths.data.as_os_str().to_owned(),
                            ];
                            // Another client may have started one in the meantime; that is
                            // the host this message wanted, not a failure.
                            match crate::chat::host::spawn(
                                &std::env::current_exe()?,
                                &global,
                                &paths.data,
                                &id,
                            ) {
                                Ok(()) => true,
                                Err(_) if crate::chat::host::running(&activity, &id)? => false,
                                Err(error) => return Err(error),
                            }
                        };
                        if cli.json {
                            println!("{}", json!({ "turn": turn, "host_started": hosted }));
                        }
                    }
                }
                Some(ThreadCommand::Interrupt { id, team }) => {
                    if let Some(turn) = team {
                        let stopped = match activity.resolve_thread(&id)? {
                            Some(thread) => activity.stop_request(&thread, &turn)?,
                            None => false,
                        };
                        if cli.json {
                            println!("{}", json!({ "stopped": stopped }));
                        } else if !stopped {
                            println!("That turn is no longer running in this thread.");
                        }
                    } else {
                        let id = named(&activity, &id)?;
                        activity.control(&id, "interrupt", None)?;
                    }
                }
                Some(ThreadCommand::Level { id, level }) => {
                    let id = named(&activity, &id)?;
                    activity.set_level(&id, level)?;
                }
                Some(ThreadCommand::Stop { id }) => {
                    let id = named(&activity, &id)?;
                    activity.control(&id, "stop", None)?;
                }
                Some(ThreadCommand::Delete { id, all }) => {
                    if all {
                        for thread in activity.all_threads()? {
                            activity.delete_thread(&thread)?;
                        }
                    } else {
                        let id = named(&activity, &id)?;
                        ensure!(activity.delete_thread(&id)?, "no thread {id}");
                    }
                    // What the thread had on disk goes with it: its sandbox, its session
                    // directory, and a worktree no other thread works in.
                    let reclaimed = crate::reclaim::reclaim(&config, &paths.data, &activity, true)?;
                    for line in reclaimed.lines() {
                        eprintln!("{line}");
                    }
                }
            }
        }
        Some(Command::CollaborateResume { output, apply }) => {
            let report = crate::collaboration::resume(
                &config,
                &Registry::load(&paths.data)?,
                &store,
                &root,
                &output,
                apply,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(collaboration_code(&report));
        }
        Some(Command::Collaborate {
            task,
            plan,
            output,
            apply,
            dry_run,
        }) => {
            let policies = Registry::load(&paths.data)?;
            let plan = match plan {
                Some(path) => {
                    ensure!(
                        path.metadata()?.len() <= 1024 * 1024,
                        "collaboration plan exceeds 1 MiB"
                    );
                    serde_json::from_slice(&std::fs::read(path)?)?
                }
                None => {
                    let mut descriptor = crate::router::profiler::profile(&task, &root);
                    // A dry run never sends `session/prompt`, so it cannot ask the classifier
                    // either; the team it prints is the one the local profile alone derives.
                    if !dry_run {
                        crate::router::classifier::refine(
                            &config,
                            &policies,
                            &store,
                            &root,
                            &task,
                            &mut descriptor,
                            |progress| {
                                if let crate::acp::Progress::Note(note) = progress {
                                    eprintln!("{note}");
                                }
                            },
                        )
                        .await;
                    }
                    let plan = crate::collaboration::plan::derive_limit(
                        &descriptor,
                        &root,
                        config.org.max_members,
                    );
                    let plan = match crate::memory::Memory::open(store.data_dir(), &config.memory)
                        .filter(|_| config.memory.adjust_teams)
                        .and_then(|m| m.place(&store, &root).ok().map(|p| m.team_rates(&p)))
                    {
                        Some(rates) => {
                            let (plan, why) = crate::collaboration::plan::adjust(plan, &rates);
                            if let Some(why) = why {
                                eprintln!("Team adjusted from what ran here: {why}");
                            }
                            plan
                        }
                        None => plan,
                    };
                    eprintln!(
                        "Team: {} ({} / {}{})",
                        plan.summary(),
                        descriptor.task_type,
                        descriptor.complexity.key(),
                        if dry_run { ", local profile only" } else { "" }
                    );
                    plan
                }
            };
            if dry_run {
                // Printed as a plan file so it can be saved, edited and passed to `--plan`.
                plan.validate(&config)?;
                if let Some(waves) = plan.waves() {
                    eprintln!(
                        "Conservative order preview: {}",
                        crate::collaboration::graph::summary(&waves)
                    );
                }
                println!("{}", serde_json::to_string_pretty(&plan)?);
                return Ok(0);
            }
            let report = crate::collaboration::run(
                &config,
                &policies,
                &store,
                &root,
                &task,
                &plan,
                &output.expect("output is required without --dry-run"),
                apply,
                None,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(collaboration_code(&report));
        }
        Some(Command::Serve { .. }) => {
            crate::gateway::serve(config, paths.config.clone(), paths.data).await?;
        }
        Some(Command::QuotaIngest { agent }) => {
            use std::io::Read;
            ensure!(
                config.agents.iter().any(|a| a.id == agent
                    && a.enabled
                    && crate::harness::of(a)
                        .and_then(|harness| harness.quota.as_ref().map(|quota| quota.probe))
                        == Some(crate::config::QuotaProbeKind::ClaudeUsage)),
                "quota-ingest requires an enabled Claude Code agent"
            );
            let mut bytes = Vec::new();
            std::io::stdin().take(1_048_577).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 1_048_576, "quota payload exceeds 1 MiB");
            let value = serde_json::from_slice(&bytes).context("invalid statusline JSON")?;
            let time = now();
            let snapshot = crate::quota_sources::Snapshot {
                agent,
                source: "claude_statusline".into(),
                observed_at: time,
                valid_until: time.saturating_add(config.quota.max_age_secs),
                windows: crate::quota_sources::parse_claude_statusline(&value, time)?,
            };
            store.save_quota_snapshot(&snapshot)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&snapshot)?);
            }
        }
        Some(Command::Quota { refresh }) => {
            let probes = if refresh {
                crate::quota_sources::refresh(&config, &store).await?
            } else {
                vec![]
            };
            let snapshots: Vec<_> = store
                .quota_snapshots()?
                .into_iter()
                .map(|s| json!({"stale":s.valid_until <= now(), "snapshot":s}))
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"probes":probes,"snapshots":snapshots}))?
            );
        }
        Some(Command::Roster(command)) => {
            let policies = Registry::load(&paths.data)?;
            match command {
                RosterCommand::Research {
                    all,
                    show,
                    background,
                } => {
                    if !show {
                        let store = Store::open(&paths.data)?;
                        let ran = crate::research::run(&config, &policies, &store, all, |looked| {
                            if background {
                                return;
                            }
                            match &looked.result {
                                Ok(note) => {
                                    println!("{}/{}: {}", looked.agent, looked.model, note.line())
                                }
                                Err(error) => eprintln!(
                                    "{}/{}: not looked up: {error:#}",
                                    looked.agent, looked.model
                                ),
                            }
                        })
                        .await?;
                        if background {
                            return Ok(0);
                        }
                        match ran {
                            None => eprintln!("another Orochi is already looking models up"),
                            Some(done) if done.is_empty() => {
                                eprintln!("every current model has a note")
                            }
                            Some(_) => {}
                        }
                    }
                    let notes = crate::research::notes(&paths.data);
                    if cli.json || show {
                        println!("{}", serde_json::to_string_pretty(&notes)?);
                    }
                }
                RosterCommand::Show | RosterCommand::Set { .. } | RosterCommand::Note { .. } => {
                    unreachable!()
                }
                RosterCommand::Suggest { dry_run } => {
                    let suggestion = tokio::select! {
                        result = crate::roster::suggest(&config, &policies, &store, &root) => result?,
                        _ = tokio::signal::ctrl_c() => return Ok(130),
                    };
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&suggestion)?);
                    } else {
                        if let Some(why) = &suggestion.why {
                            println!("{why}");
                        }
                        for (agent, models) in &suggestion.roster {
                            println!("{agent}: {}", models.join(", "));
                        }
                        for preference in &suggestion.preferences {
                            println!("remember: {}", preference.text);
                        }
                    }
                    if dry_run {
                        return Ok(0);
                    }
                    let before = config.clone();
                    let memory = crate::memory::Memory::open(&paths.data, &config.memory);
                    let repository = match &memory {
                        Some(memory) => memory.place(&store, &root)?,
                        None => store.repository_id(&root)?,
                    };
                    let applied = crate::roster::apply(
                        &mut config,
                        &suggestion,
                        memory.as_ref().map(|m| (m, repository.as_str())),
                        now(),
                    )?;
                    if !applied.rosters.is_empty() {
                        crate::roster::save_changes(&paths.config, &before, &config)?;
                        if !cli.json {
                            println!("wrote {}", paths.config.display());
                        }
                    }
                    if !cli.json {
                        for text in &applied.remembered {
                            println!("remembered: {text}");
                        }
                        println!("adjust it with `orochi roster set <agent> <models...>`");
                    }
                }
            }
        }
        Some(Command::Memory {
            forget,
            add,
            repo,
            role,
            growth,
            history,
            restore,
            json,
        }) => {
            use crate::memory::{Memory, Scope};
            let memory = Memory::open(&paths.data, &config.memory)
                .context("memory is off (memory.enabled = false)")?;
            if let Some(id) = restore {
                println!("restored {}", memory.restore(&id)?);
                return Ok(0);
            }
            if history {
                let changes = memory.history(30);
                if changes.is_empty() {
                    println!("nothing changed yet");
                }
                for change in &changes {
                    println!("{}  {}  {}", change.id, change.at, change.file);
                }
                return Ok(0);
            }
            if growth {
                let entries = memory.growth(50);
                if json {
                    println!("{}", serde_json::to_string_pretty(&entries)?);
                } else if entries.is_empty() {
                    println!("nothing learned yet");
                }
                for entry in entries.iter().filter(|_| !json) {
                    let text = |key: &str| entry[key].as_str().unwrap_or("").to_owned();
                    let kind = ["learned", "withdrawn", "earned", "skill", "consolidated"]
                        .into_iter()
                        .find(|k| entry.get(*k).is_some());
                    if let Some(kind) = kind {
                        println!(
                            "{}  {} {kind}: {}",
                            entry["at"],
                            text("role"),
                            crate::memory::clean(&entry[kind].to_string().replace('"', ""), 400)
                        );
                    } else if entry.get("team").is_some() {
                        println!("{}  team {} {}", entry["at"], text("team"), text("outcome"));
                    } else {
                        println!(
                            "{}  {} {} ({} lessons used)",
                            entry["at"],
                            text("role"),
                            text("ended"),
                            entry["used"].as_u64().unwrap_or(0)
                        );
                    }
                }
                return Ok(0);
            }
            let memory = match &role {
                Some(role) => memory.member(role),
                None => memory,
            };
            let repository = memory.place(&store, &root)?;
            let time = now();
            if let Some(text) = add {
                let scope = if repo { Scope::Repo } else { Scope::User };
                let text = memory.add(scope, &repository, &text, time)?;
                println!("remembered: {text}");
                return Ok(0);
            }
            if let Some(id) = forget {
                let (scope, position) = crate::memory::position(&id)
                    .with_context(|| format!("invalid memory id {id}; use u1, r2, ..."))?;
                let text = memory
                    .forget(scope, &repository, position, time)?
                    .with_context(|| format!("no memory {id}"))?;
                println!("forgot: {text}");
                return Ok(0);
            }
            let listing: Vec<_> = [
                (Scope::User, "u", "user"),
                (Scope::Group, "g", "group"),
                (Scope::Repo, "r", "repository"),
            ]
            .into_iter()
            .filter(|(scope, _, _)| memory.path(*scope, &repository).is_some())
            .map(|(scope, prefix, name)| {
                    let items: Vec<_> = memory
                        .items(scope, &repository, time)
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            json!({"id": format!("{prefix}{}", index + 1), "text": item.text,
                                "yours": item.auto.is_none(),
                                "seen": item.auto.map(|s| s.count), "last": item.auto.map(|s| s.last)})
                        })
                        .collect();
                    json!({"scope": name, "path": memory.path(scope, &repository), "items": items})
                })
                .collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
            } else {
                for scope in &listing {
                    println!(
                        "{} ({})",
                        scope["scope"].as_str().unwrap_or(""),
                        scope["path"].as_str().unwrap_or("")
                    );
                    let items = scope["items"].as_array().cloned().unwrap_or_default();
                    if items.is_empty() {
                        println!("  nothing yet");
                    }
                    for item in items {
                        let origin = if item["yours"] == true {
                            "yours".to_owned()
                        } else {
                            format!("heard {}x", item["seen"])
                        };
                        println!(
                            "  {:<4} {}  ({origin})",
                            item["id"].as_str().unwrap_or(""),
                            crate::memory::clean(item["text"].as_str().unwrap_or(""), 400)
                        );
                    }
                }
                // The ways of working kept for this place: the role's own, written by its
                // members, or the ones Orochi wrote down for the lead.
                for skill in memory.skills(&repository, time) {
                    let (well, judged) = memory.skill_record(&repository, &skill);
                    println!(
                        "skill  {} [{}]  (used {judged}x, {well} went well)\n       {}",
                        skill.name,
                        skill.task_type,
                        skill.path.display()
                    );
                }
            }
        }
        Some(Command::Calibrate { limit }) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&crate::learning::calibrate(
                    &store.recent_runs(limit as usize)?
                ))?
            );
        }
        Some(Command::Benchmark {
            input,
            seed,
            failure_penalty,
        }) => {
            ensure!(
                input.metadata()?.len() <= 32 * 1024 * 1024,
                "benchmark input exceeds 32 MiB"
            );
            let dataset = serde_json::from_slice(&std::fs::read(input)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&crate::benchmark::replay(
                    dataset,
                    &config.learning,
                    config.scheduler.required_success,
                    seed,
                    failure_penalty
                )?)?
            );
        }
        Some(Command::BenchmarkTune {
            input,
            training_cases,
            seed,
            failure_penalty,
        }) => {
            ensure!(
                input.metadata()?.len() <= 32 * 1024 * 1024,
                "benchmark input exceeds 32 MiB"
            );
            let dataset = serde_json::from_slice(&std::fs::read(input)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&crate::benchmark::tune(
                    dataset,
                    &config.learning,
                    config.scheduler.required_success,
                    seed,
                    failure_penalty,
                    training_cases
                )?)?
            );
        }
        Some(Command::Runs { limit }) => {
            // A figure that covers one model request of the turn is said to be one beside it:
            // the number is what the agent reported and is never scaled into a guess.
            let known = crate::harness::known();
            let partial: Vec<&str> = config
                .agents
                .iter()
                .filter(|agent| known.covers(agent) == Some(crate::harness::Covers::Request))
                .map(|agent| agent.id.as_str())
                .collect();
            let mut runs = serde_json::to_value(store.recent_runs(limit as usize)?)?;
            for run in runs.as_array_mut().into_iter().flatten() {
                if run["candidate"]["agent"]
                    .as_str()
                    .is_some_and(|id| partial.contains(&id))
                    && !run["usage"].is_null()
                {
                    run["usage_covers"] = "request".into();
                }
            }
            println!("{}", serde_json::to_string_pretty(&runs)?);
        }
        Some(
            Command::Config(_)
            | Command::Profiles { .. }
            | Command::Extensions { .. }
            | Command::Policy(_)
            | Command::Sandbox(_)
            | Command::Init { .. }
            | Command::Login { .. }
            | Command::Setup { .. }
            | Command::Decision(_)
            | Command::Places { .. }
            | Command::Resources { .. }
            | Command::Issues { .. },
        ) => unreachable!(),
        #[cfg(unix)]
        Some(Command::Simulator { .. }) => unreachable!(),
        None => {
            let Some(task) = cli.task else {
                use clap::CommandFactory;
                Cli::command().print_help()?;
                println!();
                return Ok(0);
            };
            ensure!(
                !cli.json || cli.dry_run,
                "--json is supported with --dry-run and inspection commands"
            );
            check_overrides(&config, &cli.agent, &cli.model, &cli.reasoning)?;
            // The persistent level is carried on by the console's idle loop, so a one-shot run
            // at it is a console session of one request that ends when the work does.
            if cli.level.unwrap_or(config.scheduler.level) == crate::types::Level::Persistent
                && !cli.dry_run
            {
                return crate::chat::run(
                    &config,
                    &paths.data,
                    &store,
                    &root,
                    crate::chat::Options {
                        opening: None,
                        host: None,
                        overrides: Overrides {
                            agent: cli.agent,
                            model: cli.model,
                            reasoning: cli.reasoning,
                            mode: cli.mode,
                        },
                        resume: cli.resume,
                        config_path: Some(paths.config.clone()),
                        permission: cli
                            .permission
                            .unwrap_or(config.scheduler.conversation_permission()),
                        thread: None,
                        level: Some(crate::types::Level::Persistent),
                        request: Some(task),
                    },
                )
                .await;
            }
            let repo = store.repository_id(&root)?;
            let _lock = (!cli.offline)
                .then(|| workspace_lock(&paths.data, &repo, shared))
                .transpose()?;
            let policies = Registry::load(&paths.data)?;
            let overrides = Overrides {
                agent: cli.agent,
                model: cli.model,
                reasoning: cli.reasoning,
                mode: cli.mode,
            };
            let permission = cli
                .permission
                .unwrap_or(config.scheduler.conversation_permission());
            // A one-shot run is a thread of one turn, so it appears beside conversations in a
            // client rather than being invisible to it. A dry run decides nothing and records
            // nothing.
            let recorded = (config.activity.enabled && !cli.dry_run)
                .then(|| -> Result<_> {
                    let activity = crate::activity::share(crate::activity::Activity::open(
                        &paths.data,
                        config.activity.retention_days,
                    )?);
                    let (seat, host) = crate::activity::start_turn(
                        &activity,
                        &root,
                        &store.salt()?,
                        &repo,
                        crate::activity::Origin::Run,
                        &task,
                        &[],
                        &overrides,
                        permission.key(),
                        "implementer",
                    )?;
                    Ok((activity, seat, host))
                })
                .transpose()
                .unwrap_or_else(|error| {
                    tracing::debug!(%error, "run not recorded");
                    None
                });
            let cli_persist =
                cli.level.unwrap_or(config.scheduler.level) == crate::types::Level::Persistent;
            let code = scheduler::run(
                &config,
                &policies,
                &store,
                &root,
                RunOptions {
                    task,
                    descriptor: None,
                    routing_request: None,
                    difficulty: None,
                    overrides,
                    dry_run: cli.dry_run,
                    json: cli.json,
                    resume: cli.resume,
                    // The chat answers permission requests itself unless asked to stop and
                    // ask; Shift-Tab and /confirm change it while it runs.
                    permission,
                    interactive: false,
                    attachments: vec![],
                    peer: None,
                    verify: true,
                    read_only: cli.preview_read_only,
                    place: None,
                    seat: recorded.as_ref().map(|(_, seat, _)| seat.clone()),
                    answerer: crate::activity::recorder::Answerer::Local(permission),
                    background: false,
                    persist: cli_persist,
                    steering: None,
                    refit: false,
                },
            )
            .await;
            if let Some((activity, seat, host)) = &recorded {
                let state = match &code {
                    Ok(0) => crate::activity::TurnState::Completed,
                    Ok(130) => crate::activity::TurnState::Interrupted,
                    _ => crate::activity::TurnState::Failed,
                };
                if let Err(error) = activity
                    .lock()
                    .expect("activity store")
                    .end_turn(seat, host, state)
                {
                    tracing::debug!(%error, "turn not closed");
                }
            }
            return code;
        }
    }
    Ok(0)
}

/// The sidebar's status marks, as `docs/desktop-app-design.md` §6.2 lists them.
fn thread_mark(status: &str) -> &'static str {
    match status {
        "needs_you" => "!",
        "working" => "◉",
        "queued" => "⋯",
        "interrupted" => "⏸",
        "failed" => "×",
        "unread" => "●",
        _ => "○",
    }
}

/// Where one server stands. A repository server nobody has decided about is not asked — it is
/// not connected to until it is approved, in the words `claude mcp list` uses.
pub(crate) async fn mcp_row(
    server: &crate::config::McpServerConfig,
    source: &crate::mcp::Source,
    vault: &crate::mcp::oauth::Vault,
) -> String {
    use crate::mcp::{Approval, Source};
    match source {
        Source::Repository {
            approval: Approval::Pending,
            ..
        } => "⏸ Pending approval (run orochi to approve)".into(),
        Source::Repository {
            approval: Approval::Rejected,
            ..
        } => "✘ Rejected (orochi mcp reset-project-choices asks again)".into(),
        _ => mcp_state(&crate::mcp::oauth::state(server, vault).await),
    }
}

/// One phrase for where a server stands, the same words in the terminal and in `--json`.
pub(crate) fn mcp_state(state: &crate::mcp::oauth::State) -> String {
    use crate::mcp::oauth::State;
    match state {
        State::Stdio => "local command".into(),
        State::Configured => "signed in with a configured header".into(),
        State::SignedIn { expires_in: None } => "signed in".into(),
        State::SignedIn {
            expires_in: Some(seconds),
        } => format!("signed in, {} minutes left", (seconds / 60).max(0)),
        State::Stale => "sign in again (/mcp login)".into(),
        State::NeedsSignIn => "not signed in (/mcp login)".into(),
        State::Open => "no sign-in needed".into(),
        State::Unreachable(error) => format!("unreachable: {error}"),
    }
}

/// The console reads keys through termios (`chat/term.rs`), which is not ported. Opening one
/// where it cannot read is worse than not opening it: the window appears and swallows everything
/// typed into it, including the interrupt that would close it.
#[cfg(unix)]
fn console_available() -> Result<()> {
    Ok(())
}
#[cfg(not(unix))]
fn console_available() -> Result<()> {
    bail!(
        "the interactive console is available on Unix only. Give the task on the command line \
         (`orochi \"…\"`), or use the desktop window, which does not read the terminal."
    )
}

fn check_overrides(
    config: &Config,
    agent: &Option<String>,
    model: &Option<String>,
    reasoning: &Option<String>,
) -> Result<()> {
    if let Some(id) = agent {
        ensure!(
            config
                .agents
                .iter()
                .any(|a| &a.id == id && a.enabled && !a.routing_only),
            "unknown, disabled or routing-only agent: {id}"
        );
    }
    if model.as_deref() == Some("") || reasoning.as_deref() == Some("") {
        bail!("model/reasoning overrides must not be empty");
    }
    Ok(())
}

fn collaboration_code(report: &crate::collaboration::Report) -> u8 {
    if report.finished() {
        0
    } else if report.status == crate::collaboration::RunStatus::Cancelled {
        130
    } else {
        1
    }
}

fn inventory(config: &Config, data: &std::path::Path) -> Vec<serde_json::Value> {
    config.agents.iter().map(|a| {
        let availability = crate::discovery::inspect(a, &config.discovery, data);
        json!({"agent":a.id,"provider":a.provider,"command":a.command,"enabled":a.enabled,"routing_only":a.routing_only,"installed":availability.installed,"availability":availability,"browser":a.browser,"web":a.web,"image":a.image})
    }).collect()
}

/// `orochi agents check|show|registry|add|remove`: the harnesses Orochi manages, as files.
async fn agents_command(
    command: AgentsCommand,
    config: &Config,
    paths: &Paths,
    store: &Store,
    as_json: bool,
) -> Result<u8> {
    use crate::harness::{self, registry};
    let data = &paths.data;
    let record_check = |reports: &[harness::check::Report]| -> Result<u8> {
        for report in reports.iter().filter(|row| row.needs_login()) {
            store.request_login(&report.agent)?;
        }
        Ok(u8::from(
            reports
                .iter()
                .any(|r| r.failed.is_some() || r.needs_login()),
        ))
    };
    match command {
        AgentsCommand::Check { agents, prompt } => {
            for id in &agents {
                ensure!(
                    config.agents.iter().any(|a| &a.id == id),
                    "no such agent: {id}"
                );
            }
            let reports = tokio::select! {
                reports = harness::check::run(config, data, &agents, prompt) => reports,
                _ = tokio::signal::ctrl_c() => return Ok(130),
            };
            if as_json {
                println!("{}", serde_json::to_string_pretty(&reports)?);
            } else if reports.is_empty() {
                println!("No agent is installed to ask. `orochi setup` puts them in.");
            } else {
                for report in &reports {
                    println!("{}", harness::check::render(report));
                }
            }
            record_check(&reports)
        }
        AgentsCommand::Show { id: None } => {
            let known = harness::known();
            if as_json {
                println!("{}", serde_json::to_string_pretty(known.all())?);
                return Ok(0);
            }
            for harness in known.all() {
                let source = if harness::directory(data)
                    .join(format!("{}.toml", harness.id))
                    .is_file()
                {
                    "added"
                } else {
                    "built in"
                };
                println!(
                    "{:<20} {:<10} {:<10} {}",
                    harness.id,
                    harness.provider,
                    source,
                    harness.title()
                );
            }
            for (path, problem) in &known.problems {
                eprintln!("not read: {}: {problem}", path.display());
            }
            Ok(0)
        }
        AgentsCommand::Show { id: Some(id) } => {
            let harness = harness::known()
                .get(&id)
                .or_else(|| {
                    let agent = config.agents.iter().find(|a| a.id == id)?;
                    harness::of(agent)
                })
                .with_context(|| format!("no harness describes {id}"))?;
            let checked = harness::check::read(data, &id);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"harness": *harness, "checked": checked})
                    )?
                );
                return Ok(0);
            }
            print!("{}", toml::to_string_pretty(&*harness)?);
            match checked {
                Some(report) => println!(
                    "\n# Last checked (Orochi {}):\n{}",
                    report.orochi,
                    harness::check::render(&report)
                ),
                None => println!("\n# Not checked yet: `orochi agents check {id}`"),
            }
            Ok(0)
        }
        AgentsCommand::Catalog { .. } => {
            unreachable!("catalog is handled before loading user data")
        }
        AgentsCommand::Registry { query } => {
            let entries = registry::fetch().await?;
            let query = query.map(|q| q.to_lowercase());
            if as_json {
                let listed: Vec<serde_json::Value> = entries
                    .iter()
                    .filter(|e| {
                        query.as_ref().is_none_or(|q| {
                            e.id.contains(q.as_str()) || e.name.to_lowercase().contains(q.as_str())
                        })
                    })
                    .map(|entry| {
                        let (way, detail) = match entry.way() {
                            registry::Way::Npm => ("npm", None),
                            registry::Way::Archive => ("archive", None),
                            registry::Way::Python => ("python", None),
                            registry::Way::BuiltIn(here) => ("built_in", Some(here)),
                            registry::Way::ByHand(reason) => ("by_hand", Some(reason)),
                        };
                        json!({
                            "id": entry.id,
                            "name": crate::context::bounded(&entry.name, 80),
                            "version": entry.version,
                            "description": crate::context::bounded(&entry.description, 240),
                            "way": way,
                            "detail": detail,
                            "added": harness::directory(data)
                                .join(format!("{}.toml", entry.id))
                                .is_file(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&listed)?);
                return Ok(0);
            }
            for entry in entries.iter().filter(|e| {
                query.as_ref().is_none_or(|q| {
                    e.id.contains(q.as_str()) || e.name.to_lowercase().contains(q.as_str())
                })
            }) {
                let way = match entry.way() {
                    registry::Way::Npm => "npm".to_owned(),
                    registry::Way::Archive => "archive".to_owned(),
                    registry::Way::Python => "python (uv)".to_owned(),
                    registry::Way::BuiltIn(here) => format!("built in ({here})"),
                    registry::Way::ByHand(_) => "by hand".to_owned(),
                };
                println!(
                    "{:<22} {:<12} {:<20} {}",
                    entry.id,
                    entry.version,
                    way,
                    crate::context::bounded(&entry.name, 40)
                );
            }
            Ok(0)
        }
        AgentsCommand::Add {
            id,
            provider,
            no_install,
        } => {
            ensure!(
                harness::Set::read(data)
                    .get(registry::local_id(&id))
                    .is_none_or(|h| !h.registered),
                "a local ACP registration already uses this ID. Remove it before adding {id}"
            );
            let provider = provider
                .map(|name| {
                    crate::types::Provider::new(&name)
                        .with_context(|| format!("invalid provider name: {name}"))
                })
                .transpose()?;
            let entries = registry::fetch().await?;
            let entry = entries
                .iter()
                .find(|e| e.id == id)
                .with_context(|| format!("the ACP registry lists no agent named {id}"))?;
            let mut described = match entry.built_in() {
                Some(here) => {
                    let bundled = harness::Set::bundled()
                        .get(here)
                        .expect("a built-in harness");
                    ensure!(
                        !bundled.preset,
                        "{id} is built in as `{here}` and already configured"
                    );
                    registry::adopt(entry, &bundled)
                }
                None => {
                    ensure!(
                        !config.agents.iter().any(|a| a.id == id)
                            || harness::directory(data)
                                .join(format!("{id}.toml"))
                                .is_file(),
                        "an agent named {id} is already configured by hand"
                    );
                    registry::describe(entry, provider)?
                }
            };
            if entry.built_in().is_none()
                && let Some(adapter) = &described.adapter
                && let Some(package) = &adapter.npm
            {
                let bins = registry::npm_bins(package, &adapter.version, data).await?;
                described.command = entry.npm_command(&bins)?;
            }
            // Keep an incomplete download out of the roster. A failed
            // upgrade must leave the previous descriptor intact as well.
            harness::stage_install(&described)?;
            let config = Config::load(&paths.config)?;
            let agent = config.agents.iter().find(|a| a.id == described.id);
            let launch = match agent.filter(|_| !no_install) {
                Some(agent) => {
                    match crate::discovery::prepare(agent, &config.discovery, data).await {
                        Ok(launch) => Some(launch),
                        Err(error) => {
                            eprintln!("Not installed: {}", error.message);
                            return Ok(1);
                        }
                    }
                }
                None => None,
            };
            let path = harness::save(data, &described)?;
            if !as_json {
                println!("Wrote {}", path.display());
            }
            let Some(launch) = launch else {
                if as_json {
                    let state = if agent.is_none() {
                        "manual"
                    } else {
                        "configured"
                    };
                    println!("{}", json!({"id": described.id, "state": state}));
                } else if agent.is_none() {
                    println!(
                        "discovery.auto_add is off: add it yourself as\n\n[[agents]]\nid = \"{}\"\nprovider = \"{}\"\ncommand = \"{}\"\nargs = {:?}",
                        described.id, described.provider, described.command, described.args
                    );
                }
                return Ok(0);
            };
            if !as_json {
                println!("Installed {}", launch.command);
            }
            let reports = harness::check::run(&config, data, &[described.id.clone()], false).await;
            let exit = record_check(&reports)?;
            if as_json {
                let report = reports.first().context("missing ACP check result")?;
                let state = if report.needs_login() {
                    "needs_login"
                } else if report.failed.is_some() {
                    "check_failed"
                } else {
                    "ready"
                };
                println!(
                    "{}",
                    json!({"id": described.id, "state": state, "check": report})
                );
            } else {
                for report in &reports {
                    println!("\n{}", harness::check::render(report));
                }
            }
            Ok(exit)
        }
        AgentsCommand::Detect {
            background,
            offline,
        } => {
            if background {
                if config.discovery.detect && harness::detect::due(data) {
                    let _ = harness::detect::run(data).await;
                }
                return Ok(0);
            }
            let changes = if offline {
                harness::detect::local(data)?
            } else {
                harness::detect::run(data).await?
            };
            harness::load(data);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&changes)?);
                return Ok(0);
            }
            for id in &changes.found {
                println!("Found {id}: listed, and off until `orochi roster set {id}`");
            }
            for id in &changes.gone {
                println!("Gone {id}: its command is no longer on this machine");
            }
            if changes.found.is_empty() && changes.gone.is_empty() {
                if offline {
                    println!("No new ACP commands found on this machine.");
                } else {
                    println!(
                        "Nothing new: no other ACP agent the registry lists is installed here."
                    );
                }
            }
            Ok(0)
        }
        AgentsCommand::Register(request) => {
            let protocol = request.protocol;
            let report = tokio::select! {
                result = request.run(config, data) => result?,
                _ = tokio::signal::ctrl_c() => return Ok(130),
            };
            if report.needs_login() {
                store.request_login(&report.agent)?;
            }
            if as_json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Registered {} (ACP {}, disabled).",
                    report.agent,
                    protocol.label()
                );
                if report.needs_login() {
                    println!("Sign in using `orochi login {}`.", report.agent);
                }
                println!("Enable with `orochi roster set {}`.", report.agent);
            }
            Ok(0)
        }
        AgentsCommand::Remove { id } => {
            let installed = harness::Set::read(data).get(&id);
            if installed.as_ref().is_some_and(|h| h.registered) && paths.config.is_file() {
                // Enabling the preset writes it to the roster. Forget only
                // the entry bound to this descriptor, never an unrelated CLI.
                let saved: Config = toml::from_str(&std::fs::read_to_string(&paths.config)?)?;
                let matches = |a: &crate::config::AgentConfig| {
                    a.id == id && a.harness.as_deref() == Some(id.as_str())
                };
                if saved.agents.iter().any(matches) {
                    Config::edit(&paths.config, config, |config| {
                        config.agents.retain(|agent| !matches(agent));
                        Ok(())
                    })?;
                }
            }
            harness::remove(data, &id)?;
            if installed.as_ref().is_some_and(|h| h.registered) {
                store.signed_in(&id, crate::login::timestamp())?;
            }
            if installed.as_ref().is_some_and(|harness| harness.detected) {
                harness::detect::dismiss(data, &id)?;
            }
            // What Orochi installed for it goes with it; nothing it made is left behind.
            if let Some(harness) = installed
                && let Some(adapter) = &harness.adapter
            {
                let directory = data
                    .join("adapters")
                    .join(format!("{}-{}", harness.command, adapter.version));
                if directory.starts_with(data.join("adapters")) && directory.is_dir() {
                    std::fs::remove_dir_all(&directory)?;
                }
            }
            harness::load(data);
            println!("Removed {id}");
            Ok(0)
        }
    }
}

/// A yes from the terminal, or `--yes`; without a terminal, no.
fn confirmed(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("{question} Pass --yes to confirm without a terminal.");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

async fn sandbox(
    config: &Config,
    data: &std::path::Path,
    here: &std::path::Path,
    command: SandboxCommand,
) -> Result<u8> {
    use crate::sandbox::{self as sbx, Mode, ops};
    let sandbox = &config.sandbox;
    // Lima, the VM and the image come down the first time a sandbox is asked for, not at
    // first launch: most projects never need one.
    let on_demand = |mode: Mode| {
        let releases = std::env::var("OROCHI_LIMA_RELEASES")
            .unwrap_or_else(|_| crate::setup::LIMA_RELEASES.to_owned());
        async move {
            if !mode.sandboxed() {
                return Ok(());
            }
            let tier = if mode == Mode::Vm {
                Mode::Vm
            } else {
                Mode::Container
            };
            crate::setup::sandbox_on_demand(sandbox, data, tier, &releases).await
        }
    };
    let at = |path: Option<PathBuf>| -> Result<PathBuf> {
        match path {
            Some(path) => path
                .canonicalize()
                .with_context(|| format!("{} does not exist", path.display())),
            None => Ok(here.to_path_buf()),
        }
    };
    // The project a path lies in, so a subdirectory names its project.
    let project_root = |path: Option<PathBuf>| -> Result<PathBuf> {
        let path = at(path)?;
        Ok(sbx::State::load(data)?
            .project_for(&path)
            .map(|p| p.root.clone())
            .unwrap_or(path))
    };
    match command {
        SandboxCommand::Up => ops::up(sandbox, data)?,
        SandboxCommand::Down => ops::down(sandbox)?,
        SandboxCommand::HostScript => print!("{}", ops::HOST_SCRIPT),
        SandboxCommand::Image { vm } => {
            ops::build_image(sandbox, if vm { Mode::Vm } else { Mode::Container })?
        }
        SandboxCommand::Status => {
            if sandbox.client == crate::config::SandboxClient::Lima {
                let vm = ops::vm_status(sandbox).ok().flatten();
                println!(
                    "VM {}: {}",
                    sandbox.lima_instance,
                    match vm.as_deref() {
                        Some("Running") => match ops::idle_report(sandbox) {
                            Some(report) => format!("running · {report}"),
                            None => "running".into(),
                        },
                        Some(_) => "stopped (starts when needed)".into(),
                        None => "not created (`orochi sandbox up`)".into(),
                    }
                );
            }
            let rows = ops::statuses(sandbox, data)?;
            let state = sbx::State::load(data)?;
            if rows.is_empty() {
                println!("No sandboxes. `orochi sandbox create` makes one for this directory.");
            }
            for (project, status, address) in rows {
                let focus = state
                    .focus
                    .as_ref()
                    .filter(|f| f.name == project.name)
                    .map(|f| {
                        format!(
                            "  focus {}",
                            f.ports
                                .iter()
                                .map(u16::to_string)
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    })
                    .unwrap_or_default();
                println!(
                    "{:<20} {:<9} {:<9} {:<7} {:<15} {}  {}{focus}",
                    project.name,
                    project.mode.key(),
                    project.tier.key(),
                    status,
                    address.unwrap_or_else(|| "-".into()),
                    ops::url(sandbox, &project.name, None),
                    project.root.display(),
                );
            }
        }
        SandboxCommand::Create {
            path,
            mode,
            no_docker,
            ports,
        } => {
            let root = at(path)?;
            on_demand(mode).await?;
            let project = ops::create(
                sandbox,
                data,
                &root,
                ops::Create {
                    mode,
                    docker: !no_docker && sandbox.default_docker,
                    shadow: sandbox.shadow.clone(),
                    ports,
                },
            )?;
            let what = if project.mode == Mode::Runner {
                "agents run on this machine and run the project there (runner)".to_owned()
            } else {
                format!(
                    "agents and checks now run inside it ({})",
                    project.mode.key()
                )
            };
            println!(
                "Sandbox {} ready for {}: {what}. Its services open at {}.",
                project.name,
                project.root.display(),
                ops::url(sandbox, &project.name, None)
            );
        }
        SandboxCommand::Mode { mode, path, yes } => {
            let root = project_root(path)?;
            let state = sbx::State::load(data)?;
            if let Some(current) = state.exact(&root)
                && mode.agent_inside()
                && mode != current.tier
                && !confirmed(
                    &format!(
                        "{} is a {}; making it a {} recreates it and drops its Docker data.",
                        current.name,
                        current.tier.key(),
                        mode.key()
                    ),
                    yes,
                )?
            {
                return Ok(1);
            }
            on_demand(mode).await?;
            let project = ops::set_mode(sandbox, data, &root, mode)?;
            println!(
                "{}: agents now run {}",
                project.root.display(),
                match mode {
                    Mode::Host => "on this machine".to_owned(),
                    Mode::Runner => format!(
                        "on this machine, running the project in sandbox {}",
                        project.name
                    ),
                    _ => format!("in sandbox {} ({})", project.name, mode.key()),
                }
            );
        }
        SandboxCommand::Exec { command } => {
            let placement = sbx::placement(data, here, None)?
                .with_context(|| format!("{} runs on this machine; no sandbox", here.display()))?;
            placement.ready(sandbox, data)?;
            let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
            let args =
                placement.exec_args(sandbox, here, &[], &command[0], &command[1..], terminal);
            let status = sbx::Incus::new(sandbox).command(&args)?.status()?;
            return Ok(status.code().unwrap_or(1).clamp(0, 255) as u8);
        }
        SandboxCommand::Enter { path } => {
            let root = at(path)?;
            let placement = sbx::placement(data, &root, None)?.with_context(|| {
                format!(
                    "{} runs on this machine; no sandbox to enter",
                    root.display()
                )
            })?;
            placement.ready(sandbox, data)?;
            let args = placement.exec_args(sandbox, &root, &[], "bash", &["-l".into()], true);
            let incus = sbx::Incus::new(sandbox);
            return Ok(if incus.attached(&args)? { 0 } else { 1 });
        }
        SandboxCommand::Focus { path, watch } => {
            let root = at(path)?;
            loop {
                let focused = ops::focus(sandbox, data, &root)?;
                for port in &focused.added {
                    println!("http://127.0.0.1:{port}");
                }
                for port in &focused.taken {
                    eprintln!("127.0.0.1:{port} is already in use on this machine; left alone");
                }
                if !watch {
                    if focused.added.is_empty() && focused.kept.is_empty() {
                        println!(
                            "Nothing is listening inside yet; `--watch` follows ports as they open."
                        );
                    }
                    break;
                }
                let since = crate::interrupt::mark();
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = since.wait() => break,
                }
            }
        }
        SandboxCommand::Unfocus => match ops::unfocus(sandbox, data)? {
            Some(name) => println!("{name}: ports removed from 127.0.0.1"),
            None => println!("No project is focused."),
        },
        SandboxCommand::Snapshot { path, name } => {
            let root = project_root(path)?;
            println!("{}", ops::snapshot(sandbox, data, &root, name)?);
        }
        SandboxCommand::Restore { name, path } => {
            let root = project_root(path)?;
            ops::restore(sandbox, data, &root, &name)?;
            println!("Restored {name}; the project's files were not touched.");
        }
        SandboxCommand::Reset { path, yes } => {
            let root = project_root(path)?;
            if !confirmed(
                "Recreate this sandbox from the current image? Its Docker data is dropped; the project's files are kept.",
                yes,
            )? {
                return Ok(1);
            }
            let project = ops::reset(sandbox, data, &root, None)?;
            println!("Sandbox {} recreated.", project.name);
        }
        SandboxCommand::Rm { path, yes } => {
            let root = project_root(path)?;
            if !confirmed(
                "Delete this sandbox and its Docker data? The project's files are kept.",
                yes,
            )? {
                return Ok(1);
            }
            let project = ops::remove(sandbox, data, &root)?;
            println!(
                "Sandbox {} deleted; {} now runs on this machine.",
                project.name,
                root.display()
            );
        }
        SandboxCommand::Gc => {
            let stopped = ops::gc(sandbox, data)?;
            if stopped.is_empty() {
                println!("Nothing idle to stop.");
            }
            for name in stopped {
                println!("stopped {name}");
            }
        }
        SandboxCommand::Auth => {
            use sbx::auth::Source;
            for agent in config
                .agents
                .iter()
                .filter(|a| a.enabled && !a.routing_only)
            {
                let report = sbx::auth::report(agent, data, &config.mcp)?;
                let mut parts: Vec<String> =
                    report.files.iter().map(|f| format!("~/{f}")).collect();
                parts.extend(report.variables.iter().map(|(name, source)| {
                    format!(
                        "{name} ({})",
                        match source {
                            Source::Secret => "orochi sandbox secret",
                            Source::Config => "config",
                            Source::Environment => "this shell",
                        }
                    )
                }));
                let what = if parts.is_empty() {
                    "nothing to carry".to_owned()
                } else {
                    parts.join(", ")
                };
                println!("{:<12} {what}", report.agent);
                if (report.missing || parts.is_empty())
                    && let Some(hint) = report.hint
                {
                    println!("{:<12} → {hint}", "");
                }
            }
            if !sandbox.host_ports.is_empty() {
                println!(
                    "localhost inside reaches this machine on {}",
                    sandbox
                        .host_ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
        SandboxCommand::Login { agent } => {
            let agent = config
                .agents
                .iter()
                .find(|a| a.id == agent)
                .with_context(|| format!("no agent {agent}"))?;
            println!("{}", sbx::auth::login(agent, data, &config.mcp)?);
        }
        SandboxCommand::Secret(command) => {
            let secrets = sbx::auth::Secrets::open(data, &config.mcp);
            match command {
                SecretCommand::Set { name } => {
                    sbx::auth::Secrets::validate_name(&name)?;
                    let value = sbx::auth::read_hidden(&format!("{name} (not shown): "))?;
                    secrets.set(&name, &value)?;
                    println!("{name} stored; agents in sandboxes that read it get it.");
                }
                SecretCommand::Rm { name } => {
                    if secrets.forget(&name)? {
                        println!("{name} removed");
                    } else {
                        println!("{name} was not stored");
                    }
                }
                SecretCommand::List => {
                    for name in secrets.names() {
                        println!("{name}");
                    }
                }
            }
        }
        SandboxCommand::Ports { path } => {
            let root = at(path)?;
            let state = sbx::State::load(data)?;
            let project = state
                .project_for(&root)
                .filter(|p| p.mode.sandboxed())
                .with_context(|| format!("{} runs on this machine; no sandbox", root.display()))?;
            let focused = state
                .focus
                .as_ref()
                .filter(|f| f.name == project.name)
                .map(|f| f.ports.clone())
                .unwrap_or_default();
            let ports = ops::listening(sandbox, &project.name)?;
            if ports.is_empty() {
                println!("Nothing is listening in {} yet.", project.name);
            }
            for port in ports {
                let here = if focused.contains(&port) {
                    format!("  127.0.0.1:{port}")
                } else {
                    String::new()
                };
                println!(
                    "{port:<6} {}{here}",
                    ops::url(sandbox, &project.name, Some(port))
                );
            }
        }
    }
    Ok(0)
}

async fn decision(
    config: &mut Config,
    path: &std::path::Path,
    data: &std::path::Path,
    command: DecisionCommand,
    json: bool,
) -> Result<u8> {
    use crate::config::DecisionBackend;
    use crate::decision::{choose, key, local};
    match command {
        DecisionCommand::Status => {
            let status = crate::decision::status(&config.decision, data);
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
                return Ok(0);
            }
            let backend = match status.backend {
                None => "not chosen yet",
                Some(DecisionBackend::Local) => "local",
                Some(DecisionBackend::Cloud) => "cloud",
                Some(DecisionBackend::Off) => "off (keyword profile only)",
            };
            println!("backend      {backend}");
            println!("model        {}", status.model);
            if let Some(endpoint) = &status.endpoint {
                println!("endpoint     {endpoint}");
            }
            println!(
                "downloaded   {}",
                if status.installed { "yes" } else { "no" }
            );
            println!(
                "server       {}",
                status
                    .running
                    .map(|p| format!("up on 127.0.0.1:{p}"))
                    .unwrap_or_else(|| "not running".into())
            );
            for p in &status.providers {
                println!(
                    "key          {:<11} {}",
                    p.name,
                    if status.keys.get(p.name).copied().unwrap_or(false) {
                        "set"
                    } else {
                        "none"
                    }
                );
            }
            match status.recommendation.backend {
                Some(_) => println!(
                    "recommended  {} on this machine ({})",
                    status.recommendation.model, status.recommendation.reason
                ),
                None => println!(
                    "recommended  none ({} cannot run here: {})",
                    status.recommendation.model, status.recommendation.reason
                ),
            }
            println!();
            for m in crate::decision::MODELS {
                let mut places = vec![];
                if let Some(g) = m.gguf {
                    places.push(format!("this machine ({:.2} GB)", g.bytes as f64 / 1e9));
                }
                if let Some(c) = m.cloud {
                    places.push(c.provider.to_owned());
                }
                println!("  {:<18} {} · {}", m.name, places.join(", "), m.summary);
            }
        }
        DecisionCommand::Setup => {
            ensure!(
                std::io::stdin().is_terminal(),
                "`orochi decision setup` asks at a terminal; use `orochi decision use`"
            );
            tokio::select! {
                asked = choose::interactive(config, path, data) => { asked?; }
                _ = tokio::signal::ctrl_c() => return Ok(130),
            }
        }
        DecisionCommand::Use { backend, model } => {
            let backend = match backend.as_str() {
                "local" => DecisionBackend::Local,
                "cloud" => DecisionBackend::Cloud,
                _ => DecisionBackend::Off,
            };
            let name = model.unwrap_or_else(|| config.decision.model.clone());
            let sources = choose::Sources::from_env();
            tokio::select! {
                adopted = choose::adopt(config, path, data, backend, &name, None, &sources) => adopted?,
                _ = tokio::signal::ctrl_c() => return Ok(130),
            }
            println!(
                "decision model: {name} ({})",
                match backend {
                    DecisionBackend::Local => "local",
                    DecisionBackend::Cloud => "cloud",
                    DecisionBackend::Off => "off",
                }
            );
            println!("wrote {}", path.display());
        }
        DecisionCommand::Key { provider, forget } => {
            let label = crate::decision::provider(&provider)
                .map(|p| p.label)
                .with_context(|| {
                    format!(
                        "no such provider: {provider} (one of {})",
                        crate::decision::PROVIDERS
                            .iter()
                            .map(|p| p.name)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            if forget {
                let removed = key::forget(data, &config.decision, &provider)?;
                println!(
                    "{}",
                    if removed {
                        "forgot the key"
                    } else {
                        "no key was stored"
                    }
                );
                return Ok(0);
            }
            let Some(secret) = choose::secret(&format!("{label} API key: "))? else {
                bail!("no key given");
            };
            key::put(data, &config.decision, &provider, &secret)?;
            println!(
                "stored in {}",
                if config.decision.keychain && cfg!(target_os = "macos") {
                    "the keychain"
                } else {
                    "the data directory"
                }
            );
        }
        DecisionCommand::Stop => {
            println!(
                "{}",
                if local::stop(&local::home(data, &config.decision)) {
                    "stopped"
                } else {
                    "no server was running"
                }
            );
        }
    }
    Ok(0)
}

#[cfg(unix)]
fn simulator(
    config: &Config,
    data: &std::path::Path,
    command: Option<SimulatorCommand>,
    json: bool,
) -> Result<u8> {
    use crate::simulator;
    match command.unwrap_or(SimulatorCommand::Devices) {
        SimulatorCommand::Devices => {
            let devices = simulator::devices(&config.simulator)?;
            if json {
                println!("{}", serde_json::to_string(&devices)?);
            } else {
                for device in &devices {
                    println!("{}", device.line());
                }
            }
        }
        SimulatorCommand::Watch { device } => {
            let watch = simulator::watch(&config.simulator, data, device.as_deref())?;
            if json {
                println!("{}", serde_json::to_string(&watch)?);
            } else {
                println!("{} ({}): {}", watch.name, watch.runtime, watch.stream);
            }
        }
        SimulatorCommand::RepairInput { device } => {
            let name = simulator::repair_input(&config.simulator, data, device.as_deref())?;
            if json {
                println!("{}", serde_json::json!({"repaired": name}));
            } else {
                println!("Reconnected the touch input of {name}; its apps were restarted.");
            }
        }
    }
    Ok(0)
}

fn issues(
    root: &std::path::Path,
    data: &std::path::Path,
    number: Option<u64>,
    state: &str,
    limit: u32,
    brief: bool,
    json: bool,
) -> Result<u8> {
    use crate::github;
    let which = github::Which::parse(state)?;
    let repo = github::repository(root)
        .context("this folder's remote is not a GitHub repository, so it has no issues to read")?;
    let gh = github::gh(data)?;
    if let Some(number) = number {
        let issue = github::show(&gh, &repo, number)?;
        if json {
            println!("{}", serde_json::to_string_pretty(&issue)?);
        } else if brief {
            println!("{}", github::brief(&repo, &issue).trim_start());
        } else {
            let row = &issue.row;
            println!("#{} {} [{}]", row.number, row.title, row.state);
            println!("{} · @{} · {}", row.url, row.author, row.created_at);
            if !row.labels.is_empty() {
                let names: Vec<&str> = row.labels.iter().map(|l| l.name.as_str()).collect();
                println!("labels: {}", names.join(", "));
            }
            println!("\n{}", issue.body.trim());
            for comment in &issue.thread {
                println!(
                    "\n— @{} · {}\n{}",
                    comment.author,
                    comment.created_at,
                    comment.body.trim()
                );
            }
        }
        return Ok(0);
    }
    let listing = github::Listing {
        repository: repo.slug(),
        url: repo.url(),
        issues: github::list(&gh, &repo, which, limit)?,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&listing)?);
        return Ok(0);
    }
    println!("{} · {} {state}", listing.repository, listing.issues.len());
    for issue in &listing.issues {
        let labels: Vec<&str> = issue.labels.iter().map(|l| l.name.as_str()).collect();
        println!(
            "#{:<5} {}{}{}",
            issue.number,
            issue.title,
            if labels.is_empty() {
                String::new()
            } else {
                format!("  [{}]", labels.join(", "))
            },
            if issue.comments > 0 {
                format!("  ({} comments)", issue.comments)
            } else {
                String::new()
            },
        );
    }
    Ok(0)
}

fn places(
    config: &mut Config,
    path: &std::path::Path,
    data: &std::path::Path,
    command: Option<PlacesCommand>,
    json: bool,
) -> Result<u8> {
    use crate::places::{self, Which};
    match command {
        Some(PlacesCommand::Set {
            which,
            path: place,
            force,
        }) => {
            // A relative folder is taken from here; a template starting with a variable is not.
            let place = if place.starts_with('{') || std::path::Path::new(&place).is_absolute() {
                place
            } else {
                std::env::current_dir()?.join(place).display().to_string()
            };
            places::set(
                config,
                path,
                data,
                Which::parse(&which)?,
                Some(place),
                force,
            )?;
        }
        Some(PlacesCommand::Reset { which, force }) => {
            places::set(config, path, data, Which::parse(&which)?, None, force)?;
        }
        None => {}
    }
    let listed = places::read(config, data);
    if json {
        println!("{}", serde_json::to_string_pretty(&listed)?);
        return Ok(0);
    }
    for place in listed {
        let name = match place.which {
            Which::Worktrees => "worktrees",
            Which::Models => "models",
            Which::Vm => "vm",
        };
        let at = place
            .configured
            .clone()
            .unwrap_or_else(|| format!("{} (default)", place.default));
        let mut notes = vec![];
        if let Some(free) = place.free_gb {
            notes.push(format!("{free} GB free"));
        }
        if let Some(used) = place.used_bytes {
            notes.push(format!("{:.1} GB used", used as f64 / 1e9));
        }
        if let Some(vm) = &place.vm {
            notes.push(format!("VM {}", vm.to_lowercase()));
        }
        if !place.applies {
            notes.push("not used with this sandbox client".into());
        }
        println!(
            "{name:<10} {at}{}",
            if notes.is_empty() {
                String::new()
            } else {
                format!("  ({})", notes.join(", "))
            }
        );
    }
    Ok(0)
}
