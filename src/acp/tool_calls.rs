//! Prompt-local lifecycle of ACP tool calls. Never copy a tool's input, output,
//! title, or identifier to a replacement agent.
use crate::context::ToolActivity;
use std::collections::BTreeMap;

const MAX_CALLS: usize = 4096;

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Unknown,
    Running,
    Completed,
    Failed,
}

#[derive(Default)]
pub(super) struct Calls {
    calls: BTreeMap<String, State>,
    open: usize,
    truncated: bool,
}

impl Calls {
    pub(super) fn observe(&mut self, id: &str, start: bool, status: Option<&str>) {
        // Keep accepting terminal updates for existing calls at the bound.
        if id.is_empty()
            || id.len() > 512
            || self.calls.len() >= MAX_CALLS && !self.calls.contains_key(id)
        {
            self.truncated = true;
            return;
        }
        let state = self.calls.entry(id.to_owned()).or_default();
        let next = match status {
            Some("completed") => State::Completed,
            Some("failed") => State::Failed,
            // Some adapters send content after completion. Do not reopen a call.
            _ if matches!(*state, State::Completed | State::Failed) => return,
            Some("pending" | "in_progress") => State::Running,
            _ if start => State::Running,
            _ => return,
        };
        self.open -= usize::from(*state == State::Running);
        self.open += usize::from(next == State::Running);
        *state = next;
    }

    pub(super) fn busy(&self) -> bool {
        self.open > 0
    }

    pub(super) fn summary(&self) -> ToolActivity {
        let mut activity = ToolActivity {
            truncated: self.truncated,
            ..Default::default()
        };
        for state in self.calls.values() {
            match state {
                State::Completed => activity.completed += 1,
                State::Failed => activity.failed += 1,
                State::Running | State::Unknown => activity.unknown += 1,
            }
        }
        activity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_late_and_excess_updates_do_not_keep_a_quiet_prompt_alive() {
        let mut calls = Calls::default();
        calls.observe("0", false, Some("in_progress"));
        assert!(calls.busy());
        for n in 1..=MAX_CALLS {
            calls.observe(&n.to_string(), true, Some("completed"));
        }
        calls.observe("0", false, Some("failed"));
        calls.observe("0", false, Some("failed"));
        calls.observe("0", false, Some("in_progress"));
        calls.observe("0", false, None);
        calls.observe(&"x".repeat(513), true, None);
        assert!(!calls.busy());
        assert_eq!(
            calls.summary(),
            ToolActivity {
                completed: MAX_CALLS as u32 - 1,
                failed: 1,
                unknown: 0,
                truncated: true,
            }
        );
    }
}
