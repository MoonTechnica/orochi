//! Resume the same request with its original restrictions after a quota hold.
use super::{ERR, HOLDS, Message, Session, Steps, WARN, held_data, parse_held, workflow};
use crate::{activity::Activity, context::Handoff};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Checkpoint {
    pub turn: Option<String>,
    pub request_turn: Option<String>,
    pub origin: Option<String>,
    pub read_only: bool,
    pub solo: bool,
    pub from_helpers: bool,
    pub progress: Handoff,
    pub team: Option<workflow::Checkpoint>,
}

pub(super) fn restore(raw: &str, store: &Activity, thread: &str) -> Result<Message> {
    let (text, attachments) = parse_held(raw);
    let saved = serde_json::from_str::<serde_json::Value>(raw).ok();
    let mut checkpoint: Checkpoint = match saved.as_ref().and_then(|v| v.get("checkpoint")) {
        Some(data) => {
            ensure!(
                data["turn"].is_string() && saved.as_ref().is_some_and(|v| v["text"].is_string()),
                "incomplete saved request"
            );
            serde_json::from_value(data.clone())?
        }
        None => Checkpoint::default(),
    };
    ensure!(
        checkpoint
            .team
            .as_ref()
            .is_none_or(workflow::Checkpoint::valid),
        "invalid saved workflow"
    );
    let (turn, source, read_only) = store.held_owner(thread, checkpoint.turn.as_deref(), &text)?;
    checkpoint.turn = Some(turn);
    checkpoint.origin = source.or(checkpoint.origin);
    let origin = super::host::origin(checkpoint.origin.as_deref()).or(Some("resume"));
    checkpoint.read_only |= origin == Some("routine") && read_only;
    ensure!(
        origin != Some("routine") || checkpoint.team.is_none(),
        "unexpected routine workflow"
    );
    Ok(Message {
        text,
        attachments,
        queued: checkpoint.turn.clone(),
        steering_offer: None,
        prequeued: false,
        steps: if checkpoint.solo {
            Steps::Solo
        } else {
            Steps::Auto
        },
        from_helpers: checkpoint.from_helpers,
        origin,
        checkpoint: Some(Box::new(checkpoint)),
    })
}

pub(super) struct Pending {
    pub wake: i64,
    pub message: Message,
    // Missing for an in-memory session or when the write failed.
    pub since: Option<i64>,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if !self.headless {
            self.withdraw_held();
            self.take_follow();
        }
        self.take_held();
    }
}

impl Session<'_> {
    pub(super) fn hold(&mut self, wake: i64, mut message: Message) {
        let checkpoint = message.checkpoint.get_or_insert_with(Default::default);
        checkpoint.solo = message.steps == Steps::Solo;
        checkpoint.from_helpers = message.from_helpers;
        checkpoint.origin = message.origin.map(str::to_owned);
        checkpoint.read_only |= message.origin == Some("routine") && self.routine_reach() == "read";
        checkpoint.turn = self.recorded.as_ref().and_then(|r| r.turn.clone());
        checkpoint.request_turn = self.recorded.as_ref().and_then(|r| r.request_turn.clone());
        if !self.corrections.is_empty() {
            checkpoint
                .progress
                .user_updates
                .clone_from(&self.corrections);
        }
        message.queued = checkpoint.turn.clone();
        let mut since = None;
        if checkpoint.turn.is_some()
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
        {
            let mut request = held_data(&message.text, &message.attachments);
            request["checkpoint"] = serde_json::json!(checkpoint);
            match recorded
                .store()
                .save_hold(thread, wake, &request.to_string())
            {
                Ok(version) => since = Some(version),
                Err(error) => self.view.result(
                    WARN,
                    &format!("The request will wait in this process only: {error}"),
                ),
            }
        }
        if self.waiting.is_none() {
            HOLDS.fetch_add(1, Ordering::SeqCst);
        }
        self.waiting = Some(Pending {
            wake,
            message,
            since,
        });
    }

    fn take_held(&mut self) -> Option<Pending> {
        let pending = self.waiting.take()?;
        HOLDS.fetch_sub(1, Ordering::SeqCst);
        Some(pending)
    }

    fn withdraw_held(&mut self) {
        if let Some(since) = self.waiting.as_ref().and_then(|p| p.since)
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && let Err(error) = recorded.store().cancel_hold(thread, Some(since))
        {
            self.view
                .result(ERR, &format!("Could not remove the saved request: {error}"));
        }
    }

    fn forget_held(&mut self) {
        self.take_held();
        self.persisting = None;
        self.background.watch = None;
        self.view.note("cancelled the held request");
    }

    pub(super) fn cancel_held(&mut self) -> bool {
        if self.waiting.is_none() {
            return false;
        }
        self.withdraw_held();
        self.forget_held();
        true
    }

    pub(super) fn check_held(&mut self) {
        if let Some(since) = self.waiting.as_ref().and_then(|p| p.since)
            && let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
            && recorded
                .store()
                .hold_since(thread)
                .is_ok_and(|current| current != Some(since))
        {
            self.forget_held();
        }
    }

    pub(super) fn resume_held(&mut self) -> Option<Message> {
        let pending = self.waiting.as_ref()?;
        // Claim the exact saved request and reopen its turn together. The
        // keeper never sees a finished firing in the middle of a wake.
        if let Some(recorded) = &self.recorded
            && let Some(thread) = &recorded.thread
        {
            let resumed = recorded.store().resume_held_turn(
                thread,
                pending.message.queued.as_deref(),
                recorded.host.as_deref(),
                pending.since,
            );
            match resumed {
                Ok(true) => {}
                Ok(false) => {
                    self.forget_held();
                    return None;
                }
                Err(error) => {
                    self.view
                        .result(ERR, &format!("Cannot resume the held turn: {error}"));
                    self.cancel_held();
                    return None;
                }
            }
        }
        let mut message = self.take_held()?.message;
        message.origin.get_or_insert("resume");
        Some(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity::{Origin, TurnState},
        types::Overrides,
    };

    #[test]
    fn saved_holds_are_bound_to_their_owner_and_legacy_read_only_routines_stay_restricted() {
        let dir = tempfile::tempdir().unwrap();
        let db = Activity::open(dir.path(), 30).unwrap();
        db.project("test", dir.path()).unwrap();
        let thread = db
            .create_thread(
                "test",
                dir.path(),
                None,
                "repo",
                Origin::Desktop,
                &Overrides::default(),
                "allow",
            )
            .unwrap();
        let fail = |source: &str, task: &str| {
            let id = db.queue_turn(&thread, task, &[], "solo", source).unwrap();
            db.turn_state(&id, TurnState::Failed).unwrap();
            id
        };
        let turn = fail("desktop", "inspect");
        db.turn_origin(&turn, "routine").unwrap();
        db.create_seat(&turn, 0, "lead", true, true, None, None)
            .unwrap();
        let old = super::super::held_request("inspect", &[]);
        let restored = restore(&old, &db, &thread).unwrap();
        assert_eq!(restored.origin, Some("routine"));
        assert!(restored.checkpoint.unwrap().read_only);
        let other = fail("desktop", "another task");
        assert!(restore(&old, &db, &thread).is_err());
        let raw = |id: &str| {
            serde_json::json!({"text":"another task","checkpoint":{"turn":id}}).to_string()
        };
        db.turn_state(&other, TurnState::Completed).unwrap();
        assert!(restore(&raw(&other), &db, &thread).is_err());
        let external = fail("acp", "another task");
        assert!(restore(&raw(&external), &db, &thread).is_err());
    }
}
