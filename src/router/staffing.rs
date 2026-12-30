//! The same resource decision feeds previews, chat and the actual batch admission.
//! An estimate never launches a writer. The lead must supply independent work with
//! concrete output paths, which the host validates a second time at integration.
use super::{profiler, roles};
use crate::{
    config::{Config, OrgConfig},
    storage::Store,
    types::{Complexity, Level, RuntimeState, RuntimeStatus, TaskDescriptor, now},
};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct WritingBranch {
    pub role: String,
    pub members: usize,
    pub depth: usize,
    pub reports: Vec<WritingBranch>,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct Staffing {
    /// Lowered at runtime for other active jobs and account pressure.
    pub limit: usize,
    pub suggested: usize,
    pub readers: usize,
    pub writers: usize,
    pub direct_writers: usize,
    pub direct_writing_leads: usize,
    /// Levels of writers below the root lead.
    pub depth: usize,
    pub branches: Vec<WritingBranch>,
    pub evidence: Option<RequestedWork>,
    pub requested: Option<usize>,
    pub reason: &'static str,
    pub base: Option<String>,
    /// See [`Self::lead_first`].
    #[serde(skip)]
    lead_first: bool,
    #[serde(skip)]
    checking: &'static str,
    /// The person asked for the work to be done side by side.
    #[serde(skip)]
    divide: bool,
}

/// Account-level pressure only. A single model in cooldown must not close all the other lanes.
pub fn capacity(
    config: &Config,
    store: &Store,
    task: &TaskDescriptor,
    request: &str,
) -> (usize, &'static str) {
    if task.seats == Some(1)
        || profiler::solo_request(request)
        || request_depth(config.org.max_depth, request) == 0
        || economical(request)
        || (profiler::mechanical_edit(request) && !profiler::explicit_team(request))
    {
        return (1, "single");
    }
    let limit = config.org.max_members.min(roles::MAX_TEAM);
    let mut reason = if limit < roles::MAX_TEAM {
        "organization"
    } else {
        "capacity"
    };
    let mut cap = limit;
    if let Some(n) = task.seats.filter(|_| task.collaborative)
        && n <= cap
    {
        cap = n.max(1);
        reason = "requested";
    }
    if let Some((accounts, quota_reason)) = account_limit(config, store) {
        return (cap.min(accounts), quota_reason);
    }
    if config.org.cost_gate
        && task.seats.is_none()
        && !independent_development(task, request)
        && !explicit_reader(request)
        && let Ok(Some(history)) = store.typical(&task.task_type, task.complexity)
    {
        // Estimate how many full sessions the previous work justified. A returning
        // pair may still review together. A cold start has no cost claim to make.
        let units = (history.tokens / config.roles.min_work_tokens as f64).floor() as usize;
        let affordable = units
            .saturating_add(1)
            .max(if task.collaborative { 2 } else { 1 });
        if affordable < cap {
            cap = affordable;
            reason = "measured_cost";
        }
    }
    (cap, reason)
}

/// How long an answer from an account stands for the account working.
const ANSWERED_SECS: i64 = 7 * 86_400;

fn working(state: &RuntimeState, at: i64) -> bool {
    state.effective_status(at) == RuntimeStatus::Available
        && state.last_success_at.is_some_and(|good| {
            at - good < ANSWERED_SECS && state.last_failure_at.is_none_or(|bad| good > bad)
        })
}

fn low_until_reset(snapshot: &crate::quota_sources::Snapshot, at: i64) -> bool {
    snapshot.windows.iter().any(|window| {
        window.affects_routing
            && window.model.is_none()
            && window.remaining < 0.15
            && window.reset_at.is_some_and(|reset| reset > at)
    })
}

pub(crate) fn account_limit(config: &Config, store: &Store) -> Option<(usize, &'static str)> {
    let runtime = store.runtime().ok()?;
    let logins = store.login_requests().ok()?;
    let at = now();
    let mut constrained = BTreeSet::new();
    let mut comfortable = BTreeSet::new();
    let mut limited_but_usable = false;
    let mut distant_reset = false;
    let mut recent_low_snapshot = false;
    let mut blocked = false;
    for agent in config
        .agents
        .iter()
        .filter(|a| a.enabled && !a.routing_only)
    {
        let account = runtime.get(&(agent.id.clone(), "*".to_owned()));
        let unavailable = logins.contains_key(&agent.id)
            || account.is_some_and(|s| s.effective_status(at) == RuntimeStatus::Cooldown);
        if unavailable {
            blocked = true;
            constrained.insert(agent.provider);
            continue;
        }
        // The scheduler still ignores expired snapshots when admitting routes.
        // Staffing alone gives a low reading one extra refresh interval.
        let expired_snapshot = store
            .quota_state(&agent.id)
            .ok()
            .and_then(|(_, snapshot)| snapshot)
            .filter(|snapshot| {
                snapshot.observed_at <= snapshot.valid_until && snapshot.valid_until <= at
            });
        if let Some(snapshot) = &expired_snapshot {
            let grace = config.quota.max_age_secs.max(60);
            if at.saturating_sub(snapshot.valid_until) <= grace
                && at.saturating_sub(snapshot.observed_at) <= grace.saturating_mul(2)
                && snapshot.windows.iter().any(|window| {
                    window.affects_routing
                        && window.model.is_none()
                        && (0.0..0.15).contains(&window.remaining)
                        && window.remaining > 0.0
                        && window.reset_at.is_some_and(|reset| reset > at)
                })
            {
                constrained.insert(agent.provider);
                recent_low_snapshot = true;
            }
        }
        // An account nobody has a reading for is not a short one. One that has answered since it
        // last failed is working, and another vendor's empty week says nothing about it: measured
        // 2026-12-22, a spent Codex and an unreadable Claude page left every team at one agent.
        if account.is_some_and(|s| s.quota_estimate.is_none() && working(s, at))
            && expired_snapshot
                .as_ref()
                .is_none_or(|snapshot| !low_until_reset(snapshot, at))
        {
            comfortable.insert(agent.provider);
        }
        let Some(account) = account.filter(|s| s.reset_at.is_none_or(|reset| reset > at)) else {
            continue;
        };
        let low = account
            .quota_estimate
            .is_some_and(|remaining| remaining < 0.15);
        if low || account.effective_status(at) == RuntimeStatus::SoftLimit {
            constrained.insert(agent.provider);
            limited_but_usable |= account.quota_estimate != Some(0.0);
            distant_reset |= low && account.reset_at.is_none_or(|reset| reset - at >= 86_400);
        } else if expired_snapshot.is_none()
            && account.quota_estimate.is_some()
            && account.effective_status(at) == RuntimeStatus::Available
            && crate::discovery::inspect(agent, &config.discovery, store.data_dir()).installed
        {
            comfortable.insert(agent.provider);
        }
    }
    // Additional model selectors and adapter aliases may share the provider's
    // allowance. During pressure, require evidence of an unconstrained provider.
    if constrained.is_empty() || comfortable.difference(&constrained).next().is_some() {
        None
    } else if distant_reset {
        Some((1, "quota_low_until_reset"))
    } else if recent_low_snapshot {
        Some((1, "recent_low_quota"))
    } else if limited_but_usable {
        Some((2, "quota"))
    } else if blocked {
        Some((1, "quota_no_confirmed_alternative"))
    } else {
        Some((1, "quota"))
    }
}

/// When to stop checking. Measured 2026-12-23 on eight modules of about 8,000 lines: they were
/// written in eleven minutes and scored 99.9 of 100 on some 6,000 hidden checks, and the agents
/// then went on comparing random inputs for as long again and more, whatever their model.
pub(crate) const ENOUGH: &str = "Check in proportion: cover each stated requirement once with a test, compare against a reference where there is one in a single run of a minute at most, fix what the task calls for, run the checks again and stop. A clean run is the end; do not widen the search, try further versions or chase inputs the task does not mention, and say in a line what you left unchecked.";

/// The same for work read as subtle, where stopping early is what loses results: on hard tasks
/// most of what a team of agents gained over one was the checking the one had skipped, and one
/// sentence telling it to probe first recovered most of that (arXiv 2611.33893, RQ2).
pub(crate) const PROBE: &str = "Before you call it finished, look for where it is wrong rather than confirming that it runs: compare it with a reference where there is one, and try what its use implies (many callers at once for anything that serves several, bad input, a restart) at a realistic size, not two or three of each. Fix what you find, look once more at what you changed, and stop when a look finds nothing; say in a line what you left unchecked.";

/// How to stop checking a piece of work.
pub(crate) fn checking(task: &TaskDescriptor) -> &'static str {
    if task.plain() || !task.is_coding() {
        ENOUGH
    } else {
        PROBE
    }
}

impl Staffing {
    pub fn assess(
        config: &Config,
        store: &Store,
        root: &Path,
        task: &TaskDescriptor,
        request: &str,
        read_only: bool,
    ) -> Self {
        let (cap, reason) = capacity(config, store, task, request);
        let mut plan = Self::plan(
            task,
            request,
            root,
            config.workspaces.enabled && config.adaptive.project_team,
            read_only || config.scheduler.level == Level::Light,
            cap,
            reason,
        );
        plan.organize(&config.org, 0, task, request);
        plan
    }

    pub(crate) fn plan(
        task: &TaskDescriptor,
        request: &str,
        root: &Path,
        worktrees: bool,
        single: bool,
        cap: usize,
        why: &'static str,
    ) -> Self {
        let asked = task.seats.filter(|_| task.collaborative);
        let mut plan = Self {
            limit: cap.max(1),
            suggested: 1,
            readers: 0,
            writers: 0,
            direct_writers: 0,
            direct_writing_leads: 0,
            depth: 0,
            branches: vec![],
            evidence: None,
            requested: asked,
            reason: why,
            base: None,
            lead_first: false,
            checking: ENOUGH,
            divide: false,
        };
        if single
            || profiler::status_only(request)
            || profiler::solo_request(request)
            || task.seats == Some(1)
        {
            plan.limit = 1;
            plan.reason = "single";
            return plan;
        }
        if cap <= 1 {
            return plan;
        }
        if task.task_type == "discussion" {
            plan.suggested = roles::seats(task).len().min(cap);
            plan.readers = plan.suggested - 1;
            plan.reason = "discussion";
            return plan;
        }
        let evidence = requested_work(task, request);
        let areas = evidence.areas;
        plan.evidence = Some(evidence);
        let parallel = parallel_writing(task, request);
        let wide =
            (independent_areas(task, areas) || parallel) && !profiler::read_only_request(request);
        let reader_requested = explicit_reader(request);
        let paired_write =
            cap == 2 && (wide || parallel_writing(task, request)) && !reader_requested;
        let mut core = roles::seats(task)
            .len()
            .max(if wide || paired_write || reader_requested {
                2
            } else {
                1
            })
            .min(cap);
        plan.readers = core - 1;
        plan.suggested = core;
        if core == 1
            || matches!(
                task.task_type.as_str(),
                "review" | "planning" | "analysis" | "investigation"
            )
        {
            plan.reason = "focused";
            return plan;
        }
        if !worktrees
            || !matches!(
                crate::context::git(root, &["rev-parse", "--is-inside-work-tree"]).as_deref(),
                Some("true\n" | "true")
            )
        {
            plan.reason = if worktrees {
                "no_git_base"
            } else {
                "worktrees_off"
            };
            return plan;
        }
        plan.base = crate::context::git(root, &["rev-parse", "--verify", "HEAD^{commit}"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if plan.base.is_none() {
            plan.reason = "no_git_base";
            return plan;
        }
        if paired_write {
            plan.readers = 0;
            plan.writers = 1;
            plan.suggested = 2;
            return plan;
        }
        if cap == 3 && parallel && !reader_requested && !task.collaborative {
            // Use both remaining seats for implementation when no reviewer was requested.
            core = 1;
            plan.readers = 0;
        } else if wide && core > 2 {
            core = 2;
            plan.readers = 1;
            plan.suggested = core;
        }
        if core >= cap {
            return plan;
        }
        // Unclear work stays with the pair. A lead may discover a more precise split
        // during inspection. Ten requested agents do not imply ten separable edits.
        let possible = if parallel {
            areas.max(2)
        } else if wide {
            areas
        } else {
            0
        };
        plan.writers = possible.min(cap - core);
        plan.suggested = core + plan.writers;
        if plan.suggested < cap {
            plan.reason = if wide { "independent_areas" } else { "focused" };
        }
        plan
    }

    pub(crate) fn organize(
        &mut self,
        org: &OrgConfig,
        active_reports: usize,
        task: &TaskDescriptor,
        request: &str,
    ) {
        if self.writers == 0 {
            return;
        }
        let slots = org.max_reports.saturating_sub(active_reports);
        let roles = crate::org::roles(org);
        let writing: Vec<_> = roles.iter().filter(|r| r.writes).collect();
        let allowed_depth = request_depth(org.max_depth, request);
        let max_depth =
            if org.enabled && self.writers > slots && hierarchy_worthwhile(task, request) {
                allowed_depth.min(self.writers)
            } else {
                allowed_depth.min(1)
            };
        let options = WritingOptions::new(org, &writing, max_depth);
        let depth = (1..=max_depth)
            .find(|depth| options.capacity(None, *depth) * slots >= self.writers)
            .unwrap_or(max_depth);
        self.branches = options.branches(None, depth, slots, self.writers);
        self.direct_writers = self.branches.len();
        self.direct_writing_leads = self
            .branches
            .iter()
            .filter(|b| !b.reports.is_empty())
            .count();
        self.depth = self.branches.iter().map(|b| b.depth).max().unwrap_or(0);
        let writers = self.branches.iter().map(|b| b.members).sum();
        if writers < self.writers {
            self.reason = "direct_reports";
        }
        self.suggested = 1 + self.readers + writers;
        self.writers = writers;
    }

    /// One session has the whole request and divides it only on what it finds in the code; the
    /// counts read from the request's wording are not put to it.
    pub(crate) fn lead_first(&mut self, divide: bool, task: &TaskDescriptor) {
        self.lead_first = true;
        self.checking = checking(task);
        self.divide = divide;
        self.readers = 0;
        self.writers = 0;
        self.branches.clear();
        self.direct_writers = 0;
        self.direct_writing_leads = 0;
        self.depth = 0;
        self.suggested = 1;
    }

    /// When dividing pays, and how: the parts of the published practice that measured true here
    /// (`docs/adaptive-routing.md`).
    fn lead_first_brief(&self) -> String {
        let mut brief = "Lead this request through implementation and verification. Keep a small or inseparable change in this one session. Group related reads and edits. ".to_owned();
        brief.push_str(self.checking);
        if self.limit > 1 && !matches!(self.reason, "worktrees_off" | "no_git_base") {
            brief.push_str(if self.divide {
                " The user asked for it to be worked on side by side, so divide it into parts of about equal length that write different files."
            } else {
                " Settle first how it is to be done. Split independent deliverables that can be checked separately and write different files. Group tiny related edits. Keep small, tightly coupled or sequential changes together. Reassess as tasks arrive and dependencies clear."
            });
            brief.push_str(&format!(
                " When dividing, settle shared interfaces first. Send all ready parts in one start_team call per wave (queue=true, up to {} more live sessions) or set_plan.dispatch. Use attach_request for shared requirements only when free of secrets. Keep shared files and integration with you. Check list_work before delegating more. Never duplicate active or queued work. Review each report and diff, integrate accepted changes with finish_team, and reassign unfinished parts with the remaining requirements. Repeat until the combined result passes checks.",
                self.limit - 1
            ));
            brief.push_str(" A member started with start_agent or start_team keeps what it learns for the next one in its role; a sub-agent of your own CLI does not, so give a piece of work to a member. Where you divided among your own sub-agents all the same, you may end your final reply with <team name=\"a short name\" when=\"the work this is for\">how to divide and hand over work like this, one step a line</team>: it is kept for the next lead here.");
        }
        brief
    }

    pub fn instructions(&self) -> String {
        if self.lead_first {
            return self.lead_first_brief();
        }
        if self.base.is_none() || self.writers == 0 {
            let mut brief = format!(
                "Plan for {} session(s) in this turn ({}). Work in the current checkout with the peers already present. Do not duplicate their tasks.",
                self.suggested, self.reason
            );
            // The estimate is made from the request alone. Whoever has read the code knows better.
            if self.limit > self.suggested
                && !matches!(self.reason, "worktrees_off" | "no_git_base" | "discussion")
            {
                brief.push_str(&format!(
                    " This is an estimate from the request alone. If reading the code shows two or more sizeable parts that write different files, do not work through them alone one after another: hand them out with start_team (queue=true, up to {} more live sessions), coordinate shared work, and integrate them before you finish.",
                    self.limit - self.suggested
                ));
            }
            return brief;
        }
        let mut brief = format!(
            "Orochi estimates {} sessions including you and {} read-only peer(s), up to {} live ({}) and {} suggested writing assignments. Check current files and the latest request before trusting an older plan. For independent implementation, use start_team at each parent with disjoint outputs (name, title, task, paths, role). Each writer gets a separate worktree from its parent's snapshot. Give writers the relevant request constraints without copying secrets or history. Relay later user corrections only to affected direct reports and have them do the same. Give out at once every piece that waits on no other, however many: Orochi runs as many side by side as the team carries; at the root set queue=true to refill free seats. Check list_work before each wave. Never reissue queued or running work. Review incomplete results and delegate the remaining scope. Keep in sequence only shared interfaces and what needs another piece's result. Each parent integrates reviewed work with finish_team and verifies it before reporting up. Report actual staffing and deferred work. Never run a second harness.",
            self.suggested, self.readers, self.limit, self.reason, self.writers
        );
        if self.direct_writing_leads > 0 {
            let branches: Vec<_> = self
                .branches
                .iter()
                .map(|branch| {
                    format!(
                        "{}: {} in branch, {} level(s), {} direct report(s)",
                        branch.role,
                        branch.members,
                        branch.depth,
                        branch.reports.len()
                    )
                })
                .collect();
            brief.push_str(&format!(
                " Suggestion: {} direct writers, including {} writing leads, with {} levels below you. Each writing lead keeps an implementation of its own and subdivides only necessary work. The direct branches below list the suggested roles, sizes (including their lead), and depths: {}.",
                self.direct_writers, self.direct_writing_leads, self.depth,
                branches.join("; "),
            ));
        }
        if let Some(work) = &self.evidence {
            brief.push_str(&format!(
                " Basis: {} candidate work areas, {} groups of named paths, {} product domains. Assign related files together and keep shared interfaces with their owner.",
                work.areas, work.path_groups, work.domains,
            ));
        }
        brief
    }
}

/// A layer count includes the root lead, while the org configuration counts reports below it.
pub(crate) fn request_depth(configured: usize, request: &str) -> usize {
    let prose = profiler::request_prose(&request.to_lowercase());
    if [
        "班長不要",
        "班長は不要",
        "班長なし",
        "階層化不要",
        "no sub-leads",
        "no subteam leads",
        "flat team",
    ]
    .iter()
    .any(|phrase| prose.contains(phrase))
    {
        return configured.min(1);
    }
    let normalized: String = prose
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '一' => '1',
            '二' => '2',
            '三' => '3',
            '四' => '4',
            _ => c,
        })
        .collect();
    normalized
        .match_indices(|c: char| c.is_ascii_digit())
        .filter_map(|(at, _)| {
            if normalized[..at].ends_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            let length = normalized[at..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            let layers = normalized[at..at + length].parse::<usize>().ok()?;
            let tail = normalized[at + length..].trim_start_matches([' ', '-']);
            ["層", "layers", "layer team", "tiers", "tier team"]
                .iter()
                .any(|marker| tail.starts_with(marker))
                .then_some(layers.saturating_sub(1))
        })
        .min()
        .map_or(configured, |limit| configured.min(limit))
}

struct WritingOptions<'a> {
    roles: &'a [&'a crate::org::Role],
    org: &'a OrgConfig,
    sizes: Vec<Vec<usize>>,
}

impl<'a> WritingOptions<'a> {
    fn new(org: &'a OrgConfig, roles: &'a [&'a crate::org::Role], depth: usize) -> Self {
        let mut options = Self {
            roles,
            org,
            sizes: vec![vec![0; roles.len()]],
        };
        for level in 1..=depth {
            let sizes = roles
                .iter()
                .map(|role| {
                    if !role.lead {
                        return 1;
                    }
                    let child = options.capacity(Some(role), level - 1);
                    if child == 0 {
                        return 0;
                    }
                    (1 + role.report_limit(org).saturating_mul(child)).min(super::roles::MAX_TEAM)
                })
                .collect();
            options.sizes.push(sizes);
        }
        options
    }

    fn eligible(
        &self,
        parent: Option<&crate::org::Role>,
        depth: usize,
    ) -> impl Iterator<Item = (&crate::org::Role, usize)> {
        self.roles
            .iter()
            .copied()
            .zip(self.sizes[depth].iter().copied())
            .filter(move |(role, size)| {
                *size > 0 && parent.is_none_or(|p| p.allows(Some(&role.name)))
            })
    }

    fn capacity(&self, parent: Option<&crate::org::Role>, depth: usize) -> usize {
        self.eligible(parent, depth)
            .map(|(_, size)| size)
            .max()
            .unwrap_or(0)
    }

    fn branches(
        &self,
        parent: Option<&crate::org::Role>,
        depth: usize,
        slots: usize,
        wanted: usize,
    ) -> Vec<WritingBranch> {
        let capacity = self.capacity(parent, depth);
        let mut remaining = wanted.min(slots.saturating_mul(capacity));
        let mut branches = vec![];
        for slots_left in (1..=slots.min(remaining)).rev() {
            let size = remaining.saturating_sub((slots_left - 1) * capacity).max(1);
            let Some((role, _)) = self
                .eligible(parent, depth)
                .filter(|(_, available)| *available >= size)
                .min_by_key(|(role, available)| (*available, role.name != "engineer"))
            else {
                break;
            };
            // A writing lead earns its seat by handing off at least one independent output.
            let reports = if role.lead && remaining > 1 {
                self.branches(
                    Some(role),
                    depth - 1,
                    role.report_limit(self.org),
                    size.max(2) - 1,
                )
            } else if role.lead {
                break;
            } else {
                vec![]
            };
            let members = 1 + reports.iter().map(|b| b.members).sum::<usize>();
            branches.push(WritingBranch {
                role: role.name.clone(),
                members,
                depth: 1 + reports.iter().map(|b| b.depth).max().unwrap_or(0),
                reports,
            });
            remaining -= members;
            if remaining == 0 {
                break;
            }
        }
        branches
    }
}

/// Work with distinct requested development areas should not be limited by a
/// historical average for smaller, unrelated tasks in the same category.
pub fn independent_development(task: &TaskDescriptor, request: &str) -> bool {
    task.seats != Some(1)
        && !profiler::solo_request(request)
        && !profiler::read_only_request(request)
        && (independent_areas(task, work_areas(task, request)) || parallel_writing(task, request))
}

fn independent_areas(task: &TaskDescriptor, areas: usize) -> bool {
    matches!(
        task.task_type.as_str(),
        "implementation" | "architecture" | "migration" | "refactor" | "bug_fix"
    ) && areas >= 2
        && (task.collaborative
            || task.long_horizon
            || task.complexity >= Complexity::Complex
            || areas >= 3)
}

fn economical(request: &str) -> bool {
    let lower = profiler::request_prose(&request.to_lowercase());
    [
        "節約モード",
        "節約優先",
        "節約してください",
        "節約して",
        "コストを抑え",
        "低コストで",
        "トークンを節約",
        "minimize cost",
        "save tokens",
        "keep costs low",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

pub(crate) fn parallel_writing(task: &TaskDescriptor, request: &str) -> bool {
    let prose = profiler::request_prose(&request.to_lowercase());
    matches!(
        task.task_type.as_str(),
        "implementation" | "architecture" | "migration" | "refactor" | "bug_fix"
    ) && !profiler::read_only_request(request)
        && (profiler::parallel_implementation(&prose)
            || [
                "in parallel",
                "independent implementation",
                "independent modules",
                "independent outputs",
                "独立実装",
            ]
            .iter()
            .any(|phrase| prose.contains(phrase)))
}

pub(crate) fn explicit_reader(request: &str) -> bool {
    let prose = profiler::request_prose(&request.to_lowercase());
    [
        "read-only reviewer",
        "read-only partner",
        "review-only seat",
        "reader alongside",
        "読取点検役",
        "点検役も",
        "読取担当も",
        "読取専任",
        "読み取り専任",
    ]
    .iter()
    .any(|phrase| prose.contains(phrase))
}

fn hierarchy_worthwhile(task: &TaskDescriptor, request: &str) -> bool {
    let work = requested_work(task, request);
    (work.domains >= 3 || work.path_groups >= 3)
        && work.areas >= 6
        && (task.seats.is_some_and(|n| n >= 6)
            || task.long_horizon
            || task.complexity >= Complexity::Complex
            || parallel_writing(task, request))
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct RequestedWork {
    pub areas: usize,
    pub path_groups: usize,
    pub domains: usize,
}

/// Only the current request can justify extra calls. The profiler also knows unrelated
/// dirty files already in the user's tree. Counting those would turn a typo into a team.
fn work_areas(task: &TaskDescriptor, request: &str) -> usize {
    requested_work(task, request).areas
}

fn requested_work(task: &TaskDescriptor, request: &str) -> RequestedWork {
    let lower = profiler::request_prose(&request.to_lowercase());
    // Read explicit paths from the request. candidate_files is a compact preview
    // and may include unrelated changes or omit most of a long list.
    let mut files = BTreeSet::new();
    for token in
        lower.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-')))
    {
        let path = token.trim_end_matches('.').trim_start_matches("./");
        if path.is_empty()
            || path.starts_with('/')
            || path
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
        {
            continue;
        }
        let extension = Path::new(path).extension();
        let known_name = task
            .candidate_files
            .iter()
            .any(|file| file.eq_ignore_ascii_case(path));
        let known_extension = extension.is_some_and(|extension| {
            task.candidate_files
                .iter()
                .any(|file| Path::new(file).extension() == Some(extension))
        });
        if known_name || extension.is_some() && (path.contains('/') || known_extension) {
            files.insert(path);
        }
    }
    // A request may mention a file both by basename and by its full path.
    let paths: Vec<_> = files
        .iter()
        .copied()
        .filter(|name| {
            name.contains('/')
                || !files.iter().any(|path| {
                    path.rsplit_once('/')
                        .is_some_and(|(_, basename)| basename == *name)
                })
        })
        .collect();
    let path_groups = paths
        .iter()
        .map(|path| path.rsplit_once('/').map_or("", |(parent, _)| parent))
        .collect::<BTreeSet<_>>()
        .len();
    let groups: &[&[&str]] = &[
        &["frontend", "front end", "フロントエンド", "画面", "hud"],
        &[
            "backend",
            "back end",
            "api server",
            "サーバー",
            "バックエンド",
        ],
        &["desktop", "デスクトップ"],
        &["mobile", "モバイル"],
        &["database", "schema", "データベース", "スキーマ"],
        &["multiplayer", "networking", "通信同期", "対戦同期"],
        &["gameplay", "ルール", "ゲームロジック", "ゲーム進行"],
        &["maps", "stage design", "ステージ", "マップ"],
        &["localization", "多言語", "翻訳"],
        &[
            "unit tests",
            "integration tests",
            "単体テスト",
            "結合テスト",
            "回帰テスト",
        ],
        &["documentation", "ドキュメント", "運用手順"],
        &["ci pipeline", "ci/cd", "ビルド環境"],
    ];
    let matches_domain = |choices: &&[&str]| choices.iter().any(|s| lower.contains(s));
    let domains = groups
        .iter()
        .filter(|choices| matches_domain(choices))
        .count();
    // Tests, documentation and CI can be separate outputs, but often support one change.
    let product_domains = groups[..9]
        .iter()
        .filter(|choices| matches_domain(choices))
        .count();
    let explicit_outputs = [
        "independent modules",
        "independent outputs",
        "disjoint paths",
        "independent deliverables",
        "独立した成果",
        "独立モジュール",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    let path_areas = if explicit_outputs {
        paths.len()
    } else {
        path_groups
    };
    RequestedWork {
        areas: path_areas.max(domains),
        path_groups,
        domains: product_domains,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&[
            "-c",
            "user.name=Staffing test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "base",
        ]);
        root
    }

    #[test]
    fn counts_explicit_paths_beyond_the_candidate_preview() {
        for seats in [48, 64] {
            let paths: Vec<_> = (0..seats - 2)
                .map(|index| format!("src/module_{index}.rs"))
                .collect();
            let request = format!(
                "Implement these independent modules: {}. {} module_0.rs.\n> src/example.rs",
                paths.join(", "),
                paths[0],
            );
            let root = checkout();
            let parent = profiler::profile("Implement a feature", root.path());
            let mut task = profiler::profile_assignment(&request, &paths, &parent);
            task.candidate_files.push("src/unrelated.rs".into());
            let areas = work_areas(&task, &request);
            assert_eq!(areas, seats - 2);
            assert!(independent_areas(&task, areas));
            assert_eq!(task.candidate_files.len(), 31);
            let plan = Staffing::plan(&task, &request, root.path(), true, false, seats, "capacity");
            assert_eq!(plan.suggested, seats);
            assert_eq!(plan.writers, seats - 2);
            // The final line of the fixture is quoted. A real directive starts on its own line.
            assert!(independent_development(
                &task,
                &format!("{request} 一人で実装して。")
            ));
            assert!(!independent_development(
                &task,
                &format!("{request}\n一人で実装して。")
            ));
            assert!(!independent_development(
                &task,
                &format!("{request}\n変更しないでください。")
            ));
        }
    }

    #[test]
    fn independent_development_requires_multiple_requested_areas() {
        let request = "Implement the frontend, backend and database";
        let task = profiler::profile(request, Path::new("."));
        assert!(independent_development(&task, request));
        assert!(!independent_development(&task, "Fix a typo"));
        let mut review = task;
        review.task_type = "review".into();
        assert!(!independent_development(&review, request));
    }

    #[test]
    fn japanese_parallel_assignments_preserve_explicit_limits() {
        let root = checkout();
        let ask = "Pythonの独立した2モジュールを並列実装してください。bounds.py と chunks.py を作成。test_math.py は変更禁止。";
        let task = profiler::profile(ask, root.path());
        assert!(profiler::conflicts_with_protected_file(
            ask,
            &["test_math.py".into()]
        ));
        assert!(!profiler::conflicts_with_protected_file(
            ask,
            &["bounds.py".into()]
        ));
        assert!(profiler::conflicts_with_protected_file(
            "機能を実装。tests/unit.py は変更禁止。",
            &["tests".into()]
        ));
        for (cap, writers) in [(1, 0), (2, 1), (3, 2), (4, 2)] {
            let plan = Staffing::plan(&task, ask, root.path(), true, false, cap, "capacity");
            assert_eq!(plan.writers, writers, "{plan:?}");
            assert!(plan.suggested <= cap);
        }
        assert_eq!(
            Staffing::plan(&task, ask, root.path(), true, true, 4, "capacity").writers,
            0
        );
        assert_eq!(
            Staffing::plan(&task, ask, root.path(), false, false, 4, "capacity").writers,
            0
        );
        for ban in [
            "変更禁止。",
            "全ファイルは編集禁止。",
            "src/ は変更禁止。",
            "*.py は変更禁止。",
            "読み取りのみ。",
        ] {
            assert!(profiler::read_only_request(&format!("{ask}{ban}")));
        }
    }

    #[test]
    fn two_seats_keep_the_writer_slot_for_parallel_implementation() {
        let root = checkout();
        let assess = |text: &str| {
            let task = profiler::profile(text, root.path());
            Staffing::plan(&task, text, root.path(), true, false, 2, "quota")
        };
        let plan = assess("Implement the frontend and backend in parallel.");
        assert_eq!((plan.suggested, plan.readers, plan.writers), (2, 0, 1));
        let plan = assess("Implement the frontend and backend with a read-only reviewer.");
        assert_eq!((plan.readers, plan.writers), (1, 0));
    }

    #[test]
    fn hierarchy_uses_bounded_roles_and_levels_below_the_lead() {
        let root = checkout();
        let paths: Vec<_> = (0..62)
            .map(|i| format!("src/area_{}/output_{i}.rs", i / 8))
            .collect();
        let text = format!(
            "Use a 64-person team to implement these independent outputs for the frontend, backend and database: {}",
            paths.join(", ")
        );
        let task = profiler::profile(&text, root.path());
        let mut org = OrgConfig {
            enabled: true,
            max_members: 64,
            max_depth: 3,
            max_reports: 5,
            ..OrgConfig::default()
        };
        let assess = |org: &OrgConfig, active| {
            let mut plan = Staffing::plan(&task, &text, root.path(), true, false, 64, "requested");
            plan.organize(org, active, &task, &text);
            plan
        };
        let full = assess(&org, 0);
        assert_eq!(
            (full.suggested, full.writers, full.depth),
            (64, 62, 3),
            "{full:?}"
        );
        assert_eq!(full.direct_writers, 5);
        assert!(full.direct_writing_leads > 0);
        assert_eq!(assess(&org, 2).direct_writers, 3);
        org.max_depth = 2;
        assert_eq!(assess(&org, 0).writers, 30);
        org.roles.push(crate::config::RoleConfig {
            name: "lead".into(),
            lead: true,
            writes: true,
            may_hire: vec!["engineer".into()],
            max_reports: Some(2),
            ..Default::default()
        });
        org.max_depth = 3;
        let constrained = assess(&org, 0);
        assert_eq!((constrained.writers, constrained.depth), (15, 2));
        org.enabled = false;
        assert_eq!(assess(&org, 0).writers, 5);
    }

    #[test]
    fn a_long_list_in_one_area_does_not_create_a_team() {
        let root = checkout();
        let paths: Vec<_> = (0..50).map(|i| format!("src/parser/item_{i}.rs")).collect();
        let text = format!("Fix the shared parser behavior across {}", paths.join(", "));
        let task = profiler::profile(&text, root.path());
        assert_eq!(work_areas(&task, &text), 1);
        assert!(!hierarchy_worthwhile(&task, &text));
        assert_eq!(
            Staffing::plan(&task, &text, root.path(), true, false, 64, "capacity").writers,
            0
        );
    }

    #[test]
    fn explicit_constraints_override_a_large_path_list() {
        let root = checkout();
        let store = Store::open(root.path()).unwrap();
        let mut config = Config::default();
        config.org.enabled = true;
        config.org.max_depth = 4;
        config.org.max_reports = 3;
        config.org.max_members = 64;
        config.workspaces.enabled = true;
        let paths = (0..20)
            .map(|i| format!("src/area_{i}/output.rs"))
            .collect::<Vec<_>>()
            .join(", ");
        let plan = |request: &str| {
            let task = profiler::profile(request, root.path());
            Staffing::assess(&config, &store, root.path(), &task, request, false)
        };
        for prefix in [
            "読み取りのみ。実行や変更は不要。以下の各ファイルでタイポがあるか確認して。",
            "チームを作らず自分だけで実装して。",
            "Do not form a development team. Implement the frontend and backend.",
            "次のファイルを一括リネームしてください。",
        ] {
            let request = format!("{prefix}\n{paths}");
            assert_eq!(plan(&request).writers, 0, "{request}");
        }
        let flat = plan(&format!(
            "10人の開発チームは2層だけ。班長不要。独立した成果を実装して。\n{paths}"
        ));
        assert_eq!((flat.depth, flat.direct_writing_leads), (1, 0), "{flat:?}");
        let ten = plan(&format!(
            "Work with a 10 member team to implement these independent outputs.\n{paths}\n> Do not form a development team."
        ));
        assert_eq!(
            (ten.requested, ten.limit, ten.suggested),
            (Some(10), 10, 10),
            "{ten:?}"
        );
    }

    #[test]
    fn scarce_account_with_distant_reset_does_not_expand_through_aliases_or_unknown_routes() {
        use crate::{
            config::AgentConfig,
            types::{Provider, RuntimeState},
        };
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let mut config = Config {
            agents: [
                ("primary", Provider::OPENAI),
                ("alias", Provider::OPENAI),
                ("spent", Provider::ANTHROPIC),
                ("unknown", Provider::GOOGLE),
            ]
            .map(|(name, provider)| AgentConfig::preset(name, provider, "/usr/bin/true", &[]))
            .into(),
            ..Config::default()
        };
        let reset = now() + 5 * 86_400;
        for (name, remaining) in [("primary", 0.07), ("alias", 0.9), ("spent", 0.0)] {
            let mut state = RuntimeState::new(name, "*");
            state.quota_estimate = Some(remaining);
            state.reset_at = Some(reset);
            if remaining == 0.0 {
                state.status = RuntimeStatus::Cooldown;
                state.cooldown_until = Some(reset);
            }
            store.save_runtime(&state).unwrap();
        }
        assert_eq!(
            account_limit(&config, &store),
            Some((1, "quota_low_until_reset"))
        );
        let mut healthy = RuntimeState::new("unknown", "*");
        healthy.quota_estimate = Some(0.8);
        healthy.reset_at = Some(reset);
        store.save_runtime(&healthy).unwrap();
        assert_eq!(account_limit(&config, &store), None);
        store.request_login("unknown").unwrap();
        assert_eq!(
            account_limit(&config, &store),
            Some((1, "quota_low_until_reset"))
        );
        config.agents.retain(|agent| agent.id == "primary");
        assert_eq!(
            account_limit(&config, &store),
            Some((1, "quota_low_until_reset"))
        );
    }

    #[test]
    fn an_account_that_answers_is_not_short_because_another_vendor_is_spent() {
        use crate::{
            config::AgentConfig,
            types::{Provider, RuntimeState},
        };
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path()).unwrap();
        let config = Config {
            agents: [("codex", Provider::OPENAI), ("claude", Provider::ANTHROPIC)]
                .map(|(name, provider)| AgentConfig::preset(name, provider, "/usr/bin/true", &[]))
                .into(),
            ..Config::default()
        };
        let mut spent = RuntimeState::new("codex", "*");
        spent.quota_estimate = Some(0.0);
        spent.status = RuntimeStatus::Cooldown;
        spent.cooldown_until = Some(now() + 5 * 86_400);
        spent.reset_at = spent.cooldown_until;
        store.save_runtime(&spent).unwrap();
        // No reading, and nothing it has answered: still no evidence.
        let mut claude = RuntimeState::new("claude", "*");
        store.save_runtime(&claude).unwrap();
        assert!(account_limit(&config, &store).is_some());
        // No reading, but it answered an hour ago.
        claude.last_failure_at = Some(now() - 7_200);
        claude.last_success_at = Some(now() - 3_600);
        store.save_runtime(&claude).unwrap();
        assert_eq!(account_limit(&config, &store), None);
        // It failed since.
        claude.last_failure_at = Some(now() - 60);
        store.save_runtime(&claude).unwrap();
        assert!(account_limit(&config, &store).is_some());
    }

    #[test]
    fn recently_expired_low_quota_limits_staffing_until_reset_without_blocking_the_route() {
        use crate::{
            config::AgentConfig,
            quota_sources::{Snapshot, Window},
            types::Provider,
        };
        let data = tempfile::tempdir().unwrap();
        let at = now();
        let config = Config {
            agents: [
                ("primary", Provider::OPENAI),
                ("other", Provider::ANTHROPIC),
            ]
            .map(|(name, provider)| AgentConfig::preset(name, provider, "/usr/bin/true", &[]))
            .into(),
            ..Config::default()
        };
        let snapshot = |agent: &str, remaining, observed_at, valid_until, reset_at| Snapshot {
            agent: agent.into(),
            source: "command".into(),
            observed_at,
            valid_until,
            windows: vec![Window {
                bucket: "weekly".into(),
                remaining,
                reset_at,
                model: None,
                affects_routing: true,
                balance: None,
            }],
        };
        let reset = Some(at + 5 * 86_400);
        let low = snapshot("primary", 0.06, at - 180, at - 20, reset);
        let check = |label: &str, config: &Config, snapshots: &[Snapshot], expected| {
            let folder = data.path().join(label);
            std::fs::create_dir(&folder).unwrap();
            let store = Store::open(&folder).unwrap();
            for reading in snapshots {
                store.save_quota_snapshot(reading).unwrap();
            }
            assert_eq!(account_limit(config, &store), expected, "{label}");
            let runtime = store.runtime().unwrap();
            assert!(crate::scheduler::quota::available(
                &runtime,
                "primary",
                "any-model",
                at
            ));
        };
        let limited = Some((1, "recent_low_quota"));
        check("expired", &config, std::slice::from_ref(&low), limited);
        check(
            "stale-room",
            &config,
            &[
                low.clone(),
                snapshot("other", 0.8, at - 180, at - 20, reset),
            ],
            limited,
        );
        check(
            "fresh-room",
            &config,
            &[low.clone(), snapshot("other", 0.8, at - 1, at + 60, reset)],
            None,
        );
        check(
            "new-reading",
            &config,
            &[
                low.clone(),
                snapshot("primary", 0.8, at - 1, at + 60, reset),
            ],
            None,
        );
        check(
            "old",
            &config,
            &[snapshot("primary", 0.06, at - 900, at - 600, reset)],
            None,
        );
        check(
            "future",
            &config,
            &[snapshot("primary", 0.06, at + 60, at + 120, reset)],
            None,
        );
        check(
            "reset",
            &config,
            &[snapshot("primary", 0.06, at - 180, at - 20, Some(at - 1))],
            None,
        );
        check(
            "missing-reset",
            &config,
            &[snapshot("primary", 0.06, at - 180, at - 20, None)],
            None,
        );
        let mut switched = config.clone();
        switched.agents[0].enabled = false;
        check("switched", &switched, &[low], None);
    }
}
