//! Routing advisers: coding agents asked over ACP to choose one supplied candidate ID.
//! Each session starts in an empty temporary directory with every permission denied.
use crate::{
    acp::{Client, ExecutionEvent},
    agents::{AgentError, ErrorKind},
    config::{AgentConfig, Config, LearningStrategy, RouterConfig},
    policy::Registry,
    router::scorer::{self, ScoringContext},
    storage::Store,
    types::{Complexity, ExecutionCandidate, Overrides, TaskDescriptor, Usage, now},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, time::Duration};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const INSTRUCTION: &str = "You are a routing adviser, not a coding agent. Do not read files, run commands or use any tool. Choose one supplied candidate to minimize expected resources to successful completion. Reply ONLY with a JSON object: {\"candidate_id\":\"<supplied id>\"}.";
const MAX_REPLY: usize = 65_536;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Advice {
    pub candidate_id: String,
}

/// Only classification features and opaque candidates: no task text, filenames or repository paths.
pub fn request(task: &TaskDescriptor, candidates: &[ExecutionCandidate]) -> String {
    let descriptor = json!({"task_type": task.task_type, "language": task.language, "framework": task.framework,
        "scope": task.estimated_scope, "context_size": task.estimated_context, "complexity": task.complexity,
        "ambiguity": task.ambiguity, "long_horizon": task.long_horizon, "tests_available": task.tests_available});
    let choices: Vec<_> = candidates.iter().take(12).map(|c| json!({"id":c.id,"agent":c.agent,"model":c.model,"reasoning":c.reasoning_level,"success":c.success_probability,"cost":c.expected_cost})).collect();
    format!(
        "{INSTRUCTION}\n\n{}",
        json!({"task": descriptor, "candidates": choices})
    )
}

pub fn review(votes: &[String]) -> String {
    json!({"peer_candidate_votes": votes, "instruction": "Review these peer votes independently. Keep or revise your candidate choice; reply with the same JSON schema."}).to_string()
}

/// Conservative tokens for one turn: text as UTF-8 bytes (not assuming English
/// tokenization), the agent's session overhead and the expected reply.
pub fn turn_estimate(config: &RouterConfig, text: usize) -> usize {
    text + 128 + config.overhead() + config.max_output_tokens as usize
}

pub fn parse(reply: &str, candidates: &[ExecutionCandidate]) -> Option<Advice> {
    crate::context::trailing_json::<Advice>(reply)
        .filter(|a| candidates.iter().take(12).any(|c| c.id == a.candidate_id))
}

/// What an adviser session needs to launch its agent and choose a model for its role.
pub struct Selection<'a> {
    pub config: &'a Config,
    pub policies: &'a Registry,
    pub store: &'a Store,
    /// Difficulty of the routing decision, used only to choose a default model.
    pub complexity: Complexity,
    /// The instruction the session exists to follow. Given, it replaces the agent's own system
    /// prompt and nothing else of the agent's is loaded (`discovery::lean`); the question then
    /// costs what the question costs, not what a coding session opens with.
    pub lean: Option<String>,
    /// The purpose whose recorded answers say which of the agent's models has answered
    /// fastest here. Given, a model measured faster than the scorer's first choice is taken
    /// instead of it, so an agent from any vendor — one no policy tells apart — still settles
    /// on its fastest model. Untimed models keep the scorer's order: it is how they get timed.
    pub timed: Option<&'static str>,
    /// The session may search and fetch from the web (and still write and run nothing): for
    /// looking a model up (`research`), which a session with no tools cannot do.
    pub web: bool,
    /// The answer decides something for the person (a pace, a level, whether they asked for a
    /// server): no `local` or `free` model is asked. Measured 2026-12-17: with Claude and Codex
    /// unreachable a free OpenCode model confirmed a plain request as a hurry, which is the
    /// misreading the confirmation exists to stop. Nobody answering moves nothing; a weak
    /// answer moves the wrong way.
    pub judge: bool,
}

/// Tiers that never decide for the person (`Selection::judge`).
const UNJUDGING: [&str; 2] = ["local", "free"];

/// Without an explicit model, score the agent's advertised models like execution candidates
/// for a routing decision of the seat's difficulty: the provider policy's success floor, hard
/// constraints, quota and cost apply. Coding history is ignored (static estimates).
fn choose(
    client: &Client,
    agent: &AgentConfig,
    choice: &RouterConfig,
    selection: &Selection<'_>,
    root: &Path,
) -> Result<(String, Option<String>)> {
    let mut scoring = selection.config.clone();
    scoring.learning.strategy = LearningStrategy::Static;
    scoring.profiles.clear();
    scoring.scheduler.permission = crate::config::PermissionMode::Deny;
    let task = TaskDescriptor::synthetic("routing", selection.complexity);
    let overrides = Overrides {
        reasoning: choice.reasoning.clone(),
        ..Overrides::default()
    };
    let runtime = selection.store.runtime()?;
    let ranked = scorer::candidates(
        &[(agent, &client.capabilities)],
        &ScoringContext {
            task: &task,
            overrides: &overrides,
            config: &scoring,
            policies: selection.policies,
            store: selection.store,
            runtime: &runtime,
            sessions: &[],
            root,
            time: now(),
            busy: &[],
            taken: &[],
            difficulty: None,
            persist: false,
            held: None,
        },
    )?;
    let models = &client.capabilities.models;
    let judging = |model: &str| {
        !UNJUDGING.contains(
            &selection
                .policies
                .get(agent.provider)
                .model_rule(model)
                .tier
                .as_str(),
        )
    };
    let ranked: Vec<_> = ranked
        .into_iter()
        .filter(|c| !selection.judge || judging(&c.model))
        .collect();
    let mut ranked = ranked.into_iter();
    match ranked.next() {
        Some(mut best) => {
            let took = selection
                .timed
                .and_then(|purpose| {
                    selection
                        .store
                        .advice_latency_models(purpose, &agent.id, 64)
                        .ok()
                })
                .unwrap_or_default();
            if let Some(mut time) = took.get(&best.model).copied() {
                for candidate in ranked {
                    if let Some(faster) = took.get(&candidate.model).copied()
                        && faster < time
                    {
                        time = faster;
                        best = candidate;
                    }
                }
            }
            Ok((best.model, best.reasoning_level))
        }
        // A single advertised model leaves nothing to choose.
        None if models.len() == 1 && (!selection.judge || judging(&models[0].model)) => {
            Ok((models[0].model.clone(), choice.reasoning.clone()))
        }
        None => Err(AgentError::new(
            ErrorKind::Configuration,
            "no eligible available model for routing advice; set `model`",
        )
        .into()),
    }
}

pub struct Session {
    client: Client,
    events: UnboundedReceiver<ExecutionEvent>,
    timeout: Duration,
    _workspace: tempfile::TempDir,
}

impl Session {
    pub async fn start(config: &RouterConfig, selection: &Selection<'_>) -> Result<Self> {
        let agent = selection
            .config
            .agents
            .iter()
            .find(|a| a.id == config.agent && a.enabled)
            .with_context(|| format!("unknown or disabled adviser agent: {}", config.agent))?;
        let timeout = Duration::from_secs(config.timeout_secs);
        let start = async {
            let mut launch = crate::discovery::prepare(
                agent,
                &selection.config.discovery,
                selection.store.data_dir(),
            )
            .await?;
            let workspace = tempfile::tempdir()?;
            let lean = agent.lean_session();
            let meta = selection.lean.as_deref().and_then(|instruction| {
                crate::discovery::lean(&mut launch, workspace.path(), instruction, &lean)
            });
            let (tx, events) = unbounded_channel();
            let client = if selection.web {
                Client::start_researcher(
                    launch,
                    workspace.path(),
                    timeout,
                    Some(tx),
                    config.model.as_deref(),
                )
                .await?
            } else {
                Client::start_isolated(
                    launch,
                    workspace.path(),
                    timeout,
                    Some(tx),
                    config.model.as_deref(),
                    meta,
                )
                .await?
            };
            let (model, reasoning) = match &config.model {
                Some(model) => (model.clone(), config.reasoning.clone()),
                None => choose(&client, agent, config, selection, workspace.path())?,
            };
            client.use_model(&model).await?;
            if let Some(level) = &reasoning {
                client.use_reasoning(level).await?;
            }
            anyhow::Ok(Self {
                client,
                events,
                timeout,
                _workspace: workspace,
            })
        };
        tokio::time::timeout(timeout, start)
            .await
            .map_err(|_| AgentError::new(ErrorKind::Timeout, "adviser session start timed out"))?
    }

    /// One turn. Usage is returned even when the turn fails.
    pub async fn ask(&mut self, text: String) -> (Result<String>, Usage) {
        let mut reply = String::new();
        let result = {
            let prompt = self.client.prompt(text, self.timeout);
            tokio::pin!(prompt);
            loop {
                tokio::select! {
                    done = &mut prompt => break done,
                    Some(event) = self.events.recv() => collect(event, &mut reply),
                }
            }
        };
        while let Ok(event) = self.events.try_recv() {
            collect(event, &mut reply);
        }
        let usage = self.client.usage();
        let result = match result {
            Ok(true) => Ok(reply),
            Ok(false) => {
                Err(AgentError::new(ErrorKind::Other, "adviser did not finish its turn").into())
            }
            Err(error) => Err(error.into()),
        };
        (result, usage)
    }

    /// The model actually in use, as reported by the agent.
    pub fn model(&self) -> String {
        self.client
            .current_model()
            .unwrap_or_else(|| "agent-default".into())
    }
    pub fn reasoning(&self) -> Option<String> {
        self.client.current_reasoning()
    }

    pub async fn stop(mut self) {
        self.client.stop().await;
    }
}

fn collect(event: ExecutionEvent, reply: &mut String) {
    match event {
        ExecutionEvent::Text(chunk, _) if reply.len() + chunk.len() <= MAX_REPLY => {
            reply.push_str(&chunk)
        }
        ExecutionEvent::Text(..) | ExecutionEvent::Finished | ExecutionEvent::Progress(_) => {}
        ExecutionEvent::Permission(_, answer) => {
            let _ = answer.send(None);
        }
    }
}
