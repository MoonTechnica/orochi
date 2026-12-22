//! Prompt-local lifecycle of ACP tool calls. Never copy a tool's input, output,
//! title, or identifier to a replacement agent.
use crate::context::ToolActivity;
use crate::mailbox::SERVER_NAME;
use serde_json::Value;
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
struct Call {
    state: State,
    mailbox_approval: bool,
}

#[derive(Default)]
pub(super) struct Calls {
    calls: BTreeMap<String, Call>,
    open: usize,
    truncated: bool,
}

impl Calls {
    pub(super) fn observe(&mut self, id: &str, update: &Value, builtin_mailbox: bool) {
        // Keep accepting terminal updates for existing calls at the bound.
        if id.is_empty()
            || id.len() > 512
            || self.calls.len() >= MAX_CALLS && !self.calls.contains_key(id)
        {
            self.truncated = true;
            return;
        }
        let start = update["sessionUpdate"] == "tool_call";
        let new = !self.calls.contains_key(id);
        let call = self.calls.entry(id.to_owned()).or_default();
        let next = match update["status"].as_str() {
            Some("completed") => State::Completed,
            Some("failed") => State::Failed,
            // Some adapters send content after completion. Do not reopen a call.
            _ if matches!(call.state, State::Completed | State::Failed) => return,
            Some("pending" | "in_progress") => State::Running,
            _ if start => State::Running,
            _ => call.state,
        };
        if start {
            call.mailbox_approval = new && builtin_mailbox && builtin_mailbox_call(update);
        } else if ["title", "kind", "rawInput"]
            .iter()
            .any(|key| update.get(*key).is_some())
        {
            // A later update changing the identity cannot use the earlier approval.
            call.mailbox_approval = false;
        }
        call.mailbox_approval &= next == State::Running;
        self.open -= usize::from(call.state == State::Running);
        self.open += usize::from(next == State::Running);
        call.state = next;
    }

    pub(super) fn take_mailbox_approval(&mut self, request: &Value) -> bool {
        if request["_meta"]["is_mcp_tool_approval"] != true {
            return false;
        }
        let Some(call) = request["toolCall"].as_object() else {
            return false;
        };
        // codex-acp's correlated approval identifies the pending tool by ID alone.
        if call.len() != 3
            || call.get("kind").and_then(Value::as_str) != Some("execute")
            || call.get("status").and_then(Value::as_str) != Some("pending")
        {
            return false;
        }
        call.get("toolCallId")
            .and_then(Value::as_str)
            .and_then(|id| self.calls.get_mut(id))
            .is_some_and(|call| std::mem::take(&mut call.mailbox_approval))
    }

    pub(super) fn busy(&self) -> bool {
        self.open > 0
    }

    pub(super) fn summary(&self) -> ToolActivity {
        let mut activity = ToolActivity {
            truncated: self.truncated,
            ..Default::default()
        };
        for call in self.calls.values() {
            match call.state {
                State::Completed => activity.completed += 1,
                State::Failed => activity.failed += 1,
                State::Running | State::Unknown => activity.unknown += 1,
            }
        }
        activity
    }
}

fn builtin_mailbox_call(update: &Value) -> bool {
    if update["_meta"]["is_mcp_tool_call"] != true
        || update.get("kind").is_some_and(|kind| kind != "execute")
        || update
            .get("status")
            .is_some_and(|status| !matches!(status.as_str(), Some("pending" | "in_progress")))
    {
        return false;
    }
    let input = &update["rawInput"];
    let exact_title = match input["tool"].as_str() {
        Some("read_messages") => "mcp.orochi-mailbox.read_messages",
        Some("set_status") => "mcp.orochi-mailbox.set_status",
        Some("list_peers") => "mcp.orochi-mailbox.list_peers",
        _ => return false,
    };
    input.as_object().is_some_and(|input| input.len() == 3)
        && input["server"] == SERVER_NAME
        && input["arguments"].is_object()
        && update["title"] == exact_title
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start(server: &str, tool: &str) -> Value {
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call",
            "kind": "execute",
            "status": "in_progress",
            "title": format!("mcp.{server}.{tool}"),
            "_meta": {"is_mcp_tool_call": true},
            "rawInput": {"server": server, "tool": tool, "arguments": {}},
        })
    }

    fn approval() -> Value {
        json!({
            "sessionId": "current",
            "toolCall": {"toolCallId": "call", "kind": "execute", "status": "pending"},
            "_meta": {"is_mcp_tool_approval": true},
        })
    }

    #[test]
    fn builtin_mailbox_approval_requires_exact_identity_and_is_consumed_once() {
        for tool in ["read_messages", "set_status", "list_peers"] {
            let mut calls = Calls::default();
            calls.observe("call", &start(SERVER_NAME, tool), true);
            calls.observe("call", &json!({"sessionUpdate": "tool_call_update"}), true);
            assert!(calls.take_mailbox_approval(&approval()), "{tool}");
            assert!(!calls.take_mailbox_approval(&approval()), "{tool}");
        }

        let mut mismatched = start(SERVER_NAME, "read_messages");
        mismatched["title"] = json!("mcp.orochi-mailbox.set_status");
        let mut unmarked = start(SERVER_NAME, "read_messages");
        unmarked["_meta"]["is_mcp_tool_call"] = json!("true");
        let mut command = start(SERVER_NAME, "read_messages");
        command["rawInput"]["command"] = json!("orochi peers");
        let mut missing_arguments = start(SERVER_NAME, "read_messages");
        missing_arguments["rawInput"]
            .as_object_mut()
            .unwrap()
            .remove("arguments");
        let mut update_only = start(SERVER_NAME, "read_messages");
        update_only["sessionUpdate"] = json!("tool_call_update");
        for update in [
            mismatched,
            unmarked,
            command,
            missing_arguments,
            update_only,
            start("third-party.orochi-mailbox", "read_messages"),
            start(SERVER_NAME, "read_messages_extra"),
            start(SERVER_NAME, "finish_team"),
            start(SERVER_NAME, "send_message"),
        ] {
            let mut calls = Calls::default();
            calls.observe("call", &update, true);
            assert!(!calls.take_mailbox_approval(&approval()), "{update}");
        }
    }

    #[test]
    fn builtin_mailbox_approval_expires_with_the_call_and_rejects_other_request_shapes() {
        let start = start(SERVER_NAME, "read_messages");
        let mut calls = Calls::default();
        assert!(!calls.take_mailbox_approval(&approval()));
        calls.observe("call", &start, false);
        assert!(!calls.take_mailbox_approval(&approval()));

        let mut calls = Calls::default();
        calls.observe("call", &start, true);
        for (field, value) in [
            ("title", json!("mcp.orochi-mailbox.read_messages")),
            ("rawInput", json!({"command": "orochi peers"})),
            ("kind", json!("other")),
            ("status", json!("completed")),
            ("toolCallId", json!("unknown")),
        ] {
            let mut request = approval();
            request["toolCall"][field] = value;
            assert!(!calls.take_mailbox_approval(&request), "{request}");
        }
        let mut unmarked = approval();
        unmarked["_meta"] = json!({});
        assert!(!calls.take_mailbox_approval(&unmarked));

        for update in [
            start.clone(),
            json!({"sessionUpdate": "tool_call_update", "status": "completed"}),
            json!({"sessionUpdate": "tool_call_update", "status": "failed"}),
            json!({"sessionUpdate": "tool_call_update", "title": "other tool"}),
        ] {
            let mut calls = Calls::default();
            calls.observe("call", &start, true);
            calls.observe("call", &update, true);
            assert!(!calls.take_mailbox_approval(&approval()), "{update}");
        }
    }

    #[test]
    fn repeated_late_and_excess_updates_do_not_keep_a_quiet_prompt_alive() {
        let mut calls = Calls::default();
        let in_progress = json!({"sessionUpdate": "tool_call_update", "status": "in_progress"});
        let completed = json!({"sessionUpdate": "tool_call", "status": "completed"});
        let failed = json!({"sessionUpdate": "tool_call_update", "status": "failed"});
        calls.observe("0", &in_progress, false);
        assert!(calls.busy());
        for n in 1..=MAX_CALLS {
            calls.observe(&n.to_string(), &completed, false);
        }
        calls.observe("0", &failed, false);
        calls.observe("0", &failed, false);
        calls.observe("0", &in_progress, false);
        calls.observe("0", &json!({"sessionUpdate": "tool_call_update"}), false);
        calls.observe(&"x".repeat(513), &completed, false);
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
