use crate::{
    acp::Capabilities,
    config::{AgentConfig, Config, PermissionMode},
    context,
    policy::Registry,
    scheduler::quota,
    storage::Store,
    types::*,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Cost multiplier for a candidate the user said they want. An Orochi heuristic, not measured.
const PREFERENCE: f64 = 0.8;
/// Cost multiplier for the candidate the classifier read the work onto. Sized to cross the
/// price gap between two models of one tier -- 2.5x on Anthropic, where Claude Fable 5.1 is
/// $10/MTok against Claude Opus 5.5's $4 and the two score identically here -- and no
/// further: a judgment about what suits the work may pick within the capable field, not leap
/// out of it. The provider says the more capable model is what you reach for when the one
/// below it falls short, so reaching has to be possible. An Orochi heuristic, not measured.
const SUITED: f64 = 0.35;
/// How far headroom tilts a model's cost, at most, per side. Scarce headroom makes the faster
/// tier up to half as dear and the frontier tier up to half again as dear; plenty of headroom
/// does the reverse, by less. An Orochi heuristic, not measured.
const SCARCE_TILT: f64 = 0.5;
const PLENTY_TILT: f64 = 0.15;
/// The same for work asked for as complex or beyond: Anthropic and OpenAI both say to begin such
/// work on the stronger model, and 0.15 never reached past the cheaper one (2026-12-22: a game's
/// design ran on Sonnet with 98% of the week left). An Orochi heuristic, not measured.
const PLENTY_TILT_HARD: f64 = 0.45;

/// Cost multiplier from what the account has left (`quota::headroom`) and the model's tier. With
/// room the stronger model is worth its price, and short of it the faster one is. It reorders
/// only what already passed every gate, as the preference does.
///
/// Short of room, the tilt moves work to another account's model of the fitting capability; it
/// never moves hard work down to a faster tier on the same account. So the faster tier is only
/// relieved for simple and normal work, which its success prior already judges as fit.
pub fn headroom_tilt(tier: &str, headroom: f64, difficulty: Complexity) -> f64 {
    let rank = match tier {
        "frontier" => 1.0,
        "small" => -1.0,
        _ => 0.0,
    };
    let scarce = ((0.5 - headroom) * 2.0).clamp(0.0, 1.0);
    let plenty = ((headroom - 0.5) * 2.0).clamp(0.0, 1.0);
    let fits_small = matches!(difficulty, Complexity::Simple | Complexity::Normal);
    let scarce_side = if rank < 0.0 && !fits_small {
        0.0
    } else {
        SCARCE_TILT * scarce
    };
    let room = if fits_small || rank < 0.0 {
        PLENTY_TILT
    } else {
        PLENTY_TILT_HARD
    };
    1.0 + rank * (scarce_side - room * plenty)
}

pub struct ScoringContext<'a> {
    pub task: &'a TaskDescriptor,
    pub overrides: &'a Overrides,
    pub config: &'a Config,
    pub policies: &'a Registry,
    pub store: &'a Store,
    pub runtime: &'a RuntimeMap,
    pub sessions: &'a [SessionRecord],
    pub root: &'a Path,
    pub time: i64,
    /// Agents other Orochi runs in this repository are using right now.
    pub busy: &'a [String],
    /// Routes other seats are running. Consider diversity among routes fit for the assignment.
    pub taken: &'a [(String, String)],
    /// What to ask of the model for this seat's part of the work, where that is not the whole
    /// task's complexity: carrying out a settled plan asks less than arriving at one. It picks
    /// the success prior and the reasoning level, and nothing else — the descriptor keeps the
    /// task's own complexity, which is what seating, escalation and the learning strata read.
    pub difficulty: Option<Complexity>,
    /// The person chose the persistent level: a model's level that keeps working on
    /// long-running tasks is taken where one is offered. Never chosen otherwise, since a turn
    /// that keeps going for hours is not what every request wants.
    pub persist: bool,
    /// The (agent, model) of the session this run continues, where the model may be chosen
    /// again: another model of that agent reads the conversation so far without the cache the
    /// held one has, so it is priced a little higher and near-equals stay where they are.
    pub held: Option<&'a (String, String)>,
}

/// What changing the model of a session under way is priced at: the conversation so far is
/// read again without the cache the held model has. Uncalibrated.
const HELD: f64 = 1.15;

/// Evaluated runs it takes for what ran here to rule out a model the policy allows.
const EVIDENCE_TO_REFUSE: usize = 3;

/// Scoring and waiting must agree on which advertised models can be chosen.
/// An explicit selection can still name an older or unlisted version.
pub(crate) fn roster_models<'a>(
    agent: &'a AgentConfig,
    capabilities: &'a Capabilities,
    pinned: Option<&'a str>,
) -> impl Iterator<Item = &'a crate::acp::ModelCapabilities> {
    let superseded = crate::versions::superseded(
        capabilities
            .models
            .iter()
            .filter(|m| agent.admits(&m.model))
            .map(|m| (m.model.as_str(), m.name.as_deref())),
    );
    capabilities
        .models
        .iter()
        .filter(move |model| match pinned {
            Some(id) => id == model.model,
            None => !superseded.contains(&model.model) && agent.admits(&model.model),
        })
}

pub fn candidates(
    agents: &[(&AgentConfig, &Capabilities)],
    cx: &ScoringContext<'_>,
) -> Result<Vec<ExecutionCandidate>> {
    for_execution(
        agents,
        cx,
        &cx.config.mcp.servers,
        false,
        cx.config.scheduler.permission,
        &mut BTreeSet::new(),
    )
}

pub(crate) fn for_execution(
    agents: &[(&AgentConfig, &Capabilities)],
    cx: &ScoringContext<'_>,
    servers: &[crate::config::McpServerConfig],
    read_only: bool,
    permission: PermissionMode,
    profile_blocks: &mut BTreeSet<String>,
) -> Result<Vec<ExecutionCandidate>> {
    let mut candidates = Vec::new();
    let learn = cx.config.learning.strategy != crate::config::LearningStrategy::Static;
    let task = cx.task;
    let quality = if learn && cx.config.adaptive.outcomes {
        cx.store.recent_quality(task, cx.time)?
    } else {
        Vec::new()
    };
    // Large is not deep. Plain work is more steps, not harder ones, so however large it is a
    // model is asked for no more than complex work.
    let plain = cx.difficulty.is_none() && task.plain();
    let difficulty = cx.difficulty.unwrap_or(if plain {
        task.complexity.min(Complexity::Complex)
    } else {
        task.complexity
    });
    // The reasoning rung: a phase's or a pace's difficulty where one is given, else how subtle
    // the work was read to be, and only where nothing read it its size. The rung above `high` is
    // for whoever asks for more thought and for work carried through to its end. The price is read from the same ladder, so choosing it
    // here prices it too. Measured 2026-12-23 on one 300-line job read as `extreme`: Opus took
    // 353 s at `xhigh`, 256 s at `high` and 153 and 237 s at its own default (`medium`, where
    // its maker says to start).
    let task_thought = cx.difficulty.unwrap_or(match task.effort {
        // Routine, ordinary-sized work is asked of the lowest rung.
        Some(Complexity::Simple) if task.complexity == Complexity::Normal => Complexity::Simple,
        // Long work is known to be long at the persistent level (a new project's first turn is at
        // it), never from how a request reads: there subtle work is worth the rung above, which
        // Anthropic keeps for coding of over half an hour.
        Some(effort) if effort >= Complexity::Complex && cx.persist => Complexity::Extreme,
        Some(effort) if effort >= Complexity::Complex => Complexity::Complex,
        Some(_) => task.complexity.min(Complexity::Normal),
        None => match task.complexity {
            Complexity::Extreme => Complexity::Complex,
            Complexity::Complex => Complexity::Normal,
            smaller => smaller,
        },
    });
    let overrides = cx.overrides;
    // ACP advertises nothing about browsing, web access or image generation, so what is known
    // about them is what somebody wrote down. A requirement nobody here claims to meet
    // therefore says more about the declarations than about the agents, and enforcing it would
    // empty the field over a blank config field: it is dropped, and the run says so. Where
    // somebody does claim it, it is a real gate and the ones who cannot are left out.
    // Read over the agents this route may actually use: an agent the user pinned is the whole
    // field, and what some other agent claims is then beside the point.
    let offered = agents
        .iter()
        .filter(|(config, _)| overrides.agent.as_ref().is_none_or(|a| a == &config.id))
        .fold(Abilities::default(), |all, (config, capabilities)| {
            all.or(config.abilities().or(capabilities.declared))
        });
    let needed = Abilities::needed(task);
    let gate = Abilities {
        browser: needed.browser && offered.browser,
        web: needed.web && offered.web,
        image: needed.image && offered.image,
        simulator: needed.simulator && offered.simulator,
    };
    let ungated: Vec<&str> = Abilities {
        browser: needed.browser && !gate.browser,
        web: needed.web && !gate.web,
        image: needed.image && !gate.image,
        simulator: needed.simulator && !gate.simulator,
    }
    .names();
    let mut prefix = None;
    for (agent, capabilities) in agents {
        if overrides.agent.as_ref().is_some_and(|a| a != &agent.id) {
            continue;
        }
        let abilities = agent.abilities().or(capabilities.declared);
        if gate.browser && !abilities.browser
            || gate.web && !abilities.web
            || gate.image && !abilities.image
            || gate.simulator && !abilities.simulator
        {
            continue;
        }
        let policy = cx.policies.get(agent.provider);
        let full_access = cx
            .config
            .agents
            .iter()
            .find(|a| a.id == agent.id)
            .and_then(crate::harness::of)
            .and_then(|harness| harness.unattended_mode.clone());
        let unattended = full_access
            .as_ref()
            .filter(|_| !read_only && permission == PermissionMode::Allow)
            .filter(|_| overrides.mode.is_none());
        let floors = cx.store.session_floors(&agent.id, 64)?;
        // Check only names actually required by a matching model, once per agent.
        let mut availability = BTreeMap::new();
        for model in roster_models(agent, capabilities, overrides.model.as_deref()) {
            if !quota::available(cx.runtime, &agent.id, &model.model, cx.time) {
                continue;
            }
            let plan = crate::profiles::Plan::matching(
                cx.config,
                task,
                &agent.id,
                &model.model,
                read_only,
            );
            let mut blocked = false;
            for (profile, name) in plan.required_servers() {
                let reason = if !plan.allows_server(name) {
                    Some("excluded by another matching profile")
                } else {
                    *availability.entry(name).or_insert_with(|| {
                        match servers.iter().find(|s| s.name == name) {
                            None => Some("unavailable or not approved"),
                            Some(server) => {
                                crate::mcp::destination(server, capabilities.mcp, agent.sandboxed)
                                    .err()
                            }
                        }
                    })
                };
                if let Some(reason) = reason {
                    blocked = true;
                    profile_blocks.insert(format!(
                        "{} / profile {profile} requires MCP server {name} ({reason})",
                        agent.id
                    ));
                }
            }
            if blocked {
                continue;
            }
            let effort_rule = plan.effort_rule();
            let thought = effort_rule.and_then(|p| p.effort).unwrap_or(task_thought);
            let exact = effort_rule.and_then(|p| p.reasoning.as_ref().map(|level| (p, level)));
            let persistent = model
                .reasoning
                .as_ref()
                .filter(|_| cx.persist)
                .and_then(|s| crate::effort::persistent(&s.values))
                .filter(|level| policy.permits(&model.model, Some(level)));
            let mut reasoning = if let Some(explicit) = &overrides.reasoning {
                if model
                    .reasoning
                    .as_ref()
                    .is_none_or(|s| !s.values.contains(explicit))
                {
                    continue;
                }
                Some(explicit.clone())
            } else if let Some(level) = persistent {
                Some(level.to_owned())
            } else if let Some((profile, level)) = exact {
                if model
                    .reasoning
                    .as_ref()
                    .is_none_or(|s| !s.values.contains(level))
                    || !policy.permits(&model.model, Some(level))
                {
                    profile_blocks.insert(format!(
                        "{} / {} / profile {} requires reasoning {} (unsupported or disallowed by policy)",
                        agent.id, model.model, profile.name, level
                    ));
                    continue;
                }
                Some(level.clone())
            } else {
                model.reasoning.as_ref().and_then(|s| {
                    policy.reasoning(thought, &s.values, Some(&s.current), &model.model)
                })
            };
            if !policy.permits(&model.model, reasoning.as_deref()) {
                continue;
            }
            if model.reasoning.is_some() && reasoning.is_none() {
                continue;
            }
            let mut mode = if let Some(explicit) = &overrides.mode {
                if model
                    .modes
                    .as_ref()
                    .is_none_or(|s| !s.values.contains(explicit))
                {
                    continue;
                }
                Some(explicit.clone())
            } else {
                model.modes.as_ref().map(|s| s.current.clone())
            };
            // Session mode participates in affinity, the candidate ID and learning
            // queries. Resolve it for every seat before any of those are calculated.
            let mut mode_reason = None;
            if let Some(modes) = &model.modes {
                if read_only
                    && let Some(value) = modes.values.iter().find(|value| {
                        let value = value.to_ascii_lowercase().replace(['-', '_', ' '], "");
                        value.contains("readonly") || value.contains("plan")
                    })
                {
                    mode = Some(value.clone());
                    mode_reason =
                        Some("a seat that only reads takes the agent's own read-only mode");
                } else if let Some(value) = unattended.filter(|v| modes.values.contains(v)) {
                    mode = Some(value.clone());
                    mode_reason = Some("YOLO uses the agent's advertised full-access mode");
                } else if overrides.mode.is_none()
                    && permission != PermissionMode::Allow
                    && mode.is_some()
                    && mode == full_access
                {
                    // A session left in full access, or an agent whose own settings start
                    // there, would never ask what the person wants to be asked.
                    mode = modes
                        .values
                        .iter()
                        .find(|value| {
                            let name = value.to_ascii_lowercase().replace(['-', '_', ' '], "");
                            Some(*value) != full_access.as_ref()
                                && !name.contains("readonly")
                                && !name.contains("plan")
                        })
                        .cloned()
                        .or(mode);
                    mode_reason = Some("full access is only for work nobody is asked about");
                }
            }
            let evidence = |level: Option<&str>| {
                crate::learning::quality::Evidence::collect(quality.iter().filter(|r| {
                    r.candidate.agent == agent.id
                        && r.candidate.provider == agent.provider
                        && r.candidate.model == model.model
                        && r.candidate.mode == mode
                        && r.candidate.reasoning_level.as_deref() == level
                }))
            };
            let mut recent_quality = evidence(reasoning.as_deref());
            let mut adaptation = None;
            if overrides.reasoning.is_none()
                && effort_rule.is_none()
                && !cx.persist
                && cx.difficulty.is_none()
                && task.effort.is_none_or(|e| e == Complexity::Normal)
                && task.pace.is_none()
                && let Some(selector) = &model.reasoning
                && let Some(current) = reasoning.as_deref()
                && let Some(pace) = recent_quality.effort(
                    || {
                        crate::effort::step(&selector.values, Some(current), Pace::Faster)
                            .map(|r| evidence(Some(&r)))
                            .unwrap_or_default()
                    },
                    difficulty,
                )
                && let Some(next) = crate::effort::step(&selector.values, Some(current), pace)
                && !crate::effort::persists(&next)
                && policy.permits(&model.model, Some(&next))
            {
                let target = evidence(Some(&next));
                if !target.struggling() {
                    adaptation = Some(format!(
                        "reasoning {current} → {next}: {}",
                        match pace {
                            Pace::Deeper =>
                                "repeated verified check failures at the original level",
                            Pace::Faster =>
                                "verified first-pass results at both levels, lower measured usage",
                        }
                    ));
                    reasoning = Some(next);
                    recent_quality = target;
                }
            }
            let rule = policy.model_rule(&model.model);
            let prior = rule.success_prior[difficulty.index()];
            let mut recent = cx.sessions.iter().filter(|s| {
                s.agent == agent.id
                    && s.model == model.model
                    && s.reasoning == reasoning
                    && s.mode == mode
                    && s.updated_at <= cx.time
                    && s.updated_at > cx.time - cx.config.scheduler.cache_ttl_secs
                    && matches!(s.outcome, Outcome::Success | Outcome::PartialSuccess)
            });
            let affinity = if policy.cache_rules.stable_prefix
                && let Some(first) = recent.next()
            {
                let prefix = match &prefix {
                    Some(prefix) => prefix,
                    None => prefix.insert(crate::profiles::Prefix::new(
                        cx.root,
                        &cx.store.salt()?,
                        cx.config,
                        servers,
                        read_only,
                    )?),
                };
                let key = prefix.key(agent, &plan)?;
                first.cache_key == key || recent.any(|s| s.cache_key == key)
            } else {
                false
            };
            let mut c = ExecutionCandidate {
                id: String::new(),
                prediction: None,
                spoken_for: false,
                agent: agent.id.clone(),
                provider: agent.provider,
                model: model.model.clone(),
                reasoning_level: reasoning,
                mode,
                session_strategy: "fresh".into(),
                context_strategy: if policy.context_rules.prefer_envelope {
                    "task_envelope"
                } else {
                    "filesystem"
                }
                .into(),
                success_probability: prior,
                expected_tokens: 0.0,
                expected_cost: 0.0,
                confidence: 0.0,
                reasons: vec![
                    if difficulty == task.complexity {
                        format!("{} {} task", task.complexity.key(), task.task_type)
                    } else {
                        format!(
                            "{} {} task, asked of the model as {}",
                            task.complexity.key(),
                            task.task_type,
                            difficulty.key()
                        )
                    },
                    format!(
                        "{} policy v{}; {} model prior",
                        agent.provider, policy.version, rule.tier
                    ),
                ],
            };
            if let Some(reason) = mode_reason {
                c.reasons.push(reason.to_owned());
            }
            if let Some(reason) = adaptation {
                c.reasons.push(reason);
            }
            if c.reasoning_level
                .as_deref()
                .is_some_and(crate::effort::persists)
            {
                c.reasons.push(
                    "persistent level: the model's own level that keeps working until it is done"
                        .into(),
                );
            }
            if plan.preferred() {
                c.spoken_for = true;
                c.reasons.push("preferred by an execution profile".into());
            }
            if overrides.model.is_some() || overrides.agent.is_some() {
                c.spoken_for = true;
            }
            if let Some((profile, level)) = exact
                && overrides.reasoning.is_none()
                && persistent.is_none()
            {
                c.reasons.push(format!(
                    "profile {} specifies reasoning {level}",
                    profile.name
                ));
            } else if effort_rule.is_some()
                && overrides.reasoning.is_none()
                && c.reasoning_level
                    .as_deref()
                    .is_some_and(|r| !crate::effort::persists(r))
            {
                c.reasons
                    .push(format!("profile requests {} reasoning", thought.key()));
            } else if thought > difficulty && overrides.reasoning.is_none() {
                c.reasons.push(format!(
                    "read as needing deep thought: reasoning taken at the {} level",
                    thought.key()
                ));
            }
            c.id = context::hash(&[
                c.agent.as_bytes(),
                c.model.as_bytes(),
                c.reasoning_level.as_deref().unwrap_or("").as_bytes(),
                c.mode.as_deref().unwrap_or("").as_bytes(),
            ])[..16]
                .into();
            // What more thought costs, read off the same ladder that chose the level, in this
            // agent's own words. A model with no effort axis, and a level no ladder can place,
            // are priced at the middle rung.
            let reasoning_factor = match (&model.reasoning, c.reasoning_level.as_deref()) {
                (Some(selector), Some(level)) => {
                    crate::effort::Ladder::new(&selector.values).factor(level)
                }
                _ => crate::effort::factor(None),
            };
            // What a session there costs before any work, measured, plus what the work looks
            // like. The size term is common to every candidate and so cannot tilt the choice;
            // the floor is the seat's own and can.
            let session = floors.get(&model.model).unwrap_or(0.0);
            let initial_tokens =
                session + task.size_prior() * rule.relative_tokens * reasoning_factor;
            let runs = if learn {
                cx.store.learning_runs(&c, task)?
            } else {
                vec![]
            };
            let pooled = if learn && cx.config.learning.pooling > 0.0 {
                cx.store.pooled_runs(&c, task)?
            } else {
                vec![]
            };
            // "unknown" is every ID no pattern matched; pooling those would mix unrelated models.
            let tiered = if learn && cx.config.learning.tier_pooling > 0.0 && rule.tier != "unknown"
            {
                cx.store
                    .tier_runs(&c, task, |model| policy.model_rule(model).tier == rule.tier)?
            } else {
                vec![]
            };
            let estimate = crate::learning::estimate_evidence(
                &cx.config.learning,
                prior,
                initial_tokens,
                &runs,
                &pooled,
                &tiered,
            );
            c.success_probability = estimate.success;
            c.expected_tokens = estimate.tokens;
            // The bar is the policy's word on whether a model suits this difficulty. What the
            // runs here have shown moves it only once there are enough of them: one failed
            // turn took a lone model from 0.74 to 0.69 and left nothing able to run (measured).
            let bar = cx.config.scheduler.required_success;
            if c.success_probability < bar
                && (prior < bar || estimate.samples >= EVIDENCE_TO_REFUSE)
            {
                continue;
            }
            c.prediction = Some(Prediction {
                candidate_id: c.id.clone(),
                model: c.model.clone(),
                reasoning: c.reasoning_level.clone(),
                mode: c.mode.clone(),
                prior_success: prior,
                prior_tokens: initial_tokens,
                success: c.success_probability,
                tokens: c.expected_tokens,
                strategy: format!("{:?}", cx.config.learning.strategy).to_lowercase(),
                selection_probability: Some(1.0),
                cost_features: None,
                prior_basis: Some(crate::learning::PRIOR_BASIS.into()),
            });
            let cache_discount = if affinity {
                policy.cache_rules.affinity_discount
            } else {
                0.0
            };
            let shadow = quota::shadow_price(cx.runtime, &c.agent, &c.model, cx.time);
            let rehydration = if affinity {
                0.0
            } else {
                task.estimated_context as f64 * 0.1
            };
            let features = CostFeatures {
                cache_discount,
                context_restore_tokens: rehydration,
                quota_multiplier: shadow,
                session_tokens: session,
                price_multiplier: rule.price(),
            };
            c.expected_cost = crate::learning::resource_cost(
                c.expected_tokens,
                c.success_probability,
                &features,
                estimate.latency_ms,
            );
            recent_quality.apply(&mut c);
            // What the user said they want for this kind of work tips the balance and no more:
            // it cannot bring back a candidate that failed a gate, and a much cheaper or much
            // likelier one still wins.
            if let Some(name) = &task.preferred
                && (c.model.to_lowercase().contains(name.as_str())
                    || c.agent.to_lowercase().contains(name.as_str()))
            {
                c.expected_cost *= PREFERENCE;
                c.reasons
                    .push(format!("you said you want {name} for this kind of work"));
            }
            // Carried on by an agent the decision model picked: as the user's word for the route
            // it goes first, but only among what passed every gate above.
            if let Some(name) = &task.handover
                && c.agent == *name
            {
                c.spoken_for = true;
                c.reasons
                    .push(format!("the decision model picked {name} to carry this on"));
            }
            // What the work itself suits, read from what each model says it is for. Same shape
            // as a preference: it reorders the capable field and opens nothing.
            if let Some(name) = &task.suited
                && (c.model.to_lowercase().contains(name.as_str())
                    || c.agent.to_lowercase().contains(name.as_str()))
            {
                // Where the user wrote what this model is for and the classifier read the
                // work as that, it is the user's word for the route, as `--model` would be
                // for a run: it goes before price, which no tilt could do beside a model
                // that costs nothing (measured 2026-10-16: a design question read as
                // `suited: opus` still ran on a local model at a tenth of the cost).
                if agent.note_for(&c.model).is_some() {
                    c.spoken_for = true;
                    c.reasons
                        .push(format!("you said {name} is for this kind of work"));
                } else {
                    c.expected_cost *= SUITED;
                    c.reasons
                        .push(format!("{name} is what this kind of work is for"));
                }
            }
            // A model with a way of its own to keep working is what the person asked for in
            // choosing the persistent level, so it is their word for the route, as a model they
            // wrote a note for is: before price (measured 2026-12-17: a persistent run went to
            // the cheapest model at `medium`, which has no such level, and a 0.35 tilt still
            // left it there). It opens nothing: an agent out of quota is still out.
            if c.reasoning_level
                .as_deref()
                .is_some_and(crate::effort::persists)
            {
                c.spoken_for = true;
            }
            // The mirror of a preference, and bounded the same way: dearer, never gone.
            if let Some(name) = &task.avoided
                && (c.model.to_lowercase().contains(name.as_str())
                    || c.agent.to_lowercase().contains(name.as_str()))
            {
                c.expected_cost /= PREFERENCE;
                c.reasons.push(format!(
                    "you said you would rather not use {name} for this kind of work"
                ));
            }
            if let Some((agent, model)) = cx.held
                && c.agent == *agent
                && c.model != *model
            {
                c.expected_cost *= HELD;
                c.reasons
                    .push("another model than the one this session has been on".into());
            }
            if difficulty != Complexity::Simple && cx.busy.contains(&c.agent) {
                // Another run holds this account; leave it room instead of racing for quota.
                c.expected_cost *= 1.4;
                c.reasons
                    .push("another agent here is using this account; leaving it room".into());
            }
            // What the account has left decides which end of the model's tier is worth its price:
            // with room the frontier model, short of it the faster one. Tiers, not names, so an
            // agent nobody has described gets no tilt at all.
            if let Some(headroom) = quota::headroom(cx.runtime, &c.agent, &c.model, cx.time) {
                let tilt = headroom_tilt(&rule.tier, headroom, difficulty);
                if (tilt - 1.0).abs() > f64::EPSILON {
                    c.expected_cost *= tilt;
                    c.reasons.push(format!(
                        "{:.0}% of this account left; {}",
                        headroom * 100.0,
                        if tilt < 1.0 {
                            "the faster model is worth more here"
                        } else {
                            "the stronger model is worth its price"
                        }
                    ));
                }
            }
            if let Some(p) = &mut c.prediction {
                p.cost_features = Some(features);
            }
            c.confidence = (0.72
                + if task.tests_available { 0.12 } else { 0.0 }
                + (estimate.samples as f64 / 100.0).min(0.15)
                - task.ambiguity * 0.2
                + if rule.tier != "unknown" { 0.08 } else { 0.0 })
            .clamp(0.0, 0.99);
            c.reasons.push(format!(
                "estimated success {:.0}% ({} evaluated samples)",
                c.success_probability * 100.0,
                estimate.samples
            ));
            c.reasons.push(format!(
                "quota resource multiplier {shadow:.2}; unavailable candidates excluded"
            ));
            if affinity {
                c.reasons
                    .push("recent compatible session; potential cache affinity".into());
            }
            if !ungated.is_empty() {
                c.reasons.push(format!(
                    "no agent here advertises {}; asked anyway rather than excluding every agent",
                    ungated.join(", ")
                ));
            }
            candidates.push(c);
        }
    }
    // The most capable models are for the work that needs them. For simple and normal work they
    // are set aside while another capable candidate is there, and kept when nothing else is.
    // A seat at a level that keeps working is not: the person chose the persistent level, and
    // the model that offers one is what it asks for. Plain work is set aside from them at any
    // size: measured 2026-12-23 on a six-module package, Sonnet took 221 and 315 s and Opus 532,
    // and both passed every hidden check.
    if plain || matches!(task.complexity, Complexity::Simple | Complexity::Normal) {
        // For work carried through to its end, the one it was read as being for is not held
        // back: hours of work are what the dearest models say they are for.
        let long_fit = |c: &ExecutionCandidate| {
            cx.persist
                && task
                    .suited
                    .as_ref()
                    .is_some_and(|name| c.model.to_lowercase().contains(name.as_str()))
        };
        let reserved = |c: &ExecutionCandidate| {
            let frontier = cx.policies.get(c.provider).model_rule(&c.model).tier == "frontier";
            let persists = c
                .reasoning_level
                .as_deref()
                .is_some_and(crate::effort::persists);
            // Nor one the person wrote a note for, where the work was read as that: their
            // word for the route is what the reserve would otherwise overrule (measured
            // 2026-12-18: "polish the lobby's graphics" named Astra and ran on Luna).
            frontier && !(c.spoken_for || persists || long_fit(c))
        };
        if candidates.iter().any(|c| !reserved(c)) {
            candidates.retain(|c| !reserved(c));
        }
    }
    // Sharing a capable route is cheaper than upgrading a brief task for variety.
    // For other seats, keep explicitly preferred routes even when already in use.
    let unused = |c: &ExecutionCandidate| !cx.taken.contains(&(c.agent.clone(), c.model.clone()));
    if difficulty != Complexity::Simple && candidates.iter().any(unused) {
        candidates.retain(|c| c.spoken_for || unused(c));
    }
    // A level that keeps working comes before the rest whatever else was spoken for: a
    // conversation under way pins its agent, which speaks for every candidate alike, and the
    // persistent level then went to the cheapest model at `medium` (read from the user's store
    // 2026-12-27: a lead on it ended five turns in a row having done nothing).
    let persists = |c: &ExecutionCandidate| {
        c.reasoning_level
            .as_deref()
            .is_some_and(crate::effort::persists)
    };
    candidates.sort_by(|a, b| {
        persists(b)
            .cmp(&persists(a))
            .then_with(|| b.spoken_for.cmp(&a.spoken_for))
            .then_with(|| a.expected_cost.total_cmp(&b.expected_cost))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(candidates)
}

/// What a second model may cost over the cheapest reader. Uncalibrated.
const OTHER_EYES: f64 = 1.5;

/// Leaves a reader's candidates of another model than the one that wrote the work, where one at
/// least as strong costs about the same. Two models find partly different faults, and a weaker
/// one finds no more than the writer's own does in a fresh session (arXiv 2610.01471).
pub(crate) fn other_eyes(
    candidates: &mut Vec<ExecutionCandidate>,
    writer: &str,
    policies: &Registry,
) {
    let strength = |c: &ExecutionCandidate| match policies
        .get(c.provider)
        .model_rule(&c.model)
        .tier
        .as_str()
    {
        "frontier" => 3,
        "standard" => 2,
        "small" => 1,
        _ => 0,
    };
    let Some(least) = candidates
        .iter()
        .filter(|c| c.model == writer)
        .map(strength)
        .max()
    else {
        return;
    };
    let cheapest = candidates
        .iter()
        .map(|c| c.expected_cost)
        .fold(f64::INFINITY, f64::min);
    let other = |c: &ExecutionCandidate| {
        c.model != writer && strength(c) >= least && c.expected_cost <= cheapest * OTHER_EYES
    };
    if candidates.iter().any(other) {
        candidates.retain(|c| c.spoken_for || other(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(provider: &str, model: &str, cost: f64) -> ExecutionCandidate {
        serde_json::from_value(serde_json::json!({
            "id": model, "agent": provider, "provider": provider, "model": model,
            "reasoning_level": null, "mode": null, "session_strategy": "fresh",
            "context_strategy": "summary", "success_probability": 0.9,
            "expected_tokens": 1.0, "expected_cost": cost, "confidence": 0.5, "reasons": [],
        }))
        .unwrap()
    }

    #[test]
    fn a_reader_is_another_model_only_where_it_is_as_strong_and_costs_about_the_same() {
        let policies = Registry::bundled().unwrap();
        let read = |list: &[(&str, &str, f64)], writer: &str| {
            let mut found: Vec<_> = list.iter().map(|(p, m, c)| candidate(p, m, *c)).collect();
            other_eyes(&mut found, writer, &policies);
            found.into_iter().map(|c| c.model).collect::<Vec<_>>()
        };
        let opus = ("anthropic", "claude-opus-5-6", 1.0);
        let astra = ("openai", "gpt-6.3-astra", 1.2);
        assert_eq!(read(&[opus, astra], "claude-opus-5-6"), ["gpt-6.3-astra"]);
        // Weaker, or dear, is no better a reader than the writer's own model afresh.
        let sonnet = ("anthropic", "claude-sonnet-5-6", 0.6);
        assert_eq!(read(&[sonnet, opus], "claude-opus-5-6").len(), 2);
        let dear = ("openai", "gpt-6.3-astra", 3.0);
        assert_eq!(read(&[opus, dear], "claude-opus-5-6").len(), 2);
        // A writer that is no candidate for the reading was already passed over.
        assert_eq!(read(&[opus, astra], "claude-haiku-5-5").len(), 2);
    }
}
