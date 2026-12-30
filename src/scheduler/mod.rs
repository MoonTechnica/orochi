pub mod quota;
mod team;
pub(crate) mod warm;

use self::team::Replacement;
use crate::{
    acp::{Client, ExecutionEvent, Progress, ResumeSession},
    agents::{AgentError, ErrorKind},
    config::{Config, PermissionMode},
    context::{self, TaskEnvelope},
    discovery, evaluator,
    policy::Registry,
    profiles::{self, Invocation, Plan},
    router::{
        advisory, profiler,
        scorer::{self, ScoringContext},
    },
    storage::Store,
    types::*,
};
use anyhow::{Result, bail, ensure};
use futures::{StreamExt, stream};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug, Serialize)]
pub struct DiscoveryFailure {
    pub agent: String,
    pub error: String,
    #[serde(skip)]
    pub kind: ErrorKind,
    /// The agent's CLI is not installed (an unused preset rather than a problem).
    #[serde(skip)]
    pub missing: bool,
    /// Only make this a message if discovery actually blocks the seat.
    #[serde(skip)]
    pub(crate) login_at: Option<i64>,
}
pub async fn discover(
    config: &Config,
    root: &Path,
    store: &Store,
    only_agent: Option<&str>,
    permission: PermissionMode,
) -> Result<(Vec<Client>, Vec<DiscoveryFailure>)> {
    // A listing starts no MCP server: nothing is going to call its tools.
    discover_agents(
        config,
        root,
        store,
        only_agent,
        permission,
        None,
        None,
        true,
        None,
        false,
        &[],
        None,
        &Default::default(),
    )
    .await
}
/// Execution discovery: routing-only advisers are never started here. `peer` names every
/// session it starts in the mailbox (a collaboration role or pipeline phase).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn discover_as(
    config: &Config,
    root: &Path,
    store: &Store,
    only_agent: Option<&str>,
    permission: PermissionMode,
    events: Option<crate::acp::EventSink>,
    model: Option<&str>,
    peer: Option<&str>,
    read_only: bool,
    mcp: &[crate::config::McpServerConfig],
    request: &str,
) -> Result<(Vec<Client>, Vec<DiscoveryFailure>)> {
    discover_agents(
        config,
        root,
        store,
        only_agent,
        permission,
        events,
        model,
        false,
        peer,
        read_only,
        mcp,
        None,
        &crate::router::mcp_intent::Restrictions::parse(request),
    )
    .await
}
/// The note a turn waiting for its sandbox VM is given; the window draws its live line from it.
pub const SANDBOX_STARTING: &str = "starting the sandbox VM (it stops itself when unused)…";

#[allow(clippy::too_many_arguments)]
async fn discover_agents(
    config: &Config,
    root: &Path,
    store: &Store,
    only_agent: Option<&str>,
    permission: PermissionMode,
    events: Option<crate::acp::EventSink>,
    model: Option<&str>,
    include_advisers: bool,
    peer: Option<&str>,
    read_only: bool,
    mcp: &[crate::config::McpServerConfig],
    resume: Option<ResumeSession<'_>>,
    limits: &crate::router::mcp_intent::Restrictions,
) -> Result<(Vec<Client>, Vec<DiscoveryFailure>)> {
    let runtime = store.runtime()?;
    let timeout = Duration::from_secs(config.scheduler.discovery_timeout_secs);
    // Read at most a day old: what a model offers changes with the agent's releases.
    let known = if model.is_none() && !include_advisers {
        discovery::known(store.data_dir())
    } else {
        Default::default()
    };
    let known = &known;
    let mut failures = Vec::new();
    let mut configs = Vec::new();
    // In a sandboxed project the agents are the image's, so nothing about this machine's
    // installs decides whether one can run; routing advisers stay here, where they see nothing.
    let placement = crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)?;
    let stage = |stage| {
        if let Some(events) = &events {
            let _ = events.send(crate::acp::ExecutionEvent::Progress(
                crate::acp::Progress::Stage(stage),
            ));
        }
    };
    if let Some(placement) = &placement {
        stage(crate::acp::Stage::Sandbox);
        placement.ready_then(&config.sandbox, store.data_dir(), || {
            if let Some(events) = &events {
                let _ = events.send(crate::acp::ExecutionEvent::Progress(
                    crate::acp::Progress::Note(SANDBOX_STARTING.to_owned()),
                ));
            }
        })?;
    }
    stage(crate::acp::Stage::Agents);
    for agent in config.agents.iter().filter(|a| {
        a.enabled && (include_advisers || !a.routing_only) && only_agent.is_none_or(|id| id == a.id)
    }) {
        let inside =
            placement.as_ref().is_some_and(|p| p.mode.agent_inside()) && !agent.routing_only;
        let availability = discovery::inspect(agent, &config.discovery, store.data_dir());
        if !inside && !matches!(availability.status, "ready" | "adapter_required") {
            failures.push(DiscoveryFailure {
                agent: agent.id.clone(),
                kind: ErrorKind::Unavailable,
                missing: availability.status == "not_installed",
                login_at: None,
                error: availability
                    .detail
                    .unwrap_or_else(|| availability.status.into()),
            });
        } else if !quota::available(&runtime, &agent.id, "*", now()) {
            failures.push(DiscoveryFailure {
                agent: agent.id.clone(),
                kind: quota::cooldown_reason(&runtime, &agent.id, "*", now()),
                error: "agent/account is in cooldown".into(),
                missing: false,
                login_at: None,
            });
        } else {
            configs.push(agent.clone());
        }
    }
    // With nobody else to hand the work to, a slow start is waited out rather than failing the
    // request: Claude Code alone took 20 to 54 s to answer one word when its servers were slow
    // (measured 2026-12-23), and every request died at the usual limit.
    let timeout = if configs.len() == 1 {
        timeout * 3
    } else {
        timeout
    };
    let mut results = stream::iter(configs.into_iter().map(|agent| {
        let events = events.clone();
        let mut mcp = mcp.to_vec();
        // Runner mode: the agent runs here and reaches the project's runtime through the
        // sandbox's tools.
        if let Some(_runner) = placement
            .as_ref()
            .filter(|p| p.mode == crate::sandbox::Mode::Runner && !agent.routing_only)
            && let Ok(server) =
                crate::sandbox::runner::server(&config.sandbox, store.data_dir(), root)
        {
            mcp.push(server);
        }
        let placement = placement
            .as_ref()
            .filter(|p| p.mode.agent_inside() && !agent.routing_only);
        async move {
            let launch = match placement {
                Some(placement) => match placement.launch(config, store.data_dir(), &agent) {
                    Ok(launch) => launch,
                    Err(error) => {
                        return (
                            agent,
                            Err(AgentError::new(ErrorKind::Configuration, error.to_string())),
                        );
                    }
                },
                None => {
                    match discovery::prepare(&agent, &config.discovery, store.data_dir()).await {
                        Ok(launch) => launch,
                        Err(error) => return (agent, Err(error)),
                    }
                }
            };
            // A direct resume moves the load into discovery. Keep its request time in
            // addition to the startup budget that discovery already had.
            let startup_budget = if resume.is_some() {
                timeout.saturating_mul(2)
            } else {
                timeout
            };
            let result = tokio::time::timeout(
                startup_budget,
                Client::start_named_with_resume(
                    launch,
                    root,
                    permission,
                    timeout,
                    events,
                    model,
                    peer,
                    read_only,
                    mcp,
                    resume,
                    crate::acp::Seen {
                        roster_only: !include_advisers,
                        ..known
                            .get(&agent.id)
                            .filter(|known| {
                                // A failed probe is retried soon. Roster exclusions did not fail.
                                let ttl = if known.models.len() == known.offered.len() {
                                    SEEN_SECS
                                } else {
                                    300
                                };
                                (0..ttl).contains(&now().saturating_sub(known.at))
                                    && known.covers(&agent, None)
                            })
                            .map(|known| crate::acp::Seen {
                                models: &known.seen,
                                offered: &known.offered,
                                identity: &known.identity,
                                ..Default::default()
                            })
                            .unwrap_or_default()
                    },
                    limits.clone(),
                ),
            )
            .await
            .unwrap_or_else(|_| {
                Err(AgentError::new(
                    ErrorKind::Timeout,
                    "agent discovery timed out",
                ))
            });
            (agent, result)
        }
    }))
    .buffer_unordered(4);
    let mut clients = Vec::new();
    while let Some((agent, result)) = results.next().await {
        match result {
            Ok(client) => {
                save_quota(store, &client)?;
                clients.push(client);
            }
            Err(error) => {
                let login_at = update_failure(store, &agent.id, model.unwrap_or("*"), &error)?;
                failures.push(DiscoveryFailure {
                    agent: agent.id,
                    error: error.to_string(),
                    kind: error.kind,
                    missing: false,
                    login_at,
                });
                // A stop during session/new or session/load applies to the request,
                // including adapters already ready and probes still in flight.
                if !include_advisers && error.kind.stops_turn() {
                    return Ok((Vec::new(), failures));
                }
            }
        }
    }
    if model.is_none() && clients.iter().any(|client| !client.from_memory) {
        if let Err(error) =
            discovery::remember_clients(store.data_dir(), &clients, &config.agents, now())
        {
            tracing::debug!(%error, "could not save model discovery");
        }
        crate::research::spawn_if_due(config, store.data_dir());
        crate::harness::detect::spawn_if_due(config, store.data_dir());
    }
    clients.sort_by(|a, b| a.config.id.cmp(&b.config.id));
    failures.sort_by(|a, b| a.agent.cmp(&b.agent));
    Ok((clients, failures))
}
pub(crate) fn save_quota(store: &Store, client: &Client) -> Result<()> {
    if let Some(observation) = client.quota() {
        let model = observation.model.as_deref().unwrap_or("*");
        store.update_runtime(&client.config.id, model, |state| {
            quota::observe(state, &observation, now())
        })?;
    }
    Ok(())
}
pub(crate) fn update_failure(
    store: &Store,
    agent: &str,
    model: &str,
    error: &AgentError,
) -> Result<Option<i64>> {
    // A fresh login can fix this immediately. Never block a reauthenticated
    // account on a timer, or clear a real quota window to let it back in.
    if error.kind == ErrorKind::Authentication {
        return store.observe_login(agent).map(Some);
    }
    if error.kind.stops_turn() {
        return Ok(None);
    }
    // A limit met on a model whose own pool is spent (Claude's Fable week) is that model's: the
    // account's other models have not been shown to be out of anything.
    let tier_spent = error.kind == ErrorKind::RateLimit
        && store
            .runtime()
            .is_ok_and(|map| quota::tier_limited(&map, agent, model, now()));
    // An upstream that is not there is every model behind it: an agent in front of many
    // (`lmstudio/…` beside `opencode/…`) has the rest of its models, and none of that one's.
    if error.model_scoped
        && error.kind == ErrorKind::Unavailable
        && let Some(upstream) = quota::upstream(model)
    {
        let key = format!("{}{upstream}", quota::UPSTREAM);
        store.update_runtime(agent, &key, |state| quota::fail(state, error, now()))?;
    }
    let scope = if error.model_scoped
        || tier_spent
        || !matches!(error.kind, ErrorKind::RateLimit | ErrorKind::Unavailable)
    {
        model
    } else {
        "*"
    };
    store.update_runtime(agent, scope, |state| quota::fail(state, error, now()))?;
    Ok(None)
}
pub(crate) fn update_success(store: &Store, agent: &str, model: &str) -> Result<()> {
    let upstream = quota::upstream(model).map(|u| format!("{}{u}", quota::UPSTREAM));
    for scope in ["*", model].into_iter().chain(upstream.as_deref()) {
        store.update_runtime(agent, scope, |state| {
            // A concurrent run may have observed a new limit. Keep its active cooldown.
            if state.available(now()) {
                quota::succeed(state, now());
            }
        })?;
    }
    Ok(())
}

pub struct RunOptions {
    pub task: String,
    pub overrides: Overrides,
    /// Already classified by the caller (the console classifies before it decides seats and
    /// phases). Passed on so one turn is classified once and every decision reads the same
    /// answer, rather than the scheduler asking again about text the console rewrote.
    pub descriptor: Option<TaskDescriptor>,
    /// Assignment text for tool and skill selection, before team instructions are added.
    pub routing_request: Option<String>,
    /// What to ask of the model for this run, where it is a part of the task rather than the
    /// whole of it: the phase that carries out a settled plan asks less than the phase that
    /// arrives at one. `None` asks for the task's own complexity. It reaches the scorer and
    /// stops there; the record keeps the task's complexity, so the learning strata are not
    /// split by which phase a run happened to be.
    pub difficulty: Option<Complexity>,
    pub dry_run: bool,
    pub json: bool,
    pub resume: Option<String>,
    pub permission: PermissionMode,
    /// A chat message: report progress as events instead of stderr, send the text as typed,
    /// evaluate only when files changed, and never hand a finished turn to another agent.
    pub interactive: bool,
    /// Files the message carries (images and documents).
    pub attachments: Vec<Attachment>,
    /// Names this run's agent session in the mailbox (a collaboration role, say).
    pub peer: Option<String>,
    /// Run the evaluator's checks once the agent finishes.
    pub verify: bool,
    /// Refuse this run the tools that would change the workspace (an advisory role).
    pub read_only: bool,
    /// Where this run chooses among the seats of one turn; it waits for the seats before it.
    pub place: Option<crate::mailbox::Place>,
    /// The seat this run fills in the conversation store. `None` records nothing, which is
    /// what an adviser, a classifier and `activity.enabled = false` all are.
    pub seat: Option<crate::activity::SeatRef>,
    /// Who answers a permission request that nothing on the event stream is listening for.
    pub answerer: crate::activity::recorder::Answerer,
    /// A seat that outlives the turn that started it: the user stops it by name, so the
    /// process's interrupt (Esc on the lead's turn) does not reach it.
    pub background: bool,
    /// Long-running work (the persistent level): routed to a level that keeps working where a
    /// model offers one, and stopped only when it has gone quiet for `persist_idle_secs`, or
    /// at `persist_total_secs`, never at `prompt_timeout_secs` after it began.
    pub persist: bool,
    /// What the person sends while this turn runs, handed to an agent that takes it.
    pub steering: Option<std::sync::Arc<crate::acp::Steering>>,
    /// With `resume`: the session is kept and the model and its reasoning level are chosen
    /// again for this task among the session's agent's models, then set in the loaded session.
    /// Without it a resumed run is pinned to the model the session was recorded on. A level
    /// asked for by name keeps the model, since a ladder is one model's.
    pub refit: bool,
}
#[derive(Debug, Serialize)]
pub struct RoutePlan {
    pub descriptor: TaskDescriptor,
    pub candidates: Vec<ExecutionCandidate>,
    pub discovery_failures: Vec<DiscoveryFailure>,
    pub execution: profiles::Preview,
    pub staffing: crate::router::staffing::Staffing,
    pub profile_blocks: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_at: Option<i64>,
}

pub async fn run(
    config: &Config,
    policies: &Registry,
    store: &Store,
    root: &Path,
    options: RunOptions,
) -> Result<u8> {
    run_with_events(config, policies, store, root, options, None).await
}
pub async fn run_with_events(
    config: &Config,
    policies: &Registry,
    store: &Store,
    root: &Path,
    options: RunOptions,
    events: Option<crate::acp::EventSink>,
) -> Result<u8> {
    run_turn(config, policies, store, root, options, events, &mut None).await
}

const SEEN_SECS: i64 = 24 * 60 * 60;

/// The session an execution ran in, so a conversation can continue it.
#[derive(Debug, Clone)]
pub struct Continuation {
    pub session: SessionRecord,
    /// The run this turn recorded, so what the user does next can be added to it.
    pub run_id: String,
    /// The agent advertised `session/load`.
    pub loadable: bool,
    /// Session modes the agent offers for this model (its own approval modes).
    pub modes: Vec<String>,
    /// The reasoning levels this model offers, so a conversation can move one rung when it is
    /// asked to think harder or to hurry without starting another session.
    pub efforts: Vec<String>,
    /// The person asked, in words, for more thought: the model and level they got stay until
    /// they say otherwise, rather than being chosen again for each task.
    pub kept: bool,
}

/// Like `run_with_events`, also reporting the last recorded execution session.
pub async fn run_turn(
    config: &Config,
    policies: &Registry,
    store: &Store,
    root: &Path,
    options: RunOptions,
    events: Option<crate::acp::EventSink>,
    continuation: &mut Option<Continuation>,
) -> Result<u8> {
    let mut turn = Turn::default();
    let result = run_tracked(config, policies, store, root, options, events, &mut turn).await;
    *continuation = turn.continuation;
    result
}

/// An isolated assignment ended without delivering the requested work.
pub(crate) const INCOMPLETE_EXIT: u8 = 3;

/// The seat that owns this work also owns its interruption. Another seat or
/// process finishing at the same time cannot change this turn's outcome.
#[derive(Default)]
pub(crate) struct Turn {
    pub(crate) isolated_worktree: bool,
    pub(crate) scoped_writer: bool,
    pub(crate) parallel_requested: bool,
    /// The model whose work this seat reads: another one as strong is taken where it costs
    /// about the same (`scorer::other_eyes`).
    pub(crate) written_by: Option<String>,
    pub(crate) inherited_mcp: crate::router::mcp_intent::Restrictions,
    pub continuation: Option<Continuation>,
    pub interrupt: Option<crate::interrupt::Since>,
    pub interruption: Option<ErrorKind>,
    pub user_interrupted: bool,
    pub user_followup_pending: bool,
    /// The person's selectors, before chat adds defaults from a loaded session.
    pub lead_overrides: Option<Overrides>,
    /// Failed lead routes belong to this request, including its report wakes.
    pub retired: BTreeSet<(String, String)>,
    pub pause_reports: bool,
    pub unfinished: context::Handoff,
    pub quota_reset: Option<i64>,
    /// A loaded session already has this history. Only its replacement needs a copy.
    pub history: Option<String>,
    pub step: bool,
    /// Leave the agent running for the conversation's next turn (`warm`).
    pub keep_warm: bool,
    /// This is the conversation's own session, so what it leaves running outlives it.
    pub own: bool,
    pub warm: Option<warm::Parked>,
}

pub(crate) async fn run_tracked(
    config: &Config,
    policies: &Registry,
    store: &Store,
    root: &Path,
    options: RunOptions,
    events: Option<crate::acp::EventSink>,
    turn: &mut Turn,
) -> Result<u8> {
    // With a seat to fill, everything this run emits passes through the store on its way to
    // the caller. Without one nothing is written, which is what an adviser, a classifier and
    // `activity.enabled = false` all are.
    let recorded_seat = options.seat.clone();
    let tee = recorded_seat.as_ref().map(|seat| {
        crate::activity::recorder::Tee::start(
            seat.store.clone(),
            crate::activity::recorder::Seat::from(seat),
            config.activity.thinking,
            events.clone(),
            // Nothing is listening: this run's reply belongs on stdout, as it did before the
            // store sat in the path.
            events.is_none(),
            options.answerer,
        )
    });
    let downstream = match &tee {
        Some(tee) => Some(tee.sink()),
        None => events,
    };
    let result = run_recorded(
        config,
        policies,
        store,
        root,
        options,
        downstream,
        turn,
        tee.as_ref(),
    )
    .await;
    // A turn is not over until its last row is written, or a client reading the store would
    // see a conversation that stops mid-sentence.
    if let Some(tee) = tee {
        tee.finish().await;
    }
    // An ACP end_turn can precede a lengthy check or a replacement. Only the
    // scheduler's final verdict closes this seat, after the recorder drains.
    if let Some(seat) = recorded_seat {
        use crate::activity::SeatState;
        let state = match result {
            Ok(0) => SeatState::Done,
            Ok(130) => SeatState::Cancelled,
            _ => SeatState::Failed,
        };
        if let Err(error) = seat
            .store
            .lock()
            .expect("activity store")
            .seat_state(&seat.seat, state)
        {
            tracing::debug!(%error,"final seat state not recorded");
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_recorded(
    config: &Config,
    policies: &Registry,
    store: &Store,
    root: &Path,
    mut options: RunOptions,
    events: Option<crate::acp::EventSink>,
    turn: &mut Turn,
    tee: Option<&crate::activity::recorder::Tee>,
) -> Result<u8> {
    ensure!(!options.task.trim().is_empty(), "task must not be empty");
    ensure!(
        options.task.len() <= 1_048_576,
        "task exceeds the 1 MiB input limit"
    );
    let loud = !options.interactive;
    // Every wait below hears an interrupt that came since this run began, including one that
    // arrived while nothing was waiting.
    let since = if options.background {
        crate::interrupt::never()
    } else {
        turn.interrupt.unwrap_or_else(crate::interrupt::mark)
    };
    if since.interrupted() {
        return Ok(130);
    }
    let writing_lead = config.adaptive.project_team && team::writing_lead(&options);
    let initial_head =
        (turn.isolated_worktree && options.interactive && !options.dry_run && !options.read_only)
            .then(|| team::clean_head(root))
            .flatten();
    // A restored session can supply defaults, but it cannot grant permission to
    // discard a route, mode or reasoning selector explicitly given for this turn.
    let requested_overrides = turn
        .lead_overrides
        .clone()
        .unwrap_or_else(|| options.overrides.clone());
    let mut report = |progress: Progress| {
        if let Some(events) = &events {
            let _ = events.send(ExecutionEvent::Progress(progress));
        }
    };
    let offline = config.discovery.offline;
    ensure!(
        !offline || options.dry_run,
        "offline discovery requires a dry run"
    );
    if !offline && config.quota.refresh_before_run {
        // A pinned preview or an exact agent/model run cannot route to a
        // different account and asks no ACP adviser to choose one.
        let only = options
            .overrides
            .agent
            .as_deref()
            .filter(|_| options.dry_run || options.overrides.model.is_some());
        let behind = options.interactive
            && !options.dry_run
            && crate::quota_sources::refresh_behind(config, store, only)?;
        let results = if behind {
            vec![]
        } else {
            tokio::select! {
                result = crate::quota_sources::refresh_for_run(config, store, only) => result?,
                _ = since.wait() => return Ok(130),
            }
        };
        for result in results.iter().filter(|r| loud && r.status == "unavailable") {
            eprintln!(
                "Quota {}: {}; retaining unexpired observations",
                result.agent,
                result.detail.as_deref().unwrap_or("unknown")
            );
        }
    }
    let repository_id = store.repository_id(root)?;
    let mut descriptor = match options.descriptor.take() {
        Some(descriptor) => descriptor,
        None => {
            let mut descriptor = profiler::profile(&options.task, root);
            // Classification exists to choose. A read-only seat is handed a prompt Orochi
            // wrote for it; a dry run is an inspection; and a route pinned to one agent and
            // model has nothing left to decide, so none of them may start an agent to ask.
            let pinned = options.overrides.agent.is_some() && options.overrides.model.is_some();
            let decided = options.dry_run || pinned;
            // A decision model starts no agent, so a dry run shows what it would decide.
            if options.dry_run && !offline && !options.read_only && !pinned {
                crate::decision::refine(
                    config,
                    policies,
                    store,
                    root,
                    &options.task,
                    &mut descriptor,
                    &mut report,
                )
                .await;
            }
            if !options.read_only && !decided {
                crate::router::classifier::refine(
                    config,
                    policies,
                    store,
                    root,
                    &options.task,
                    &mut descriptor,
                    |progress| {
                        // A one-shot run has no event sink to show what was just remembered.
                        if loud && let Progress::Note(note) = &progress {
                            eprintln!("{note}");
                        }
                        report(progress)
                    },
                )
                .await;
            }
            descriptor
        }
    };
    let previous = store.sessions(Some(&repository_id))?;
    let mut held: Option<(String, String)> = None;
    if let Some(id) = &options.resume {
        let record =
            store.resume_session(&repository_id, id, options.overrides.agent.as_deref())?;
        ensure!(
            options
                .overrides
                .model
                .as_ref()
                .is_none_or(|m| m == &record.model),
            "resume model differs from the recorded session"
        );
        options.overrides.agent = Some(record.agent.clone());
        held = Some((record.agent.clone(), record.model.clone()));
        if !options.refit || options.overrides.reasoning.is_some() {
            options.overrides.model = Some(record.model.clone());
            // The previous effort is a default. An explicit flag, then a rule for
            // this request, take precedence even when we keep the recorded model.
            if options.overrides.reasoning.is_none()
                && Plan::matching(
                    config,
                    &descriptor,
                    &record.agent,
                    &record.model,
                    options.read_only,
                )
                .effort_rule()
                .is_none()
            {
                options.overrides.reasoning = record.reasoning.clone();
            }
            // The console carries a mode the person chose itself; any other follows from the
            // approval in force now, not from what an earlier turn ran in.
            if options.overrides.mode.is_none() && !options.interactive {
                let full = config
                    .agents
                    .iter()
                    .find(|a| a.id == record.agent)
                    .and_then(crate::harness::of)
                    .and_then(|harness| harness.unattended_mode.clone());
                options.overrides.mode = record.mode.clone().filter(|mode| {
                    options.permission == PermissionMode::Allow || Some(mode) != full.as_ref()
                });
            }
        }
    }
    if loud {
        eprintln!(
            "Profiling: {} / {} / {}",
            descriptor.task_type,
            descriptor.language,
            descriptor.complexity.key()
        );
    }
    let choices = crate::mcp::choices(store.data_dir(), &repository_id);
    let mut inventory = crate::mcp::Inventory::resolve(&config.mcp, root, &choices);
    let routing_request = options.routing_request.as_deref().unwrap_or(&options.task);
    let mut mcp_limits = turn.inherited_mcp.clone();
    mcp_limits.extend(crate::router::mcp_intent::Restrictions::parse(
        routing_request,
    ));
    inventory.focus_with_limits(config, &descriptor, routing_request, &mcp_limits);
    let vault = crate::mcp::oauth::Vault::new(store.data_dir(), &config.mcp);
    let notify = |note: String| {
        if loud {
            eprintln!("{note}");
        } else if let Some(events) = &events {
            let _ = events.send(ExecutionEvent::Progress(Progress::Note(note)));
        }
    };
    let mut direct_servers = None;
    let mut direct_meta = None;
    if !options.dry_run
        && options.resume.is_some()
        && let Some(agent) = options.overrides.agent.as_deref()
        && Plan::can_load_directly(
            config,
            &descriptor,
            agent,
            options.overrides.model.as_deref(),
            options.read_only,
        )
    {
        let plan = Plan::resolve(
            config,
            &descriptor,
            agent,
            options.overrides.model.as_deref().unwrap_or_default(),
            options.read_only,
        );
        direct_servers = Some(tokio::select! {
            result = inventory.authorize(&plan, root, &vault, None, notify) => result,
            _ = since.wait() => return Ok(130),
        });
        direct_meta = plan.meta;
    }
    let direct_resume = options
        .resume
        .as_deref()
        .zip(direct_servers.as_deref())
        .map(|(id, servers)| ResumeSession {
            id,
            servers,
            meta: direct_meta.as_ref(),
        });
    let mut cached = Vec::new();
    // The agent this conversation left waiting, where this turn would start the same one.
    let waiting = turn.warm.take().and_then(|parked| {
        let resume = direct_resume.as_ref()?;
        let id = options.overrides.agent.as_deref()?;
        let agent = config.agents.iter().find(|a| a.id == id && a.enabled)?;
        let runtime = store.runtime().ok()?;
        if !quota::available(&runtime, id, "*", now()) {
            return None;
        }
        let terms = warm::terms(agent, root, &options, &mcp_limits, direct_meta.clone());
        parked.adopt(resume.id, &terms, resume.servers, events.clone())
    });
    let (mut clients, mut failures) = if let Some(client) = waiting {
        (vec![client], vec![])
    } else if offline {
        let mut known = discovery::known(store.data_dir());
        let sandboxed = crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)?
            .is_some_and(|p| p.mode.agent_inside());
        let mut failures = Vec::new();
        for agent in config.agents.iter().filter(|a| {
            a.enabled
                && !a.routing_only
                && options
                    .overrides
                    .agent
                    .as_ref()
                    .is_none_or(|id| id == &a.id)
        }) {
            let Some(saved) = known.remove(&agent.id).filter(|k| {
                !k.seen.is_empty()
                    && k.sandboxed == sandboxed
                    && k.covers(agent, options.overrides.model.as_deref())
            }) else {
                failures.push(DiscoveryFailure {
                    agent: agent.id.clone(),
                    kind: ErrorKind::Unavailable,
                    missing: true,
                    error: "no saved capabilities for this environment".into(),
                    login_at: None,
                });
                continue;
            };
            let mut agent = agent.clone();
            agent.sandboxed = sandboxed;
            cached.push((
                agent,
                crate::acp::Capabilities {
                    models: saved.seen,
                    mcp: saved.mcp,
                    declared: saved.declared,
                    ..Default::default()
                },
                saved.at,
            ));
        }
        ensure!(
            !cached.is_empty(),
            "no saved ACP capabilities for this selection; run orochi agents --discover first"
        );
        (vec![], failures)
    } else {
        let held = || {
            if loud {
                eprintln!("Waiting for free memory: other agents are using it.");
            }
            report(Progress::Stage(crate::acp::Stage::Memory));
        };
        tokio::select! {
            biased;
            _ = since.wait() => return Ok(130),
            _ = crate::resources::admit(config, store.data_dir(), !options.background, held) => {}
        }
        tokio::select! {
            biased;
            _ = since.wait() => return Ok(130),
            result = discover_agents(config, root, store, options.overrides.agent.as_deref(), options.permission, events.clone(), options.overrides.model.as_deref(), false, options.peer.as_deref(), options.read_only, &[], direct_resume, &mcp_limits) => result?,
        }
    };
    let report_failures = |failures: &[DiscoveryFailure]| {
        for failure in failures {
            if loud {
                eprintln!("Unavailable: {}: {}", failure.agent, failure.error);
            } else if !failure.missing {
                report(Progress::Unavailable {
                    agent: failure.agent.clone(),
                    error: failure.error.clone(),
                });
            }
        }
    };
    if !options.dry_run {
        report_failures(&failures);
        if let Some(stop) = failures.iter().find(|f| f.kind.stops_turn()) {
            turn.interruption = Some(stop.kind);
            return Ok(130);
        }
    }
    let mut limits = quota::Limits::default();
    limits.discovered(&failures);
    let mut attempted = BTreeSet::new();
    let mut retryable = BTreeSet::new();
    let mut failed_agents = BTreeSet::new();
    let mut failed_models = turn.retired.clone();
    let mut spare_model_agents: Vec<String> = Vec::new();
    let mut previous_agent: Option<String> = None;
    let mut replacement = None;
    let mut initial_tree = None;
    // The session an attempt broke off in, by agent: a retry on that agent carries on in it
    // where the agent can load one, with what it had read and done, instead of starting over.
    let mut carry: Option<(String, String, &'static str)> = None;
    let mut envelope = None;
    let task_id = uuid::Uuid::new_v4().to_string();
    let mut last_failure = None;
    let catalog = profiles::Catalog::new(root);
    // A conversation may pass a step to each available agent once, even
    // where the budget for retries on the same route is one. There is one
    // workspace lock, event stream, seat and telemetry task for all of them.
    let retries = config.scheduler.max_attempts;
    let limit = if options.interactive {
        retries.max(config.agents.len())
    } else {
        retries
    };
    let mut attempts = 0;
    loop {
        if since.interrupted() {
            return Ok(130);
        }
        if attempts >= limit {
            break;
        }
        if replacement.is_none()
            && options.interactive
            && previous_agent.is_some()
            && options.overrides.agent.is_some()
        {
            // A loaded session only discovered its own agent. Defer probing
            // alternatives until it actually fails. No session ID, mode,
            // reasoning selector or MCP authorization follows it across.
            let mut others = config.clone();
            for agent in &mut others.agents {
                agent.enabled &= !failed_agents.contains(&agent.id);
            }
            options.overrides = Overrides::default();
            options.resume = None;
            options.refit = false;
            held = None;
            direct_servers = None;
            descriptor.handover = None;
            carry = None;
            for client in &mut clients {
                client.stop().await;
            }
            (clients, failures) = tokio::select! {
                biased;
                _ = since.wait() => return Ok(130),
                result = discover_agents(&others, root, store, None, options.permission, events.clone(), None, false, options.peer.as_deref(), options.read_only, &[], None, &mcp_limits) => result?,
            };
            limits.discovered(&failures);
            report_failures(&failures);
            if let Some(stop) = failures.iter().find(|f| f.kind.stops_turn()) {
                turn.interruption = Some(stop.kind);
                return Ok(130);
            }
        }
        let attempt = attempts;
        let runtime = store.runtime()?;
        // Remove rejected routes before scoring. A rejected model must not mask
        // an eligible alternative through the scorer's occupancy or reserve rules.
        let filtering = replacement.is_some() || !turn.retired.is_empty();
        let handoff_caps: Vec<_> = if filtering {
            clients
                .iter()
                .filter(|client| !failed_agents.contains(&client.config.id))
                .map(|client| {
                    let mut caps = client.capabilities.clone();
                    caps.models.retain(|model| {
                        !failed_models.contains(&(client.config.id.clone(), model.model.clone()))
                    });
                    (&client.config, caps)
                })
                .collect()
        } else {
            Vec::new()
        };
        let refs: Vec<_> = if filtering {
            handoff_caps
                .iter()
                .map(|(agent, caps)| (*agent, caps))
                .collect()
        } else {
            clients
                .iter()
                .map(|c| (&c.config, &c.capabilities))
                .chain(cached.iter().map(|(agent, caps, _)| (agent, caps)))
                .collect()
        };
        if let Some(place) = &options.place {
            tokio::select! {
                _ = place.turn() => {}
                _ = since.wait() => return Ok(130),
            }
        }
        let mut taken = crate::mailbox::busy_routes(options.peer.as_deref());
        let busy: Vec<String> = taken.iter().map(|(agent, _)| agent.clone()).collect();
        // Another model is another pair of eyes for a seat that reads. Parts written side by side
        // each take the model that fits: spread for variety, one batch of four ran on two Opus
        // and a Fable where Sonnet scored the same (measured 2026-12-23).
        if turn.isolated_worktree {
            taken.clear();
        }
        let mut profile_blocks = BTreeSet::new();
        let mut score = |overrides: &Overrides| {
            scorer::for_execution(
                &refs,
                &ScoringContext {
                    task: &descriptor,
                    overrides,
                    config,
                    policies,
                    store,
                    runtime: &runtime,
                    sessions: &previous,
                    root,
                    time: now(),
                    busy: &busy,
                    taken: &taken,
                    difficulty: options.difficulty,
                    persist: options.persist,
                    held: held.as_ref().filter(|_| options.refit),
                },
                &inventory.servers,
                options.read_only,
                options.permission,
                &mut profile_blocks,
            )
        };
        let mut ranked = score(&options.overrides)?;
        if attempt == 0
            && let Some(writer) = &turn.written_by
        {
            scorer::other_eyes(&mut ranked, writer, policies);
        }
        // A session mode carried over from an earlier turn may not exist for this model.
        if replacement.is_none()
            && !((turn.isolated_worktree || filtering) && requested_overrides.mode.is_some())
            && ranked.is_empty()
            && !refs.is_empty()
            && options.overrides.mode.take().is_some()
        {
            if loud {
                eprintln!("The chosen mode is unavailable here; continuing without it.");
            } else {
                report(Progress::Unavailable {
                    agent: "mode".into(),
                    error: "not available for this model; continuing without it".into(),
                });
            }
            ranked = score(&options.overrides)?;
        }
        if !ranked.is_empty() && !options.dry_run && attempt == 0 {
            for reason in &profile_blocks {
                if let Some((_, requirement)) = reason.split_once(" requires MCP server ")
                    && let Some((name, _)) = requirement.split_once(" (")
                    && !mcp_limits.allows(name)
                {
                    notify(format!("{reason} · excluded by this request"));
                }
            }
        }
        // Different reasoning or mode selectors cannot repair a rejected model.
        if !failed_models.is_empty() {
            ranked.retain(|c| !failed_models.contains(&(c.agent.clone(), c.model.clone())));
        }
        // A configured replacement may not be installed, or may fail the
        // task's profile/MCP gates. Only then reopen an account known to
        // offer another model. Never restart the rejected model itself.
        if ranked.is_empty()
            && let Some(agent) = spare_model_agents.pop()
        {
            let (mut reopened, unavailable) = tokio::select! {
                biased;
                _ = since.wait() => return Ok(130),
                result = discover_agents(config, root, store, Some(&agent), options.permission, events.clone(), options.overrides.model.as_deref(), false, options.peer.as_deref(), options.read_only, &[], None, &mcp_limits) => result?,
            };
            report_failures(&unavailable);
            if let Some(stop) = unavailable.iter().find(|f| f.kind.stops_turn()) {
                turn.interruption = Some(stop.kind);
                return Ok(130);
            }
            limits.discovered(&unavailable);
            failures.extend(unavailable);
            clients.append(&mut reopened);
            continue;
        }
        // Also applies to the second discovery, when a pinned conversation
        // has just run out of room. A connected but ineligible client (e.g.
        // missing a required MCP server) cannot take over the work.
        // Do not put that conversation to sleep behind the original limit.
        if !options.dry_run
            && !matches!(replacement, Some(Replacement::Unfinished { .. }))
            && ranked.is_empty()
            && failures.iter().any(|f| f.kind == ErrorKind::Authentication)
        {
            turn.interruption = Some(ErrorKind::Authentication);
            for failure in &failures {
                crate::login::Notice::record(
                    options.seat.as_ref(),
                    &failure.agent,
                    failure.login_at,
                );
            }
            bail!("no eligible execution candidate · sign in with /login or orochi login");
        }
        if ranked.is_empty() && !options.dry_run && attempt == 0 && previous_agent.is_none() {
            for client in &clients {
                limits.offered(client, options.overrides.model.as_deref());
            }
            let reset = limits.wake(config, &runtime, now());
            let pinned = options.overrides.agent.as_deref();
            let pinned_reset = pinned.and_then(|id| limits.agent_reset(id, &runtime, now()));
            let first = failures.iter().find(|f| pinned == Some(&f.agent));
            if !loud && let Some(f) = first.filter(|f| f.missing) {
                report(Progress::Unavailable {
                    agent: f.agent.clone(),
                    error: f.error.clone(),
                });
            }
            if let Some(agent) = pinned.filter(|id| {
                options.interactive
                    && config
                        .agents
                        .iter()
                        .any(|a| a.id == *id && !a.routing_only && a.enabled)
                    && (first.is_some()
                        || held.is_some()
                        || pinned_reset.is_some()
                        || !profile_blocks.is_empty())
            }) {
                let model = options
                    .overrides
                    .model
                    .as_deref()
                    .or_else(|| held.as_ref().map(|(_, model)| model.as_str()))
                    .unwrap_or("*");
                let kind = first.map(|f| f.kind).unwrap_or_else(|| {
                    if pinned_reset.is_some() {
                        ErrorKind::RateLimit
                    } else if !quota::available(&runtime, agent, model, now()) {
                        quota::cooldown_reason(&runtime, agent, model, now())
                    } else {
                        ErrorKind::Configuration
                    }
                });
                previous_agent = Some(agent.to_owned());
                failed_agents.insert(agent.to_owned());
                turn.interruption = Some(kind);
                continue;
            }
            if reset.is_some()
                || clients.is_empty() && failures.iter().any(|f| f.kind == ErrorKind::RateLimit)
            {
                turn.interruption = Some(ErrorKind::RateLimit);
                turn.quota_reset = reset;
                if options.interactive {
                    return Ok(1);
                }
            }
        }
        if ranked.iter().any(|c| !failed_agents.contains(&c.agent)) || attempt >= retries {
            ranked.retain(|c| !failed_agents.contains(&c.agent));
        }
        if ranked.iter().any(|c| !attempted.contains(&c.id)) {
            ranked.retain(|c| !attempted.contains(&c.id));
        } else {
            ranked.retain(|c| retryable.contains(&c.id));
            let wait = config
                .scheduler
                .retry_wait_secs
                .saturating_mul(attempt as u64);
            if !ranked.is_empty() && wait > 0 {
                let note = format!("the attempt broke off · trying again in {wait}s");
                if loud {
                    eprintln!("{note}");
                } else {
                    report(Progress::Note(note));
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                    _ = since.wait() => return Ok(130),
                }
            }
            for candidate in &mut ranked {
                candidate.reasons.push(
                    "bounded retry with a fresh TaskEnvelope after an unfinished or failed attempt"
                        .into(),
                );
            }
        }
        if ranked.is_empty() {
            for client in &clients {
                limits.offered(client, options.overrides.model.as_deref());
            }
            for failure in failures.iter().filter(|_| loud) {
                eprintln!("  {}: {}", failure.agent, failure.error);
            }
            if attempt == 0 && previous_agent.is_none() {
                if !profile_blocks.is_empty() {
                    bail!(
                        "no eligible execution candidate. {}",
                        profile_blocks.into_iter().collect::<Vec<_>>().join("\n")
                    );
                }
                bail!(
                    "no eligible execution candidate: check adapter installation/login, quota, capability flags, required MCP servers, explicit overrides, and scheduler.required_success"
                );
            }
            break;
        }
        if options.dry_run {
            let candidate = &ranked[0];
            let &(agent, capabilities) = refs
                .iter()
                .find(|(agent, _)| agent.id == candidate.agent)
                .expect("ranked agent");
            let profile = Plan::resolve(
                config,
                &descriptor,
                &candidate.agent,
                &candidate.model,
                options.read_only,
            );
            let fresh = options.resume.is_none();
            let note = catalog.note(
                &profile,
                &config.extensions,
                store.data_dir(),
                agent.sandboxed,
                options.routing_request.as_deref().unwrap_or(&options.task),
                fresh,
            );
            let plan = RoutePlan {
                staffing: crate::router::staffing::Staffing::assess(
                    config,
                    store,
                    root,
                    &descriptor,
                    &options.task,
                    options.read_only,
                ),
                execution: profile.preview(
                    note,
                    &inventory,
                    capabilities.mcp,
                    agent.sandboxed,
                    options.read_only,
                    root,
                ),
                cached_at: cached
                    .iter()
                    .find(|(a, _, _)| a.id == candidate.agent)
                    .map(|(_, _, at)| *at),
                descriptor,
                candidates: ranked,
                discovery_failures: failures,
                profile_blocks,
            };
            if options.json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                if let Some(at) = plan.cached_at {
                    eprintln!(
                        "Offline preview · capabilities saved {}s ago · local task profile",
                        now().saturating_sub(at)
                    );
                }
                print_route(&plan.candidates[0]);
                eprintln!(
                    "  chat staffing · {} suggested (lead + {} readers + {} worktrees), limit {} · {}",
                    plan.staffing.suggested,
                    plan.staffing.readers,
                    plan.staffing.writers,
                    plan.staffing.limit,
                    plan.staffing.reason
                );
                let execution = &plan.execution;
                eprintln!(
                    "  profiles [{}] · {} instruction chars · {} skills ({} chars) · MCP [{}] · {} hooks",
                    execution.profiles.join(", "),
                    execution.system_prompt_chars,
                    execution.skills.len(),
                    execution.skill_chars,
                    execution.mcp.join(", "),
                    execution.hooks.len()
                );
                for candidate in &plan.candidates {
                    eprintln!(
                        "  {} / {} / {}: expected cost {:.0}",
                        candidate.agent,
                        candidate.model,
                        candidate
                            .reasoning_level
                            .as_deref()
                            .unwrap_or("agent-default"),
                        candidate.expected_cost
                    );
                }
                for reason in &plan.profile_blocks {
                    eprintln!("  {reason}");
                }
                for failure in &plan.discovery_failures {
                    eprintln!("  {}: {}", failure.agent, failure.error);
                }
            }
            return Ok(0);
        }
        let envelope = envelope.get_or_insert_with(|| TaskEnvelope::new(&options.task, root));
        if (previous_agent.is_some() || replacement.is_some())
            && let Some(history) = turn.history.take()
        {
            envelope.original_task = format!(
                "Previous conversation (context):\n{history}\nCurrent user request:\n{}",
                options.task
            );
        }
        let mut advised = false;
        if options.interactive && previous_agent.is_some() {
            let offered: Vec<_> = ranked
                .iter()
                .map(|c| c.agent.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if offered.len() > 1
                && let Some(picked) = tokio::select! {
                    choice = crate::decision::handover(&config.decision, store.data_dir(), &options.task, &offered) => choice,
                    _ = since.wait() => return Ok(130),
                }
            {
                notify(format!(
                    "the decision model picks {picked} to carry this on"
                ));
                ranked.retain(|c| c.agent == picked);
            }
        } else if attempt == 0 && failed_models.is_empty() {
            let started = now();
            let decision = tokio::select! {
                decision = advisory::advise(config, policies, &descriptor, &ranked, store) => decision,
                _ = since.wait() => return Ok(130),
            };
            for consultation in &decision.consultations {
                let mut adviser = ranked[0].clone();
                if let Some(agent) = config.agents.iter().find(|a| a.id == consultation.agent) {
                    adviser.provider = agent.provider;
                }
                adviser.agent = consultation.agent.clone();
                adviser.model = consultation.model.clone();
                adviser.reasoning_level = consultation.reasoning.clone();
                adviser.mode = None;
                adviser.prediction = None;
                store.record(&make_record(
                    &task_id,
                    &repository_id,
                    &descriptor,
                    adviser,
                    consultation.usage.clone(),
                    Duration::from_millis(consultation.duration_ms),
                    0,
                    Outcome::PartialSuccess,
                    vec![],
                    consultation.error.clone(),
                    started,
                    consultation.purpose,
                ))?;
            }
            if let Some(id) = decision.candidate_id
                && let Some(index) = ranked.iter().position(|c| c.id == id)
            {
                ranked.swap(0, index);
                if let Some(p) = &mut ranked[0].prediction {
                    p.strategy = decision.purpose.into();
                    p.selection_probability = None;
                }
                ranked[0].reasons.push(format!(
                    "{} recommendation passed scheduler constraints",
                    decision.purpose
                ));
                advised = true;
            }
        }
        if !advised {
            crate::learning::select(
                &mut ranked,
                &config.learning,
                crate::learning::random_draw(),
            );
        }
        let mut candidate = ranked.remove(0);
        // Quota can quietly demote the model a task deserves. Say so once, rather than
        // leaving "why didn't it use the good model" unanswered.
        if let Some(rested) = ranked.iter().chain([&candidate]).min_by(|a, b| {
            let bare = |c: &ExecutionCandidate| {
                c.expected_cost
                    / c.prediction
                        .as_ref()
                        .and_then(|p| p.cost_features.as_ref())
                        .map_or(1.0, |f| f.quota_multiplier.max(1.0))
            };
            bare(a).total_cmp(&bare(b))
        }) && rested.model != candidate.model
            && rested
                .prediction
                .as_ref()
                .and_then(|p| p.cost_features.as_ref())
                .is_some_and(|f| f.quota_multiplier > 1.2)
        {
            let note = format!(
                "{} is close to its limit here; using {} instead",
                rested.model, candidate.model
            );
            if loud {
                eprintln!("  {note}");
            } else {
                report(Progress::Note(note));
            }
        }
        // A parallel run can use the last slot during a slow router request.
        // Nothing has been dispatched. Keep the execution budget, skip the
        // rejected model and rank the remaining choices without a second vote.
        let current = store.runtime()?;
        let at = now();
        if !quota::available(&current, &candidate.agent, &candidate.model, at) {
            turn.interruption = Some(quota::cooldown_reason(
                &current,
                &candidate.agent,
                &candidate.model,
                at,
            ));
            for client in &clients {
                limits.offered(client, options.overrides.model.as_deref());
            }
            if !quota::available(&current, &candidate.agent, "*", at)
                || options.interactive
                    && options.overrides.agent.is_some()
                    && options.overrides.model.is_some()
            {
                failed_agents.insert(candidate.agent.clone());
                previous_agent = Some(candidate.agent.clone());
            }
            failed_models.insert((candidate.agent, candidate.model));
            continue;
        }
        if let Some(reason) = &replacement {
            if options
                .steering
                .as_ref()
                .is_some_and(|steering| steering.has_pending())
            {
                break;
            }
            match reason {
                Replacement::Unfinished { from, edits } => {
                    let unchanged = if let Some(tree) = edits {
                        context::tree_fingerprint(root).as_ref() == Some(tree)
                            && context::git(root, &["rev-parse", "--verify", "HEAD"])
                                == initial_head
                    } else if writing_lead {
                        initial_tree == context::tree_fingerprint(root)
                    } else {
                        initial_head == team::clean_head(root)
                    };
                    if !unchanged {
                        break;
                    }
                    notify(format!(
                        "{from} reported incomplete work · reassigned to {} / {} in the same worktree",
                        candidate.agent, candidate.model
                    ));
                }
                Replacement::TimedOut(from) => notify(format!(
                    "{from} timed out · continuing with {} / {} in the same seat and worktree",
                    candidate.agent, candidate.model
                )),
            }
        } else if let Some(from) = previous_agent
            .take()
            .filter(|from| from != &candidate.agent)
        {
            let why = match turn.interruption {
                Some(ErrorKind::RateLimit) => "hit its usage limit",
                Some(ErrorKind::Timeout) => "timed out",
                Some(ErrorKind::Unavailable) => "is unavailable",
                Some(ErrorKind::Configuration) => "cannot run this configuration",
                Some(ErrorKind::Other) => "stopped before finishing",
                _ => "did not finish",
            };
            let work = if turn.step {
                "this step"
            } else {
                "the request"
            };
            notify(format!(
                "{from} {why} · carrying {work} on with another agent ({})",
                candidate.agent
            ));
        }
        turn.interruption = None;
        turn.continuation = None;
        if replacement.is_none() {
            spare_model_agents.clear();
        }
        attempts += 1;
        attempted.insert(candidate.id.clone());
        let selected_model = candidate.model.clone();
        // Taken at the choice itself, before anything is awaited: the next seat to choose sees
        // it at once, where the mailbox would show it only after this session is set up.
        let _claim =
            crate::mailbox::claim(options.peer.as_deref(), &candidate.agent, &candidate.model);
        let index = clients
            .iter()
            .position(|c| c.config.id == candidate.agent)
            .expect("candidate's live client");
        let resume = options.resume.take();
        let carried = carry
            .as_ref()
            .filter(|(agent, _, _)| *agent == candidate.agent)
            .map(|(_, session, _)| session.clone());
        if carried.is_none() {
            carry = None;
        }
        // A resumed session already carries what was remembered when it began, and so does
        // one that is carried on.
        let mut fresh = resume.is_none() && carried.is_none();
        // The place and the keys of the notes this run was shown, for `Memory::withdraw_worse`.
        let mut noted: Option<(String, Vec<String>)> = None;
        if resume.is_some() {
            candidate.session_strategy = "resume".into();
            candidate
                .reasons
                .push("continues the recorded session".into());
        }
        let plan = Plan::resolve(
            config,
            &descriptor,
            &candidate.agent,
            &candidate.model,
            options.read_only,
        );
        // Remember the project as the agent saw it, before the work itself can
        // change AGENTS.md or other files that open a session.
        let cache_key = profiles::Prefix::new(
            root,
            &store.salt()?,
            config,
            &inventory.servers,
            options.read_only,
        )?
        .key(&clients[index].config, &plan)?;
        let mcp: Vec<crate::config::McpServerConfig> = match direct_servers.take() {
            Some(servers) => servers,
            None => tokio::select! {
                result = inventory.authorize(&plan, root, &vault, Some(clients[index].capabilities.mcp), notify) => result,
                _ = since.wait() => return Ok(130),
            },
        };
        // One attempt per pass of this loop, opened before the route is reported so that the
        // report is filed under the attempt it describes. A failover is the next attempt in
        // the same seat, not a second turn.
        let started_with = turn.keep_warm.then(|| mcp.clone());
        let recorded_attempt = match (tee, &options.seat) {
            (Some(tee), Some(seat)) => {
                let considered: Vec<_> = ranked
                    .iter()
                    .take(5)
                    .map(|c| {
                        serde_json::json!({"agent": c.agent, "model": c.model,
                            "reasoning": c.reasoning_level, "cost": c.expected_cost,
                            "success": c.success_probability, "reasons": c.reasons})
                    })
                    .collect();
                let opened = seat.store.lock().expect("activity store").create_attempt(
                    &seat.seat,
                    &candidate,
                    resume.is_some(),
                    Some(&serde_json::json!(considered).to_string()),
                );
                match opened {
                    Ok(id) => {
                        // Tie the seat to its place in the room, so what it says there can be
                        // shown beside this turn.
                        let _ = seat.store.lock().expect("activity store").attempt_session(
                            &id,
                            &clients[index].capabilities.session_id,
                            clients[index].peer_id(),
                        );
                        tee.attempt(Some(id.clone()));
                        Some(id)
                    }
                    Err(error) => {
                        tracing::debug!(%error, "attempt not recorded");
                        None
                    }
                }
            }
            _ => None,
        };
        if loud {
            print_route(&candidate);
        }
        // Reported whether or not a terminal printed it: which agent took the work is part of
        // the record, and a one-shot run has no console listening to tell it.
        report(Progress::Route {
            agent: candidate.agent.clone(),
            provider: candidate.provider,
            model: candidate.model.clone(),
            reasoning: candidate.reasoning_level.clone(),
            resumed: !fresh,
        });
        let started = now();
        let login_cutoff = crate::login::timestamp();
        let clock = Instant::now();
        let mut checks = Vec::new();
        let mut owed = false;
        // What the failed checks printed. It reaches the conversation store and nothing else.
        let mut check_output = evaluator::Output::default();
        if options.interactive && attempt == 0 {
            initial_tree = context::tree_fingerprint(root);
        }
        let setup = tokio::select! {
            biased;
            _ = since.wait() => Err(AgentError::new(ErrorKind::Cancelled, "interrupted during session setup")),
            result = async {
                let already_resumed = clients[index].resumed();
                let changed = !already_resumed && clients[index].prepare_execution(mcp, plan.meta.as_ref());
                for (name, reason) in clients[index].mcp_skipped() {
                    notify(format!("MCP server {name} left out for {}: {reason}", candidate.agent));
                }
                if let Some(session) = &carried {
                    if let Err(error) = clients[index].load_session(session, root).await {
                        if error.kind != ErrorKind::Configuration {
                            return Err(error);
                        }
                        // A failed load leaves the SDK observing the wrong session. Open a
                        // real new one and restore the fresh-session context exactly once.
                        carry = None;
                        fresh = true;
                        clients[index].new_session(root).await?;
                    }
                } else if let Some(id) = resume.as_deref().filter(|_| !already_resumed) {
                    clients[index].load_session(id, root).await?;
                } else if changed {
                    clients[index].new_session(root).await?;
                }
                if configure_session(&mut clients[index], root, &mut candidate, options.read_only).await? {
                    fresh = true;
                    carry = None;
                    candidate.session_strategy = "fresh".into();
                }
                if let (Some(id), Some(seat)) = (&recorded_attempt, &options.seat) {
                    let _ = seat.store.lock().expect("activity store").attempt_ready(
                        id, &clients[index].capabilities.session_id, candidate.mode.as_deref(), !fresh,
                    );
                }
                Ok(())
            } => result,
        };
        let invocation = Invocation {
            root,
            candidate: &candidate,
            descriptor: &descriptor,
            task: &options.task,
            attempt: attempt + 1,
            resumed: !fresh,
            read_only: options.read_only,
            sandboxed: clients[index].config.sandboxed,
            since,
        };
        if setup
            .as_ref()
            .is_err_and(|e| e.kind == ErrorKind::Configuration)
        {
            discovery::invalidate(store.data_dir(), &clients[index]);
        }
        let dispatched = setup.is_ok();
        let result = match setup {
            Ok(()) => {
                let hook_context = match invocation.before(&plan).await {
                    Ok(context) => context,
                    Err(error) => {
                        clients[index].stop().await;
                        let cancelled = since.interrupted();
                        if let (Some(id), Some(seat)) = (&recorded_attempt, &options.seat) {
                            let _ = seat.store.lock().expect("activity store").attempt_finished(
                                id,
                                None,
                                Some(if cancelled { "cancelled" } else { "failure" }),
                                Some("hook"),
                                Some(&format!("{error:#}")),
                                None,
                                None,
                            );
                        }
                        if cancelled {
                            return Ok(130);
                        }
                        if replacement.is_some() {
                            envelope.refresh(root, "replacement could not start", checks);
                            break;
                        }
                        return Err(error);
                    }
                };
                let mut text = if options.interactive && attempt == 0 {
                    envelope.original_task.clone()
                } else if let Some((_, _, kind)) = carry
                    .as_ref()
                    .filter(|(agent, _, _)| *agent == candidate.agent)
                {
                    format!(
                        "Your last turn in this session was cut off before it finished (previous attempt: {kind}). Look at what you had already done and finish the remaining work without starting over. {}\n\nThe request was:\n{}",
                        context::CHECK_EXTERNAL,
                        options.task
                    )
                } else {
                    envelope.prompt(attempt > 0)
                };
                // Joining the mailbox first means the note names this session correctly.
                clients[index].announce_route(&candidate.agent, &candidate.model);
                // A seat that started before the one it answers to had joined would find
                // nobody to talk to.
                if let Some(place) = &options.place {
                    place.seated();
                }
                if let Some(note) = clients[index].peer_note() {
                    text = format!("{note}\n\n{text}");
                }
                if let Ok(Some(place)) =
                    crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)
                {
                    let note = if place.mode == crate::sandbox::Mode::Runner {
                        if mcp_limits.allows(crate::sandbox::runner::SERVER_NAME) {
                            crate::sandbox::runner::prompt_note(&config.sandbox, &place.name)
                        } else {
                            "The sandbox runner is unavailable under this request's MCP restrictions. Do not run project commands on the host.".to_owned()
                        }
                    } else {
                        "Sandbox: You are working inside this conversation's Linux sandbox. When the task needs the project to run, inspect its setup instructions and environment configuration, then install and initialize missing project tools and dependencies inside this sandbox as needed, using that project's documented toolchain rather than assuming any particular one. Search the project's README and CI setup files for installation commands; if these do not cover this Linux environment, consult the tool's official installation instructions. Attempt the applicable setup and fix ordinary errors before reporting a blocker. A missing tool alone is not a reason to stop. Start the requested services from the actual conversation workspace and verify their health and reachable ports; an experiment in a temporary copy does not verify the workspace. Be aware that the project tree is shared with the host: do not overwrite host-specific dependencies or caches when installing Linux packages. If setup requires credentials, interactive authorization, or an unavailable capability, report the specific blocker and what was already tried. Do not change the shared base image.".to_owned()
                    };
                    text = format!("{note}\n\n{text}");
                }
                if fresh && let Some(policy) = crate::resident::policy_note(store.data_dir()) {
                    text = format!("{policy}\n\n{text}");
                }
                if fresh
                    && let Some(memory) =
                        crate::memory::Memory::open(store.data_dir(), &config.memory)
                    && let Ok(place) = memory.place(store, root)
                {
                    let note = memory.note(&place, now());
                    let skills = memory.skills_note(&place, &descriptor.task_type, now());
                    if note.is_some() || skills.is_some() {
                        let mut saw = note
                            .as_deref()
                            .map(crate::memory::lesson_keys)
                            .unwrap_or_default();
                        let mut parts: Vec<String> = note.into_iter().collect();
                        if let Some((skills, keys)) = skills {
                            saw.extend(keys);
                            parts.push(skills);
                        }
                        noted = Some((place, saw));
                        text = format!("{}\n\n{text}", parts.join("\n\n"));
                    }
                }
                let note = catalog.note(
                    &plan,
                    &config.extensions,
                    store.data_dir(),
                    clients[index].config.sandboxed,
                    options.routing_request.as_deref().unwrap_or(&options.task),
                    fresh,
                );
                text = plan.prompt(note, &hook_context, text);
                // A turn is stopped for going quiet, never for working long: an agent cut off at
                // a wall clock while its tools were still running lost the turn to a fresh
                // session that knew none of it. The whole budget is the same for every turn.
                let idle = if options.persist {
                    config.scheduler.persist_idle_secs
                } else {
                    config.scheduler.prompt_timeout_secs
                };
                clients[index].quiet = Some(Duration::from_secs(idle));
                let timeout = config.scheduler.persist_total_secs.max(idle);
                clients[index].steering = options.steering.clone();
                clients[index].interrupt = since;
                let first = clients[index]
                    .prompt_at(
                        text,
                        &options.attachments,
                        Duration::from_secs(timeout),
                        options.seat.as_ref().filter(|_| !options.background),
                    )
                    .await;
                // A helper given a worktree to write in that ends with it untouched is asked
                // once more, in the session it has, before its reply is anyone's report.
                if matches!(first, Ok(true))
                    && options.background
                    && !since.interrupted()
                    && team::untouched(root, initial_head.as_deref(), || {
                        clients[index].answer_tail()
                    })
                {
                    report(Progress::Again(format!(
                        "{} ended without changing its worktree · asked once more in the same session",
                        clients[index].config.id
                    )));
                    clients[index].again = true;
                    let second = clients[index]
                        .prompt_at(
                            team::UNTOUCHED.to_owned(),
                            &[],
                            Duration::from_secs(timeout),
                            None,
                        )
                        .await;
                    clients[index].again = false;
                    second
                } else {
                    first
                }
            }
            Err(error) => Err(error),
        };
        // Freeze agent-side writes before running checks or starting a fallback. One that may
        // wait for the next turn is left only with nothing of this one running.
        clients[index].keeps_left = turn.own;
        let mut parked = None;
        if let Some(servers) = started_with
            && matches!(result, Ok(true))
            && !since.interrupted()
            && crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)
                .is_ok_and(|place| place.is_none())
            && let Some(agent) = config
                .agents
                .iter()
                .find(|a| a.id == clients[index].config.id)
        {
            parked = clients[index].rest().await.then(|| {
                let terms = warm::terms(agent, root, &options, &mcp_limits, plan.meta.clone());
                (terms, servers)
            });
        }
        if parked.is_none() {
            clients[index].stop().await;
        }
        if let Some(held) = clients[index].grown.take() {
            report(Progress::Note(format!(
                "{} held {} of memory, so it was ended with this turn; the next message starts it again in this session",
                clients[index].config.id,
                crate::resources::size(held)
            )));
        }
        if dispatched {
            invocation.after(&plan, &result, notify).await;
        }
        // A sign-in the agent refreshed inside goes back to this machine now, before anything
        // here uses the copy it replaced.
        if clients[index].config.sandboxed
            && let Ok(Some(placement)) =
                crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)
            && let Some(agent) = config
                .agents
                .iter()
                .find(|a| a.id == clients[index].config.id)
        {
            placement.settle(config, store.data_dir(), agent);
        }
        // An unsupported adapter, or a prompt ending before the next steering poll,
        // must not hand off the superseded task ahead of an unread instruction.
        if let Some(steering) = &options.steering
            && clients[index]
                .peer_id()
                .and_then(crate::mailbox::waiting_correction)
                .is_some()
        {
            steering.hold_direct();
        }
        let lead = turn.lead_overrides.is_some() || writing_lead;
        let stopped = (turn.isolated_worktree || lead) && since.interrupted();
        let ended = !stopped && matches!(result, Ok(true));
        if ended && lead && team::waits_for_user(&clients[index].answer_tail()) {
            turn.pause_reports = true;
        }
        // A second route may continue an explicitly unfinished implementation
        // without discarding the first route's edits. Never transfer a user's tree.
        let partial = ended
            && initial_head.is_some()
            && options.background
            && team::partial(&clients[index].answer_tail(), turn.scoped_writer);
        let edits = partial.then(|| context::tree_fingerprint(root)).flatten();
        let unstaffed =
            ended && turn.parallel_requested && team::unstaffed(&clients[index].answer_tail());
        let incomplete = if partial || unstaffed {
            true
        } else if writing_lead {
            // Keep the pre-existing foreground handoff, also available outside Git.
            ended
                && initial_tree.is_some()
                && team::surrendered(&clients[index].answer_tail())
                && initial_tree == context::tree_fingerprint(root)
        } else {
            team::incomplete(root, initial_head.as_deref(), ended, || {
                clients[index].answer_tail()
            })
        };
        let attempt_error = if incomplete {
            Some("implementation reported incomplete work".to_owned())
        } else {
            result.as_ref().err().map(|error| error.to_string())
        };
        let outcome = match &result {
            _ if stopped => Outcome::Cancelled,
            _ if incomplete => Outcome::Failure,
            Ok(completed) => {
                // A chat turn that changed nothing has nothing to verify; it stays unlabeled.
                let unchanged =
                    || initial_tree.is_some() && initial_tree == context::tree_fingerprint(root);
                owed = *completed && options.verify && !unchanged();
                if owed {
                    let placement =
                        crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)
                            .ok()
                            .flatten();
                    (checks, check_output) = tokio::select! {
                        result = evaluator::detailed_with_progress(
                            &config.evaluator,
                            root,
                            loud,
                            placement.as_ref().map(|p| (&config.sandbox, p)),
                            |name, index, total| report(Progress::Checking {
                                name: name.to_owned(),
                                index,
                                total,
                                timeout_secs: config.evaluator.timeout_secs,
                            }),
                        ) => result,
                        _ = since.wait() => {
                            store.record(&make_record(&task_id, &repository_id, &descriptor, candidate.clone(), clients[index].usage(), clock.elapsed(), attempt, Outcome::Cancelled, vec![], Some("cancelled".into()), started, "execution"))?;
                            return Ok(130);
                        }
                    };
                }
                evaluator::outcome(*completed, &checks)
            }
            Err(error) if error.kind.stops_turn() => Outcome::Cancelled,
            Err(_) => Outcome::Failure,
        };
        let error_kind = match &result {
            _ if stopped => Some("cancelled".into()),
            _ if incomplete => Some("incomplete".into()),
            Err(error) => Some(error.kind.key().into()),
            Ok(false) => Some("max_tokens".into()),
            Ok(true) => None,
        };
        report(Progress::Attempt {
            outcome: outcome.clone(),
            checks: checks.clone(),
            owed,
            error: attempt_error.clone(),
            usage: clients[index].usage(),
            output: std::mem::take(&mut check_output.0),
        });
        if dispatched {
            // Agents may announce a provider-side model switch while executing. Attribute actual usage correctly.
            if let Some(actual) = clients[index].current_model()
                && actual != candidate.model
            {
                candidate.reasons.push(format!(
                    "agent switched from {} to {actual}",
                    candidate.model
                ));
                candidate.model = actual;
            }
            candidate.reasoning_level = clients[index].current_reasoning();
            candidate.mode = clients[index].current_mode();
        }
        let record = make_record(
            &task_id,
            &repository_id,
            &descriptor,
            candidate.clone(),
            clients[index].usage(),
            clock.elapsed(),
            attempt,
            outcome.clone(),
            checks.clone(),
            error_kind,
            started,
            "execution",
        );
        store.record(&record)?;
        // Only a verdict from real checks teaches anything about a note: an unverified or
        // cancelled run, or one lost to its account, is left out.
        if let Some((place, saw)) = noted.take().filter(|_| {
            matches!(record.outcome, Outcome::Success | Outcome::Failure)
                && !matches!(
                    record.error_kind.as_deref(),
                    Some("rate_limit" | "authentication" | "unavailable" | "incomplete")
                )
        }) && let Some(memory) = crate::memory::Memory::open(store.data_dir(), &config.memory)
        {
            memory.record_growth(&serde_json::json!({
                "at": now(), "role": "lead", "place": place, "saw": saw,
                "ended": if record.outcome == Outcome::Success { "finished" } else { "failed" },
            }));
            memory.withdraw_worse(&place, now());
        }
        // The one-way link between the two files, plus the labels and numbers a thread's UI
        // needs, so reading a conversation never has to open the telemetry file.
        if let (Some(attempt), Some(seat)) = (&recorded_attempt, &options.seat)
            && let Err(error) = seat.store.lock().expect("activity store").attempt_finished(
                attempt,
                Some(&record.id),
                Some(match record.outcome {
                    Outcome::Success => "success",
                    Outcome::PartialSuccess => "partial_success",
                    Outcome::Failure => "failure",
                    Outcome::Cancelled => "cancelled",
                }),
                record.error_kind.as_deref(),
                attempt_error.as_deref(),
                serde_json::to_string(&checks).ok().as_deref(),
                Some(&record.usage),
            )
        {
            tracing::debug!(%error, "attempt outcome not recorded");
        }
        // Failed configuration never turns an empty discovery session into a continuation.
        if dispatched {
            let session_id = clients[index].capabilities.session_id.clone();
            let session = SessionRecord {
                session_id,
                repository_id: repository_id.clone(),
                agent: candidate.agent.clone(),
                model: candidate.model.clone(),
                reasoning: candidate.reasoning_level.clone(),
                mode: candidate.mode.clone(),
                cache_key,
                updated_at: now(),
                outcome: outcome.clone(),
            };
            store.session(&session)?;
            turn.continuation = Some(Continuation {
                session,
                run_id: record.id,
                loadable: clients[index].capabilities.load_session,
                modes: clients[index].modes(),
                efforts: clients[index].efforts(),
                kept: false,
            });
        }
        save_quota(store, &clients[index])?;
        // A different model cannot grant missing team permissions. Record
        // the failure without spending another session or bypassing the limit.
        if unstaffed {
            turn.pause_reports = true;
            turn.continuation = None;
            notify("Parallel implementation could not start · request incomplete".into());
            return Ok(INCOMPLETE_EXIT);
        }
        if result.is_ok() && !incomplete && !stopped {
            store.signed_in(&candidate.agent, login_cutoff)?;
        }
        // The prompt has ended and stop().await has reaped its adapter above.
        // Do not resume a silent execution, even if its adapter supports load.
        // A standby account may only reveal its limit when it takes the work.
        let timed_out = lead
            && !stopped
            && dispatched
            && clients[index].local_prompt_timeout
            && result.as_ref().is_err_and(|e| e.kind == ErrorKind::Timeout);
        let standby_unavailable = matches!(replacement, Some(Replacement::TimedOut(_)))
            && !stopped
            && result.as_ref().is_err_and(|e| {
                matches!(
                    e.kind,
                    ErrorKind::RateLimit | ErrorKind::Unavailable | ErrorKind::Configuration
                )
            });
        if incomplete || timed_out || standby_unavailable {
            if let Err(error) = &result {
                update_failure(store, &candidate.agent, &candidate.model, error)?;
                turn.interruption = Some(error.kind);
            }
            envelope
                .handoff
                .tool_activity
                .include(clients[index].tool_activity());
            if let Some(steering) = &options.steering {
                envelope.handoff.user_updates = steering.accepted();
            }
            envelope.handoff.add_draft(&clients[index].partial_reply());
            if lead && let Some(notes) = team::reports(&options) {
                envelope.handoff.add_draft(&notes);
            }
            let reason = result.as_ref().err().map_or("incomplete", |e| e.kind.key());
            envelope.refresh(root, &format!("previous attempt: {reason}"), checks);
            let already_replaced = replacement.is_some();
            replacement.get_or_insert_with(|| {
                if incomplete {
                    Replacement::Unfinished {
                        from: candidate.agent.clone(),
                        edits: edits.clone(),
                    }
                } else {
                    Replacement::TimedOut(candidate.agent.clone())
                }
            });
            for model in [selected_model, candidate.model.clone()] {
                let route = (candidate.agent.clone(), model);
                if lead {
                    turn.retired.insert(route.clone());
                }
                failed_models.insert(route);
            }
            if lead {
                turn.continuation = None;
            }
            if (partial && edits.is_none())
                || (already_replaced
                    && (incomplete || matches!(replacement, Some(Replacement::Unfinished { .. }))))
                || attempts
                    >= if writing_lead && incomplete {
                        limit
                    } else {
                        retries
                    }
                || options
                    .steering
                    .as_ref()
                    .is_some_and(|steering| steering.has_pending())
            {
                break;
            }
            let source = clients.remove(index);
            let runtime = store.runtime()?;
            if requested_overrides
                .agent
                .as_ref()
                .is_none_or(|agent| agent == &candidate.agent)
                && source.offered.iter().any(|model| {
                    requested_overrides
                        .model
                        .as_ref()
                        .map_or_else(|| source.config.admits(model), |pinned| pinned == model)
                        && !failed_models.contains(&(candidate.agent.clone(), model.clone()))
                        && quota::available(&runtime, &candidate.agent, model, now())
                })
            {
                spare_model_agents.push(candidate.agent.clone());
            }
            drop(source);
            let rediscover = options.overrides.agent != requested_overrides.agent
                || options.overrides.model != requested_overrides.model;
            options.overrides = requested_overrides.clone();
            options.resume = None;
            options.refit = false;
            descriptor.handover = None;
            direct_servers = None;
            held = None;
            carry = None;
            if rediscover {
                let mut others = config.clone();
                for agent in &mut others.agents {
                    agent.enabled &= agent.id != candidate.agent
                        && !failed_agents.contains(&agent.id)
                        && !clients.iter().any(|client| client.config.id == agent.id);
                }
                let (alternatives, unavailable) = tokio::select! {
                    biased;
                    _ = since.wait() => return Ok(130),
                    result = discover_agents(&others, root, store, options.overrides.agent.as_deref(), options.permission, events.clone(), options.overrides.model.as_deref(), false, options.peer.as_deref(), options.read_only, &[], None, &mcp_limits) => result?,
                };
                report_failures(&unavailable);
                if let Some(stop) = unavailable.iter().find(|failure| failure.kind.stops_turn()) {
                    turn.interruption = Some(stop.kind);
                    return Ok(130);
                }
                limits.discovered(&unavailable);
                failures.extend(unavailable);
                clients.extend(alternatives);
            }
            continue;
        }
        match outcome {
            Outcome::Success | Outcome::PartialSuccess => {
                update_success(store, &candidate.agent, &candidate.model)?;
                if loud {
                    eprintln!(
                        "{} ({} attempt{}, telemetry recorded locally)",
                        if outcome == Outcome::Success {
                            "Completed; checks passed"
                        } else {
                            "Completed; no substantive verification available (partial_success)"
                        },
                        attempt + 1,
                        if attempt == 0 { "" } else { "s" }
                    );
                }
                if let Some((terms, servers)) = parked {
                    turn.warm = Some(warm::Parked::new(clients.remove(index), terms, servers));
                }
                return Ok(0);
            }
            Outcome::Cancelled => {
                turn.interruption = result
                    .as_ref()
                    .err()
                    .map(|e| e.kind)
                    .or(stopped.then_some(ErrorKind::Cancelled));
                if loud {
                    if let Err(error) = &result {
                        eprintln!("Stopped: {}", error.message);
                    }
                    eprintln!("Stopped; current files preserved.");
                }
                return Ok(130);
            }
            Outcome::Failure => {
                // MaxTokens ends a response, but leaves work in its session. Only an
                // actual end_turn followed by failed checks counts as finished here.
                let finished = matches!(result, Ok(true));
                let cut_short = matches!(result, Ok(false));
                let error = result.err().unwrap_or_else(|| {
                    AgentError::new(
                        ErrorKind::Other,
                        "agent did not finish or evaluator checks failed",
                    )
                });
                let login_at = update_failure(store, &candidate.agent, &candidate.model, &error)?;
                crate::login::Notice::record(options.seat.as_ref(), &candidate.agent, login_at);
                if error.kind == ErrorKind::RateLimit {
                    limits.offered(&clients[index], options.overrides.model.as_deref());
                }
                if dispatched {
                    envelope
                        .handoff
                        .tool_activity
                        .include(clients[index].tool_activity());
                }
                if loud {
                    eprintln!("Attempt failed: {error}");
                    if error.kind == ErrorKind::RateLimit
                        && let Some(at) = error.reset_at.and_then(quota::reset_label)
                    {
                        eprintln!("{} reported a quota reset at {at}.", candidate.agent);
                    }
                }
                if replacement.is_some() {
                    turn.interruption = Some(error.kind);
                    if let Some(steering) = &options.steering {
                        envelope.handoff.user_updates = steering.accepted();
                    }
                    envelope.handoff.add_draft(&clients[index].partial_reply());
                    envelope.refresh(root, "replacement did not complete the assignment", checks);
                    break;
                }
                // The user reviews a finished chat turn; another agent must not "fix" it unasked.
                if options.interactive && finished {
                    return Ok(1);
                }
                if !finished {
                    turn.interruption = Some(error.kind);
                    if error.kind == ErrorKind::Authentication {
                        return Ok(1);
                    }
                    if dispatched
                        && options
                            .steering
                            .as_ref()
                            .is_some_and(|steering| steering.has_pending())
                    {
                        // The next user turn has newer instructions. Do not give the
                        // old prompt to a replacement before the user queue is served.
                        notify(
                            "The next user message takes precedence over automatic handoff.".into(),
                        );
                        return Ok(1);
                    }
                    previous_agent = Some(candidate.agent.clone());
                    failed_agents.insert(candidate.agent.clone());
                    if dispatched {
                        if let Some(steering) = &options.steering {
                            envelope.handoff.user_updates = steering.accepted();
                        }
                        envelope.handoff.add_draft(&clients[index].partial_reply());
                        if writing_lead && let Some(notes) = team::reports(&options) {
                            envelope.handoff.add_draft(&notes);
                        }
                    }
                }
                last_failure = Some(error.to_string());
                envelope.refresh(
                    root,
                    &format!(
                        "previous attempt: {}",
                        if cut_short {
                            "max_tokens"
                        } else {
                            error.kind.key()
                        }
                    ),
                    checks,
                );
                // Kill the failed process before any other agent touches the shared repository.
                let mut failed_client = clients.remove(index);
                let failed_config = failed_client.config.clone();
                carry = (dispatched
                    && !finished
                    && matches!(error.kind, ErrorKind::Other | ErrorKind::Timeout)
                    && failed_client.capabilities.load_session
                    && !failed_client.capabilities.session_id.is_empty())
                .then(|| {
                    (
                        candidate.agent.clone(),
                        failed_client.capabilities.session_id.clone(),
                        if cut_short {
                            "max_tokens"
                        } else {
                            error.kind.key()
                        },
                    )
                });
                failed_client.stop().await;
                let runtime = store.runtime()?;
                if !finished && error.model_scoped && error.kind != ErrorKind::Other {
                    failed_models.insert((candidate.agent.clone(), candidate.model.clone()));
                }
                // Start another agent first. In particular, do not relaunch
                // a broken adapter merely to discover it again and leave it idle.
                let alternative = if options.interactive && options.overrides.agent.is_some() {
                    config.agents.iter().any(|a| {
                        a.enabled
                            && !a.routing_only
                            && !failed_agents.contains(&a.id)
                            && quota::available(&runtime, &a.id, "*", now())
                    })
                } else {
                    clients
                        .iter()
                        .any(|c| !failed_agents.contains(&c.config.id))
                };
                if !finished && alternative {
                    if failed_agents.len() == 1
                        && attempt + 1 < retries
                        && options.overrides.model.is_none()
                        && (error.model_scoped || error.kind == ErrorKind::RateLimit)
                        && scorer::roster_models(&failed_config, &failed_client.capabilities, None)
                            .any(|m| {
                                m.model != candidate.model
                                    && quota::available(
                                        &runtime,
                                        &failed_config.id,
                                        &m.model,
                                        now(),
                                    )
                            })
                    {
                        spare_model_agents.push(failed_config.id.clone());
                    }
                    continue;
                }
                if options.interactive && !alternative {
                    previous_agent = None;
                }
                if failed_agents.len() <= 1
                    && attempt + 1 < retries
                    && (matches!(error.kind, ErrorKind::Other | ErrorKind::Configuration)
                        || error.model_scoped)
                    && quota::available(&runtime, &failed_config.id, "*", now())
                {
                    if error.kind == ErrorKind::Other {
                        retryable.insert(candidate.id.clone());
                    }
                    let timeout = Duration::from_secs(config.scheduler.discovery_timeout_secs);
                    let mut restart_servers = Vec::new();
                    if let Ok(Some(place)) =
                        crate::sandbox::placement_for(store.data_dir(), root, &config.sandbox)
                        && place.mode == crate::sandbox::Mode::Runner
                        && let Ok(server) =
                            crate::sandbox::runner::server(&config.sandbox, store.data_dir(), root)
                    {
                        restart_servers.push(server);
                    }
                    // A truncated response does not invalidate a successful probe.
                    // Verify the new adapter's identity and live selectors as on a
                    // warm start. A configuration error does require fresh probes.
                    let identity = failed_client.discovery_identity();
                    let seen = crate::acp::Seen {
                        roster_only: true,
                        models: if error.kind == ErrorKind::Configuration {
                            &[]
                        } else {
                            &failed_client.capabilities.models
                        },
                        offered: &failed_client.offered,
                        identity: &identity,
                    };
                    let restart = Client::start_named_with_resume(
                        failed_config,
                        root,
                        options.permission,
                        timeout,
                        events.clone(),
                        options.overrides.model.as_deref(),
                        options.peer.as_deref(),
                        options.read_only,
                        restart_servers,
                        None,
                        seen,
                        mcp_limits.clone(),
                    );
                    let restarted = tokio::select! {
                        biased;
                        _ = since.wait() => return Ok(130),
                        result = tokio::time::timeout(timeout, restart) => result,
                    };
                    match restarted {
                        Ok(Ok(client)) => {
                            save_quota(store, &client)?;
                            clients.push(client);
                        }
                        Ok(Err(problem)) => {
                            notify(problem.to_string());
                            let login_at = update_failure(
                                store,
                                &candidate.agent,
                                &candidate.model,
                                &problem,
                            )?;
                            crate::login::Notice::record(
                                options.seat.as_ref(),
                                &candidate.agent,
                                login_at,
                            );
                            turn.interruption = Some(problem.kind);
                            if problem.kind.stops_turn() {
                                return Ok(130);
                            }
                            if problem.kind == ErrorKind::Authentication {
                                return Ok(1);
                            }
                        }
                        Err(_) => turn.interruption = Some(ErrorKind::Timeout),
                    }
                }
            }
        }
    }
    if let Some(envelope) = envelope {
        turn.unfinished = envelope.handoff;
    }
    if let Some(reason) = replacement {
        if since.interrupted() {
            return Ok(130);
        }
        turn.pause_reports = true;
        turn.continuation = None;
        match reason {
            Replacement::Unfinished { .. } => {
                notify("Implementation remains incomplete · current worktree preserved".into());
                return Ok(INCOMPLETE_EXIT);
            }
            Replacement::TimedOut(_) => {
                notify("Lead timed out and no replacement completed the request · worktree and reports preserved for your next instruction".into());
                return Ok(1);
            }
        }
    }
    if turn.interruption == Some(ErrorKind::RateLimit) {
        turn.quota_reset = limits.wake(config, &store.runtime()?, now());
    }
    if loud {
        eprintln!(
            "Task remains incomplete: {}. Current changes are preserved.",
            last_failure
                .as_deref()
                .unwrap_or("eligible candidates exhausted")
        );
    }
    Ok(1)
}

/// Some adapters switch to a different model in plan mode. Both the chat
/// scheduler and a team must keep the selected model. ACP write permissions
/// stay denied by the client in the new session as well. Returns true on reopen.
pub(crate) async fn configure_session(
    client: &mut Client,
    root: &Path,
    candidate: &mut ExecutionCandidate,
    read_only: bool,
) -> Result<bool, AgentError> {
    let original = client
        .capabilities
        .models
        .iter()
        .find(|m| m.model == candidate.model)
        .and_then(|m| m.modes.as_ref())
        .map(|s| &s.current);
    let result = client.configure(candidate).await;
    if read_only
        && let Some(plain) = original.filter(|value| Some(*value) != candidate.mode.as_ref())
        && result
            .as_ref()
            .is_err_and(|e| e.kind == ErrorKind::Configuration)
    {
        candidate.mode = Some(plain.clone());
        candidate.reasons.push(
            "the adapter could not set the read-only mode on this model, so Orochi enforces read-only permissions".into(),
        );
        client.new_session(root).await?;
        client.configure(candidate).await?;
        return Ok(true);
    }
    result.map(|_| false)
}

fn print_route(candidate: &ExecutionCandidate) {
    eprintln!(
        "Route: {} / {} / {}",
        candidate.agent,
        candidate.model,
        candidate
            .reasoning_level
            .as_deref()
            .unwrap_or("agent-default")
    );
    for reason in &candidate.reasons {
        eprintln!("  - {reason}");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn make_record(
    task_id: &str,
    repo: &str,
    task: &TaskDescriptor,
    candidate: ExecutionCandidate,
    usage: Usage,
    duration: Duration,
    attempt: usize,
    outcome: Outcome,
    checks: Vec<CheckResult>,
    error_kind: Option<String>,
    started_at: i64,
    purpose: &str,
) -> RunRecord {
    RunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        task_id: task_id.into(),
        repository_id: repo.into(),
        task_type: task.task_type.clone(),
        language: task.language.clone(),
        framework: task.framework.clone(),
        scope: task.estimated_scope,
        context_size: task.estimated_context,
        prediction: candidate.prediction.clone(),
        complexity: Some(task.complexity),
        candidate,
        usage,
        duration_ms: duration.as_millis() as u64,
        attempt,
        outcome,
        checks,
        error_kind,
        started_at,
        purpose: purpose.into(),
        feedback: None,
    }
}
