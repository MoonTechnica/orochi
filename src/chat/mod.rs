//! Interactive conversation (`orochi` on a terminal, `orochi chat`). Each message re-enters the
//! scheduler; later messages continue the agent session the first one was routed to.
//!
//! The terminal UI follows Claude Code, and OpenHands CLI where Claude Code says nothing: the
//! input line, its attachments and a status row stay pinned at the bottom while the transcript
//! scrolls above them, messages typed during a turn queue up, tool rows are marked ✓/✗ in
//! place, Esc interrupts, and Shift-Tab cycles the approval mode the running agent actually
//! supports. Keys, the queue and questions behave as Claude Code documents them.
mod answer;
mod background;
// A collaboration's participants learn as a console's members do.
pub(crate) use background::{Learn, Went, reads_outside};
mod banner;
mod follow;
pub use follow::left_question;
mod hold;
pub mod host;
pub mod manager;
pub mod persist;
mod team_finish;
pub mod term;
mod ticket;
mod workflow;
use persist::{Persisting, Round};

use crate::{
    acp::{ExecutionEvent, FileDiff, Progress, ToolUpdate, allow_once_option},
    agents::ErrorKind,
    collaboration::{Part, Plan},
    config::{Config, PermissionMode},
    context::bounded,
    decision::{Candidate, Dispatch},
    policy::Registry,
    router::roles::Role,
    scheduler::{self, Continuation, RunOptions},
    storage::{Store, workspace_lock},
    types::{
        Attachment, Feedback, Level, Outcome, Overrides, Pace, Provider, SessionRecord,
        TaskDescriptor, Usage, now,
    },
};
use anyhow::Result;
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::IsTerminal,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use term::{Key, Keyboard, Prompt, Term, width_of};
use tokio::sync::mpsc;
use unicode_width::UnicodeWidthChar;
use workflow::{DESIGN, IMPLEMENT, Phase, REVIEW};

const USER_CHARS: usize = 8192;
const AGENT_CHARS: usize = 16384;
const TRANSCRIPT_BYTES: usize = 32768;
/// Messages kept for the end-of-session look back; the request itself keeps the newest part.
const SAID_MESSAGES: usize = 64;
const MAX_ATTACHMENT_BYTES: u64 = 8 * 1024 * 1024;

const PROMPT: &str = "> ";

/// Each account's part of the status row, and whether it needs attention.
type Accounts = Vec<(String, bool)>;

struct Command {
    name: &'static str,
    aliases: &'static [&'static str],
    usage: &'static str,
    about: &'static str,
    /// Runs even while an agent is working.
    anytime: bool,
}
const COMMANDS: [Command; 21] = [
    Command {
        name: "help",
        aliases: &[],
        usage: "",
        about: "Show commands and shortcuts",
        anytime: true,
    },
    Command {
        name: "login",
        aliases: &[],
        usage: "[agents… | --all]",
        about: "Sign in to pending accounts, named agents or all installed CLIs",
        anytime: false,
    },
    Command {
        name: "usage",
        aliases: &["quota"],
        usage: "",
        about: "Read again what each account has left (the ⟳ in the status row)",
        anytime: false,
    },
    Command {
        name: "new",
        aliases: &["clear"],
        usage: "",
        about: "Start a new conversation",
        anytime: false,
    },
    Command {
        name: "resume",
        aliases: &["history"],
        usage: "[n|id]",
        about: "List or reopen recent conversations in this directory",
        anytime: false,
    },
    Command {
        name: "team",
        aliases: &["collaborate"],
        usage: "<task>",
        about: "Force planning, task execution and review (Orochi decides on its own otherwise)",
        anytime: false,
    },
    Command {
        name: "solo",
        aliases: &[],
        usage: "<task>",
        about: "Force one agent to do the whole task in one turn",
        anytime: false,
    },
    Command {
        name: "level",
        aliases: &[],
        usage: "[light|standard|thorough|persistent]",
        about: "How far Orochi takes a request, up to keeping the team at it until it is done",
        anytime: false,
    },
    Command {
        name: "reroute",
        aliases: &[],
        usage: "",
        about: "Pick an agent again, keeping this conversation",
        anytime: false,
    },
    Command {
        name: "model",
        aliases: &[],
        usage: "[auto | agent[/model] [effort]]",
        about: "Pin the agent, model and effort for the next messages, or let Orochi choose",
        anytime: false,
    },
    Command {
        name: "confirm",
        aliases: &["permissions"],
        usage: "[ask|always|never]",
        about: "How permission requests are answered: auto, ask or never (Shift-Tab cycles)",
        anytime: true,
    },
    Command {
        name: "peers",
        aliases: &[],
        usage: "",
        about: "Show the other agents working in this repository",
        anytime: true,
    },
    Command {
        name: "status",
        aliases: &[],
        usage: "",
        about: "Show the agent, model and session in use",
        anytime: true,
    },
    Command {
        name: "workspaces",
        aliases: &[],
        usage: "",
        about: "Show the worktrees still open in this conversation, and the patches of closed ones",
        anytime: false,
    },
    Command {
        name: "work",
        aliases: &[],
        usage: "",
        about: "Show the lead's plan, its helpers, their worktrees and the merge trials",
        anytime: true,
    },
    Command {
        name: "thread",
        aliases: &[],
        usage: "<member>",
        about: "Print one member's thread: what it and the others said to each other, and its report",
        anytime: true,
    },
    Command {
        name: "worktrees",
        aliases: &[],
        usage: "[on|off]",
        about: "Whether writing helpers get a Git worktree of their own in this conversation",
        anytime: true,
    },
    Command {
        name: "memory",
        aliases: &[],
        usage: "[forget <id>]",
        about: "Show what Orochi remembers about you and this repository",
        anytime: true,
    },
    Command {
        name: "roster",
        aliases: &[],
        usage: "[set <agent> [models…|off] | note <agent> <model> [text] | suggest]",
        about: "Which of each agent's models may be used: show, set by hand, or have one proposed",
        anytime: false,
    },
    Command {
        name: "mcp",
        aliases: &[],
        usage: "[login <name>|logout <name>]",
        about: "Show the MCP servers agents are given here, and sign in to the remote ones",
        anytime: false,
    },
    Command {
        name: "exit",
        aliases: &["quit"],
        usage: "",
        about: "Quit",
        anytime: false,
    },
];
const SHORTCUTS: [(&str, &str); 10] = [
    ("Shift-Tab", "Cycle the approval mode"),
    ("Esc", "Stop the running turn; what is queued is sent next"),
    ("Esc Esc", "Clear what you typed (↑ brings it back)"),
    (
        "Enter",
        "Send; while the agent works, the message is queued",
    ),
    ("↑", "While messages are queued, take them back to edit"),
    ("Ctrl-C", "Stop the turn, or clear the input; twice quits"),
    ("Ctrl-D", "Delete forward; twice on an empty line quits"),
    ("\\ + Enter", "Continue the message on a new line"),
    ("/ then Tab", "List and complete commands"),
    ("@ then Tab", "Attach a file or image by path"),
];

pub struct Options {
    /// Apply to the first message and to every message routed again.
    pub overrides: Overrides,
    /// A host row already registered for this thread, so a second owner is refused before any
    /// work starts rather than after. `orochi host` takes it; a terminal registers its own.
    pub host: Option<String>,
    /// A recorded session the first message continues.
    pub resume: Option<String>,
    pub permission: PermissionMode,
    /// The configuration file `/roster set` writes; without one the roster is kept for this
    /// session only.
    pub config_path: Option<PathBuf>,
    /// A recorded conversation this session carries on, so its turns accumulate in the thread
    /// that already holds them instead of starting another.
    pub thread: Option<String>,
    /// How far each request is taken (`--level`); the config's `scheduler.level` without one.
    pub level: Option<Level>,
    /// The one request a one-shot run makes: sent as the only message, the session ending once
    /// it and everything it set going are done. It is how `orochi --level persistent "…"` gets
    /// the wake loop, which is the console's.
    pub request: Option<String>,
    /// What the agent is told with the first message, once: the conversation's folder changed.
    pub opening: Option<String>,
}

/// One queued user message.
#[derive(Clone)]
struct Message {
    text: String,
    checkpoint: Option<Box<hold::Checkpoint>>,
    attachments: Vec<Attachment>,
    /// The queued turn this message already is, when a client wrote it. `None` means the row
    /// is still to be written, which is what typing at a terminal does.
    queued: Option<String>,
    steering_offer: Option<u64>,
    /// A complete piped instruction waiting before this execution started. A capable
    /// adapter may take it, but otherwise it remains an independent, ordered turn.
    prequeued: bool,
    /// What the user asked for explicitly; otherwise Orochi decides.
    steps: Steps,
    /// Written by Orochi to hand team members' results back to the lead, not typed.
    from_helpers: bool,
    /// Which of Orochi's own turns it is: `background`, `merge` or `mail`.
    origin: Option<&'static str>,
}

#[derive(PartialEq, Clone, Copy)]
enum Steps {
    Auto,
    Team,
    Solo,
}

/// Every prompt Orochi writes is English, whatever the user writes in; without this the seats
/// answer in different languages.
const LANGUAGE: &str = "Language: write your answer, and every message you send to another agent, in the \
     language the user wrote the request in. This holds even when the repository, the code and these \
     instructions are in English — match the user, not the surroundings. It applies to a refusal and to \
     an explanation of why you stopped as much as to the work itself.";

/// What a key press asks the session to do.
enum Action {
    None,
    Send(Message),
    /// Esc: stops a running turn; at an idle prompt, twice clears the draft.
    Escape,
    /// Ctrl-C: stops a running turn; at an idle prompt, clears the input, then leaves.
    Interrupt,
    /// Ctrl-D on an empty line: leaves once pressed twice.
    Exit,
    /// Input ended.
    Quit,
    Cycle,
}

/// How long a second Esc or Ctrl-D still counts as the second press (Claude Code's 800 ms).
const AGAIN: Duration = Duration::from_millis(800);

/// Keys that act on their second press at an idle prompt, and when each was first pressed.
/// Any other key starts them over.
#[derive(Default)]
struct Twice {
    escape: Option<Instant>,
    interrupt: bool,
    exit: Option<Instant>,
}
impl Twice {
    fn again(first: &mut Option<Instant>) -> bool {
        match first.take() {
            Some(at) if at.elapsed() < AGAIN => true,
            _ => {
                *first = Some(Instant::now());
                false
            }
        }
    }
}

/// The approval mode: the agent's own session modes when it has them, else how Orochi answers
/// the agent's permission requests.
struct Approval {
    confirm: PermissionMode,
    /// The same, as the seats already running read it.
    standing: crate::acp::Standing,
    /// Changed in this session and not yet written to its thread.
    changed: bool,
    modes: Vec<String>,
    mode: Option<String>,
    /// The user picked a mode, so a finished turn must not replace it.
    chosen: bool,
    /// The agent and model the modes belong to; another model may not have them.
    route: Option<String>,
}
impl Approval {
    fn answer(&mut self, mode: PermissionMode) {
        self.confirm = mode;
        self.standing.set(mode);
        self.changed = true;
    }
    /// Writes a change where the conversation's next process reads it, and lets go of the
    /// requests that were waiting for an answer nobody is to be asked for any more.
    fn keep(&mut self, recorded: Option<&Recorded>) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        if let Some((recorded, thread)) = recorded.and_then(|r| Some((r, r.thread.as_deref()?))) {
            let store = recorded.store();
            let kept = store
                .set_permission(thread, self.confirm.key())
                .and_then(|()| match self.confirm {
                    PermissionMode::Allow => store.allow_open_requests(thread),
                    _ => Ok(()),
                });
            if let Err(error) = kept {
                tracing::warn!(%error, "approval not kept");
            }
        }
    }
    fn cycle(&mut self) {
        self.chosen = true;
        if self.modes.len() > 1 {
            let next = self
                .mode
                .as_ref()
                .and_then(|mode| self.modes.iter().position(|m| m == mode))
                .map_or(0, |index| (index + 1) % self.modes.len());
            self.mode = Some(self.modes[next].clone());
        } else {
            self.answer(match self.confirm {
                PermissionMode::Ask => PermissionMode::Allow,
                PermissionMode::Allow => PermissionMode::Deny,
                PermissionMode::Deny => PermissionMode::Ask,
            });
        }
    }
    fn label(&self) -> String {
        match &self.mode {
            Some(mode) => format!("{mode} mode"),
            None => format!("confirm {}", confirm_label(self.confirm)),
        }
    }
}

/// A turn's run and how it ended, until the user's next move labels it (or does not).
struct Awaiting {
    run: String,
    interrupted: bool,
}

/// Everything one chat session needs; the pinned input lives in `view.term`.
struct Session<'a> {
    // A helper keeps the settings it started with. A later turn may replace this
    // snapshot without retaining past settings for the lifetime of the host.
    config: Arc<Config>,
    data: &'a Path,
    store: &'a Store,
    root: &'a Path,
    workspace_id: String,
    options: Options,
    view: View,
    /// The lead's agent, left running after its turn for the next one (`scheduler::warm`).
    /// The store and the helpers as they were when the members were last listed.
    named: ((i64, u64), usize),
    warm: Option<scheduler::warm::Parked>,
    /// Whether there is a terminal to ask a question at. Without one every stdin line is a
    /// message, so a prompt would eat the next one.
    tty: bool,
    keyboard: Keyboard,
    queue: VecDeque<Message>,
    /// A request held because every agent is out of quota: when the first limit lifts (unix
    /// seconds) it goes back on the queue, unless the user sends something else first.
    waiting: Option<hold::Pending>,
    /// What the user asked this session, in memory only, for the one distillation at its end.
    /// Kept apart from `conversation`, which `/new` clears.
    said: VecDeque<String>,
    /// Turns whose real checks passed: what was asked and the closing report, for the one look
    /// at what is worth keeping as a skill. Memory only, like `said`.
    worked: VecDeque<(String, String, String, String)>,
    /// Roles of the helpers whose reports came back since a turn last passed its checks.
    hired: BTreeSet<String>,
    /// What each member's thread has held since this session began, for the status row.
    threads: BTreeMap<String, ThreadStat>,
    /// What the host's pane was saying before an agent mentioned the user: it waits on them
    /// until they next type.
    mentioned: Option<crate::pane::State>,
    /// Notes this console wrote for the person's own message, which it has already shown as
    /// what they typed: the room feed does not show them twice.
    echoed: BTreeSet<i64>,
    /// The last turn's run, waiting for the only verdict an unverified turn gets: what the user
    /// does next.
    awaiting: Option<Awaiting>,
    conversation: Conversation,
    feed: Option<Feed>,
    approval: Approval,
    twice: Twice,
    quit: bool,
    incomplete_request: bool,
    /// `/mcp`, kept for the loop to run once the key that typed it has been handled: it is the
    /// one command that needs the network and a browser, so it is not over when `dispatch` is.
    login: Option<String>,
    mcp: Option<String>,
    /// Remote MCP servers this session has already looked at for a sign-in: asked about once,
    /// whether the person signed in, stopped it, or it needs none.
    signins: BTreeSet<String>,
    /// The persistent level was Orochi's reading of one request, not the person's choice: the
    /// next thing they say is taken at the standard level again.
    carried: bool,
    /// Work Orochi Brain handed to this conversation may be waiting to be reported back: looked
    /// for once the conversation is at rest, which costs one read and then nothing.
    owed: bool,
    /// What `standing` last put in front of a resident's session, so it is said once.
    standing_told: Option<u64>,
    /// The last request was carried on that way, so "continue" carries it on again.
    carried_last: bool,
    /// `/roster suggest`, held for the loop like `/mcp`: it starts an agent.
    roster: bool,
    /// `/usage`, held for the loop like `/mcp`: it runs the quota probes, which start the CLIs.
    usage: bool,
    /// Where this conversation is written down, when `activity.enabled`.
    recorded: Option<Recorded>,
    /// No terminal at either end: the turns come from the store and so do the answers.
    headless: bool,
    /// The accounts line for the idle status row, and when it was read.
    accounts: Option<(Instant, Option<Accounts>)>,
    /// Helpers the lead started, working past the turn that started them.
    background: background::Background<'a>,
    /// Whether writing helpers get worktrees here: the config's default until `/worktrees`.
    worktrees: bool,
    /// Shared with each helper's `Env`: the hold on the session directory (`workspaces::hold`).
    live: std::sync::Arc<std::sync::Mutex<Option<crate::workspaces::Live>>>,
    /// Helpers that have ended and whose results the lead has not been given yet.
    results: Vec<background::Finished>,
    /// What the current (or last) turn was classified as: a helper is routed by it.
    descriptor: Option<TaskDescriptor>,
    /// Input has ended (a closed pipe) but helpers are still working: wait for them and hand
    /// their results back before leaving, rather than dropping what they were asked to do.
    listening: bool,
    /// What the turn that started the helpers was classified as; their results are routed by it.
    helper_descriptor: Option<TaskDescriptor>,
    report_scope: Option<u64>,
    previous_requests: BTreeMap<u64, (String, Option<String>)>,
    /// Report and persistent wakes belong to the initiating request, even
    /// when another request has taken the foreground in the meantime.
    retired_routes: BTreeMap<u64, BTreeSet<(String, String)>>,
    reporting_previous: bool,
    /// How far each request is taken: `/level`, `--level`, the config, or words.
    level: Level,
    /// The request the persistent level is carrying through, while it is.
    persisting: Option<Persisting>,
    /// A failed turn Orochi Brain is to look at.
    follow: Option<follow::Follow>,
    /// How often it has gone on by itself since the person last said something.
    followed: usize,
    /// How often it has decided something in their place since then.
    answered: usize,
    /// How often in a row Brain carried on work a turn had left undone.
    left: usize,
    answering: answer::Answering,
    /// A persistent request that waits for what only the person can do: their next message
    /// goes on with it.
    parked: Option<Persisting>,
    /// The next wake opens a session of its own instead of resuming the long one.
    fresh_start: bool,
    /// What the current request started from, until its change is measured for a review.
    baseline: Option<workflow::Baseline>,
    corrections: String,
    /// Kept between scheduler rounds so an interrupt cannot be lost before the next wake.
    interrupt: crate::interrupt::Since,
    /// `/level` with nothing after it: the menu, run by the loop since it reads keys.
    level_menu: bool,
    /// Questions from seats other than the lead, first come first asked.
    asks: VecDeque<Ask>,
    /// Helpers the user stopped, for the lead to hear about with the next message.
    stopped: Vec<String>,
    /// Seats the user said not to ask about again, by name, for this session.
    trusted: BTreeSet<String>,
    /// What seats other than the lead said each tool call was, by call id: an agent may ask
    /// about a call by its id alone (codex-acp does), and the question must still say what.
    announced: Announced,
    chord: StopChord,
    /// The team members' list, while it is open.
    managing: Option<Manage>,
    /// The lead as this conversation's manager: its plan, its merge trials, its inbox.
    manager: manager::Manager<'a>,
    /// The name the lead's session takes in the room, which its helpers write to.
    lead_name: Option<String>,
    /// The member this turn was given to in the lead's place, while it runs.
    charge: Option<Charge>,
    /// The agent of the last member that had a turn, kept running as the lead's is (`warm`).
    member_warm: Option<(String, scheduler::warm::Parked)>,
    /// What the member that has this turn was shown of its role's notes, until the turn ends.
    charge_learn: Option<background::Learn>,
    /// The team's way of working, put in front of the lead for the request under way.
    team_learn: Option<background::Learn>,
    /// What the team's document said when it was last written, by hash.
    playbook: Option<String>,
}

/// The conversation store for one console session. The thread is opened by the first message
/// rather than at startup, so a session that asks nothing leaves nothing behind, and `/new`
/// closes the old one so the next message opens another.
struct Recorded {
    activity: crate::activity::Shared,
    repository_id: String,
    thread: Option<String>,
    host: Option<String>,
    turn: Option<String>,
    starting: Option<String>,
    reserved_wake: Option<String>,
    request_turn: Option<String>,
    /// What this session is to the store: a terminal a person types at, or a headless host a
    /// client queued work for. It names the owner and the origin of the turns it writes.
    kind: &'static str,
    origin: &'static str,
}

impl Recorded {
    fn pending_stop(&self) -> Option<crate::activity::TurnStop> {
        let target = self.turn.as_deref().or(self.starting.as_deref())?;
        self.store()
            .pending_stop(self.thread.as_deref()?, target)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "could not check a pending stop");
                None
            })
    }

    fn open(
        config: &Config,
        store: &Store,
        root: &Path,
        thread: Option<&String>,
        headless: bool,
    ) -> Option<Self> {
        if !config.activity.enabled {
            return None;
        }
        match (|| -> Result<Self> {
            let activity = crate::activity::share(crate::activity::Activity::open(
                store.data_dir(),
                config.activity.retention_days,
            )?);
            Ok(Self {
                repository_id: store.repository_id(root)?,
                activity,
                thread: thread.cloned(),
                host: None,
                kind: if headless { "headless" } else { "terminal" },
                origin: if headless { "desktop" } else { "terminal" },
                turn: None,
                starting: None,
                reserved_wake: None,
                request_turn: None,
            })
        })() {
            Ok(recorded) => Some(recorded),
            Err(error) => {
                tracing::debug!(%error, "conversation not recorded");
                None
            }
        }
    }

    fn thread(&mut self, session: &SessionContext<'_>) -> Result<String> {
        if let Some(thread) = self.thread.clone() {
            if self.host.is_none() {
                // A continued conversation takes ownership of its thread on its first message.
                self.host = self
                    .activity
                    .lock()
                    .expect("activity store")
                    .register_host(Some(&thread), self.kind)
                    .ok();
            }
            return Ok(thread);
        }
        let project = self
            .store()
            .project_for(session.root, &session.store.salt()?)?;
        let branch = crate::context::git(session.root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .map(|b| b.trim().to_owned())
            .filter(|b| !b.is_empty() && b != "HEAD");
        let thread = self.store().create_thread(
            &project,
            session.root,
            branch.as_deref(),
            &self.repository_id,
            crate::activity::Origin::Console,
            session.overrides,
            session.permission,
        )?;
        let host = self.store().register_host(Some(&thread), self.kind).ok();
        self.host = host;
        self.thread = Some(thread.clone());
        #[cfg(unix)]
        crate::leftovers::work_for(Some(&thread));
        Ok(thread)
    }

    /// The one connection, for the length of one statement.
    fn store(&self) -> std::sync::MutexGuard<'_, crate::activity::Activity> {
        self.activity.lock().expect("activity store")
    }

    fn release_wake(&mut self, successor: Option<&str>) -> Result<bool> {
        let (Some(thread), Some(previous)) = (&self.thread, &self.reserved_wake) else {
            return Ok(false);
        };
        let stopped = self.store().release_wake(thread, previous, successor)?;
        self.reserved_wake = None;
        Ok(stopped)
    }

    /// `/new`: the next message opens a thread of its own.
    fn reset(&mut self) {
        let _ = self.release_wake(None);
        if let Some(host) = self.host.take() {
            let _ = self.store().unregister_host(&host);
        }
        self.thread = None;
        self.turn = None;
        self.request_turn = None;
    }
}

/// The console answers its own permission questions; a client may answer them first. With no
/// terminal at either end there is nobody here to ask, so the row is the only answerer and the
/// client that queued the work answers it.
fn answerer(mode: PermissionMode, headless: bool) -> crate::activity::recorder::Answerer {
    match headless {
        true => crate::activity::recorder::Answerer::Store,
        false => crate::activity::recorder::Answerer::Local(mode),
    }
}

/// What `Recorded::thread` needs from the session without borrowing all of it.
struct SessionContext<'a> {
    root: &'a Path,
    store: &'a Store,
    overrides: &'a Overrides,
    permission: &'a str,
}

pub async fn run(
    config: &Config,
    data: &Path,
    store: &Store,
    root: &Path,
    options: Options,
) -> Result<u8> {
    run_with(config, data, store, root, options, None).await
}

/// The same conversation, with the keyboard replaced by whatever `keys` is fed from. `orochi
/// host` passes a channel it fills from the store; there is no second turn loop, because a
/// second one would drift from this one the moment either changed.
pub async fn run_with(
    config: &Config,
    data: &Path,
    store: &Store,
    root: &Path,
    options: Options,
    keys: Option<Keyboard>,
) -> Result<u8> {
    // Esc and Ctrl-C interrupt by raising SIGINT, so the latch must exist before any turn.
    crate::interrupt::listen().await;
    let headless = keys.is_some();
    let tty = !headless
        && options.request.is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal();
    let keyboard = keys.unwrap_or_else(|| match options.request.clone() {
        Some(request) => Keyboard::scripted(request),
        None => Keyboard::start(tty),
    });
    let options_thread = options.thread.clone();
    let options_host = options.host.clone();
    let level = options.level.unwrap_or(config.scheduler.level);
    let approval = Approval {
        confirm: options.permission,
        standing: Default::default(),
        changed: false,
        modes: vec![],
        chosen: options.overrides.mode.is_some(),
        mode: options.overrides.mode.clone(),
        route: None,
    };
    let mut session = Session {
        config: Arc::new(config.clone()),
        data,
        store,
        root,
        workspace_id: options
            .thread
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        conversation: Conversation {
            resume: options.resume.clone(),
            pending: options.opening.clone(),
            ..Default::default()
        },
        options,
        named: ((-1, 0), usize::MAX),
        warm: None,
        view: {
            let mut view = View::new(tty);
            if !config.console.host_status {
                view.pane.disable();
            }
            view
        },
        tty,
        keyboard,
        queue: VecDeque::new(),
        waiting: None,
        said: VecDeque::new(),
        worked: VecDeque::new(),
        hired: BTreeSet::new(),
        threads: BTreeMap::new(),
        mentioned: None,
        echoed: BTreeSet::new(),
        awaiting: None,
        feed: Feed::open(),
        approval,
        twice: Twice::default(),
        quit: false,
        incomplete_request: false,
        login: None,
        mcp: None,
        signins: BTreeSet::new(),
        carried: false,
        owed: headless,
        standing_told: None,
        carried_last: false,
        roster: false,
        usage: false,
        headless,
        accounts: None,
        background: background::Background::default(),
        worktrees: config.workspaces.enabled,
        live: std::sync::Arc::default(),
        results: vec![],
        descriptor: None,
        listening: true,
        helper_descriptor: None,
        report_scope: None,
        previous_requests: BTreeMap::new(),
        retired_routes: BTreeMap::new(),
        reporting_previous: false,
        level,
        persisting: None,
        follow: None,
        followed: 0,
        answered: 0,
        left: 0,
        answering: answer::Answering::default(),
        parked: None,
        fresh_start: false,
        baseline: None,
        corrections: String::new(),
        interrupt: crate::interrupt::mark(),
        level_menu: false,
        asks: VecDeque::new(),
        stopped: vec![],
        trusted: BTreeSet::new(),
        announced: Announced::default(),
        chord: StopChord::default(),
        managing: None,
        manager: manager::Manager::default(),
        lead_name: None,
        charge: None,
        member_warm: None,
        charge_learn: None,
        team_learn: None,
        playbook: None,
        recorded: Recorded::open(config, store, root, options_thread.as_ref(), headless).map(
            |mut recorded| {
                recorded.host = options_host;
                recorded
            },
        ),
    };
    if let Some(thread) = options_thread.as_deref() {
        session.restore(thread);
    }
    session.warm();
    if tty {
        session.view.welcome(config, data, root, &session.feed);
    }
    session.refresh_status(None);
    // A conversation picked back up may have been left with worktrees open (a crash, a kill):
    // they are closed now, as its end would have closed them.
    session.sweep_workspaces("left open by an earlier run");
    // The host learns who is in the pane before the first message, not with it.
    session.view.report();
    let code = session.serve().await;
    if let Some(recorded) = &mut session.recorded {
        let _ = recorded.release_wake(None);
    }
    // Whatever the lead did not close, the conversation's end closes: no worktree outlives it.
    session.sweep_workspaces("still open");
    session.distill().await;
    session.skills().await;
    session.tidy();
    session.view.term.restore();
    // What deleted threads left behind goes when a conversation ends, quietly and without
    // starting the sandbox VM for it: `threads delete` and `workspaces prune` say what they took.
    if config.activity.enabled
        && let Ok(activity) = crate::activity::Activity::open(data, config.activity.retention_days)
    {
        let _ = crate::reclaim::reclaim(config, data, &activity, false);
    }
    code
}

impl<'a> Session<'a> {
    /// Starts what the next turn would otherwise wait for — the local decision model's server
    /// and a stopped sandbox VM — in the background, so loading them overlaps the typing and
    /// the classification instead of following them (measured 2026-12-05: 10.4 s to load the
    /// model, then 18 s to boot the VM, in that order, before a two-word message was routed).
    /// Each start is serialized by its own lock, so the turn that needs one waits for this
    /// start rather than making a second.
    fn warm(&self) {
        let data = self.data.to_path_buf();
        if crate::decision::chosen(&self.config.decision) {
            let (decision, data) = (self.config.decision.clone(), data.clone());
            tokio::spawn(async move { crate::decision::warm(&decision, &data).await });
        }
        if let Ok(Some(_)) =
            crate::sandbox::placement(self.data, self.root, self.config.sandbox.force)
        {
            let sandbox = self.config.sandbox.clone();
            tokio::task::spawn_blocking(move || {
                if let Err(error) = crate::sandbox::ops::ensure_vm(&sandbox, false) {
                    tracing::debug!(%error, "the sandbox VM was not started ahead of the turn");
                }
            });
        }
    }

    /// The idle loop: keys, queued messages and mailbox traffic until the user quits.
    async fn serve(&mut self) -> Result<u8> {
        let mut resized = Resized::listen()?;
        let mut mail = mail_ticker();
        let mut hold_check = tokio::time::interval(std::time::Duration::from_secs(1));
        hold_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Claude Code asks at startup, before anything is typed; so does this.
        self.review_repository_servers().await;
        loop {
            let message = loop {
                if self.quit {
                    break None;
                }
                if self.interrupt.interrupted() {
                    self.stop_current_request();
                }
                CARRYING.store(
                    self.persisting.is_some()
                        || self.follow.as_ref().is_some_and(|f| !f.kept(&self.config))
                        || !self.results.is_empty(),
                    std::sync::atomic::Ordering::SeqCst,
                );
                if self.waiting.is_none() && !self.team_working() {
                    self.settle_level();
                }
                self.answer_questions();
                if let Some(recorded) = &mut self.recorded
                    && let (Some(thread), Some(previous)) =
                        (&recorded.thread, &recorded.reserved_wake)
                    && (self.persisting.is_none()
                        || recorded.store().interrupt_pending(thread, previous)?)
                    && recorded.release_wake(None)?
                {
                    self.stop_current_request();
                    continue;
                }
                // A request held for the agents' limits resumes once the first limit lifts.
                if self
                    .waiting
                    .as_ref()
                    .is_some_and(|pending| pending.wake <= now())
                    && self.queue.is_empty()
                    && !self.background.paused()
                {
                    let Some(held) = self.resume_held() else {
                        continue;
                    };
                    self.view
                        .note("resuming the request held for the agents' limits");
                    break Some(held);
                }
                // A queued line may be a command; run it in the order it was typed.
                if let Some(queued) = self.queue.pop_front() {
                    match self.dispatch(queued, false) {
                        Some(message) => break Some(message),
                        None => {
                            self.run_login().await;
                            self.run_mcp().await;
                            self.run_roster().await;
                            self.run_usage().await;
                            self.run_level_menu().await;
                            continue;
                        }
                    }
                }
                // What the helpers found goes back to the lead once nothing else is waiting:
                // everything that ended while a turn ran, in one turn.
                // A helper the user stopped has nothing to report, and telling the lead so is
                // not worth a session of its own: it goes with whatever is said next.
                let (stopped, reported): (Vec<_>, Vec<_>) = std::mem::take(&mut self.results)
                    .into_iter()
                    .partition(|f| matches!(f.ending, background::Ending::Stopped));
                self.results = reported;
                if !stopped.is_empty() {
                    self.stopped.push(background::completion(&stopped));
                }
                if let Some(feed) = &self.feed {
                    self.results.retain(|finished| {
                        !finished
                            .merge_receipt
                            .as_deref()
                            .is_some_and(|id| feed.mailbox.finish_received(id).unwrap_or(false))
                    });
                }
                // One report goes back alone only once nothing else is still at work, or it has
                // waited long enough; siblings that finish close together go back together.
                let can_wake = |report: &&background::Finished| {
                    !self.background.suspended.contains(&report.post.request)
                };
                let available_reports = self.results.iter().any(|report| can_wake(&report));
                let held = self
                    .results
                    .iter()
                    .filter(can_wake)
                    .map(|f| f.ended)
                    .min()
                    .is_some_and(|ended| ended.elapsed() >= background::HOLD);
                // An approved merge is written while no turn holds the tree: here, and before
                // the lead is woken, so the turn that wakes it carries the apply's outcome
                // rather than a trial still waiting to be written (measured 2026-10-16: woken
                // first, a lead asked for the apply a second time).
                if let Some(id) = self.manager.approved.pop_front() {
                    if !self
                        .manager
                        .approval_scopes
                        .get(&id)
                        .is_some_and(|scope| self.background.suspended.contains(scope))
                    {
                        let env = self.env();
                        self.manager.run_apply(env, &id);
                    }
                    continue;
                }
                // A trial or apply under way holds the lead back too: a wake would take the
                // repository lock the apply needs, and the wake should carry its outcome.
                if let Some(feed) = &self.feed {
                    team_finish::deliver(feed, &mut self.background, self.recorded.as_ref());
                }
                let idle_team = self.background.is_empty() && !self.manager.is_busy();
                let results_due = available_reports && (idle_team || held)
                    || self.background.outcomes.iter().any(|(scope, _, at)| {
                        !self.background.suspended.contains(scope)
                            && (idle_team || at.elapsed() >= background::HOLD)
                    });
                if self.waiting.is_none()
                    && self.background.finishes.is_empty()
                    && (results_due || !self.background.paused() && self.manager.due(idle_team))
                {
                    break Some(self.completion_message());
                }
                if self.waiting.is_none()
                    && self.queue.is_empty()
                    && self.asks.is_empty()
                    && !self.team_working()
                    && self.follow.as_ref().is_some_and(follow::Follow::due)
                    && let Some(message) = self.follow_up().await
                {
                    break Some(message);
                }
                // The persistent level: once the team has gone quiet with work still open, the
                // lead is woken to carry on, until the plan is done or it stops moving.
                if self.waiting.is_none()
                    && self.persisting.is_some()
                    && !self.background.paused()
                    && self.queue.is_empty()
                    && self.asks.is_empty()
                    && !self.team_working()
                    && let Some(message) = self.keep_going()
                {
                    break Some(message);
                }
                if self.owed
                    && self.waiting.is_none()
                    && self.persisting.is_none()
                    && self.follow.is_none()
                    && self.queue.is_empty()
                    && self.asks.is_empty()
                    && self.results.is_empty()
                    && !self.team_working()
                {
                    self.owed = self.report_to_brain();
                }
                if !self.listening && !self.team_working() {
                    break None;
                }
                let key = tokio::select! {
                    biased;
                    _ = self.interrupt.wait() => {
                        self.stop_current_request();
                        continue;
                    }
                    key = self.keyboard.next(), if self.listening => key,
                    _ = mail.tick(), if self.feed.is_some() => {
                        self.deliver();
                        self.manager.poll_inbox();
                        self.grant_idle();
                        if !self.background.paused() {
                            self.continue_mentioned();
                        }
                        continue
                    }
                    event = self.background.next(), if !self.background.is_empty() => {
                        self.helper_event(event);
                        continue
                    }
                    done = self.manager.next(), if self.manager.is_busy() => {
                        self.settled(done);
                        continue
                    }
                    _ = resized.recv() => { self.view.term.resized(); continue }
                    // The console and desktop can both cancel this wait.
                    _ = hold_check.tick(), if self.waiting.is_some() || self.warm.is_some() || self.member_warm.is_some() || self.follow.is_some() => {
                        let keep = crate::resources::keep_warm(&self.config);
                        if self.warm.as_ref().is_some_and(|parked| parked.expired(keep)) {
                            self.warm = None;
                        }
                        if self.member_warm.as_ref().is_some_and(|(_, parked)| parked.expired(keep)) {
                            self.member_warm = None;
                        }
                        if self.waiting.is_some() {
                            self.check_held();
                        }
                        continue
                    }
                    _ = tokio::task::yield_now(), if !self.background.finishes.is_empty() && !self.manager.is_busy() => {
                        let env = self.env();
                        team_finish::step(self.feed.as_ref().expect("mailbox"), &mut self.background, &env, self.recorded.as_ref(), &mut self.results, false);
                        continue
                    }
                };
                let key = match key {
                    Some(Key::StopSeat { thread, seat }) => {
                        self.background.stop_seat(&thread, &seat);
                        continue;
                    }
                    // Closing the named turn already applied these. A new turn
                    // or a pending question must never receive the delayed key.
                    Some(Key::StopRequest(_) | Key::InterruptTurn(_)) => continue,
                    Some(Key::InterruptIdle) => Some(Key::Interrupt),
                    other => other,
                };
                if matches!(key, Some(Key::Stop(None)))
                    && let Some(feed) = &self.feed
                    && !self.background.finishes.is_empty()
                {
                    let env = self.env();
                    team_finish::cancel_all(
                        feed,
                        &mut self.background,
                        &env,
                        self.recorded.as_ref(),
                        &mut self.results,
                    );
                }
                // Input has ended, but the team has not: helpers still at work, a trial or an
                // apply under way or approved, or results waiting to go back to the lead.
                let ended = matches!(key, None | Some(Key::Eof)) && !self.tty;
                if ended && self.team_working() {
                    self.listening = false;
                    continue;
                }
                let Some(key) = key else { break None };
                if let Key::Stop(name) = &key {
                    match name {
                        Some(name) => {
                            self.background.stop(name);
                        }
                        None => self.background.stop_team(),
                    }
                    continue;
                }
                if !self.asks.is_empty() {
                    self.idle_ask(key);
                    continue;
                }
                // A click on the status row's refresh button is `/usage`.
                if let Key::Click { column, row } = key {
                    if self.view.term.clicked_usage(column, row) {
                        self.usage = true;
                        self.run_usage().await;
                    }
                    continue;
                }
                match self.chord.feed(&key) {
                    Chord::Held => continue,
                    Chord::Arm => {
                        self.view.note(if self.background.is_empty() {
                            "No team members running"
                        } else {
                            "Press ctrl+x ctrl+k again to stop team members"
                        });
                        continue;
                    }
                    Chord::Fire => {
                        if let Some(feed) = &self.feed
                            && !self.background.finishes.is_empty()
                        {
                            let env = self.env();
                            team_finish::cancel_all(
                                feed,
                                &mut self.background,
                                &env,
                                self.recorded.as_ref(),
                                &mut self.results,
                            );
                        }
                        self.background.stop_team();
                        continue;
                    }
                    Chord::Pass => {}
                }
                if self.managing.is_some() {
                    self.manage(key);
                    continue;
                }
                // As in Claude Code: ↓ with nothing newer to recall opens the team members.
                if matches!(key, Key::Down)
                    && self.view.term.suggestions.is_empty()
                    && self.view.term.prompt.at_newest()
                    && (!self.background.is_empty() || !self.ended_members().is_empty())
                {
                    let mut manage = Manage::default();
                    let ended = self.ended_members();
                    show_manager(&mut self.view, &self.background, &ended, &mut manage);
                    self.managing = Some(manage);
                    continue;
                }
                self.seen_mention();
                let action = press(&mut self.view.term, key, self.root);
                // As in Claude Code: Esc never leaves; twice clears a draft into history.
                // Ctrl-C clears the input, and a second press leaves; Ctrl-D on an empty line
                // asks first. Anything else in between starts them over.
                let twice = std::mem::take(&mut self.twice);
                match action {
                    Action::Quit => break None,
                    Action::Send(message) => {
                        if let Some(message) = self.dispatch(message, false) {
                            break Some(message);
                        }
                        self.run_login().await;
                        self.run_mcp().await;
                        self.run_roster().await;
                        self.run_usage().await;
                        self.run_level_menu().await;
                    }
                    Action::Cycle => {
                        self.approval.cycle();
                        self.refresh_status(None);
                    }
                    Action::Escape => {
                        if self.view.term.prompt.text().is_empty()
                            && self.view.term.prompt.attachments.is_empty()
                            && self.cancel_held()
                        {
                            continue;
                        }
                        self.twice.escape = twice.escape;
                        if Twice::again(&mut self.twice.escape) {
                            self.view.term.prompt.shelve();
                            self.view.term.render();
                        }
                    }
                    Action::Interrupt => {
                        if self.cancel_held() {
                            continue;
                        }
                        if self.take_follow().is_some() {
                            self.view
                                .note("stopped · Orochi will not go on with this by itself");
                            continue;
                        }
                        if self.team_working() && !self.background.paused() {
                            self.stop_current_request();
                            continue;
                        }
                        if twice.interrupt {
                            break None;
                        }
                        self.twice.interrupt = true;
                        self.view.term.prompt.clear();
                        self.view.term.render();
                        self.view.note("Press Ctrl-C again to exit");
                    }
                    Action::Exit => {
                        self.twice.exit = twice.exit;
                        if Twice::again(&mut self.twice.exit) {
                            break None;
                        }
                        if self.background.is_empty() {
                            self.view.note("Press Ctrl-D again to exit");
                        } else {
                            self.view.note(&format!(
                                "{} running · press Ctrl-D again to stop them and exit",
                                team_members_label(self.background.len())
                            ));
                        }
                    }
                    Action::None => {}
                }
                self.refresh_status(None);
            };
            let Some(message) = message else { break };
            CARRYING.store(true, std::sync::atomic::Ordering::SeqCst);
            // A turn that could not run (no agent could start, say) has said so; at a terminal
            // or for a host the conversation goes on. Piped, it still ends the run with its error.
            if let Some(recorded) = &mut self.recorded {
                // A fresh message supersedes the old wake. Never bind its delayed
                // stop to the new assignment, including when the role is reused.
                if !message.from_helpers && recorded.release_wake(None)? {
                    self.stop_current_request();
                }
            }
            if let Some(recorded) = &mut self.recorded {
                recorded.starting = message.queued.clone();
            }
            let completed = self.run_report_or_turn(message).await;
            if let Some(recorded) = &mut self.recorded {
                recorded.starting = None;
            }
            if let Err(error) = completed {
                if !self.tty && !self.headless {
                    return Err(error);
                }
                tracing::debug!(%error, "turn failed; the session continues");
            }
        }
        Ok(if !self.tty && !self.headless && self.incomplete_request {
            scheduler::INCOMPLETE_EXIT
        } else {
            0
        })
    }

    /// Runs a command straight away, or hands a plain message back to be executed.
    fn dispatch(&mut self, message: Message, running: bool) -> Option<Message> {
        self.seen_mention();
        if message.origin == Some("message_reply") {
            return Some(message);
        }
        let Some((command, argument)) = command(&message.text) else {
            // A message that mentions a member is a note to it, not a turn for the lead.
            if steerable(&message)
                && (!running || self.queue.is_empty())
                && self.note_to_members(&message.text)
            {
                if let Some(turn) = &message.queued
                    && let Some(recorded) = &self.recorded
                    && let Err(error) = recorded
                        .store()
                        .turn_state(turn, crate::activity::TurnState::Completed)
                {
                    tracing::warn!(%error, "could not close a turn delivered as a member note");
                }
                self.view.term.prompt.clear();
                self.continue_mentioned();
                return None;
            }
            if running {
                self.view.queued(&message.text, self.queue.len() + 1);
                self.queue.push_back(message);
                return None;
            }
            self.view.sent(&message.text, &message.attachments);
            return Some(message);
        };
        let known = COMMANDS
            .iter()
            .find(|c| c.name == command || c.aliases.contains(&command));
        if running && !known.is_some_and(|c| c.anytime) {
            self.view.queued(&message.text, self.queue.len() + 1);
            self.queue.push_back(message);
            return None;
        }
        self.view.sent(&message.text, &[]);
        match command {
            "help" => self.view.help(),
            "exit" | "quit" => {
                self.queue.clear();
                self.quit = true;
            }
            "status" => {
                let mut status = self.view.session_status(&self.conversation, self.root);
                status.push(format!(
                    "level · {} · {}",
                    self.level.label(),
                    self.level.describe()
                ));
                self.view.rows(status);
            }
            "worktrees" => {
                match argument.trim() {
                    "on" => self.worktrees = true,
                    "off" => self.worktrees = false,
                    "" => {}
                    other => {
                        self.view
                            .result(WARN, &format!("/worktrees takes on or off, not {other}"));
                        return None;
                    }
                }
                self.view.note(&format!(
                    "worktrees for writing helpers: {} (closed as `{}` unless the lead says otherwise)",
                    if self.worktrees { "on" } else { "off" },
                    self.config.workspaces.finish
                ));
            }
            "workspaces" => {
                let directory = self.env().workspace;
                let rows = (|| -> Result<Vec<String>> {
                    if !directory.join("workspaces.json").exists() {
                        return Ok(vec!["No worker workspaces in this conversation".into()]);
                    }
                    let work = crate::workspaces::Workspaces::open(self.root, &directory)?;
                    let mut rows = vec![format!("lead · {}", self.root.display())];
                    rows.extend(
                        work.workspaces
                            .iter()
                            .map(|w| format!("{} · {} (open)", w.name, w.root.display())),
                    );
                    let mut patches: Vec<String> = std::fs::read_dir(&directory)?
                        .filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "patch"))
                        .map(|p| format!("patch · {}", p.display()))
                        .collect();
                    patches.sort();
                    rows.extend(patches);
                    Ok(rows)
                })();
                match rows {
                    Ok(rows) => self.view.rows(rows),
                    Err(error) => self.view.result(WARN, &format!("{error:#}")),
                }
            }
            "work" => {
                let rows = self.team_rows();
                self.view.rows(rows);
            }
            "thread" => {
                let rows = self.thread_rows(argument.trim().trim_start_matches('@'));
                self.view.rows(rows);
            }
            "memory" => self.memory(argument),
            "roster" => self.roster_command(argument),
            "login" if self.tty && message.queued.is_none() && message.origin.is_none() => {
                self.login = Some(argument.to_owned());
            }
            "login" => {
                self.view.note("Open a terminal and run orochi login. No sign-in was started from a queued message or pipe.");
                if let (Some(id), Some(recorded)) = (&message.queued, &self.recorded) {
                    let _ = recorded
                        .store()
                        .turn_state(id, crate::activity::TurnState::Completed);
                }
            }
            "usage" => self.usage = true,
            "mcp" => self.mcp = Some(argument.to_owned()),
            "new" | "clear" => {
                self.cancel_held();
                // Moving on to something else says nothing about the last answer.
                self.awaiting = None;
                // What the helpers were doing belonged to the conversation being left.
                let stopped = self.background.abandon();
                self.sweep_workspaces("still open");
                self.results.clear();
                self.stopped.clear();
                self.asks.clear();
                self.manager.reset();
                self.persisting = None;
                self.take_follow();
                self.parked = None;
                self.corrections.clear();
                self.background.suspended.clear();
                self.background.merge_revisions.clear();
                self.background.mcp_limits.clear();
                self.background.outcomes.clear();
                self.background.held_results.clear();
                self.previous_requests.clear();
                self.retired_routes.clear();
                self.lead_name = None;
                sync_pane(&mut self.view, &self.background, &self.results);
                if stopped > 0 {
                    self.view
                        .note(&format!("Stopped {}", team_members_label(stopped)));
                }
                self.conversation = Conversation::default();
                self.warm = None;
                self.member_warm = None;
                self.workspace_id = uuid::Uuid::new_v4().to_string();
                if let Some(recorded) = &mut self.recorded {
                    recorded.reset();
                }
                self.view.last_route = None;
                self.approval.modes.clear();
                self.approval.mode = None;
                self.approval.chosen = false;
                self.view.note("Started a new conversation");
            }
            "model" => self.pin_route(argument),
            "level" => match argument.trim() {
                // Nobody at a keyboard to choose from a menu: the levels are listed instead.
                "" if self.headless => {
                    let rows = Level::ALL
                        .iter()
                        .map(|l| {
                            format!(
                                "{}{} · {}",
                                l.key(),
                                if *l == self.level { " (current)" } else { "" },
                                l.describe()
                            )
                        })
                        .collect();
                    self.view.rows(rows);
                }
                "" => self.level_menu = true,
                word => match Level::parse(word) {
                    Some(level) => self.set_level(level),
                    None => self.view.result(
                        WARN,
                        &format!(
                            "/level takes light, standard, thorough or persistent, not {word}"
                        ),
                    ),
                },
            },
            "reroute" => {
                // Asking for another agent right after an answer, or right after stopping one, is
                // a vote against it.
                if let Some(Awaiting { run, .. }) = self.awaiting.take() {
                    let _ = self.store.feedback(&run, &Feedback::rerouted());
                }
                self.conversation.current = None;
                self.conversation.resume = None;
                self.view.last_route = None;
                self.view
                    .note("The next message picks an agent again and keeps this conversation");
            }
            "resume" | "history" => {
                let result = self.resume(argument);
                if let Err(error) = result {
                    self.view.result(ERR, &format!("{error:#}"));
                }
            }
            "team" | "collaborate" | "solo" => {
                if argument.is_empty() {
                    self.view.result(WARN, &format!("/{command} <task>"));
                } else {
                    return Some(Message {
                        checkpoint: None,
                        queued: None,
                        steering_offer: None,
                        prequeued: false,
                        text: argument.to_owned(),
                        attachments: message.attachments,
                        steps: if command == "solo" {
                            Steps::Solo
                        } else {
                            Steps::Team
                        },
                        from_helpers: false,
                        origin: None,
                    });
                }
            }
            "confirm" | "permissions" => self.confirm(argument),
            "peers" => {
                let rows = self.view.peer_rows(&self.feed);
                self.view.rows(rows);
            }
            other => self.view.result(
                WARN,
                &format!("Unknown command /{other} · type / and Tab to list commands"),
            ),
        }
        self.refresh_status(None);
        None
    }

    async fn run_login(&mut self) {
        let Some(argument) = self.login.take() else {
            return;
        };
        let selection = crate::login::Selection::parse(&argument);
        let requests = match crate::login::plan(&self.config, self.store, &selection) {
            Ok(requests) => requests,
            Err(error) => {
                self.view.result(ERR, &error.to_string());
                return;
            }
        };
        if requests.is_empty() {
            self.view
                .note("No pending sign-ins · /login <agent> chooses one");
            return;
        }
        let _exclusive = self.keyboard.lend_input().await;
        self.view.term.restore();
        let result = crate::login::run(&self.config, self.store, &selection).await;
        #[cfg(unix)]
        unsafe {
            libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH)
        };
        self.view.term.activate();
        match result {
            Ok(()) => self
                .view
                .note("Sign-in command finished · continue when ready"),
            Err(error) => self.view.result(ERR, &format!("✗ {error:#}")),
        }
        self.refresh_status(None);
    }

    fn confirm(&mut self, argument: &str) {
        match argument {
            "ask" => self.approval.answer(PermissionMode::Ask),
            "auto" | "always" | "allow" => self.approval.answer(PermissionMode::Allow),
            "never" | "deny" => self.approval.answer(PermissionMode::Deny),
            _ => {
                let rows = self.view.confirm_help(self.approval.confirm);
                self.view.rows(rows);
                return;
            }
        }
        self.approval.keep(self.recorded.as_ref());
        self.approval.mode = None;
        self.approval.chosen = true;
        let label = self.approval.label();
        self.view.note(&format!("Approval: {label}"));
    }

    fn resume(&mut self, argument: &str) -> Result<()> {
        let mut sessions = self
            .store
            .sessions(Some(&self.store.repository_id(self.root)?))?;
        sessions.truncate(10);
        if argument.is_empty() {
            let rows = self.view.session_rows(&sessions);
            self.view.rows(rows);
            return Ok(());
        }
        let chosen = argument
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| sessions.get(n))
            .or_else(|| sessions.iter().find(|s| s.session_id == argument));
        match chosen {
            Some(session) => {
                self.cancel_held();
                self.conversation = Conversation {
                    resume: Some(session.session_id.clone()),
                    ..Default::default()
                };
                if let Some(recorded) = &mut self.recorded {
                    recorded.reset();
                }
                self.view.last_route = None;
                self.view.note(&format!(
                    "The next message continues {} / {}",
                    session.agent, session.model
                ));
            }
            None => self
                .view
                .result(WARN, "No such conversation · /resume lists them"),
        }
        Ok(())
    }

    fn deliver(&mut self) {
        let Some(feed) = self.feed.as_mut() else {
            return;
        };
        let events = feed.poll();
        let mine = feed.mine.clone();
        let routes = feed.routes.clone();
        let mut changed = false;
        for event in events {
            if let Mail::Message(message) = &event
                && self.echoed.remove(&message.id)
            {
                continue;
            }
            if let Mail::Message(message) = &event
                && let Some(member) = &message.thread
            {
                let stat = self.threads.entry(member.clone()).or_default();
                if message.via != "handoff" {
                    stat.replies += 1;
                }
                changed = true;
                // What was said in a member's thread stays there: the channel holds the
                // assignment, what was sent to it, and whatever is for the person.
                let to_you = message.mentions.iter().any(|m| m == "you") && message.from != "user";
                if message.via != "handoff" && !message.broadcast && !to_you {
                    continue;
                }
            }
            let to_you = matches!(&event, Mail::Message(m)
                if m.mentions.iter().any(|x| x == "you") && m.from != "user");
            let text = self.view.mail(&event, &mine, &routes);
            self.view.term.note(&text);
            if to_you {
                self.view.term.signal("\x07");
                // The pane is waiting on the person, as it is for a question of the console's.
                if self.mentioned.is_none()
                    && let Mail::Message(message) = &event
                {
                    let said = format!("{} mentioned you: {}", message.from, message.body);
                    self.mentioned = Some(self.view.asking(&[said]));
                }
            }
        }
        self.sync_mentions();
        if changed {
            self.refresh_status(None);
        }
    }

    /// The status row: approval mode, queue depth and what the agent is doing.
    fn env(&self) -> background::Env<'a> {
        background::Env {
            config: self.config.clone(),
            config_path: self.options.config_path.clone(),
            store: self.store,
            root: self.root,
            data: self.data,
            headless: self.headless,
            permission: self.approval.confirm,
            standing: self.approval.standing.clone(),
            workspace: crate::workspaces::directory(
                &self.config.workspaces,
                self.root,
                self.recorded
                    .as_ref()
                    .and_then(|r| r.thread.as_deref())
                    .unwrap_or(&self.workspace_id),
            ),
            worktrees: self.worktrees,
            live: self.live.clone(),
        }
    }

    /// Closes every worktree this conversation still has open, keeping each one's changes as
    /// a patch, and says so. `why` is the reason given in the note.
    fn sweep_workspaces(&mut self, why: &str) {
        let directory = self.env().workspace;
        if !directory.join("workspaces.json").exists() {
            return;
        }
        // Held elsewhere means another process is hosting this very thread: its worktrees
        // are its own to close.
        let held = match self.live.lock().expect("live").take() {
            Some(live) => Some(live),
            None => match crate::workspaces::hold(&directory) {
                Ok(Some(live)) => Some(live),
                _ => return,
            },
        };
        let tools = tools(&self.config, self.data);
        let closed = crate::workspaces::Workspaces::open(self.root, &directory)
            .and_then(|mut work| work.close_all(&tools));
        // A merge trial's worktree carried nothing of its own: it goes without a patch.
        let _ = crate::merge::sweep_trials(self.root, &directory);
        drop(held);
        match closed {
            Ok(closed) if closed.is_empty() => {}
            Ok(closed) => {
                if let Some(recorded) = &self.recorded
                    && let Some(thread) = &recorded.thread
                {
                    let store = recorded.store();
                    for item in closed.iter().filter(|item| item.how != "retained") {
                        let _ = store.close_workspace(thread, item);
                    }
                }
                self.view.note(&format!(
                    "closed {} {why}",
                    if closed.len() == 1 {
                        "1 worktree".to_owned()
                    } else {
                        format!("{} worktrees", closed.len())
                    }
                ));
                for item in closed {
                    self.view.note(&item.describe());
                }
            }
            Err(error) => self
                .view
                .result(WARN, &format!("could not close worktrees: {error:#}")),
        }
    }

    /// Runs what the idle loop hears from a helper, and says it.
    fn helper_event(&mut self, event: background::Event) {
        if let background::Event::Ended(name, _) = &event {
            let env = self.env();
            self.manager.helper_ended(name, env);
        }
        let lines = on_helper(
            event,
            &mut self.background,
            &mut self.results,
            &mut self.asks,
            &self.trusted,
            &mut self.announced,
            &mut self.view,
        );
        for (name, answer) in std::mem::take(&mut self.background.answered) {
            self.manager.later_note(answered_note(&name, &answer));
        }
        for line in lines {
            self.view.line(&line);
        }
        if !self.asks.is_empty() {
            show_ask(&mut self.view, &self.asks);
        } else if self.managing.is_some() {
            self.redraw_manager();
        } else {
            self.refresh_status(None);
        }
    }

    /// `/model`: what the next messages are routed to. Pinning is the user's choice, so it is
    /// kept as the session's overrides, and the conversation is routed again from them.
    fn pin_route(&mut self, argument: &str) {
        let overrides = &mut self.options.overrides;
        let said = |o: &Overrides| match (&o.agent, &o.model, &o.reasoning) {
            (None, _, _) => "Orochi chooses the agent and model".to_owned(),
            (Some(agent), model, reasoning) => {
                [Some(agent.clone()), model.clone(), reasoning.clone()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
        };
        let words: Vec<&str> = argument.split_whitespace().collect();
        match words.as_slice() {
            [] => {
                let text = format!("Route: {}", said(overrides));
                self.view.note(&text);
                return;
            }
            ["auto"] => {
                overrides.agent = None;
                overrides.model = None;
                overrides.reasoning = None;
            }
            [route, effort @ ..] if effort.len() <= 1 => {
                let (agent, model) = match route.split_once('/') {
                    Some((agent, model)) => (agent, Some(model)),
                    None => (*route, None),
                };
                if !self
                    .config
                    .agents
                    .iter()
                    .any(|a| a.id == agent && a.enabled)
                {
                    let text = format!("No enabled agent named {agent}");
                    self.view.result(WARN, &text);
                    return;
                }
                overrides.agent = Some(agent.to_owned());
                overrides.model = model.filter(|m| !m.is_empty()).map(str::to_owned);
                overrides.reasoning = effort.first().map(|e| (*e).to_owned());
            }
            _ => {
                self.view
                    .result(WARN, "/model [auto | agent[/model] [effort]]");
                return;
            }
        }
        if let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
        {
            let _ = recorded
                .store()
                .set_overrides(thread, &self.options.overrides);
        }
        // The conversation's own route no longer holds; the next message is routed from this.
        self.conversation.current = None;
        self.conversation.resume = None;
        self.view.last_route = None;
        let text = format!("Route: {}", said(&self.options.overrides));
        self.view.note(&text);
    }

    /// A key while the team members' list is open.
    fn manage(&mut self, key: Key) {
        let running = self.background.len();
        let count = running + ended_names(self.recorded.as_ref(), &self.background).len();
        let Some(manage) = self.managing.as_mut() else {
            return;
        };
        match key {
            Key::Up if !manage.viewing && count > 0 => {
                manage.selected = (manage.selected + count - 1) % count;
            }
            Key::Down if !manage.viewing && count > 0 => {
                manage.selected = (manage.selected + 1) % count;
            }
            // Typed while a thread is open, a line is a reply in it.
            Key::Char(c) if manage.viewing => manage.reply.push(c),
            Key::Backspace if manage.viewing => {
                manage.reply.pop();
            }
            Key::Enter if manage.viewing => {
                let text = std::mem::take(&mut manage.reply);
                let name = self
                    .background
                    .helpers
                    .get(manage.selected)
                    .map(|h| h.name.clone())
                    .or_else(|| {
                        ended_names(self.recorded.as_ref(), &self.background)
                            .get(manage.selected - running)
                            .cloned()
                    });
                if let (false, Some(name), Some(feed), Some(thread)) = (
                    text.trim().is_empty(),
                    name,
                    self.feed.as_ref(),
                    self.recorded.as_ref().and_then(|r| r.thread.clone()),
                ) && let Err(error) =
                    feed.mailbox
                        .speak_in(&feed.channel, None, &text, Some(&thread), Some(&name))
                {
                    self.view
                        .note(&format!("could not write to {name}'s thread: {error:#}"));
                }
            }
            Key::Enter if count > 0 => manage.viewing = true,
            Key::Char('x' | 'X') if !manage.viewing && manage.selected < running => {
                let name = self.background.helpers[manage.selected].name.clone();
                self.background.stop(&name);
            }
            Key::Escape | Key::Interrupt if manage.viewing => {
                manage.viewing = false;
                manage.reply.clear();
            }
            Key::Escape | Key::Interrupt | Key::CtrlD | Key::Eof => {
                self.managing = None;
            }
            _ => {}
        }
        self.redraw_manager();
    }

    fn redraw_manager(&mut self) {
        let ended = self.ended_members();
        match self.managing.as_mut() {
            Some(manage)
                if !(self.background.is_empty() && ended.is_empty()) && self.asks.is_empty() =>
            {
                show_manager(&mut self.view, &self.background, &ended, manage);
            }
            Some(_) if self.background.is_empty() && ended.is_empty() => {
                self.managing = None;
                self.view.term.overlay = None;
                self.refresh_status(None);
            }
            Some(_) => {}
            None => {
                self.view.term.overlay = None;
                self.refresh_status(None);
            }
        }
    }

    /// A key while a seat's question is open at an idle prompt.
    fn idle_ask(&mut self, key: Key) {
        if let Some(line) = answer_ask(key, &mut self.asks, &mut self.trusted, &mut self.view) {
            self.view.line(&line);
            self.view.pane.report.state = crate::pane::State::Done;
            sync_pane(&mut self.view, &self.background, &self.results);
        }
        if self.asks.is_empty() {
            self.refresh_status(None);
        } else {
            show_ask(&mut self.view, &self.asks);
        }
    }

    /// A note the person wrote to a member that had finished starts it again in its own thread:
    /// one continuation request, decided by the same gates as any start. The lead hears of it
    /// with the member's report, as it would of anything a helper does.
    /// What this conversation's routine turns may change: its resident's setting, else the
    /// default.
    fn routine_reach(&self) -> String {
        routine_reach(self.recorded.as_ref(), &self.config)
    }

    fn continue_mentioned(&mut self) {
        let (Some(feed), Some(recorded)) = (self.feed.as_ref(), self.recorded.as_ref()) else {
            return;
        };
        let Some(thread) = recorded.thread.clone() else {
            return;
        };
        let Ok(notes) = recorded.store().unheard_notes(&thread) else {
            return;
        };
        let Some((_, _, first, _)) = notes.first() else {
            return;
        };
        let descriptor = self
            .descriptor
            .clone()
            .unwrap_or_else(|| crate::router::profiler::profile(first, self.root));
        // A host started just to deliver a note has not run a lead session yet.
        let lead = self
            .lead_name
            .get_or_insert_with(|| crate::mailbox::name_prefix().unwrap_or_else(|| "lead".into()));
        self.manager.hold_inbox(lead, self.root);
        let requester = self
            .manager
            .inbox_id()
            .map(str::to_owned)
            .or_else(|| crate::mailbox::ours().into_iter().next().map(|(id, _)| id));
        let Some(requester) = requester else {
            return;
        };
        let mut asked = false;
        let mut pending_replies = std::collections::HashSet::new();
        for (id, member, body, in_channel) in notes {
            // A continuation owns a seat. Leave the next request unread until
            // this one has started, or the same member would be requested twice.
            let Ok(root) = recorded.store().note_root(id) else {
                continue;
            };
            if !pending_replies.insert(member.to_ascii_lowercase()) {
                continue;
            }
            let Ok(Some((seat, _))) = recorded.store().member_seat(&thread, &member) else {
                continue;
            };
            if self.background.occupies_name(&member) {
                continue;
            }
            let (title, write) = recorded
                .store()
                .seat_title_and_write(&seat)
                .unwrap_or((member.clone(), false));
            if feed
                .mailbox
                .request_message_continuation(
                    &requester,
                    &member,
                    &title,
                    &body,
                    write,
                    in_channel,
                    root.as_deref(),
                )
                .is_ok()
            {
                let _ = recorded.store().heard_note(id);
                asked = true;
                {
                    let place = if in_channel {
                        "in the channel"
                    } else {
                        "in its thread"
                    };
                    self.manager.later_note(format!(
                        "The user told `{member}` directly, {place}, and it is continuing: {body}"
                    ));
                }
            }
        }
        if !asked {
            return;
        }
        let env = self.env();
        let decide = Decide {
            manager: &mut self.manager,
            asks: &mut self.asks,
            results: &mut self.results,
            tty: self.tty,
            headless: self.headless,
            lead: self.lead_name.clone().unwrap_or_default(),
            by_person: false,
            said: String::new(),
            request: "",
            single: false,
            unattended: false,
            lead_reads_project_mail: false,
            merge_pending: false,
        };
        let started = grant(
            feed,
            &mut self.background,
            env,
            self.recorded.as_ref(),
            Some(&descriptor),
            0,
            false,
            decide,
        );
        for (name, _) in started {
            self.view.note(&format!("{name} is replying"));
        }
    }

    /// The members that have finished, with what their threads hold, for ↓'s list.
    fn ended_members(&self) -> Vec<Ended> {
        let Some(recorded) = &self.recorded else {
            return vec![];
        };
        let Some(thread) = &recorded.thread else {
            return vec![];
        };
        let names = ended_names(self.recorded.as_ref(), &self.background);
        names
            .into_iter()
            .map(|name| {
                let lines = recorded
                    .store()
                    .member_thread(thread, &name)
                    .unwrap_or_default();
                let about = recorded
                    .store()
                    .members(thread)
                    .ok()
                    .and_then(|m| m.into_iter().find(|m| m.name == name))
                    .map(|m| {
                        format!(
                            "{} · {} replies",
                            m.title.unwrap_or_else(|| "done".into()),
                            m.replies
                        )
                    })
                    .unwrap_or_default();
                let thread = lines
                    .into_iter()
                    .map(|l| format!("{:<10} {:<6} {}", l.who, l.kind, l.text.replace('\n', " ")))
                    .collect();
                Ended {
                    name,
                    about,
                    thread,
                }
            })
            .collect()
    }

    /// The person is at the keyboard again: the pane stops waiting on what an agent said to
    /// them.
    fn seen_mention(&mut self) {
        if let Some(before) = self.mentioned.take() {
            self.view.asked(before);
        }
    }

    /// The members `@` can mention: those this conversation has had, then the lead, then the
    /// room. A member that has finished is still one, and mentioning it continues it.
    fn member_names(&self) -> Vec<(String, String)> {
        let mut names: Vec<(String, String)> = vec![];
        let running: BTreeSet<&str> = self
            .background
            .helpers
            .iter()
            .map(|h| h.name.as_str())
            .collect();
        if let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Ok(members) = recorded.store().members(thread)
        {
            for member in members {
                let route = [member.agent.as_deref(), member.model.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                let state = if running.contains(member.name.as_str()) || member.live {
                    "working".to_owned()
                } else {
                    "done · mention to continue".to_owned()
                };
                let called = member
                    .display_name
                    .map(|name| format!("{name} · "))
                    .unwrap_or_default();
                names.push((member.name, format!("{called}{route}  {state}")));
            }
        }
        for helper in &self.background.helpers {
            if !names.iter().any(|(n, _)| *n == helper.name) {
                names.push((
                    helper.name.clone(),
                    format!("{}  working", helper.route.clone().unwrap_or_default()),
                ));
            }
        }
        if let Some(lead) = &self.lead_name
            && !lead.is_empty()
        {
            names.push((lead.clone(), "the lead".to_owned()));
        }
        names.push(("channel".to_owned(), "everyone".to_owned()));
        names
    }

    /// Hands the input line the names `@` offers.
    fn sync_mentions(&mut self) {
        // Asked ten times a second, and only what is written down can change the answer.
        let helpers = self.background.helpers.len();
        let moved = self
            .recorded
            .as_ref()
            .is_none_or(|r| r.store().moved(&mut self.named.0));
        if moved || self.named.1 != helpers {
            self.named.1 = helpers;
            self.view.term.mention_names = self.member_names();
        }
    }

    /// A message that mentions a member and not the lead is a note to that member, written in
    /// its thread: it reaches the member wherever it is, continues it if it had finished, and
    /// the lead sees it in the channel. Whether it was one.
    fn note_to_members(&self, text: &str) -> bool {
        note_to_members(
            self.feed.as_ref(),
            self.recorded.as_ref(),
            self.lead_name.as_deref().unwrap_or(""),
            text,
        )
    }

    /// Who takes a message the person addressed to nobody: asked of the decision model with the
    /// conversation so far. Without one, or where it fails, the lead takes everything.
    async fn taker(&mut self, text: &str) -> Result<Dispatch, ()> {
        if !crate::decision::chosen(&self.config.decision)
            || text.trim().is_empty()
            || command(text).is_some()
            || is_bare_continuation(text)
            || text.contains('@')
        {
            return Ok(Dispatch::Lead);
        }
        let Some(recorded) = &self.recorded else {
            return Ok(Dispatch::Lead);
        };
        let (mut members, mut said, mut led) = (vec![], vec![], None);
        // A terminal's first message has no thread yet, and so nobody to be about.
        if let Some(thread) = recorded.thread.as_deref() {
            let lead = self.lead_name.as_deref().unwrap_or_default();
            let store = recorded.store();
            for m in store.members(thread).unwrap_or_default() {
                // A look at the lead's work, or a session read along with, is nobody to talk to
                // about work of its own; it can still be answered.
                if m.name == lead {
                    continue;
                }
                let called = crate::activity::names::label(m.display_name.as_deref(), &m.name);
                let work = store.member_work(thread, &m.name, 3).unwrap_or_default();
                let mut about = vec![if work.is_empty() {
                    m.role.clone()
                } else {
                    work.join("; ")
                }];
                about.extend(
                    m.doing
                        .as_deref()
                        .and_then(|d| d.lines().next())
                        .map(str::to_owned),
                );
                about.push(if m.live { "working now" } else { "finished" }.to_owned());
                members.push(Candidate {
                    about: format!("{called}: {}", about.join("; ")),
                    works: !m.read_only,
                    name: m.name,
                });
            }
            said = store.recent_said(thread, 16).unwrap_or_default();
            led = store
                .lead_work(thread, 3)
                .ok()
                .filter(|work| !work.is_empty())
                .map(|work| work.join("; "));
        }
        // With nobody to answer and no work to give out there is nothing to ask.
        if members.is_empty() && !self.may_give() {
            return Ok(Dispatch::Lead);
        }
        let config = self.config.clone();
        let data = self.store.data_dir();
        let work = crate::decision::dispatch(
            &config.decision,
            data,
            text,
            &said,
            &members,
            led.as_deref(),
        );
        match self.until_interrupted(work).await.ok_or(())? {
            Ok(taker) => Ok(taker),
            Err(error) => {
                tracing::debug!(%error, "nobody was picked; the lead takes the message");
                Ok(Dispatch::Lead)
            }
        }
    }

    /// Whether a turn may be given to a member in the lead's place: never at a level that
    /// plans, reviews or carries work on, which is the lead's to do, nor in an assistant's
    /// conversation or one whose session the person named.
    fn may_give(&self) -> bool {
        matches!(self.level, Level::Light | Level::Standard)
            && self.recorded.is_some()
            && self.conversation.resume.is_none()
            && !self.is_resident()
    }

    /// Whether a member is at work, or has a worktree still open to go on in: what the person
    /// says is then a message to it where it is, not a turn of its own in their tree.
    fn elsewhere(&self, member: &str) -> bool {
        self.background.occupies_name(member)
            || crate::workspaces::Workspaces::open(self.root, &self.env().workspace)
                .is_ok_and(|work| work.workspaces.iter().any(|w| w.name == member))
    }

    /// Gives the turn that is open to a member: its session takes the place of the lead's until
    /// `take_back`, so all a turn has (its checks, its review, what is typed meanwhile, its
    /// attachments) is the same whoever does the work, and nobody else writes beside it.
    fn give_to(
        &mut self,
        member: Option<String>,
        task: &TaskDescriptor,
        text: &str,
    ) -> Option<SetAside> {
        let recorded = self.recorded.as_ref()?;
        let thread = recorded.thread.clone()?;
        recorded.turn.as_ref()?;
        let store = recorded.store();
        let members = store.members(&thread).ok()?;
        let (name, previous) = match member {
            Some(name) => {
                let previous = store.member_seat(&thread, &name).ok().flatten()?;
                (name, Some(previous))
            }
            None => {
                let ours = crate::mailbox::our_names();
                let name =
                    self.background
                        .free_name(crate::router::roles::seats(task)[0].name, &|name| {
                            ours.contains(name)
                                || self.lead_name.as_deref() == Some(name)
                                || members.iter().any(|m| {
                                    m.name.eq_ignore_ascii_case(name)
                                        || m.display_name
                                            .as_deref()
                                            .is_some_and(|label| label.eq_ignore_ascii_case(name))
                                })
                        });
                (name, None)
            }
        };
        let current = previous
            .as_ref()
            .and_then(|(_, left)| continuation_of(left.as_ref()?, &recorded.repository_id));
        // Its session knows its own work and not what was said to the others since; without
        // the session, what it did is told from the record.
        let pending = match (&previous, &current) {
            (Some(_), Some(session)) if session.loadable => {
                let said = store.recent_said(&thread, 12).unwrap_or_default();
                (!said.is_empty()).then(|| {
                    format!(
                        "The latest in this conversation, some of it said to others:\n{}",
                        said.join("\n")
                    )
                })
            }
            (Some(_), _) => store
                .member_history(&thread, &name, 6_000)
                .ok()
                .filter(|history| !history.is_empty())
                .map(|history| format!("Your earlier work here, from the record:\n{history}")),
            _ => None,
        };
        drop(store);
        let label = members
            .iter()
            .find(|m| m.name == name)
            .map(|m| crate::activity::names::label(m.display_name.as_deref(), &name))
            .unwrap_or_else(|| name.clone());
        let line = if previous.is_some() {
            format!("the decision model gives this to {label}, whose work it goes on with")
        } else {
            format!("the decision model gives this to a new member, {name}: one piece of work")
        };
        self.view.note(&line);
        self.note_in_thread(&line);
        let turns = self.conversation.turns.clone();
        let aside = SetAside {
            conversation: std::mem::replace(
                &mut self.conversation,
                Conversation {
                    current,
                    pending,
                    turns,
                    ..Default::default()
                },
            ),
            lead_name: self.lead_name.clone(),
            warm: self.warm.take(),
        };
        self.warm = self
            .member_warm
            .take()
            .filter(|(of, _)| *of == name)
            .map(|(_, parked)| parked);
        self.charge = Some(Charge {
            name,
            title: bounded(
                text.lines().find(|l| !l.trim().is_empty()).unwrap_or(text),
                80,
            ),
            continues: previous.map(|(seat, _)| seat),
            seat: None,
            said: None,
        });
        Some(aside)
    }

    /// Ends a member's turn: its session and answer are kept with its seat, and the lead has its
    /// own conversation back and is told, at its next turn, what was asked and answered.
    fn take_back(&mut self, aside: SetAside, request: &str) {
        let theirs = std::mem::replace(&mut self.conversation, aside.conversation);
        self.lead_name = aside.lead_name;
        let parked = std::mem::replace(&mut self.warm, aside.warm);
        let Some(charge) = self.charge.take() else {
            return;
        };
        self.member_warm = parked.map(|parked| (charge.name.clone(), parked));
        if let (Some(recorded), Some(seat)) = (&self.recorded, &charge.seat) {
            let store = recorded.store();
            if let Some(current) = &theirs.current {
                let _ = store.seat_continuation(seat, &continuation_json(current));
            }
            if let Some(said) = &charge.said {
                let _ = store.seat_result(seat, &bounded(said, 4_000));
            }
        }
        // A lead with a session hears of it as a note; one without is told the conversation,
        // which this is then part of.
        if self
            .conversation
            .current
            .as_ref()
            .is_some_and(|c| c.loadable)
        {
            self.manager.later_note(format!(
                "The user's request went straight to the member `{}`, in the user's own checkout: {}\n{}",
                charge.name,
                bounded(request, 600),
                charge.said.as_deref().map_or_else(
                    || "It was stopped or failed before it answered.".to_owned(),
                    |said| format!(
                        "It answered the user (you did not need to relay it): {}",
                        bounded(said, 1_500)
                    ),
                )
            ));
        }
        if let Some(said) = &charge.said {
            self.conversation.remember(request, said);
        }
    }

    /// Writes the person's message in the channel for `member`, which answers it there itself
    /// (continued on the next mail tick if it had finished). Whether it was handed over.
    fn hand_to_member(&mut self, member: &str, message: &Message) -> bool {
        let (Some(feed), Some(recorded)) = (self.feed.as_ref(), self.recorded.as_ref()) else {
            return false;
        };
        let Some(thread) = recorded.thread.clone() else {
            return false;
        };
        let Ok(said) = feed.mailbox.speak_in(
            &feed.channel,
            Some(member),
            &message.text,
            Some(&thread),
            None,
        ) else {
            return false;
        };
        self.echoed.insert(said.id);
        if let Some(turn) = &message.queued
            && let Err(error) = recorded
                .store()
                .turn_state(turn, crate::activity::TurnState::Completed)
        {
            tracing::warn!(%error, "could not close a turn handed to a member");
        }
        if let Some(turn) = &message.queued {
            recorded.store().seen(turn, member);
        }
        self.view.note(&format!("for {member}"));
        self.continue_mentioned();
        true
    }

    /// One member's thread as lines for the transcript: what `/thread <member>` prints.
    fn thread_rows(&mut self, member: &str) -> Vec<String> {
        let Some(recorded) = &self.recorded else {
            return vec!["Nothing is recorded in this conversation".to_owned()];
        };
        let Some(thread) = &recorded.thread else {
            return vec!["Nothing is recorded in this conversation".to_owned()];
        };
        if member.is_empty() {
            return self
                .member_names()
                .into_iter()
                .filter(|(name, _)| name != "channel" && Some(name) != self.lead_name.as_ref())
                .map(|(name, about)| format!("  {name}  {about}"))
                .collect();
        }
        match recorded.store().member_thread(thread, member) {
            Ok(lines) if !lines.is_empty() => {
                let width = self.view.width().saturating_sub(24).max(30);
                lines
                    .into_iter()
                    .map(|line| {
                        let text = line.text.replace('\n', " ");
                        format!("  {:<12} {:<7} {}", line.who, line.kind, fit(&text, width))
                    })
                    .collect()
            }
            _ => vec![format!("No member named {member} in this conversation")],
        }
    }

    /// A request that arrives with no turn running has no lead to belong to: it is refused.
    fn grant_idle(&mut self) {
        let Some(feed) = self.feed.as_ref() else {
            return;
        };
        let env = self.env();
        let decide = Decide {
            manager: &mut self.manager,
            asks: &mut self.asks,
            results: &mut self.results,
            tty: self.tty,
            headless: self.headless,
            lead: self.lead_name.clone().unwrap_or_default(),
            by_person: false,
            said: String::new(),
            request: "",
            single: false,
            unattended: false,
            lead_reads_project_mail: false,
            merge_pending: false,
        };
        grant(
            feed,
            &mut self.background,
            env,
            self.recorded.as_ref(),
            None,
            0,
            false,
            decide,
        );
    }

    /// Whether anything is still owed to this conversation: a helper at work, a trial or an
    /// apply running or approved, or a report, a message or a result the lead has not heard.
    /// What the project's teams and roles worked out is a document of the project's, which
    /// the person and every agent there can read. Written only when it changed.
    fn keep_playbook(&mut self) {
        let Some(recorded) = &self.recorded else {
            return;
        };
        let Some(memory) = crate::memory::Memory::open(self.data, &self.config.memory) else {
            return;
        };
        let place = memory.place(self.store, self.root).ok();
        // Brain has no members: its document is about the projects it hands work to.
        let (title, body) = if self.is_resident() {
            let ways = place
                .as_deref()
                .and_then(|place| memory.handing(place, crate::types::now()));
            let learned = recorded
                .thread
                .as_deref()
                .and_then(|thread| recorded.store().handovers(thread).ok())
                .unwrap_or_default();
            (
                crate::activity::artifacts::HANDING,
                handing_document(ways.as_deref(), &learned),
            )
        } else {
            (
                crate::activity::artifacts::PLAYBOOK,
                place.and_then(|place| memory.playbook(&place, crate::types::now())),
            )
        };
        let Some(body) = body else {
            return;
        };
        let sign = crate::context::hash(&[body.as_bytes()]);
        if self.playbook.as_deref() == Some(sign.as_str()) {
            return;
        }
        let kept = self.store.salt().and_then(|salt| {
            let store = recorded.store();
            let project = store.project_for(self.root, &salt)?;
            store.keep_document(&project, title, &body)
        });
        match kept {
            Ok(_) => self.playbook = Some(sign),
            Err(error) => tracing::warn!(%error, "could not keep the team's document"),
        }
    }

    fn team_working(&self) -> bool {
        self.team_busy(false)
    }

    /// `team_working`, and with `taken` not counting a report the lead already took in its
    /// own turn: a real lead waits for its members there, and that report is not work left.
    fn team_busy(&self, taken: bool) -> bool {
        !self.background.is_empty()
            || !self.background.finishes.is_empty()
            // The answer of a merge that is done, on its way to the lead that asked.
            || (!taken && !self.background.finish_deliveries.is_empty())
            || self
                .background
                .outcomes
                .iter()
                .any(|(scope, _, _)| !self.background.suspended.contains(scope))
            || self.manager.is_busy()
            || !self.manager.approved.is_empty()
            || (!self.background.paused() && self.manager.has_pending())
            || self.results.iter().any(|report| {
                let counted = !taken || report.merge_receipt.is_none();
                counted && !self.background.suspended.contains(&report.post.request)
            })
    }

    /// What a finished trial or apply means, said and acted on.
    fn settled(&mut self, done: manager::Done) {
        let env = self.env();
        let descriptor = self.descriptor.clone();
        let lines = settle(
            done,
            &mut self.manager,
            &mut self.background,
            env,
            self.recorded.as_ref(),
            self.lead_name.as_deref().unwrap_or(""),
            descriptor,
            &self.view,
        );
        for line in lines {
            self.view.line(&line);
        }
        self.refresh_status(None);
    }

    /// `/work`: the plan, the helpers, the worktrees and the merge trials.
    fn team_rows(&self) -> Vec<String> {
        let mut rows = vec![];
        if let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Ok(Some(group)) = recorded.store().development_team(thread)
        {
            rows.extend(group.lines());
        }
        if let Some(plan) = &self.manager.plan {
            for (index, step) in plan.plan.iter().enumerate() {
                rows.push(format!(
                    "plan {}. [{}] {step}",
                    index + 1,
                    plan.status_of(index)
                ));
            }
            if !plan.next_step.is_empty() {
                rows.push(format!("next · {}", plan.next_step));
            }
        }
        for helper in &self.background.helpers {
            rows.push(format!(
                "{} ({}) · working · {}{}",
                helper.name,
                helper.title,
                span(helper.started.elapsed()),
                helper
                    .workspace
                    .as_ref()
                    .map(|w| format!(" · {}", w.display()))
                    .unwrap_or_default()
            ));
        }
        let directory = self.env().workspace;
        if directory.join("workspaces.json").exists()
            && let Ok(work) = crate::workspaces::Workspaces::open(self.root, &directory)
        {
            for workspace in &work.workspaces {
                if self
                    .background
                    .helpers
                    .iter()
                    .any(|h| h.name == workspace.name)
                {
                    continue;
                }
                rows.push(format!(
                    "{} · worktree {}",
                    workspace.name,
                    workspace.root.display()
                ));
            }
        }
        for trial in &self.manager.trials {
            rows.push(manager::summary(trial));
        }
        if rows.is_empty() {
            rows.push("No plan, helpers or merge trials in this conversation".into());
        }
        rows
    }

    /// What a thread was left as, for a conversation picked up where another process left it:
    /// the route to resume, what was said (for an agent that cannot load its session), the
    /// lead's plan and its merge trials.
    fn restore(&mut self, thread: &str) {
        let Some(recorded) = &self.recorded else {
            return;
        };
        // A request held when the last host or console stopped resumes here.
        let held = recorded.store().saved_hold(thread).ok().flatten();
        if let Some((wake, raw, since)) = held
            && self.waiting.is_none()
        {
            match hold::restore(&raw, &recorded.store(), thread) {
                Ok(message) => {
                    HOLDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    self.waiting = Some(hold::Pending {
                        wake,
                        message,
                        since: Some(since),
                    });
                }
                Err(error) => {
                    let _ = recorded.store().cancel_hold(thread, Some(since));
                    self.view
                        .result(ERR, &format!("Cannot resume the held request: {error}"));
                }
            }
        }
        let store = recorded.store();
        if self.conversation.current.is_none()
            && self.conversation.resume.is_none()
            && let Ok(Some(value)) = store.continuation(thread)
            && let Some(current) = continuation_of(&value, &recorded.repository_id)
        {
            if value["mode_chosen"] == true && !self.approval.chosen {
                let session = &current.session;
                self.approval.mode = session.mode.clone();
                self.approval.modes = current.modes.clone();
                self.approval.route = Some(format!("{}/{}", session.agent, session.model));
                self.approval.chosen = true;
            }
            self.conversation.current = Some(current);
        }
        if self.conversation.turns.is_empty()
            && let Ok(turns) = store.transcript(thread)
        {
            for (user, agent) in turns {
                self.conversation.remember(&user, &agent);
            }
        }
        let _ = store.reconcile_side_seats(thread);
        self.conversation.development_team = store.project_team_size(thread).unwrap_or_default();
        if let Ok(Some(plan)) = store.management(thread)
            && let Ok(plan) = serde_json::from_str(&plan)
        {
            self.manager.plan = Some(plan);
        }
        if let Ok(trials) = store.merges(thread) {
            self.manager.trials = trials;
        }
        drop(store);
        self.restore_follow(thread);
    }

    /// Deliver one request's results with its own history and interruption scope.
    fn completion_message(&mut self) -> Message {
        let current = self.background.request;
        let scope = self
            .results
            .iter()
            .map(|report| report.post.request)
            .chain(self.background.outcomes.iter().map(|(scope, _, _)| *scope))
            .find(|scope| !self.background.suspended.contains(scope))
            .unwrap_or(current);
        self.report_scope = Some(scope);
        let (finished, deferred): (Vec<_>, Vec<_>) = std::mem::take(&mut self.results)
            .into_iter()
            .partition(|report| {
                report.post.request == scope && !self.background.suspended.contains(&scope)
            });
        self.results = deferred;
        let paused = self.background.paused();
        let stopped = if paused || scope != current {
            Vec::new()
        } else {
            std::mem::take(&mut self.stopped)
        };
        self.helper_descriptor = finished.first().map(|f| f.descriptor.clone());
        self.hired.extend(
            finished
                .iter()
                .filter(|f| matches!(f.ending, background::Ending::Finished))
                .filter_map(|f| f.post.role.as_ref().map(|r| r.name.to_string())),
        );
        let names: Vec<&str> = finished.iter().map(|f| f.name.as_str()).collect();
        self.view.note(&if names.is_empty() {
            "waking the lead with what arrived".to_owned()
        } else {
            format!("handing back what {} reported", names.join(", "))
        });
        let mut text = background::completion(&finished);
        // In a window or on a phone each report stands in the conversation under its author's
        // name; a terminal shows the lead's words alone.
        if self.headless && finished.iter().any(|f| !f.result.is_empty()) {
            text.push_str(
                "\n\nThe person has already read each report above in the conversation, under \
                 its author's name. Do not retell them: say what they add up to, what you decided \
                 and what happens next.",
            );
        }
        for note in stopped {
            text = format!("{text}\n\n{note}");
        }
        let (mut parts, origin) = if paused || scope != current {
            (Vec::new(), "mail")
        } else {
            self.manager.take()
        };
        let mut merge_report = false;
        self.background.outcomes.retain(|(owner, note, _)| {
            if *owner == scope && !self.background.suspended.contains(owner) {
                parts.push(note.clone());
                merge_report = true;
                false
            } else {
                true
            }
        });
        // What a routine's helpers said is still that routine's turn: read-only, nobody at the
        // keyboard, and the report the keeper tells.
        let routine = self.recorded.as_ref().is_some_and(|r| {
            r.thread
                .as_deref()
                .is_some_and(|thread| r.store().firing_waiting(thread).unwrap_or(false))
        });
        for part in parts {
            text = if text.is_empty() {
                part
            } else {
                format!("{text}\n\n{part}")
            };
        }
        Message {
            checkpoint: None,
            text: if scope == current {
                with_corrections(&text, &self.corrections)
            } else {
                let history = self
                    .previous_requests
                    .get(&scope)
                    .map_or("", |context| context.0.as_str());
                with_corrections(&text, history)
            },
            attachments: vec![],
            queued: None,
            steering_offer: None,
            prequeued: false,
            steps: Steps::Solo,
            from_helpers: true,
            origin: Some(if routine {
                "routine"
            } else if finished.is_empty() && merge_report {
                "merge"
            } else if finished.is_empty() {
                origin
            } else {
                "background"
            }),
        }
    }

    async fn run_report_or_turn(&mut self, message: Message) -> Result<()> {
        let Some(scope) = self
            .report_scope
            .take()
            .filter(|scope| *scope != self.background.request)
        else {
            return self.run_turn(message).await;
        };
        let current = std::mem::replace(&mut self.background.request, scope);
        let (corrections, request_turn) = self.previous_requests.remove(&scope).unwrap_or_default();
        let current_corrections = std::mem::replace(&mut self.corrections, corrections);
        let current_turn = self
            .recorded
            .as_mut()
            .and_then(|recorded| std::mem::replace(&mut recorded.request_turn, request_turn));
        let watch = self.background.watch.take();
        let plan = self.manager.plan.take();
        let persisting = self.persisting.take();
        let conversation = std::mem::take(&mut self.conversation);
        let lead = self.lead_name.clone();
        self.reporting_previous = true;
        let result = self.run_turn(message).await;
        self.reporting_previous = false;
        self.background.request = current;
        self.background.watch = watch;
        self.manager.plan = plan;
        self.persisting = persisting;
        self.conversation = conversation;
        self.lead_name = lead;
        self.previous_requests.insert(
            scope,
            (
                std::mem::replace(&mut self.corrections, current_corrections),
                self.recorded.as_mut().and_then(|recorded| {
                    std::mem::replace(&mut recorded.request_turn, current_turn)
                }),
            ),
        );
        result
    }

    /// The accounts line, read again at most every 30 seconds: the status row is redrawn on
    /// every key, and a snapshot changes when a probe runs, not when a key is pressed.
    fn accounts(&mut self) -> Option<Accounts> {
        let stale = self
            .accounts
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(30));
        if stale {
            self.accounts = Some((Instant::now(), standing(&self.config, self.store)));
        }
        self.accounts.as_ref().and_then(|(_, line)| line.clone())
    }

    fn refresh_status(&mut self, phase: Option<&str>) {
        // Only when idle: while a turn or a helper runs, the row names what is running, and an
        // account line in front of it would cut that off the 80-column row.
        let idle = phase.is_none() && self.background.is_empty();
        let accounts = if idle { self.accounts() } else { None };
        let muted = |text: &str| self.view.paint(MUTED, text);
        let mut parts = vec![muted(&format!("⏵⏵ {} (shift+tab)", self.approval.label()))];
        // A level other than the usual one is always in sight; `/level` changes it.
        if self.level != Level::Standard {
            parts.push(
                self.view
                    .paint(AGENT, &format!("{} · /level", self.level.label())),
            );
        }
        // What each account has left comes second, so a narrow row cuts the hints, not it. It is
        // one part of the row, its accounts joined by `│`. A window at 90% or more, or a cooldown,
        // is drawn in the warning colour.
        if let Some(accounts) = &accounts {
            let pieces: Vec<String> = accounts
                .iter()
                .map(|(part, attention)| {
                    let code = if *attention { WARN } else { AGENT };
                    self.view.paint(code, part)
                })
                .collect();
            parts.push(pieces.join(&muted(" │ ")));
        }
        // The refresh button: the glyph, which a click on it runs as `/usage`, and the command
        // named beside it for anyone who would rather type it.
        let usage = idle.then(|| {
            parts.push(muted("⟳ /usage"));
            parts.len() - 1
        });
        let mut tail = vec![];
        if !self.queue.is_empty() {
            tail.push(format!("{} queued", self.queue.len()));
        }
        match phase {
            Some(phase) => tail.push(format!("{phase} · esc to interrupt")),
            // The row is one line of the terminal: with sub-agents to count, "to finish" goes.
            None if !self.background.is_empty() => tail.push(match self.background.tasks() {
                0 => format!(
                    "✻ Waiting for {} to finish",
                    team_members_label(self.background.len())
                ),
                1 => format!(
                    "✻ Waiting for {} · 1 sub-agent",
                    team_members_label(self.background.len())
                ),
                n => format!(
                    "✻ Waiting for {} · {n} sub-agents",
                    team_members_label(self.background.len())
                ),
            }),
            None if accounts.is_none() => tail.push("/help for commands".into()),
            None => {}
        }
        for text in tail {
            parts.push(muted(&text));
        }
        let separator = muted(" · ");
        let limit = self.view.term.columns().saturating_sub(1);
        let joined = parts.join(separator.as_str());
        // Where the button sits, when the whole row fits: a button the row cuts off is not one.
        self.view.term.usage_at = usage.and_then(|index| {
            if visible_width(&joined) > limit {
                return None;
            }
            let before = match index {
                0 => 0,
                _ => {
                    visible_width(&parts[..index].join(separator.as_str()))
                        + visible_width(separator.as_str())
                }
            };
            Some((before + 1, before + visible_width("⟳ /usage")))
        });
        self.view.term.status = fit(&joined, limit);
        self.view.term.threads = self.thread_row();
        self.view.term.render();
    }

    /// The members' threads in one row, pinned above the input: `💬 spec ● 3 │ explorer ✓ 1 @`,
    /// a running member marked `●`, one that finished `✓`, its replies, and `@` where something
    /// waits on the person. Empty, and so no row, while the conversation has no members.
    fn thread_row(&self) -> String {
        let mut shown: Vec<String> = vec![];
        let mut named: BTreeSet<String> = BTreeSet::new();
        if let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Ok(members) = recorded.store().members(thread)
        {
            for member in members {
                let running = member.live
                    || self
                        .background
                        .helpers
                        .iter()
                        .any(|h| h.name == member.name);
                let replies = member.replies.max(
                    self.threads
                        .get(&member.name)
                        .map_or(0, |t| t.replies as i64),
                );
                let mut text = format!("{} {}", member.name, if running { "●" } else { "✓" });
                if replies > 0 {
                    text.push_str(&format!(" {replies}"));
                }
                if member.needs.is_some() {
                    text.push_str(" @");
                }
                named.insert(member.name);
                shown.push(text);
            }
        }
        for helper in &self.background.helpers {
            if !named.contains(&helper.name) {
                shown.push(
                    match self.threads.get(&helper.name).map_or(0, |t| t.replies) {
                        0 => format!("{} ●", helper.name),
                        replies => format!("{} ● {replies}", helper.name),
                    },
                );
            }
        }
        if shown.is_empty() {
            return String::new();
        }
        let line = format!("💬 {}", shown.join(" │ "));
        self.view.paint(
            MUTED,
            &fit(&line, self.view.term.columns().saturating_sub(1)),
        )
    }
}

/// Members of the conversation that are not running now, oldest first.
fn ended_names(
    recorded: Option<&Recorded>,
    background: &background::Background<'_>,
) -> Vec<String> {
    let Some(recorded) = recorded else {
        return vec![];
    };
    let Some(thread) = &recorded.thread else {
        return vec![];
    };
    recorded
        .store()
        .members(thread)
        .map(|members| {
            members
                .into_iter()
                .filter(|m| !background.helpers.iter().any(|h| h.name == m.name))
                .map(|m| m.name)
                .collect()
        })
        .unwrap_or_default()
}

/// What one member's thread has held in this session.
#[derive(Default)]
struct ThreadStat {
    replies: usize,
}

/// The `@name` being typed at the cursor, with where it starts, when it is one a member could
/// be: not a path, which has a `/` or a `.` in it.
fn mention_word(term: &Term) -> Option<(usize, String)> {
    let line = term.prompt.text();
    let cursor = term.prompt.cursor;
    let start = line[..cursor]
        .rfind(char::is_whitespace)
        .map_or(0, |index| index + 1);
    let word = line[start..cursor].strip_prefix('@')?;
    word.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .then(|| (start, word.to_owned()))
}

/// The members matching what follows an `@`, as the rows above the input. A name or the
/// agent running it that starts with what was typed is a match.
fn suggest_mentions(term: &mut Term) -> bool {
    let Some((_, typed)) = mention_word(term) else {
        term.mention_pick.clear();
        return false;
    };
    let typed = typed.to_ascii_lowercase();
    let matching: Vec<(String, String)> = term
        .mention_names
        .iter()
        .filter(|(name, about)| {
            name.to_ascii_lowercase().starts_with(&typed)
                || about.to_ascii_lowercase().starts_with(&typed)
        })
        .cloned()
        .collect();
    if matching.is_empty() {
        term.mention_pick.clear();
        return false;
    }
    term.selected = term.selected.min(matching.len() - 1);
    let paint = |code: &str, text: &str| {
        if term.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    };
    let column = matching
        .iter()
        .map(|(name, _)| width_of(name))
        .max()
        .unwrap_or(0)
        + 4;
    term.suggestions = matching
        .iter()
        .enumerate()
        .map(|(index, (name, about))| {
            let shade = if index == term.selected { BRAND } else { MUTED };
            let (head, tail) = name.split_at(typed.len().min(name.len()));
            format!(
                "  {}{}{}{}{}",
                paint(BOLD, "@"),
                paint(BOLD, head),
                paint(shade, tail),
                " ".repeat(column.saturating_sub(width_of(name))),
                paint(shade, about)
            )
        })
        .collect();
    term.mention_pick = matching.into_iter().map(|(name, _)| name).collect();
    true
}

/// Command candidates for what has been typed, as the rows drawn above the input. Only while
/// the command itself is being typed: past the first space the rest is that command's argument.
fn suggest(term: &mut Term) {
    if suggest_mentions(term) {
        return;
    }
    let typed = term
        .prompt
        .text()
        .strip_prefix('/')
        .filter(|rest| !rest.contains(char::is_whitespace))
        .map(str::to_owned);
    let Some(typed) = typed else {
        term.suggestions.clear();
        return;
    };
    let matching: Vec<&Command> = COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(&typed) || c.aliases.iter().any(|a| a.starts_with(&typed)))
        .collect();
    if matching.is_empty() {
        term.suggestions.clear();
        return;
    }
    term.selected = term.selected.min(matching.len() - 1);
    let paint = |code: &str, text: &str| {
        if term.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    };
    let names: Vec<String> = matching
        .iter()
        .map(|c| format!("/{} {}", c.name, c.usage).trim_end().to_owned())
        .collect();
    let column = names.iter().map(|n| width_of(n)).max().unwrap_or(0) + 2;
    term.suggestions = matching
        .iter()
        .zip(&names)
        .enumerate()
        .map(|(index, (command, name))| {
            // The characters already typed are the reason this row is here; show which.
            let (head, tail) = name.split_at(typed.len() + 1);
            let padding = " ".repeat(column.saturating_sub(width_of(name)));
            format!(
                "  {}{}{}{}",
                paint(BOLD, head),
                paint(if index == term.selected { BRAND } else { MUTED }, tail),
                padding,
                paint(
                    if index == term.selected { BRAND } else { MUTED },
                    command.about
                )
            )
        })
        .collect();
}

/// Turns a key into an action, editing the pinned input line as it goes.
fn press(term: &mut Term, key: Key, root: &Path) -> Action {
    // Up and Down move through open candidates rather than through history, and typing
    // anything else changes what is being matched, so the selection starts again.
    let picking = !term.suggestions.is_empty();
    let navigating = picking && matches!(key, Key::Up | Key::Down);
    match key {
        Key::PipeLine(text, _) => {
            paste(term, &text, root);
            let mut action = press(term, Key::Enter, root);
            if let Action::Send(message) = &mut action {
                message.prequeued = steerable(message);
            }
            return action;
        }
        Key::Queued {
            turn,
            text,
            files,
            origin,
        } => {
            // A message written elsewhere (the window, `orochi threads send`) names files the
            // way a typed one does, so its `@path`s are attached the way a typed one's are, and
            // the files it was sent with as pasted paths are.
            let mut prompt = Prompt::default();
            prompt.insert(&text);
            if origin != Some("message_reply") {
                resolve_references(&mut prompt, root);
            }
            for file in &files {
                if let Some(path) = file.to_str() {
                    prompt.insert(" ");
                    if attach(&mut prompt, path, root).is_none() {
                        prompt.backspace();
                    }
                }
            }
            let (text, attachments) = prompt.take();
            return Action::Send(Message {
                checkpoint: None,
                queued: Some(turn),
                steering_offer: None,
                prequeued: false,
                text,
                attachments,
                steps: Steps::Auto,
                from_helpers: false,
                origin,
            });
        }
        Key::Char(c) => term.prompt.insert(&c.to_string()),
        Key::Paste(text) => return paste(term, &text, root),
        // Enter takes the highlighted candidate unless what is typed is already a command,
        // so `/new` still sends on the first Enter rather than needing a second.
        Key::Enter
            if picking
                && !COMMANDS.iter().any(|c| {
                    let typed = term.prompt.text().trim_start_matches('/');
                    c.name == typed || c.aliases.contains(&typed)
                })
                // A name typed out in full is sent, as a command is.
                && !mention_word(term)
                    .is_some_and(|(_, typed)| term.mention_pick.contains(&typed)) =>
        {
            accept(term);
        }
        Key::Enter => {
            let text = term.prompt.text().to_owned();
            if text.ends_with('\\') {
                term.prompt.backspace();
                term.prompt.insert("\n");
            } else if !text.trim().is_empty() || !term.prompt.attachments.is_empty() {
                resolve_references(&mut term.prompt, root);
                let (text, attachments) = term.prompt.take();
                return Action::Send(Message {
                    checkpoint: None,
                    queued: None,
                    steering_offer: None,
                    prequeued: false,
                    text,
                    attachments,
                    steps: Steps::Auto,
                    from_helpers: false,
                    origin: None,
                });
            }
        }
        Key::Backspace => term.prompt.backspace(),
        Key::Delete => term.prompt.delete(),
        Key::Left => term.prompt.left(),
        Key::Right => term.prompt.right(),
        Key::Up if navigating => {
            term.selected = (term.selected + term.suggestions.len() - 1) % term.suggestions.len();
        }
        Key::Down if navigating => {
            term.selected = (term.selected + 1) % term.suggestions.len();
        }
        Key::Up => term.prompt.recall(true),
        Key::Down => term.prompt.recall(false),
        Key::Home => term.prompt.home(),
        Key::End => term.prompt.end(),
        Key::KillLine => term.prompt.kill_line(),
        Key::KillWord => term.prompt.kill_word(),
        Key::Clear
        | Key::CtrlX
        | Key::Stop(_)
        | Key::InterruptIdle
        | Key::InterruptTurn(_)
        | Key::StopSeat { .. }
        | Key::StopRequest(_)
        | Key::Click { .. } => {}
        Key::Tab if picking => accept(term),
        Key::Tab => complete(term, root),
        Key::ShiftTab => return Action::Cycle,
        Key::Escape => return Action::Escape,
        Key::Interrupt => return Action::Interrupt,
        Key::CtrlD if term.prompt.text().is_empty() => return Action::Exit,
        Key::CtrlD => term.prompt.delete(),
        Key::Eof => {
            if term.prompt.text().is_empty() {
                return Action::Quit;
            }
        }
    }
    if !navigating {
        term.selected = 0;
    }
    suggest(term);
    term.render();
    Action::None
}

/// Takes the highlighted candidate, leaving the cursor where its argument goes.
fn accept(term: &mut Term) {
    if let Some(name) = term.mention_pick.get(term.selected).cloned()
        && let Some((start, _)) = mention_word(term)
    {
        let cursor = term.prompt.cursor;
        let mut buffer = term.prompt.text().to_owned();
        buffer.replace_range(start..cursor, &format!("@{name} "));
        term.prompt.cursor = start + name.len() + 2;
        term.prompt.buffer = buffer;
        term.mention_pick.clear();
        return;
    }
    let Some(command) = COMMANDS
        .iter()
        .filter(|c| {
            let typed = term.prompt.text().trim_start_matches('/');
            c.name.starts_with(typed) || c.aliases.iter().any(|a| a.starts_with(typed))
        })
        .nth(term.selected)
    else {
        return;
    };
    term.prompt.buffer = format!("/{} ", command.name);
    term.prompt.cursor = term.prompt.buffer.len();
}

const IMAGE_TYPES: [(&str, &str); 6] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("bmp", "image/bmp"),
];

/// A dropped or pasted path becomes an attachment tag; anything else is inserted as text.
fn paste(term: &mut Term, text: &str, root: &Path) -> Action {
    let candidate = text.trim().trim_matches(['"', '\'']);
    if !candidate.is_empty()
        && !candidate.contains('\n')
        && attach(&mut term.prompt, candidate, root).is_some()
    {
        term.prompt.insert(" ");
        term.render();
        return Action::None;
    }
    term.prompt.insert(text);
    term.render();
    Action::None
}

/// Attaches an existing file, inserting `[Image #1]` or `[File #1]` where the cursor is.
fn attach(prompt: &mut Prompt, path: &str, root: &Path) -> Option<()> {
    let expanded = match path.strip_prefix("~/") {
        Some(rest) => Path::new(&std::env::var("HOME").ok()?).join(rest),
        None => Path::new(path).to_path_buf(),
    };
    let full = if expanded.is_absolute() {
        expanded
    } else {
        root.join(expanded)
    };
    let metadata = std::fs::metadata(&full).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ATTACHMENT_BYTES {
        return None;
    }
    let image = IMAGE_TYPES.iter().any(|(extension, _)| {
        full.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    });
    let count = prompt
        .attachments
        .iter()
        .filter(|a| a.image == image)
        .count()
        + 1;
    prompt.attach(Attachment {
        tag: format!("[{} #{count}]", if image { "Image" } else { "File" }),
        name: full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_owned()),
        bytes: metadata.len(),
        image,
        path: full,
    });
    Some(())
}

/// A file sent from somewhere other than this terminal (the window), as the attachment a pasted
/// path would have made, or why it cannot be one. Its tag is written by `attach` when the
/// console takes the message.
pub fn file_attachment(path: &Path) -> anyhow::Result<Attachment> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| anyhow::anyhow!("{} cannot be read: {error}", path.display()))?;
    anyhow::ensure!(metadata.is_file(), "{} is not a file", path.display());
    anyhow::ensure!(
        metadata.len() <= MAX_ATTACHMENT_BYTES,
        "{} is larger than {} MB",
        path.display(),
        MAX_ATTACHMENT_BYTES / (1024 * 1024)
    );
    Ok(Attachment {
        tag: String::new(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        bytes: metadata.len(),
        image: IMAGE_TYPES.iter().any(|(extension, _)| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(extension))
        }),
        path: path.to_path_buf(),
    })
}

/// Turns every `@path` that names a readable file into an attachment tag.
fn resolve_references(prompt: &mut Prompt, root: &Path) {
    let words: Vec<String> = prompt
        .text()
        .split_whitespace()
        .filter_map(|word| word.strip_prefix('@').map(str::to_owned))
        .collect();
    for word in words {
        let Some(start) = prompt.text().find(&format!("@{word}")) else {
            continue;
        };
        prompt.cursor = start;
        prompt
            .buffer
            .replace_range(start..start + word.len() + 1, "");
        if attach(prompt, &word, root).is_none() {
            prompt.insert(&format!("@{word}"));
        }
    }
    prompt.end();
}

/// Tab: complete a `/command` at the start of the line, or an `@path` into an attachment.
fn complete(term: &mut Term, root: &Path) {
    let line = term.prompt.text().to_owned();
    let cursor = term.prompt.cursor;
    let start = line[..cursor]
        .rfind(char::is_whitespace)
        .map_or(0, |index| index + 1);
    let word = &line[start..cursor];
    if let Some(typed) = word.strip_prefix('/').filter(|_| start == 0) {
        let matching: Vec<_> = COMMANDS
            .iter()
            .filter(|c| c.name.starts_with(typed))
            .collect();
        match matching.as_slice() {
            [command] => {
                term.prompt.buffer = format!("/{} ", command.name);
                term.prompt.cursor = term.prompt.buffer.len();
            }
            [] => {}
            many => {
                let list: Vec<String> = many
                    .iter()
                    .map(|c| {
                        format!(
                            "  /{:<22} {}",
                            format!("{} {}", c.name, c.usage).trim_end(),
                            c.about
                        )
                    })
                    .collect();
                term.write(&format!("{}\n", list.join("\n")));
            }
        }
    } else if let Some(typed) = word.strip_prefix('@') {
        let (directory, prefix) = match typed.rfind('/') {
            Some(index) => (&typed[..=index], &typed[index + 1..]),
            None => ("", typed),
        };
        let base = if directory.starts_with('/') || directory.starts_with('~') {
            Path::new(directory).to_path_buf()
        } else {
            root.join(directory)
        };
        let mut names: Vec<String> = std::fs::read_dir(&base)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let hidden = name.starts_with('.') && !prefix.starts_with('.');
                (!hidden && name.starts_with(prefix)).then(|| {
                    if entry.path().is_dir() {
                        format!("{name}/")
                    } else {
                        name
                    }
                })
            })
            .collect();
        names.sort();
        match names.as_slice() {
            [name] => {
                let path = format!("{directory}{name}");
                term.prompt.buffer.replace_range(start..cursor, "");
                term.prompt.cursor = start;
                // A directory keeps the `@` so the next Tab can go deeper.
                if path.ends_with('/') || attach(&mut term.prompt, &path, root).is_none() {
                    term.prompt.insert(&format!("@{path}"));
                }
            }
            [] => {}
            many => {
                let list: Vec<_> = many.iter().take(20).cloned().collect();
                term.write(&format!("  {}\n", list.join("  ")));
            }
        }
    }
}

#[cfg(unix)]
fn raise_interrupt() {
    unsafe { libc::kill(libc::getpid(), libc::SIGINT) };
}
#[cfg(not(unix))]
fn raise_interrupt() {}

/// A known command (with an optional argument), or an unknown bare `/word`. Anything else, such
/// as `/usr/bin is missing`, is a message.
fn command(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim().strip_prefix('/')?;
    let (word, argument) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(word, argument)| (word, argument.trim()));
    let known = COMMANDS
        .iter()
        .any(|c| c.name == word || c.aliases.contains(&word));
    (!word.is_empty()
        && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        && (known || argument.is_empty()))
    .then_some((word, argument))
}

/// As Claude Code's permission prompt, with No last and on Esc.
const CHOICES: [&str; 3] = [
    "Yes",
    "Yes, and don't ask again this session",
    "No, and say what to do instead (esc)",
];
const NO: usize = 2;

/// The message without the `@lead` it opens with, when it is the lead it is for. The mention
/// only addressed the message; left in, a resumed lead read `@lead 返事して` as a mailbox note to
/// answer and went to read its mail (measured 2026-12-05). `None` when nothing opens with one,
/// or when nothing would be left.
pub fn without_lead_mention(text: &str, lead: &[&str]) -> Option<String> {
    let mut rest = text.trim_start();
    let mut stripped = false;
    while let Some(after) = rest.strip_prefix('@') {
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(after.len());
        let name = after[..end].trim_end_matches('.');
        if name.is_empty() || !lead.iter().any(|l| l.eq_ignore_ascii_case(name)) {
            break;
        }
        rest = after[name.len()..]
            .trim_start_matches([',', ':', '.', '、', '：'])
            .trim_start();
        stripped = true;
    }
    (stripped && !rest.trim().is_empty()).then(|| rest.trim_end().to_owned())
}

/// What the console says when a message moves the work's pace: the rung it moved between, or
/// only the way it went where the scorer is left to pick the level.
fn pace_line(pace: Pace, moved: Option<(&str, &str)>) -> String {
    match (pace, moved) {
        (Pace::Deeper, Some((from, to))) => format!("thinking harder · reasoning {from} → {to}"),
        (Pace::Faster, Some((from, to))) => format!("going faster · reasoning {from} → {to}"),
        (Pace::Deeper, None) => "thinking harder · asking for more than before".to_owned(),
        (Pace::Faster, None) => "going faster · asking for less than before".to_owned(),
    }
}

/// A JSON array of strings, as a recorded continuation keeps its lists; anything else is empty.
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn resume_development(task: &TaskDescriptor, request: &str) -> bool {
    let text = request.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if task.collaborative
        || matches!(
            task.task_type.as_str(),
            "small_edit" | "discussion" | "general"
        )
        || crate::router::profiler::solo_request(&text)
        || crate::router::profiler::status_only(&text)
    {
        return false;
    }
    let work = has(&[
        "実装",
        "改善",
        "修正",
        "対応して",
        "検証して",
        "テストして",
        "作って",
        "追加して",
        "作り直",
        "見直して",
        "分担",
        "直して",
        "開発を続",
        "作業を続",
        "仕上げて",
        "リファクタ",
        "implement ",
        "fix ",
        "test ",
        "develop ",
        "refactor ",
        "build ",
        "add ",
        "improve ",
        "continue the work",
    ]);
    if !work
        && (text.trim().ends_with(['?', '？'])
            || has(&[
                "状況",
                "進捗",
                "スクショ",
                "見せて",
                "どうやって",
                "説明して",
                "status",
                "what happened",
                "show me",
                "screenshot",
            ]))
    {
        return false;
    }
    work || task.long_horizon
        || task.requires_architecture_change
        || task.complexity >= crate::types::Complexity::Complex
}

/// A session as the store keeps it, for the conversation (`threads.continuation`) and for a
/// member (`seats.continuation`) alike.
fn continuation_json(c: &Continuation) -> Value {
    json!({
        "agent": c.session.agent, "model": c.session.model,
        "reasoning": c.session.reasoning, "mode": c.session.mode,
        "session_id": c.session.session_id, "run_id": c.run_id,
        "loadable": c.loadable, "modes": c.modes, "efforts": c.efforts,
        "kept": c.kept,
    })
}

fn continuation_of(value: &Value, repository: &str) -> Option<Continuation> {
    Some(Continuation {
        session: crate::types::SessionRecord {
            session_id: value["session_id"].as_str()?.to_owned(),
            repository_id: repository.to_owned(),
            agent: value["agent"].as_str()?.to_owned(),
            model: value["model"].as_str()?.to_owned(),
            reasoning: value["reasoning"].as_str().map(str::to_owned),
            mode: value["mode"].as_str().map(str::to_owned),
            cache_key: String::new(),
            updated_at: crate::types::now(),
            outcome: crate::types::Outcome::PartialSuccess,
        },
        run_id: value["run_id"].as_str().unwrap_or("").to_owned(),
        loadable: value["loadable"].as_bool().unwrap_or(false),
        modes: strings(&value["modes"]),
        efforts: strings(&value["efforts"]),
        kept: value["kept"].as_bool().unwrap_or(false),
    })
}

/// The member a turn is given to in the lead's place (`decision::dispatch`).
#[derive(Clone)]
struct Charge {
    name: String,
    title: String,
    /// Its last seat, where it has worked here before.
    continues: Option<String>,
    /// The seat it has in this turn, and what it answered.
    seat: Option<String>,
    said: Option<String>,
}

/// What the lead's conversation was while a member has the turn.
struct SetAside {
    conversation: Conversation,
    lead_name: Option<String>,
    warm: Option<scheduler::warm::Parked>,
}

fn is_bare_continuation(text: &str) -> bool {
    matches!(
        text.trim()
            .to_lowercase()
            .trim_end_matches(['。', '.', '!', '！']),
        "続き"
            | "続けて"
            | "続きを"
            | "続きをお願いします"
            | "continue"
            | "please continue"
            | "go on"
    )
}

/// A permission request waiting for an answer; the panel stays on screen, the loop keeps running.
struct Pending {
    answer: tokio::sync::oneshot::Sender<Option<String>>,
    allow: String,
    selected: usize,
    /// What was asked about, for the one line that records the answer.
    title: String,
    call: Value,
    /// A question of the agent's rather than a tool call to approve: its answers, as
    /// (option id, label). Skipping it stops nothing.
    question: Option<Vec<(String, String)>>,
}

/// The agents that may carry on work another agent could not finish: each enabled agent that
/// takes a task, other than `from`, whose account has room at `time`.
pub fn handover_candidates(
    config: &Config,
    runtime: &crate::types::RuntimeMap,
    from: Option<&str>,
    time: i64,
) -> Vec<String> {
    config
        .agents
        .iter()
        .filter(|a| {
            a.enabled
                && !a.routing_only
                && from.is_none_or(|from| a.id != from)
                && crate::scheduler::quota::available(runtime, &a.id, "*", time)
        })
        .map(|a| a.id.clone())
        .collect()
}

/// What a held request is stored as: its text and its attachments, as JSON.
pub fn held_request(text: &str, attachments: &[Attachment]) -> String {
    held_data(text, attachments).to_string()
}

fn held_data(text: &str, attachments: &[Attachment]) -> Value {
    let attachments: Vec<Value> = attachments
        .iter()
        .map(|a| {
            json!({
                "tag": a.tag,
                "path": a.path.to_string_lossy(),
                "name": a.name,
                "bytes": a.bytes,
                "image": a.image,
            })
        })
        .collect();
    json!({"text": text, "attachments": attachments})
}

/// The text and attachments a held request was stored as. A request stored as plain text (before
/// attachments were kept) is its text alone.
pub fn parse_held(raw: &str) -> (String, Vec<Attachment>) {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return (raw.to_owned(), vec![]);
    };
    let Some(text) = value["text"].as_str() else {
        return (raw.to_owned(), vec![]);
    };
    let attachments = value["attachments"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|a| {
                    Some(Attachment {
                        tag: a["tag"].as_str()?.into(),
                        path: std::path::PathBuf::from(a["path"].as_str()?),
                        name: a["name"].as_str()?.into(),
                        bytes: a["bytes"].as_u64()?,
                        image: a["image"].as_bool()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (text.to_owned(), attachments)
}

/// Requests held for the agents' limits, in this process. A host stays up while one waits, so
/// that it can resume, and a console that ends gives its hold up.
static HOLDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether a request is waiting for an agent's limit to lift in this process.
pub fn holding() -> bool {
    HOLDS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// Whether this process still has a turn of its own to begin: a persistent request that is not
/// finished, or reports the lead has not been given.
static CARRYING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Between two turns of one request nothing runs, for as long as the next one takes to begin. A
/// host whose program an update replaced must not stop listening in that moment: a stop or a
/// message sent during the rest of the work would reach nobody, and what Brain is about to
/// look at would be dropped.
pub fn carrying() -> bool {
    CARRYING.load(std::sync::atomic::Ordering::SeqCst)
}

/// Whether a message is a request of its own rather than a wake or a routine: the person's, or
/// one Orochi Brain gave the conversation. Brain's were left out until 2026-12-25: hours of work
/// it had handed over at the persistent level ended with one turn, and nobody carried it on.
/// Whether a reply ends in a question to whoever reads it, or says it is blocked.
pub(crate) fn ends_asking(reply: &str) -> bool {
    follow::asks(reply)
}

/// Brain's own document: its ways of handing over, how hand-overs came out by project and
/// what the teams that took them asked of a brief. A mirror, rewritten when it changed.
fn handing_document(
    ways: Option<&str>,
    learned: &crate::activity::assignments::Handovers,
) -> Option<String> {
    if ways.is_none() && learned.fared.is_empty() && learned.asked.is_empty() {
        return None;
    }
    let mut text = String::from(
        "# How Orochi Brain hands work over\n\nKept by Orochi from what Orochi Brain wrote down after work it handed to a project came back, and from how that work ended. It is written again whenever that changes, so an edit made here is replaced: to change how Orochi Brain hands work over, tell it.\n\n",
    );
    if let Some(ways) = ways {
        text.push_str(&format!("## Ways of handing over\n\n{ways}\n"));
    }
    if !learned.fared.is_empty() {
        text.push_str("## How hand-overs came out, by project\n\n");
        for (project, finished, counted, taken) in &learned.fared {
            let taken = if *taken > 0 {
                format!(", {taken} taken over by the person")
            } else {
                String::new()
            };
            text.push_str(&format!(
                "- {project}: {finished} of {counted} finished{taken}\n"
            ));
        }
        text.push('\n');
    }
    if !learned.asked.is_empty() {
        text.push_str("## What teams said a hand-over should have told them\n\n");
        for (project, need) in &learned.asked {
            text.push_str(&format!(
                "- {project}: {}\n",
                crate::context::bounded(need, 300)
            ));
        }
    }
    Some(text)
}

fn is_request(origin: Option<&str>) -> bool {
    matches!(
        origin,
        None | Some("project_launch" | follow::ORIGIN | follow::ANSWER)
    ) || from_brain(origin)
}

fn from_brain(origin: Option<&str>) -> bool {
    matches!(origin, Some("brain_team" | "brain_dispatch"))
}

impl Session<'_> {
    /// Tells Orochi Brain what became of the work it handed to this conversation, now that
    /// nothing here is running, waiting or about to go on. Whether something is still owed.
    fn report_to_brain(&self) -> bool {
        use crate::activity::assignments::Settled;
        let Some(recorded) = &self.recorded else {
            return false;
        };
        let Some(thread) = &recorded.thread else {
            return false;
        };
        let settled = recorded.store().settle_assignments(thread);
        let brains = match settled {
            Ok(Settled::Working) => return true,
            Ok(Settled::Told(brains)) => brains,
            Ok(Settled::Nothing) => return false,
            Err(error) => {
                tracing::debug!(%error, "work handed over by Orochi Brain was not reported");
                return false;
            }
        };
        if let Some(config) = self.options.config_path.clone() {
            let data = self.data.to_path_buf();
            tokio::task::spawn_blocking(move || {
                for brain in brains {
                    if let Err(error) = crate::projects::start_thread_host(&data, &config, &brain) {
                        tracing::debug!(%error, "Orochi Brain was not started for a result");
                    }
                }
            });
        }
        false
    }

    /// What a resident keeps between sessions, where this conversation is one's and it has
    /// changed since this session last said it.
    fn standing(&mut self) -> Option<String> {
        use std::hash::{Hash, Hasher};
        if !self.headless {
            return None;
        }
        let recorded = self.recorded.as_ref()?;
        let store = recorded.store();
        let resident = store.resident_for(recorded.thread.as_ref()?).ok()??;
        let text = crate::resident::standing(&store, &self.config, &resident);
        drop(store);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let sign = hasher.finish();
        (self.standing_told.replace(sign) != Some(sign)).then_some(text)
    }

    fn is_resident(&self) -> bool {
        self.headless
            && self.recorded.as_ref().is_some_and(|recorded| {
                recorded.thread.as_ref().is_some_and(|thread| {
                    recorded
                        .store()
                        .resident_for(thread)
                        .ok()
                        .flatten()
                        .is_some()
                })
            })
    }

    async fn run_turn(&mut self, mut message: Message) -> Result<()> {
        // A question to Orochi Brain that was answered elsewhere before Brain got to it.
        if let (Some(turn), Some(recorded)) = (&message.queued, &self.recorded)
            && recorded.store().turn_withdrawn(turn).unwrap_or(false)
        {
            return Ok(());
        }
        let written = message.text.clone();
        let mut resumed_request = None;
        // Whatever comes next takes the place of what Brain was going to say.
        // A routine of the same conversation comes between and leaves it as it is.
        let mut followed = match message.origin {
            Some("routine") => None,
            _ => self.take_follow(),
        };
        // What a helper or a merge brings back belongs to the request that was waiting.
        if message.from_helpers
            && self.persisting.is_none()
            && let Some(follow) = followed.take()
        {
            self.persisting = follow.resume();
        }
        // Settings edited in the window take effect for the next turn, without restarting
        // a conversation or changing the rules of helpers already running.
        // So do the MCP servers, skills and plugins every agent is given, whether the window
        // or an agent of this conversation (`extend`) changed them.
        if let Some(path) = &self.options.config_path
            && path.is_file()
            && let Ok(mut updated) = Config::load(path)
        {
            crate::plugins::apply(&mut updated, self.data);
            // The file does not hold what a gateway session passed for this thread.
            if let Some(thread) = &self.options.thread {
                crate::gateway::hosted::with_servers(&mut updated, self.data, thread);
            }
            if updated.org != self.config.org
                || updated.agents != self.config.agents
                || updated.mcp != self.config.mcp
                || updated.extensions != self.config.extensions
                || updated.profiles != self.config.profiles
                || updated.adaptive != self.config.adaptive
            {
                if updated.agents != self.config.agents {
                    self.accounts = None;
                }
                if updated.mcp != self.config.mcp {
                    self.signins.clear();
                }
                let fresh = Arc::make_mut(&mut self.config);
                fresh.org = updated.org;
                fresh.agents = updated.agents;
                fresh.mcp = updated.mcp;
                fresh.extensions = updated.extensions;
                fresh.profiles = updated.profiles;
                fresh.adaptive = updated.adaptive;
            }
        }
        if message.origin != Some("resume") {
            self.cancel_held();
        }
        if let Some(checkpoint) = &message.checkpoint {
            self.corrections
                .clone_from(&checkpoint.progress.user_updates);
            if let Some(recorded) = &mut self.recorded {
                recorded.request_turn = checkpoint
                    .request_turn
                    .clone()
                    .or_else(|| checkpoint.turn.clone());
            }
        }
        // The decision model may have stopped since the session began, and the VM with it.
        if !message.from_helpers {
            self.warm();
        }
        // A server added to `.mcp.json` since the last turn is asked about before this one uses
        // it, so nothing reaches a console turn undecided.
        self.review_repository_servers().await;
        // A message that names nobody is for whoever the decision model says takes it: a member it
        // answers, the one whose work it goes on with, a new one for a piece of work of its own,
        // and the lead for the rest and for anything unsure. `Some(None)` is a new member.
        let mut given: Option<Option<String>> = None;
        // Who takes it is decided next and may take seconds with nothing to show for them.
        let user_turn = matches!(message.origin, None | Some("message_reply"));
        let seen = |session: &Self, by: &str| {
            if let (Some(recorded), Some(turn)) = (&session.recorded, &message.queued)
                && user_turn
                && !message.from_helpers
            {
                recorded.store().seen(turn, by);
            }
        };
        seen(self, crate::activity::reactions::OROCHI);
        if !message.from_helpers && message.origin.is_none() {
            match self.taker(&message.text).await {
                Ok(Dispatch::Lead) => {}
                Ok(Dispatch::Reply(member)) => {
                    if self.hand_to_member(&member, &message) {
                        return Ok(());
                    }
                }
                Ok(Dispatch::Work(Some(member))) if !self.may_give() || self.elsewhere(&member) => {
                    if self.hand_to_member(&member, &message) {
                        return Ok(());
                    }
                }
                Ok(Dispatch::Work(member)) => given = Some(member),
                Err(()) => {
                    self.interrupt_startup(&message);
                    return Ok(());
                }
            }
        }
        if message.origin == Some("message_reply")
            && let (Some(recorded), Some(turn)) = (&self.recorded, &message.queued)
        {
            message.text = recorded
                .store()
                .lead_reply_prompt(turn, &message.text)
                .unwrap_or_else(|_| message.text.clone());
            message.origin = None;
        }
        // A bare "continue" is not a new small task. Restore the most recent substantive user
        // request before routing and prompting, including when the preceding turn was interrupted.
        if !message.from_helpers
            && is_bare_continuation(&message.text)
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Ok(requests) = {
                let store = recorded.store();
                store.recent_user_requests(thread)
            }
            && let Some((turn, request)) = requests.into_iter().find(|(_, text)| {
                let skip_status = self.config.adaptive.project_team
                    && self.conversation.development_team.is_some()
                    && crate::router::profiler::status_only(text);
                !(is_bare_continuation(text) || text.trim().is_empty() || skip_status)
            })
        {
            message.text = format!(
                "{}\n\nContinue the user's earlier request:\n{}",
                message.text,
                bounded(&request, USER_CHARS)
            );
            if let Ok(corrections) = recorded.store().user_corrections(&turn) {
                message.text = with_corrections(&message.text, &corrections);
            }
            // Whoever had it goes on with it.
            given = recorded.store().in_charge(&turn).ok().flatten().map(Some);
            resumed_request = Some(turn);
        }
        if let Some(checkpoint) = &message.checkpoint
            && let Some(turn) = checkpoint
                .request_turn
                .as_ref()
                .or(checkpoint.turn.as_ref())
            && let Some(recorded) = &self.recorded
        {
            given = recorded.store().in_charge(turn).ok().flatten().map(Some);
        }
        // `@lead` only says who the message is for; the lead is asked what follows it.
        let person = !message.from_helpers && message.origin.is_none();
        if person {
            self.followed = 0;
            self.answered = 0;
            self.left = 0;
            self.answering.heard();
        }
        let stopped = person && self.background.paused();
        let addressed = if message.from_helpers || message.origin.is_some() {
            None
        } else {
            let lead = self.lead_name.clone().unwrap_or_default();
            without_lead_mention(&message.text, &["lead", lead.as_str()])
        };
        let routine_instruction = self.routine_instruction(&message);
        // Carrying on after reading the answer is a (small) vote for how it was routed. Carrying
        // on after stopping it is not: that is usually the user adding what they forgot to say.
        // What the helpers hand back is Orochi's doing, not the user's: it says nothing about
        // the last answer, is no part of what the user said, and is routed by the turn that
        // started them rather than classified again.
        let mut task = if message.from_helpers {
            self.awaiting = None;
            self.helper_descriptor
                .take()
                .or_else(|| self.descriptor.clone())
                .unwrap_or_else(|| crate::router::profiler::profile(&message.text, self.root))
        } else {
            if let Some(Awaiting {
                run,
                interrupted: false,
            }) = self.awaiting.take()
            {
                let _ = self.store.feedback(&run, &Feedback::continued());
            }
            self.said.push_back(bounded(&message.text, USER_CHARS));
            while self.said.len() > SAID_MESSAGES {
                self.said.pop_front();
            }
            let asked = addressed
                .as_deref()
                .or(routine_instruction.as_deref())
                .unwrap_or(&message.text);
            match &given {
                Some(Some(member)) => seen(self, member),
                Some(None) => {}
                None => seen(self, "lead"),
            }
            // The row is the client's own: a terminal's message has none yet, and shows this
            // wait on its status line.
            if let (Some(recorded), Some(turn)) = (&self.recorded, &message.queued)
                && let Some(thread) = &recorded.thread
            {
                let _ = recorded.store().item(
                    thread,
                    turn,
                    None,
                    crate::activity::ItemKind::Stage,
                    None,
                    None,
                    crate::acp::Stage::Reading.key(),
                    None,
                );
            }
            let Some(task) = self.profile(asked).await else {
                self.interrupt_startup(&message);
                return Ok(());
            };
            task
        };
        self.sign_in_where_needed(
            &task,
            routine_instruction.as_deref().unwrap_or(&message.text),
        )
        .await;
        // A level Orochi raised for the last request ends with it: a question asked afterwards
        // is not the hours-long work that was.
        // What is said while that work is still open belongs to it, and so does "continue".
        self.owed |= from_brain(message.origin) || message.origin == Some("project_launch");
        let own = !message.from_helpers && (message.origin.is_none() || from_brain(message.origin));
        let goes_on = own
            && is_bare_continuation(&written)
            && (self.carried_last
                || self
                    .manager
                    .plan
                    .as_ref()
                    .is_some_and(|plan| !plan.open().is_empty()));
        if own {
            self.settle_level();
            self.carried_last = false;
        }
        // "Carry this through to the end", "just a quick look": the decision model screens what
        // the request says about how far to take it, an agent confirms it, and the conversation
        // moves to that level from this request on. Read by models, never by keyword.
        if !message.from_helpers
            && message.origin.is_none()
            && let Some(screened) = task.level
            && screened != self.level
        {
            let policies = Registry::load(self.data)?;
            match crate::decision::confirm_level(
                &self.config,
                &policies,
                self.store,
                self.root,
                &message.text,
            )
            .await
            {
                Ok(Some(level)) if level != self.level => self.set_level(level),
                Ok(_) => {}
                Err(error) => tracing::debug!(%error, "a level nobody confirmed is not acted on"),
            }
        }
        // Development membership survives intervening questions and a host restart.
        // Do not pay for a second agent for status, a lookup, a late report or a solo turn.
        if matches!(message.origin, Some("project_launch" | "brain_team"))
            || (message.origin.is_none()
                && !message.from_helpers
                && message.steps != Steps::Solo
                && task.collaborative
                && task.task_type != "discussion")
        {
            self.conversation.development_team = Some(
                task.seats
                    .unwrap_or(2)
                    .clamp(2, crate::router::roles::MAX_SEATS),
            );
        } else if self.config.adaptive.project_team
            && let Some(width) = self.conversation.development_team
            && !message.from_helpers
            && message.origin.is_none()
            && message.steps == Steps::Auto
            && self.level != Level::Light
            && self.feed.is_some()
            && resume_development(&task, &message.text)
        {
            let available = self
                .config
                .org
                .max_members
                .saturating_sub(self.background.helpers.len());
            if available >= 2 {
                task.collaborative = true;
                // A returning pair is a commitment to collaborate, not a fixed
                // budget. Re-evaluate larger groups against the new work.
                task.seats = (width == 3 && available >= 3).then_some(3);
            }
        }
        // A new project is hours of work and is carried through without being asked to be (the
        // user's direction 2026-12-18: a game is built with the model's own way of keeping at
        // it, Codex's `persistent`, not answered in one pass), and so is a whole product asked
        // for in a conversation, as the decision model reads it (2026-12-23: nobody should have
        // to think of a level). For that request only, and only from the standard level, so a
        // level the person chose stands.
        let whole = own
            && message.steps == Steps::Auto
            && !self.is_resident()
            && (task.whole || goes_on)
            && !crate::router::profiler::read_only_request(&message.text);
        if (whole || message.origin == Some("project_launch")) && self.level == Level::Standard {
            self.set_level(Level::Persistent);
            self.carried = true;
        }
        // What the person says to a request that waited goes on with that request.
        let waited = (own && message.steps == Steps::Auto)
            .then(|| {
                followed
                    .take()
                    .and_then(follow::Follow::resume)
                    .or_else(|| self.parked.take())
            })
            .flatten();
        if person {
            self.parked = None;
        }
        if waited.is_some() && self.level == Level::Standard {
            self.set_level(Level::Persistent);
            self.carried = true;
        }
        if self.carried {
            self.carried_last = true;
        }
        // Said while the work Orochi carries on is still open: added to it, not in its place.
        let carries_on = matches!(message.origin, Some(follow::ORIGIN | follow::ANSWER));
        let carrying = if carries_on {
            followed.and_then(follow::Follow::resume)
        } else if waited.is_some() {
            waited
        } else {
            (own && self.carried)
                .then(|| self.persisting.take())
                .flatten()
        };
        // A routine reads only, so a design → implement → review split would be three
        // read-only sessions in a row; its team sits beside it in one turn instead.
        let project_kickoff = matches!(message.origin, Some("project_launch" | "brain_team"));
        let resident_request = matches!(
            message.origin,
            None | Some(
                "greeting"
                    | crate::activity::assignments::ORIGIN
                    | crate::activity::assignments::EVENT
                    | crate::activity::assignments::ESCALATION
            )
        ) && self.is_resident();
        let steps = if let Some(checkpoint) = &message.checkpoint {
            checkpoint
                .team
                .as_ref()
                .map(|team| team.steps.clone())
                .unwrap_or_default()
        } else if message.from_helpers
            || message.origin == Some("routine")
            || project_kickoff
            || resident_request
        {
            vec![]
        } else {
            self.steps(&message, &task)
        };
        // A request the person makes at the persistent level is carried through to the end;
        // what Orochi itself sends on (a wake, the helpers' results) goes on with the same one.
        if !message.from_helpers && is_request(message.origin) {
            let old = self.background.request;
            if self
                .background
                .helpers
                .iter()
                .any(|helper| helper.post.request == old)
                || self.results.iter().any(|report| report.post.request == old)
                || self
                    .background
                    .waiting
                    .iter()
                    .any(|waiting| waiting.post.request == old)
                || self
                    .manager
                    .trial_scopes
                    .values()
                    .any(|(scope, _)| *scope == old)
                || self
                    .manager
                    .approval_scopes
                    .values()
                    .any(|scope| *scope == old)
                || !self.background.finish_deliveries.is_empty()
                || self
                    .background
                    .outcomes
                    .iter()
                    .any(|(scope, _, _)| *scope == old)
            {
                self.previous_requests.insert(
                    old,
                    (
                        std::mem::take(&mut self.corrections),
                        self.recorded
                            .as_ref()
                            .and_then(|recorded| recorded.request_turn.clone()),
                    ),
                );
            }
            if resumed_request.is_none()
                && carrying.is_none()
                && !carries_on
                && message.checkpoint.is_none()
                && !is_bare_continuation(&written)
            {
                // A saved plan belongs to the preceding assignment, even after a restart.
                self.manager.plan = None;
                if let Some(recorded) = &self.recorded
                    && let Some(thread) = &recorded.thread
                {
                    recorded.store().clear_management(thread)?;
                }
            }
            self.retired_routes
                .retain(|scope, _| self.previous_requests.contains_key(scope));
            self.background.request += 1;
            self.background.mcp_limits.insert(
                self.background.request,
                crate::router::mcp_intent::Restrictions::parse(&message.text),
            );
            self.corrections.clear();
            self.persisting = (self.level == Level::Persistent).then(|| {
                let mut descriptor = task.clone();
                if message.steps == Steps::Solo {
                    descriptor.seats = Some(1);
                }
                match carrying {
                    Some(mut open) => {
                        open.steered(&match carries_on {
                            true => {
                                format!("(Orochi Brain, in the person's place) {}", message.text)
                            }
                            false => message.text.clone(),
                        });
                        open
                    }
                    None => Persisting::new(&message.text, &descriptor, self.root),
                }
            });
            self.background.watch = None;
            self.baseline = (steps.is_empty()
                && message.steps == Steps::Auto
                && message.origin.is_none()
                && self.level == Level::Standard
                && self.config.manager.review_lines > 0
                && workflow::measured(&task)
                && !crate::router::profiler::solo_request(&message.text)
                && !crate::router::profiler::read_only_request(&message.text))
            .then(|| crate::context::mark_tree(self.root))
            .flatten()
            .map(|tree| workflow::Baseline {
                request: self.background.request,
                tree,
                task: task.clone(),
                text: message.text.clone(),
            });
        }
        // One user message is one turn, whatever it takes to answer: the phases and seats
        // below are places at that turn's table, not turns of their own.
        let as_written = Message {
            text: written,
            ..message.clone()
        };
        self.open_turn(&as_written, &task, &steps);
        if message.from_helpers
            && !self.reporting_previous
            && let Some(recorded) = &mut self.recorded
        {
            let next = recorded.turn.clone();
            if recorded.release_wake(next.as_deref())? && next.is_none() {
                self.stop_current_request();
                return Ok(());
            }
        }
        if !message.from_helpers
            && is_request(message.origin)
            && let Some(recorded) = &mut self.recorded
        {
            recorded.request_turn = resumed_request.or_else(|| recorded.turn.clone());
        }
        // Recorded as written; sent without the mention.
        if let Some(text) = addressed {
            message.text = text;
        }
        if person {
            self.hear_suspended_work(stopped);
        }
        let mut turn = scheduler::Turn {
            retired: self
                .retired_routes
                .remove(&self.background.request)
                .unwrap_or_default(),
            ..Default::default()
        };
        // Talking something over, planning it and working on it together are the lead's, however
        // it was read; so is what has since been raised to a level of its own.
        let asked = message.text.clone();
        let charge = given
            .filter(|_| {
                steps.is_empty()
                    && self.may_give()
                    && matches!(message.steps, Steps::Auto | Steps::Solo)
                    && !message.from_helpers
                    && !task.collaborative
                    && !task.whole
                    && !matches!(task.task_type.as_str(), "discussion" | "planning")
                    && !message
                        .queued
                        .as_deref()
                        .zip(self.recorded.as_ref())
                        .is_some_and(|(id, r)| r.store().acp_turn(id).unwrap_or(true))
            })
            .filter(|who| who.as_ref().is_none_or(|name| !self.elsewhere(name)))
            .and_then(|who| self.give_to(who, &task, &asked));
        let mut result = if steps.is_empty() {
            let result = self
                .execute(message.clone(), None, Some(task.clone()), &mut turn)
                .await;
            match &result {
                Err(error) => self.view.result(ERR, &format!("✗ {error:#}")),
                Ok((1, _))
                    if self.conversation.current.is_some() && turn.interruption.is_none() =>
                {
                    self.view
                        .note("/reroute picks another agent and keeps this conversation")
                }
                Ok(_) => {}
            }
            if let (Ok((0, reply)), Some(persisting)) = (&result, self.persisting.as_mut()) {
                persisting.heard(reply);
            }
            result.map(|(code, _)| code)
        } else {
            self.run_team(&mut message, steps, &task, &mut turn)
                .await
                .inspect_err(|error| self.view.result(ERR, &format!("✗ {error:#}")))
        };
        if matches!(result, Ok(0 | 1))
            && turn.interruption.is_none()
            && !turn.user_interrupted
            && !turn.user_followup_pending
            && !turn.pause_reports
            && !self.quit
            && !self.interrupt.interrupted()
        {
            // A look at how the work is going has nobody left to tell once it is done. Left
            // running, it held the end of a finished request for 220 s and kept the second
            // reading below from starting (measured 2026-12-23). Work that is carried on
            // keeps it: its lead is woken again.
            if self.persisting.is_none() && self.background.only_checks() {
                self.background.stop_all();
                while self.background.only_checks() {
                    let event = self.background.next().await;
                    self.helper_event(event);
                }
            }
            let before = result.as_ref().copied().unwrap_or(0);
            result = self.review_change(before, &mut turn).await;
        }
        if let Some(aside) = charge {
            self.take_back(aside, &asked);
        }
        if !turn.retired.is_empty() {
            self.retired_routes
                .insert(self.background.request, std::mem::take(&mut turn.retired));
        }
        if turn.user_interrupted || self.interrupt.interrupted() {
            self.suspend_work();
            result = Ok(130);
        } else if turn.user_followup_pending
            || turn.pause_reports
            || turn.interruption.is_some_and(|kind| {
                kind.stops_turn() || matches!(kind, ErrorKind::Authentication | ErrorKind::Timeout)
            })
        {
            // Reports stay available, but cannot revive a stopped or exhausted
            // lead, bypass a user decision, or overtake an unread correction.
            self.suspend_work();
            self.persisting = None;
        }
        let mut ended = None;
        let routine = message.origin == Some("routine");
        // A gateway request has an external owner. Once we return a final
        // response, only that owner can ask for another attempt.
        let external = message
            .queued
            .as_deref()
            .zip(self.recorded.as_ref())
            .is_some_and(|(id, r)| r.store().acp_turn(id).unwrap_or(true));
        if !external
            && !turn.user_followup_pending
            && !turn.pause_reports
            && matches!(result, Ok(1))
            && turn.interruption == Some(ErrorKind::RateLimit)
            && let Some(wake) = turn.quota_reset
        {
            message
                .checkpoint
                .get_or_insert_with(Default::default)
                .progress
                .include(&turn.unfinished);
            self.hold_for_quota(message, wake);
        } else if turn.interruption.is_some() || result.is_err() {
            // The scheduler has exhausted the usable replacements or stopped
            // at a user boundary. A persistent round must not restart the work.
            ended = self.persisting.take();
        }
        let failure = match turn.interruption {
            Some(ErrorKind::Authentication) => Some((
                "login_required",
                "Sign in with /login or orochi login, then continue.".to_owned(),
            )),
            Some(ErrorKind::Refusal) if external => {
                Some(("refusal", "Agent declined the request.".to_owned()))
            }
            Some(ErrorKind::TurnLimit) if external => Some((
                "turn_limit",
                "Agent reached the request limit for this turn.".to_owned(),
            )),
            Some(ErrorKind::RateLimit) if external => {
                Some(("rate_limit", "Usage limit reached.".to_owned()))
            }
            _ => result
                .as_ref()
                .err()
                .map(|error| ("turn_error", format!("{error:#}"))),
        };
        let reset = turn
            .quota_reset
            .map(|at| json!({"resetAt": at}).to_string());
        if let Some((kind, text)) = failure
            && let Some(recorded) = &self.recorded
            && let (Some(thread), Some(turn)) = (&recorded.thread, &recorded.turn)
        {
            let _ = recorded.store().item(
                thread,
                turn,
                None,
                crate::activity::ItemKind::Note,
                Some("failed"),
                Some(kind),
                &text,
                reset.as_deref(),
            );
        }
        let failed = self.recorded.as_ref().and_then(|r| r.turn.clone());
        let stopped = self.close_turn(match &result {
            Ok(0) => crate::activity::TurnState::Completed,
            Ok(130) => crate::activity::TurnState::Interrupted,
            _ => crate::activity::TurnState::Failed,
        });
        if let Some(stop) = stopped {
            if stop == crate::activity::TurnStop::Team {
                self.background.stop_request(self.background.request);
            }
            self.cancel_held();
            self.suspend_work();
            result = Ok(130);
        }
        if matches!(result, Ok(scheduler::INCOMPLETE_EXIT)) {
            self.incomplete_request = true;
        }
        // A failed evaluation counts as a round that moved nothing.
        match &result {
            // Stopped is never failed, whatever the turn had come to: nothing goes on with it.
            Ok(130) => {
                if self.persisting.take().is_some() {
                    self.view
                        .note("stopped · the persistent level will not carry this request on");
                }
            }
            Ok(0) => {
                if self.persisting.is_none()
                    && !external
                    && !routine
                    && !self.reporting_previous
                    && !turn.user_followup_pending
                    && !turn.pause_reports
                    && self.waiting.is_none()
                {
                    let talk = matches!(task.task_type.as_str(), "discussion" | "planning");
                    self.plan_answer(failed, talk, ended);
                }
            }
            _ => {
                if let Some(persisting) = self.persisting.as_mut() {
                    persisting.failed = true;
                    persisting.checks = failed
                        .as_deref()
                        .zip(self.recorded.as_ref())
                        .and_then(|(turn, r)| follow::failed_checks(&r.store(), turn).ok())
                        .filter(|text| !text.is_empty());
                } else if !external
                    && !self.reporting_previous
                    && !turn.user_followup_pending
                    && !turn.pause_reports
                    && self.waiting.is_none()
                    && !routine
                {
                    let kind = match &result {
                        Err(_) => Some(turn.interruption.unwrap_or(ErrorKind::Unavailable)),
                        Ok(_) => turn.interruption,
                    };
                    self.plan_follow_up(failed, kind, ended);
                }
            }
        }
        self.refresh_status(None);
        result.map(|_| ())
    }

    fn suspend_work(&mut self) {
        self.interrupt = crate::interrupt::mark();
        let request = self.background.request;
        self.background.suspended.insert(request);
        self.manager.invalidate_approvals(request);
        self.background.watch = None;
        let mut released = Vec::new();
        self.background.waiting.retain(|waiting| {
            if waiting.post.request != request {
                return true;
            }
            for result in &waiting.results {
                self.background.held_results.push(result.clone());
            }
            released.push(waiting.name.clone());
            false
        });
        for name in released {
            self.background.org.remove(&name);
        }
    }

    fn stop_current_request(&mut self) {
        self.take_follow();
        self.parked = None;
        if !self.team_working() && self.waiting.is_none() && self.persisting.is_none() {
            self.interrupt = crate::interrupt::mark();
            return;
        }
        self.cancel_held();
        self.persisting = None;
        self.suspend_work();
        if let Some(feed) = &self.feed {
            let env = self.env();
            let scope = self.background.request;
            team_finish::cancel_scope(
                feed,
                &mut self.background,
                &env,
                self.recorded.as_ref(),
                &mut self.results,
                scope,
            );
        }
    }

    fn hear_suspended_work(&mut self, stopped: bool) {
        let (deferred, ready): (Vec<_>, Vec<_>) = std::mem::take(&mut self.results)
            .into_iter()
            .partition(|report| self.background.suspended.contains(&report.post.request));
        self.results = ready;
        if stopped {
            self.background.held_results.append(&mut self.stopped);
        }
        self.background.outcomes.retain(|(scope, note, _)| {
            if self.background.suspended.contains(scope) {
                self.background.held_results.push(note.clone());
                false
            } else {
                true
            }
        });
        if !deferred.is_empty() {
            self.background
                .held_results
                .push(background::completion(&deferred));
        }
        if !self.background.held_results.is_empty() {
            let notes = std::mem::take(&mut self.background.held_results).join("\n\n");
            let held = format!(
                "Results held after the user stopped work. Recheck each against the current request before integrating.\n\n{notes}"
            );
            let pending = self.conversation.pending.take();
            self.conversation.pending = Some(
                pending.map_or_else(|| held.clone(), |pending| format!("{held}\n\n{pending}")),
            );
        }
    }

    fn set_level(&mut self, level: Level) {
        self.carried = false;
        self.record_level(level);
        self.view
            .note(&format!("level: {} · {}", level.label(), level.describe()));
        self.refresh_status(None);
    }

    /// Between turns the questions are the helpers'.
    fn answer_questions(&mut self) {
        if self.headless
            && !self.background.is_empty()
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
        {
            self.answering.look(
                &self.config,
                self.level,
                &recorded.activity,
                thread,
                (self.root, self.data),
                self.options.config_path.as_deref(),
            );
        }
    }

    /// A level Orochi raised itself ends with the work it was raised for. Left in the thread, a
    /// host started later would take it for the person's choice.
    fn settle_level(&mut self) {
        let goes_on = self.follow.as_ref().is_some_and(|f| f.open.is_some());
        if self.carried && self.persisting.is_none() && !goes_on {
            self.carried = false;
            if self.level == Level::Persistent {
                self.record_level(Level::Standard);
                self.refresh_status(None);
            }
        }
    }

    fn record_level(&mut self, level: Level) {
        self.level = level;
        if let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Err(error) = recorded.store().set_level(thread, level)
        {
            tracing::debug!(%error, "level not recorded");
        }
        if level != Level::Persistent {
            self.persisting = None;
        }
    }

    /// `/level`: Codex's reasoning picker, for how far Orochi takes a request.
    async fn run_level_menu(&mut self) {
        if !std::mem::take(&mut self.level_menu) {
            return;
        }
        let width = Level::ALL
            .iter()
            .map(|l| l.label().len() + if *l == self.level { 10 } else { 0 })
            .max()
            .unwrap_or(0);
        let labels: Vec<String> = Level::ALL
            .iter()
            .map(|l| {
                let name = if *l == self.level {
                    format!("{} (current)", l.label())
                } else {
                    l.label().to_owned()
                };
                format!("{name:<width$}   {}", l.describe())
            })
            .collect();
        let options: Vec<&str> = labels.iter().map(String::as_str).collect();
        let current = Level::ALL
            .iter()
            .position(|l| *l == self.level)
            .unwrap_or(1);
        if let Some(choice) = self
            .choose(
                vec!["How far should Orochi take each request?".into()],
                &options,
                current,
            )
            .await
        {
            self.set_level(Level::ALL[choice]);
        }
    }

    /// The persistent level's next round, or `None` (and the reason said) when it is over.
    fn keep_going(&mut self) -> Option<Message> {
        if self.level != Level::Persistent {
            self.persisting = None;
            return None;
        }
        let persisting = self.persisting.as_mut()?;
        // A task the person asked for is open work, whether or not the plan names it yet.
        let tasks = self
            .recorded
            .as_ref()
            .and_then(|r| Some(r.store().tasks(r.thread.as_ref()?).unwrap_or_default()))
            .unwrap_or_default();
        let plan = match self.manager.plan.clone() {
            Some(plan) => Some(plan.with_tasks(&tasks)),
            None => {
                Some(manager::Plan::default().with_tasks(&tasks)).filter(|p| !p.plan.is_empty())
            }
        };
        let tree = crate::context::progress_fingerprint(self.root);
        let limit = Duration::from_secs(self.config.scheduler.persist_total_secs);
        let decision = persisting.next(plan.as_ref(), tree, limit);
        let decision = match decision {
            Round::Blocked | Round::Wait(_) => {
                let until = match decision {
                    Round::Wait(until) => Some(until),
                    _ => None,
                };
                let open = self.persisting.take()?;
                let line = match until {
                    _ if self.plan_persisting(open, until) => return None,
                    Some(_) => {
                        "persistent level · the lead waits for something to finish; say when to go on"
                    }
                    None => "persistent level · the lead is blocked and says what it needs",
                };
                Round::Stop(line.into())
            }
            decided => decided,
        };
        let text = match decision {
            Round::Blocked | Round::Wait(_) => return None,
            Round::Stop(reason) => {
                // The level ends here; whether what was asked is done is still looked at.
                let open = self.persisting.take();
                self.view.note(&reason);
                self.note_in_thread(&reason);
                self.plan_left(open);
                return None;
            }
            Round::Go(text) => text,
        };
        let persisting = self.persisting.as_ref()?;
        let round = persisting.rounds;
        self.fresh_start = persisting.fresh;
        // Work that is carried on is never a talk: a request read as a discussion seated its
        // lead read-only, and the wake that told it to plan and carry on inherited that seat,
        // which could neither write nor keep a plan (the user's store, 2026-12-27).
        let mut carried = persisting.descriptor.clone();
        if carried.task_type == "discussion" {
            carried.task_type = "general".into();
            carried.collaborative = false;
            carried.seats = None;
        }
        self.helper_descriptor = Some(carried);
        let line = format!(
            "persistent level · round {round}: work is still open, the lead carries on{}",
            if self.fresh_start {
                " in a new session"
            } else {
                ""
            }
        );
        self.view.note(&line);
        Some(Message {
            checkpoint: None,
            text,
            attachments: vec![],
            queued: None,
            steering_offer: None,
            prequeued: false,
            steps: Steps::Solo,
            from_helpers: true,
            origin: Some("persist"),
        })
    }

    /// The headless host already claimed this message, even though no agent has a seat yet.
    fn interrupt_startup(&mut self, message: &Message) {
        if let (Some(turn), Some(recorded)) = (&message.queued, &self.recorded)
            && let Some(thread) = &recorded.thread
            && let Err(error) = recorded.store().finish_chat_turn(
                thread,
                turn,
                crate::activity::TurnState::Interrupted,
                false,
            )
        {
            tracing::warn!(%error, "could not close an interrupted turn");
        }
        self.view.result(WARN, "Interrupted");
        self.refresh_status(None);
    }

    /// Opens the conversation's thread if this is its first message, then the turn this
    /// message is. Failing to record never stops a turn from running.
    fn open_turn(&mut self, message: &Message, task: &TaskDescriptor, steps: &[usize]) {
        let context = SessionContext {
            root: self.root,
            store: self.store,
            overrides: &self.options.overrides,
            permission: self.approval.confirm.key(),
        };
        let steps_asked = match message.steps {
            Steps::Team => "team",
            Steps::Solo => "solo",
            Steps::Auto => "auto",
        };
        let Some(recorded) = &mut self.recorded else {
            return;
        };
        let opened = (|| -> Result<()> {
            let thread = recorded.thread(&context)?;
            // A message a client queued is already a row; writing another would show it twice.
            let turn = match &message.queued {
                Some(turn) => turn.clone(),
                None => recorded.store().queue_turn(
                    &thread,
                    &message.text,
                    &message.attachments,
                    steps_asked,
                    recorded.origin,
                )?,
            };
            if let Some(host) = &recorded.host {
                recorded.store().claim_turn(&turn, host)?;
            }
            recorded.store().turn_shape(
                &turn,
                (!steps.is_empty()).then_some("phases"),
                serde_json::to_string(task).ok().as_deref(),
            )?;
            if message.from_helpers {
                recorded
                    .store()
                    .turn_origin(&turn, message.origin.unwrap_or("background"))?;
                if message.origin == Some("routine") {
                    recorded.store().continue_firing(&thread, &turn)?;
                }
            } else if let Some(origin @ (follow::ORIGIN | follow::ANSWER)) = message.origin {
                recorded.store().turn_origin(&turn, origin)?;
            }
            recorded.turn = Some(turn);
            Ok(())
        })();
        if let Err(error) = opened {
            tracing::debug!(%error, "turn not recorded");
            recorded.turn = None;
        }
    }

    /// A seat row per place at this turn's table: the lead first, then the read-only seats
    /// beside it, in the order they take their places in the mailbox.
    fn seat_rows(
        &mut self,
        lead: &str,
        phase: Option<&str>,
        lead_read_only: bool,
        beside: &[Role],
        shape: &str,
    ) -> Vec<Option<crate::activity::SeatRef>> {
        let mut rows = vec![None; 1 + beside.len()];
        let Some(recorded) = &mut self.recorded else {
            return rows;
        };
        let (Some(thread), Some(turn)) = (recorded.thread.clone(), recorded.turn.clone()) else {
            return rows;
        };
        let _ = recorded.store().turn_shape(&turn, Some(shape), None);
        let seat = |ordinal: usize, role: &str, is_lead: bool, read_only: bool| {
            recorded
                .store()
                .create_seat(&turn, ordinal, role, is_lead, read_only, phase, None)
                .ok()
                .map(|seat| crate::activity::SeatRef {
                    thread: thread.clone(),
                    turn: turn.clone(),
                    seat,
                    store: recorded.activity.clone(),
                })
        };
        let charge = self.charge.as_mut().filter(|_| phase.is_none());
        rows[0] = seat(0, lead, charge.is_none(), lead_read_only);
        // A member with the turn is recorded as one the person is talking to: it answers in the
        // channel in its own name. The seat is the turn's own and not a background one.
        if let (Some(charge), Some(row)) = (charge, &rows[0]) {
            let store = recorded.store();
            let _ = store.seat_details(&row.seat, Some(&charge.title), false, "user-channel");
            let _ = store.seat_member(&row.seat, &charge.name, charge.continues.as_deref());
            charge.continues = Some(row.seat.clone());
            charge.seat = Some(row.seat.clone());
        }
        for (index, role) in beside.iter().enumerate() {
            rows[index + 1] = seat(index + 1, role.name, false, true);
            // A seat beside the lead is a member of the conversation, by its role.
            if let Some(row) = &rows[index + 1] {
                let _ = recorded.store().seat_member(&row.seat, role.name, None);
            }
        }
        rows
    }

    fn close_turn(
        &mut self,
        state: crate::activity::TurnState,
    ) -> Option<crate::activity::TurnStop> {
        // What this conversation is routed to, so `--continue` and a client can pick it up
        // where a process that has since exited left it.
        let current = self.conversation.current.as_ref().map(|c| {
            let mut kept = continuation_json(c);
            kept["mode_chosen"] = json!(self.approval.chosen && self.approval.mode.is_some());
            kept.to_string()
        });
        let recorded = self.recorded.as_mut()?;
        let mut stop = None;
        if let (Some(thread), Some(turn)) = (&recorded.thread, recorded.turn.take()) {
            let reserve = state == crate::activity::TurnState::Completed
                && self.persisting.is_some()
                && !self.reporting_previous
                && !self.background.paused();
            let finished = recorded
                .store()
                .finish_chat_turn(thread, &turn, state, reserve);
            match finished {
                Ok(control) => {
                    stop = control;
                    if reserve && control.is_none() {
                        recorded.reserved_wake = Some(turn);
                    }
                }
                Err(error) => tracing::warn!(%error, "turn not closed"),
            }
        }
        if let Some(thread) = &recorded.thread {
            let _ = recorded.store().reconcile_side_seats(thread);
        }
        if let (Some(thread), Some(current)) = (recorded.thread.clone(), current)
            && !self.reporting_previous
        {
            let _ = recorded.store().set_continuation(&thread, Some(&current));
        }
        stop
    }

    /// Lists what is remembered, with the ids `forget` takes. For looking, not for using:
    /// nothing here is needed for memory to work.
    fn memory(&mut self, argument: &str) {
        let Some(memory) = crate::memory::Memory::open(self.data, &self.config.memory) else {
            self.view.note("memory is off (memory.enabled = false)");
            return;
        };
        let Ok(repository) = memory.place(self.store, self.root) else {
            return;
        };
        let now = crate::types::now();
        if let Some(id) = argument.strip_prefix("forget").map(str::trim) {
            let result = match crate::memory::position(id) {
                Some((scope, position)) => memory.forget(scope, &repository, position, now),
                None => Ok(None),
            };
            match result {
                Ok(Some(text)) => self.view.note(&format!("forgot: {text}")),
                Ok(None) => self
                    .view
                    .result(WARN, &format!("no memory {id}; /memory lists them")),
                Err(error) => self.view.result(ERR, &format!("✗ {error:#}")),
            }
            return;
        }
        let mut rows = vec![];
        for (scope, prefix, title) in [
            (crate::memory::Scope::User, "u", "About you"),
            (
                crate::memory::Scope::Group,
                "g",
                "Shared by your related projects",
            ),
            (crate::memory::Scope::Repo, "r", "About this repository"),
        ] {
            let Some(path) = memory.path(scope, &repository) else {
                continue;
            };
            let items = memory.items(scope, &repository, now);
            rows.push(format!(
                "{} · {}",
                self.view.paint(BOLD, title),
                self.view.paint(MUTED, &path.display().to_string())
            ));
            if items.is_empty() {
                rows.push(self.view.paint(MUTED, "  nothing yet"));
            }
            for (index, item) in items.iter().enumerate() {
                let origin = match item.auto {
                    None => "yours".to_owned(),
                    Some(seen) => format!("heard {}×", seen.count),
                };
                rows.push(format!(
                    "  {} {}  {}",
                    self.view.paint(MUTED, &format!("{prefix}{}", index + 1)),
                    crate::memory::clean(&item.text, 400),
                    self.view.paint(MUTED, &origin)
                ));
            }
        }
        self.view.rows(rows);
    }

    /// `/roster`: which of each agent's models may be used, as `orochi roster` shows and sets
    /// it. A change is written to the configuration file and applies when an agent is next
    /// chosen: a conversation under way keeps the session it is in, as it does whatever the
    /// configuration says, until `/reroute` or `/new`.
    fn roster_command(&mut self, argument: &str) {
        let argument = argument.trim();
        if argument == "suggest" {
            self.roster = true;
            return;
        }
        if let Some(rest) = argument.strip_prefix("set") {
            let mut words = rest.split_whitespace();
            let Some(agent) = words.next() else {
                self.view.result(
                    WARN,
                    "/roster set <agent> [models…|off] · /roster lists them",
                );
                return;
            };
            let words: Vec<String> = words.map(str::to_owned).collect();
            let off = words.len() == 1 && words[0] == "off";
            let models = if off { vec![] } else { words };
            let mut fresh = (*self.config).clone();
            if let Err(error) = crate::roster::set(&mut fresh, agent, &models, off) {
                self.view.result(ERR, &format!("✗ {error:#}"));
                return;
            }
            self.adopt(fresh);
            return;
        }
        if let Some(rest) = argument.strip_prefix("note") {
            let mut words = rest.split_whitespace();
            let (Some(agent), Some(model)) = (words.next(), words.next()) else {
                self.view
                    .result(WARN, "/roster note <agent> <model> [what you want it for]");
                return;
            };
            let text = words.collect::<Vec<_>>().join(" ");
            let mut fresh = (*self.config).clone();
            if let Err(error) = crate::roster::set_note(&mut fresh, agent, model, &text) {
                self.view.result(ERR, &format!("✗ {error:#}"));
                return;
            }
            self.adopt(fresh);
            return;
        }
        if !argument.is_empty() {
            self.view.result(
                WARN,
                "/roster · /roster set <agent> [models…|off] · /roster note <agent> <model> [text] · /roster suggest",
            );
            return;
        }
        let Ok(policies) = Registry::load(self.data) else {
            return;
        };
        let listing = crate::roster::listing(&self.config, &policies, self.data);
        let mut rows = vec![];
        for entry in listing.agents.iter().filter(|a| !a.routing_only) {
            rows.push(format!(
                "{} {}  {}",
                self.view.paint(BOLD, &entry.id),
                self.view
                    .paint(MUTED, if entry.enabled { "on" } else { "off" }),
                if entry.models.is_empty() {
                    self.view.paint(MUTED, "every model it advertises")
                } else {
                    entry.models.join(", ")
                }
            ));
            if !entry.installed {
                rows.push(self.view.paint(MUTED, &format!("  {}", entry.status)));
            } else if entry.known.is_empty() {
                rows.push(self.view.paint(MUTED, "  not discovered here yet"));
            }
            for model in &entry.known {
                rows.push(format!(
                    "  {} {}  {}",
                    if model.chosen { "*" } else { " " },
                    model.id,
                    self.view.paint(MUTED, &model.about)
                ));
                if let Some(note) = &model.note {
                    rows.push(format!("      you said: {note}"));
                }
            }
        }
        rows.push(self.view.paint(
            MUTED,
            "/roster set <agent> <models…|off> changes it; /roster suggest asks an agent",
        ));
        self.view.rows(rows);
    }

    /// Take the edited roster for the next choice. Helpers already running retain theirs.
    fn adopt(&mut self, fresh: Config) {
        if let Some(path) = &self.options.config_path
            && let Err(error) = crate::roster::save_changes(path, &self.config, &fresh)
        {
            self.view.result(ERR, &format!("✗ not written: {error:#}"));
            return;
        }
        self.config = Arc::new(fresh);
        let rows: Vec<String> = self
            .config
            .agents
            .iter()
            .filter(|a| !a.routing_only)
            .map(|a| {
                format!(
                    "roster: {} {}",
                    a.id,
                    if !a.enabled {
                        "off".to_owned()
                    } else if a.models.is_empty() {
                        "every model it advertises".to_owned()
                    } else {
                        a.models.join(", ")
                    }
                )
            })
            .collect();
        self.view.rows(rows);
        if let Some(path) = &self.options.config_path {
            self.view.note(&format!(
                "wrote {}; it applies when an agent is next chosen (/reroute, or a new conversation)",
                path.display()
            ));
        }
    }

    /// `/roster suggest`: an agent proposes the roster from what each model is for and what
    /// it has measured here; the proposal is kept as the decision, to be adjusted with
    /// `/roster set`.
    /// `/usage`: runs the quota probes again and redraws the status row with what they found. The
    /// probes start the CLIs, so this waits for the loop like `/mcp`; a probe that fails leaves
    /// the account as it was, shown as last read.
    async fn run_usage(&mut self) {
        if !std::mem::take(&mut self.usage) {
            return;
        }
        self.view.note("reading what each account has left…");
        match crate::quota_sources::refresh(&self.config, self.store).await {
            Ok(results) => {
                let read = results.iter().filter(|r| r.snapshot.is_some()).count();
                self.view.result(OK, &format!("read {read} account(s)"));
            }
            Err(error) => self.view.result(ERR, &format!("✗ {error:#}")),
        }
        // The cache is read again on the next draw, not left to its 30 seconds.
        self.accounts = None;
        self.refresh_status(None);
    }

    async fn run_roster(&mut self) {
        if !std::mem::take(&mut self.roster) {
            return;
        }
        let Ok(policies) = Registry::load(self.data) else {
            return;
        };
        self.view.note("asking an agent for a roster…");
        let suggestion =
            match crate::roster::suggest(&self.config, &policies, self.store, self.root).await {
                Ok(suggestion) => suggestion,
                Err(error) => {
                    self.view.result(ERR, &format!("✗ {error:#}"));
                    return;
                }
            };
        if let Some(why) = &suggestion.why {
            self.view.note(why);
        }
        let mut fresh = (*self.config).clone();
        let memory = crate::memory::Memory::open(self.data, &self.config.memory);
        let repository = memory
            .as_ref()
            .and_then(|memory| memory.place(self.store, self.root).ok());
        let applied = match crate::roster::apply(
            &mut fresh,
            &suggestion,
            memory.as_ref().zip(repository.as_deref()),
            crate::types::now(),
        ) {
            Ok(applied) => applied,
            Err(error) => {
                self.view.result(ERR, &format!("✗ {error:#}"));
                return;
            }
        };
        for text in &applied.remembered {
            self.view.note(&format!("remembered: {text}"));
        }
        if applied.rosters.is_empty() {
            self.view.note("the roster stays as it is");
        } else {
            self.adopt(fresh);
        }
    }

    /// The browser sign-in for one remote server, at the keyboard: `/mcp login`, and a server
    /// found to need one as a turn is about to use it.
    async fn sign_in(
        &mut self,
        server: &crate::config::McpServerConfig,
        vault: &crate::mcp::oauth::Vault,
    ) -> bool {
        self.view.note(&format!("Signing in to {}…", server.name));
        let pending = match crate::mcp::oauth::begin(server, vault).await {
            Ok(pending) => pending,
            Err(error) => {
                self.view.result(ERR, &format!("✗ {error:#}"));
                return false;
            }
        };
        let rows = vec![
            self.view
                .paint(MUTED, "Opened your browser. If it did not open:"),
            pending.url().to_owned(),
            self.view.paint(
                MUTED,
                "Waiting · over SSH, paste here the address the browser ended up at · Esc stops",
            ),
        ];
        self.view.rows(rows);
        pending.open_browser();
        // Two ways in at once: this machine's loopback socket, and the address pasted back
        // by hand — over SSH the browser is elsewhere and never reaches this socket.
        let cancelled = || anyhow::anyhow!("sign-in cancelled");
        let code = loop {
            tokio::select! {
                result = pending.wait() => break result,
                key = self.keyboard.next() => {
                    let Some(key) = key else { break Err(cancelled()) };
                    match press(&mut self.view.term, key, self.root) {
                        Action::Escape | Action::Interrupt | Action::Quit => {
                            break Err(cancelled());
                        }
                        Action::Send(message) => match pending.pasted(&message.text) {
                            Ok(code) => break Ok(code),
                            Err(error) => self.view.result(WARN, &format!("{error:#}")),
                        },
                        _ => {}
                    }
                }
            }
        };
        let signed_in = match code {
            Ok(code) => pending.redeem(code, vault).await,
            Err(error) => Err(error),
        };
        match signed_in {
            Ok(()) => {
                self.view
                    .result(OK, &format!("Signed in to {}", server.name));
                true
            }
            Err(error) => {
                self.view.result(ERR, &format!("✗ {error:#}"));
                false
            }
        }
    }

    /// A remote MCP server is signed in to when it is first needed, not ahead of time by a
    /// command the person has to know (the user's request 2026-12-18): as a turn is about to
    /// hand the agents a server that answers 401 and has no usable token. At a terminal the
    /// sign-in runs here and this turn has the token; with nobody at a keyboard the browser
    /// is opened on this machine and the turn goes on without waiting, the turn after the
    /// person finishes having it. Asked once a session for each server.
    async fn sign_in_where_needed(&mut self, task: &TaskDescriptor, request: &str) {
        use crate::mcp::oauth::{self, State};
        if !self.config.mcp.sign_in {
            return;
        }
        let choices = match self.store.repository_id(self.root) {
            Ok(repository) => crate::mcp::choices(self.data, &repository),
            Err(_) => Default::default(),
        };
        // Only a server the person put into Orochi or approved for this repository. One that
        // came with a plugin is not asked about: a browser opened for every plugin on the
        // machine, in runs nobody was watching (2026-12-18). `/mcp login` signs in to those.
        let mut focused = crate::mcp::Inventory::resolve(&self.config.mcp, self.root, &choices);
        focused.focus(&self.config, task, request);
        let servers = focused
            .servers
            .into_iter()
            .filter(|server| focused.auto_sign_in.contains(&server.name));
        let vault = oauth::Vault::new(self.data, &self.config.mcp);
        let now = crate::types::now();
        for server in servers {
            let remote = matches!(
                server.transport,
                crate::config::McpTransport::Http | crate::config::McpTransport::Sse
            );
            if !remote
                || !crate::profiles::may_use_server(
                    &self.config,
                    task,
                    &self.options.overrides,
                    &server.name,
                )
            {
                continue;
            }
            // A token in hand that has not run out is not checked against the server on every
            // turn; one the server stopped honoring shows as the agent's failure and at `/mcp`.
            let held = vault
                .get(&server.name)
                .is_some_and(|c| c.url == server.url && !c.expired(now));
            if held || !self.signins.insert(server.name.clone()) {
                continue;
            }
            let state = tokio::time::timeout(Duration::from_secs(8), oauth::state(&server, &vault));
            if !matches!(state.await, Ok(State::NeedsSignIn | State::Stale)) {
                continue;
            }
            if self.tty {
                self.view
                    .note(&format!("MCP server {} needs a sign-in", server.name));
                self.sign_in(&server, &vault).await;
                continue;
            }
            match oauth::begin(&server, &vault).await {
                Ok(pending) => {
                    self.view.note(&format!(
                        "MCP server {} needs a sign-in · opened the browser on this computer; the agents have it from the turn after you finish ({})",
                        server.name,
                        pending.url()
                    ));
                    pending.open_browser();
                    let vault = oauth::Vault::new(self.data, &self.config.mcp);
                    tokio::spawn(async move {
                        if let Err(error) = pending.finish(&vault).await {
                            tracing::debug!(%error, "a sign-in opened for a turn was not finished");
                        }
                    });
                }
                Err(error) => self.view.note(&format!(
                    "MCP server {} needs a sign-in that could not be started: {error:#}",
                    server.name
                )),
            }
        }
    }

    /// `/mcp`: what the agents here are given, and the browser sign-in for a remote server.
    /// The token is Orochi's, so signing in once covers whichever agent the next turn picks.
    async fn run_mcp(&mut self) {
        let Some(argument) = self.mcp.take() else {
            return;
        };
        let choices = match self.store.repository_id(self.root) {
            Ok(repository) => crate::mcp::choices(self.data, &repository),
            Err(_) => Default::default(),
        };
        let (inventory, notes) = crate::mcp::inventory(&self.config.mcp, self.root, &choices);
        let vault = crate::mcp::oauth::Vault::new(self.data, &self.config.mcp);
        let named = |verb: &str| -> Option<crate::config::McpServerConfig> {
            let name = argument[verb.len()..].trim();
            inventory
                .iter()
                .find(|(s, _)| s.name == name)
                .map(|(s, _)| s.clone())
        };
        if argument.starts_with("logout") {
            match named("logout") {
                Some(server) => match vault.forget(&server.name) {
                    Ok(true) => self
                        .view
                        .note(&format!("Forgot the token for {}", server.name)),
                    Ok(false) => self
                        .view
                        .note(&format!("Nothing stored for {}", server.name)),
                    Err(error) => self.view.result(ERR, &format!("✗ {error:#}")),
                },
                None => self
                    .view
                    .result(WARN, "/mcp logout <name> · /mcp lists the servers"),
            }
            return;
        }
        if argument.starts_with("login") {
            let Some(server) = named("login") else {
                self.view
                    .result(WARN, "/mcp login <name> · /mcp lists the servers");
                return;
            };
            self.sign_in(&server, &vault).await;
            return;
        }
        self.view.note("Checking the MCP servers…");
        let mut rows = vec![self.view.paint(BOLD, "MCP servers")];
        if inventory.is_empty() {
            rows.push(
                self.view
                    .paint(MUTED, "  none configured for this directory"),
            );
        }
        for (server, source) in &inventory {
            let state = crate::cli::mcp_row(server, source, &vault).await;
            let from = match source {
                crate::mcp::Source::Configured => String::new(),
                crate::mcp::Source::Plugin(plugin) => format!(" (plugin {plugin})"),
                crate::mcp::Source::Repository { .. } => " (.mcp.json)".to_owned(),
            };
            rows.push(format!(
                "  {:<28} {}",
                format!("{}{from}", server.name),
                self.view.paint(MUTED, &state)
            ));
        }
        rows.extend(notes.iter().map(|note| self.view.paint(MUTED, note)));
        rows.push(self.view.paint(
            MUTED,
            "  /mcp login <name> signs in to a remote server for every agent",
        ));
        self.view.rows(rows);
    }

    /// What the notes say twice is folded into one where nothing is waiting: at the end, locally.
    fn tidy(&self) {
        if let Some(memory) = crate::memory::Memory::open(self.data, &self.config.memory)
            && let Ok(place) = memory.place(self.store, self.root)
        {
            memory.consolidate(&place, crate::types::now());
        }
    }

    /// The session's one look at the turns whose checks passed, for a skill worth keeping.
    async fn skills(&mut self) {
        if self.worked.is_empty() {
            return;
        }
        let Ok(policies) = Registry::load(self.data) else {
            return;
        };
        let worked: Vec<_> = self.worked.drain(..).collect();
        let mut notes = vec![];
        crate::router::classifier::learn_skills(
            &self.config,
            &policies,
            self.store,
            self.root,
            &worked,
            |progress| {
                if let Progress::Note(note) = progress {
                    notes.push(note);
                }
            },
        )
        .await;
        for note in notes {
            self.view.note(&note);
        }
    }

    /// The session's one look back at everything the user said, for what held across it.
    /// The user is on their way out, so it says it is happening and Esc skips it.
    async fn distill(&mut self) {
        if self.said.len() < 2 {
            return;
        }
        let Ok(policies) = Registry::load(self.data) else {
            return;
        };
        let said: Vec<String> = self.said.iter().cloned().collect();
        let (config, store, root) = (self.config.clone(), self.store, self.root);
        let mut notes = vec![];
        self.view.note("looking back over this session · Esc skips");
        {
            let work = crate::router::classifier::distill(
                &config,
                &policies,
                store,
                root,
                &said,
                |progress| {
                    if let Progress::Note(note) = progress {
                        notes.push(note);
                    }
                },
            );
            tokio::pin!(work);
            let mut listening = true;
            loop {
                tokio::select! {
                    _ = &mut work => break,
                    key = self.keyboard.next(), if listening => match key {
                        Some(Key::Escape | Key::Interrupt) => {
                            self.view.note("skipped");
                            return;
                        }
                        // Input already ended (the usual way out of a piped session).
                        None | Some(Key::Eof) => listening = false,
                        _ => {}
                    },
                }
            }
        }
        for note in notes {
            self.view.note(&note);
        }
    }

    /// One classification per turn. The escalation below, the phase split and the routing
    /// all read this same answer instead of asking again about the same words. `None` when the
    /// user stopped the turn while it was being classified: Esc stops whatever is running.
    async fn profile(&mut self, text: &str) -> Option<TaskDescriptor> {
        self.refine_profile(text, crate::router::profiler::profile(text, self.root))
            .await
    }

    /// The keeper adds standing instructions and retained output to the prompt.
    /// Staffing and routing use the instruction of this firing.
    fn routine_instruction(&self, message: &Message) -> Option<String> {
        if message.origin != Some("routine") || message.from_helpers {
            return None;
        }
        self.recorded
            .as_ref()?
            .store()
            .routine_instruction(message.queued.as_deref()?)
            .ok()
            .flatten()
            .filter(|instruction| message.text.contains(instruction))
    }

    async fn refine_profile(
        &mut self,
        text: &str,
        mut task: TaskDescriptor,
    ) -> Option<TaskDescriptor> {
        let Ok(policies) = Registry::load(self.data) else {
            return Some(task);
        };
        let (config, store, root) = (self.config.clone(), self.store, self.root);
        let mut notes = vec![];
        let completed = {
            let work = crate::router::classifier::refine(
                &config,
                &policies,
                store,
                root,
                text,
                &mut task,
                |progress| {
                    if let Progress::Note(note) = progress {
                        notes.push(note);
                    }
                },
            );
            self.until_interrupted(work).await.is_some()
        };
        for note in notes {
            self.view.note(&note);
        }
        completed.then_some(task)
    }

    /// Startup waits can be stopped before an agent has been called.
    async fn until_interrupted<T>(&mut self, work: impl Future<Output = T>) -> Option<T> {
        tokio::pin!(work);
        let mut listening = true;
        let mut check = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                biased;
                _ = self.interrupt.wait() => return None,
                _ = check.tick(), if self.recorded.is_some() => {
                    if self.recorded.as_ref().and_then(Recorded::pending_stop).is_some() {
                        return None;
                    }
                }
                key = self.keyboard.next(), if listening => {
                    let Some(key) = key else { listening = false; continue };
                    match &key {
                        Key::StopSeat { thread, seat } => {
                            self.background.stop_seat(thread, seat);
                            continue;
                        }
                        Key::InterruptTurn(target) | Key::StopRequest(target) => {
                            if let Some(recorded) = &self.recorded
                                && recorded.turn.as_ref().or(recorded.starting.as_ref()) == Some(target)
                                && recorded.pending_stop().is_some()
                            {
                                return None;
                            }
                            continue;
                        }
                        Key::Stop(None) => {
                            self.background.stop_team();
                            continue;
                        }
                        _ => {}
                    }
                    match press(&mut self.view.term, key, self.root) {
                        Action::Escape | Action::Interrupt => return None,
                        Action::Send(message) => {
                            let _ = self.dispatch(message, true);
                        }
                        Action::Cycle => {
                            self.approval.cycle();
                            self.refresh_status(None);
                        }
                        Action::Quit => listening = false,
                        Action::Exit | Action::None => {}
                    }
                }
                result = &mut work => return Some(result),
            }
        }
    }

    /// The design's division, for the lead that carries it out where there is no terminal to ask
    /// at (`divide`): a window or a phone. It used to be dropped there, and one agent worked
    /// through every part in turn (measured 2026-12-22: four parts, 80 minutes, one seat).
    fn assignments(&self, message: &Message, task: &TaskDescriptor, parts: &[Part]) -> String {
        if self.tty
            || self.feed.is_none()
            || !self.worktrees
            || !self.config.adaptive.project_team
            || task.seats == Some(1)
            || crate::router::profiler::solo_request(&message.text)
        {
            return String::new();
        }
        let limit = self
            .config
            .org
            .max_members
            .saturating_sub(self.background.occupied());
        let Some(waves) = crate::collaboration::plan::with_parts_limit(task, parts.to_vec(), limit)
            .filter(|plan| plan.validate(&self.config).is_ok())
            .and_then(|plan| plan.waves())
        else {
            return String::new();
        };
        let mut text = format!(
            "\n\nThe plan divides into parts, in this order (‖ means side by side): {}\n",
            crate::collaboration::graph::summary(&waves)
        );
        for part in parts {
            text.push_str(&format!("- {}: {}", part.id, part.brief));
            if !part.paths.is_empty() {
                text.push_str(&format!(" · writes {}", part.paths.join(", ")));
            }
            if !part.after.is_empty() {
                text.push_str(&format!(" · after {}", part.after.join(", ")));
            }
            text.push('\n');
        }
        text.push_str("Do not carry these out alone one after another. Do a part that nothing can run beside yourself. As soon as two or more are ready, start them together with start_team (queue=true), one part each under its own name, keeping at most one for yourself. Wait for their reports with read_messages, integrate them with finish_team, then go on to what depended on them. Finish only when every part is integrated and checked. If a start is refused, say why in your reply and do that part yourself.");
        text
    }

    /// Work the design step divided into parts that can run side by side is past what a console
    /// turn does in the user's tree. It is also the only escalation that starts several agents
    /// at once and writes back, so it is the one thing the console asks about first — showing
    /// the order it would run in, which only something that has read the code can propose.
    /// Asked as Claude Code asks to approve a plan: Esc builds nothing.
    async fn divide(
        &mut self,
        message: &Message,
        task: &TaskDescriptor,
        parts: Vec<Part>,
    ) -> Option<Proceed> {
        if !self.tty || !matches!(message.steps, Steps::Auto) {
            return None;
        }
        let plan = crate::collaboration::plan::with_parts_limit(
            task,
            parts,
            self.config
                .org
                .max_members
                .saturating_sub(self.background.occupied()),
        )?;
        plan.validate(&self.config).ok()?;
        let waves = plan.waves()?;
        let limit = self.view.width().saturating_sub(4).max(20);
        let heading = vec![
            format!(
                " {} {}",
                self.view.paint(BRAND, "◆"),
                self.view
                    .paint(BOLD, "This divides into parts that can run side by side")
            ),
            format!(
                "   {}",
                self.view.paint(
                    CODE,
                    &fit(&crate::collaboration::graph::summary(&waves), limit)
                )
            ),
            format!(
                "   {}",
                self.view.paint(MUTED, &fit(&plan.summary(), limit))
            ),
            format!(
                "   {}",
                self.view.paint(
                    MUTED,
                    &fit(
                        "each part works in its own copy; a verified result is merged back",
                        limit
                    )
                )
            ),
        ];
        let choice = self
            .choose(
                heading,
                &[
                    "Yes, run the parts side by side",
                    "Yes, one agent carries it out here",
                    "No, keep the design (esc)",
                ],
                0,
            )
            .await;
        Some(match choice {
            Some(0) => Proceed::Team(plan),
            Some(1) => Proceed::Alone,
            _ => Proceed::Keep,
        })
    }

    /// A question in the pinned area, answered as Claude Code's dialogs are: ↑↓ and Enter, or
    /// an option's number. Esc and Ctrl-C close it without choosing.
    async fn choose(
        &mut self,
        heading: Vec<String>,
        options: &[&str],
        default: usize,
    ) -> Option<usize> {
        let mut selected = default;
        let before = self.view.asking(&heading);
        let choice = loop {
            let mut rows = vec![self.view.paint(MUTED, &"─".repeat(self.view.width()))];
            rows.extend(heading.iter().cloned());
            rows.push(String::new());
            for (index, label) in options.iter().enumerate() {
                let label = format!("{}. {label}", index + 1);
                rows.push(if index == selected {
                    format!(
                        " {} {}",
                        self.view.paint(BRAND, "❯"),
                        self.view.paint(&format!("1;{BRAND}"), &label)
                    )
                } else {
                    format!("   {}", self.view.paint(MUTED, &label))
                });
            }
            self.view.term.overlay = Some(rows);
            self.view.term.status = self
                .view
                .paint(MUTED, " Enter to select · ↑↓ to navigate · Esc to cancel");
            self.view.term.render();
            match self.keyboard.next().await {
                Some(Key::Up) => selected = (selected + options.len() - 1) % options.len(),
                Some(Key::Down) => selected = (selected + 1) % options.len(),
                Some(Key::Enter) => break Some(selected),
                Some(Key::Char(c))
                    if c.to_digit(10)
                        .is_some_and(|n| (1..=options.len()).contains(&(n as usize))) =>
                {
                    break c.to_digit(10).map(|n| n as usize - 1);
                }
                None | Some(Key::Escape | Key::Interrupt | Key::Eof) => break None,
                _ => {}
            }
        };
        self.view.term.overlay = None;
        self.view.asked(before);
        self.refresh_status(None);
        choice
    }

    /// Several items, each ticked or not, every one ticked to begin with: Space toggles, Enter
    /// takes what is ticked, Esc takes nothing. `None` is Esc.
    async fn checklist(&mut self, heading: Vec<String>, items: &[String]) -> Option<Vec<bool>> {
        let mut ticked = vec![true; items.len()];
        let mut selected = 0;
        let before = self.view.asking(&heading);
        let chosen = loop {
            let mut rows = vec![self.view.paint(MUTED, &"─".repeat(self.view.width()))];
            rows.extend(heading.iter().cloned());
            rows.push(String::new());
            for (index, item) in items.iter().enumerate() {
                let mark = if ticked[index] { "[✔]" } else { "[ ]" };
                let label = format!("{mark} {item}");
                rows.push(if index == selected {
                    format!(
                        " {} {}",
                        self.view.paint(BRAND, "❯"),
                        self.view.paint(&format!("1;{BRAND}"), &label)
                    )
                } else {
                    format!("   {}", self.view.paint(MUTED, &label))
                });
            }
            self.view.term.overlay = Some(rows);
            self.view.term.status = self.view.paint(
                MUTED,
                " Space to select · Enter to enable selected · ↑↓ to navigate · Esc to reject all",
            );
            self.view.term.render();
            match self.keyboard.next().await {
                Some(Key::Up) => selected = (selected + items.len() - 1) % items.len(),
                Some(Key::Down) => selected = (selected + 1) % items.len(),
                Some(Key::Char(' ')) => ticked[selected] = !ticked[selected],
                Some(Key::Enter) => break Some(ticked),
                None | Some(Key::Escape | Key::Interrupt | Key::Eof) => break None,
                _ => {}
            }
        };
        self.view.term.overlay = None;
        self.view.asked(before);
        self.refresh_status(None);
        chosen
    }

    /// The repository's own MCP servers nobody has decided about, asked about the way Claude
    /// Code asks: before any is used, only where someone is at a terminal to answer, remembered
    /// for this repository, and "no" both by default and on Esc — the file is the repository's,
    /// and a server is a command. A run nobody can be asked in loads them without asking, as
    /// Claude Code's `-p` does; that is `mcp::servers`, not this.
    async fn review_repository_servers(&mut self) {
        if !self.tty {
            return;
        }
        let Ok(repository) = self.store.repository_id(self.root) else {
            return;
        };
        let choices = crate::mcp::choices(self.data, &repository);
        let pending = crate::mcp::pending(&self.config.mcp, self.root, &choices);
        if pending.is_empty() {
            return;
        }
        let what = |server: &crate::config::McpServerConfig| match server.transport {
            crate::config::McpTransport::Stdio => {
                format!("{} {}", server.command, server.args.join(" "))
            }
            _ => server.url.clone(),
        };
        let decisions: Vec<crate::mcp::Decision> = if let [(server, _)] = pending.as_slice() {
            let heading = vec![
                self.view.paint(
                    WARN,
                    &format!("New MCP server found in this project: {}", server.name),
                ),
                self.view
                    .paint(MUTED, &fit(&what(server), self.view.width())),
                self.view.paint(
                    MUTED,
                    "MCP servers may execute code or access system resources.",
                ),
            ];
            let choice = self
                .choose(
                    heading,
                    &[
                        "Use this MCP server",
                        "Use this and all future MCP servers in this project",
                        "Continue without using this MCP server",
                    ],
                    2,
                )
                .await;
            vec![match choice {
                Some(0) => crate::mcp::Decision::Use,
                Some(1) => crate::mcp::Decision::UseAll,
                _ => crate::mcp::Decision::Refuse,
            }]
        } else {
            let heading = vec![
                self.view.paint(
                    WARN,
                    &format!("{} new MCP servers found in this project", pending.len()),
                ),
                self.view.paint(MUTED, "Select any you wish to enable."),
            ];
            let items: Vec<String> = pending
                .iter()
                .map(|(server, _)| {
                    fit(
                        &format!("{} · {}", server.name, what(server)),
                        self.view.width() - 8,
                    )
                })
                .collect();
            match self.checklist(heading, &items).await {
                Some(ticked) => ticked
                    .into_iter()
                    .map(|on| match on {
                        true => crate::mcp::Decision::Use,
                        false => crate::mcp::Decision::Refuse,
                    })
                    .collect(),
                None => vec![crate::mcp::Decision::Refuse; pending.len()],
            }
        };
        let mut using = vec![];
        let mut refused = vec![];
        for ((server, digest), decision) in pending.iter().zip(decisions) {
            if let Err(error) =
                crate::mcp::decide(self.data, &repository, &server.name, digest, decision)
            {
                self.view.result(ERR, &format!("✗ {error:#}"));
            }
            match decision {
                crate::mcp::Decision::Refuse => refused.push(server.name.clone()),
                _ => using.push(server.name.clone()),
            }
        }
        if !using.is_empty() {
            self.view.note(&format!(
                "using {} from this repository's .mcp.json",
                using.join(", ")
            ));
        }
        if !refused.is_empty() {
            self.view.note(&format!(
                "not using {} · orochi mcp reset-project-choices asks again",
                refused.join(", ")
            ));
        }
    }

    /// Runs the derived team and reports where it got to. The report lives under the data
    /// directory so an interrupted run can be resumed with `collaborate-resume`.
    async fn collaborate(&mut self, message: Message, plan: Plan) -> Result<()> {
        let output = self
            .data
            .join("collaborations")
            .join(uuid::Uuid::new_v4().to_string());
        // The copies are whole trees, and the report says nothing of the conversation that
        // asked for them: the name beside them is how `reclaim` knows whose they were.
        if let Some(thread) = self.recorded.as_ref().and_then(|r| r.thread.clone()) {
            let _ = std::fs::create_dir_all(self.data.join("collaborations"));
            let _ = std::fs::write(output.with_extension("owner"), &thread);
        }
        self.view.note(&format!("report: {}", output.display()));
        let policies = Registry::load(self.data)?;
        let (events, mut received) = mpsc::unbounded_channel();
        {
            let report = &mut self.view.pane.report;
            report.state = crate::pane::State::Working;
            report.working_mode = None;
            report.turn_completed_at = None;
        }
        self.view.report();
        let config = self.config.clone();
        let result = {
            let run = crate::collaboration::run(
                &config,
                &policies,
                self.store,
                self.root,
                &message.text,
                &plan,
                &output,
                // The user asked for the work, not for a report about it; `apply` still refuses
                // anything whose real checks did not pass.
                true,
                // Progress goes through the screen: raw stderr would land on the pinned input.
                Some(events),
            );
            tokio::pin!(run);
            let mut listening = true;
            loop {
                tokio::select! {
                    biased;
                    Some(event) = received.recv() => self.team_event(event),
                    // Members take and give back their seats closer together than the pane
                    // may be told; a report held for the interval goes out when it has passed.
                    _ = tokio::time::sleep(Duration::from_millis(500)) => self.view.report_due(),
                    key = self.keyboard.next(), if listening => match key {
                        // The collaboration stops on the interrupt it already listens for.
                        Some(Key::Escape | Key::Interrupt) => raise_interrupt(),
                        None | Some(Key::Eof) => listening = false,
                        _ => {}
                    },
                    result = &mut run => break result,
                }
            }
        };
        while let Ok(event) = received.try_recv() {
            self.team_event(event);
        }
        {
            let report = &mut self.view.pane.report;
            report.state = crate::pane::State::Done;
            report.turn_completed_at = Some(crate::pane::now_millis());
        }
        self.view.pane.clear_turn();
        self.view.report();
        match result {
            Ok(report) => {
                let resume = format!(
                    "resume with `orochi collaborate-resume --output {}`",
                    output.display()
                );
                if report.finished() {
                    self.view.result(
                        BRAND,
                        "team finished · result merged into your working tree",
                    );
                } else if report.status == crate::collaboration::RunStatus::Cancelled {
                    self.view.result(WARN, &format!("team stopped · {resume}"));
                } else {
                    self.view.result(
                        WARN,
                        &format!("team finished without a verified result · {resume}"),
                    );
                }
            }
            Err(error) => self.view.result(ERR, &format!("✗ {error:#}")),
        }
        self.refresh_status(None);
        Ok(())
    }

    /// What a running team says: its notes go to the transcript, and each member holding a
    /// session is a seat of the pane while it does.
    fn team_event(&mut self, event: ExecutionEvent) {
        match event {
            ExecutionEvent::Progress(Progress::Note(note) | Progress::Again(note)) => {
                self.view.note(&note)
            }
            ExecutionEvent::Progress(Progress::Member {
                name,
                agent,
                model,
                ended,
            }) => {
                if ended {
                    self.view.pane.drop_seat(&name);
                } else {
                    self.view.pane.seat(crate::pane::Seat {
                        id: name,
                        state: crate::pane::SeatState::Working,
                        started_at: crate::pane::now_millis(),
                        agent_type: agent,
                        model,
                        description: None,
                        of_turn: true,
                    });
                }
                self.view.report();
            }
            _ => {}
        }
    }

    /// Splits complex work regardless of its deliverable: plan, do the work, then check it.
    fn steps(&mut self, message: &Message, task: &TaskDescriptor) -> Vec<usize> {
        // With `manager.drive = "lead"` the lead divides the work; only an explicit team
        // request (`/team`) still runs Orochi's own phases.
        if self.config.manager.drive == "lead" && message.steps == Steps::Auto {
            return vec![];
        }
        // The level the person chose says how much of this there is, where the message itself
        // did not (`/team`, `/solo`). The persistent level hands the lead the whole request:
        // it divides the work, keeps the plan and is woken until it is done.
        let mode = match (message.steps, self.level) {
            (Steps::Auto, Level::Light | Level::Persistent) => Steps::Solo,
            (Steps::Auto, Level::Thorough) => Steps::Team,
            (mode, _) => mode,
        };
        let steps = workflow::steps(mode);
        if !steps.is_empty() && message.steps == Steps::Auto {
            let names: Vec<_> = steps.iter().map(|i| Phase::new(*i, task).name).collect();
            self.view.note(&format!(
                "{} task · {}",
                task.complexity.key(),
                names.join(" → ")
            ));
        }
        steps
    }

    /// Once a request's work is all in, a change large enough gets one reading by an agent that
    /// did not write it, and what that finds goes back to the session that did, which still has
    /// the work in its context. The size is the change's own, never a guess from the request.
    async fn review_change(&mut self, code: u8, turn: &mut scheduler::Turn) -> Result<u8> {
        if self.team_working()
            || self
                .baseline
                .as_ref()
                .is_none_or(|b| b.request != self.background.request)
        {
            return Ok(code);
        }
        let Some(baseline) = self.baseline.take() else {
            return Ok(code);
        };
        // Plain work is settled by its own checks: measured 2026-12-23, three plain jobs of 500 to
        // 9,000 lines passed the hidden checks as well without a second reading as with one.
        if baseline.task.plain() {
            return Ok(code);
        }
        let lines = baseline.tree.lines_since(self.root);
        if lines < self.config.manager.review_lines {
            return Ok(code);
        }
        let line = format!("{lines} lines changed · one independent review");
        self.view.note(&line);
        self.note_in_thread(&line);
        let phase = Phase::new(REVIEW, &baseline.task);
        let message = |text: String| Message {
            checkpoint: None,
            queued: None,
            steering_offer: None,
            prequeued: false,
            text,
            attachments: vec![],
            steps: Steps::Solo,
            from_helpers: false,
            origin: None,
        };
        let request = with_corrections(&baseline.text, &self.corrections);
        let step = message(format!(
            "{}\n\nThe change is everything since commit {} in this checkout: read `git diff {}` and the untracked files `git status --short` lists. Read other files only where the change depends on them. Look for what fails in the use the task describes: wrong results, races, a requirement not met. Where several can use it at once, try it with many more than a handful. Prove a finding by running it where that is quick, give the three that matter most at most, and leave out style, hardening nobody asked for and unusual environments. Answer VERDICT: fix only when one of them would stop the person from relying on this; otherwise VERDICT: ok.\n\nTask:\n{request}",
            phase.instruction,
            baseline.tree.head(),
            baseline.tree.head(),
        ));
        let mut reading = scheduler::Turn {
            retired: turn.retired.clone(),
            written_by: self
                .conversation
                .current
                .as_ref()
                .map(|c| c.session.model.clone()),
            ..Default::default()
        };
        // Finding what the writer missed is where the stronger model is worth its price.
        let mut reader = phase.profile(&baseline.task);
        reader.complexity = crate::types::Complexity::Complex;
        reader.effort = Some(crate::types::Complexity::Complex);
        let reviewed = self
            .execute(step, Some(&phase), Some(reader), &mut reading)
            .await;
        turn.user_interrupted |= reading.user_interrupted;
        turn.user_followup_pending |= reading.user_followup_pending;
        let findings = match reviewed {
            Ok((130, _)) => return Ok(130),
            Ok((0, reply)) if reading.interruption.is_none() => reply,
            // The work stands whether or not somebody could be found to read it.
            _ => {
                self.view.note("the review could not be finished");
                return Ok(code);
            }
        };
        if turn.user_followup_pending || !findings.to_lowercase().contains("verdict: fix") {
            return Ok(code);
        }
        self.view
            .note("the review found something · back to the agent that wrote it");
        let fix = message(format!(
            "An agent that did not write your change has reviewed it. Check each finding against the code, fix the ones that are real with the smallest change that does it, run the checks once, and then answer the user with the final state of the work, including any finding you rejected and why.\n\nReview:\n{}",
            bounded(&findings, AGENT_CHARS)
        ));
        self.execute(fix, None, Some(baseline.task), turn)
            .await
            .map(|(code, _)| code)
    }

    /// Each step is routed on its own and hands its reply to the next one. A design that
    /// divides the work may turn the rest of it into a team, if the user says so.
    async fn run_team(
        &mut self,
        message: &mut Message,
        steps: Vec<usize>,
        descriptor: &TaskDescriptor,
        turn: &mut scheduler::Turn,
    ) -> Result<u8> {
        let task = message.text.clone();
        let saved = message
            .checkpoint
            .as_mut()
            .and_then(|c| c.team.take())
            .unwrap_or_default();
        let mut handover = saved.handover;
        let mut plan = saved.plan;
        let mut deliverable = saved.deliverable;
        let mut last_stage = None;
        let mut division = String::new();
        let mut steps = steps;
        let mut index = saved.index;
        let mut last_code = 0;
        while index < steps.len() {
            let phase = Phase::new(steps[index], descriptor);
            self.view.phase(phase.name, index + 1, steps.len());
            let mut text = format!(
                "{}\n\nTask:\n{task}{}",
                phase.instruction,
                if handover.is_empty() {
                    String::new()
                } else {
                    format!("\n\nFrom the previous step:\n{handover}")
                }
            );
            if phase.stage == IMPLEMENT {
                text.push_str(&std::mem::take(&mut division));
            }
            if index > 1 && !plan.is_empty() {
                text.push_str(&format!("\n\nPlan and acceptance criteria:\n{plan}"));
            }
            if index > 1 && phase.stage == IMPLEMENT && !deliverable.is_empty() {
                // Findings and written answers may exist only in the response, so a
                // correction must receive the work itself as well as the review notes.
                text.push_str(&format!(
                    "\n\nPrevious deliverable to correct:\n{deliverable}"
                ));
            }
            text = with_corrections(&text, &self.corrections);
            let mut checkpoint = message.checkpoint.clone();
            if let Some(checkpoint) = &mut checkpoint {
                // The workflow request already carries the complete ordered history.
                checkpoint.progress.user_updates.clear();
            }
            let step = Message {
                checkpoint,
                queued: None,
                steering_offer: None,
                prequeued: false,
                text,
                attachments: if index == 0 {
                    message.attachments.clone()
                } else {
                    vec![]
                },
                steps: Steps::Solo,
                from_helpers: false,
                origin: None,
            };
            let implementing = steps[index] == IMPLEMENT;
            let reviewing = steps[index] == REVIEW && index + 1 == steps.len();
            // Added workflow instructions must not erase the user's kind of work or lower
            // its difficulty. The classifier may still recommend a model for this phase.
            let seed = phase.profile(descriptor);
            let kind = seed.task_type.clone();
            let Some(mut profile) = self.refine_profile(&step.text, seed).await else {
                turn.user_interrupted = true;
                return Ok(130);
            };
            profile.task_type = kind;
            let (code, reply) = self
                .execute(step, Some(&phase), Some(profile), turn)
                .await?;
            last_code = code;
            let designed = steps[index] == DESIGN;
            if code == 130 || self.quit {
                return Ok(130);
            }
            if turn.user_followup_pending {
                // A correction the agent did not take goes first as its own turn.
                return Ok(code);
            }
            // An unfinished step cannot be reviewed as a deliverable. A
            // completed implementation with failing checks still can.
            if code != 0 && turn.interruption.is_some() {
                if turn.interruption == Some(ErrorKind::RateLimit) {
                    message.checkpoint.get_or_insert_with(Default::default).team =
                        Some(workflow::Checkpoint {
                            steps,
                            index,
                            handover,
                            plan,
                            deliverable,
                        });
                }
                self.view
                    .note("the step is unfinished · the team stops here");
                return Ok(code);
            }
            if designed && code != 0 {
                return Ok(code);
            }
            message.checkpoint = None;
            last_stage = Some(phase.stage);
            let (reply, parts) = if designed {
                divided(&reply)
            } else {
                (reply, None)
            };
            handover = bounded(&reply, AGENT_CHARS);
            if designed {
                plan = bounded(&reply, 4096);
            } else if implementing {
                deliverable = handover.clone();
            }
            if designed
                && code == 0
                && let Some(parts) = parts
            {
                division = self.assignments(message, descriptor, &parts);
                let Some(proceed) = self.divide(message, descriptor, parts).await else {
                    index += 1;
                    continue;
                };
                division.clear();
                match proceed {
                    Proceed::Team(plan) => {
                        let team = Message {
                            checkpoint: None,
                            queued: None,
                            steering_offer: None,
                            prequeued: false,
                            text: format!(
                                "{}\n\nThe design step concluded:\n{handover}",
                                message.text
                            ),
                            attachments: vec![],
                            steps: Steps::Solo,
                            from_helpers: false,
                            origin: None,
                        };
                        let mut team = team;
                        team.text = with_corrections(&team.text, &self.corrections);
                        return self.collaborate(team, plan).await.map(|()| 0);
                    }
                    Proceed::Alone => self.view.note("carrying on as one agent"),
                    Proceed::Keep => {
                        // As declining a plan in Claude Code: nothing is built, and the next
                        // message carries on from the design.
                        self.conversation.remember(&message.text, &handover);
                        self.view.note("keeping the design · say what to change");
                        break;
                    }
                }
            }
            // An implementation that did not verify itself gets a review, and then one pass
            // to act on what the review found.
            if implementing && code != 0 && code != 130 && !steps.contains(&REVIEW) {
                self.view
                    .note("the step did not finish cleanly · adding a review");
                steps.push(REVIEW);
            }
            // Only a review that asks for changes costs another pass.
            if reviewing && steps.len() < 5 && reply.to_lowercase().contains("verdict: fix") {
                self.view
                    .note("the review asked for changes · one more pass");
                steps.push(IMPLEMENT);
            }
            index += 1;
        }
        if !deliverable.is_empty() {
            let result = if last_stage == Some(REVIEW) {
                let review = bounded(&handover, 4096);
                self.conversation.pending = Some(format!(
                    "The independent review of the previous task concluded:\n{review}"
                ));
                format!("{deliverable}\n\nIndependent review:\n{review}")
            } else {
                deliverable
            };
            self.conversation.remember(&message.text, &result);
            self.conversation.panel =
                (descriptor.task_type == "discussion" && descriptor.collaborative).then_some((
                    descriptor
                        .seats
                        .unwrap_or(2)
                        .clamp(2, crate::router::roles::MAX_SEATS),
                    true,
                ));
        }
        self.refresh_status(None);
        Ok(last_code)
    }

    /// Whether the agent holding this conversation can do what the message needs. A message
    /// needing something *nobody* here claims to do stays where it is: handing it to a capable
    /// agent is only worth a fresh session when there is one, and a blank capability field is
    /// not evidence that the agent holding the conversation cannot (`scorer::candidates` drops
    /// the same requirement for the same reason).
    fn capable(&self, agent: &str, text: &str) -> bool {
        let task = crate::router::profiler::profile(text, self.root);
        let mine = self
            .config
            .agents
            .iter()
            .find(|a| a.id == agent)
            .map(crate::config::AgentConfig::abilities)
            .unwrap_or_default();
        mine.covers(&task)
            || !self
                .config
                .agents
                .iter()
                .filter(|a| a.enabled && !a.routing_only && a.id != agent)
                .any(|a| a.abilities().covers(&task))
    }

    /// Whether the model holding this conversation is still good enough for what was asked.
    /// A conversation that started small must not keep a small model for work it would never
    /// have been chosen for.
    /// Whether the session's agent has a model that would be picked for this work: its current
    /// one, or another it was seen to offer. Only where it has none is the session left.
    fn agent_can(
        &self,
        session: &SessionRecord,
        task: &TaskDescriptor,
        policies: &Registry,
    ) -> bool {
        let Some(agent) = self
            .config
            .agents
            .iter()
            .find(|a| a.id == session.agent && a.enabled && !a.routing_only)
        else {
            return false;
        };
        if (agent.admits(&session.model)
            || self.options.overrides.model.as_deref() == Some(&session.model))
            && self.strong_enough(session, task, policies)
        {
            return true;
        }
        let policy = policies.get(agent.provider);
        crate::discovery::known(self.data)
            .get(&agent.id)
            .is_some_and(|known| {
                known.current(agent).iter().any(|(model, _)| {
                    policy.model_rule(model).success_prior[task.complexity.index()]
                        >= self.config.scheduler.required_success
                })
            })
    }

    fn strong_enough(
        &self,
        session: &SessionRecord,
        task: &TaskDescriptor,
        policies: &Registry,
    ) -> bool {
        let Some(agent) = self.config.agents.iter().find(|a| a.id == session.agent) else {
            return true;
        };
        let rule = policies.get(agent.provider).model_rule(&session.model);
        rule.success_prior[task.complexity.index()] >= self.config.scheduler.required_success
    }

    /// Runs one turn and returns its exit code with the agent's reply.
    /// The agent the decision model picks to carry the work on, from the agents other than the
    /// one that ran out whose account has room now. The scheduler still applies every gate.
    async fn pick_handover(&mut self, from: Option<&str>, text: &str) -> Option<String> {
        let runtime = self.store.runtime().ok()?;
        let agents = handover_candidates(&self.config, &runtime, from, now());
        // With one agent to choose from there is nothing for the decision model to choose.
        if agents.len() < 2 {
            return None;
        }
        let picked =
            crate::decision::handover(&self.config.decision, self.data, text, &agents).await?;
        let line = match from {
            Some(_) => format!("the decision model picks {picked} to carry this on"),
            None => format!("the decision model picks {picked} for this work"),
        };
        self.view.note(&line);
        self.note_in_thread(&line);
        Some(picked)
    }

    /// Whether an agent's account is cooling down after a usage or rate limit, as the scheduler
    /// records it. Reads the store only; nothing is probed.
    fn account_spent(&self, agent: &str) -> bool {
        self.store
            .runtime()
            .map(|runtime| !crate::scheduler::quota::available(&runtime, agent, "*", now()))
            .unwrap_or(false)
    }

    /// Writes a note into the thread, so a client that draws the conversation shows it too.
    fn note_in_thread(&self, text: &str) {
        if let Some(recorded) = &self.recorded
            && let (Some(thread), Some(turn)) = (&recorded.thread, &recorded.turn)
        {
            let _ = recorded.store().item(
                thread,
                turn,
                None,
                crate::activity::ItemKind::Note,
                Some("decided"),
                Some("orchestration"),
                text,
                None,
            );
        }
    }

    /// A request that failed with every agent out of quota is held until the first limit lifts,
    /// whether it was a single turn or a team.
    fn hold_for_quota(&mut self, message: Message, wake: i64) {
        let at = crate::scheduler::quota::reset_label(wake).unwrap_or_else(|| clock(wake));
        let line = format!(
            "every agent is out of quota · this request resumes at {at}, when the first limit lifts"
        );
        self.view.note(&line);
        self.note_in_thread(&line);
        self.hold(wake, message);
    }

    async fn execute(
        &mut self,
        message: Message,
        phase: Option<&Phase>,
        classified: Option<TaskDescriptor>,
        turn: &mut scheduler::Turn,
    ) -> Result<(u8, String)> {
        *turn = scheduler::Turn {
            step: phase.is_some(),
            inherited_mcp: self
                .background
                .mcp_limits
                .get(&self.background.request)
                .cloned()
                .unwrap_or_default(),
            interrupt: Some(self.interrupt),
            ..Default::default()
        };
        if self.interrupt.interrupted()
            || self
                .recorded
                .as_ref()
                .and_then(Recorded::pending_stop)
                .is_some()
        {
            turn.user_interrupted = true;
            return Ok((130, String::new()));
        }
        let mut execution_config = self.config.clone();
        let directory = self.env().workspace;
        if crate::sandbox::placement(self.data, self.root, self.config.sandbox.force)?.is_some() {
            let work = crate::workspaces::Workspaces::open(self.root, &directory)?;
            // Held from the moment it has a sandbox, so a reclaim elsewhere never takes the
            // sandbox of a conversation that is running. Held by another process means that
            // process is hosting this very thread, and its hold does the same.
            let _ = hold_live(&self.env());
            let sandbox = self.config.sandbox.clone();
            let data = self.data.to_path_buf();
            let mut setup = tokio::task::spawn_blocking(move || {
                crate::sandbox::ops::session(&sandbox, &data, &work)
            });
            let Some(result) = self.until_interrupted(&mut setup).await else {
                turn.user_interrupted = true;
                self.view.result(WARN, "Interrupted");
                self.refresh_status(None);
                // Let provisioning settle before another turn can use the same sandbox.
                let _ = setup.await;
                return Ok((130, String::new()));
            };
            result??;
            Arc::make_mut(&mut execution_config).sandbox.session_root = Some(directory);
        }
        let _lock = workspace_lock(
            self.data,
            &self.store.repository_id(self.root)?,
            self.config.scheduler.shared_workspace,
        )?;
        let policies = Registry::load(self.data)?;
        let mut overrides = self.options.overrides.clone();
        // One message may need something this conversation's agent cannot do (generating an
        // image, say). That one goes to an agent that can, and the conversation stays put.
        let guest = phase.is_none()
            && self
                .conversation
                .current
                .as_ref()
                .is_some_and(|c| !self.capable(&c.session.agent, &message.text));
        if guest {
            self.view
                .note("this needs an agent with other capabilities · handing it over");
            // The conversation's agent (even one the user asked for) cannot do this one.
            overrides = Overrides::default();
        }
        // Seats come from the task rather than from a fixed pairing: most turns are one
        // agent, and a big or unclear one gets a second, read-only seat beside it. The two
        // share this working tree and talk over the mailbox, so both must be able to reach it.
        // A phase carries text Orochi wrote for it and is routed on its own merits; every
        // other turn was already classified by `run_turn`, once, before any of this printed.
        let mut profile = match classified {
            Some(profile) => profile,
            None => match self.profile(&message.text).await {
                Some(profile) => profile,
                None => {
                    self.view.result(WARN, "Interrupted");
                    return Ok((130, String::new()));
                }
            },
        };
        // The seats of the last turn are gone; a follow-up to a discussion seats them again,
        // with what was said passed on as context, rather than answering into an empty room.
        if let Some((count, talking)) = self
            .conversation
            .panel
            .filter(|_| phase.is_none() && message.origin != Some("persist"))
        {
            profile.collaborative = true;
            profile.seats = profile.seats.or(Some(count));
            if talking {
                profile.task_type = "discussion".into();
            }
        }
        // This launch was approved as team work. Start a peer alongside the lead even
        // when the initial brief is too short for the router to infer a larger task.
        if matches!(message.origin, Some("project_launch" | "brain_team")) {
            if profile.task_type == "discussion" {
                profile.task_type = "implementation".into();
            }
            profile.collaborative = true;
        }
        // The lead of a new project plans the whole of it, hands parts out and puts them
        // together, however short the brief reads: measured 2026-12-18, a brief to build a
        // game read as ordinary work went to a free model at its lowest effort.
        if message.origin == Some("project_launch") {
            profile.long_horizon = true;
            profile.complexity = profile.complexity.max(crate::types::Complexity::Complex);
            profile.effort = Some(crate::types::Complexity::Complex);
        }
        let routine = message.origin == Some("routine");
        let routine_team = routine && !message.from_helpers;
        let routine_instruction = self.routine_instruction(&message);
        let request = routine_instruction.as_deref().unwrap_or(&message.text);
        // The routine's single pass can still have a read-only peer beside it.
        let solo = phase.is_none()
            && (self.level == Level::Light || (!routine_team && message.steps == Steps::Solo));
        let (parent_limit, why) =
            crate::router::staffing::capacity(&self.config, self.store, &profile, request);
        let capacity = parent_limit
            .saturating_sub(self.background.occupied())
            .max(1);
        let mut staffing = crate::router::staffing::Staffing::plan(
            &profile,
            request,
            self.root,
            self.worktrees
                && self.feed.is_some()
                && !guest
                && !routine
                && self.config.adaptive.project_team
                && phase.is_none_or(|p| p.stage == IMPLEMENT),
            solo,
            capacity,
            why,
        );
        staffing.organize(
            &self.config.org,
            self.background.org.reports(None).len(),
            &profile,
            request,
        );
        let mut seats = crate::router::roles::seats(&profile);
        if self.config.adaptive.project_team
            && !message.from_helpers
            && message.origin.is_none()
            && staffing.readers > 0
            && seats.len() == 1
            && seats[0].writes
            && phase.is_none_or(|p| p.stage == IMPLEMENT)
        {
            seats.push(crate::router::roles::PARTNER);
        }
        let divide = crate::router::staffing::parallel_writing(&profile, request);
        // Let the lead inspect an unclear request before paying for extra readers.
        // Keep an existing split when the request already identifies independent outputs.
        if matches!(self.level, Level::Standard | Level::Persistent)
            && phase.is_none()
            && !routine
            && message.origin.is_none()
            && !profile.collaborative
            && staffing.writers == 0
            && profile.task_type != "discussion"
            && seats[0].writes
            && !crate::router::staffing::explicit_reader(request)
            && !(divide && profile.seats.is_some())
        {
            seats.truncate(1);
            staffing.lead_first(divide, &profile);
        }
        if let Some(phase) = phase {
            seats[0].name = phase.name;
        }
        if phase.is_some_and(|p| p.stage != IMPLEMENT)
            || crate::router::profiler::read_only_request(&message.text)
        {
            seats[0].writes = false;
        }
        // A routine's turn has nobody at the keyboard, so nobody in it writes: what it changed
        // could not be answered for. It is still a team where the work calls for one (the
        // user's decision, 2026-11-21: that is what Orochi is for) — the same seats a message
        // would get, each read-only, held back by the same cost gate and by the routine budget
        // before it started, and all of it inside the one turn the keeper reports on.
        if message.origin == Some("routine")
            && (self.routine_reach() == "read"
                || message.checkpoint.as_ref().is_some_and(|c| c.read_only))
        {
            for seat in &mut seats {
                seat.writes = false;
            }
        }
        // The seat that holds the whole request is the lead, whatever kind of work it is.
        if self.config.manager.drive == "lead"
            && phase.is_none()
            && self.charge.is_none()
            && seats[0].writes
        {
            seats[0].name = "lead";
        }
        if message.origin.is_none()
            && (crate::router::profiler::solo_request(&message.text) || profile.seats == Some(1))
        {
            seats.truncate(1);
        }
        // The light level is one agent; the thorough level always has someone reading the
        // work beside the one doing it.
        match self.level {
            Level::Light if !routine => seats.truncate(1),
            Level::Thorough
                if !routine
                    && !crate::router::profiler::solo_request(&message.text)
                    && seats.len() == 1
                    && seats[0].writes
                    && phase.is_none_or(|p| p.stage == IMPLEMENT) =>
            {
                seats.push(crate::router::roles::PARTNER);
            }
            _ => {}
        }
        // A seat is a whole session and costs like one however small the work turns out to be.
        // A level the person chose is their word for what it is worth.
        if seats.len() > 1
            && self.level == Level::Standard
            && self.config.org.cost_gate
            && !crate::router::staffing::explicit_reader(&message.text)
            && !crate::router::staffing::independent_development(&profile, &message.text)
            && !crate::router::roles::worth_seating(&self.config, self.store, &profile)
        {
            seats.truncate(1);
            self.view
                .note("a second agent would cost more than work like this has; going with one");
        }
        if seats.len() > 1
            && self.level == Level::Standard
            && !crate::router::staffing::explicit_reader(&message.text)
            && crate::resources::room() == crate::resources::Room::Short
        {
            seats.truncate(1);
            self.view
                .note("this machine is almost out of memory; going with one agent");
        }
        if staffing.writers > 0 && !routine && seats[0].writes && self.config.adaptive.project_team
        {
            seats.truncate(1 + staffing.readers);
        }
        seats.truncate(staffing.limit);
        let beside: Vec<Role> = if !guest
            && self.feed.is_some()
            // `/solo` asks for one agent; a step of a plan carries Solo for its own reason.
            && match phase {
                Some(phase) => phase.stage == IMPLEMENT,
                None => routine_team || !matches!(message.steps, Steps::Solo),
            } {
            seats[1..].to_vec()
        } else {
            vec![]
        };
        let own_session = phase.is_none() && !guest;
        // The member this turn was given to, on its own session. What belongs to the lead — its
        // name in the room, its plan and what waits to be told to it — is left for the lead.
        let charge = self.charge.clone().filter(|_| own_session);
        // A solo chat has its own fallback contract, including one turn on
        // each available agent when same-route retries are disabled.
        let team_turn = !beside.is_empty()
            || staffing.writers > 0
            || message.from_helpers
            || self
                .background
                .helpers
                .iter()
                .any(|h| h.post.request == self.background.request);
        turn.parallel_requested = own_session
            && !routine
            && !message.from_helpers
            && crate::router::profiler::parallel_implementation(
                &crate::router::profiler::request_prose(&message.text.to_lowercase()),
            );
        turn.lead_overrides = (own_session && seats[0].writes && team_turn && !routine)
            .then(|| self.options.overrides.clone());
        // A phase is routed on its own merits, in its own session.
        let mut resume = own_session
            .then(|| self.conversation.resume.take())
            .flatten();
        // The conversation's own model is kept only while it would still be picked for the
        // work; a follow-up that outgrows it is routed again rather than answered badly.
        // An agent whose account is cooling down after a usage limit is not kept: the work goes
        // to another agent, which takes the conversation over from its transcript.
        let spent = own_session
            && self
                .conversation
                .current
                .as_ref()
                .is_some_and(|c| self.account_spent(&c.session.agent));
        if spent {
            let agent = self
                .conversation
                .current
                .as_ref()
                .map(|c| c.session.agent.clone())
                .unwrap_or_default();
            let why = if self.store.runtime().is_ok_and(|runtime| {
                scheduler::quota::cooldown_reason(&runtime, &agent, "*", now())
                    == ErrorKind::RateLimit
            }) {
                "is out of quota for now"
            } else {
                "is unavailable for now"
            };
            self.view.note(&format!(
                "{agent} {why} · handing the conversation to another agent"
            ));
            resume = None;
            overrides = Overrides::default();
            profile.handover = self.pick_handover(Some(&agent), &message.text).await;
        } else if (phase.is_some() || self.conversation.current.is_none())
            // At the persistent level the lead's first route is the scorer's, which puts a model's
            // own level that keeps working first: measured 2026-12-17, the decision model's pick
            // (laya: OpenCode) pinned the agent and the run never reached Codex's `persistent`.
            && !(self.level == Level::Persistent && phase.is_none() && !guest)
        {
            profile.handover = self.pick_handover(None, &message.text).await;
        }
        let (mut refit, mut kept) = (false, false);
        let outgrown = own_session
            && !spent
            && self
                .conversation
                .current
                .as_ref()
                .is_some_and(|c| !self.agent_can(&c.session, &profile, &policies));
        if outgrown {
            self.view
                .note("this needs more than the model in this conversation · picking again");
            resume = None;
        }
        if let Some(current) = self
            .conversation
            .current
            .as_ref()
            .filter(|_| own_session && !outgrown && !spent)
        {
            // The session is the conversation's; the model and its level are the task's. Each
            // message is scored again among this agent's models and the choice is set in the
            // session it already has. What the person pinned, or asked for in words, stays.
            let session = &current.session;
            kept = current.kept
                && self
                    .config
                    .agents
                    .iter()
                    .any(|agent| agent.id == session.agent && agent.admits(&session.model));
            let pinned = self.options.overrides.model.is_some() || kept;
            overrides = Overrides {
                agent: Some(session.agent.clone()),
                model: pinned.then(|| session.model.clone()),
                // A model pin alone leaves a new profile free to choose the effort.
                // The scheduler can recover the previous level from a loaded session.
                reasoning: if kept || (pinned && !current.loadable) {
                    session.reasoning.clone()
                } else {
                    self.options.overrides.reasoning.clone()
                },
                // Only a mode the person chose is carried on (below, and `--mode`). Any other
                // is chosen again for the approval now in force: one kept from before would
                // go on in full access after `/confirm ask`.
                mode: self.options.overrides.mode.clone(),
            };
            refit = !pinned;
            if current.loadable {
                resume = Some(session.session_id.clone());
            }
        }
        // Asked to think harder or to hurry: the conversation's model moves one rung of reasoning
        // that way in the session it already has. Where its ladder ends, the work is routed again
        // one step up or down; a fresh route is asked for one step more or less from the start.
        let mut paced = None;
        // A hurry is for the message that asked for it: the level it left comes back with the
        // next one. Thinking harder stays. A lowered level that stuck cost every later turn,
        // and the reading that lowered it ("do it again", 2026-12-18) was wrong.
        let mut hurried: Option<Option<String>> = None;
        if profile.pace.is_some() {
            profile.pace = crate::decision::confirm_pace(
                &self.config,
                &policies,
                self.store,
                self.root,
                &message.text,
            )
            .await
            .unwrap_or_else(|error| {
                tracing::debug!(%error, "a pace nobody confirmed is not acted on");
                None
            });
        }
        if let Some(pace) = profile.pace {
            let held = self
                .conversation
                .current
                .as_ref()
                .filter(|_| own_session && !outgrown && !spent);
            let (line, difficulty) = match held {
                Some(current) if current.efforts.is_empty() => {
                    // Levels this model offers were not recorded: the scorer picks one for the
                    // harder or easier ask, on the same model and in the same session.
                    overrides.model = Some(current.session.model.clone());
                    overrides.reasoning = None;
                    refit = false;
                    kept |= pace == Pace::Deeper;
                    (pace_line(pace, None), Some(profile.complexity.paced(pace)))
                }
                Some(current) => {
                    let from = current.session.reasoning.as_deref();
                    match crate::effort::step(&current.efforts, from, pace) {
                        Some(level) => {
                            let line = pace_line(pace, Some((from.unwrap_or("default"), &level)));
                            if pace == Pace::Faster {
                                hurried = Some(from.map(str::to_owned));
                            }
                            kept |= pace == Pace::Deeper;
                            overrides.model = Some(current.session.model.clone());
                            overrides.reasoning = Some(level);
                            refit = false;
                            (line, None)
                        }
                        None => {
                            overrides = Overrides::default();
                            resume = None;
                            refit = false;
                            kept = false;
                            (
                                match pace {
                                    Pace::Deeper => format!(
                                        "{} is already thinking as hard as it can · picking a stronger model",
                                        current.session.model
                                    ),
                                    Pace::Faster => format!(
                                        "{} is already at its quickest · picking a faster model",
                                        current.session.model
                                    ),
                                },
                                Some(profile.complexity.paced(pace)),
                            )
                        }
                    }
                }
                None => (pace_line(pace, None), Some(profile.complexity.paced(pace))),
            };
            self.view.note(&line);
            self.note_in_thread(&line);
            paced = difficulty;
        }
        // Session modes are per model: only reuse one for the route it came from.
        let route = overrides
            .agent
            .as_deref()
            .zip(overrides.model.as_deref())
            .map(|(agent, model)| format!("{agent}/{model}"));
        if !spent
            && !guest
            && self.approval.chosen
            && self.approval.mode.is_some()
            && (route.is_none() || route == self.approval.route)
        {
            overrides.mode = self.approval.mode.clone();
        }
        // A resumed agent can silently keep the old stdio MCP process from a different
        // host. Its mailbox addresses the wrong room or no longer exists. Give a returning
        // team lead a fresh session, with the transcript and the persisted plan below.
        if own_session
            && !beside.is_empty()
            && seats[0].writes
            && resume.is_some()
            && self.config.adaptive.project_team
            && self.options.resume.is_none()
        {
            resume = None;
            refit = false;
            self.view
                .note("rejoining the team with a fresh mailbox and the saved conversation");
        }
        // A long session that has stopped getting anywhere is not resumed, and what was said in
        // it is not replayed: the wake carries the request and the open steps, the checkout has
        // the rest (arXiv 2611.33893, RQ3: fresh sessions progressed faster in every comparison).
        let fresh = std::mem::take(&mut self.fresh_start)
            && own_session
            && message.origin == Some("persist");
        if fresh {
            resume = None;
            refit = false;
            if !kept {
                overrides = self.options.overrides.clone();
            }
        }
        if resume.is_some() && !self.conversation.turns.is_empty() {
            turn.history = Some(self.conversation.transcript());
        }
        let routing_request = self
            .persisting
            .as_ref()
            .filter(|_| message.from_helpers)
            .map_or_else(|| request.to_owned(), Persisting::request);
        let mut task = if resume.is_some() || fresh || self.conversation.turns.is_empty() {
            message.text.clone()
        } else {
            format!(
                "Previous conversation (context):\n{}\nCurrent user request:\n{}",
                self.conversation.transcript(),
                message.text
            )
        };
        if let Some(checkpoint) = &message.checkpoint {
            task = checkpoint.progress.after_hold(&task);
        }
        if matches!(message.origin, Some("project_launch" | "brain_team")) {
            task = format!(
                "You are the development lead for this new Orochi project session. Orochi Brain handed over the brief below. Start development in this checkout. Give the agents already seated concrete assignments. Dispatch independent implementation steps together with set_plan.dispatch or start_team (queue=true). Use list_roles and start_agent for independent verification when needed. Use set_plan when available. Follow the project's permissions and worktree settings, integrate the team's work, verify the result, and report what actually ran and any blockers.\n\n{task}"
            );
        }
        if own_session
            && phase.is_none()
            && charge.is_none()
            && message.origin != Some("routine")
            && let Some(kept) = self.standing()
        {
            task = format!("{kept}\n{task}");
        }
        if let Some(pending) = self.conversation.pending.take() {
            task = format!("{pending}\n\n{task}");
        }
        if let Some(note) = self.background.running_note() {
            task = format!("{task}\n\n{note}");
        }
        for note in std::mem::take(&mut self.stopped) {
            task = format!("{task}\n\n{note}");
        }
        self.descriptor = Some(profile.clone());
        // Inside a plan the seat keeps the step's name; on its own it takes the task's.
        let lead = charge
            .as_ref()
            .map_or(phase.map_or(seats[0].name, |p| p.name), |c| c.name.as_str());
        // The name the lead's session takes in the room, which its helpers are told to write
        // to: the step's or the task's when it is one of several, else the process's own.
        let named = !beside.is_empty() || phase.is_some() || charge.is_some();
        let lead_name = if named {
            lead.to_owned()
        } else {
            crate::mailbox::name_prefix().unwrap_or_else(|| lead.to_owned())
        };
        if own_session && charge.is_none() {
            self.lead_name = Some(lead_name.clone());
            // The lead's session takes its name back from the inbox that held it.
            self.manager.release_inbox();
        }
        // A session that cannot pick up where the last one left off is told where things
        // stand, from Orochi's rows: the plan, the team, the merges.
        if resume.is_none() && own_session && charge.is_none() && !self.reporting_previous {
            let helpers: Vec<(String, String, String)> = self
                .background
                .helpers
                .iter()
                .map(|h| {
                    (
                        h.name.clone(),
                        h.title.clone(),
                        format!("working {}", span(h.started.elapsed())),
                    )
                })
                .collect();
            let directory = self.env().workspace;
            if let Some(block) = self.manager.standing(&helpers, self.root, &directory) {
                task = format!(
                    "Saved work may be stale. Reconcile the plan with the current request and checkout before acting.\n{block}\n\n{task}"
                );
            }
        }
        // Asked on a line of its own: the store is one connection behind a lock, and the
        // condition below holds it for as long as its body runs.
        let behind = match &self.recorded {
            Some(recorded) if own_session => recorded
                .thread
                .as_ref()
                .and_then(|thread| recorded.store().behind(thread, true).ok().flatten()),
            _ => None,
        };
        let asked = match &self.recorded {
            Some(recorded) if own_session => recorded
                .thread
                .as_ref()
                .and_then(|thread| recorded.store().tell_tasks(thread).ok().flatten()),
            _ => None,
        };
        let unseen = match &self.recorded {
            Some(recorded) if own_session && !task.contains("The check `") => recorded
                .thread
                .as_deref()
                .zip(recorded.turn.as_deref())
                .and_then(|(thread, turn)| {
                    follow::unseen_checks(&recorded.store(), thread, turn)
                        .ok()
                        .flatten()
                }),
            _ => None,
        };
        // Pieces that waited for a member under a console that is gone were never started.
        let host = self.background.host();
        let left = match &self.recorded {
            Some(recorded) if own_session => recorded
                .thread
                .as_deref()
                .and_then(|thread| recorded.store().left_waiting(thread, &host).ok())
                .filter(|titles| !titles.is_empty())
                .map(|titles| {
                    format!(
                        "These pieces of work were waiting for a member to be free when this conversation last stopped, and were never started. Give them out again where they are still wanted:\n{}",
                        titles
                            .iter()
                            .map(|title| format!("  - {title}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                }),
            _ => None,
        };
        for said in [asked, behind, unseen, left].into_iter().flatten() {
            task = format!("{said}\n\n{task}");
        }
        if own_session
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Ok(names) = recorded.store().given_names(thread)
        {
            #[cfg(unix)]
            if let Some(left) = crate::leftovers::note(thread) {
                task = format!("{left}\n\n{task}");
            }
            // The person knows the team by its names, the agents by its keys.
            let used: Vec<String> = crate::activity::names::used(&message.text, &names)
                .into_iter()
                .map(|(key, name)| match key {
                    key if key.eq_ignore_ascii_case(
                        charge.as_ref().map_or("lead", |c| c.name.as_str()),
                    ) =>
                    {
                        format!("{name} is you")
                    }
                    "lead" => format!("{name} is the agent leading this conversation"),
                    _ => format!("{name} is the member `{key}`"),
                })
                .collect();
            if !used.is_empty() {
                task = format!("Names the user uses here: {}.\n\n{task}", used.join("; "));
            }
        }
        if own_session && charge.is_none() && !self.reporting_previous {
            // What other projects said before this console started is heard by the first turn.
            if let Some(feed) = self.feed.as_ref()
                && let Ok(mail) = feed.mailbox.take_project_mail(&feed.channel)
            {
                for (from, body) in mail {
                    self.manager
                        .project_mail(&from, crate::context::bounded(&body, 4_000), 0);
                }
            }
            let held = self.manager.held();
            if !held.is_empty() {
                task = format!("{}\n\n{task}", held.join("\n\n"));
            }
        }
        if !guest && self.feed.is_some() {
            task = format!(
                "If the user corrects the task while it is running, use the newest instruction. Identify the affected assignments and send each affected direct report only the constraints it needs, using send_message with steer=true for a running report. For a finished or unreachable report, keep the revision with your review notes. Recheck work done under the old instructions before merging and seek fresh approval for an outdated merge decision.\n\n{task}"
            );
        }
        // Include the current roles even when resuming a session: settings can change between turns.
        if let Some(charge) = &charge {
            let (learn, learning) = background::Learn::open(
                self.data,
                &self.config,
                self.store,
                self.root,
                None,
                true,
                &profile.task_type,
                None,
            )
            .unzip();
            self.charge_learn = learn;
            task = format!(
                "You are `{}`, a member of this conversation. The user's request below was given to you directly, not through the agent leading the conversation: do it yourself, in the user's own checkout, and answer the user, who reads your final reply in the conversation under your name. The lead is told what you did; do not report to it or wait for it.\n\n{}{task}",
                charge.name,
                learning.unwrap_or_default()
            );
        } else if own_session
            && (self.config.manager.drive == "lead" || !self.config.org.roles.is_empty())
        {
            let record = crate::memory::Memory::open(self.data, &self.config.memory)
                .filter(|_| self.config.memory.lead_record)
                .and_then(|m| {
                    m.place(self.store, self.root)
                        .ok()
                        .and_then(|p| m.record_note(&p))
                })
                .map(|note| format!("\n\n{note}"))
                .unwrap_or_default();
            task = format!(
                "{}{record}\n\nThe user's request:\n{task}",
                crate::org::lead_brief(&self.config.org)
            );
        }
        // What the team worked out is the lead's to read before it divides the work, and to
        // put right once the team has reported.
        if charge.is_none() && own_session && !guest {
            // Orochi Brain's team is the projects it hands work to: its ways are about the
            // brief, filed under one kind, and come up when a result is back.
            let resident = self.is_resident();
            let result = resident && message.origin == Some(crate::activity::assignments::ORIGIN);
            if !message.from_helpers && is_request(message.origin) {
                self.team_learn = None;
            }
            let fresh_note = self.team_learn.is_none();
            if fresh_note && (message.from_helpers || result || is_request(message.origin)) {
                let (learn, shown) = background::Learn::open_team(
                    self.data,
                    &self.config,
                    self.store,
                    self.root,
                    if resident {
                        background::HANDOVER
                    } else {
                        &profile.task_type
                    },
                    None,
                )
                .unzip();
                self.team_learn = learn;
                if let Some(shown) = shown.filter(|s| !s.is_empty()) {
                    task = format!("{shown}{task}");
                }
            }
            if result && self.team_learn.is_some() {
                task = format!("{}\n\n{task}", background::HANDING);
            } else if message.from_helpers && self.team_learn.is_some() {
                task = format!("{}\n\n{task}", background::TEAM);
            }
            if from_brain(message.origin) {
                task = format!("{}\n\n{task}", background::HANDED);
            }
        }
        // First, not last. Appending it changes what a prompt ends with, which several tests
        // pin for their own reasons; and a small model told at the end to match the user's
        // language, after pages of English instructions, answered in English anyway.
        // The persistent level runs its lead long and tells it how the request is carried on.
        let persist = self.level == Level::Persistent && own_session && !guest;
        self.background.continuous = persist;
        if persist && is_request(message.origin) && !message.from_helpers {
            task = format!("{}\n\n{task}", persist::BRIEF);
        } else if own_session
            && !guest
            && !persist
            && !routine
            && phase.is_none()
            && self.may_answer()
        {
            task = format!("{}\n\n{task}", follow::ENDING);
        }
        if own_session && matches!(message.origin, Some(follow::ORIGIN | follow::ANSWER)) {
            task = format!("{}\n\n{task}", follow::ON_BEHALF);
        }
        task = format!("{LANGUAGE}\n\n{task}");
        if staffing.writers > 0 && !beside.is_empty() {
            task = format!(
                "The reading peer does one short inspection and reports promptly. Keep implementing while it reads. The lead owns integration and coordinates shared checks.\n\n{task}"
            );
        }
        if seats[0].writes && !routine && self.config.adaptive.project_team {
            task = format!("{}\n\n{task}", staffing.instructions());
            if staffing.writers > 0
                || staffing.requested.is_some_and(|n| n > 3)
                || staffing.reason.starts_with("quota")
            {
                let line = format!(
                    "team plan · {} suggested · {} readers · {} possible worktrees · {} direct writers ({} leads) · {} levels below the lead · limit {} ({})",
                    staffing.suggested,
                    staffing.readers,
                    staffing.writers,
                    staffing.direct_writers,
                    staffing.direct_writing_leads,
                    staffing.depth,
                    staffing.limit,
                    staffing.reason
                );
                self.view.note(&line);
                self.note_in_thread(&line);
            }
        }
        if !beside.is_empty() {
            task = format!(
                "{task}\n\n{}",
                alongside(lead, &beside, message.origin == Some("routine"))
            );
            self.view.launched(
                &format!(
                    "{} beside {lead} · read only, talking over the mailbox",
                    agents(beside.len())
                ),
                beside
                    .iter()
                    .map(|role| (role.name.to_owned(), String::new()))
                    .collect(),
            );
        }
        // Each seat of this turn is a row, so a client can show who is at the table, and the
        // read-only seats' work stays on their own lanes rather than in the transcript.
        let recorded_seats = self.seat_rows(
            lead,
            phase.map(|p| p.name),
            !seats[0].writes,
            &beside,
            if !beside.is_empty() {
                "seats"
            } else if profile.task_type == "discussion" {
                "discussion"
            } else {
                "solo"
            },
        );
        let mut asides: Vec<(&'static str, mpsc::UnboundedReceiver<ExecutionEvent>)> = Vec::new();
        let mut aside_runs = Vec::new();
        for role in &beside {
            let (sender, receiver) = mpsc::unbounded_channel();
            asides.push((role.name, receiver));
            aside_runs.push((
                role.clone(),
                crate::router::roles::beside_profile(
                    role,
                    &profile,
                    staffing.writers > 0 && !routine,
                ),
                beside_seat(
                    lead,
                    role,
                    &seats,
                    &message.text,
                    message.origin == Some("routine"),
                    staffing.writers > 0,
                ),
                sender,
            ));
        }
        let (events, mut received) = mpsc::unbounded_channel();
        // What is typed while the lead works is offered to its turn as well as queued; one
        // the agent took (`Progress::Steered`) leaves the queue.
        let steering = std::sync::Arc::new(crate::acp::Steering::under(&self.approval.standing));
        // What was typed while this turn was being set up is waiting already.
        let mut finished: BTreeSet<&'static str> = BTreeSet::new();
        let mut reply = String::new();
        // The design's division of the work is for Orochi, which shows the order instead.
        let mut withhold = Withhold::new(phase.is_some_and(|p| p.stage == DESIGN));
        let mut pending: Option<Pending> = None;
        let mut signalled = false;
        let mut stopping = false;
        let mut exiting: Option<Instant> = None;
        let mut listening = true;
        let headless = self.headless;
        // The lead of work that writes may ask for helpers, for the length of its turn; a seat
        // beside it, a guest turn and a discussion may not.
        // A resident, and any routine's own turn, may also ask to be woken later; that is all a
        // routine's turn is offered, since it reads only and runs no helpers.
        let routine_turn = message.origin == Some("routine");
        let by_person = message.origin.is_none();
        let said = if by_person {
            message.text.clone()
        } else {
            String::new()
        };
        let resident = self.is_resident();
        let project_tools = phase.is_none() && resident && !routine_turn;
        let brain_check = routine_turn && is_brain_check(self.recorded.as_ref());
        let may_schedule = self.config.routines.enabled
            && own_session
            && (routine_turn || resident)
            && !brain_check;
        let lead_reads_project_mail = own_session
            && charge.is_none()
            && !routine_turn
            && !self.config.org.links.is_empty()
            && seats[0].writes
            && !guest;
        let _delegation = ((seats[0].writes && !guest)
            || (routine_turn && may_schedule)
            || project_tools
            || brain_check)
            .then(|| {
                crate::mailbox::delegate_tier(
                    named.then_some(lead),
                    crate::mailbox::Tier {
                        observer: brain_check,
                        manager: self.config.manager.enabled && own_session && !routine_turn,
                        team: false,
                        link: lead_reads_project_mail,
                        schedule: may_schedule,
                        project: project_tools,
                        project_read: resident && own_session && routine_turn,
                    },
                )
            })
            .flatten();
        let env = self.env();
        let mut descriptor = profile.clone();
        // A turn Orochi began for work under way is staffed as that work is: a lead told that
        // its helpers had finished was refused the next ones, and ended working alone
        // (read from the user's store, 2026-12-26: "limit 1 ... single" in every such turn).
        let carried = matches!(
            message.origin,
            Some("persist" | "background" | "merge" | "mail")
        );
        let single_request = solo && !carried
            || crate::router::profiler::solo_request(&message.text)
            || descriptor.seats == Some(1);
        if single_request {
            descriptor.seats = Some(1);
        }
        let mut can_offer = true;
        self.queue.retain_mut(|queued| {
            can_offer &= steerable(queued);
            if !can_offer {
                return true;
            }
            if note_to_members(
                self.feed.as_ref(),
                self.recorded.as_ref(),
                &lead_name,
                &queued.text,
            ) {
                absorb_note(self.recorded.as_ref(), queued);
                return false;
            }
            queued.steering_offer = Some(offer_message(&steering, queued));
            true
        });
        steering.defer_input(
            self.queue
                .iter()
                .any(|queued| merge_barrier(queued) && queued.steering_offer.is_none()),
        );
        if self.queue.iter().any(merge_barrier) {
            let scope = self.background.request;
            self.manager.invalidate_approvals(scope);
            if let Some(feed) = &self.feed {
                self.background
                    .merge_revisions
                    .insert(scope, crate::activity::millis());
                team_finish::cancel_scope(
                    feed,
                    &mut self.background,
                    &env,
                    self.recorded.as_ref(),
                    &mut self.results,
                    scope,
                );
            }
        }
        let lead_read_only = !seats[0].writes;
        // What the lead is at, for the look another agent takes at any turn that runs long,
        // whatever the level (`look_over`): never at `light`, which is one agent and one pass,
        // nor for a routine or a guest.
        let watching = (own_session
            && !guest
            && self.level != Level::Light
            && message.origin != Some("routine"))
        .then(|| match &self.persisting {
            Some(persisting) => Some(persisting.request()),
            None => (!message.from_helpers).then(|| bounded(&message.text, 4_000)),
        })
        .flatten();
        // Work has a ticket before it begins: the lead's own, in the conversation's session.
        let ticketed_from = crate::activity::millis();
        let mut ticket_asked = !(watching.is_some()
            && charge.is_none()
            && self.headless
            && self.config.scheduler.tickets
            && !lead_read_only);
        if watching.is_some()
            && !single_request
            && parent_limit > 1
            && self.config.scheduler.check_secs > 0
        {
            let now = Instant::now();
            self.background.watch.get_or_insert(background::Watch {
                started: now,
                last: now,
                checks: 0,
            });
        }
        let persisting = &mut self.persisting;
        let corrections = &mut self.corrections;
        let since = self.interrupt;
        let helpers = &mut self.background;
        let manager = &mut self.manager;
        let results = &mut self.results;
        let asks = &mut self.asks;
        let trusted = &mut self.trusted;
        let (tty, is_headless) = (self.tty, self.headless);
        let chord = &mut self.chord;
        let announced = &mut self.announced;
        let recorded = self.recorded.as_ref();
        let approval = &mut self.approval;
        let answering = &mut self.answering;
        let level = self.level;
        let queue = &mut self.queue;
        let keyboard = &mut self.keyboard;
        let feed = &mut self.feed;
        let root = self.root;
        let mut screen = Screen::new(&mut self.view);
        sync_pane(screen.view, helpers, results);
        // The lead takes its place first and each seat after the one before it, so each sees
        // what the earlier ones took and finds them in the mailbox, however long its own
        // discovery ran.
        let order = crate::mailbox::Order::new(1 + beside.len());
        let execution_start = Instant::now();
        let mut inbox = LeadInbox {
            recorded,
            seat: recorded_seats[0].as_ref(),
            own_session,
            last: 0,
            revised: false,
        };
        let foreground = crate::interrupt::Foreground::new();
        turn.own = own_session && recorded.is_some();
        #[cfg(unix)]
        crate::leftovers::work_for(recorded.and_then(|r| r.thread.as_deref()));
        turn.keep_warm = own_session && !crate::resources::keep_warm(&self.config).is_zero();
        if own_session {
            turn.warm = self.warm.take();
        }
        let result = {
            let run = foreground.run(scheduler::run_tracked(
                &execution_config,
                &policies,
                self.store,
                self.root,
                RunOptions {
                    task,
                    descriptor: Some(profile.clone()),
                    routing_request: Some(routing_request.clone()),
                    difficulty: paced.or_else(|| {
                        phase
                            .filter(|p| p.asks_less)
                            .map(|_| profile.complexity.eased())
                    }),
                    overrides,
                    dry_run: false,
                    json: false,
                    resume,
                    permission: approval.confirm,
                    interactive: true,
                    attachments: message.attachments,
                    peer: named.then(|| lead.to_owned()),
                    verify: seats[0].writes,
                    // A discussion changes nothing in the repository; only the talking matters.
                    read_only: !seats[0].writes,
                    place: Some(order.place(0)),
                    seat: recorded_seats[0].clone(),
                    answerer: answerer(approval.confirm, headless),
                    background: false,
                    persist,
                    steering: Some(steering.clone()),
                    refit,
                },
                Some(events),
                turn,
            ));
            let (config, store, rules, order) =
                (execution_config.as_ref(), self.store, &policies, &order);
            // Every other seat runs beside the lead, in this same working tree, reading only.
            let aside_permission = approval.confirm;
            let standing = approval.standing.clone();
            let others: futures::stream::FuturesUnordered<_> = aside_runs
                .into_iter()
                .enumerate()
                .map(|(index, (role, descriptor, task, sender))| {
                    let aside_seat = recorded_seats.get(index + 1).cloned().flatten();
                    let foreground = &foreground;
                    let routing_request = routing_request.clone();
                    let standing = standing.clone();
                    let limits = helpers
                        .mcp_limits
                        .get(&helpers.request)
                        .cloned()
                        .unwrap_or_default();
                    async move {
                        let mut side_turn = scheduler::Turn {
                            inherited_mcp: limits,
                            interrupt: Some(since),
                            ..Default::default()
                        };
                        let result = foreground
                            .run(scheduler::run_tracked(
                                config,
                                rules,
                                store,
                                root,
                                RunOptions {
                                    task,
                                    descriptor: Some(descriptor),
                                    routing_request: Some(routing_request),
                                    difficulty: None,
                                    overrides: Overrides::default(),
                                    dry_run: false,
                                    json: false,
                                    resume: None,
                                    permission: aside_permission,
                                    interactive: true,
                                    attachments: vec![],
                                    peer: Some(role.name.to_owned()),
                                    verify: false,
                                    read_only: true,
                                    place: Some(order.place(index + 1)),
                                    seat: aside_seat,
                                    answerer: answerer(aside_permission, headless),
                                    background: false,
                                    persist: false,
                                    steering: Some(std::sync::Arc::new(
                                        crate::acp::Steering::under(&standing),
                                    )),
                                    refit: false,
                                },
                                Some(sender),
                                &mut side_turn,
                            ))
                            .await;
                        (role.name, result, side_turn.interruption)
                    }
                })
                .collect();
            let interrupt = foreground.run(since.wait());
            let mut ticker = tokio::time::interval(Duration::from_millis(100));
            let mut mail = mail_ticker();
            let mut resized = Resized::listen()?;
            tokio::pin!(run, interrupt, others);
            // A peer can still be flushing its answer when the lead finishes.
            // Keep servicing messages and stop signals, but never wait through
            // a full mailbox timeout for an absent peer.
            let mut closing = None;
            let mut stop_finishes = false;
            let mut drain_until = tokio::time::Instant::now();
            let mut check_stop = true;
            loop {
                if !signalled && (check_stop || !helpers.finishes.is_empty()) {
                    check_stop = false;
                    if let Some(stop) = recorded.and_then(Recorded::pending_stop) {
                        if stop == crate::activity::TurnStop::Team {
                            helpers.stop_request(helpers.request);
                        }
                        foreground.stop();
                    }
                }
                if (others.is_empty() || signalled || stopping)
                    && let Some(result) = closing.take()
                {
                    break result;
                }
                if std::mem::take(&mut inbox.revised) {
                    helpers
                        .mcp_limits
                        .entry(helpers.request)
                        .or_default()
                        .extend(crate::router::mcp_intent::Restrictions::parse(corrections));
                    revise_request(feed.as_ref(), helpers, &env, recorded, results, manager);
                }
                let live_beside = others.len();
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(drain_until), if closing.is_some() => {
                        break closing.take().expect("closing result");
                    }
                    _ = &mut interrupt, if !signalled => {
                        signalled = true;
                        helpers.suspended.insert(helpers.request);
                        manager.invalidate_approvals(helpers.request);
                        if let Some(feed) = feed.as_ref() {
                            team_finish::cancel_scope(feed, helpers, &env, recorded, results, helpers.request);
                        }
                        screen.phase = "Stopping".into();
                    }
                    Some(event) = received.recv() => {
                        // The lead has asked for what it wanted and starts to answer: the
                        // helpers it started are announced as one block, above its words.
                        if matches!(event, ExecutionEvent::Text(..))
                            && let Some(started) = helpers.announcement(true)
                        {
                            let line = launch_line(screen.view, started);
                            screen.interject(line);
                        }
                        if let Some(event) = inbox.receive(event, feed.as_ref(), queue, corrections, persisting, &mut screen) {
                            handle(event, &mut screen, &mut reply, &mut pending, &mut withhold);
                        }
                    }
                    Some((name, event)) = next_aside(&mut asides), if !asides.is_empty() => {
                        announced.heard(&event);
                        match event {
                            ExecutionEvent::Permission(mut request, answer) => {
                                announced.fill(&mut request);
                                queue_ask(asks, trusted, screen.view.term.tty, name, request, answer);
                                if pending.is_none() {
                                    show_ask(screen.view, asks);
                                }
                            }
                            event => aside(event, &mut screen, name),
                        }
                    }
                    Some((name, result, interruption)) = others.next(), if !others.is_empty() => {
                        finished.insert(name);
                        let (state, status, color) = match result {
                            Ok(0) => (crate::activity::SeatState::Done, "finished", MUTED),
                            Ok(130) if interruption.is_none_or(|kind| kind == ErrorKind::Cancelled) => {
                                (crate::activity::SeatState::Cancelled, "stopped", MUTED)
                            }
                            _ => (crate::activity::SeatState::Failed, "failed", WARN),
                        };
                        if let Some(index) = beside.iter().position(|role| role.name == name)
                            && let Some(Some(seat)) = recorded_seats.get(index + 1)
                        {
                            let _ = seat.store.lock().expect("activity store").seat_state(&seat.seat, state);
                        }
                        screen.view.pane.seat_state(name, crate::pane::SeatState::Idle);
                        screen.view.report();
                        let text = screen
                            .view
                            .paint(color, &format!("{status} · {}", span(screen.started.elapsed())));
                        screen.aside(name, &text);
                    }
                    key = keyboard.next(), if listening => {
                        let Some(key) = key else { listening = false; continue };
                        match &key {
                            Key::StopSeat { thread, seat } => {
                                helpers.stop_seat(thread, seat);
                                continue;
                            }
                            Key::StopRequest(target) | Key::InterruptTurn(target) => {
                                if recorded.and_then(|r| r.turn.as_ref()) == Some(target) {
                                    check_stop = true;
                                }
                                continue;
                            }
                            Key::InterruptIdle => continue,
                            Key::Stop(Some(name)) => {
                                helpers.stop(name);
                                continue;
                            }
                            Key::Stop(None) => {
                                stop_finishes = true;
                                if let Some(feed) = &feed {
                                    team_finish::cancel_all(feed, helpers, &env, recorded, results);
                                }
                                helpers.stop_all();
                                continue;
                            }
                            _ => {}
                        }
                        if pending.is_some() && !matches!(key, Key::Queued { .. } | Key::PipeLine(..)) {
                            answer(key, &mut pending, &mut screen);
                            // The lead's question is answered; a seat's may be waiting behind it.
                            if pending.is_none() {
                                show_ask(screen.view, asks);
                            }
                        } else if let Some(said) = match chord.feed(&key) {
                            Chord::Pass => None,
                            Chord::Held => Some(None),
                            Chord::Arm => Some(Some(if helpers.is_empty() {
                                "No team members running"
                            } else {
                                "Press ctrl+x ctrl+k again to stop team members"
                            })),
                            Chord::Fire => {
                                stop_finishes = true;
                                if let Some(feed) = &feed {
                                    team_finish::cancel_all(feed, helpers, &env, recorded, results);
                                }
                                helpers.stop_all();
                                Some(None)
                            }
                        } {
                            if let Some(said) = said {
                                screen.result(MUTED, said);
                            }
                        } else if !asks.is_empty() && !matches!(key, Key::Queued { .. } | Key::PipeLine(..)) {
                            if let Some(line) = answer_ask(key, asks, trusted, screen.view) {
                                screen.view.pane.report.state = crate::pane::State::Working;
                                screen.view.report();
                                screen.interject(line);
                            }
                            show_ask(screen.view, asks);
                        } else if matches!(key, Key::Up) && !queue.is_empty() {
                            // As in Claude Code, Up takes back what is queued, to edit or drop.
                            let withdrawn = steering.withdraw();
                            take_back(queue, &withdrawn, &mut screen);
                            steering.defer_input(queue.iter().any(|queued| {
                                merge_barrier(queued) && queued.steering_offer.is_none()
                            }));
                        } else {
                            let already_waiting = matches!(key, Key::PipeLine(_, at) if at <= execution_start);
                            let action = press(&mut screen.view.term, key, root);
                            let first_exit = exiting.take();
                            match action {
                                Action::Send(mut message) => {
                                    message.prequeued &= already_waiting;
                                    let can_offer = !signalled && !stopping && steerable(&message)
                                        && queue.iter().all(|queued| queued.steering_offer.is_some());
                                    if can_offer
                                        && note_to_members(feed.as_ref(), recorded, &lead_name, &message.text)
                                    {
                                        absorb_note(recorded, &message);
                                        screen.interject(screen.view.handed(&message.text));
                                        continue;
                                    }
                                    if merge_barrier(&message) {
                                        manager.invalidate_approvals(helpers.request);
                                        if let Some(feed) = &feed {
                                            let scope = helpers.request;
                                            helpers.merge_revisions.insert(scope, crate::activity::millis());
                                            team_finish::cancel_scope(feed, helpers, &env, recorded, results, scope);
                                        }
                                        if !can_offer {
                                            steering.defer_input(true);
                                        }
                                    }
                                    if can_offer {
                                        message.steering_offer = Some(offer_message(&steering, &message));
                                    }
                                    enqueue(message, queue, approval, &mut screen);
                                    approval.keep(recorded);
                                }
                                Action::Cycle => {
                                    approval.cycle();
                                    approval.keep(recorded);
                                }
                                // Both stop the turn and keep what is typed; what is queued is
                                // sent next, as in Claude Code.
                                Action::Escape | Action::Interrupt => {
                                    screen.phase = "Stopping".into();
                                    foreground.stop();
                                }
                                Action::Exit => {
                                    exiting = first_exit;
                                    if Twice::again(&mut exiting) {
                                        stopping = true;
                                        screen.phase = "Stopping".into();
                                        foreground.stop();
                                    } else {
                                        screen.result(MUTED, "Press Ctrl-D again to exit");
                                    }
                                }
                                // A closed pipe or terminal just means no more input.
                                Action::Quit => {
                                    if screen.view.term.tty {
                                        stopping = true;
                                    } else {
                                        listening = false;
                                    }
                                }
                                Action::None => {}
                            }
                        }
                        screen.set_status(&approval.label(), queue.len());
                    }
                    _ = ticker.tick(), if !signalled && (screen.view.term.tty || recorded.is_some()) => {
                        check_stop = true;
                        if is_headless
                            && !routine_turn
                            && let Some(recorded) = recorded
                            && let Some(thread) = &recorded.thread
                        {
                            answering.look(&env.config, level, &recorded.activity, thread, (env.root, env.data), env.config_path.as_deref());
                        }
                        if screen.view.term.tty {
                            screen.tick();
                            screen.set_status(&approval.label(), queue.len());
                        }
                    }
                    _ = mail.tick(), if feed.is_some() && !signalled && !stopping && closing.is_none() => {
                        if recorded.and_then(Recorded::pending_stop).is_some() {
                            check_stop = true;
                            continue;
                        }
                        let pending_correction = inbox.pending(feed.as_ref());
                        if pending_correction {
                            revise_request(feed.as_ref(), helpers, &env, recorded, results, manager);
                        }
                        screen.mail(feed.as_mut().expect("feed"));
                        let started = grant(
                            feed.as_ref().expect("feed"),
                            helpers,
                            env.clone(),
                            recorded,
                            Some(&descriptor),
                            live_beside,
                            lead_read_only,
                            Decide { manager, asks, results, tty, headless: is_headless, lead: lead_name.clone(), by_person, said: said.clone(), request: &message.text, single: !carried && (solo || staffing.reason == "single"), unattended: routine_turn, lead_reads_project_mail, merge_pending: stop_finishes || pending_correction || queue.iter().any(merge_barrier) },
                        );
                        if !started.is_empty() {
                            helpers.launched(started);
                            sync_pane(screen.view, helpers, results);
                        }
                        if let Some(request) = &watching
                            && !single_request && parent_limit > 1
                            && (staffing.writers == 0 || staffing.limit > 2)
                            && live_beside == 0
                            && !pending_correction && !queue.iter().any(merge_barrier)
                            && let Some((name, title, standing)) = look_over(
                                helpers,
                                env.clone(),
                                recorded,
                                &lead_name,
                                persisting.as_ref().map_or_else(
                                    || with_corrections(request, corrections),
                                    Persisting::request,
                                ).as_str(),
                                manager.plan.as_ref(),
                                &descriptor,
                                parent_limit,
                            )
                        {
                            let line = screen.view.paint(MUTED, &format!("  ⎿ {standing}"));
                            screen.interject(line);
                            helpers.launched(vec![(name, title)]);
                            sync_pane(screen.view, helpers, results);
                        }
                        if let Some(started) = helpers.announcement(false) {
                            let line = launch_line(screen.view, started);
                            screen.interject(line);
                        }
                        if !ticket_asked
                            && screen.working()
                            && !ticketed(screen.plan.is_empty(), manager.plan.as_ref(), helpers, ticketed_from)
                        {
                            ticket_asked = true;
                            let feed = feed.as_ref().expect("feed");
                            if feed
                                .mailbox
                                .report(
                                    &feed.channel,
                                    recorded.and_then(|r| r.thread.as_deref()),
                                    "orochi",
                                    &lead_name,
                                    ticket::NOW,
                                )
                                .is_ok()
                            {
                                let line = screen
                                    .view
                                    .paint(MUTED, "  ⎿ work began with no ticket · the lead is told to cut it");
                                screen.interject(line);
                            }
                        }
                    }
                    event = helpers.next(), if !helpers.is_empty() => {
                        if let background::Event::Ended(name, _) = &event {
                            manager.helper_ended(name, env.clone());
                        }
                        for line in on_helper(event, helpers, results, asks, trusted, announced, screen.view) {
                            screen.interject(line);
                        }
                        for (name, answer) in std::mem::take(&mut helpers.answered) {
                            manager.later_note(answered_note(&name, &answer));
                        }
                        if pending.is_none() {
                            show_ask(screen.view, asks);
                        }
                    }
                    done = manager.next(), if manager.is_busy() => {
                        for line in settle(done, manager, helpers, env.clone(), recorded, &lead_name, Some(descriptor.clone()), screen.view) {
                            screen.interject(line);
                        }
                        if pending.is_none() {
                            show_ask(screen.view, asks);
                        }
                    }
                    _ = resized.recv() => screen.view.term.resized(),
                    result = &mut run, if closing.is_none() => {
                        // The one leading has stopped. The prompts ask it to say so itself,
                        // and one that was refused, failed or simply forgot never does — and
                        // everyone else waits out a read for a voice that has gone.
                        if !finished.is_empty() || !asides.is_empty() {
                            let _ = crate::mailbox::closing_note(lead, None);
                        }
                        if others.is_empty() || !matches!(result, Ok(0)) || signalled || stopping {
                            break result;
                        }
                        drain_until = tokio::time::Instant::now() + Duration::from_secs(3);
                        closing = Some(result);
                    }
                    _ = tokio::task::yield_now(), if !helpers.finishes.is_empty() && !signalled && !stopping && (!manager.is_busy() || stop_finishes) => {
                        if inbox.pending(feed.as_ref()) {
                            revise_request(feed.as_ref(), helpers, &env, recorded, results, manager);
                        }
                        team_finish::step(feed.as_ref().expect("mailbox"), helpers, &env, recorded, results, stop_finishes || closing.is_some());
                    }
                }
            }
        };
        signalled |= since.interrupted();
        if let Some(feed) = &feed {
            let scope = helpers.request;
            team_finish::cancel_scope(feed, helpers, &env, recorded, results, scope);
        }
        while let Ok(event) = received.try_recv() {
            if let Some(event) = inbox.receive(
                event,
                feed.as_ref(),
                queue,
                corrections,
                persisting,
                &mut screen,
            ) {
                handle(event, &mut screen, &mut reply, &mut pending, &mut withhold);
            }
        }
        let pending_correction = inbox.pending(feed.as_ref());
        if inbox.revised || pending_correction {
            helpers
                .mcp_limits
                .entry(helpers.request)
                .or_default()
                .extend(crate::router::mcp_intent::Restrictions::parse(corrections));
            revise_request(feed.as_ref(), helpers, &env, recorded, results, manager);
        }
        turn.user_followup_pending =
            pending_correction || steering.has_pending() || queue.iter().any(merge_barrier);
        for message in queue {
            message.steering_offer = None;
        }
        let held = withhold.finish();
        if !held.is_empty() {
            screen.text(&held);
        }
        for (name, receiver) in &mut asides {
            while let Ok(event) = receiver.try_recv() {
                aside(event, &mut screen, name);
            }
        }
        // The seats beside the lead end with it; a question one of them left has nobody to
        // answer to, and is refused rather than left on screen.
        let before = asks.len();
        asks.retain(|ask| !beside.iter().any(|role| role.name == ask.who));
        if asks.len() != before {
            screen.view.term.overlay = None;
            show_ask(screen.view, asks);
        }
        // The lead is done, so the seats beside it have nothing left to answer.
        for name in beside
            .iter()
            .map(|role| role.name)
            .filter(|name| !finished.contains(name))
        {
            screen
                .view
                .pane
                .seat_state(name, crate::pane::SeatState::Idle);
            if let Some(index) = beside.iter().position(|role| role.name == name)
                && let Some(Some(seat)) = recorded_seats.get(index + 1)
            {
                let _ = seat
                    .store
                    .lock()
                    .expect("activity store")
                    .seat_state(&seat.seat, crate::activity::SeatState::Cancelled);
            }
            let text = screen.view.paint(
                MUTED,
                &format!(
                    "stopped, the work is done · {}",
                    span(screen.started.elapsed())
                ),
            );
            screen.aside(name, &text);
        }
        if let Some(feed) = feed.as_mut() {
            screen.mail(feed);
        }
        if own_session {
            self.warm = turn.warm.take();
        }
        screen.view.pane.report.interrupted =
            signalled || turn.interruption == Some(ErrorKind::Cancelled);
        if let Some(started) = helpers.announcement(true) {
            let line = launch_line(screen.view, started);
            screen.interject(line);
        }
        let verified = screen.verified;
        let (judged, outside) = (screen.judged, screen.outside);
        let own_agents = screen.delegated;
        // Still none at the end: Orochi cuts it, so the board is never empty of work done.
        let uncut = watching.is_some()
            && charge.is_none()
            && self.headless
            && self.config.scheduler.tickets
            && !lead_read_only
            && screen.working()
            && !ticketed(
                screen.plan.is_empty(),
                manager.plan.as_ref(),
                helpers,
                ticketed_from,
            );
        screen.done();
        if uncut
            && let Some(recorded) = recorded
            && let (Some(thread), Some(turn)) = (&recorded.thread, &recorded.turn)
        {
            ticket::cut(
                &self.config,
                &recorded.activity,
                thread,
                turn,
                (self.root, self.data),
            );
        }
        sync_pane(screen.view, helpers, results);
        // A helper's question outlives the turn, and is put back after the turn's end: the end
        // says `done` over the `blocked` the question had set, and the pane went on saying
        // `working` until the next helper said something.
        if !asks.is_empty() {
            show_ask(screen.view, asks);
        }
        // Only a turn holding the conversation can be judged by what the user does next; a guest
        // or a phase is answered for elsewhere. A message queued while it ran was written before
        // the answer was seen, so it is no verdict on it.
        self.awaiting = None;
        // Stopping a turn says only that something was wrong, not what: the user may have
        // forgotten to say something as easily as the agent may have gone astray. What they
        // do next tells which, so it waits for that too.
        let continuation = turn.continuation.take().filter(|c| {
            !turn
                .retired
                .contains(&(c.session.agent.clone(), c.session.model.clone()))
        });
        turn.user_interrupted = signalled || stopping;
        let stopped = signalled || turn.interruption == Some(ErrorKind::Cancelled);
        if let Some(run) = continuation
            .as_ref()
            .filter(|_| {
                (turn.interruption.is_none() || stopped)
                    && !guest
                    && phase.is_none()
                    && self.queue.is_empty()
            })
            .map(|c| c.run_id.clone())
        {
            self.awaiting = Some(Awaiting {
                run,
                interrupted: stopped,
            });
        }
        // Follow-up messages continue the phase that did the work; a guest turn changes nothing.
        let continues = !guest && phase.is_none_or(|p| p.stage == IMPLEMENT);
        if let Some(mut continuation) = continuation.filter(|_| continues) {
            if let Some(before) = hurried {
                continuation.session.reasoning = before;
            }
            continuation.kept = kept;
            self.approval.modes = continuation.modes.clone();
            let session = &continuation.session;
            let route = format!("{}/{}", session.agent, session.model);
            let moved = self.approval.route.as_ref() != Some(&route);
            // The model may change with each message; a mode that went along is still chosen.
            if !self.approval.chosen
                || moved && self.approval.mode.is_some() && self.approval.mode != session.mode
            {
                self.approval.mode = session.mode.clone();
                self.approval.chosen = false;
            }
            self.approval.route = Some(route);
            self.conversation.current = Some(continuation);
        } else if continues
            && self
                .conversation
                .current
                .take_if(|c| {
                    turn.retired
                        .contains(&(c.session.agent.clone(), c.session.model.clone()))
                })
                .is_some()
            && !self.reporting_previous
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
        {
            // A previous successful session must survive an unrelated failure.
            // Only forget a route that this request explicitly retired.
            let _ = recorded.store().set_continuation(thread, None);
        }
        let answered =
            matches!(result, Ok(0 | 1)) && turn.interruption.is_none() && !reply.is_empty();
        // A member given the turn builds its role's way of working as any member does, and
        // here real checks say how the work went.
        if let Some(learn) = self.charge_learn.take()
            && let Some(charge) = self.charge.as_ref().filter(|_| phase.is_none())
        {
            reply = learn.close(
                &reply,
                background::Went {
                    name: &charge.name,
                    route: None,
                    ended: if answered {
                        "finished"
                    } else if turn.interruption.is_some() {
                        "stopped"
                    } else {
                        "failed"
                    },
                    checks: judged,
                    untrusted: outside,
                    settled: true,
                },
            );
        }
        // The team's own way of working is the lead's to write once the team has reported,
        // and is judged by how the whole came out.
        // A lead that waited for its members inside its own turn took their reports as tool
        // answers, and no turn hands them back (a real lead did exactly that, 2026-12-30).
        let took = self.results.iter().any(|f| f.merge_receipt.is_some());
        // Orochi Brain's team is the projects: its way of handing over is judged by how the
        // hand-overs it was just told of came out.
        let handed = (self.is_resident()
            && message.origin == Some(crate::activity::assignments::ORIGIN))
        .then(|| {
            self.recorded.as_ref().and_then(|recorded| {
                let thread = recorded.thread.as_deref()?;
                recorded.store().told_outcome(thread)
            })
        });
        // What the team of a project says Brain's hand-over lacked goes with the hand-over.
        if phase.is_none() && self.charge.is_none() && reply.contains("<need>") {
            let (rest, needs) = crate::memory::split_needs(&reply);
            if let (Some(need), Some(recorded)) = (needs.first(), &self.recorded)
                && let Some(thread) = recorded.thread.as_deref()
                && crate::memory::unsafe_step(need).is_none()
            {
                let _ = recorded.store().assignment_need(thread, need);
            }
            reply = rest;
        }
        // A lead that divided the work among its own CLI's sub-agents has no member to learn
        // from; what it says of dividing is still the team's.
        if (message.from_helpers || took || handed.is_some() || own_agents)
            && phase.is_none()
            && self.charge.is_none()
            && let Some(learn) = &self.team_learn
        {
            let settled = handed.is_some() || !self.team_busy(true);
            let judged = handed.map_or(judged, |outcome| outcome);
            reply = learn.close(
                &reply,
                background::Went {
                    name: crate::memory::TEAM,
                    route: None,
                    ended: if answered {
                        "finished"
                    } else if turn.interruption.is_some() {
                        "stopped"
                    } else {
                        "failed"
                    },
                    checks: judged,
                    untrusted: outside,
                    settled,
                },
            );
            if settled {
                if handed.is_none() {
                    learn.composed(&self.hired, answered && judged != Some(false));
                }
                self.team_learn = None;
            }
        }
        self.keep_playbook();
        // What Brain wrote as the person's policy is taken only from a turn they began.
        if self.is_resident()
            && let Some(recorded) = &self.recorded
            && let Some(thread) = recorded.thread.as_deref()
            && let Ok(Some(resident)) = recorded.store().resident_for(thread)
            && let Err(error) = crate::resident::settle_policy(
                self.data,
                Path::new(&resident.home),
                message.origin.is_none(),
            )
        {
            tracing::warn!(%error, "the policy file was not settled");
        }
        if answered && let Some(charge) = self.charge.as_mut().filter(|_| phase.is_none()) {
            charge.said = Some(reply.clone());
        }
        if answered && phase.is_none() {
            self.conversation.remember(&message.text, &reply);
            if verified && !guest {
                self.worked.push_back((
                    bounded(&message.text, USER_CHARS),
                    bounded(&reply, 1500),
                    profile.task_type.clone(),
                    std::mem::take(&mut self.hired)
                        .into_iter()
                        .collect::<Vec<_>>()
                        .join("+"),
                ));
                while self.worked.len() > 3 {
                    self.worked.pop_front();
                }
            }
        }
        // Between turns the lead keeps its place in the room, so a helper's question reaches
        // the console and wakes it rather than waiting for the user's next message.
        if own_session && charge.is_none() && self.config.manager.enabled && self.feed.is_some() {
            self.manager.hold_inbox(&lead_name, self.root);
        }
        if phase.is_none() {
            // Only a discussion keeps its table for the next message: work is seated per
            // message on its own merits, and `/solo` ends the table either way.
            self.conversation.panel = match message.steps {
                Steps::Solo => None,
                _ if !beside.is_empty() && !seats[0].writes => Some((seats.len(), true)),
                _ if !beside.is_empty() => None,
                _ => self.conversation.panel,
            };
        }
        if guest && answered {
            // The agent holding the conversation did not see this turn; tell it next time.
            self.conversation.pending = Some(format!(
                "Another agent handled the previous request for the user:\n{}",
                bounded(&reply, 4000)
            ));
        }
        if stopping {
            self.queue.clear();
            self.quit = true;
        }
        let code = if turn.user_interrupted { 130 } else { result? };
        let code = if signalled || stopped { 130 } else { code };
        Ok((code, reply))
    }
}

fn note_to_members(
    feed: Option<&Feed>,
    recorded: Option<&Recorded>,
    lead: &str,
    text: &str,
) -> bool {
    let (Some(feed), Some(recorded), true) = (feed, recorded, text.contains('@')) else {
        return false;
    };
    let Some(thread) = &recorded.thread else {
        return false;
    };
    let members = recorded.store().members(thread).unwrap_or_default();
    let names: Vec<String> = members.iter().map(|member| member.name.clone()).collect();
    let mut known = names.clone();
    known.extend([lead.to_owned(), "lead".to_owned()]);
    let aliases = members
        .into_iter()
        .filter_map(|member| Some((member.name, member.display_name?)))
        .chain(
            recorded
                .store()
                .given_names(thread)
                .unwrap_or_default()
                .remove("lead")
                .map(|name| ("lead".to_owned(), name)),
        )
        .collect::<Vec<_>>();
    let mentions = crate::mailbox::member_mentions(text, &known, &aliases);
    if mentions
        .iter()
        .any(|name| name == "channel" || name == "lead" || name == lead)
        || !mentions.iter().any(|name| names.contains(name))
    {
        return false;
    }
    feed.mailbox
        .speak_in(&feed.channel, None, text, Some(thread), None)
        .is_ok()
}

fn absorb_note(recorded: Option<&Recorded>, message: &Message) {
    if let (Some(recorded), Some(turn)) = (recorded, &message.queued) {
        let _ = recorded.store().absorb_queued(turn);
    }
}

fn append_correction(corrections: &mut String, text: &str) {
    if !corrections.is_empty() {
        corrections.push('\n');
    }
    corrections.push_str(text);
    let start = corrections.ceil_char_boundary(corrections.len().saturating_sub(16_384));
    corrections.drain(..start);
}

fn with_corrections(request: &str, corrections: &str) -> String {
    if corrections.is_empty() {
        request.to_owned()
    } else {
        format!(
            "{request}\n\nUser corrections, oldest first. Follow the latest correction where instructions conflict:\n{corrections}"
        )
    }
}

fn revise_request(
    feed: Option<&Feed>,
    helpers: &mut background::Background<'_>,
    env: &background::Env<'_>,
    recorded: Option<&Recorded>,
    results: &mut [background::Finished],
    manager: &mut manager::Manager<'_>,
) {
    let scope = helpers.request;
    manager.invalidate_approvals(scope);
    if let Some(feed) = feed {
        helpers
            .merge_revisions
            .insert(scope, crate::activity::millis());
        team_finish::cancel_scope(feed, helpers, env, recorded, results, scope);
    }
}

/// This receiver belongs to one foreground execution. Neither the names of other
/// seats nor the display text of a notification establish who sent a correction.
struct LeadInbox<'a> {
    recorded: Option<&'a Recorded>,
    seat: Option<&'a crate::activity::SeatRef>,
    own_session: bool,
    last: i64,
    revised: bool,
}

impl LeadInbox<'_> {
    fn pending(&self, feed: Option<&Feed>) -> bool {
        self.own_session
            && self.seat.zip(feed).is_some_and(|(seat, feed)| {
                feed.mailbox.user_correction_pending(seat).unwrap_or(false)
            })
    }

    fn receive(
        &mut self,
        event: ExecutionEvent,
        feed: Option<&Feed>,
        queue: &mut VecDeque<Message>,
        corrections: &mut String,
        persisting: &mut Option<Persisting>,
        screen: &mut Screen<'_>,
    ) -> Option<ExecutionEvent> {
        let ExecutionEvent::Progress(Progress::Steered {
            offer,
            from,
            text,
            correction,
        }) = event
        else {
            return Some(event);
        };
        let accepted = if let Some(offer) = offer {
            let at = queue
                .iter()
                .position(|message| message.steering_offer == Some(offer))?;
            let message = queue.remove(at).expect("offered message");
            absorb_note(self.recorded, &message);
            Some(text)
        } else if let Some((peer, id)) = correction
            && self.own_session
            && id > self.last
            && let Some(feed) = feed
            && let Ok(Some(text)) = feed.mailbox.injected_user_correction(&peer, id, self.seat)
        {
            self.last = id;
            Some(text)
        } else {
            None
        };
        let line = if let Some(text) = accepted {
            self.revised = true;
            if let Some(recorded) = self.recorded
                && let (Some(thread), Some(request)) = (&recorded.thread, &recorded.request_turn)
            {
                let _ = recorded.store().item(
                    thread,
                    request,
                    None,
                    crate::activity::ItemKind::Note,
                    Some("accepted"),
                    Some("user_correction"),
                    &text,
                    None,
                );
            }
            append_correction(corrections, &text);
            if let Some(persisting) = persisting {
                persisting.steered(&text);
            }
            screen.view.handed(&text)
        } else {
            screen.view.paint(
                MUTED,
                &format!("⎿ handed a message from {}", from.unwrap_or_default()),
            )
        };
        screen.interject(line);
        None
    }
}

fn offer_message(steering: &crate::acp::Steering, message: &Message) -> u64 {
    if message.prequeued {
        steering.offer_prequeued(&message.text)
    } else {
        steering.offer(&message.text)
    }
}

fn merge_barrier(message: &Message) -> bool {
    !message.prequeued
        && !message.from_helpers
        && message.origin.is_none()
        && matches!(command(&message.text), None | Some(("new" | "clear", _)))
}

/// A command belongs to Orochi, files go with a turn of their own, and reports wait for theirs.
fn steerable(message: &Message) -> bool {
    command(&message.text).is_none()
        && message.attachments.is_empty()
        && !message.from_helpers
        && message.origin.is_none()
}

/// Moves every queued message back into the input, one per line, ahead of what is typed.
fn take_back(queue: &mut VecDeque<Message>, withdrawn: &[u64], screen: &mut Screen<'_>) {
    let mut taken = Vec::new();
    queue.retain(|message| {
        if message
            .steering_offer
            .is_none_or(|offer| withdrawn.contains(&offer))
        {
            taken.push(message.clone());
            false
        } else {
            true
        }
    });
    if taken.is_empty() {
        return;
    }
    let text = taken
        .iter()
        .map(|message| message.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let attachments = taken
        .into_iter()
        .flat_map(|message| message.attachments)
        .collect();
    screen.view.term.prompt.restore(&text, attachments);
    screen.view.term.render();
}

/// A message typed while the agent works waits its turn; `/confirm` still applies at once.
fn enqueue(
    message: Message,
    queue: &mut VecDeque<Message>,
    approval: &mut Approval,
    screen: &mut Screen<'_>,
) {
    if let Some(("confirm" | "permissions", argument)) = command(&message.text) {
        match argument {
            "ask" => approval.answer(PermissionMode::Ask),
            "auto" | "always" | "allow" => approval.answer(PermissionMode::Allow),
            "never" | "deny" => approval.answer(PermissionMode::Deny),
            _ => {}
        }
        approval.mode = None;
        approval.chosen = true;
        screen.result(MUTED, &format!("Approval: {}", approval.label()));
        return;
    }
    queue.push_back(message);
    let text = queue.back().expect("queued message").text.clone();
    let line = screen.view.queued(&text, queue.len());
    screen.interject(line);
}

/// Claude Code's Ctrl-X Ctrl-K, pressed twice, stops every team member.
#[derive(Default)]
struct StopChord {
    x: Option<Instant>,
    armed: Option<Instant>,
}
enum Chord {
    /// Not part of the chord: the key does what it always does.
    Pass,
    /// Ctrl-X, waiting for its second half.
    Held,
    /// The chord once: say what a second one would do.
    Arm,
    /// The chord twice.
    Fire,
}
impl StopChord {
    const WINDOW: Duration = Duration::from_secs(2);
    fn feed(&mut self, key: &Key) -> Chord {
        match key {
            Key::CtrlX => {
                self.x = Some(Instant::now());
                Chord::Held
            }
            Key::KillLine if self.x.take().is_some_and(|at| at.elapsed() < Self::WINDOW) => {
                if self
                    .armed
                    .take()
                    .is_some_and(|at| at.elapsed() < Self::WINDOW)
                {
                    Chord::Fire
                } else {
                    self.armed = Some(Instant::now());
                    Chord::Arm
                }
            }
            _ => {
                self.x = None;
                Chord::Pass
            }
        }
    }
}

/// The team members' list, open over the input.
#[derive(Default)]
struct Manage {
    selected: usize,
    /// Showing what the selected one has said so far.
    viewing: bool,
    /// What is being typed as a reply in the open thread.
    reply: String,
}

/// A member that has finished, listed beside the running helpers: its name, what it was for,
/// and what its thread holds, for the rows shown when it is opened.
struct Ended {
    name: String,
    about: String,
    thread: Vec<String>,
}

fn show_manager(
    view: &mut View,
    background: &background::Background<'_>,
    ended: &[Ended],
    manage: &mut Manage,
) {
    let total = background.len() + ended.len();
    if total == 0 {
        return;
    }
    manage.selected = manage.selected.min(total - 1);
    let width = view.width();
    let mut rows = vec![view.paint(MUTED, &"─".repeat(width))];
    if manage.selected >= background.len() {
        let done = &ended[manage.selected - background.len()];
        if manage.viewing {
            rows.push(format!(
                " {} {}",
                view.paint(&peer_color(&done.name), &done.name),
                view.paint(MUTED, &format!("({}) · done", done.about))
            ));
            for line in &done.thread[done.thread.len().saturating_sub(12)..] {
                rows.push(format!("   {}", fit(line, width.saturating_sub(4))));
            }
            rows.push(format!(
                " {} {}",
                view.paint(BRAND, "reply ›"),
                fit(&manage.reply, width.saturating_sub(12))
            ));
            view.term.overlay = Some(rows);
            view.term.status = view.paint(
                MUTED,
                " a reply continues it in its thread · Enter to send · Esc to go back",
            );
            view.term.render();
            return;
        }
    }
    if manage.viewing && manage.selected < background.len() {
        let helper = &background.helpers[manage.selected];
        rows.push(format!(
            " {} {}",
            view.paint(&peer_color(&helper.name), &helper.name),
            view.paint(MUTED, &format!("({})", helper.title))
        ));
        let said = background.said_so_far(&helper.name, 4000);
        let lines: Vec<&str> = said.lines().collect();
        if lines.is_empty() {
            rows.push(format!("   {}", view.paint(MUTED, "Nothing said yet")));
        }
        for line in &lines[lines.len().saturating_sub(12)..] {
            rows.push(format!("   {}", fit(line, width.saturating_sub(4))));
        }
        rows.push(format!(
            " {} {}",
            view.paint(BRAND, "reply ›"),
            fit(&manage.reply, width.saturating_sub(12))
        ));
        view.term.overlay = Some(rows);
        view.term.status = view.paint(
            MUTED,
            " type a reply in its thread · Enter to send · Esc to go back",
        );
        view.term.render();
        return;
    }
    rows.push(format!(" {}", view.paint(BOLD, "Team members")));
    let name_width = background
        .helpers
        .iter()
        .map(|h| h.name.len())
        .chain(ended.iter().map(|e| e.name.len()))
        .max()
        .unwrap_or(0);
    // Each helper with what it was asked to do and for how long, and under it the agents its
    // own CLI is running inside Tasks: the tree the sidebar draws, in rows.
    for (index, helper) in background.helpers.iter().enumerate() {
        let mut parts = vec![
            helper.title.clone(),
            format!("working · {}", span(helper.started.elapsed())),
        ];
        if let Some(doing) = &helper.doing {
            parts.push(doing.lines().next().unwrap_or("").to_owned());
        }
        if let Some(route) = &helper.route {
            parts.push(route.clone());
        }
        let label = format!("{:name_width$}  {}", helper.name, parts.join(" · "));
        let label = fit(&label, width.saturating_sub(4));
        rows.push(if index == manage.selected {
            format!(
                " {} {}",
                view.paint(BRAND, "❯"),
                view.paint(&format!("1;{BRAND}"), &label)
            )
        } else {
            format!("   {}", view.paint(MUTED, &label))
        });
        for task in &helper.tasks {
            let mut parts = vec![format!(
                "{} · {}",
                task.title.as_deref().unwrap_or("Task"),
                span(task.started.elapsed())
            )];
            match (&task.doing, task.calls) {
                (Some(doing), _) => parts.push(doing.lines().next().unwrap_or("").to_owned()),
                (None, 1) => parts.push("1 call".into()),
                (None, n) if n > 1 => parts.push(format!("{n} calls")),
                _ => {}
            }
            let label = format!("{:name_width$}  ⎿ sub-agent  {}", "", parts.join(" · "));
            rows.push(format!(
                "   {}",
                view.paint(MUTED, &fit(&label, width.saturating_sub(4)))
            ));
        }
    }
    for (index, done) in ended.iter().enumerate() {
        let label = fit(
            &format!("{:name_width$}  {}", done.name, done.about),
            width.saturating_sub(4),
        );
        rows.push(if background.len() + index == manage.selected {
            format!(
                " {} {}",
                view.paint(BRAND, "❯"),
                view.paint(&format!("1;{BRAND}"), &label)
            )
        } else {
            format!("   {}", view.paint(MUTED, &label))
        });
    }
    view.term.overlay = Some(rows);
    view.term.status = view.paint(
        MUTED,
        " Enter to view · x to stop · ↑↓ to navigate · Esc to close",
    );
    view.term.render();
}

/// Tool calls as their seats announced them, by id, bounded.
#[derive(Default)]
struct Announced(BTreeMap<String, Announcement>);
/// A call's title, what it acts on, and its kind.
type Announcement = (Option<String>, Option<String>, Option<String>);
impl Announced {
    fn heard(&mut self, event: &ExecutionEvent) {
        if let ExecutionEvent::Progress(Progress::Tool(update)) = event {
            if self.0.len() > 512 {
                self.0.clear();
            }
            let entry = self.0.entry(update.id.clone()).or_default();
            if update
                .title
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty())
            {
                entry.0 = update.title.clone();
            }
            if update.detail.is_some() {
                entry.1 = update.detail.clone();
            }
            if update.kind.is_some() {
                entry.2 = update.kind.clone();
            }
        }
    }
    /// A question that names its call only by id, given what the call was announced as.
    fn fill(&self, request: &mut Value) {
        let call = &mut request["toolCall"];
        let Some(id) = call["toolCallId"].as_str() else {
            return;
        };
        let Some((title, detail, kind)) = self.0.get(id).cloned() else {
            return;
        };
        if call["title"].as_str().is_none_or(|t| t.trim().is_empty())
            && let Some(title) = title
        {
            call["title"] = Value::String(title);
        }
        if call["kind"].is_null()
            && let Some(kind) = kind
        {
            call["kind"] = Value::String(kind);
        }
        if call["rawInput"].is_null()
            && let Some(detail) = detail
        {
            let command = detail.strip_prefix("$ ").unwrap_or(&detail).to_owned();
            call["rawInput"] = serde_json::json!({ "command": command });
        }
    }
}

/// A permission question from a seat that is not the lead — a helper, or a seat beside it.
/// Such a seat reads only, so what reaches the user is a command it wants to run.
struct Ask {
    who: String,
    call: Value,
    allow: String,
    answer: tokio::sync::oneshot::Sender<Option<String>>,
    selected: usize,
    /// An apply question rather than a tool call: what the merge trial found, one line each.
    apply: Option<Vec<String>>,
}

/// Queues a seat's question, or answers it at once where the user already has.
fn queue_ask(
    asks: &mut VecDeque<Ask>,
    trusted: &BTreeSet<String>,
    tty: bool,
    who: &str,
    request: Value,
    answer: tokio::sync::oneshot::Sender<Option<String>>,
) {
    // Without a terminal nobody can be asked, and a seat's call is refused rather than left
    // waiting for ever.
    let Some(allow) = allow_once_option(&request).filter(|_| tty) else {
        let _ = answer.send(None);
        return;
    };
    if trusted.contains(who) {
        let _ = answer.send(Some(allow));
        return;
    }
    asks.push_back(Ask {
        who: who.to_owned(),
        call: request["toolCall"].clone(),
        allow,
        answer,
        selected: 0,
        apply: None,
    });
}

/// Queues the question whether a merge trial may be written into the working tree. Without a
/// terminal nobody can be asked, and the apply is declined rather than left waiting.
fn queue_apply(
    asks: &mut VecDeque<Ask>,
    tty: bool,
    workspace: &str,
    lines: Vec<String>,
    answer: tokio::sync::oneshot::Sender<Option<String>>,
) {
    if !tty {
        let _ = answer.send(None);
        return;
    }
    asks.push_back(Ask {
        who: workspace.to_owned(),
        call: Value::Null,
        allow: "yes".into(),
        answer,
        selected: 0,
        apply: Some(lines),
    });
}

const ASK_CHOICES: [&str; 3] = ["Yes", "Yes, and don't ask again for", "No (esc)"];
const APPLY_CHOICES: [&str; 2] = ["Yes, apply it to my working tree", "No (esc)"];

/// Puts the first queued question where the input is, naming who asks and why.
fn show_ask(view: &mut View, asks: &VecDeque<Ask>) {
    let Some(ask) = asks.front() else {
        return;
    };
    if let Some(lines) = &ask.apply {
        let limit = view.width().saturating_sub(4).max(20);
        let heading = format!("Apply `{}` to your working tree?", ask.who);
        let mut rows = vec![
            view.paint(MUTED, &"─".repeat(view.width())),
            format!(" {} {}", view.paint(BRAND, "◆"), view.paint(BOLD, &heading)),
        ];
        for line in lines {
            rows.push(format!("   {}", view.paint(MUTED, &fit(line, limit))));
        }
        rows.push(String::new());
        for (index, label) in APPLY_CHOICES.iter().enumerate() {
            let label = format!("{}. {label}", index + 1);
            rows.push(if index == ask.selected {
                format!(
                    " {} {}",
                    view.paint(BRAND, "❯"),
                    view.paint(&format!("1;{BRAND}"), &label)
                )
            } else {
                format!("   {}", view.paint(MUTED, &label))
            });
        }
        view.term.overlay = Some(rows);
        view.term.status = view.paint(MUTED, " Enter to select · ↑↓ to navigate · Esc to decline");
        view.term.render();
        view.pane.report.state = crate::pane::State::Blocked;
        view.pane.report.interactive_prompt = Some(heading);
        view.report();
        return;
    }
    let mut state = ToolState::default();
    if let Some(update) = crate::acp::tool_update(&ask.call) {
        state.title = update.title;
        state.detail = update.detail;
        state.kind = update.kind;
    }
    let limit = view.width().saturating_sub(4).max(20);
    let clean = |text: &str| text.replace('\u{1b}', "\\x1b");
    let heading = tool_label(&state);
    let mut rows = vec![
        view.paint(MUTED, &"─".repeat(view.width())),
        format!(
            " {} {}",
            view.paint(WARN, &fit(&clean(&heading), limit.saturating_sub(24))),
            view.paint(MUTED, &format!("· from the {} agent", ask.who))
        ),
    ];
    if let Some(detail) = state.detail.as_deref().filter(|d| *d != heading) {
        for line in detail.lines().take(6) {
            rows.push(format!(
                "   {}",
                view.paint(CODE, &fit(&clean(line), limit))
            ));
        }
    }
    rows.push(format!(
        " {}",
        view.paint(
            MUTED,
            &format!(
                "{} is read only · this command runs in your working tree",
                ask.who
            )
        )
    ));
    rows.push(String::new());
    for (index, label) in ASK_CHOICES.iter().enumerate() {
        let label = match index {
            1 => format!("{}. {label} {}", index + 1, ask.who),
            _ => format!("{}. {label}", index + 1),
        };
        rows.push(if index == ask.selected {
            format!(
                " {} {}",
                view.paint(BRAND, "❯"),
                view.paint(&format!("1;{BRAND}"), &label)
            )
        } else {
            format!("   {}", view.paint(MUTED, &label))
        });
    }
    view.term.overlay = Some(rows);
    view.term.status = view.paint(MUTED, " Enter to select · ↑↓ to navigate · Esc to cancel");
    view.term.render();
    view.pane.report.state = crate::pane::State::Blocked;
    view.pane.report.interactive_prompt = Some(format!("{heading} · from the {} agent", ask.who));
    view.pane
        .seat_state(&ask.who, crate::pane::SeatState::Blocked);
    view.report();
}

/// Answers the first queued question with a key. `Some` is the line that records the answer;
/// `None` means the key only moved the selection.
fn answer_ask(
    key: Key,
    asks: &mut VecDeque<Ask>,
    trusted: &mut BTreeSet<String>,
    view: &mut View,
) -> Option<String> {
    let ask = asks.front_mut()?;
    let choices = if ask.apply.is_some() {
        APPLY_CHOICES.len()
    } else {
        ASK_CHOICES.len()
    };
    let choice = match key {
        Key::Up => {
            ask.selected = (ask.selected + choices - 1) % choices;
            None
        }
        Key::Down => {
            ask.selected = (ask.selected + 1) % choices;
            None
        }
        Key::Enter => Some(ask.selected),
        Key::Char('1' | 'y' | 'Y') => Some(0),
        Key::Char('2' | 'a' | 'A') => Some(1),
        Key::Char('3' | 'n' | 'N') => Some(choices - 1),
        // A seat's question is the seat's: No refuses that one call and stops nothing else.
        Key::Escape | Key::Interrupt => Some(choices - 1),
        _ => None,
    };
    let Some(choice) = choice else {
        show_ask(view, asks);
        return None;
    };
    let ask = asks.pop_front()?;
    view.term.overlay = None;
    view.pane.report.interactive_prompt = None;
    if ask.apply.is_some() {
        let yes = choice == 0;
        let _ = ask.answer.send(yes.then(|| ask.allow.clone()));
        let (code, said) = if yes {
            (OK, "applying to your working tree")
        } else {
            (WARN, "declined")
        };
        return Some(format!(
            "{} {} {} {}",
            view.paint(code, "⏺"),
            view.paint(BOLD, &format!("Apply `{}`", ask.who)),
            view.paint(MUTED, "→"),
            view.paint(code, said)
        ));
    }
    view.pane
        .seat_state(&ask.who, crate::pane::SeatState::Working);
    let (code, said) = match choice {
        0 => (OK, "allowed once".to_owned()),
        1 => {
            trusted.insert(ask.who.clone());
            (OK, format!("allowed · {} is not asked again", ask.who))
        }
        _ => (WARN, "denied".to_owned()),
    };
    let title = crate::acp::tool_update(&ask.call)
        .and_then(|u| u.title)
        .unwrap_or_else(|| "Tool call".into());
    let _ = ask.answer.send((choice != 2).then_some(ask.allow));
    let limit = view.width().saturating_sub(40);
    Some(format!(
        "{} {} {} {} {}",
        view.paint(code, "⏺"),
        view.paint(BOLD, &fit(&title, limit)),
        view.paint(&peer_color(&ask.who), &format!("({})", ask.who)),
        view.paint(MUTED, "→"),
        view.paint(code, &said)
    ))
}

/// Decides the open requests for helpers from this process's leads. Each gate refuses with a
/// sentence the lead can repeat to the user; a granted one starts at once, beside the turn, and
/// its seat is recorded under the turn that asked. Returns what was started, for the launch
/// block.
/// What deciding the lead's other requests needs from the session.
struct Decide<'d, 'a> {
    manager: &'d mut manager::Manager<'a>,
    asks: &'d mut VecDeque<Ask>,
    results: &'d mut Vec<background::Finished>,
    tty: bool,
    headless: bool,
    /// The name the lead's session has in the room, for its helpers' prompts.
    lead: String,
    /// The running turn is a message the person sent, so the agent acts on their word.
    by_person: bool,
    /// What the person wrote in that message, read when an agent asks to change what Orochi
    /// gives every agent; empty when the turn is not theirs.
    said: String,
    request: &'d str,
    single: bool,
    /// The running turn is a routine's: nobody is at the keyboard, so a helper it starts only
    /// reads, and the turn's report waits for what the helper says.
    unattended: bool,
    /// While the lead can check project mail during this turn, keep it in its inbox.
    lead_reads_project_mail: bool,
    /// A user instruction still waiting to be processed invalidates approval for this scope.
    merge_pending: bool,
}

/// A seat row for a helper under the turn that is running, if one is recorded.
#[allow(clippy::too_many_arguments)]
fn helper_seat(
    recorded: Option<&Recorded>,
    ordinal: usize,
    name: &str,
    title: &str,
    write: bool,
    continues: Option<&str>,
    org: (Option<&str>, Option<&str>),
    under: Option<&str>,
    asked_in: Option<&str>,
) -> Option<crate::activity::SeatRef> {
    recorded.and_then(|recorded| {
        let store = recorded.store();
        // A member continued between turns sits under the turn its last seat did.
        let turn = match (&recorded.turn, continues) {
            (Some(turn), _) => turn.clone(),
            (None, Some(previous)) => store.seat_turn(previous).ok()?,
            // No turn is running: a lead's report sits under the turn its lead's own seat does.
            // A piece that waited for a free member sits under the turn that asked for it.
            (None, None) => match asked_in {
                Some(turn) => turn.to_owned(),
                None => store.seat_turn(under?).ok()?,
            },
        };
        let thread = recorded.thread.clone()?;
        let seat = store
            .create_seat(&turn, ordinal, name, false, !write, None, None)
            .ok()?;
        let _ = store.seat_details(&seat, Some(title), true, "lead");
        // The name is the member, and a seat under a name that has had one is its next.
        let _ = store.seat_member(&seat, name, continues);
        let _ = store.seat_org(&seat, org.0, org.1);
        Some(crate::activity::SeatRef {
            thread,
            turn,
            seat,
            store: recorded.activity.clone(),
        })
    })
}

#[allow(clippy::too_many_arguments)]
fn grant<'a>(
    feed: &Feed,
    background: &mut background::Background<'a>,
    env: background::Env<'a>,
    recorded: Option<&Recorded>,
    descriptor: Option<&TaskDescriptor>,
    beside: usize,
    read_only: bool,
    decide: Decide<'_, 'a>,
) -> Vec<(String, String)> {
    let ours: Vec<String> = crate::mailbox::ours()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let Ok(requests) = feed.mailbox.open_requests(&ours) else {
        return vec![];
    };
    let Decide {
        manager,
        asks,
        results,
        tty,
        headless,
        lead,
        by_person,
        said,
        request: parent_request,
        single,
        unattended,
        lead_reads_project_mail,
        merge_pending,
    } = decide;
    let lead = lead.as_str();
    deliver_reports(feed, background, &env, recorded, lead, results);
    // What other projects' leads said to this one is heard like a helper's message.
    if !lead_reads_project_mail && let Ok(mail) = feed.mailbox.take_project_mail(&feed.channel) {
        for (from, body) in mail {
            manager.project_mail(
                &from,
                crate::context::bounded(&body, 4_000),
                env.config.org.link_wakes,
            );
        }
    }
    let mut started = vec![];
    let mut shared_bases: BTreeMap<String, String> = BTreeMap::new();
    let host = background.host();
    for held in std::mem::take(&mut background.withdrawn) {
        let _ = feed.mailbox.answer_request(
            &held.request.id,
            "refused",
            Some("taken back before a member was free"),
            None,
            None,
        );
        if let Some(recorded) = recorded {
            let _ = recorded.store().waited(&held.request.id);
        }
    }
    // What waited for a free member is offered again before anything new, oldest first.
    let at_work = background.occupied();
    let waited = if background.offered == Some(at_work) {
        vec![]
    } else {
        std::mem::take(&mut background.backlog)
    };
    background.offered = Some(at_work);
    let requests: Vec<(crate::mailbox::AgentRequest, Option<background::Queued>)> = waited
        .into_iter()
        .map(|held| (held.request.clone(), Some(held)))
        .chain(requests.into_iter().map(|request| (request, None)))
        .collect();
    for (request, held) in requests {
        // Only a piece that waited has a row to take away, and nothing that decides another
        // kind of request holds the store while it refuses one.
        let waited = held.is_some();
        let refuse = |reason: &str| {
            let _ = feed
                .mailbox
                .answer_request(&request.id, "refused", Some(reason), None, None);
            if waited {
                let note = format!(
                    "Queued assignment {} could not start: {reason}. Review and reschedule if appropriate.",
                    request.title
                );
                let _ = feed.mailbox.report(
                    &feed.channel,
                    recorded.and_then(|r| r.thread.as_deref()),
                    &request.name,
                    &request.requester_name,
                    &note,
                );
            }
            if waited && let Some(recorded) = recorded {
                let _ = recorded.store().waited(&request.id);
            }
        };
        let asked_in = held.as_ref().and_then(|held| held.turn.clone());
        // A piece that waited is the turn's that asked for it, whatever runs now.
        let (descriptor, parent_request, read_only, unattended, single) = match &held {
            Some(held) => (
                Some(&held.descriptor),
                held.said.as_str(),
                held.read_only,
                held.unattended,
                false,
            ),
            None => (descriptor, parent_request, read_only, unattended, single),
        };
        let scope = held.as_ref().map_or_else(
            || {
                background
                    .helpers
                    .iter()
                    .find(|helper| helper.name == request.requester_name)
                    .map_or(background.request, |helper| helper.post.request)
            },
            |held| held.scope,
        );
        if background.suspended.contains(&scope)
            && !request.payload["user"].as_bool().unwrap_or(false)
        {
            refuse("this request was stopped by the user; wait for the user's next instructions");
            continue;
        }
        let merges = matches!(request.kind.as_str(), "finish_team" | "apply")
            || request.finish && {
                let how = if request.task.trim().is_empty() {
                    &env.config.workspaces.finish
                } else {
                    &request.task
                };
                !matches!(how.trim(), "discard" | "pr")
            };
        if merges
            && (scope == background.request && merge_pending
                || background
                    .merge_revisions
                    .get(&scope)
                    .is_some_and(|revision| request.created_at <= *revision))
        {
            refuse(
                "the user changed the request; review against the latest instructions before integrating",
            );
            continue;
        }
        if request.kind == "finish_team" {
            team_finish::accept(feed, background, request, scope, lead, read_only);
            continue;
        }
        // Closing a worktree is not seating anyone: none of the gates below apply.
        if request.finish {
            finish(feed, background, &env, recorded, &request, lead, results);
            continue;
        }
        let answer = |value: Value| {
            let _ = feed.mailbox.answer_request(
                &request.id,
                "started",
                Some(&value.to_string()),
                None,
                None,
            );
        };
        if request.kind != "start" {
            let root_lead =
                request.requester_name == lead && !background.occupies_name(lead) && !read_only;
            decide_request(
                &request, scope, root_lead, refuse, answer, manager, background, &env, recorded,
                feed, asks, tty, headless, by_person, &said,
            );
            continue;
        }
        // A lead of the organization asks as itself: its own turn's descriptor, its own
        // worktree, and no lead's turn needs to be running.
        let sub = background
            .helpers
            .iter()
            .find(|h| h.name == request.requester_name && h.post.lead)
            .map(|h| {
                (
                    h.name.clone(),
                    h.descriptor.clone(),
                    h.workspace.clone(),
                    h.post.assignment.clone(),
                    h.post.team_limit,
                    h.post.team_depth,
                    h.seat.as_ref().map(|s| s.seat.clone()),
                )
            });
        let descriptor = match &sub {
            Some((_, own, ..)) => Some(own),
            None => descriptor,
        };
        let Some(descriptor) = descriptor else {
            refuse("only the agent leading a conversation can start helpers");
            continue;
        };
        if read_only && !unattended && sub.is_none() {
            refuse("this conversation changes nothing, so it has no helpers");
            continue;
        }
        let live = 1 + beside + background.occupied();
        // A role may have been created earlier in this very turn.
        let mut current_org = env
            .config_path
            .as_ref()
            .filter(|path| path.is_file())
            .and_then(|path| Config::load(path).ok())
            .map(|config| config.org)
            .unwrap_or_else(|| env.config.org.clone());
        current_org.max_depth = sub
            .as_ref()
            .and_then(|(_, _, _, _, _, depth, _)| *depth)
            .map_or_else(
                || crate::router::staffing::request_depth(current_org.max_depth, parent_request),
                |depth| current_org.max_depth.min(depth),
            );
        let by_user = request.payload["user"].as_bool().unwrap_or(false);
        let assignment_request = sub
            .as_ref()
            .and_then(|(_, _, _, assignment, ..)| assignment.as_deref());
        let (cap, reason) = if let Some((_, _, _, _, inherited, ..)) = &sub {
            let ceiling = inherited.unwrap_or(current_org.max_members);
            match crate::router::staffing::account_limit(&env.config, env.store) {
                Some((accounts, reason)) => (ceiling.min(accounts), reason),
                None => (ceiling, "parent_capacity"),
            }
        } else {
            crate::router::staffing::capacity(&env.config, env.store, descriptor, parent_request)
        };
        let cap = (if by_user && !reason.starts_with("quota") {
            current_org.max_members
        } else {
            cap.min(current_org.max_members)
        })
        .min(crate::router::roles::MAX_TEAM)
        .min(
            sub.as_ref()
                .and_then(|(_, _, _, _, cap, ..)| *cap)
                .unwrap_or(usize::MAX),
        );
        let alone = !by_user && (single || descriptor.seats == Some(1));
        // A team that is all at work does not turn the piece away, and nobody new is brought
        // in past what the accounts and the machine carry: it waits for whoever is free first.
        let group = request.payload["batch"].as_str();
        let paths: Vec<String> =
            serde_json::from_value(request.payload["paths"].clone()).unwrap_or_default();
        if group.is_some()
            && crate::router::profiler::conflicts_with_protected_file(parent_request, &paths)
        {
            refuse(
                "This assignment includes a file the user protected. Narrow its paths before dispatch.",
            );
            continue;
        }
        let queueable =
            group.is_none() || background.continuous || request.payload["queue"] == true || waited;
        // A lead can run out of direct reports before the conversation runs
        // out of seats. Keep the same snapshot and admission checks in both cases.
        let reports_full = group.is_some()
            && current_org.max_reports > 0
            && background.org.reports(None).len() >= current_org.max_reports;
        if (live >= cap || reports_full)
            && !alone
            && cap > 1
            && sub.is_none()
            && queueable
            && background.occupied() > 0
            && (group.is_none() || !unattended)
        {
            if background.given_already(&request.title).is_some()
                || background.backlog.iter().any(|q| {
                    q.request.title == request.title
                        || q.request.name == request.name && group.is_some()
                })
            {
                refuse("already running or waiting for a free member");
                continue;
            }
            let mut base = held.as_ref().and_then(|q| q.base.clone());
            if let Some(group) = group {
                if !env.worktrees || by_user || !request.write {
                    refuse("queued batch assignments require an isolated writing worktree");
                    continue;
                }
                if base.is_none() {
                    if let Some(saved) = shared_bases.get(group) {
                        base = Some(saved.clone());
                    } else {
                        match crate::workspaces::snapshot(env.root) {
                            Ok(snapshot) => {
                                shared_bases.insert(group.to_owned(), snapshot.clone());
                                base = Some(snapshot);
                            }
                            Err(error) => {
                                refuse(&format!("cannot snapshot assignment: {error:#}"));
                                continue;
                            }
                        }
                    }
                }
            }
            if !waited {
                let limit = if reports_full {
                    format!(
                        "all {} direct reports are at work (org.max_reports)",
                        current_org.max_reports
                    )
                } else {
                    format!("every member of the team is at work ({live} of {cap}, {reason})")
                };
                let note = format!(
                    "{limit}. This piece waits and starts by itself as soon as one of them is free. Do not do it yourself and do not give it again. Use list_work for its workspace_id."
                );
                if !matches!(feed.mailbox.queue_request(&request.id, &note), Ok(true)) {
                    continue;
                }
            }
            if !waited
                && let Some(recorded) = recorded
                && let Some(thread) = &recorded.thread
            {
                let _ =
                    recorded
                        .store()
                        .wait_for_member(thread, &request.id, &host, &request.title);
            }
            background.backlog.push(background::Queued {
                base,
                request: request.clone(),
                descriptor: descriptor.clone(),
                said: parent_request.to_owned(),
                read_only,
                unattended,
                scope,
                turn: asked_in
                    .clone()
                    .or_else(|| recorded.and_then(|r| r.turn.clone())),
            });
            continue;
        }
        if live >= cap || alone {
            // Compatibility for callers that require an immediate admission decision.
            let then = if !alone && cap > 1 && sub.is_none() && !request.payload["batch"].is_null()
            {
                "This part did not start with the others. Give it by itself with start_agent now: it waits and starts when a member is free. Do not do it yourself"
            } else {
                "Defer this assignment or do it yourself"
            };
            refuse(&format!(
                "already {live} agents on this conversation (limit {cap}, org.max_members, {reason}). {then}"
            ));
            continue;
        }
        let hired = match background.org.hire(
            &current_org,
            sub.as_ref().map(|(name, ..)| name.as_str()),
            request.payload["role"].as_str(),
        ) {
            Ok(role) => role,
            Err(why) => {
                refuse(&why);
                continue;
            }
        };
        let named = !hired.name.is_empty();
        // A role says whether its holder writes; without one the lead says.
        let write = (!unattended || !read_only && routine_reach(recorded, &env.config) != "read")
            && if named { hired.writes } else { request.write };
        let batch = group;
        // Brain's folder is no project: work in one is handed to its team, never started here.
        // Measured 2026-12-31: a real Brain asked for writers three times, was refused for
        // want of a repository, and wrote both projects' files itself.
        if write
            && sub.is_none()
            && recorded.is_some_and(|r| {
                r.thread
                    .as_ref()
                    .is_some_and(|t| matches!(r.store().resident_for(t), Ok(Some(_))))
            })
        {
            refuse(
                "Orochi Brain starts no writers: a project's work is its team's. Hand it over with orochi_action (action assign, the project's id from orochi_workspace, the work as brief; after names an earlier hand-over it must wait for), and never write a project's files yourself",
            );
            continue;
        }
        if batch.is_some() && (unattended || by_user || !write || paths.is_empty()) {
            refuse(
                "start_team requires a writing role, isolated worktrees and an interactive development request",
            );
            continue;
        }
        // What the person said to a member is answered by that member, to them, where they
        // wrote it; the lead is not a relay, and is not woken by it.
        let reply_to_user = by_user;
        let in_channel = request.payload["reply_in_channel"].as_bool() == Some(true);
        if !by_user
            && env.config.org.cost_gate
            && !crate::router::staffing::independent_development(
                descriptor,
                assignment_request.unwrap_or(parent_request),
            )
            && !crate::router::roles::worth_seating(&env.config, env.store, descriptor)
        {
            refuse("work like this has cost less than a helper session costs here; do it yourself");
            continue;
        }
        if !by_user
            && !background.helpers.is_empty()
            && crate::resources::room() == crate::resources::Room::Short
        {
            refuse(
                "this machine is almost out of memory and a helper is already running; do this part yourself, or ask again when it has finished",
            );
            continue;
        }
        if write && !unattended && !by_user && !env.worktrees {
            refuse(
                "worktrees are off for this conversation (/worktrees on), so do the work yourself",
            );
            continue;
        }
        // The same assignment twice is two agents writing the same thing.
        if !by_user
            && background
                .backlog
                .iter()
                .any(|held| held.request.title == request.title)
        {
            refuse("this piece is already waiting for a member to be free; it starts by itself");
            continue;
        }
        if !by_user && let Some(holder) = background.given_already(&request.title) {
            refuse(&format!(
                "{holder} is already doing this and has not finished; wait for its report or message it with @{holder}"
            ));
            continue;
        }
        // A name the conversation has already had is that member asked again: its thread
        // goes on and its session is picked up, not a stranger under another name.
        if background.occupies_name(&request.name) {
            refuse(&format!(
                "{} is still running; mention it with @{} or post in its thread",
                request.name, request.name
            ));
            continue;
        }
        let mut previous = recorded
            .and_then(|r| Some((r, r.thread.clone()?)))
            .and_then(|(r, thread)| r.store().member_seat(&thread, &request.name).ok().flatten());
        let taken = crate::mailbox::our_names();
        let members = recorded
            .and_then(|r| r.store().members(r.thread.as_deref()?).ok())
            .unwrap_or_default();
        // A team is people who take one piece of work after another (the user's word
        // 2026-12-27: forty turns had left 77 members, each named for one piece and never
        // asked again). What the lead names is the piece. It goes to whoever did that piece
        // before, taken up where it left off; else to a member of the same kind with nothing
        // to do, in a session of its own for it; and to someone new only where all are busy.
        let free = (previous.is_none() && !by_user)
            .then(|| {
                let recorded = recorded?;
                let thread = recorded.thread.as_deref()?;
                let open: Vec<String> =
                    crate::workspaces::Workspaces::open(env.root, &env.workspace)
                        .map(|work| work.workspaces.into_iter().map(|w| w.name).collect())
                        .unwrap_or_default();
                let above = sub.as_ref().map(|(name, ..)| name.as_str());
                let role = named.then_some(hired.name.as_str());
                let (member, .., did) = recorded
                    .store()
                    .idle_members_for_paths(thread, &request.name, &paths)
                    .ok()?
                    .into_iter()
                    .find(|(member, reads, manager, org_role, title, did)| {
                        *reads != write
                            && manager.as_deref() == above
                            && org_role.as_deref() == role
                            && title.as_deref() != Some(crate::activity::board::LOOKING)
                            && !background.occupies_name(member)
                            && !started.iter().any(|(name, _)| name == member)
                            // Work not yet taken in is where its member goes on, never where
                            // another piece begins.
                            && (!open.iter().any(|name| name.eq_ignore_ascii_case(member))
                                || (*did && batch.is_none()))
                    })?;
                let before = did
                    .then(|| {
                        recorded
                            .store()
                            .area_seat(thread, &member, &request.name)
                            .ok()
                    })
                    .flatten()
                    .flatten();
                Some((member, before))
            })
            .flatten();
        let name = if previous.is_some() {
            request.name.clone()
        } else if let Some((member, before)) = free {
            previous = before;
            member
        } else {
            background.free_name(&request.name, &|name| {
                taken.contains(name)
                    || members.iter().any(|m| {
                        m.display_name
                            .as_deref()
                            .is_some_and(|label| label.eq_ignore_ascii_case(name))
                    })
            })
        };
        let continued = previous.as_ref().and_then(|(_, c)| c.as_ref());
        let resume = continued
            // A previous assignment may point at another worktree and mailbox.
            .filter(|_| batch.is_none())
            .filter(|c| c["loadable"].as_bool().unwrap_or(false))
            .and_then(|c| c["session_id"].as_str().map(str::to_owned));
        // An agent that cannot load its session is told its own thread instead.
        let asked = if !reply_to_user {
            format!("A new request in your thread: {}", request.task)
        } else if in_channel {
            format!(
                "The user wrote to you in the conversation's channel: {}",
                request.task
            )
        } else {
            format!("The user wrote to you in your thread: {}", request.task)
        };
        let reply_root = request.payload["reply_root"].as_str().filter(|_| by_user);
        let mut task = match (&previous, &resume) {
            (None, _) => request.task.clone(),
            (Some(_), Some(_)) => asked,
            (Some(_), None) => {
                let history = recorded
                    .and_then(|r| {
                        r.store()
                            .member_history(r.thread.as_deref()?, &name, 6_000)
                            .ok()
                    })
                    .unwrap_or_default();
                format!(
                    "You are continuing earlier work in your thread; your session is gone, so this is what was said:\n{history}\n\n{asked}"
                )
            }
        };
        if let (Some(root), Some(record)) = (reply_root, recorded)
            && let Some(thread) = record.thread.as_deref()
        {
            match record.store().reply_prompt(thread, root, &request.task) {
                Ok(prompt) => task = prompt,
                Err(error) => {
                    refuse(&error.to_string());
                    continue;
                }
            }
        }
        let mut opened = None;
        // A member the person tells to change something works where they are talking to it,
        // as the lead does: in the worktree it still has open, else in the user's own tree,
        // each change asked under the conversation's approval mode.
        let beside_user = write
            && !unattended
            && by_user
            && crate::workspaces::Workspaces::open(env.root, &env.workspace)
                .map(|work| !work.workspaces.iter().any(|w| w.name == name))
                .unwrap_or(true);
        let workspace =
            if write && !unattended && !beside_user {
                if let Err(error) = hold_live(&env) {
                    refuse(&format!("cannot hold the session directory: {error:#}"));
                    continue;
                }
                let from = sub.as_ref().and_then(|(_, _, root, ..)| root.clone());
                match crate::workspaces::Workspaces::open(env.root, &env.workspace).and_then(
                |mut work| {
                    // A worktree the member still has open is where it goes on.
                    if let Some(open) = work.workspaces.iter().find(|w| w.name == name) {
                        anyhow::ensure!(
                            batch.is_none() && previous.is_some(),
                            "workspace {} is already open. Integrate it first",
                            name
                        );
                        return Ok((open.root.clone(), None));
                    }
                    // A lead's report is cut from that lead's worktree, not the user's tree.
                    let parent = match (&sub, &from) {
                        (Some(_), Some(root)) => Some(
                            work.workspaces
                                .iter()
                                .find(|w| &w.root == root)
                                .map(|w| w.name.clone())
                                .ok_or_else(|| {
                                    anyhow::anyhow!("the lead's own worktree is gone")
                                })?,
                        ),
                        (Some(_), None) => anyhow::bail!("the lead has no worktree of its own"),
                        _ => None,
                    };
                    if let Some(owner) = parent.as_deref().and_then(|name| work.find(name))
                        && !owner.paths.is_empty()
                    {
                        anyhow::ensure!(
                            batch.is_some(),
                            "a scoped writing lead uses start_team with paths inside its assignment"
                        );
                    }
                    let common = held.as_ref().and_then(|q| q.base.as_deref())
                        .or_else(|| batch.and_then(|id| shared_bases.get(id)).map(String::as_str));
                    let root = work.create_scoped(
                        &name,
                        &request.title,
                        parent.as_deref(),
                        common,
                        &paths,
                    )?;
                    if let Some(group) = batch
                        && let Some(opened) = work.workspaces.last()
                    {
                        shared_bases
                            .entry(group.to_owned())
                            .or_insert_with(|| opened.base.clone());
                    }
                    Ok((root, work.workspaces.last().cloned()))
                },
            ) {
                Ok((root, entry)) => {
                    opened = entry;
                    Some(root)
                }
                Err(error) => {
                    refuse(&format!("cannot create workspace: {error:#}"));
                    continue;
                }
            }
            } else {
                None
            };
        if let Some(root) = &workspace
            && let Err(error) = feed.mailbox.set_request_workspace(&request.id, root)
        {
            refuse(&format!("cannot record workspace: {error:#}"));
            continue;
        }
        if batch.is_some()
            && let Some(id) = opened.as_ref().and_then(|entry| entry.id)
            && let Err(error) = feed.mailbox.set_request_workspace_id(&request.id, id)
        {
            refuse(&format!("cannot record workspace identity: {error:#}"));
            continue;
        }
        let ordinal = 100 + started.len() + background.len();
        let seat = helper_seat(
            recorded,
            ordinal,
            &name,
            &request.title,
            write,
            previous.as_ref().map(|(seat, _)| seat.as_str()),
            (
                sub.as_ref().map(|(name, ..)| name.as_str()),
                named.then_some(hired.name.as_str()),
            ),
            sub.as_ref().and_then(|(.., seat)| seat.as_deref()),
            asked_in.as_deref(),
        );
        let seat_id = seat.as_ref().map(|s| s.seat.clone());
        if let Some(recorded) = recorded {
            let store = recorded.store();
            if let Some(seat) = seat_id.as_deref().filter(|_| name != request.name) {
                let _ = store.seat_area(seat, &request.name);
            }
            if let Some(seat) = seat_id.as_deref().filter(|_| !paths.is_empty()) {
                let _ = store.seat_paths(seat, &paths);
            }
            let _ = store.waited(&request.id);
        }
        // Where its answer is drawn: in the channel, or in its thread, where the person wrote.
        if reply_to_user && let Some(seat) = &seat {
            if let Some(root) = reply_root
                && let Err(error) = seat
                    .store
                    .lock()
                    .expect("activity store")
                    .set_seat_reply(&seat.seat, root)
            {
                refuse(&error.to_string());
                continue;
            }
            let _ = seat.store.lock().expect("activity store").seat_details(
                &seat.seat,
                Some(&request.title),
                true,
                if in_channel {
                    "user-channel"
                } else {
                    "user-thread"
                },
            );
        }
        // The worktree is a row from the moment it exists: a helper that never starts leaves
        // one the sweep closes, and the row has to be there for the sweep to close it.
        if let (Some(entry), Some(recorded)) = (&opened, recorded)
            && let Some(thread) = &recorded.thread
        {
            let _ = recorded
                .store()
                .open_workspace(thread, entry, seat_id.as_deref());
        }
        // The lead's call may have given up waiting; then it does the work itself, and a
        // helper started anyway would do it twice.
        let granted = feed
            .mailbox
            .answer_request(
                &request.id,
                "started",
                None,
                Some(&name),
                seat_id.as_deref(),
            )
            .unwrap_or(false);
        if !granted {
            if let Some(seat) = &seat {
                let _ = seat
                    .store
                    .lock()
                    .expect("activity store")
                    .seat_state(&seat.seat, crate::activity::SeatState::Cancelled);
            }
            continue;
        }
        if batch.is_some()
            && scope == background.request
            && sub.is_none()
            && let Some(plan) = &mut manager.plan
            && plan.assign(&request.title, &name)
            && let Some(recorded) = recorded
            && let Some(thread) = recorded.thread.as_deref()
            && let Ok(json) = serde_json::to_string(plan)
        {
            let _ = recorded.store().set_management(thread, &json);
        }
        // The lead's assignment is the first post of the member's thread, and the one it hangs
        // from; a member asked again gets another under the same thread. What the person said
        // to it themselves is already written where they said it, and is not the lead's words.
        if !reply_to_user && let Some(recorded) = recorded {
            let _ = feed.mailbox.assign(
                &feed.channel,
                recorded.thread.as_deref(),
                (&request.requester, &request.requester_name),
                &name,
                &format!(
                    "{}: {}",
                    request.title,
                    crate::context::bounded(&request.task, 1_500)
                ),
            );
        }
        let manager_name = sub.as_ref().map(|(name, ..)| name.clone());
        let role = named.then_some(hired);
        background.org.add(crate::org::Member {
            name: name.clone(),
            role: role.as_ref().map(|r| r.name.clone()),
            parent: manager_name.clone(),
            lead: role.as_ref().is_some_and(|r| r.lead),
            writes: write,
        });
        let mut brief = role
            .as_ref()
            .map(|r| {
                background.org.brief(
                    &current_org,
                    &name,
                    r,
                    manager_name.as_deref().unwrap_or(lead),
                )
            })
            .unwrap_or_default();
        let label = recorded
            .and_then(|r| r.store().christen(r.thread.as_deref()?, &name).ok())
            .flatten();
        if let Some(label) = label {
            if !brief.is_empty() {
                brief.push_str("\n\n");
            }
            brief.push_str(&format!(
                "The user calls you `{label}` in this conversation. A message addressed to `@{label}` is for you."
            ));
        }
        let mut post = background::Post {
            scoped_writer: batch.is_some() && !role.as_ref().is_some_and(|r| r.lead),
            lead: role.as_ref().is_some_and(|r| r.lead),
            // The merge tools are the lead in the user's tree's: a lead below it integrates
            // with `finish_workspace`, and lists and stops only its own team.
            manager: false,
            team: role.as_ref().is_some_and(|r| r.lead),
            link: role.as_ref().is_some_and(|r| r.lead) && !env.config.org.links.is_empty(),
            in_place: write && (unattended || beside_user),
            reply_to_user,
            parent: manager_name,
            role,
            brief,
            check: false,
            assignment: None,
            team_limit: Some(cap),
            team_depth: Some(current_org.max_depth),
            request: scope,
        };
        let mut descriptor =
            crate::router::profiler::profile_assignment(&request.task, &paths, descriptor);
        if let Some(role) = post.role.as_ref() {
            crate::router::roles::fit_helper(role, &request.task, &mut descriptor);
        }
        if batch.is_some() {
            // Rated first: how far to check follows how subtle this part is.
            let mut rated = descriptor.clone();
            rate(&mut rated, request.payload["difficulty"].as_str());
            post.brief.push_str(&format!(
                "\n\nOnly change the assigned paths {}. Other agents own the rest, each in a directory of its own, so you need no file claims. Create your own temporary directory. Share important milestones in your thread and coordinate with affected peers when an interface changes. Follow the lead's corrections within this assignment. {} Report briefly: what differs from the request, the checks you ran and what is open.",
                serde_json::json!(paths),
                crate::router::staffing::checking(&rated),
            ));
            if let Some(constraints) = request.payload["constraints"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
            {
                post.brief.push_str(&format!(
                    "\n\nShared constraints for this assignment from your lead:\n{constraints}"
                ));
            }
            let mut assignment = request.task.clone();
            if let Some(constraints) = request.payload["constraints"].as_str() {
                assignment.push('\n');
                assignment.push_str(constraints);
            }
            post.assignment = Some(assignment);
            descriptor = rated;
            // The requirements in the person's own words, only where the lead chose to share them
            // (a message can hold what a helper must not see). Copying them out took a lead a
            // minute before anybody began (measured 2026-12-23).
            if request.payload["attach_request"] == true && !parent_request.trim().is_empty() {
                task.push_str(&format!(
                    "\n\nThe user's whole request, for the exact requirements. Only the part above is yours:\n{}",
                    crate::context::bounded(parent_request, 40_000)
                ));
            }
        }
        // A member taken up again is told something by someone: the person, the lead or
        // another agent. Whether it asks for more thought or more speed is read before it starts.
        let paced = continued.map(|previous| background::Paced {
            said: request.task.clone(),
            previous: previous.clone(),
        });
        background.start(
            env.clone(),
            lead,
            name.clone(),
            request.title.clone(),
            &task,
            descriptor,
            seat,
            workspace,
            resume,
            post,
            paced,
        );
        // The turn's report is the helper's result, so the keeper holds it back until then.
        if unattended
            && let Some(recorded) = recorded
            && let Some(turn) = &recorded.turn
        {
            let _ = recorded.store().hold_firing(turn);
        }
        started.push((name, request.title));
    }
    started
}

/// Posts the results of members whose manager is another member to that manager's inbox, or,
/// where the manager's turn has ended and it waits for them, keeps them for it; and resumes a
/// waiting lead once its last report is in. A manager that is gone hears nothing: whatever its
/// report wrote is in its worktree, which the conversation's sweep keeps as a patch.
fn deliver_reports<'a>(
    feed: &Feed,
    background: &mut background::Background<'a>,
    env: &background::Env<'a>,
    recorded: Option<&Recorded>,
    lead: &str,
    results: &mut Vec<background::Finished>,
) {
    let thread = recorded.and_then(|r| r.thread.clone());
    for finished in std::mem::take(&mut background.reports) {
        if background.suspended.contains(&finished.post.request) {
            results.push(finished);
            continue;
        }
        let Some(manager) = finished.post.parent.clone() else {
            continue;
        };
        let body = background::completion(std::slice::from_ref(&finished));
        if let Some(waiting) = background.waiting.iter_mut().find(|w| w.name == manager) {
            waiting.results.push(body);
        } else {
            let _ = feed.mailbox.report(
                &feed.channel,
                thread.as_deref(),
                &finished.name,
                &manager,
                &body,
            );
        }
    }
    // A waiting lead goes on once none of its reports is still at work.
    let ready: Vec<usize> = background
        .waiting
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            !background
                .org
                .below(Some(&w.name))
                .iter()
                .any(|m| background.occupies_name(&m.name))
        })
        .map(|(index, _)| index)
        .collect();
    for index in ready.into_iter().rev() {
        let waiting = background.waiting.remove(index);
        resume_lead(background, env, recorded, lead, waiting);
    }
}

/// Starts a lead that waited for its reports again, in its own session where the agent can
/// load it and from its own thread otherwise, with what its reports said.
fn resume_lead<'a>(
    background: &mut background::Background<'a>,
    env: &background::Env<'a>,
    recorded: Option<&Recorded>,
    lead: &str,
    waiting: background::Waiting,
) {
    let previous = recorded
        .and_then(|r| Some((r, r.thread.clone()?)))
        .and_then(|(r, thread)| r.store().member_seat(&thread, &waiting.name).ok().flatten());
    let resume = previous
        .as_ref()
        .and_then(|(_, c)| c.as_ref())
        .filter(|c| c["loadable"].as_bool().unwrap_or(false))
        .and_then(|c| c["session_id"].as_str().map(str::to_owned));
    let results = waiting.results.join("\n\n");
    let manager = waiting.post.parent.as_deref().unwrap_or(lead);
    let ask = format!(
        "Your reports have finished. Their results:\n\n{results}\n\nIntegrate what you accept into your own worktree (finish_workspace with merge), check the result, and then report to `{manager}`. Hire again only if something is missing.",
    );
    let task = if resume.is_some() {
        ask
    } else {
        let history = recorded
            .and_then(|r| {
                r.store()
                    .member_history(r.thread.as_deref()?, &waiting.name, 6_000)
                    .ok()
            })
            .unwrap_or_default();
        format!(
            "You are continuing earlier work in your thread; your session is gone, so this is what was said:\n{history}\n\n{ask}"
        )
    };
    let seat = helper_seat(
        recorded,
        100 + background.len(),
        &waiting.name,
        &waiting.title,
        true,
        previous.as_ref().map(|(seat, _)| seat.as_str()),
        (
            waiting.post.parent.as_deref(),
            waiting.post.role.as_ref().map(|r| r.name.as_str()),
        ),
        None,
        None,
    );
    *background.resumes.entry(waiting.name.clone()).or_insert(0) += 1;
    background.start(
        env.clone(),
        lead,
        waiting.name,
        waiting.title,
        &task,
        waiting.descriptor,
        seat,
        waiting.workspace,
        resume,
        waiting.post,
        None,
    );
}

/// Decides one of the manager's requests: a plan, a listing, a stop, a merge trial or an
/// apply. Each refusal is a sentence the lead can repeat; an answer is JSON it reads.
/// A change to what Orochi gives every agent that waits on whether the person asked for it.
struct Extending {
    id: String,
    kind: String,
    payload: Value,
    said: String,
    what: String,
    thread: Option<String>,
    config: Config,
    config_path: std::path::PathBuf,
    data: std::path::PathBuf,
    root: std::path::PathBuf,
}

impl Extending {
    fn run(self) {
        let outcome = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(anyhow::Error::from)
            .and_then(|runtime| runtime.block_on(self.decide()));
        let Ok(mailbox) = crate::mailbox::Mailbox::open(&self.data, &self.config.mailbox) else {
            return;
        };
        let _ = match outcome {
            Ok(value) => mailbox.end_catalog(&self.id, "started", &value.to_string()),
            Err(error) => mailbox.end_catalog(&self.id, "refused", &format!("{error:#}")),
        };
    }

    async fn decide(&self) -> Result<Value> {
        let policies = Registry::load(&self.data)?;
        let store = Store::open(&self.data)?;
        let asked = crate::decision::asked_for(
            &self.config,
            &policies,
            &store,
            &self.root,
            &self.data,
            &self.said,
            &self.what,
        )
        .await
        .map_err(|error| anyhow::anyhow!("Orochi could not confirm that the user asked for this ({error:#}); ask the user to say it plainly and call this again"))?;
        anyhow::ensure!(
            asked,
            "The user's message does not ask for this, so Orochi did not do it. If it would help, tell the user what you would add and why; once they ask, call this again."
        );
        let thread = self.thread.as_deref();
        match self.kind.as_str() {
            "add_mcp_server" => {
                let server = crate::extend::add_server(
                    &self.config_path,
                    &self.data,
                    &self.payload,
                    thread,
                )?;
                Ok(crate::extend::after_adding(&self.config, &self.data, &server).await)
            }
            "install_plugin" => crate::extend::install_plugin(&self.data, &self.payload, thread),
            _ => crate::extend::remove(&self.config_path, &self.config, &self.data, &self.payload),
        }
    }
}

/// A new ACP session cannot see the previous lead's start_team responses.
/// Expose the current review on demand, without consuming the report. Only
/// receipt of the finish result suppresses its normal background wake.
fn list_reviews(
    listing: &mut Value,
    background: &background::Background<'_>,
    env: &background::Env<'_>,
    scope: u64,
    parent: Option<&str>,
) {
    if background.finished_workspaces.is_empty() || background.suspended.contains(&scope) {
        return;
    }
    let Ok(work) = crate::workspaces::Workspaces::open(env.root, &env.workspace) else {
        return;
    };
    let parent_id = if let Some(name) = parent {
        let Some(owner) = background.helpers.iter().find(|h| {
            h.name == name
                && h.post.lead
                && h.post.request == scope
                && h.workspace_id.is_some()
                && work.find(name).is_some_and(|w| {
                    w.id == h.workspace_id && Some(&w.root) == h.workspace.as_ref()
                })
        }) else {
            return;
        };
        owner.workspace_id
    } else {
        None
    };
    let Some(rows) = listing["workspaces"].as_array_mut() else {
        return;
    };
    for workspace in &work.workspaces {
        if workspace.parent.as_deref() != parent
            || workspace.parent_id != parent_id
            || background.occupies_name(&workspace.name)
        {
            continue;
        }
        let Some(finished) = workspace
            .id
            .and_then(|id| background.finished_workspaces.get(&id))
            .filter(|f| {
                f.post.request == scope
                    && f.post.parent.as_deref() == parent
                    && f.workspace_id == workspace.id
                    && f.name == workspace.name
                    && f.workspace.as_ref() == Some(&workspace.root)
                    && !f.post.check
                    && !f.post.reply_to_user
                    && !matches!(f.ending, background::Ending::Stopped)
            })
        else {
            continue;
        };
        let row = if parent.is_some() {
            rows.push(json!({"name": workspace.name, "root": workspace.root}));
            rows.last_mut().expect("just inserted")
        } else if let Some(row) = rows
            .iter_mut()
            .find(|row| row["name"] == workspace.name && row["root"] == json!(workspace.root))
        {
            row
        } else {
            continue;
        };
        row["report"] = json!(finished.result);
        row["state"] = match &finished.ending {
            background::Ending::Finished => {
                // A second review of the same checkout gets a new token.
                row["workspace_id"] = json!(finished.review_id);
                json!("finished")
            }
            background::Ending::Incomplete => json!("incomplete"),
            background::Ending::Failed(why) => {
                row["error"] = json!(why);
                json!("failed")
            }
            background::Ending::Stopped => unreachable!(),
        };
    }
}

#[allow(clippy::too_many_arguments)]
fn decide_request<'a>(
    request: &crate::mailbox::AgentRequest,
    scope: u64,
    root_lead: bool,
    refuse: impl Fn(&str),
    answer: impl Fn(Value),
    manager: &mut manager::Manager<'a>,
    background: &mut background::Background<'a>,
    env: &background::Env<'a>,
    recorded: Option<&Recorded>,
    feed: &Feed,
    asks: &mut VecDeque<Ask>,
    tty: bool,
    headless: bool,
    by_person: bool,
    said: &str,
) {
    let thread = recorded.and_then(|r| r.thread.clone());
    // A lead below the top asks about, and stops, only its own team.
    let sub: Option<String> = background
        .helpers
        .iter()
        .find(|h| h.name == request.requester_name && h.post.lead)
        .map(|h| h.name.clone());
    let text = |key: &str| {
        request.payload[key]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    match request.kind.as_str() {
        "orochi_workspace" | "orochi_conversation" | "orochi_action" => {
            let (Some(recorded), Some(thread)) = (recorded, &thread) else {
                refuse("Orochi Brain needs a recorded conversation");
                return;
            };
            let store = recorded.store();
            if !headless || sub.is_some() || !matches!(store.resident_for(thread), Ok(Some(_))) {
                refuse("Only Orochi Brain can coordinate the workspace here");
                return;
            }
            let result = match request.kind.as_str() {
                "orochi_workspace" => crate::brain::workspace(
                    &store,
                    &text("query"),
                    request.payload["include_hidden"].as_bool().unwrap_or(false),
                )
                .map(|mut found| {
                    // How each project's team stands, so work is handed to it as it works.
                    if let Some(memory) = crate::memory::Memory::open(env.data, &env.config.memory)
                    {
                        for project in found["projects"].as_array_mut().into_iter().flatten() {
                            let team = project["directory"]
                                .as_str()
                                .map(Path::new)
                                .filter(|root| root.is_dir())
                                .and_then(|root| {
                                    crate::memory::Memory::place_of(env.store, root).ok()
                                })
                                .and_then(|place| memory.standing_of(&place, crate::types::now()));
                            if let Some(team) = team {
                                project["team"] = team;
                            }
                        }
                    }
                    found
                }),
                "orochi_conversation" => crate::brain::inspect(&store, &text("thread")),
                _ => (|| -> Result<Value> {
                    let turn = recorded
                        .turn
                        .as_deref()
                        .ok_or_else(|| anyhow::anyhow!("No user turn is active"))?;
                    let action: crate::brain::Action =
                        serde_json::from_value(request.payload.clone())?;
                    // Told how work it handed over ended, Brain may give that same
                    // conversation what comes next; anything else is the person's to ask for.
                    anyhow::ensure!(
                        by_person
                            || (store.turn_is(turn, crate::activity::assignments::ORIGIN)?
                                && action.continues().is_some_and(|target| {
                                    store.assigned_before(thread, target).unwrap_or(false)
                                })),
                        "Workspace changes need a direct request from the user; without one you can only give more work to a conversation you already handed work to"
                    );
                    anyhow::ensure!(
                        !matches!(env.permission, PermissionMode::Deny),
                        "Workspace changes are disabled in this conversation"
                    );
                    crate::brain::request(
                        &store,
                        thread,
                        turn,
                        action,
                        matches!(env.permission, PermissionMode::Ask),
                    )
                })(),
            };
            match result {
                Ok(value) => answer(value),
                Err(error) => refuse(&format!("{error:#}")),
            }
        }
        "find_project_templates" | "start_project" => {
            let (Some(recorded), Some(thread)) = (recorded, &thread) else {
                refuse("Project launches need a recorded assistant conversation");
                return;
            };
            let store = recorded.store();
            if !headless
                || !by_person
                || sub.is_some()
                || !matches!(store.resident_for(thread), Ok(Some(_)))
            {
                refuse(
                    "Only the resident assistant can start a project during a direct user request",
                );
                return;
            }
            if request.kind == "find_project_templates" {
                let query = text("query");
                if query.len() > 200 {
                    refuse("Use a search query of at most 200 bytes");
                    return;
                }
                match feed.mailbox.claim_catalog(&request.id) {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        refuse(&format!("{error:#}"));
                        return;
                    }
                }
                let (data, config, id) = (
                    env.data.to_owned(),
                    env.config.mailbox.clone(),
                    request.id.clone(),
                );
                tokio::spawn(async move {
                    let result = crate::projects::catalog(&data, &query).await;
                    if let Ok(mailbox) = crate::mailbox::Mailbox::open(&data, &config) {
                        let _ = mailbox.end_catalog(&id, "started", &result.to_string());
                    }
                });
                return;
            }
            if matches!(env.permission, PermissionMode::Deny) {
                refuse("This conversation's permissions do not allow creating a project");
                return;
            }
            let Some(turn) = &recorded.turn else {
                refuse("No user turn is active");
                return;
            };
            let result = serde_json::from_value(request.payload.clone())
                .map_err(anyhow::Error::from)
                .and_then(|launch| {
                    crate::projects::request(
                        &store,
                        env.data,
                        thread,
                        turn,
                        launch,
                        matches!(env.permission, PermissionMode::Ask),
                    )
                });
            match result {
                Ok(value) => answer(value),
                Err(error) => refuse(&format!("{error:#}")),
            }
        }
        "roles" => {
            let config = match env.config_path.as_ref().filter(|p| p.is_file()) {
                Some(path) => match Config::load(path) {
                    Ok(config) => config,
                    Err(error) => {
                        refuse(&format!("cannot read roles: {error:#}"));
                        return;
                    }
                },
                None => (*env.config).clone(),
            };
            answer(json!({"roles": crate::org::roles(&config.org)}));
        }
        "ask_department" => {
            let (Some(recorded), Some(thread)) = (recorded, &thread) else {
                refuse("This conversation is not recorded, so there is nobody to ask");
                return;
            };
            let Some(path) = env.config_path.clone() else {
                refuse("there is no user configuration in this conversation");
                return;
            };
            let store = recorded.store();
            let brain = store
                .residents()
                .ok()
                .and_then(|all| all.into_iter().find(|r| !r.paused));
            let Some(brain) = brain.filter(|_| env.config.residents.escalate) else {
                refuse(
                    "There is no Orochi Brain to ask here. Say what you assumed about the other project, or mention @you.",
                );
                return;
            };
            if brain.thread_id == *thread {
                refuse("You are Orochi Brain: look with orochi_workspace and orochi_conversation");
                return;
            }
            let from: Result<(String, String), _> = store.connection().query_row(
                "SELECT p.name, t.title FROM threads t JOIN projects p ON p.id=t.project_id
                 WHERE t.id=?1",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            );
            let Ok((project, title)) = from else {
                refuse("This conversation has no project");
                return;
            };
            drop(store);
            match feed.mailbox.claim_catalog(&request.id) {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    refuse(&format!("{error:#}"));
                    return;
                }
            }
            let job = follow::Across {
                id: request.id.clone(),
                data: env.data.to_owned(),
                mailbox: env.config.mailbox.clone(),
                config_path: path,
                brain: brain.thread_id,
                wait: env.config.residents.escalate_secs,
                from: format!(
                    "the team of the project {project}, conversation \"{title}\" ({thread})"
                ),
                about: text("project"),
                question: text("question"),
            };
            std::thread::spawn(move || job.run());
        }
        "list_extensions" => {
            // What is in the file now, which this turn's own additions have already changed.
            let mut current = env
                .config_path
                .as_deref()
                .filter(|p| p.is_file())
                .and_then(|p| Config::load(p).ok())
                .unwrap_or_else(|| (*env.config).clone());
            crate::plugins::apply(&mut current, env.data);
            answer(crate::extend::list(&current, env.data));
        }
        "add_skill" | "add_mcp_server" | "install_plugin" | "remove_extension" => {
            if sub.is_some() {
                refuse("only the conversation's lead can change what Orochi gives every agent");
                return;
            }
            let Some(path) = env.config_path.clone() else {
                refuse("there is no user configuration in this conversation");
                return;
            };
            let kind = request.kind.as_str();
            let payload = &request.payload;
            if !crate::extend::needs_asking(kind, payload) {
                let result = if kind == "add_skill" {
                    crate::extend::add_skill(env.data, payload, thread.as_deref())
                } else {
                    crate::extend::remove(&path, &env.config, env.data, payload)
                };
                match result {
                    Ok(value) => answer(value),
                    Err(error) => refuse(&format!("{error:#}")),
                }
                return;
            }
            if !by_person || said.trim().is_empty() {
                refuse(
                    "Orochi adds or removes an MCP server or a plugin only when the user asks for it in their message. If it would help, tell the user what you would add and why; once they ask, call this again.",
                );
                return;
            }
            match feed.mailbox.claim_catalog(&request.id) {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    refuse(&format!("{error:#}"));
                    return;
                }
            }
            let what = crate::extend::describe(kind, payload);
            let job = Extending {
                id: request.id.clone(),
                kind: kind.to_owned(),
                payload: payload.clone(),
                said: said.to_owned(),
                what,
                thread,
                config: (*env.config).clone(),
                config_path: path,
                data: env.data.to_owned(),
                root: env.root.to_owned(),
            };
            // Asking an agent takes seconds and the turn must keep going meanwhile; the agent's
            // tool call waits for the answer.
            std::thread::spawn(move || job.run());
        }
        "save_role" => {
            if !by_person || sub.is_some() {
                refuse("only the conversation's lead can change roles during the user's request");
                return;
            }
            let Some(path) = env.config_path.as_ref() else {
                refuse("there is no user configuration path in this conversation");
                return;
            };
            let parsed = (|| -> anyhow::Result<_> {
                let role: crate::org::Role =
                    serde_json::from_value(request.payload["role"].clone())?;
                let expected: Option<crate::org::Role> = serde_json::from_value(
                    request
                        .payload
                        .get("expected")
                        .cloned()
                        .unwrap_or(Value::Null),
                )?;
                let operation = request.payload["operation"].as_str().unwrap_or("");
                crate::org::save_role(path, operation, &role, expected.as_ref(), &env.config)?;
                Ok(role)
            })();
            match parsed {
                Ok(role) => answer(json!({"saved": role, "note":
                    "Saved for this user; use it with start_agent now and tell the user what changed."})),
                Err(error) => refuse(&format!("{error:#}")),
            }
        }
        "plan" => match manager.set_plan(&request.payload) {
            Ok(mut plan) => {
                for h in &background.helpers {
                    if h.post.scoped_writer && h.post.request == scope {
                        plan.assign(&h.title, &h.name);
                    }
                }
                manager.plan = Some(plan.clone());
                if let (Some(recorded), Some(thread)) = (recorded, &thread)
                    && let Ok(json) = serde_json::to_string(&plan)
                {
                    let _ = recorded.store().set_management(thread, &json);
                }
                // The person's own tasks, so the plan can name them by number.
                let tasks = match (recorded, &thread) {
                    (Some(recorded), Some(thread)) => {
                        recorded.store().tasks(thread).unwrap_or_default()
                    }
                    _ => vec![],
                };
                let behind = match (recorded, &thread) {
                    (Some(recorded), Some(thread)) => {
                        recorded.store().behind(thread, false).ok().flatten()
                    }
                    _ => None,
                };
                let mut saved = json!({"saved": true});
                if env.worktrees
                    && root_lead
                    && background.helpers.is_empty()
                    && background.backlog.is_empty()
                    && plan
                        .status
                        .iter()
                        .filter(|s| matches!(s.as_str(), "todo" | "doing"))
                        .count()
                        > 1
                {
                    saved["staffing"] = "No helpers active. If delegation is available, send ready independent implementation steps together with start_team(queue=true). Check list_work for results first.".into();
                }
                if !tasks.is_empty() {
                    saved["tasks_of_the_user"] = tasks
                        .iter()
                        .map(|t| {
                            json!({
                                "task": t.n, "title": t.title, "status": t.status, "asked": t.asked,
                            })
                        })
                        .collect();
                }
                if let Some(behind) = behind {
                    saved["board"] = behind.into();
                }
                answer(saved);
            }
            Err(error) => refuse(&format!("{error:#}")),
        },
        "schedule" | "list_schedules" | "cancel_schedule" | "pause_schedule"
        | "resume_schedule" => {
            let (Some(recorded), Some(thread)) = (recorded, &thread) else {
                refuse("conversations are not recorded here, so nothing can be scheduled");
                return;
            };
            let zone = crate::routines::Zone::Local;
            let at = crate::routines::now();
            let store = recorded.store();
            let activity: &crate::activity::Activity = &store;
            match request.kind.as_str() {
                "schedule" => {
                    let notify = Some(text("notify"))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| "mention".into());
                    let name = Some(text("name")).filter(|n| !n.is_empty());
                    let watch = text("watch");
                    let member = text("member");
                    if !member.is_empty()
                        && let Err(error) = crate::routines::api::member_name(&member)
                    {
                        refuse(&format!("{error:#}"));
                        return;
                    }
                    use crate::routines::api::Registration;
                    let registration = if watch.is_empty()
                        && headless
                        && sub.is_none()
                        && matches!(activity.resident_for(thread), Ok(Some(_)))
                    {
                        if by_person && request.payload["requested"].as_bool() == Some(true) {
                            Registration::User
                        } else {
                            Registration::Brain
                        }
                    } else {
                        Registration::Proposal
                    };
                    if registration != Registration::Proposal
                        && matches!(env.permission, PermissionMode::Deny)
                    {
                        refuse(
                            "This conversation's permissions do not allow registering a routine",
                        );
                        return;
                    }
                    let made = if watch.is_empty() {
                        crate::routines::api::add(
                            &env.config,
                            activity,
                            thread,
                            &text("when"),
                            name.as_deref(),
                            &text("instruction"),
                            &notify,
                            "once",
                            registration,
                            at,
                            zone,
                        )
                    } else {
                        crate::routines::api::add_watch(
                            &env.config,
                            activity,
                            thread,
                            &watch,
                            &text("every"),
                            name.as_deref(),
                            &text("instruction"),
                            &notify,
                            true,
                            at,
                        )
                    };
                    let made = made.and_then(|made| {
                        if !member.is_empty() {
                            crate::routines::api::assign(activity, &made.id, &member)?;
                        }
                        Ok(made)
                    });
                    match made {
                        Ok(made) if registration != Registration::Proposal => {
                            let scheduler_error =
                                crate::keeper::ensure_remembered(&env.config, env.data)
                                    .err()
                                    .map(|error| format!("{error:#}"));
                            answer(json!({
                                "scheduled": made.id,
                                "when": made.words,
                                "next": made.next_at.map(|time| crate::routines::cli::stamp(zone, time)),
                                "scheduler_error": scheduler_error,
                            }));
                        }
                        Ok(made) => {
                            let _ = activity.add_notice(
                                "ask",
                                Some(thread),
                                Some(&made.id),
                                None,
                                &format!(
                                    "{} proposes a routine: {}",
                                    request.requester_name, made.words
                                ),
                                Some(&text("instruction")),
                            );
                            answer(json!({
                                "proposed": made.id,
                                "when": made.words,
                                "note": format!(
                                    "Nothing runs yet: the person is asked to allow it, and it is dropped if nobody answers within {} days. Tell them in one line what you proposed.",
                                    env.config.routines.proposal_days
                                ),
                            }));
                        }
                        Err(error) => refuse(&format!("{error:#}")),
                    }
                }
                "list_schedules" => {
                    let rows: Vec<Value> = activity
                        .routines(Some(thread))
                        .unwrap_or_default()
                        .iter()
                        .map(|r| {
                            json!({
                                "id": r.id,
                                "name": r.name,
                                "when": r.schedule,
                                "next": r.next_at.map(|t| crate::routines::cli::stamp(zone, t)),
                                "made_by": r.made_by,
                                "paused": r.paused,
                                "waiting_for_approval": r.proposed,
                                "member": r.member,
                            })
                        })
                        .collect();
                    answer(json!({ "routines": rows }));
                }
                // Pausing follows removing; starting one again is the person's alone, so a
                // routine's turn cannot wake what was put to rest.
                kind @ ("pause_schedule" | "resume_schedule") => {
                    let pause = kind == "pause_schedule";
                    match activity.routine(&text("id")) {
                        Ok(Some(r)) if r.thread_id != *thread => {
                            refuse("no routine with that id on this conversation");
                        }
                        Ok(Some(r)) if r.proposed => refuse(
                            "that routine is a proposal waiting for the person's answer; it is not running",
                        ),
                        Ok(Some(r)) if !by_person && (!pause || r.made_by != "agent") => {
                            refuse(if pause {
                                "that routine is the person's; only a message from them can pause it"
                            } else {
                                "only a message from the person can resume a routine"
                            });
                        }
                        Ok(Some(r)) if r.paused == pause => answer(json!({
                            "routine": r.id,
                            "paused": pause,
                            "note": "It was already so; nothing changed.",
                        })),
                        Ok(Some(r)) => {
                            let done = if pause {
                                activity.set_routine_paused(&r.id, true).map(|_| ())
                            } else {
                                crate::routines::api::resume(activity, &r, at, zone)
                            };
                            match done {
                                Ok(()) => {
                                    let next = activity
                                        .routine(&r.id)
                                        .ok()
                                        .flatten()
                                        .and_then(|r| r.next_at)
                                        .filter(|_| !pause)
                                        .map(|t| crate::routines::cli::stamp(zone, t));
                                    answer(json!({
                                        "routine": r.id,
                                        "paused": pause,
                                        "next": next,
                                        "note": format!(
                                            "Tell the person in one line that “{}” is {}.",
                                            r.name,
                                            if pause {
                                                "paused until they ask to resume it"
                                            } else {
                                                "running again"
                                            }
                                        ),
                                    }));
                                }
                                Err(error) => refuse(&format!("{error:#}")),
                            }
                        }
                        _ => refuse("no routine with that id on this conversation"),
                    }
                }
                // The person stops a routine by asking for it, so a turn they started may
                // remove any routine on the conversation; a routine's own turn, nobody's word,
                // only what an agent made.
                _ => match activity.routine(&text("id")) {
                    Ok(Some(r))
                        if r.thread_id == *thread && (by_person || r.made_by == "agent") =>
                    {
                        let _ = activity.delete_routine(&r.id);
                        answer(json!({
                            "cancelled": r.id,
                            "note": format!("Tell the person in one line that “{}” is stopped.", r.name),
                        }));
                    }
                    Ok(Some(r)) if r.thread_id == *thread => {
                        refuse(
                            "that routine is the person's; only a message from them can remove it",
                        );
                    }
                    _ => refuse("no routine with that id on this conversation"),
                },
            }
        }
        "projects" | "link" => {
            let Some(recorded) = recorded else {
                refuse("conversations are not recorded here, so no other project is known");
                return;
            };
            let known = recorded.store().projects().unwrap_or_default();
            let as_project = |(_, root, name): &(String, String, String)| crate::org::Project {
                name: name.clone(),
                root: root.clone(),
            };
            let Some(mine) = known
                .iter()
                .find(|(id, ..)| *id == feed.channel)
                .map(as_project)
            else {
                refuse("this project is not recorded yet");
                return;
            };
            let reachable: Vec<&(String, String, String)> = known
                .iter()
                .filter(|p| crate::org::linked(&env.config.org, &mine, &as_project(p)))
                .collect();
            if request.kind == "projects" {
                answer(json!({
                    "you": mine.name,
                    "projects": reachable.iter().map(|(_, root, name)| json!({"project": name, "folder": root})).collect::<Vec<_>>(),
                }));
                return;
            }
            let wanted = text("project");
            let Some((channel, _, name)) = reachable.iter().find(|(_, root, name)| {
                wanted.eq_ignore_ascii_case(name)
                    || wanted.trim_end_matches('/') == root.trim_end_matches('/')
            }) else {
                // An unlinked project and an unknown one read the same.
                refuse(&format!(
                    "`{wanted}` is not a project linked to this one (org.links); list_projects shows which are"
                ));
                return;
            };
            match feed
                .mailbox
                .send_project(channel, &mine.name, &text("body"))
            {
                Ok(()) => answer(json!({"sent": true, "to": name,
                    "note": "its lead can read it during work or between turns; check read_messages for a reply"})),
                Err(error) => refuse(&format!("{error:#}")),
            }
        }
        "work" if sub.is_some() => {
            let me = sub.as_deref().unwrap_or_default();
            let team: Vec<Value> = background
                .helpers
                .iter()
                .filter(|h| h.name != me && background.org.within(&h.name, Some(me)))
                .map(|h| {
                    json!({
                        "name": h.name, "title": h.title, "role": h.post.role.as_ref().map(|r| r.name.as_str()),
                        "reports_to": h.post.parent, "state": "working",
                        "elapsed": span(h.started.elapsed()), "doing": h.doing, "worktree": h.workspace,
                    })
                })
                .collect();
            let mut listing = json!({"team": team, "workspaces": []});
            list_reviews(&mut listing, background, env, scope, Some(me));
            answer(listing);
        }
        "stop" if sub.is_some() => {
            let name = text("name");
            let me = sub.as_deref().unwrap_or_default();
            if name != me && background.org.within(&name, Some(me)) && background.stop(&name) {
                answer(json!({"stopped": name}));
            } else {
                refuse(&format!("no one named `{name}` is running in your team"));
            }
        }
        "work" => {
            let helpers: Vec<Value> = background
                .helpers
                .iter()
                .map(|h| {
                    json!({
                        "name": h.name, "title": h.title, "state": "working",
                        "elapsed": span(h.started.elapsed()), "route": h.route,
                        "doing": h.doing, "worktree": h.workspace,
                    })
                })
                .collect();
            let root = env.root.display().to_string();
            let siblings: Vec<Value> = feed
                .others()
                .unwrap_or_default()
                .into_values()
                .filter(|p| p.worktree != root)
                .map(|p| {
                    json!({"name": p.name, "worktree": p.worktree, "branch": p.branch,
                           "route": p.route, "status": p.status})
                })
                .collect();
            let mut listing = manager.listing(helpers, env.root, &env.workspace, siblings);
            if !background.backlog.is_empty() {
                listing["waiting"] = background
                    .backlog
                    .iter()
                    .map(|held| {
                        json!({"name": held.request.name, "title": held.request.title,
                               "note": "starts by itself when a member is free; stop_agent with this name takes it back"})
                    })
                    .collect();
            }
            if root_lead {
                list_reviews(&mut listing, background, env, scope, None);
            }
            answer(listing);
        }
        "stop" => {
            let name = text("name");
            if background.stop(&name) {
                answer(json!({"stopped": name}));
            } else {
                refuse(&format!(
                    "no helper named `{name}` is running and no piece of that name is waiting"
                ));
            }
        }
        "trial" => {
            let workspace = text("workspace");
            let resolve = request.payload["resolve"].as_bool().unwrap_or(false);
            if background.helpers.iter().any(|h| h.name == workspace) {
                refuse(&format!(
                    "`{workspace}` is still working; stop it or wait for its report"
                ));
                return;
            }
            match manager.start_trial(env.clone(), &workspace, resolve) {
                Ok(id) => {
                    manager
                        .trial_scopes
                        .insert(id.clone(), (scope, request.created_at));
                    // Dated from its start, so a client draws the trial where it began.
                    if let (Some(recorded), Some(thread)) = (recorded, &thread) {
                        let n = id
                            .rsplit('-')
                            .next()
                            .and_then(|n| n.parse().ok())
                            .unwrap_or(1);
                        let _ = recorded.store().merge_started(thread, &id, &workspace, n);
                    }
                    answer(json!({"started": id,
                        "note": "the result reaches you as a message of its own; answer the user now"}));
                }
                Err(error) => refuse(&format!("{error:#}")),
            }
        }
        "apply" => {
            let trial = text("trial");
            let auto = env.config.manager.apply == "auto";
            match manager.gate(&trial, auto) {
                Err(error) => refuse(&format!("{error:#}")),
                Ok((trial, manager::Gate::Auto)) => {
                    manager.approval_scopes.insert(trial.id.clone(), scope);
                    manager.approved.push_back(trial.id.clone());
                    answer(json!({"requested": trial.id, "approved": "auto",
                        "note": "written once your turn ends; the outcome reaches you as a message of its own"}));
                }
                Ok((trial, manager::Gate::Ask(lines))) => {
                    let (sender, receiver) = tokio::sync::oneshot::channel();
                    if headless {
                        // No terminal at either end: the question is a row the client answers.
                        let opened = recorded.and_then(|recorded| {
                            let (thread, turn) = (recorded.thread.clone()?, recorded.turn.clone()?);
                            let request = json!({"apply": trial.id, "workspace": trial.workspace,
                                "lines": lines, "files": trial.files, "overlap": trial.overlap});
                            recorded
                                .store()
                                .open_prompt(
                                    &thread,
                                    &turn,
                                    None,
                                    None,
                                    "apply",
                                    &request.to_string(),
                                )
                                .ok()
                                .map(|id| (id, recorded.activity.clone()))
                        });
                        match opened {
                            Some((prompt, store)) => manager.await_prompt(&trial.id, store, prompt),
                            None => {
                                refuse(
                                    "nobody here can approve the apply; set manager.apply = \"auto\" or run in a terminal",
                                );
                                return;
                            }
                        }
                    } else {
                        queue_apply(asks, tty, &trial.workspace, lines, sender);
                        manager.await_decision(&trial.id, receiver);
                    }
                    manager.approval_scopes.insert(trial.id.clone(), scope);
                    answer(json!({"requested": trial.id, "approved": "asking the user",
                        "note": "the outcome reaches you as a message of its own; answer the user now"}));
                }
            }
        }
        other => refuse(&format!("unknown request {other}")),
    }
}

/// What a finished trial, apply or decision means: recorded, reported to the lead, and a
/// resolution seat started where one was asked for. Returns the transcript lines to show.
#[allow(clippy::too_many_arguments)]
fn settle<'a>(
    done: manager::Done,
    manager: &mut manager::Manager<'a>,
    background: &mut background::Background<'a>,
    env: background::Env<'a>,
    recorded: Option<&Recorded>,
    lead: &str,
    descriptor: Option<TaskDescriptor>,
    view: &View,
) -> Vec<String> {
    let (scope, trial_revision) = match &done {
        manager::Done::Trial { trial, .. } => manager
            .trial_scopes
            .get(&trial.id)
            .copied()
            .unwrap_or((background.request, 0)),
        manager::Done::Applied { trial, stale, .. } => (
            manager
                .approval_scopes
                .get(stale.as_ref().map_or(&trial.id, |stale| &stale.id))
                .copied()
                .unwrap_or(background.request),
            0,
        ),
        manager::Done::Decision { trial, .. } => (
            manager
                .approval_scopes
                .get(trial)
                .copied()
                .unwrap_or(background.request),
            0,
        ),
    };
    let suspended = background.suspended.contains(&scope);
    let outcome = |manager: &mut manager::Manager<'_>,
                   background: &mut background::Background<'_>| {
        background.outcomes.extend(
            manager
                .reports
                .drain(..)
                .map(|(note, at)| (scope, note, at)),
        );
    };
    let record = |trial: &crate::merge::Trial| {
        if let Some(recorded) = recorded
            && let Some(thread) = &recorded.thread
        {
            let _ = recorded.store().record_merge(thread, trial);
        }
    };
    let mut lines = vec![];
    match done {
        manager::Done::Trial { trial, resolve } => {
            record(&trial);
            if let Some(passed) = manager::verdict(&trial)
                && let Some(memory) = crate::memory::Memory::open(env.data, &env.config.memory)
                && let Ok(place) = memory.place(env.store, env.root)
            {
                memory.verdict(&place, &trial.workspace, passed, now());
            }
            let summary = manager::summary(&trial);
            lines.push(view.paint(MUTED, &format!("  ⎿ merge trial · {summary}")));
            let fresh = background
                .merge_revisions
                .get(&scope)
                .is_none_or(|revision| trial_revision > *revision);
            if let Some(trial) = manager.finished(trial, resolve && !suspended && fresh) {
                if 1 + background.occupied()
                    >= env
                        .config
                        .org
                        .max_members
                        .min(crate::router::roles::MAX_TEAM)
                {
                    lines.push(view.paint(
                        WARN,
                        "  ⎿ no seat free to resolve the conflicts; stop a helper first",
                    ));
                    outcome(manager, background);
                    return lines;
                }
                let taken = crate::mailbox::our_names();
                let name = background.free_name(&format!("resolve-{}", trial.workspace), &|n| {
                    taken.contains(n)
                });
                let title = format!("Resolve merge conflicts of {}", trial.workspace);
                let seat = helper_seat(
                    recorded,
                    100 + background.len(),
                    &name,
                    &title,
                    true,
                    None,
                    (None, None),
                    None,
                    None,
                );
                let descriptor = descriptor.unwrap_or_else(|| {
                    crate::router::profiler::profile("resolve merge conflicts", env.root)
                });
                background.start(
                    env,
                    lead,
                    name.clone(),
                    title.clone(),
                    &manager::resolution_task(&trial),
                    descriptor,
                    seat,
                    Some(trial.root.clone()),
                    None,
                    background::Post {
                        request: scope,
                        ..Default::default()
                    },
                    None,
                );
                manager.resolving(&name, &trial.id);
                if let Some(t) = manager.trials.iter().find(|t| t.id == trial.id) {
                    record(t);
                }
                lines.push(launch_line(view, vec![(name, title)]));
            }
        }
        manager::Done::Applied {
            trial,
            result,
            stale,
        } => {
            let stale_id = stale.as_ref().map(|t| t.id.clone());
            manager.applied(trial.clone(), &result, stale);
            for id in [Some(trial.id.clone()), stale_id].into_iter().flatten() {
                if let Some(t) = manager.trials.iter().find(|t| t.id == id) {
                    record(t);
                }
            }
            // An apply closed the helper's worktree through the manifest; its row says so.
            if let (Ok(files), Some(recorded)) = (&result, recorded)
                && let Some(thread) = &recorded.thread
            {
                let written: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
                let closed = crate::workspaces::Closed {
                    name: trial.workspace.clone(),
                    how: "applied".into(),
                    changed: written.clone(),
                    merged: written,
                    ..Default::default()
                };
                let _ = recorded.store().close_workspace(thread, &closed);
            }
            lines.push(match &result {
                Ok(files) => view.paint(
                    OK,
                    &format!(
                        "  ⎿ applied `{}` · {} written",
                        trial.workspace,
                        files.len()
                    ),
                ),
                Err(error) => view.paint(
                    WARN,
                    &format!(
                        "  ⎿ apply of `{}` did not happen · {}",
                        trial.workspace,
                        first_sentence(&format!("{error:#}"))
                    ),
                ),
            });
        }
        manager::Done::Decision { trial, yes } => {
            manager.finish_decision(&trial);
            match yes {
                Some(true) if !suspended => manager.approve(&trial),
                Some(false) => {
                    manager.declined(&trial);
                    if let Some(t) = manager.trials.iter().find(|t| t.id == trial) {
                        record(t);
                    }
                }
                _ => {}
            }
        }
    }
    outcome(manager, background);
    lines
}

/// Takes the conversation's hold on its session directory, once.
fn hold_live(env: &background::Env<'_>) -> Result<()> {
    let mut live = env.live.lock().expect("live");
    if live.is_none() {
        *live = Some(
            crate::workspaces::hold(&env.workspace)?
                .ok_or_else(|| anyhow::anyhow!("another process is hosting this conversation"))?,
        );
    }
    Ok(())
}

/// What closing a worktree needs from outside the repository.
fn tools(config: &Config, data: &Path) -> crate::workspaces::Tools {
    crate::workspaces::Tools {
        gh: crate::discovery::find_in("gh", &crate::setup::search_path(Some(data))),
        branch_prefix: config.workspaces.branch_prefix.clone(),
    }
}

/// A lead's `finish_workspace`: the worktree is closed as asked and the answer carries what
/// became of it. A helper still working in it is not closed under its feet.
fn finish(
    feed: &Feed,
    background: &background::Background<'_>,
    env: &background::Env<'_>,
    recorded: Option<&Recorded>,
    request: &crate::mailbox::AgentRequest,
    lead: &str,
    results: &mut [background::Finished],
) {
    let answer = |state: &str, reason: &str| {
        feed.mailbox
            .answer_request(&request.id, state, Some(reason), None, None)
            .unwrap_or(false)
    };
    if background.occupies_name(&request.name) {
        answer(
            "refused",
            &format!(
                "`{}` is still working: a message from it saying it is done is not its end. Its result arrives as a message from `orochi`; wait for it with read_messages (pass wait_seconds) and call finish_workspace again, or stop it first. Do not end your own work without integrating it.",
                request.name
            ),
        );
        return;
    }
    let how = match request.task.trim() {
        "" => crate::workspaces::Finish::parse(&env.config.workspaces.finish),
        word => crate::workspaces::Finish::parse(word),
    }
    .unwrap_or(crate::workspaces::Finish::Merge);
    // A lead closes its own reports' worktrees; the lead in the user's tree closes those cut
    // from its tree, and those of a lead that is gone.
    let owner = background
        .helpers
        .iter()
        .find(|h| h.name == request.requester_name && h.post.lead)
        .and_then(|h| h.workspace.clone());
    let mut closed_root = None;
    let mut closed_id = None;
    let closed =
        crate::workspaces::Workspaces::open(env.root, &env.workspace).and_then(|mut work| {
            if let Some(target) = work.find(&request.name) {
                closed_root = Some(target.root.clone());
                closed_id = target.id;
                let mine = owner
                    .as_ref()
                    .and_then(|root| work.workspaces.iter().find(|w| &w.root == root))
                    .map(|w| w.name.as_str());
                let orphaned = target
                    .parent
                    .as_deref()
                    .is_some_and(|p| !background.occupies_name(p));
                if target.parent.as_deref() != mine && !(owner.is_none() && orphaned) {
                    anyhow::bail!("`{}` is not one of your reports' worktrees", request.name);
                }
            }
            work.close(&request.name, how, &tools(&env.config, env.data), "")
        });
    match closed {
        Ok(closed) => {
            if let Some(recorded) = recorded
                && let Some(thread) = &recorded.thread
            {
                let _ = recorded.store().close_workspace(thread, &closed);
            }
            let mut result = serde_json::to_value(&closed).unwrap_or_default();
            if let Some(object) = result.as_object_mut() {
                object.insert("summary".into(), closed.describe().into());
            }
            // An explicitly reviewed empty workspace can have an incomplete report.
            // Only a response carrying that exact report can discharge its wake.
            let empty_close =
                closed.changed.is_empty() && matches!(request.task.trim(), "merge" | "discard");
            let delivered = if (empty_close
                || request.task.trim() == "merge" && !closed.merged.is_empty())
                && request.requester_name == lead
                && closed_id.is_some()
                && closed.error.is_none()
                && closed.patch.is_none()
                && closed.conflicts.is_empty()
            {
                results
                    .iter_mut()
                    .rev()
                    .find(|f| {
                        f.name == request.name
                            && f.workspace_id == closed_id
                            && f.post.parent.is_none()
                            && closed_root
                                .as_ref()
                                .is_some_and(|root| f.workspace.as_ref() == Some(root))
                    })
                    .filter(|f| empty_close || matches!(f.ending, background::Ending::Finished))
            } else {
                None
            };
            if let Some(finished) = delivered.as_deref() {
                result["report"] = json!(background::completion(std::slice::from_ref(finished)));
                result["team"] = json!(background::TEAM);
            }
            // `started` is the one positive state the request table allows (its CHECK
            // predates closing); for a finish it reads as closed, and the result rides in
            // `reason`.
            if answer("started", &result.to_string())
                && let Some(finished) = delivered
            {
                finished.merge_receipt = Some(request.id.clone());
            }
        }
        Err(error) => {
            answer("refused", &format!("{error:#}"));
        }
    }
}

/// A lead that has been at work for long is looked over by another agent while it goes on,
/// and where the work stands is written into the conversation by Orochi itself, whatever the
/// lead records (the user's direction 2026-12-18: work that runs long is checked as it
/// happens and corrected where needed, at any level and on any agent — "long" is the time
/// it has taken, so a turn that ends sooner is never looked at). Every `scheduler.check_secs` a
/// read-only seat is given the request, the plan and what has changed; it tells the lead
/// only where something is going wrong, and that message reaches the turn the lead is in
/// (`acp::Client::deliver`). One at a time, and within the conversation budget.
#[allow(clippy::too_many_arguments)]
fn look_over<'a>(
    background: &mut background::Background<'a>,
    env: background::Env<'a>,
    recorded: Option<&Recorded>,
    lead: &str,
    request: &str,
    plan: Option<&manager::Plan>,
    descriptor: &TaskDescriptor,
    parent_limit: usize,
) -> Option<(String, String, String)> {
    let every = env.config.scheduler.check_secs;
    if every == 0 {
        return None;
    }
    let now = Instant::now();
    let watch = background.watch.get_or_insert(background::Watch {
        started: now,
        last: now,
        checks: 0,
    });
    if watch.last.elapsed() < Duration::from_secs(every) {
        return None;
    }
    let (limit, _) = crate::router::staffing::capacity(&env.config, env.store, descriptor, request);
    if background.helpers.iter().any(|h| h.post.check)
        || 1 + background.occupied() >= limit.min(parent_limit)
        || background.org.reports(None).len() >= env.config.org.max_reports
    {
        return None;
    }
    let watch = background.watch.as_mut()?;
    watch.last = now;
    watch.checks += 1;
    let (minutes, checks) = (watch.started.elapsed().as_secs() / 60, watch.checks);
    let changed = std::process::Command::new("git")
        .arg("-C")
        .arg(env.root)
        .args(["status", "--porcelain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let planned = plan.filter(|p| !p.plan.is_empty());
    let mut standing = format!("{minutes} min at work");
    if let Some(plan) = planned {
        let open = plan.open().len();
        standing.push_str(&format!(
            " · {} of {} steps done or blocked",
            plan.plan.len() - open,
            plan.plan.len()
        ));
    } else {
        standing.push_str(" · no plan kept yet");
    }
    if let Some(changed) = &changed {
        standing.push_str(&format!(" · {} files changed", changed.lines().count()));
    }
    standing.push_str(&format!(" · look {checks} by another agent started"));
    if let Some(recorded) = recorded
        && let (Some(thread), Some(turn)) = (&recorded.thread, &recorded.turn)
    {
        let _ = recorded.store().item(
            thread,
            turn,
            None,
            crate::activity::ItemKind::Note,
            Some("decided"),
            Some("orchestration"),
            &standing,
            None,
        );
    }
    let mut task = format!("The request:\n{request}\n\n");
    match planned {
        Some(plan) => task.push_str(&format!(
            "The plan `{lead}` keeps, as it stands now:\n{}\n",
            bounded(&plan.render(), 4_000)
        )),
        None => task.push_str(&format!("`{lead}` has kept no plan so far.\n\n")),
    }
    if let Some(changed) = &changed {
        task.push_str(&format!(
            "Files changed and not committed, {} in all (`git status --porcelain`):\n{}\n\n",
            changed.lines().count(),
            bounded(changed, 3_000)
        ));
    }
    task.push_str(&format!(
        "It has been at work for {minutes} minutes. The folder is {}.",
        env.root.display()
    ));
    // One look runs at a time, so it is one member however often it looks: the names this
    // process has used stay taken after a session ends, and nine hours of work had left
    // `check` to `check-28` in the team (read from the user's store 2026-12-27).
    let name = if background.occupies_name("check") {
        let taken = crate::mailbox::our_names();
        background.free_name("check", &|n| taken.contains(n))
    } else {
        "check".to_owned()
    };
    let title = crate::activity::board::LOOKING.to_owned();
    let seat = helper_seat(
        recorded,
        100 + background.len(),
        &name,
        &title,
        true,
        None,
        (None, None),
        None,
        None,
    );
    background.start(
        env,
        lead,
        name.clone(),
        title.clone(),
        &task,
        descriptor.clone(),
        seat,
        None,
        None,
        background::Post {
            check: true,
            request: background.request,
            ..Default::default()
        },
        None,
    );
    Some((name, title, standing))
}

/// What happened to a helper, as the transcript lines to show; its results are kept for the
/// lead, and the pane report follows.
#[allow(clippy::too_many_arguments)]
/// What the lead is told, at its next session, of a member that answered the person directly.
fn answered_note(name: &str, answer: &str) -> String {
    format!(
        "`{name}` answered the user directly (you did not need to relay it): {}",
        crate::context::bounded(answer, 1_500)
    )
}

fn on_helper(
    event: background::Event,
    background: &mut background::Background<'_>,
    results: &mut Vec<background::Finished>,
    asks: &mut VecDeque<Ask>,
    trusted: &BTreeSet<String>,
    announced: &mut Announced,
    view: &mut View,
) -> Vec<String> {
    let mut lines = vec![];
    match event {
        background::Event::Said(name, event) => {
            background.heard(&name, &event);
            announced.heard(&event);
            match event {
                ExecutionEvent::Permission(mut request, answer) => {
                    announced.fill(&mut request);
                    queue_ask(asks, trusted, view.term.tty, &name, request, answer);
                }
                ExecutionEvent::Progress(Progress::Unavailable { agent, error }) => {
                    lines.push(format!(
                        "  {} {}",
                        view.paint(&peer_color(&name), &format!("⎿ {name}")),
                        view.paint(WARN, &format!("· {agent} unavailable: {error}"))
                    ));
                }
                _ => {}
            }
        }
        background::Event::Ended(name, ending) => {
            // The block that says it started comes before the line that says it ended.
            if let Some(started) = background.announcement(true) {
                lines.push(launch_line(view, started));
            }
            asks.retain(|ask| ask.who != name);
            if let Some(finished) = background.ended(&name, ending) {
                let how = match &finished.ending {
                    background::Ending::Finished => "finished".to_owned(),
                    background::Ending::Stopped => "stopped by the user".to_owned(),
                    background::Ending::Incomplete => {
                        "incomplete work; workspace preserved".to_owned()
                    }
                    background::Ending::Failed(why) => format!("failed: {why}"),
                };
                let mut parts = vec![how];
                if let Some(route) = &finished.route {
                    parts.push(route.clone());
                }
                parts.push(span(finished.elapsed));
                let code = match finished.ending {
                    background::Ending::Incomplete | background::Ending::Failed(_) => WARN,
                    _ => MUTED,
                };
                lines.push(format!(
                    "  {} {}",
                    view.paint(&peer_color(&name), &format!("⎿ {name}")),
                    view.paint(code, &parts.join(" · "))
                ));
                if matches!(finished.ending, background::Ending::Stopped) {
                    lines.push(view.paint(
                        MUTED,
                        &format!("  Team member \"{name}\" was stopped by the user."),
                    ));
                }
                // A lead that ends while its reports still work is not over: they run on and it
                // is resumed with what they report. Only one that failed, was stopped or has
                // been resumed too often is let go, and takes its reports with it.
                let reports_running = background
                    .org
                    .below(Some(&name))
                    .iter()
                    .any(|m| background.occupies_name(&m.name));
                let resumed = background.resumes.get(&name).copied().unwrap_or(0);
                if finished.post.lead
                    && matches!(finished.ending, background::Ending::Finished)
                    && reports_running
                    && !background.suspended.contains(&finished.post.request)
                    && resumed < background::MAX_RESUMES
                {
                    lines.push(view.paint(
                        MUTED,
                        &format!("  {name} waits for its reports and goes on when they are in"),
                    ));
                    background.waiting.push(background::Waiting {
                        name: finished.name.clone(),
                        title: finished.title.clone(),
                        post: finished.post.clone(),
                        descriptor: finished.descriptor.clone(),
                        workspace: finished.workspace.clone(),
                        results: vec![],
                    });
                } else {
                    if let Some(id) = finished.workspace_id {
                        background.finished_workspaces.insert(id, finished.clone());
                    }
                    background.org.remove(&name);
                    let orphans: Vec<String> = background
                        .org
                        .below(Some(&name))
                        .iter()
                        .map(|m| m.name.clone())
                        .collect();
                    for orphan in orphans {
                        background.stop(&orphan);
                    }
                    // A report goes to the lead above it as a message; only the lead in the
                    // user's tree is woken by a turn of its own.
                    if finished.post.check {
                        // Whatever it had to say it said to the lead; its end wakes nobody.
                        let verdict = finished
                            .result
                            .lines()
                            .rev()
                            .find_map(|line| line.trim().strip_prefix("CHECK:"))
                            .map_or(
                                if matches!(finished.ending, background::Ending::Stopped) {
                                    "stopped, the work is done"
                                } else {
                                    "ended without a verdict"
                                },
                                str::trim,
                            );
                        lines.push(
                            view.paint(MUTED, &format!("  ⎿ check · {}", bounded(verdict, 200))),
                        );
                    } else if finished.post.parent.is_some() {
                        background.reports.push(finished);
                    } else if finished.post.reply_to_user {
                        // Said to the person, so shown to them as the member's own words.
                        if matches!(finished.ending, background::Ending::Finished)
                            && !finished.result.is_empty()
                        {
                            for text in finished.result.lines() {
                                lines.push(format!("  {text}"));
                            }
                            background
                                .answered
                                .push((finished.name.clone(), finished.result.clone()));
                        }
                    } else {
                        results.push(finished);
                    }
                }
                if background.is_empty() {
                    lines.push(format!(
                        "{} {}",
                        view.paint(BRAND, "●"),
                        view.paint(BOLD, &format!("{} finished", agents(background.group)))
                    ));
                    background.group = 0;
                }
            }
        }
    }
    sync_pane(view, background, results);
    lines
}

/// The launch block for helpers that started together, as one transcript item.
fn launch_line(view: &View, started: Vec<(String, String)>) -> String {
    let heading = format!("{} launched", team_members_label(started.len()));
    view.launch_block(&heading, started)
        .trim_end_matches('\n')
        .to_owned()
}

/// The helpers as the host's pane lists them — the ones at work, and the ones that have
/// finished and whose report still waits to go back to the lead, listed `idle` until it does
/// — and whether the pane is only watching them. The turn's own seats are left alone.
/// Whether the work of this turn has a ticket: a step of the lead's plan that moved since the
/// turn began, the lead's own checklist, or a helper it gave the work to.
fn ticketed(
    no_checklist: bool,
    plan: Option<&manager::Plan>,
    helpers: &background::Background,
    since: i64,
) -> bool {
    !no_checklist
        || helpers
            .helpers
            .iter()
            .any(|helper| helper.title != crate::activity::board::LOOKING)
        || plan.is_some_and(|plan| (0..plan.plan.len()).any(|step| plan.at_of(step) >= since))
}

fn sync_pane(
    view: &mut View,
    background: &background::Background<'_>,
    results: &[background::Finished],
) {
    view.helpers = background.len();
    let listed = |name: &str| {
        background.helpers.iter().any(|h| h.name == name) || results.iter().any(|f| f.name == name)
    };
    view.pane
        .report
        .subagents
        .retain(|seat| seat.of_turn || listed(&seat.id));
    let route = |route: Option<&str>| {
        route
            .and_then(|route| route.split_once(" · "))
            .map(|(a, m)| (Some(a.to_owned()), Some(m.to_owned())))
            .unwrap_or_default()
    };
    // A finished helper first, so a live one of the same name is the row the host keeps.
    for finished in results {
        let (agent, model) = route(finished.route.as_deref());
        view.pane.seat(crate::pane::Seat {
            id: finished.name.clone(),
            state: crate::pane::SeatState::Idle,
            started_at: finished.started_at,
            agent_type: agent,
            model,
            description: Some(finished.title.clone()),
            of_turn: false,
        });
        view.pane
            .seat_state(&finished.name, crate::pane::SeatState::Idle);
    }
    for helper in &background.helpers {
        let (agent, model) = route(helper.route.as_deref());
        view.pane.seat(crate::pane::Seat {
            id: helper.name.clone(),
            state: crate::pane::SeatState::Working,
            started_at: helper.started_at,
            agent_type: agent,
            model,
            description: Some(helper.title.clone()),
            of_turn: false,
        });
        // A live helper is never idle: that was a finished one of the same name.
        if view
            .pane
            .report
            .subagents
            .iter()
            .any(|s| s.id == helper.name && s.state == crate::pane::SeatState::Idle)
        {
            view.pane
                .seat_state(&helper.name, crate::pane::SeatState::Working);
        }
    }
    let report = &mut view.pane.report;
    match (report.state, background.is_empty()) {
        (crate::pane::State::Done, false) => {
            report.state = crate::pane::State::Working;
            report.working_mode = Some("monitoring");
        }
        (crate::pane::State::Working, true) if report.working_mode.is_some() => {
            report.state = crate::pane::State::Done;
            report.working_mode = None;
        }
        _ => {}
    }
    view.report();
}

/// `1 team member`, `2 team members`.
fn team_members_label(count: usize) -> String {
    if count == 1 {
        "1 team member".into()
    } else {
        format!("{count} team members")
    }
}

/// The next event from any seat running beside the lead.
async fn next_aside(
    seats: &mut [(&'static str, mpsc::UnboundedReceiver<ExecutionEvent>)],
) -> Option<(&'static str, ExecutionEvent)> {
    // A seat that has finished stays closed for good. Returning on it would hide every seat
    // after it until the lead is done, so it is skipped, and only all closed ends the stream.
    std::future::poll_fn(|cx| {
        let mut open = false;
        for (name, receiver) in seats.iter_mut() {
            match receiver.poll_recv(cx) {
                std::task::Poll::Ready(Some(event)) => {
                    return std::task::Poll::Ready(Some((*name, event)));
                }
                std::task::Poll::Ready(None) => {}
                std::task::Poll::Pending => open = true,
            }
        }
        if open {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(None)
        }
    })
    .await
}

fn is_brain_check(recorded: Option<&Recorded>) -> bool {
    recorded.is_some_and(|r| {
        r.turn
            .as_deref()
            .is_some_and(|turn| crate::brain::checks::is_turn(&r.store(), turn))
    })
}

/// The built-in check always reads. Other routines inherit the resident's reach.
fn routine_reach(recorded: Option<&Recorded>, config: &Config) -> String {
    if is_brain_check(recorded) {
        return "read".into();
    }
    recorded
        .and_then(|r| Some((r, r.thread.clone()?)))
        .map(|(r, thread)| r.store().reach_of(&thread, &config.residents.access))
        .unwrap_or_else(|| config.residents.access.clone())
}

/// What the lead is told about the seats beside it.
fn alongside(lead: &str, beside: &[Role], unattended: bool) -> String {
    let who: Vec<String> = beside
        .iter()
        .map(|role| format!("`{}` — {}", role.name, role.brief))
        .collect();
    let (count, plural) = (beside.len(), if beside.len() == 1 { "" } else { "s" });
    if unattended {
        // A routine's team is the conversation's team with one change: nobody is at the keyboard, so
        // nobody writes. Roles and helpers work as they always do.
        return format!(
            "{count} other agent{plural} {} working beside you on this, right now:\n{}\n\n\
             Nobody is at the keyboard for this turn, so the seats beside you read and change nothing. Divide the looking between you with \
             the mailbox tools: send_message (to one name, or to \"all\") and read_messages, \
             which waits for a reply only if you pass wait_seconds. They are waiting on you, so \
             say early who looks at what. You are `{lead}` to them and you own the report; \
             send_message to \"all\" when it is written, or they will wait for nothing. The \
             report is your reply: what each found and what you concluded.\n\n{LANGUAGE}",
            if count == 1 { "is" } else { "are" },
            who.join("\n")
        );
    }
    format!(
        "{count} other agent{plural} {} working beside you on this, right now, in this same \
         working tree:\n{}\n\nThese peers are already running and read-only. As `{lead}` you own every change. \
         Give each seat one concrete assignment immediately via send_message. Keep implementing \
         while they inspect. Use read_messages(wait_seconds=30) if their reports have not already \
         arrived. Integrate the findings and run the checks. Tell all when done. Report changes, \
         checks and any gaps. If you cannot continue implementation before any edits and a new \
         lead could finish it, end with a line OROCHI_HANDOFF. Never use that signal for requests \
         needing permission, sign-in, a user decision or a safety refusal.\n\n{LANGUAGE}",
        if count == 1 { "is" } else { "are" },
        who.join("\n")
    )
}

/// The prompt for a seat beside the lead: same task, same tree, no way to change it.
fn beside_seat(
    lead: &str,
    role: &Role,
    seats: &[Role],
    text: &str,
    unattended: bool,
    short_review: bool,
) -> String {
    let others: Vec<String> = seats
        .iter()
        .filter(|seat| seat.name != role.name)
        .map(|seat| format!("`{}`", seat.name))
        .collect();
    let who_writes = if unattended {
        "Nobody is at the keyboard for this turn, so nobody changes anything, `{lead}` included"
    } else {
        "`{lead}` is the only one that may change anything"
    }
    .replace("{lead}", lead);
    let follow_up = if short_review {
        "Do one brief inspection, report any concrete risks or constraints to the lead, then end your turn. Leave integration and shared checks to the lead."
    } else {
        "If the lead asked for one report or asked you to finish after sending it, end immediately after delivery. Otherwise call read_messages with wait_seconds 30. An empty read is not the end. End when the lead says it is done or two full waits pass without a message. Never repeat a report just because it has not been acknowledged."
    };
    format!(
        "You are `{name}`, one of {total} agents working on this at the same time, in one \
         repository. {brief}\n\nThe others are running right now: {others}. `{lead}` leads. \
         {who_writes}; you cannot, every write tool is refused for \
         this session, deliberately. Never start another agent or another Orochi yourself — the \
         others are already there.\n\nWhat the user asked:\n{text}\n\nRead what you need, then \
         send_message with what you have — to `{lead}`, to another seat by name, or to \"all\" \
         when everyone should hear it. Short and concrete, no preamble, and answer what others \
         send you rather than repeating yourself. {follow_up}\n\n{LANGUAGE}",
        name = role.name,
        total = seats.len(),
        brief = role.brief,
        others = others.join(", ")
    )
}

/// The second seat speaks to the user through the messages it sends, which the feed shows as
/// chat; only where it is running, and what stopped it, belong in the transcript.
fn aside(event: ExecutionEvent, screen: &mut Screen<'_>, name: &str) {
    match event {
        // Only once the lead has ended: nobody is left to be asked, so the call is refused.
        ExecutionEvent::Permission(_, answer) => {
            let _ = answer.send(None);
        }
        ExecutionEvent::Progress(Progress::Route {
            agent,
            provider,
            model,
            reasoning,
            ..
        }) => {
            let route = screen
                .view
                .route(&agent, Some(provider), &model, reasoning.as_deref());
            screen.view.pane.seat(crate::pane::Seat {
                id: name.to_owned(),
                state: crate::pane::SeatState::Working,
                started_at: crate::pane::now_millis(),
                agent_type: Some(agent.clone()),
                model: Some(model.clone()),
                description: None,
                of_turn: true,
            });
            screen.view.report();
            screen.aside(name, &route);
        }
        ExecutionEvent::Progress(Progress::Unavailable { agent, error }) => {
            let text = screen
                .view
                .paint(WARN, &format!("· {agent} unavailable: {error}"));
            screen.aside(name, &text);
        }
        _ => {}
    }
}

fn handle(
    event: ExecutionEvent,
    screen: &mut Screen<'_>,
    reply: &mut String,
    pending: &mut Option<Pending>,
    withhold: &mut Withhold,
) {
    match event {
        ExecutionEvent::Text(text, _) => {
            if reply.len() < AGENT_CHARS * 4 {
                reply.push_str(&text);
            }
            let shown = withhold.feed(&text);
            if !shown.is_empty() {
                screen.text(&shown);
            }
        }
        ExecutionEvent::Permission(request, answer) => {
            // The agent asked the person something: asked whatever the approval mode is,
            // since no mode can know the answer, and skipped where there is nobody to ask.
            if let Some(choices) = crate::acp::question_choices(&request) {
                if !screen.view.term.tty || choices.is_empty() {
                    let _ = answer.send(None);
                    return;
                }
                screen.ask_question(&request["toolCall"], &choices, 0);
                *pending = Some(Pending {
                    answer,
                    allow: String::new(),
                    selected: 0,
                    title: request["toolCall"]["title"]
                        .as_str()
                        .unwrap_or("Question")
                        .to_owned(),
                    call: request["toolCall"].clone(),
                    question: Some(choices),
                });
                return;
            }
            let Some(allow) = allow_once_option(&request) else {
                let _ = answer.send(None);
                return;
            };
            match screen.view.permission {
                PermissionMode::Allow => {
                    screen.result(MUTED, "Allowed (approval: auto)");
                    let _ = answer.send(Some(allow));
                }
                PermissionMode::Deny => {
                    screen.denied = true;
                    screen.result(WARN, "Denied (approval: never)");
                    let _ = answer.send(None);
                }
                PermissionMode::Ask if !screen.view.term.tty => {
                    screen.denied = true;
                    screen.result(
                        ERR,
                        "Permission requested without a terminal; use --permission allow or deny",
                    );
                    let _ = answer.send(None);
                }
                PermissionMode::Ask => {
                    screen.ask_permission(&request["toolCall"], 0);
                    *pending = Some(Pending {
                        answer,
                        allow,
                        selected: 0,
                        title: request["toolCall"]["title"]
                            .as_str()
                            .unwrap_or("Tool call")
                            .to_owned(),
                        call: request["toolCall"].clone(),
                        question: None,
                    });
                }
            }
        }
        ExecutionEvent::Finished => {
            let held = withhold.finish();
            if !held.is_empty() {
                screen.text(&held);
            }
            screen.end_text();
        }
        ExecutionEvent::Progress(progress) => {
            // Each agent's public answer is shown as it arrives. Only the
            // one that finished is a completed answer for future messages.
            if matches!(progress, Progress::Route { .. }) {
                reply.clear();
            }
            screen.progress(progress);
        }
    }
}

/// What the user chose once a design divided the work.
enum Proceed {
    Team(Plan),
    Alone,
    Keep,
}

/// A design step's trailing division of the work, `{"parts": …}`, optionally fenced.
#[derive(serde::Deserialize)]
struct Division {
    parts: Value,
}

/// The design's reply without its division of the work, and the parts it proposed.
fn divided(reply: &str) -> (String, Option<Vec<Part>>) {
    let parts = crate::context::trailing_json::<Division>(reply)
        .and_then(|division| serde_json::from_value(division.parts).ok());
    let mut withhold = Withhold::new(true);
    let mut said = withhold.feed(reply);
    said.push_str(&withhold.finish());
    (said.trim_end().to_owned(), parts)
}

/// Keeps a design step's trailing `{"parts": …}` object (and any fence around it) out of the
/// transcript while it streams. Text that only looked like its start is shown as soon as that
/// is clear, and an object that turns out not to end the reply is shown at the end, so nothing
/// but the division itself is ever held back.
struct Withhold {
    active: bool,
    /// Unshown text; it always begins at the start of a line.
    held: String,
    /// The last text shown ended mid-line, so what follows cannot start the object.
    mid_line: bool,
    hiding: bool,
}
impl Withhold {
    const OPENING: &str = "{\"parts\"";
    fn new(active: bool) -> Self {
        Self {
            active,
            held: String::new(),
            mid_line: false,
            hiding: false,
        }
    }
    fn feed(&mut self, text: &str) -> String {
        if !self.active {
            return text.to_owned();
        }
        let mut shown = String::new();
        let mut text = text;
        if self.mid_line && !self.hiding {
            match text.find('\n') {
                Some(end) => {
                    shown.push_str(&text[..=end]);
                    text = &text[end + 1..];
                    self.mid_line = false;
                }
                None => return text.to_owned(),
            }
        }
        self.held.push_str(text);
        while !self.hiding {
            match self.probe() {
                Some(true) => self.hiding = true,
                // Could still become the object: wait for more.
                None => break,
                Some(false) => match self.held.find('\n') {
                    Some(end) => shown.extend(self.held.drain(..=end)),
                    None => {
                        shown.push_str(&std::mem::take(&mut self.held));
                        self.mid_line = !shown.is_empty();
                        break;
                    }
                },
            }
        }
        shown
    }
    /// Whether the held text opens the object (`Some(true)`), cannot (`Some(false)`), or may
    /// yet (`None`). Fence lines are looked through; models often wrap the object in ```json.
    fn probe(&self) -> Option<bool> {
        let mut compact = String::new();
        for line in self.held.split_inclusive('\n') {
            let trimmed = line.trim();
            let complete = line.ends_with('\n');
            if trimmed.starts_with("```")
                || !complete && !trimmed.is_empty() && "```".starts_with(trimmed)
            {
                continue;
            }
            compact.extend(trimmed.chars().filter(|c| !c.is_whitespace()));
            if compact.len() >= Self::OPENING.len() {
                break;
            }
        }
        if compact.starts_with(Self::OPENING) {
            Some(true)
        } else if Self::OPENING.starts_with(&compact) {
            None
        } else {
            Some(false)
        }
    }
    /// Whatever is still held once the reply is complete: nothing if it was the division.
    fn finish(&mut self) -> String {
        let held = std::mem::take(&mut self.held);
        let division = self.hiding && crate::context::trailing_json::<Division>(&held).is_some();
        self.hiding = false;
        self.mid_line = false;
        if division { String::new() } else { held }
    }
}

/// Answers the permission panel: arrows move, 1/2/3 and y/a/n choose, Esc is No.
fn answer(key: Key, slot: &mut Option<Pending>, screen: &mut Screen<'_>) {
    let dialog = slot.as_mut().expect("pending permission");
    if let Some(choices) = dialog.question.clone() {
        // The answers, then Skip: arrows move, a digit or Enter chooses, Esc skips.
        let rows = choices.len() + 1;
        let choice = match key {
            Key::Up => {
                dialog.selected = (dialog.selected + rows - 1) % rows;
                None
            }
            Key::Down => {
                dialog.selected = (dialog.selected + 1) % rows;
                None
            }
            Key::Enter => Some(dialog.selected),
            Key::Char(c @ '1'..='9') if (c as usize - '1' as usize) < rows => {
                Some(c as usize - '1' as usize)
            }
            Key::Escape | Key::Interrupt => Some(choices.len()),
            _ => None,
        };
        let Some(choice) = choice else {
            let (selected, call) = (dialog.selected, dialog.call.clone());
            screen.ask_question(&call, &choices, selected);
            return;
        };
        let dialog = slot.take().expect("pending question");
        screen.view.term.overlay = None;
        screen.view.pane.report.state = crate::pane::State::Working;
        screen.view.pane.report.interactive_prompt = None;
        screen.view.report();
        let picked = choices.get(choice);
        let limit = screen.view.width().saturating_sub(30);
        let line = format!(
            "{} {} {} {}",
            screen
                .view
                .paint(if picked.is_some() { OK } else { MUTED }, "⏺"),
            screen.view.paint(BOLD, &fit(&dialog.title, limit)),
            screen.view.paint(MUTED, "→"),
            match picked {
                Some((_, label)) => screen.view.paint(OK, &fit(label, 28)),
                None => screen.view.paint(MUTED, "skipped"),
            }
        );
        screen.begin();
        screen.view.line(&line);
        let _ = dialog.answer.send(picked.map(|(id, _)| id.clone()));
        return;
    }
    let choice = match key {
        Key::Up => {
            dialog.selected = (dialog.selected + CHOICES.len() - 1) % CHOICES.len();
            None
        }
        Key::Down => {
            dialog.selected = (dialog.selected + 1) % CHOICES.len();
            None
        }
        Key::Enter => Some(dialog.selected),
        Key::Char('1' | 'y' | 'Y') => Some(0),
        Key::Char('2' | 'a' | 'A') => Some(1),
        Key::Char('3' | 'n' | 'N') => Some(NO),
        Key::Escape | Key::Interrupt => Some(NO),
        _ => None,
    };
    let Some(choice) = choice else {
        let (selected, call) = (dialog.selected, dialog.call.clone());
        screen.ask_permission(&call, selected);
        return;
    };
    let dialog = slot.take().expect("pending permission");
    // Answered: the input area comes back and one line records the decision.
    screen.view.term.overlay = None;
    screen.view.pane.report.state = crate::pane::State::Working;
    screen.view.pane.report.interactive_prompt = None;
    screen.view.report();
    let (code, answer) = match choice {
        0 => (OK, "allowed once"),
        1 => (OK, "allowed · approval is now auto"),
        _ => (WARN, "denied"),
    };
    match choice {
        // No without a word stops the turn, as in Claude Code: an agent told only "no" would
        // otherwise go looking for another way to do the same thing.
        NO => {
            screen.denied = true;
            screen.phase = "Stopping".into();
            raise_interrupt();
        }
        1 => screen.view.permission = PermissionMode::Allow,
        _ => {}
    }
    let limit = screen.view.width().saturating_sub(30);
    let line = format!(
        "{} {} {} {}",
        screen.view.paint(code, "⏺"),
        screen.view.paint(BOLD, &fit(&dialog.title, limit)),
        screen.view.paint(MUTED, "→"),
        screen.view.paint(code, answer)
    );
    screen.begin();
    screen.view.line(&line);
    let _ = dialog.answer.send((choice != NO).then_some(dialog.allow));
}

#[derive(Default)]
struct Conversation {
    current: Option<Continuation>,
    resume: Option<String>,
    /// How many seats the last turn had, and whether they were only talking. The seats end
    /// with the turn, so a follow-up has to seat them again or it is talking to nobody.
    panel: Option<(usize, bool)>,
    development_team: Option<usize>,
    /// Something the next turn should know, such as what another agent just did.
    pending: Option<String>,
    /// Kept in memory only, for agents without `session/load` and for `/reroute`.
    turns: VecDeque<(String, String)>,
}
impl Conversation {
    fn remember(&mut self, user: &str, agent: &str) {
        self.turns
            .push_back((bounded(user, USER_CHARS), bounded(agent, AGENT_CHARS)));
        while self.turns.len() > 1
            && self
                .turns
                .iter()
                .map(|(u, a)| u.len() + a.len())
                .sum::<usize>()
                > TRANSCRIPT_BYTES
        {
            self.turns.pop_front();
        }
    }
    fn transcript(&self) -> String {
        self.turns
            .iter()
            .map(|(user, agent)| format!("User: {user}\nAgent: {agent}\n"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// One meaning per color: brand (logo, prompt, spinner), agent replies, success, failure,
// attention, and grey for secondary information.
const BRAND: &str = "38;5;204";
const AGENT: &str = "38;5;75";
const OK: &str = "38;5;78";
const ERR: &str = "38;5;203";
const WARN: &str = "38;5;221";
const MUTED: &str = "38;5;245";
const CODE: &str = "38;5;180";
const BOLD: &str = "1";

fn provider_color(provider: Provider) -> String {
    match crate::harness::known().color(provider) {
        Some(color) => format!("38;5;{color}"),
        // A provider no descriptor gives a colour still deserves its own, and the same one
        // every time: taken from its name, kept clear of the bundled ones and of the greys.
        None => {
            const OTHERS: [&str; 6] = [
                "38;5;114", "38;5;140", "38;5;173", "38;5;38", "38;5;168", "38;5;107",
            ];
            OTHERS[provider.as_str().bytes().map(usize::from).sum::<usize>() % OTHERS.len()]
                .to_owned()
        }
    }
}

fn confirm_label(permission: PermissionMode) -> &'static str {
    match permission {
        PermissionMode::Ask => "ask",
        PermissionMode::Allow => "auto",
        PermissionMode::Deny => "never",
    }
}

fn home(path: &Path) -> String {
    let text = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && text.starts_with(&home) => {
            format!("~{}", &text[home.len()..])
        }
        _ => text,
    }
}

fn ago(time: i64) -> String {
    match now().saturating_sub(time) {
        ..60 => "just now".into(),
        s @ 60..3600 => format!("{}m ago", s / 60),
        s @ 3600..86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

/// Session-wide terminal state: colors, the pinned input and what was already shown.
struct View {
    term: Term,
    permission: PermissionMode,
    last_route: Option<String>,
    warned: BTreeSet<String>,
    /// What the terminal's host is told this pane is doing (`pane.rs`).
    pane: crate::pane::Reporter,
    /// Helpers working in the background, for the status row.
    helpers: usize,
}
impl View {
    fn new(tty: bool) -> Self {
        let color = tty
            && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && std::env::var("TERM").map_or(true, |t| t != "dumb");
        let marker = if color {
            format!("\x1b[1;{BRAND}m{PROMPT}\x1b[0m")
        } else {
            PROMPT.to_owned()
        };
        Self {
            term: Term::start(tty, color, marker),
            permission: PermissionMode::Ask,
            last_route: None,
            warned: BTreeSet::new(),
            pane: crate::pane::Reporter::new(tty),
            helpers: 0,
        }
    }
    /// Tells the host what changed, if anything did and it may be said now.
    fn report(&mut self) {
        if let Some(sequence) = self.pane.update() {
            self.term.signal(&sequence);
        }
    }
    /// The console asks the user something of its own: the pane is waiting on them.
    fn asking(&mut self, heading: &[String]) -> crate::pane::State {
        let before = self.pane.report.state;
        self.pane.report.state = crate::pane::State::Waiting;
        let text: Vec<String> = heading
            .iter()
            .map(|row| unpainted(row).trim().to_owned())
            .filter(|row| !row.is_empty())
            .collect();
        self.pane.report.interactive_prompt = Some(text.join("\n"));
        self.report();
        before
    }
    fn asked(&mut self, before: crate::pane::State) {
        self.pane.report.state = before;
        self.pane.report.interactive_prompt = None;
        self.report();
    }
    fn report_due(&mut self) {
        if let Some(sequence) = self.pane.due() {
            self.term.signal(&sequence);
        }
    }
    fn paint(&self, code: &str, text: &str) -> String {
        if self.term.color && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
    fn width(&self) -> usize {
        self.term.columns()
    }
    /// One transcript line (notes, results, headers) above the pinned input.
    fn line(&mut self, text: &str) {
        self.term.note(&format!("{text}\n"));
    }
    fn rows(&mut self, rows: Vec<String>) {
        for row in rows {
            self.line(&row);
        }
        self.line("");
    }
    fn note(&mut self, text: &str) {
        self.result(MUTED, text);
    }
    /// A block announcing seats that start now: a heading, then one `name (title)` per seat,
    /// in the shape Claude Code gives its team members.
    fn launched(&mut self, heading: &str, seats: Vec<(String, String)>) {
        let block = self.launch_block(heading, seats);
        self.term.note(&block);
    }
    fn launch_block(&self, heading: &str, seats: Vec<(String, String)>) -> String {
        let mut rows = vec![format!(
            "{} {}",
            self.paint(BRAND, "●"),
            self.paint(BOLD, heading)
        )];
        let count = seats.len();
        let limit = self.width().saturating_sub(8).max(20);
        for (index, (name, title)) in seats.into_iter().enumerate() {
            let branch = if index + 1 == count { "└" } else { "├" };
            let label = if title.is_empty() {
                self.paint(&peer_color(&name), &name)
            } else {
                format!(
                    "{} {}",
                    self.paint(&peer_color(&name), &name),
                    self.paint(MUTED, &fit(&format!("({title})"), limit))
                )
            };
            rows.push(format!("   {} {label}", self.paint(MUTED, branch)));
        }
        rows.join("\n") + "\n"
    }
    /// `⎿ text`, wrapped rather than cut so an error stays readable.
    fn result(&mut self, code: &str, text: &str) {
        let limit = self.width().saturating_sub(6).max(20);
        let mut rest = text.replace('\n', " ");
        let mut lead = "⎿ ";
        for _ in 0..6 {
            if rest.is_empty() {
                return;
            }
            let row = if visible_width(&rest) > limit {
                wrap(&mut rest, limit)
            } else {
                std::mem::take(&mut rest)
            };
            let row = self.paint(code, &format!("{lead}{row}"));
            self.line(&format!("  {row}"));
            lead = "  ";
        }
        if !rest.is_empty() {
            let row = self.paint(MUTED, "  …");
            self.line(&format!("  {row}"));
        }
    }
    /// Echoes a submitted message into the transcript, since the input line is reused.
    fn sent(&mut self, text: &str, attachments: &[Attachment]) {
        let limit = self.width().saturating_sub(4).max(20);
        for (index, line) in text.lines().enumerate() {
            let marker = if index == 0 { PROMPT } else { "  " };
            let line = format!("{marker}{}", fit(line, limit));
            let line = self.paint(BOLD, &line);
            self.line(&line);
        }
        for attachment in attachments {
            let text = format!(
                "  ⎿ {} {} ({})",
                attachment.tag,
                attachment.name,
                term::size(attachment.bytes)
            );
            let line = self.paint(MUTED, &text);
            self.line(&line);
        }
    }
    /// A `/team` step header, so it is clear which agent is about to work.
    fn phase(&mut self, name: &str, step: usize, total: usize) {
        self.line("");
        let line = format!(
            "{} {} {}",
            self.paint(BRAND, "⏵"),
            self.paint(BOLD, name),
            self.paint(MUTED, &format!("step {step}/{total}"))
        );
        self.line(&line);
    }
    fn handed(&self, text: &str) -> String {
        let limit = self.width().saturating_sub(16).max(20);
        self.paint(
            MUTED,
            &format!("↳ sent to the running turn: {}", fit(text, limit)),
        )
    }
    fn queued(&self, text: &str, position: usize) -> String {
        let limit = self.width().saturating_sub(16).max(20);
        let text = format!("⏸ queued ({position}): {}", fit(text, limit));
        self.paint(MUTED, &text)
    }
    fn route(
        &self,
        agent: &str,
        provider: Option<Provider>,
        model: &str,
        reasoning: Option<&str>,
    ) -> String {
        let agent = match provider {
            Some(provider) => self.paint(&format!("1;{}", provider_color(provider)), agent),
            None => self.paint(BOLD, agent),
        };
        let rest = match reasoning {
            Some(level) => format!(" · {model} · {level}"),
            None => format!(" · {model}"),
        };
        format!("{agent}{}", self.paint(MUTED, &rest))
    }

    fn welcome(&mut self, config: &Config, data: &Path, root: &Path, feed: &Option<Feed>) {
        let compact = self.term.tty && self.term.rows() < 27;
        let mut out = String::new();
        let agents: Vec<_> = config
            .agents
            .iter()
            .filter(|a| a.enabled && !a.routing_only)
            .filter(|a| {
                matches!(
                    crate::discovery::inspect(a, &config.discovery, data).status,
                    "ready" | "adapter_required"
                )
            })
            .map(|a| self.paint(&format!("1;{}", provider_color(a.provider)), &a.id))
            .collect();
        let ready = if agents.is_empty() {
            self.paint(WARN, "No agent is ready · run `orochi status`")
        } else {
            self.paint(OK, "All set up!")
        };
        out.push_str(&format!(
            "  {} {}\n",
            self.paint(BOLD, &format!("Orochi v{} ·", env!("CARGO_PKG_VERSION"))),
            ready
        ));
        let mut facts = vec![self.paint(MUTED, &fit(&home(root), self.width().saturating_sub(40)))];
        if !agents.is_empty() {
            facts.push(format!(
                "{} {}",
                self.paint(MUTED, "agents"),
                agents.join(", ")
            ));
        }
        out.push_str(&format!("  {}\n", facts.join(&self.paint(MUTED, " · "))));
        if let Some(feed) = feed {
            let others: Vec<_> = feed
                .peers
                .values()
                .map(|p| self.peer(&p.name, &feed.mine, true))
                .collect();
            let mut line = format!(
                "{} {}",
                self.paint(MUTED, "mailbox"),
                self.paint(
                    &format!("1;{BRAND}"),
                    &crate::mailbox::name_prefix().unwrap_or_else(|| "-".into())
                )
            );
            if !others.is_empty() {
                line.push_str(&format!(
                    " {} {}",
                    self.paint(MUTED, "· with"),
                    others.join(", ")
                ));
            }
            out.push_str(&format!("  {line}\n"));
        }
        if !compact {
            out.push('\n');
        }
        out.push_str(&format!(
            "  {}\n",
            self.paint(&format!("1;{BRAND}"), "What would you like to work on?")
        ));
        if compact {
            out.push_str(&format!(
                "  {}\n",
                self.paint(
                    MUTED,
                    &fit(
                        "/ commands · @ files · Shift-Tab approvals",
                        self.width().saturating_sub(4)
                    )
                )
            ));
        } else {
            for (index, line) in [
                "Ask questions, edit files, or run commands.",
                "Orochi picks the agent; follow-ups stay in its session.",
                "Type / for commands, @ to attach a file, Shift-Tab for approval mode.",
            ]
            .iter()
            .enumerate()
            {
                out.push_str(&format!(
                    "  {} {}\n",
                    self.paint(MUTED, &format!("{}.", index + 1)),
                    fit(line, self.width().saturating_sub(5))
                ));
            }
        }
        out.push('\n');
        // Account for wrapped session details as well as the pinned input/status and
        // the trailing newline, so the serpent's heads stay on screen at startup.
        let footer_lines: usize = out
            .lines()
            .map(|line| visible_width(line).max(1).div_ceil(self.width().max(1)))
            .sum();
        let banner_lines = if self.term.tty {
            self.term.rows().saturating_sub(footer_lines + 3)
        } else {
            usize::MAX
        };
        out.insert_str(
            0,
            &banner::render(self.width(), banner_lines, self.term.color),
        );
        self.term.note(&out);
    }

    fn help(&mut self) {
        let mut rows = vec![self.paint(BOLD, "  Commands")];
        for c in &COMMANDS {
            let mut name = format!("/{} {}", c.name, c.usage);
            for alias in c.aliases {
                name.push_str(&format!(" /{alias}"));
            }
            rows.push(format!(
                "    {}  {}",
                self.paint(BRAND, &format!("{name:<30}")),
                self.paint(MUTED, c.about)
            ));
        }
        rows.push(String::new());
        rows.push(self.paint(BOLD, "  Shortcuts"));
        for (key, about) in SHORTCUTS {
            rows.push(format!(
                "    {}  {}",
                self.paint(BRAND, &format!("{key:<30}")),
                self.paint(MUTED, about)
            ));
        }
        self.rows(rows);
    }

    fn confirm_help(&self, current: PermissionMode) -> Vec<String> {
        let mut rows = vec![format!(
            "  {:<13}{}",
            "Approval",
            self.paint(BOLD, confirm_label(current))
        )];
        for (mode, about) in [
            (
                "auto",
                "Answer every request with a one-time allow (the default)",
            ),
            ("ask", "Ask you before each tool the agent wants to run"),
            ("never", "Deny every request"),
        ] {
            rows.push(format!(
                "    {}  {}",
                self.paint(BRAND, &format!("/confirm {mode:<8}")),
                self.paint(MUTED, about)
            ));
        }
        rows
    }

    fn session_status(&self, conversation: &Conversation, root: &Path) -> Vec<String> {
        let row = |label: &str, value: &str| {
            format!(
                "  {label:<13}{}",
                self.paint(MUTED, &fit(value, self.width().saturating_sub(15)))
            )
        };
        let mut rows = vec![row("Directory", &home(root))];
        match &conversation.current {
            Some(current) => {
                let session = &current.session;
                rows.push(format!(
                    "  {:<13}{}",
                    "Agent",
                    self.route(
                        &session.agent,
                        None,
                        &session.model,
                        session.reasoning.as_deref()
                    )
                ));
                rows.push(row("Session", &session.session_id));
                rows.push(row(
                    "Continues",
                    if current.loadable {
                        "by reloading the agent session"
                    } else {
                        "by sending earlier messages as context"
                    },
                ));
            }
            None => rows.push(row(
                "Agent",
                match &conversation.resume {
                    Some(_) => "the next message continues the recorded session",
                    None => "chosen when you send the next message",
                },
            )),
        }
        rows.push(row(
            "Context",
            &format!(
                "{} earlier exchange(s) kept in memory",
                conversation.turns.len()
            ),
        ));
        rows.push(row("Approval", confirm_label(self.permission)));
        rows
    }

    fn session_rows(&self, sessions: &[crate::types::SessionRecord]) -> Vec<String> {
        if sessions.is_empty() {
            return vec![self.paint(MUTED, "  ⎿ No conversations recorded in this directory yet")];
        }
        let mut rows = Vec::new();
        for (index, s) in sessions.iter().enumerate() {
            let (code, outcome) = match s.outcome {
                Outcome::Success => (OK, "checks passed"),
                Outcome::PartialSuccess => (MUTED, "unverified"),
                Outcome::Failure => (ERR, "failed"),
                Outcome::Cancelled => (WARN, "interrupted"),
            };
            rows.push(format!(
                "  {} {}  {}  {}",
                self.paint(BRAND, &format!("{:>2}.", index + 1)),
                self.route(&s.agent, None, &s.model, s.reasoning.as_deref()),
                self.paint(MUTED, &ago(s.updated_at)),
                self.paint(code, outcome)
            ));
            rows.push(format!("      {}", self.paint(MUTED, &s.session_id)));
        }
        rows.push(self.paint(MUTED, "  ⎿ /resume <n> continues one of these"));
        rows
    }
}

#[derive(Default, Clone)]
struct ToolState {
    title: Option<String>,
    kind: Option<String>,
    detail: Option<String>,
    output: Option<String>,
    diffs: Vec<FileDiff>,
    shown: bool,
    done: bool,
    /// The call this one runs inside, where the agent's CLI runs an agent of its own.
    parent: Option<String>,
    /// How many calls ran inside this one: the Task's row says so when it ends.
    children: usize,
    /// Listed under the pane as an agent in its own right while it runs.
    subagent: bool,
}

#[derive(Default, Clone, Copy)]
struct Inline {
    bold: bool,
    code: bool,
}

#[derive(PartialEq)]
enum Live {
    Nothing,
    /// Part of a line of agent text, not yet styled.
    Text,
    /// A running tool's row, directly above the cursor, updated in place when it finishes.
    Tool(String),
}

/// One turn's transcript. Agent text goes to stdout; everything else to stderr.
struct Screen<'v> {
    view: &'v mut View,
    started: Instant,
    phase: String,
    frame: usize,
    printed: bool,
    live: Live,
    denied: bool,
    failures: usize,
    /// The last attempt passed real checks.
    verified: bool,
    /// What real checks said of the last attempt they judged.
    judged: Option<bool>,
    /// The turn read text nobody in this place wrote (a fetch, a search, a browser).
    outside: bool,
    /// The agent gave work to a sub-agent of its own CLI, which Orochi knows only as a tool call.
    delegated: bool,
    /// The calls of this turn that changed something, and the commands it ran.
    changed: BTreeSet<String>,
    ran: BTreeSet<String>,
    // Agent text streams raw, then each finished row is redrawn with markdown styling.
    in_text: bool,
    first_row: bool,
    partial: String,
    shown: usize,
    continued: bool,
    fence: bool,
    inline: Inline,
    raw_open: bool,
    thought: String,
    tools: BTreeMap<String, ToolState>,
    order: Vec<String>,
    plan: Vec<(String, String)>,
    /// Lines waiting for the row the agent is writing to end.
    postponed: Vec<String>,
    usage: Usage,
    route: Option<String>,
    /// Reads, searches and fetches in a row, drawn as one line while it is the last printed.
    fold: Option<Fold>,
}

/// Consecutive lookups, counted into one line: `Read 3 files, searched for 1 pattern`.
#[derive(Default)]
struct Fold {
    reads: usize,
    searches: usize,
    fetches: usize,
    /// The one lookup, while there is only one: its own heading says more than a count.
    only: Option<ToolState>,
    /// `Term::writes` right after the line was drawn.
    at: u64,
}
impl Fold {
    fn count(&mut self, state: &ToolState) {
        match state.kind.as_deref() {
            Some("search") => self.searches += 1,
            Some("fetch") => self.fetches += 1,
            _ => self.reads += 1,
        }
        self.only = (self.reads + self.searches + self.fetches == 1).then(|| state.clone());
    }
    fn summary(&self) -> String {
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = vec![];
        if self.searches > 0 {
            parts.push(format!(
                "searched for {}",
                plural(self.searches, "pattern", "patterns")
            ));
        }
        if self.reads > 0 {
            parts.push(format!("read {}", plural(self.reads, "file", "files")));
        }
        if self.fetches > 0 {
            parts.push(format!("fetched {}", plural(self.fetches, "page", "pages")));
        }
        let text = parts.join(", ");
        let mut chars = text.chars();
        chars
            .next()
            .map(|c| c.to_uppercase().chain(chars).collect())
            .unwrap_or_default()
    }
}

/// A lookup that changes nothing: read, search or fetch.
fn foldable(state: &ToolState) -> bool {
    matches!(state.kind.as_deref(), Some("read" | "search" | "fetch")) && state.diffs.is_empty()
}
impl<'v> Screen<'v> {
    fn new(view: &'v mut View) -> Self {
        {
            let report = &mut view.pane.report;
            report.state = crate::pane::State::Working;
            report.working_mode = None;
            report.tool_name = None;
            report.tool_input = None;
            report.interactive_prompt = None;
            report.interrupted = false;
            report.turn_completed_at = None;
        }
        view.pane.clear_turn();
        view.report();
        Self {
            view,
            started: Instant::now(),
            phase: "Routing".into(),
            frame: 0,
            printed: false,
            live: Live::Nothing,
            denied: false,
            failures: 0,
            verified: false,
            judged: None,
            outside: false,
            delegated: false,
            changed: BTreeSet::new(),
            ran: BTreeSet::new(),
            in_text: false,
            first_row: false,
            partial: String::new(),
            shown: 0,
            continued: false,
            fence: false,
            inline: Inline::default(),
            raw_open: false,
            thought: String::new(),
            tools: BTreeMap::new(),
            postponed: Vec::new(),
            order: vec![],
            plan: vec![],
            usage: Usage::default(),
            route: None,
            fold: None,
        }
    }

    /// The fold line is still the last thing printed, so it can be redrawn with one more.
    fn fold_open(&self) -> bool {
        self.fold
            .as_ref()
            .is_some_and(|fold| fold.at == self.view.term.writes)
    }

    fn out(&mut self, text: &str) {
        self.view.term.write(text);
    }
    fn set_status(&mut self, approval: &str, queued: usize) {
        // A question owns the bottom rows until it is answered.
        if self.view.term.overlay.is_some() {
            return;
        }
        let mut parts = vec![format!("{} {approval} (shift+tab)", self.spinner())];
        if queued > 0 {
            parts.push(format!("{queued} queued"));
        }
        if self.view.helpers > 0 {
            parts.push(team_members_label(self.view.helpers));
        }
        parts.push(format!(
            "{} ({}s) · esc to interrupt",
            self.phase,
            self.started.elapsed().as_secs()
        ));
        let status = fit(&parts.join(" · "), self.view.width().saturating_sub(1));
        self.view.term.status = self.view.paint(MUTED, &status);
        self.view.term.render();
    }
    fn tick(&mut self) {
        self.frame += 1;
        self.view.report_due();
    }
    fn spinner(&self) -> &'static str {
        const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        FRAMES[self.frame % FRAMES.len()]
    }
    /// Finishes whatever is on the current row so another item can be printed.
    fn settle(&mut self) {
        if !self.partial.is_empty() {
            let rest = std::mem::take(&mut self.partial);
            self.finish_row(&rest, false);
        }
        if std::mem::take(&mut self.raw_open) {
            self.out("\n");
        }
        self.flush_postponed();
        self.flush_thought();
        self.live = Live::Nothing;
    }
    /// Starts a transcript item, separated from the previous one by a blank line.
    fn begin(&mut self) {
        self.settle();
        self.end_block();
        if self.printed && self.view.term.tty {
            self.view.line("");
        }
        self.printed = true;
    }
    fn end_block(&mut self) {
        self.in_text = false;
        self.fence = false;
        self.continued = false;
        self.inline = Inline::default();
    }
    fn result(&mut self, code: &str, text: &str) {
        self.settle();
        self.view.result(code, text);
    }

    /// A line of Orochi's own that belongs between two of the agent's, such as a queued
    /// message. It waits for the row being written to end instead of landing on top of it.
    fn interject(&mut self, line: String) {
        self.interject_block(format!("{line}\n"));
    }
    /// Same, for something several rows tall such as a message from another agent.
    fn interject_block(&mut self, block: String) {
        self.postponed.push(block);
        self.flush_postponed();
    }
    fn flush_postponed(&mut self) {
        if self.postponed.is_empty() || !self.partial.is_empty() && self.view.term.tty {
            return;
        }
        // A running tool's row is reprinted when it finishes, so drop it rather than leave
        // it above with its finished copy below.
        if let Live::Tool(_) = &self.live {
            self.view.term.step_back(1);
            self.live = Live::Nothing;
        }
        if !self.in_text && self.printed {
            self.view.line("");
        }
        for block in std::mem::take(&mut self.postponed) {
            self.view.term.note(&block);
        }
        self.printed = true;
    }

    fn text(&mut self, text: &str) {
        let text = text.replace('\u{1b}', "\\x1b");
        if !self.view.term.tty {
            self.out(&text);
            self.raw_open = !text.ends_with('\n');
            return;
        }
        if !self.thought.is_empty() {
            self.settle();
        }
        if !self.in_text {
            if text.trim().is_empty() {
                return;
            }
            self.begin();
            self.in_text = true;
            self.first_row = true;
        }
        self.phase = "Writing".into();
        self.partial.push_str(&text);
        let limit = width().saturating_sub(3).max(20);
        loop {
            if let Some(end) = self.partial.find('\n') {
                let line: String = self.partial.drain(..=end).collect();
                self.finish_row(line.trim_end_matches(['\n', '\r']), false);
            } else if visible_width(&self.partial) > limit {
                let segment = wrap(&mut self.partial, limit);
                self.finish_row(&segment, true);
            } else {
                break;
            }
        }
        self.flush_postponed();
        if self.partial.len() > self.shown {
            let mut raw = String::new();
            if self.shown == 0 {
                raw.push_str(&self.row_prefix());
            }
            raw.push_str(&self.partial[self.shown..]);
            self.out(&raw);
            self.shown = self.partial.len();
            self.live = Live::Text;
        }
    }
    fn row_prefix(&self) -> String {
        if self.first_row {
            format!("{} ", self.view.paint(AGENT, "⏺"))
        } else {
            "  ".into()
        }
    }
    /// Redraws the current row with styling and moves to the next one.
    fn finish_row(&mut self, line: &str, wrapped: bool) {
        if self.first_row && self.shown == 0 && line.trim().is_empty() {
            return;
        }
        let continued = std::mem::replace(&mut self.continued, wrapped);
        let body = self.style_line(line, continued);
        let prefix = if line.is_empty() {
            String::new()
        } else {
            self.row_prefix()
        };
        self.view.term.rewind();
        self.out(&format!("{prefix}{body}\n"));
        self.first_row = false;
        self.shown = 0;
        self.live = Live::Nothing;
    }
    fn end_text(&mut self) {
        self.settle();
        self.end_block();
    }
    fn style_line(&mut self, line: &str, continued: bool) -> String {
        let trimmed = line.trim_start();
        if !continued && trimmed.starts_with("```") {
            self.fence = !self.fence;
            self.view.paint(MUTED, line)
        } else if self.fence {
            self.view.paint(CODE, line)
        } else if continued {
            self.styled(line)
        } else if let Some(heading) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            self.inline = Inline::default();
            self.view.paint(&format!("1;{BRAND}"), heading)
        } else if let Some(item) = ["- ", "* ", "+ "]
            .iter()
            .find_map(|marker| trimmed.strip_prefix(marker))
        {
            let indent = &line[..line.len() - trimmed.len()];
            let item = self.styled(item);
            format!("{indent}{} {item}", self.view.paint(MUTED, "-"))
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            self.view.paint(MUTED, quote)
        } else if !trimmed.is_empty() && trimmed.chars().all(|c| c == '-' || c == '─') {
            self.view.paint(MUTED, line)
        } else {
            self.styled(line)
        }
    }
    /// `**bold**` and `` `code` `` spans, carried across wrapped rows.
    fn styled(&mut self, text: &str) -> String {
        if !self.view.term.color {
            return text.to_owned();
        }
        let style = |state: Inline| {
            let mut codes = vec!["0"];
            if state.bold {
                codes.push(BOLD);
            }
            if state.code {
                codes.push(CODE);
            }
            format!("\x1b[{}m", codes.join(";"))
        };
        let mut out = style(self.inline);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '`' {
                self.inline.code = !self.inline.code;
                out.push_str(&style(self.inline));
            } else if c == '*' && chars.peek() == Some(&'*') && !self.inline.code {
                chars.next();
                self.inline.bold = !self.inline.bold;
                out.push_str(&style(self.inline));
            } else {
                out.push(c);
            }
        }
        out.push_str("\x1b[0m");
        out
    }

    /// Messages arrive while the agent is writing: they go between its rows, and its own
    /// answer carries on afterwards rather than starting again as a new block.
    fn mail(&mut self, feed: &mut Feed) {
        for event in feed.poll() {
            let text = self.view.mail(&event, &feed.mine, &feed.routes);
            self.interject_block(text);
        }
    }

    fn thinking(&mut self, text: &str) {
        self.phase = "Thinking".into();
        if self.thought.len() < 4096 {
            self.thought.push_str(text);
        }
    }
    /// Shows the gist of a finished reasoning block (its first line) as its own item.
    fn flush_thought(&mut self) {
        let thought = std::mem::take(&mut self.thought);
        let Some(gist) = thought
            .lines()
            .map(|l| l.trim().trim_matches('*').trim())
            .find(|l| !l.is_empty())
        else {
            return;
        };
        if !self.view.term.tty {
            return;
        }
        self.end_block();
        if self.printed {
            self.view.line("");
        }
        self.printed = true;
        let line = format!(
            "{} {}",
            self.view.paint(MUTED, "✻"),
            self.view.paint(
                &format!("3;{MUTED}"),
                &fit(
                    &gist.replace('\u{1b}', "\\x1b"),
                    self.view.width().saturating_sub(4)
                )
            )
        );
        self.view.line(&line);
    }

    /// One line about the seat beside this turn; its own output stays out of the transcript.
    fn aside(&mut self, name: &str, text: &str) {
        let line = format!(
            "  {} {text}",
            self.view.paint(&peer_color(name), &format!("⎿ {name}"))
        );
        self.interject(line);
    }

    fn progress(&mut self, progress: Progress) {
        match progress {
            Progress::Thinking(text) => self.thinking(&text),
            Progress::Media(media) => {
                let line = crate::media::describe(&media);
                self.result(MUTED, &format!("⎿ {line}"));
            }
            // A terminal draws no pictures; the file is kept for the window to show.
            Progress::Named(_) => {}
            Progress::Tool(update) => {
                self.outside |= background::reads_outside(&update);
                match update.kind.as_deref() {
                    Some("edit" | "delete" | "move") => {
                        self.changed.insert(update.id.clone());
                    }
                    Some("execute") => {
                        self.ran.insert(update.id.clone());
                    }
                    _ => {}
                }
                self.tool(*update)
            }
            Progress::Plan(entries) => self.show_plan(entries),
            Progress::Route {
                agent,
                provider,
                model,
                reasoning,
                ..
            } => {
                let label = format!("{agent} · {model}");
                self.route = Some(label.clone());
                self.view.pane.report.model = Some(label.clone());
                self.view.report();
                let changed = self.view.last_route.as_ref() != Some(&label);
                if changed || self.failures > 0 {
                    let route =
                        self.view
                            .route(&agent, Some(provider), &model, reasoning.as_deref());
                    self.settle();
                    let lead = match (self.failures > 0, changed) {
                        (true, true) => "⎿ Trying ",
                        (true, false) => "⎿ Retrying with ",
                        _ => "⎿ ",
                    };
                    let line = format!("  {}{route}", self.view.paint(MUTED, lead));
                    self.view.line(&line);
                    self.view.last_route = Some(label);
                }
                self.phase = "Working".into();
            }
            Progress::Unavailable { agent, error } => {
                if self.view.warned.insert(format!("{agent}\n{error}")) {
                    self.result(WARN, &format!("⚠ {agent} unavailable: {error}"));
                }
            }
            Progress::Note(text) | Progress::Again(text) => {
                if self.view.warned.insert(text.clone()) {
                    self.result(MUTED, &text);
                }
            }
            Progress::Stage(crate::acp::Stage::Memory) => {
                self.phase = "Waiting for free memory".into();
            }
            Progress::Stage(_) => self.phase = "Working".into(),
            Progress::Checking { .. } => self.phase = "Running checks".into(),
            // The console shows the agent's own mode on its status row and has no room for a
            // context gauge, a command list or a title it did not ask for; they are recorded
            // for a client that does have room.
            Progress::Mode(_)
            | Progress::Steered { .. }
            | Progress::Context { .. }
            | Progress::Commands(_)
            | Progress::Info(_)
            | Progress::Member { .. }
            | Progress::Other(_) => {}
            Progress::Attempt {
                outcome,
                checks,
                error,
                usage,
                ..
            } => {
                for (total, part) in [
                    (&mut self.usage.input_tokens, usage.input_tokens),
                    (&mut self.usage.output_tokens, usage.output_tokens),
                    (&mut self.usage.cached_tokens, usage.cached_tokens),
                    (&mut self.usage.total_tokens, usage.total()),
                ] {
                    if let Some(part) = part {
                        *total = Some(total.unwrap_or(0) + part);
                    }
                }
                self.attempt(outcome, &checks, error);
            }
        }
    }

    fn attempt(
        &mut self,
        outcome: Outcome,
        checks: &[crate::types::CheckResult],
        error: Option<String>,
    ) {
        if outcome == Outcome::Failure {
            self.failures += 1;
        }
        if outcome != Outcome::PartialSuccess {
            self.verified = outcome == Outcome::Success;
        }
        if outcome == Outcome::Success {
            self.judged = Some(true);
        } else if outcome == Outcome::Failure && checks.iter().any(|c| c.failed()) {
            self.judged = Some(false);
        }
        let names = |passed: bool| {
            checks
                .iter()
                .filter(|c| if passed { c.passed } else { c.failed() })
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (code, text) = match (outcome, error) {
            (Outcome::PartialSuccess, _) => return,
            (Outcome::Success, _) => (OK, format!("✓ Checks passed: {}", names(true))),
            (Outcome::Cancelled, _) if self.denied => (
                WARN,
                "Stopped because the request was denied · say what to do instead".into(),
            ),
            (Outcome::Cancelled, _) => (WARN, "Interrupted".into()),
            (Outcome::Failure, Some(error)) => (ERR, format!("✗ {}", friendly(&error))),
            (Outcome::Failure, None) if checks.iter().any(|c| c.failed()) => {
                (ERR, format!("✗ Checks failed: {}", names(false)))
            }
            (Outcome::Failure, None) => {
                (ERR, "✗ The agent stopped before finishing its turn".into())
            }
        };
        self.begin();
        self.view.result(code, &text);
    }

    fn tool(&mut self, update: ToolUpdate) {
        let id = update.id.clone();
        if let Some(parent) = update.parent.clone() {
            self.nested(update, parent);
            return;
        }
        if !self.tools.contains_key(&id) {
            self.order.push(id.clone());
        }
        let state = self.tools.entry(id.clone()).or_default();
        if update
            .title
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
        {
            state.title = update.title;
        }
        // Claude Code's `Task` is an agent of its own, and the host lists it as one from the
        // moment it starts rather than from its first call.
        if update.subagent {
            state.subagent = true;
            self.delegated = true;
        }
        if update.detail.is_some() {
            state.detail = update.detail;
        }
        if update.kind.is_some() {
            state.kind = update.kind;
        }
        if update.output.is_some() {
            state.output = update.output;
        }
        if !update.diffs.is_empty() {
            state.diffs = update.diffs;
        }
        let finished = match update.status.as_deref() {
            Some("completed") => Some(false),
            Some("failed") => Some(true),
            _ => None,
        };
        // Mailbox traffic is shown as chat messages; its tool calls only set the status.
        if let Some(activity) = mailbox_activity(state) {
            if finished.is_some() {
                state.done = true;
            }
            let snapshot = state.clone();
            match finished {
                Some(true) => self.finish_tool(&id, &snapshot, Some(true)),
                Some(false) => self.phase = "Working".into(),
                None => self.phase = activity.into(),
            }
            return;
        }
        match finished {
            Some(failed) if !state.done => {
                state.done = true;
                let snapshot = state.clone();
                if snapshot.subagent {
                    self.view.pane.drop_seat(&id);
                }
                self.finish_tool(&id, &snapshot, Some(failed));
                self.phase = "Working".into();
            }
            Some(_) => {}
            None => {
                // Only one running row at a time: a row that is not the last one printed
                // cannot be replaced in place, and would be left behind when the tool ends.
                let show = !state.shown && self.view.term.tty && self.live == Live::Nothing;
                state.shown = true;
                let snapshot = state.clone();
                if snapshot.subagent {
                    self.subagent(&id);
                }
                // A lookup joining the line above shows nowhere else while it runs.
                let show = show && !(foldable(&snapshot) && self.fold_open());
                self.phase = format!("Running {}", fit(&tool_label(&snapshot), 48));
                let (name, input) = pane_tool(&snapshot);
                self.view.pane.report.tool_name = Some(name);
                self.view.pane.report.tool_input = input;
                self.view.report();
                if show {
                    self.begin();
                    let limit = self.view.width().saturating_sub(4);
                    let line = format!(
                        "{} {}",
                        self.view.paint(MUTED, "⏺"),
                        self.view.paint(MUTED, &fit(&tool_label(&snapshot), limit))
                    );
                    self.view.line(&line);
                    self.live = Live::Tool(id);
                }
            }
        }
    }

    /// A call made by an agent the lead's own CLI runs inside a `Task`. The host's hooks that
    /// would have told it about that agent are silenced in everything Orochi launches
    /// (`pane.rs`), so the pane learns of it here: the Task is listed as a seat while anything
    /// runs inside it. The call itself draws no row — Claude Code shows a sub-agent's work as
    /// a count on the Task's row, and so does this transcript — and never takes the pane's
    /// tool line, which is the lead's. It is still kept by id: a permission question asks
    /// about it by id alone.
    fn nested(&mut self, update: ToolUpdate, parent: String) {
        let id = update.id.clone();
        let fresh = !self.tools.contains_key(&id);
        let state = self.tools.entry(id).or_default();
        state.parent = Some(parent.clone());
        if update
            .title
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
        {
            state.title = update.title;
        }
        if update.detail.is_some() {
            state.detail = update.detail;
        }
        if update.kind.is_some() {
            state.kind = update.kind;
        }
        let finished = matches!(update.status.as_deref(), Some("completed" | "failed"));
        state.done |= finished;
        let label = tool_label(state);
        let known = self.tools.contains_key(&parent);
        if known {
            let task = self.tools.get_mut(&parent).expect("checked");
            task.subagent = true;
            if fresh {
                task.children += 1;
            }
        }
        if !known || self.tools[&parent].done {
            return;
        }
        self.subagent(&parent);
        self.phase = if finished {
            "Working".into()
        } else {
            let task = tool_label(&self.tools[&parent]);
            format!("Running {} › {}", fit(&task, 24), fit(&label, 40))
        };
    }

    /// Lists a Task under the pane as the agent it is, on the lead's own route.
    fn subagent(&mut self, id: &str) {
        let started_at = self
            .view
            .pane
            .report
            .subagents
            .iter()
            .find(|s| s.id == id)
            .map_or_else(crate::pane::now_millis, |s| s.started_at);
        let (agent, model) = self
            .route
            .as_deref()
            .and_then(|route| route.split_once(" · "))
            .map(|(a, m)| (Some(a.to_owned()), Some(m.to_owned())))
            .unwrap_or_default();
        let description = self.tools.get(id).and_then(|task| {
            task.title
                .as_deref()
                .map(|t| t.trim().trim_matches('`'))
                .filter(|t| !t.is_empty())
                .map(|t| t.strip_prefix("Task:").map_or(t, str::trim).to_owned())
        });
        self.view.pane.seat(crate::pane::Seat {
            id: id.to_owned(),
            state: crate::pane::SeatState::Working,
            started_at,
            agent_type: agent,
            model,
            description,
            of_turn: true,
        });
        self.view.report();
    }

    /// Replaces the tool's running row in place when it is still the last one printed.
    fn finish_tool(&mut self, id: &str, state: &ToolState, failed: Option<bool>) {
        self.view.pane.report.tool_name = None;
        self.view.pane.report.tool_input = None;
        self.view.report();
        let replace = self.live == Live::Tool(id.to_owned());
        if replace {
            self.live = Live::Nothing;
            self.view.term.step_back(1);
        }
        if failed == Some(false) && foldable(state) && self.view.term.tty {
            // Its running row was shown only because no fold line was open to join; it starts
            // one where that row was.
            if replace {
                self.fold = None;
            } else if self.fold_open() {
                self.view.term.step_back(1);
            } else {
                self.fold = None;
                self.begin();
            }
            let mut fold = self.fold.take().unwrap_or_default();
            fold.count(state);
            let limit = width().saturating_sub(18).max(20);
            let text = match &fold.only {
                Some(only) => self.tool_heading(only, limit),
                None => self.view.paint(BOLD, &fit(&fold.summary(), limit)),
            };
            let line = format!("{} {text}", self.view.paint(OK, "⏺"));
            self.view.line(&line);
            fold.at = self.view.term.writes;
            self.fold = Some(fold);
            return;
        }
        if !replace {
            self.begin();
        }
        self.fold = None;
        self.tool_row(state, failed);
    }

    fn tool_heading(&self, state: &ToolState, limit: usize) -> String {
        let title = state
            .title
            .as_deref()
            .map(|t| t.trim().trim_matches('`').to_owned());
        let bold = |text: &str| self.view.paint(BOLD, &fit(text, limit));
        match (title, state.detail.as_deref()) {
            (Some(title), Some(detail))
                if detail == title || detail.strip_prefix("$ ") == Some(title.as_str()) =>
            {
                bold(detail)
            }
            (Some(title), Some(detail)) => {
                let title = fit(&title, limit);
                let rest = limit.saturating_sub(visible_width(&title));
                format!(
                    "{}{}",
                    self.view.paint(BOLD, &title),
                    self.view.paint(MUTED, &fit(&format!(": {detail}"), rest))
                )
            }
            (Some(title), None) => bold(&title),
            (None, Some(detail)) => bold(detail),
            (None, None) => bold("Tool"),
        }
    }

    /// A finished (or, with `None`, abandoned) tool: status mark, then its result.
    fn tool_row(&mut self, state: &ToolState, failed: Option<bool>) {
        let limit = width().saturating_sub(18).max(20);
        let (dot, mark) = match failed {
            Some(false) => (self.view.paint(OK, "⏺"), self.view.paint(OK, " ✓")),
            Some(true) => (self.view.paint(ERR, "⏺"), self.view.paint(ERR, " ✗")),
            None => (
                self.view.paint(WARN, "⏺"),
                self.view.paint(WARN, " (not finished)"),
            ),
        };
        let inside = match state.children {
            0 => String::new(),
            1 => self.view.paint(MUTED, " · 1 tool call inside"),
            n => self.view.paint(MUTED, &format!(" · {n} tool calls inside")),
        };
        let line = format!("{dot} {}{mark}{inside}", self.tool_heading(state, limit));
        self.view.line(&line);
        for diff in state.diffs.iter().take(3) {
            self.print_diff(diff);
        }
        let lines: Vec<&str> = state
            .output
            .as_deref()
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).collect())
            .unwrap_or_default();
        if let Some(first) = lines.first() {
            let more = if lines.len() > 1 {
                format!(" … +{} lines", lines.len() - 1)
            } else {
                String::new()
            };
            let code = if failed == Some(true) { ERR } else { MUTED };
            self.view
                .result(code, &format!("{}{more}", first.replace('\u{1b}', "\\x1b")));
        }
    }

    fn print_diff(&mut self, diff: &FileDiff) {
        let path = diff.path.replace('\u{1b}', "\\x1b");
        let old = diff.old.as_deref().unwrap_or("");
        if old.is_empty() {
            self.view.result(
                MUTED,
                &format!("Created {path} ({} lines)", diff.new.lines().count()),
            );
            return;
        }
        let Some(ops) = line_diff(old, &diff.new) else {
            self.view.result(MUTED, &format!("Updated {path}"));
            return;
        };
        let added = ops.iter().filter(|(op, _)| *op == '+').count();
        let removed = ops.iter().filter(|(op, _)| *op == '-').count();
        self.view.result(
            MUTED,
            &format!(
                "Updated {path} with {added} addition{} and {removed} removal{}",
                if added == 1 { "" } else { "s" },
                if removed == 1 { "" } else { "s" }
            ),
        );
        let changes: Vec<_> = ops.iter().filter(|(op, _)| *op != ' ').collect();
        let limit = self.view.width().saturating_sub(8);
        for (op, text) in changes.iter().take(8) {
            let code = if *op == '+' { OK } else { ERR };
            let row = self.view.paint(
                code,
                &fit(&format!("{op} {}", text.replace('\u{1b}', "\\x1b")), limit),
            );
            self.view.line(&format!("      {row}"));
        }
        if changes.len() > 8 {
            let row = self
                .view
                .paint(MUTED, &format!("… +{} lines", changes.len() - 8));
            self.view.line(&format!("      {row}"));
        }
    }

    /// The agent is at work on the project, not only looking at it.
    fn working(&self) -> bool {
        !self.changed.is_empty() || self.ran.len() >= ticket::COMMANDS
    }

    fn show_plan(&mut self, entries: Vec<(String, String)>) {
        if entries.is_empty() || entries == self.plan {
            return;
        }
        self.begin();
        let header = format!(
            "{} {}",
            self.view.paint(BRAND, "⏺"),
            self.view.paint(BOLD, "Plan")
        );
        self.view.line(&header);
        let limit = self.view.width().saturating_sub(8);
        for (index, (status, content)) in entries.iter().enumerate() {
            let lead = if index == 0 { "  ⎿ " } else { "    " };
            let content = fit(&content.replace('\u{1b}', "\\x1b"), limit);
            let item = match status.as_str() {
                "completed" => format!(
                    "{} {}",
                    self.view.paint(OK, "☒"),
                    self.view.paint(&format!("9;{MUTED}"), &content)
                ),
                "in_progress" => format!(
                    "{} {}",
                    self.view.paint(BRAND, "☐"),
                    self.view.paint(&format!("1;{BRAND}"), &content)
                ),
                _ => format!("☐ {content}"),
            };
            let row = format!("{}{item}", self.view.paint(MUTED, lead));
            self.view.line(&row);
        }
        self.plan = entries;
    }

    /// The question replaces the input area: the answer is given where the cursor already is.
    /// A question the agent asked, with its answers and Skip, drawn where a permission is.
    fn ask_question(&mut self, call: &Value, choices: &[(String, String)], selected: usize) {
        let clean = |text: &str| text.replace('\u{1b}', "\\x1b");
        let asked = clean(call["title"].as_str().unwrap_or("Question"));
        {
            let report = &mut self.view.pane.report;
            report.state = crate::pane::State::Blocked;
            report.interactive_prompt = Some(asked.clone());
        }
        self.view.report();
        let limit = self.view.width().saturating_sub(4).max(20);
        let mut rows = vec![
            self.view.paint(MUTED, &"─".repeat(self.view.width())),
            format!(" {}", self.view.paint(WARN, "The agent asks")),
        ];
        for line in asked.lines().take(6) {
            rows.push(format!("   {}", fit(line, limit)));
        }
        rows.push(String::new());
        let labels = choices
            .iter()
            .map(|(_, label)| clean(label))
            .chain(["Skip, and answer in my own words (esc)".to_owned()]);
        for (index, label) in labels.enumerate() {
            let label = fit(&format!("{}. {label}", index + 1), limit);
            rows.push(if index == selected {
                format!(
                    " {} {}",
                    self.view.paint(BRAND, "❯"),
                    self.view.paint(&format!("1;{BRAND}"), &label)
                )
            } else {
                format!("   {}", self.view.paint(MUTED, &label))
            });
        }
        self.view.term.overlay = Some(rows);
        self.view.term.status = self
            .view
            .paint(MUTED, " Enter to select · ↑↓ to navigate · Esc to skip");
        self.view.term.render();
    }

    fn ask_permission(&mut self, call: &Value, selected: usize) {
        let mut state = ToolState::default();
        if let Some(update) = crate::acp::tool_update(call) {
            state.title = update.title;
            state.detail = update.detail;
            state.diffs = update.diffs;
            state.kind = update.kind;
        }
        // Asked about by id alone: the call is the one this turn already showed.
        if let Some(known) = call["toolCallId"]
            .as_str()
            .and_then(|id| self.tools.get(id))
        {
            state.title = state.title.take().or_else(|| known.title.clone());
            state.detail = state.detail.take().or_else(|| known.detail.clone());
            state.kind = state.kind.take().or_else(|| known.kind.clone());
        }
        {
            let report = &mut self.view.pane.report;
            report.state = crate::pane::State::Blocked;
            let heading = tool_label(&state);
            report.interactive_prompt = Some(match state.detail.as_deref() {
                Some(detail) if detail != heading => format!("{heading}\n{detail}"),
                _ => heading,
            });
        }
        self.view.report();
        let limit = self.view.width().saturating_sub(4).max(20);
        let clean = |text: &str| text.replace('\u{1b}', "\\x1b");
        let mut rows = vec![
            self.view.paint(MUTED, &"─".repeat(self.view.width())),
            format!(
                " {} {}",
                self.view.paint(WARN, "Permission required"),
                self.tool_heading(&state, limit.saturating_sub(24))
            ),
        ];
        if let Some(detail) = state.detail.as_deref() {
            let detail: Vec<_> = detail.lines().collect();
            for line in detail.iter().take(6) {
                rows.push(format!(
                    "   {}",
                    self.view.paint(CODE, &fit(&clean(line), limit))
                ));
            }
            if detail.len() > 6 {
                rows.push(format!(
                    "   {}",
                    self.view
                        .paint(MUTED, &format!("… +{} lines", detail.len() - 6))
                ));
            }
        }
        for diff in state.diffs.iter().take(3) {
            let ops = line_diff(diff.old.as_deref().unwrap_or(""), &diff.new).unwrap_or_default();
            let count = |kind: char| ops.iter().filter(|(op, _)| *op == kind).count();
            rows.push(format!(
                "   {} {} {}",
                self.view.paint(MUTED, &clean(&diff.path)),
                self.view.paint(OK, &format!("+{}", count('+'))),
                self.view.paint(ERR, &format!("-{}", count('-')))
            ));
        }
        rows.push(String::new());
        for (index, label) in CHOICES.iter().enumerate() {
            let label = format!("{}. {label}", index + 1);
            rows.push(if index == selected {
                format!(
                    " {} {}",
                    self.view.paint(BRAND, "❯"),
                    self.view.paint(&format!("1;{BRAND}"), &label)
                )
            } else {
                format!("   {}", self.view.paint(MUTED, &label))
            });
        }
        self.view.term.overlay = Some(rows);
        self.view.term.status = self
            .view
            .paint(MUTED, " Enter to select · ↑↓ to navigate · Esc to cancel");
        self.view.term.render();
    }

    fn done(&mut self) {
        {
            let report = &mut self.view.pane.report;
            report.state = crate::pane::State::Done;
            report.tool_name = None;
            report.tool_input = None;
            report.interactive_prompt = None;
            report.turn_completed_at = Some(crate::pane::now_millis());
        }
        self.view.pane.clear_turn();
        self.view.report();
        self.settle();
        self.end_block();
        let unfinished: Vec<_> = self
            .order
            .iter()
            .filter(|id| self.tools.get(*id).is_some_and(|t| !t.done))
            .cloned()
            .collect();
        for id in unfinished {
            let state = self.tools[&id].clone();
            self.finish_tool(&id, &state, None);
        }
        self.settle();
        if !self.view.term.tty || !self.printed {
            return;
        }
        let mut parts = vec![format!("Worked for {}", span(self.started.elapsed()))];
        // When as well as how long: coming back to a terminal, the time is what says which.
        parts.push(format!("done {}", clock(crate::activity::millis() / 1000)));
        if let Some(route) = &self.route {
            parts.push(route.clone());
        }
        match (self.usage.input_tokens, self.usage.output_tokens) {
            (Some(input), Some(output)) => {
                parts.push(format!("↑ {} ↓ {}", compact(input), compact(output)));
                if let Some(cached) = self.usage.cached_tokens.filter(|_| input > 0) {
                    // Some agents count cache reads inside the input, others beside it.
                    let context = if cached >= input {
                        input + cached
                    } else {
                        input
                    };
                    parts.push(format!("cache {}%", (cached * 100 / context).min(100)));
                }
            }
            _ => {
                if let Some(total) = self.usage.total_tokens {
                    parts.push(format!("{} tokens", compact(total)));
                }
            }
        }
        let line = format!(
            "{} {}",
            self.view.paint(BRAND, "✻"),
            self.view.paint(MUTED, &parts.join(" · "))
        );
        self.view.line("");
        self.view.line(&line);
    }
}

/// Plain wording for the protocol-level failures a user can act on.
fn friendly(error: &str) -> String {
    for (marker, text) in [
        ("transport closed", "the agent process stopped unexpectedly"),
        ("never received", "the agent stopped without answering"),
        ("timed out", "the agent did not answer in time"),
        ("rate limit", "the agent hit its rate limit"),
        ("authentication", "the agent is not logged in"),
        ("credit", "the account is out of credit"),
    ] {
        if error.to_ascii_lowercase().contains(marker) {
            return format!("{text} ({})", first_sentence(error));
        }
    }
    error.to_owned()
}
fn first_sentence(error: &str) -> String {
    let text = error.replace('\n', " ");
    let end = text
        .char_indices()
        .find(|(index, c)| *c == '.' && *index > 40)
        .map_or(text.len(), |(index, _)| index);
    text[..end].trim().to_owned()
}

fn mailbox_activity(state: &ToolState) -> Option<&'static str> {
    let title = state.title.as_deref()?.to_ascii_lowercase();
    if !title.contains("mailbox") {
        return None;
    }
    [
        ("send_message", "Messaging another agent"),
        ("read_messages", "Waiting for messages from other agents"),
        ("list_peers", "Looking for other agents"),
        ("set_status", "Sharing status with other agents"),
    ]
    .iter()
    .find(|(tool, _)| title.contains(tool))
    .map(|(_, activity)| *activity)
}

/// The tool line the host shows under the pane: a short name, then what it acts on.
fn pane_tool(state: &ToolState) -> (String, Option<String>) {
    let name = match state.kind.as_deref() {
        Some("execute") => "Bash",
        Some("read") => "Read",
        Some("edit") => "Edit",
        Some("delete") => "Delete",
        Some("move") => "Move",
        Some("search") => "Search",
        Some("fetch") => "Fetch",
        Some("think") => "Think",
        _ => state
            .title
            .as_deref()
            .map_or("Tool", |t| t.trim().trim_matches('`')),
    };
    let input = state
        .detail
        .as_deref()
        .map(|d| d.strip_prefix("$ ").unwrap_or(d).to_owned())
        .or_else(|| state.title.clone().filter(|t| t != name));
    (name.to_owned(), input)
}

/// The terminal changing size. Windows has no signal for it, and the console reads no keys
/// there, so there it never fires.
struct Resized {
    #[cfg(unix)]
    signal: tokio::signal::unix::Signal,
}

impl Resized {
    fn listen() -> Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            signal: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change())?,
        })
    }

    async fn recv(&mut self) -> Option<()> {
        #[cfg(unix)]
        return self.signal.recv().await;
        #[cfg(not(unix))]
        std::future::pending().await
    }
}

fn mail_ticker() -> tokio::time::Interval {
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker
}

fn tool_label(state: &ToolState) -> String {
    let title = state.title.as_deref().map(|t| t.trim().trim_matches('`'));
    match (title, state.detail.as_deref()) {
        (Some(title), Some(detail))
            if detail == title || detail.strip_prefix("$ ") == Some(title) =>
        {
            detail.to_owned()
        }
        (Some(title), Some(detail)) => format!("{title}: {detail}"),
        (Some(title), None) => title.to_owned(),
        (None, Some(detail)) => detail.to_owned(),
        (None, None) => "a tool".into(),
    }
}

/// Changed lines between two texts (`+`, `-`, or ` ` for kept lines inside the changed span).
/// `None` when the changed span is too large to compare cheaply.
fn line_diff(old: &str, new: &str) -> Option<Vec<(char, String)>> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    if a.len().saturating_mul(b.len()) > 250_000 {
        return None;
    }
    let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut ops) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            ops.push((' ', a[i].to_owned()));
            i += 1;
            j += 1;
        } else if j == b.len() || (i < a.len() && lcs[i + 1][j] >= lcs[i][j + 1]) {
            ops.push(('-', a[i].to_owned()));
            i += 1;
        } else {
            ops.push(('+', b[j].to_owned()));
            j += 1;
        }
    }
    Some(ops)
}

/// Takes one line of at most `limit` columns off the front of `text`, breaking at a space
/// when there is one.
fn wrap(text: &mut String, limit: usize) -> String {
    let mut used = 0;
    let mut end = text.len();
    let mut space = None;
    for (index, c) in text.char_indices() {
        let w = c.width().unwrap_or(0);
        if used + w > limit {
            end = index;
            break;
        }
        if c == ' ' {
            space = Some(index);
        }
        used += w;
    }
    match space.filter(|&s| s > 0) {
        Some(space) => {
            let line = text[..space].to_owned();
            text.drain(..=space);
            line
        }
        None => text.drain(..end.max(1)).collect(),
    }
}

/// `1 agent`, `2 agents`.
fn agents(count: usize) -> String {
    if count == 1 {
        "1 agent".into()
    } else {
        format!("{count} agents")
    }
}

/// A duration the way the footer and the seat lines say it: `16s`, `1m 48s`, `2h 5m`.
fn span(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

/// What each account has left, from the freshest quota snapshot still valid and the runtime
/// cooldowns: the most spent window per agent with its reset. Never probes; an agent nothing is
/// known about is left out rather than shown as zero.
pub fn accounts(config: &Config, store: &Store) -> Option<String> {
    standing(config, store).map(|parts| {
        parts
            .into_iter()
            .map(|(part, _)| part)
            .collect::<Vec<_>>()
            .join(" │ ")
    })
}

/// Each account's part of the accounts line, and whether it needs the person's attention: a
/// cooldown, or a window at 90% or more. The status row draws those in a colour of their own.
fn standing(config: &Config, store: &Store) -> Option<Accounts> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let snapshots = store.quota_snapshots().ok()?;
    let runtime = store.runtime().ok()?;
    let until = |at: i64| span(Duration::from_secs(at.saturating_sub(now).max(0) as u64));
    let mut parts = vec![];
    for agent in config.agents.iter().filter(|a| a.enabled) {
        let cooling = runtime
            .get(&(agent.id.clone(), "*".to_owned()))
            .and_then(|state| state.cooldown_until)
            .filter(|at| *at > now);
        if let Some(at) = cooling {
            parts.push((format!("{} cooling {}", agent.id, until(at)), true));
            // A spent account still says what credit it has, which is when that matters most.
            let balance = snapshots
                .iter()
                .filter(|s| s.agent == agent.id && s.valid_until > now)
                .max_by_key(|s| s.observed_at)
                .and_then(|s| s.windows.iter().find_map(|w| w.balance.clone()));
            if let Some(balance) = balance {
                parts.push((format!("{} credits {balance}", agent.id), false));
            }
            continue;
        }
        let latest = snapshots
            .iter()
            .filter(|s| s.agent == agent.id && s.valid_until > now)
            .max_by_key(|s| s.observed_at);
        let windows = latest.map(|s| s.windows.as_slice()).unwrap_or(&[]);
        // The subscription's most spent window, and the paid credit apart from it: credit is
        // money spent beyond the plan, so it is shown in its own part rather than as a window.
        // A model's own week (`*_fable`) is shown beside the plan, never folded into it: the
        // plan's most spent window is the account's, and the model's is its own number.
        let plan = windows
            .iter()
            .filter(|w| {
                w.bucket != "spend_limit" && w.balance.is_none() && !w.bucket.ends_with("_fable")
            })
            .min_by(|a, b| a.remaining.total_cmp(&b.remaining));
        let fable = windows.iter().find(|w| w.bucket.ends_with("_fable"));
        let credit = windows.iter().find(|w| w.bucket == "spend_limit");
        // A balance the agent reports for itself (codex's credits): the amount left to pay with.
        let balance = windows.iter().find_map(|w| w.balance.as_deref());
        if let Some(window) = plan {
            let used = ((1.0 - window.remaining) * 100.0).round().clamp(0.0, 100.0);
            let mut part = format!("{} {used:.0}%", agent.id);
            if let Some(at) = window.reset_at.filter(|at| *at > now) {
                part.push_str(&format!(" · {}", until(at)));
            }
            parts.push((part, used >= 90.0));
        }
        if let Some(window) = credit {
            let used = ((1.0 - window.remaining) * 100.0).round().clamp(0.0, 100.0);
            let mut part = format!("{} credit {used:.0}% used", agent.id);
            if let Some(at) = window.reset_at.filter(|at| *at > now) {
                part.push_str(&format!(" · {}", until(at)));
            }
            parts.push((part, used >= 90.0));
        }
        if let Some(window) = fable {
            let used = ((1.0 - window.remaining) * 100.0).round().clamp(0.0, 100.0);
            let mut part = format!("{} fable {used:.0}% used", agent.id);
            if let Some(at) = window.reset_at.filter(|at| *at > now) {
                part.push_str(&format!(" · {}", until(at)));
            }
            parts.push((part, used >= 90.0));
        }
        if let Some(balance) = balance {
            parts.push((format!("{} credits {balance}", agent.id), false));
        }
    }
    (!parts.is_empty()).then_some(parts)
}

fn compact(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// Text without its SGR colouring.
fn unpainted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut escape = false;
    for c in text.chars() {
        match (escape, c) {
            (false, '\u{1b}') => escape = true,
            (true, c) if c.is_ascii_alphabetic() => escape = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// Display width ignoring ANSI color sequences.
fn visible_width(text: &str) -> usize {
    let mut width = 0;
    let mut escape = false;
    for c in text.chars() {
        match (escape, c) {
            (false, '\u{1b}') => escape = true,
            (true, 'm') => escape = false,
            (true, _) => {}
            (false, c) => width += c.width().unwrap_or(0),
        }
    }
    width
}

/// One terminal line of at most `limit` columns; control characters become spaces.
fn fit(text: &str, limit: usize) -> String {
    if visible_width(text) <= limit && !text.contains(['\n', '\r', '\t']) {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    let mut escape = false;
    for c in text.chars() {
        if escape || c == '\u{1b}' {
            escape = c != 'm';
            out.push(c);
            continue;
        }
        let c = if c.is_control() { ' ' } else { c };
        let w = c.width().unwrap_or(0);
        if used + w + 1 > limit {
            out.push('…');
            if text.contains('\u{1b}') {
                out.push_str("\x1b[0m");
            }
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

fn width() -> usize {
    #[cfg(unix)]
    {
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut size) } == 0
            && size.ws_col > 0
        {
            return size.ws_col.into();
        }
    }
    80
}

/// Messages and arrivals on this repository's mailbox channel (all worktrees and processes).
struct Feed {
    /// Peer name to the agent and model it is running, for the transcript.
    routes: BTreeMap<String, String>,
    mailbox: crate::mailbox::Mailbox,
    channel: String,
    /// Names of the agent sessions this process runs right now.
    mine: BTreeSet<String>,
    last: i64,
    peers: BTreeMap<String, crate::mailbox::Peer>,
}
enum Mail {
    Message(crate::mailbox::Message),
    Joined(crate::mailbox::Peer),
    Left(crate::mailbox::Peer),
}
impl Feed {
    fn open() -> Option<Self> {
        let (data, channel, config) = crate::mailbox::active_channel()?;
        let mailbox = crate::mailbox::Mailbox::open(&data, &config).ok()?;
        let last = mailbox
            .history(&channel, 1)
            .ok()?
            .last()
            .map_or(0, |m| m.id);
        let mut feed = Self {
            routes: BTreeMap::new(),
            mailbox,
            channel,
            mine: BTreeSet::new(),
            last,
            peers: BTreeMap::new(),
        };
        feed.peers = feed.others()?;
        Some(feed)
    }
    /// Everyone in the room, with whether this process runs them: theirs are other people's.
    fn room(&self) -> Option<Vec<(bool, crate::mailbox::Peer)>> {
        let ours = crate::mailbox::ours();
        let peers = self.mailbox.peers(&self.channel).ok()?;
        Some(
            peers
                .into_iter()
                .map(|p| (ours.iter().any(|(id, _)| *id == p.id), p))
                .collect(),
        )
    }
    fn others(&self) -> Option<BTreeMap<String, crate::mailbox::Peer>> {
        Some(theirs(self.room()?))
    }
    /// Arrivals, then messages, then departures, so a short-lived peer reads in order.
    fn poll(&mut self) -> Vec<Mail> {
        let mut events = Vec::new();
        self.mine = crate::mailbox::our_names();
        let room = self.room();
        for (_, peer) in room.iter().flatten().filter(|(ours, _)| *ours) {
            if let Some(route) = &peer.route {
                self.routes
                    .insert(peer.name.clone(), route.replace(" / ", " · "));
            }
        }
        let current = room.map(theirs);
        if let Some(current) = &current {
            for (id, peer) in current {
                if let Some(route) = &peer.route {
                    self.routes
                        .insert(peer.name.clone(), route.replace(" / ", " · "));
                }
                if !self.peers.contains_key(id) {
                    events.push(Mail::Joined(peer.clone()));
                }
            }
        }
        if let Ok(messages) = self.mailbox.history(&self.channel, 50) {
            for message in messages {
                if message.id > self.last {
                    self.last = message.id;
                    events.push(Mail::Message(message));
                }
            }
        }
        if let Some(current) = current {
            for (id, peer) in &self.peers {
                if !current.contains_key(id) {
                    events.push(Mail::Left(peer.clone()));
                }
            }
            self.peers = current;
        }
        events
    }
}

fn theirs(room: Vec<(bool, crate::mailbox::Peer)>) -> BTreeMap<String, crate::mailbox::Peer> {
    room.into_iter()
        .filter(|(ours, _)| !ours)
        .map(|(_, p)| (p.id.clone(), p))
        .collect()
}

fn peer_color(name: &str) -> String {
    const PALETTE: [u8; 8] = [81, 213, 149, 215, 141, 117, 179, 43];
    let hash = name
        .bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
    format!("38;5;{}", PALETTE[hash % PALETTE.len()])
}

fn clock(time: i64) -> String {
    #[cfg(unix)]
    {
        let at = time as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&at, &mut tm) }.is_null() {
            return format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
        }
    }
    let seconds = time.rem_euclid(86_400);
    format!("{:02}:{:02} UTC", seconds / 3600, seconds % 3600 / 60)
}

impl View {
    /// `tag` marks one of this process's own sessions as such. Two seats of the same turn
    /// are both ours, so there the tag says nothing and only the colours tell them apart.
    fn peer(&self, name: &str, mine: &BTreeSet<String>, tag: bool) -> String {
        if mine.contains(name) && tag {
            format!(
                "{} {}",
                self.paint(&format!("1;{BRAND}"), name),
                self.paint(MUTED, "(this session)")
            )
        } else if name == "all" {
            self.paint(BOLD, "everyone")
        } else {
            self.paint(&format!("1;{}", peer_color(name)), name)
        }
    }
    /// A mailbox event as chat lines: sender-colored header and quoted body.
    fn mail(
        &self,
        mail: &Mail,
        mine: &BTreeSet<String>,
        routes: &BTreeMap<String, String>,
    ) -> String {
        match mail {
            // The lead's assignment is the first line of a member's thread: one line in the
            // channel, and what the thread hangs from.
            Mail::Message(message) if message.via == "handoff" => {
                let member = message.thread.clone().unwrap_or_else(|| message.to.clone());
                format!(
                    "{} {} {}\n",
                    self.paint(MUTED, "└"),
                    self.paint(&peer_color(&member), &format!("{member}'s thread")),
                    self.paint(
                        MUTED,
                        &fit(&message.body.replace('\n', " "), width().saturating_sub(30))
                    )
                )
            }
            Mail::Message(message) => {
                // Several seats of this process are all "this session": the tag stops meaning
                // anything, and only the colours tell them apart.
                let between_ours = mine.len() > 1;
                let color = if mine.contains(&message.from) && !between_ours {
                    BRAND.to_owned()
                } else {
                    peer_color(&message.from)
                };
                // `(this session)` already says whose it is, and the status row says what it
                // is running: annotating it again would only render the same message two ways
                // depending on whether its route had arrived yet.
                let route = routes
                    .get(&message.from)
                    .filter(|_| between_ours || !mine.contains(&message.from))
                    .map(|route| self.paint(MUTED, &format!(" ({route})")))
                    .unwrap_or_default();
                // What an agent says to the person is drawn so it is not missed.
                let to_you = message.mentions.iter().any(|m| m == "you") && message.from != "user";
                let mut out = format!(
                    "{}{} {}{route} {} {}  {}\n",
                    if to_you {
                        format!("{} ", self.paint("7", " @you "))
                    } else {
                        String::new()
                    },
                    self.paint(&color, "✉"),
                    self.peer(&message.from, mine, !between_ours),
                    self.paint(MUTED, "→"),
                    self.peer(&message.to, mine, !between_ours),
                    self.paint(MUTED, &clock(message.sent_at))
                );
                let limit = width().saturating_sub(5).max(20);
                let mut rows = Vec::new();
                for line in message.body.replace('\u{1b}', "\\x1b").lines() {
                    let mut rest = line.to_owned();
                    if rest.is_empty() {
                        rows.push(String::new());
                    }
                    while !rest.is_empty() {
                        rows.push(if visible_width(&rest) > limit {
                            wrap(&mut rest, limit)
                        } else {
                            std::mem::take(&mut rest)
                        });
                    }
                }
                let bar = self.paint(&color, "▎");
                for row in rows.iter().take(12) {
                    out.push_str(&format!("  {bar} {row}\n"));
                }
                if rows.len() > 12 {
                    out.push_str(&format!(
                        "  {bar} {}\n",
                        self.paint(MUTED, &format!("… +{} lines", rows.len() - 12))
                    ));
                }
                out
            }
            Mail::Joined(peer) => format!(
                "{} {} {}\n",
                self.paint(OK, "●"),
                self.peer(&peer.name, mine, true),
                self.paint(
                    MUTED,
                    &fit(&peer_summary("joined", peer), width().saturating_sub(30))
                )
            ),
            Mail::Left(peer) => format!(
                "{} {} {}\n",
                self.paint(MUTED, "○"),
                self.peer(&peer.name, mine, true),
                self.paint(MUTED, "left")
            ),
        }
    }
    fn peer_rows(&self, feed: &Option<Feed>) -> Vec<String> {
        let Some(feed) = feed else {
            return vec![self.paint(
                MUTED,
                "  ⎿ The mailbox is disabled (mailbox.enabled = false)",
            )];
        };
        let mut rows = Vec::new();
        for (_, name) in crate::mailbox::ours() {
            let route = feed
                .routes
                .get(&name)
                .map(|route| self.paint(MUTED, &format!(" {route}")))
                .unwrap_or_default();
            rows.push(format!(
                "  {} {}{route}",
                self.paint(BRAND, "●"),
                self.peer(&name, &feed.mine, true)
            ));
        }
        if feed.peers.is_empty() {
            rows.push(self.paint(MUTED, "  ⎿ No other agent is running in this repository"));
        }
        for peer in feed.peers.values() {
            rows.push(format!(
                "  {} {} {}",
                self.paint(OK, "●"),
                self.peer(&peer.name, &feed.mine, true),
                self.paint(
                    MUTED,
                    &fit(&peer_summary("", peer), self.width().saturating_sub(30))
                )
            ));
            if !peer.status.is_empty() {
                rows.push(format!(
                    "      {}",
                    self.paint("3", &fit(&peer.status, self.width().saturating_sub(8)))
                ));
            }
        }
        rows
    }
}

fn peer_summary(lead: &str, peer: &crate::mailbox::Peer) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !lead.is_empty() {
        parts.push(lead.into());
    }
    if let Some(route) = &peer.route {
        parts.push(route.replace(" / ", " · "));
    }
    parts.push(home(Path::new(&peer.worktree)));
    if let Some(branch) = &peer.branch {
        parts.push(branch.clone());
    }
    parts.join(" · ")
}

/// What the lead rated a part, as the router reads work.
fn rate(task: &mut TaskDescriptor, difficulty: Option<&str>) {
    use crate::types::Complexity;
    match difficulty {
        Some("routine") => {
            task.complexity = task.complexity.min(Complexity::Normal);
            task.effort = Some(Complexity::Simple);
        }
        Some("ordinary") => {
            task.complexity = Complexity::Complex;
            task.effort = Some(Complexity::Normal);
        }
        Some("hard") => {
            task.complexity = task.complexity.max(Complexity::Complex);
            task.effort = Some(Complexity::Complex);
        }
        _ => {}
    }
}
