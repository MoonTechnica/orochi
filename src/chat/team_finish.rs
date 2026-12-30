//! One accepted request, with a cancellation boundary between worktree writes.
use super::{Feed, Recorded, background, tools};
use crate::{mailbox::AgentRequest, workspaces::Workspaces};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Instant};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    workspaces: Vec<Target>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    name: String,
    workspace_id: Uuid,
}

pub(super) struct Batch {
    request: AgentRequest,
    scope: u64,
    root_lead: bool,
    owner_workspace: Option<Uuid>,
    remaining: VecDeque<Target>,
    results: Vec<Value>,
}

pub(super) struct Delivery {
    request: AgentRequest,
    scope: u64,
    root_lead: bool,
    body: String,
    owner_workspace: Option<Uuid>,
    delivered_bytes: usize,
}

pub(super) fn accept(
    feed: &Feed,
    background: &mut background::Background<'_>,
    request: AgentRequest,
    scope: u64,
    lead: &str,
    read_only: bool,
) {
    let root_lead = request.requester_name == lead && !background.occupies_name(lead) && !read_only;
    let owner_workspace = background
        .helpers
        .iter()
        .find(|helper| helper.name == request.requester_name && helper.post.lead)
        .and_then(|helper| helper.workspace_id);
    let input = serde_json::from_str::<Input>(&request.task);
    if (!root_lead && owner_workspace.is_none()) || input.is_err() {
        let _ = feed.mailbox.answer_request(
            &request.id,
            "refused",
            Some("finish_team requires a team lead and explicit reviewed workspaces"),
            None,
            None,
        );
        return;
    }
    let input = input.expect("validated finish_team input");
    if feed.mailbox.claim_finish_team(&request.id).unwrap_or(false) {
        background.finishes.push_back(Batch {
            request,
            scope,
            root_lead,
            owner_workspace,
            remaining: input.workspaces.into(),
            results: vec![],
        });
    }
}

impl Target {
    fn result(&self, status: &str) -> Value {
        json!({"name": self.name, "workspace_id": self.workspace_id, "status": status})
    }

    fn error(&self, status: &str, error: impl std::fmt::Display) -> Value {
        let mut result = self.result(status);
        result["error"] = json!(error.to_string());
        result
    }
}

impl Batch {
    fn merge(
        &self,
        target: &Target,
        background: &background::Background<'_>,
        env: &background::Env<'_>,
        recorded: Option<&Recorded>,
    ) -> Value {
        let Ok(mut work) = Workspaces::open(env.root, &env.workspace) else {
            return target.error("failed", "could not open the conversation workspace ledger");
        };
        let Some(workspace) = work.find(&target.name) else {
            return target.error("refused", "unknown or already closed workspace");
        };
        let owner = background
            .helpers
            .iter()
            .find(|helper| helper.name == self.request.requester_name && helper.post.lead);
        let direct = if self.root_lead {
            workspace.parent.is_none()
        } else {
            owner.is_some_and(|helper| {
                workspace.parent.as_deref() == Some(&helper.name)
                    && self.owner_workspace.is_some()
                    && helper.workspace_id == self.owner_workspace
                    && workspace.parent_id == self.owner_workspace
                    && work.find(&helper.name).is_some_and(|parent| {
                        parent.id == helper.workspace_id
                            && Some(&parent.root) == helper.workspace.as_ref()
                    })
            })
        };
        if !direct {
            return target.error("refused", "workspace is not a direct report");
        }
        if background.occupies_name(&target.name) {
            return target.error("refused", "the report is still running or waiting");
        }
        let Some(finished) = workspace
            .id
            .and_then(|id| background.finished_workspaces.get(&id))
            .filter(|f| {
                f.review_id == Some(target.workspace_id)
                    && f.name == target.name
                    && f.workspace.as_ref() == Some(&workspace.root)
                    && f.post.parent == workspace.parent
            })
        else {
            return target.error("refused", "no current completion report for this workspace");
        };

        let mut result = if matches!(finished.ending, background::Ending::Finished) {
            match work.close_reviewed(&target.name, &tools(&env.config, env.data)) {
                Ok(closed) => {
                    if work.find(&target.name).is_none()
                        && let Some(recorded) = recorded
                        && let Some(thread) = &recorded.thread
                    {
                        let _ = recorded.store().close_workspace(thread, &closed);
                    }
                    let status = if !closed.conflicts.is_empty() {
                        "conflict"
                    } else if closed.error.is_some() {
                        "failed"
                    } else if closed.merged.is_empty() {
                        "no_changes"
                    } else {
                        "merged"
                    };
                    let mut result = serde_json::to_value(&closed).expect("workspace result");
                    result["workspace_id"] = json!(target.workspace_id);
                    result["status"] = json!(status);
                    result["summary"] = json!(closed.describe());
                    result
                }
                Err(error) => target.error("failed", format!("{error:#}")),
            }
        } else {
            target.error("refused", "the report failed or was stopped")
        };
        result["report"] = json!(background::completion(std::slice::from_ref(finished)));
        result
    }
}

pub(super) fn step(
    feed: &Feed,
    background: &mut background::Background<'_>,
    env: &background::Env<'_>,
    recorded: Option<&Recorded>,
    reports: &mut [background::Finished],
    cancel: bool,
) {
    let Some(mut batch) = background.finishes.pop_front() else {
        return;
    };
    let pending = feed
        .mailbox
        .finish_team_pending(&batch.request.id)
        .unwrap_or(false);
    let requester_live = crate::mailbox::ours()
        .iter()
        .any(|(id, _)| id == &batch.request.requester);
    if cancel || !pending || !requester_live {
        batch
            .results
            .extend(batch.remaining.drain(..).map(|target| {
                target.error(
                    "cancelled",
                    "finish_team stopped before this workspace was processed",
                )
            }));
    } else if let Some(target) = batch.remaining.pop_front() {
        let result = batch.merge(&target, background, env, recorded);
        if result["status"] == "merged"
            || result["status"] == "no_changes"
            || result["merged"]
                .as_array()
                .is_some_and(|paths| !paths.is_empty())
        {
            background
                .finished_workspaces
                .retain(|_, finished| finished.review_id != Some(target.workspace_id));
        }
        batch.results.push(result);
    }
    if !batch.remaining.is_empty() {
        background.finishes.push_front(batch);
        return;
    }

    // The lead that takes its members' reports here is told the team's way is its to write.
    let reported = batch.results.iter().any(|r| r["report"].is_string());
    let body = if reported {
        json!({"results": batch.results, "team": background::TEAM})
    } else {
        json!({"results": batch.results})
    }
    .to_string();
    if feed
        .mailbox
        .end_finish_team(&batch.request.id, &body)
        .unwrap_or(false)
    {
        for result in &batch.results {
            if result["report"].is_string()
                && let Some(report) = reports.iter_mut().find(|report| {
                    report
                        .review_id
                        .is_some_and(|id| result["workspace_id"] == json!(id))
                })
            {
                report.merge_receipt = Some(batch.request.id.clone());
            }
        }
    }
    // Completion reports already have their own handoff. Keep the outcomes here.
    let mut outcomes = batch.results;
    for result in &mut outcomes {
        result
            .as_object_mut()
            .expect("finish result")
            .remove("report");
    }
    background.finish_deliveries.push(Delivery {
        request: batch.request,
        scope: batch.scope,
        root_lead: batch.root_lead,
        body: json!({"results": outcomes}).to_string(),
        owner_workspace: batch.owner_workspace,
        delivered_bytes: 0,
    });
}

pub(super) fn cancel_all(
    feed: &Feed,
    background: &mut background::Background<'_>,
    env: &background::Env<'_>,
    recorded: Option<&Recorded>,
    reports: &mut [background::Finished],
) {
    while !background.finishes.is_empty() {
        step(feed, background, env, recorded, reports, true);
    }
}

/// A new instruction withdraws the current request's remaining merges at the
/// same boundary as a stop. Other requests retain their place in the queue.
pub(super) fn cancel_scope(
    feed: &Feed,
    background: &mut background::Background<'_>,
    env: &background::Env<'_>,
    recorded: Option<&Recorded>,
    reports: &mut [background::Finished],
    scope: u64,
) {
    for batch in std::mem::take(&mut background.finishes) {
        if batch.scope == scope {
            background.finishes.push_front(batch);
            step(feed, background, env, recorded, reports, true);
        } else {
            background.finishes.push_back(batch);
        }
    }
}

/// On disconnect, carry the outcomes through the ordinary report path.
pub(super) fn deliver(
    feed: &Feed,
    background: &mut background::Background<'_>,
    recorded: Option<&Recorded>,
) {
    let peers = crate::mailbox::ours();
    let thread = recorded.and_then(|record| record.thread.as_deref());
    let helpers = &background.helpers;
    background.finish_deliveries.retain_mut(|delivery| {
        if feed
            .mailbox
            .finish_received(&delivery.request.id)
            .unwrap_or(false)
        {
            return false;
        }
        if peers
            .iter()
            .any(|(id, _)| id == &delivery.request.requester)
        {
            return true;
        }
        let note = format!("Undelivered finish_team results:\n{}", delivery.body);
        if background.suspended.contains(&delivery.scope) {
            background.held_results.push(note);
            return false;
        }
        if delivery.root_lead
            || !helpers.iter().any(|helper| {
                helper.name == delivery.request.requester_name
                    && delivery.owner_workspace.is_some()
                    && helper.workspace_id == delivery.owner_workspace
                    && peers.iter().any(|(_, name)| name == &helper.name)
            })
        {
            background
                .outcomes
                .push((delivery.scope, note, Instant::now()));
            false
        } else {
            // The mailbox bounds individual messages. Continue from the first unsent
            // byte after a transient failure so a large batch still arrives whole.
            while delivery.delivered_bytes < note.len() {
                let start = delivery.delivered_bytes;
                let end = note.floor_char_boundary((start + 4096).min(note.len()));
                let part = format!("finish_team {}: {}", delivery.request.id, &note[start..end]);
                if feed
                    .mailbox
                    .report(
                        &feed.channel,
                        thread,
                        "orochi",
                        &delivery.request.requester_name,
                        &part,
                    )
                    .is_err()
                {
                    return true;
                }
                delivery.delivered_bytes = end;
            }
            false
        }
    });
}
