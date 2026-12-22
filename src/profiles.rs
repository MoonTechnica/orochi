//! Execution profiles are local policy. ACP discovery, classifiers and advisers never run
//! commands or receive instructions from a profile.
mod adaptive;
mod hooks;
pub(crate) use hooks::Invocation;
pub use hooks::{Event, Hook};

use crate::{
    config::{AgentConfig, Config, McpServerConfig, names},
    skills::{self, Skill},
    types::{Complexity, TaskDescriptor},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub disabled: bool,
    pub agents: Vec<String>,
    pub models: Vec<String>,
    pub tasks: Vec<String>,
    pub languages: Vec<String>,
    pub complexities: Vec<Complexity>,
    pub read_only: Option<bool>,
    pub prefer: bool,
    pub effort: Option<Complexity>,
    /// Exact ACP thought_level. Use effort for a portable rule across adapters.
    pub reasoning: Option<String>,
    /// Omission inherits everything. An explicit empty list gives this route nothing.
    pub skills: Option<Vec<String>>,
    pub mcp: Option<Vec<String>>,
    pub require_mcp: Vec<String>,
    pub system_prompt: String,
    pub hooks: Vec<Hook>,
}

pub(crate) fn validate(profiles: &[Profile]) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut prompt_chars = 0;
    let mut hooks = 0;
    for p in profiles {
        ensure!(
            !p.name.trim().is_empty()
                && p.name.len() <= 128
                && !p.name.chars().any(char::is_control)
                && seen.insert(&p.name),
            "execution profiles need distinct, non-empty names of at most 128 bytes"
        );
        if let Some(level) = &p.reasoning {
            ensure!(
                p.effort.is_none()
                    && !level.is_empty()
                    && level == level.trim()
                    && level.len() <= 256
                    && !level.chars().any(char::is_control)
                    && !crate::effort::persists(level),
                "profile {} needs either effort or an exact non-persistent reasoning value",
                p.name
            );
        }
        for pattern in p
            .agents
            .iter()
            .chain(&p.models)
            .chain(&p.tasks)
            .chain(&p.languages)
            .chain(p.skills.iter().flatten())
            .chain(p.mcp.iter().flatten())
        {
            ensure!(
                !pattern.trim().is_empty()
                    && pattern.len() <= 256
                    && !pattern.chars().any(char::is_control),
                "invalid selector in profile {}",
                p.name
            );
        }
        for name in &p.require_mcp {
            ensure!(
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    && p.mcp.as_ref().is_none_or(|list| matches_any(list, name)),
                "profile {} needs an allowed MCP server name, got {name:?}",
                p.name
            );
        }
        prompt_chars += p.system_prompt.chars().count();
        hooks += p.hooks.len();
        for hook in &p.hooks {
            hook.validate(&p.name)?;
        }
    }
    ensure!(
        prompt_chars <= 32_768,
        "profile instructions exceed 32768 characters"
    );
    ensure!(hooks <= 32, "at most 32 execution hooks may be configured");
    Ok(())
}

fn matches_any(patterns: &[String], value: &str) -> bool {
    patterns.iter().any(|pattern| names(pattern, value))
}

fn matches_selector(patterns: &[String], value: &str) -> bool {
    patterns.is_empty() || matches_any(patterns, value)
}

impl Profile {
    fn applies(&self, task: &TaskDescriptor, agent: &str, read_only: bool) -> bool {
        !self.disabled
            && matches_selector(&self.agents, agent)
            && matches_selector(&self.tasks, &task.task_type)
            && matches_selector(&self.languages, &task.language)
            && (self.complexities.is_empty() || self.complexities.contains(&task.complexity))
            && self.read_only.is_none_or(|value| value == read_only)
    }
}

/// Chat can ask for OAuth before choosing a route. Do not contact a server excluded
/// by every possible route. An open roster has no concrete model until discovery.
pub(crate) fn may_use_server(
    config: &Config,
    task: &TaskDescriptor,
    overrides: &crate::types::Overrides,
    name: &str,
) -> bool {
    if config.profiles.is_empty() {
        return true;
    }
    config
        .agents
        .iter()
        .filter(|agent| {
            agent.enabled
                && !agent.routing_only
                && overrides.agent.as_ref().is_none_or(|id| id == &agent.id)
        })
        .any(|agent| {
            let allows = |model: &str| {
                Plan::matching(config, task, &agent.id, model, false).allows_server(name)
            };
            if let Some(model) = &overrides.model {
                allows(model)
            } else if agent.models.is_empty()
                || agent.models.iter().any(|model| model.contains('*'))
            {
                allows("")
            } else {
                agent.models.iter().any(|model| allows(model))
            }
        })
}

/// Shared by all candidates in a scoring pass. Only salted digests leave this process.
pub(crate) struct Prefix<'a> {
    project: String,
    config: &'a Config,
    servers: &'a [McpServerConfig],
}

impl<'a> Prefix<'a> {
    pub fn new(
        root: &Path,
        salt: &str,
        config: &'a Config,
        servers: &'a [McpServerConfig],
        read_only: bool,
    ) -> Result<Self> {
        let scope = serde_json::to_string(&(&config.extensions, &config.adaptive, read_only))?;
        Ok(Self {
            project: crate::context::cache_key(root, salt, &scope),
            config,
            servers,
        })
    }

    pub fn key(&self, agent: &AgentConfig, plan: &Plan<'_>) -> Result<String> {
        // Use the configured launch in both live and offline routing. A prepared
        // adapter can have extra PATH entries, resolved paths or a VM wrapper.
        let launch = self
            .config
            .agents
            .iter()
            .find(|a| a.id == agent.id)
            .unwrap_or(agent);
        let settings = serde_json::to_vec(&(
            &launch.id,
            launch.provider,
            &launch.harness,
            &launch.command,
            &launch.args,
            &launch.env,
            agent.sandboxed,
            plan.instructions().collect::<Vec<_>>(),
            plan.matches
                .iter()
                .filter_map(|p| p.skills.as_ref())
                .collect::<Vec<_>>(),
            self.servers
                .iter()
                .filter(|s| plan.allows_server(&s.name))
                .collect::<Vec<_>>(),
            plan.hooks()
                .filter(|(_, h)| h.event == Event::BeforePrompt)
                .collect::<Vec<_>>(),
        ))?;
        Ok(crate::context::hash(&[self.project.as_bytes(), &settings]))
    }
}

pub(crate) struct Plan<'a> {
    matches: Vec<&'a Profile>,
    task: &'a TaskDescriptor,
    adaptive: &'a crate::config::AdaptiveConfig,
    guidance: Option<&'static str>,
    pub meta: Option<crate::discovery::Meta>,
}

impl<'a> Plan<'a> {
    pub fn matching(
        config: &'a Config,
        task: &'a TaskDescriptor,
        agent: &str,
        model: &str,
        read_only: bool,
    ) -> Self {
        let matches: Vec<_> = config
            .profiles
            .iter()
            .filter(|p| p.applies(task, agent, read_only) && matches_selector(&p.models, model))
            .collect();
        let guidance = if config.adaptive.instructions
            && matches.iter().all(|p| p.system_prompt.trim().is_empty())
        {
            adaptive::guidance(task, read_only)
        } else {
            None
        };
        Self {
            matches,
            task,
            adaptive: &config.adaptive,
            guidance,
            meta: None,
        }
    }

    /// Only the selected route needs to construct adapter-specific session metadata.
    pub fn resolve(
        config: &'a Config,
        task: &'a TaskDescriptor,
        agent: &str,
        model: &str,
        read_only: bool,
    ) -> Self {
        let mut plan = Self::matching(config, task, agent, model, read_only);
        if plan.instructions().next().is_some()
            && let Some(harness) = config
                .agents
                .iter()
                .find(|a| a.id == agent)
                .and_then(crate::harness::of)
            && let Some(template) = &harness.prompt_meta
        {
            let text = plan.instructions().collect::<Vec<_>>().join("\n\n");
            plan.meta = crate::discovery::instruction_meta(template, &text);
        }
        plan
    }

    /// Check required capabilities before exposing a conversation to an agent. A refit
    /// with model-specific tools or instructions also needs a choice before loading.
    pub fn can_load_directly(
        config: &Config,
        task: &TaskDescriptor,
        agent: &str,
        model: Option<&str>,
        read_only: bool,
    ) -> bool {
        !config.profiles.iter().any(|p| {
            let required = !p.require_mcp.is_empty() || p.reasoning.is_some();
            p.applies(task, agent, read_only)
                && match model {
                    Some(id) => required && matches_selector(&p.models, id),
                    None => {
                        required
                            || (!p.models.is_empty()
                                && (p.mcp.is_some() || !p.system_prompt.is_empty()))
                    }
                }
        })
    }

    pub fn preferred(&self) -> bool {
        self.matches.iter().any(|p| p.prefer)
    }

    pub fn effort_rule(&self) -> Option<&'a Profile> {
        self.matches
            .iter()
            .rev()
            .copied()
            .find(|p| p.effort.is_some() || p.reasoning.is_some())
    }

    pub fn allows_server(&self, name: &str) -> bool {
        self.matches
            .iter()
            .all(|p| p.mcp.as_ref().is_none_or(|list| matches_any(list, name)))
    }

    pub fn required_servers(&self) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.matches.iter().flat_map(|&p| {
            p.require_mcp
                .iter()
                .map(move |s| (p.name.as_str(), s.as_str()))
        })
    }

    pub fn select_servers(&self, servers: &[McpServerConfig]) -> Vec<McpServerConfig> {
        servers
            .iter()
            .filter(|s| self.allows_server(&s.name))
            .cloned()
            .collect()
    }

    fn allows_skill(&self, skill: &Skill) -> bool {
        self.matches.iter().all(|p| {
            p.skills
                .as_ref()
                .is_none_or(|list| matches_any(list, &skill.name) || matches_any(list, &skill.id))
        })
    }

    pub fn hooks(&self) -> impl Iterator<Item = (&str, &Hook)> {
        self.matches
            .iter()
            .flat_map(|p| p.hooks.iter().map(|hook| (p.name.as_str(), hook)))
    }

    fn instructions(&self) -> impl Iterator<Item = &str> {
        self.matches
            .iter()
            .map(|p| p.system_prompt.trim())
            .filter(|s| !s.is_empty())
            .chain(self.guidance)
    }

    /// ACP v1 has no portable system role. Use an adapter's append template where
    /// supported and an explicit preamble everywhere else. Hook text stays at user level.
    pub fn prompt(&self, note: Option<skills::Note>, hook_context: &str, text: String) -> String {
        let mut prefix = if self.meta.is_some() {
            String::new()
        } else {
            self.instructions().collect::<Vec<_>>().join("\n\n")
        };
        if !hook_context.is_empty() {
            prefix.push_str(hook_context);
        }
        let mut parts = Vec::new();
        if !prefix.is_empty() {
            parts.push(format!(
                "Orochi instructions for this turn:\n{}",
                prefix.trim()
            ));
        }
        if let Some(note) = note {
            parts.push(note.text);
        }
        if parts.is_empty() {
            return text;
        }
        parts.push(text);
        parts.join("\n\n")
    }

    pub fn preview(
        &self,
        note: Option<skills::Note>,
        inventory: &crate::mcp::Inventory,
        support: crate::mcp::Support,
        sandboxed: bool,
        read_only: bool,
        root: &Path,
    ) -> Preview {
        let mut names = Vec::new();
        let mut skipped_mcp = Vec::new();
        for server in inventory
            .servers
            .iter()
            .filter(|s| self.allows_server(&s.name))
        {
            if crate::mcp::destination(server, support, sandboxed).is_ok() {
                names.push(server.name.clone());
            } else {
                skipped_mcp.push(server.name.clone());
            }
        }
        Preview {
            sandboxed,
            read_only,
            profiles: self.matches.iter().map(|p| p.name.clone()).collect(),
            native_system_prompt: self.meta.is_some(),
            automatic_instructions: self.guidance.is_some(),
            automatic_hooks: self.automatic_hooks(root, sandboxed, read_only),
            deferred_mcp: inventory.deferred.clone(),
            system_prompt_chars: self.instructions().map(|s| s.chars().count()).sum(),
            skills: note.as_ref().map(|n| n.names.clone()).unwrap_or_default(),
            skill_chars: note.as_ref().map_or(0, |n| n.text.chars().count()),
            mcp: names,
            skipped_mcp,
            hooks: self.hooks().map(|(_, h)| h.event).collect(),
        }
    }
}

/// One lazy catalog per request, shared by retries and parallel seats. Avoid visiting
/// any skill folder if this turn cannot offer a skill.
pub(crate) struct Catalog {
    root: std::path::PathBuf,
    skills: std::sync::OnceLock<Vec<Skill>>,
}

impl Catalog {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            skills: Default::default(),
        }
    }

    pub fn note(
        &self,
        plan: &Plan<'_>,
        config: &crate::config::ExtensionsConfig,
        data: &Path,
        sandboxed: bool,
        task: &str,
        fresh: bool,
    ) -> Option<skills::Note> {
        if sandboxed
            || config.note_chars == 0
            || plan
                .matches
                .iter()
                .any(|p| p.skills.as_ref().is_some_and(Vec::is_empty))
            || (!fresh && !skills::has_invocation(task))
        {
            return None;
        }
        let catalog = self.skills.get_or_init(|| {
            let mut catalog = skills::all(data, config);
            if plan.adaptive.project_skills {
                skills::add_project(&mut catalog, &self.root, config);
            }
            catalog.retain(|s| s.enabled);
            catalog
        });
        let mut offered: Vec<_> = catalog.iter().filter(|s| plan.allows_skill(s)).collect();
        let rank = fresh
            && plan.adaptive.skill_limit > 0
            && plan.matches.iter().all(|p| p.skills.is_none());
        if rank {
            skills::focus(&mut offered, task, plan.task, plan.adaptive.skill_limit);
        }
        skills::for_task(offered.into_iter(), config.note_chars, task, fresh, rank)
    }
}

/// The dry run deliberately omits instruction text, commands, paths, headers and arguments.
#[derive(Debug, Serialize)]
pub struct Preview {
    pub sandboxed: bool,
    pub read_only: bool,
    pub profiles: Vec<String>,
    pub native_system_prompt: bool,
    pub automatic_instructions: bool,
    pub automatic_hooks: Vec<&'static str>,
    pub deferred_mcp: Vec<String>,
    pub system_prompt_chars: usize,
    pub skills: Vec<String>,
    pub skill_chars: usize,
    pub mcp: Vec<String>,
    pub skipped_mcp: Vec<String>,
    pub hooks: Vec<Event>,
}
