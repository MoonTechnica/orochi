//! Deriving a team from the task instead of being handed one.
//!
//! Derive writers from independent areas or the width of the work graph.
//! A request for a large team is a ceiling, not a reason to pad it with reviewers.
use super::{Discussion, Part, Participant, Plan, Role, graph};
use crate::router::roles::MAX_TEAM;
use crate::types::{Complexity, TaskDescriptor};
use std::{
    collections::BTreeSet,
    path::{Component, Path},
};

/// Top-level areas the task looks like it touches. Two implementers inside one directory
/// produce a merge conflict rather than twice the work, so this bounds how wide the team
/// can usefully be.
fn areas(task: &TaskDescriptor) -> Vec<String> {
    let mut seen = BTreeSet::new();
    for file in &task.candidate_files {
        let mut components = Path::new(file).components();
        let Some(Component::Normal(first)) = components.next() else {
            continue;
        };
        // A directory owns everything under it; a file at the root owns only itself.
        seen.insert(if components.next().is_some() {
            first.to_string_lossy().into_owned()
        } else {
            file.clone()
        });
    }
    seen.into_iter().filter(|a| a.len() <= 512).collect()
}

/// What the repository is made of, when the task named nothing. Work big enough to split is
/// exactly the work least likely to mention the files it will touch, so without this the
/// largest tasks would be the ones that never get a second implementer.
fn repo_areas(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut seen = BTreeSet::new();
    for entry in entries.flatten().take(1000) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.')
            || name.len() > 512
            || matches!(
                name.as_str(),
                "node_modules" | "target" | "vendor" | "dist" | "build" | "venv"
            )
            || !entry.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        seen.insert(name);
    }
    seen.into_iter().take(MAX_TEAM).collect()
}

fn size(coordinator: bool, implementers: usize, reviewers: usize) -> usize {
    usize::from(coordinator) + implementers + reviewers + 1
}

/// Grows towards a team the user asked for by seating whoever is safe to add: someone to hold
/// the plan, then implementers while there are still separate areas for them, then reviewers.
/// An implementer with nothing of its own to own only collides with the others.
fn fit(
    coordinator: &mut bool,
    implementers: &mut usize,
    reviewers: &mut usize,
    areas: usize,
    total: usize,
) {
    while size(*coordinator, *implementers, *reviewers) < total {
        if !*coordinator {
            *coordinator = true;
        } else if *implementers < areas {
            *implementers += 1;
        } else {
            break;
        }
    }
    while size(*coordinator, *implementers, *reviewers) > total {
        if *reviewers > 1 {
            *reviewers -= 1;
        } else if *implementers > 1 {
            *implementers -= 1;
        } else if *coordinator {
            *coordinator = false;
        } else {
            break;
        }
    }
}

fn seat(id: &str, role: Role) -> Participant {
    Participant {
        id: id.into(),
        role,
        // Left to the scheduler: it is the part that knows quota, cooldown and cost, and it
        // already prices an agent another seat is running higher.
        agent: String::new(),
        model: None,
        reasoning: None,
        mode: None,
        fallback: true,
        allowed_agents: vec![],
        paths: vec![],
    }
}

/// One reviewer reads the code. A structural change also needs the shape read, separately from
/// whether the lines are right, and extreme work is where a missed case costs most.
fn reviewers(task: &TaskDescriptor) -> usize {
    let structural = task.requires_architecture_change
        || matches!(task.task_type.as_str(), "architecture" | "migration");
    (1 + usize::from(structural) + usize::from(task.complexity == Complexity::Extreme)).clamp(1, 4)
}

/// A team for work the design step already divided: one implementer seat for each part that
/// runs at the same time, reviewers as `derive` seats them, and no coordinator — the design
/// step was that turn. `None` when Orochi cannot order the parts or none run side by side.
pub fn with_parts(task: &TaskDescriptor, parts: Vec<Part>) -> Option<Plan> {
    with_parts_limit(task, parts, MAX_TEAM)
}

pub fn with_parts_limit(task: &TaskDescriptor, parts: Vec<Part>, limit: usize) -> Option<Plan> {
    let budget = task
        .seats
        .unwrap_or(match task.complexity {
            Complexity::Simple => 4,
            Complexity::Normal => 6,
            Complexity::Complex => 8,
            Complexity::Extreme => 10,
        })
        .min(limit)
        .min(MAX_TEAM);
    if budget < 4 {
        return None;
    }
    let readers = reviewers(task).min(budget - 3);
    let widest = graph::waves(&parts, budget - 1 - readers)
        .ok()?
        .iter()
        .map(Vec::len)
        .max()?;
    if widest < 2 {
        return None;
    }
    let mut participants: Vec<Participant> = (1..=widest)
        .map(|index| seat(&format!("implement-{index}"), Role::Implementer))
        .collect();
    participants
        .extend((1..=readers).map(|index| seat(&format!("review-{index}"), Role::Reviewer)));
    participants.push(seat("integrate", Role::Integrator));
    Some(Plan {
        participants,
        discussion: None,
        parts,
    })
}

/// A team for this task. Always valid: every count is clamped to what `Plan::validate` takes.
pub fn derive(task: &TaskDescriptor, root: &Path) -> Plan {
    derive_limit(task, root, MAX_TEAM)
}

pub fn derive_limit(task: &TaskDescriptor, root: &Path, limit: usize) -> Plan {
    let mut areas = areas(task);
    if areas.is_empty() {
        areas = repo_areas(root);
    }
    let mut implementers = match task.complexity {
        Complexity::Extreme => 3,
        Complexity::Complex => 2,
        Complexity::Simple | Complexity::Normal => 1,
    }
    .min(areas.len().max(1))
    .clamp(1, 4);

    let mut reviewers = reviewers(task);

    // One implementer answering to one reviewer has nothing to coordinate.
    let mut coordinator =
        implementers > 1 || task.long_horizon || task.complexity == Complexity::Extreme;

    let requested = task
        .seats
        .unwrap_or_else(|| size(coordinator, implementers, reviewers));
    fit(
        &mut coordinator,
        &mut implementers,
        &mut reviewers,
        areas.len().max(1),
        requested.min(limit).clamp(3, MAX_TEAM),
    );

    let mut participants = vec![];
    if coordinator {
        participants.push(seat("coordinator", Role::Coordinator));
    }
    for index in 0..implementers {
        let mut seat = seat(&format!("implement-{}", index + 1), Role::Implementer);
        // Splitting the tree only helps when there is a separate area for each of them;
        // otherwise they work over the whole tree and the merge sorts it out.
        if implementers > 1 && areas.len() >= implementers {
            seat.paths = areas
                .iter()
                .skip(index)
                .step_by(implementers)
                .take(32)
                .cloned()
                .collect();
        }
        participants.push(seat);
    }
    for index in 0..reviewers {
        participants.push(seat(&format!("review-{}", index + 1), Role::Reviewer));
    }
    participants.push(seat("integrate", Role::Integrator));

    Plan {
        participants,
        // Rounds of agents answering each other are worth their cost when the work is big
        // enough to have been split, or when the user asked them to work together.
        discussion: (task.collaborative
            || matches!(task.complexity, Complexity::Complex | Complexity::Extreme))
        .then(|| Discussion {
            max_rounds: if task.complexity == Complexity::Extreme {
                3
            } else {
                2
            },
        }),
        parts: vec![],
    }
}

/// The team a plan's roles make, as the growth log names it: roles sorted, joined with `+`.
pub fn team_key(plan: &Plan) -> String {
    let mut roles: Vec<String> = plan
        .participants
        .iter()
        .map(|p| format!("{:?}", p.role).to_lowercase())
        .collect();
    roles.sort();
    roles.join("+")
}

/// Takes a second reviewer out where this place has shown the team with one reviewer to do at
/// least as well (`docs/growth-design.md` T3). Orochi's own bar, not a measured one: at least
/// `MIN_RUNS` completed runs of each team, so a handful of runs never changes the plan, and
/// never more than that one seat. The note says what it did and why.
pub fn adjust(
    mut plan: Plan,
    rates: &std::collections::BTreeMap<String, (usize, usize)>,
) -> (Plan, Option<String>) {
    const MIN_RUNS: usize = 5;
    let reviewers: Vec<usize> = plan
        .participants
        .iter()
        .enumerate()
        .filter(|(_, p)| p.role == Role::Reviewer)
        .map(|(i, _)| i)
        .collect();
    if reviewers.len() < 2 {
        return (plan, None);
    }
    let derived = team_key(&plan);
    let mut leaner = plan.clone();
    leaner
        .participants
        .remove(*reviewers.last().expect("two reviewers"));
    let lean = team_key(&leaner);
    let (Some(&(derived_passed, derived_runs)), Some(&(lean_passed, lean_runs))) =
        (rates.get(&derived), rates.get(&lean))
    else {
        return (plan, None);
    };
    let rate = |passed: usize, runs: usize| passed as f64 / runs as f64;
    if derived_runs >= MIN_RUNS
        && lean_runs >= MIN_RUNS
        && rate(lean_passed, lean_runs) >= rate(derived_passed, derived_runs)
    {
        let note = format!(
            "one reviewer fewer: {lean} passed {lean_passed} of {lean_runs} runs here, {derived} {derived_passed} of {derived_runs}"
        );
        plan = leaner;
        return (plan, Some(note));
    }
    (plan, None)
}
