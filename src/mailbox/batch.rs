//! A single MCP call declares independent work. The whole proposal is validated
//! before any row becomes visible. Each decision still goes through the normal host.
use super::*;
use crate::{collaboration::graph::overlap, router::roles::MAX_TEAM};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Team {
    assignments: Vec<Assignment>,
    #[serde(default)]
    queue: bool,
    constraints: Option<String>,
    #[serde(default)]
    attach_request: bool,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    name: String,
    title: String,
    task: String,
    paths: Vec<String>,
    role: Option<String>,
    difficulty: Option<Difficulty>,
}

/// How hard the lead, who has seen the work, says a part is. It chooses the part's model and
/// reasoning; how much there is of it does not.
#[derive(serde::Deserialize, serde::Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Difficulty {
    Routine,
    Ordinary,
    Hard,
}

pub(super) fn tool() -> Value {
    json!({"name":"start_team","description":"Delegate independent implementation as one batch. Each accepted writer starts from the same Git snapshot in its own worktree. Give each a unique name, a task, and disjoint project-relative files or folders. Where the request already states a part's requirements, set attach_request and Orochi gives every assignment the user's message word for word: then name the part in a line or two and add only what the message does not say (interfaces you settled, facts from the code). Do not attach a message that holds a secret; write a self-contained task instead. Omit shared files and dependent work. Put only short, relevant, non-secret constraints shared by all assignments in constraints. Relay later corrections directly to affected teammates with send_message, without expanding their assigned paths. Use queue=true to let Orochi fill free seats automatically. Check started, queued and deferred. Never reissue queued work. Get its actual workspace_id from list_work when it reports. Integrate only after each report arrives.",
        "inputSchema":{"type":"object","required":["assignments"],"additionalProperties":false,
            "properties":{"queue":{"type":"boolean","description":"Keep excess work queued and launch it in order as writers finish."},"attach_request":{"type":"boolean","description":"Give every assignment the user's message word for word, instead of copying requirements into each task."},"constraints":{"type":"string","maxLength":1000,"description":"Optional shared requirements or user corrections relevant to every assignment. Summarize them without secrets or conversation history."},"assignments":{"type":"array","minItems":1,"maxItems":MAX_TEAM-1,"items":{
                "type":"object","additionalProperties":false,"required":["name","title","task","paths"],
                "properties":{
                    "name":{"type":"string","pattern":"^[a-z0-9-]{1,24}$"},
                    "title":{"type":"string","minLength":1,"maxLength":MAX_TITLE},
                    "task":{"type":"string","minLength":1,"maxLength":MAX_TASK},
                    "difficulty":{"type":"string","enum":["routine","ordinary","hard"],"description":"Chooses the model for this part. routine: mechanical edits. ordinary: work whose result can be checked by running it, however much or intricate. hard: only where a mistake would not show when it is run (races, security, a design with no clear right answer)."},
                    "role":{"type":"string","pattern":"^[a-z0-9-]{1,24}$","description":"Optional writing role, for example engineer or a subteam lead."},
                    "paths":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"string","maxLength":512}}
                }
            }}}
        }
    })
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 24
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn portable(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.contains(['\\', ':', '*', '?', '[', ']'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| {
            !part.is_empty()
                && part.trim() == part
                && !part.ends_with('.')
                && !matches!(
                    part.to_ascii_lowercase().as_str(),
                    "." | ".." | ".git" | ".orochi"
                )
        })
}

fn proposal(arguments: &Value) -> Result<Team> {
    ensure!(
        arguments.to_string().len() <= 128 * 1024,
        "split this proposal into smaller batches"
    );
    let team: Team = serde_json::from_value(arguments.clone())?;
    ensure!(
        (1..MAX_TEAM).contains(&team.assignments.len()),
        "invalid team size"
    );
    ensure!(
        team.constraints
            .as_ref()
            .is_none_or(|text| text.chars().count() <= 1000),
        "shared constraints must fit within 1000 characters"
    );
    let mut names = std::collections::BTreeSet::new();
    let mut claimed = Vec::new();
    for (index, a) in team.assignments.iter().enumerate() {
        ensure!(
            valid_name(&a.name),
            "assignment {} name must be 1-24 characters of a-z, 0-9 and -",
            index + 1
        );
        ensure!(
            names.insert(a.name.as_str()),
            "duplicate assignment name: {}",
            a.name
        );
        ensure!(
            a.role.as_deref().is_none_or(valid_name),
            "assignment {} role must be 1-24 characters of a-z, 0-9 and -",
            a.name
        );
        ensure!(
            !a.title.trim().is_empty()
                && a.title.chars().count() <= MAX_TITLE
                && !a.task.trim().is_empty()
                && a.task.len() <= MAX_TASK,
            "assignment {} needs a title and bounded task",
            a.name
        );
        ensure!(
            (1..=32).contains(&a.paths.len()) && a.paths.iter().all(|p| portable(p)),
            "assignment {} needs 1-32 literal project-relative paths",
            a.name
        );
        let keys: Vec<_> = a.paths.iter().map(|p| p.to_lowercase()).collect();
        ensure!(
            claimed.is_empty() || !overlap(&claimed, &keys),
            "overlapping assignments at {}. Keep shared files with one owner and schedule dependent work later",
            a.name
        );
        claimed.extend(keys);
    }
    Ok(team)
}

/// Only a lead's explicit, validated assignments can run. Board text, unasked
/// tasks and old plans are never replayed as instructions to a worker.
pub(super) fn dispatch(arguments: &Value) -> Result<Value> {
    let mut batch = arguments["dispatch"].clone();
    ensure!(batch.is_object(), "dispatch must be a team proposal");
    batch["queue"] = true.into();
    let team = proposal(&batch)?;
    let mut saved = arguments.clone();
    saved.as_object_mut().unwrap().remove("dispatch");
    let plan = crate::chat::manager::Manager::default().set_plan(&saved)?;
    let mut seen = std::collections::BTreeSet::new();
    for a in team.assignments {
        let title = a.title.trim();
        let mut matches = plan
            .plan
            .iter()
            .enumerate()
            .filter(|(_, step)| step.as_str() == title);
        let (index, _) = matches
            .next()
            .context("each assignment title must match an open plan step")?;
        ensure!(
            matches.next().is_none() && seen.insert(title.to_lowercase()),
            "each assignment must name one unique step"
        );
        ensure!(
            matches!(plan.status_of(index), "todo" | "doing"),
            "only todo and doing steps can be dispatched"
        );
    }
    Ok(batch)
}

impl Mailbox {
    pub fn request_team(&self, peer: &str, arguments: &Value) -> Result<Vec<(String, String)>> {
        let team = proposal(arguments)?;
        let batch = uuid::Uuid::new_v4().to_string();
        let mut pending = Vec::new();
        // Register the whole batch under one writer lock. A deferred read of
        // the requester can otherwise lose its snapshot to concurrent seat updates.
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        for a in team.assignments {
            let id = self.request_agent_workspace(peer, &a.name, &a.title, &a.task, true)?;
            let payload = json!({"batch":batch,"queue":team.queue,"paths":a.paths,"role":a.role,"difficulty":a.difficulty,"attach_request":team.attach_request,"constraints":team.constraints});
            transaction.execute(
                "UPDATE agent_requests SET payload=?2 WHERE id=?1",
                params![id, payload.to_string()],
            )?;
            pending.push((a.name, id));
        }
        transaction.commit()?;
        Ok(pending)
    }
}

pub(super) fn launch(mailbox: &Mailbox, peer: &str, arguments: &Value) -> Result<Value> {
    let pending = mailbox.request_team(peer, arguments)?;
    let deadline = Instant::now() + FINISH_WAIT;
    let mut started = vec![];
    let mut deferred = vec![];
    let mut queued = vec![];
    for (requested, id) in pending {
        loop {
            let decision = mailbox.agent_request(&id)?;
            if let Some((_, Some(reason), _)) = &decision
                && let Some(why) = reason.strip_prefix(super::QUEUED)
            {
                queued.push(json!({"name":requested,"waiting":why}));
                break;
            }
            if let Some((state, reason, name)) = decision
                && state != "open"
            {
                if state == "started" {
                    started.push(json!({"requested":requested,"name":name,"workspace":mailbox.request_workspace(&id)?,"workspace_id":mailbox.request_workspace_id(&id)?}));
                } else {
                    deferred.push(json!({"name":requested,"reason":reason}));
                }
                break;
            }
            if Instant::now() >= deadline {
                // Re-read the winner. A grant and an expiry can race.
                if mailbox.answer_request(
                    &id,
                    "expired",
                    Some("team request expired"),
                    None,
                    None,
                )? {
                    deferred.push(json!({"name":requested,"reason":"team request expired"}));
                    break;
                }
                ensure!(
                    mailbox.agent_request(&id)?.is_some(),
                    "missing team request"
                );
                continue;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let mut response = json!({"started":started,"deferred":deferred});
    if !queued.is_empty() {
        response["queued"] = queued.into();
    }
    Ok(response)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishTeam {
    workspaces: Vec<FinishItem>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishItem {
    name: String,
    workspace_id: String,
}

pub(super) fn finish_tool() -> Value {
    json!({"name":"finish_team", "description":"Merge explicit reviewed worktrees of your completed direct reports in order. Use the name and workspace_id from each report. Returns an outcome for every item.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["workspaces"],"properties":{
            "workspaces":{"type":"array","minItems":1,"maxItems":MAX_TEAM-1,"items":{"type":"object","additionalProperties":false,"required":["name","workspace_id"],"properties":{
                "name":{"type":"string","pattern":"^[a-z0-9-]{1,32}$"},"workspace_id":{"type":"string","format":"uuid"}}}}}}})
}

pub(super) fn finish(
    mailbox: &Mailbox,
    peer: &str,
    arguments: &Value,
    receipt: &mut Option<String>,
) -> Result<Value> {
    let team: FinishTeam = serde_json::from_value(arguments.clone())?;
    ensure!(
        (1..MAX_TEAM).contains(&team.workspaces.len()),
        "invalid team size"
    );
    let mut names = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    for item in &team.workspaces {
        ensure!(
            !item.name.is_empty()
                && item.name.len() <= 32
                && item
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "invalid workspace name: {}",
            item.name
        );
        let id = uuid::Uuid::parse_str(&item.workspace_id).context("invalid workspace_id")?;
        ensure!(
            names.insert(&item.name),
            "duplicate workspace name: {}",
            item.name
        );
        ensure!(
            ids.insert(id),
            "duplicate workspace_id: {}",
            item.workspace_id
        );
    }
    let id = mailbox.request_finish_team(peer, arguments)?;
    let deadline = Instant::now() + FINISH_WAIT;
    loop {
        let (state, reason, _) = mailbox
            .agent_request(&id)?
            .context("missing finish_team request")?;
        if state != "open" {
            if state == "started" {
                let result: Value =
                    serde_json::from_str(reason.as_deref().context("missing finish_team result")?)?;
                *receipt = Some(id);
                return Ok(result);
            }
            return Ok(
                json!({"results": team.workspaces.iter().map(|item| json!({"name":item.name,"workspace_id":item.workspace_id,"status":"refused","error":reason})).collect::<Vec<_>>() }),
            );
        }
        if Instant::now() >= deadline {
            if !mailbox.cancel_finish_team(&id)? {
                continue;
            }
            return Ok(
                json!({"results": team.workspaces.iter().map(|item| json!({"name":item.name,"workspace_id":item.workspace_id,"status":"failed","error":"Orochi did not answer before the deadline; check the workspaces before retrying"})).collect::<Vec<_>>() }),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn dispatch_requires_unique_open_steps_and_disjoint_outputs() {
    let assignment =
        json!({"name":"worker","title":"Build","task":"Build and check","paths":["src/build"]});
    let mut args = json!({"plan":["[todo] Build"],"dispatch":{"assignments":[assignment.clone()]}});
    assert_eq!(dispatch(&args).unwrap()["queue"], true);
    for invalid in [
        json!(["[done] Build"]),
        json!(["Refactor"]),
        json!(["Build", "Build"]),
        json!([{"step":"Build","status":"blocked"}]),
    ] {
        args["plan"] = invalid;
        assert!(dispatch(&args).is_err());
    }
    args["plan"] = json!(["Build", "Test"]);
    args["dispatch"]["assignments"] = json!([assignment,{"name":"other","title":"Test","task":"test","paths":["src/build/test.rs"]}]);
    assert!(dispatch(&args).is_err());
}
