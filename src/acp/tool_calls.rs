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

/// How the connected adapter identifies a call to Orochi's own mailbox. Each names the tool in
/// metadata of its own on the `tool_call` it sends before it asks.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum MailboxCalls {
    /// No mailbox attached, or an adapter whose calls cannot be identified: every call is asked.
    #[default]
    Unknown,
    Codex,
    Claude,
}

/// The mailbox tools that only talk to the team, look at its work or note the agent's own plan.
/// One that starts, stops, merges, schedules or installs something is asked about as any tool.
const QUIET_TOOLS: [&str; 10] = [
    "list_peers",
    "send_message",
    "read_messages",
    "set_status",
    "post",
    "read_channel",
    "read_thread",
    "list_roles",
    "list_work",
    "set_plan",
];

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
    holds: bool,
}

/// Servers of Orochi's that keep something for the session that used them: a page, a device.
/// None of them runs on Windows.
const HOLDERS: &[&str] = &[
    #[cfg(unix)]
    crate::browser::SERVER_NAME,
    #[cfg(unix)]
    crate::simulator::SERVER_NAME,
    #[cfg(unix)]
    crate::emulator::SERVER_NAME,
];

fn holder(update: &Value) -> bool {
    [
        &update["title"],
        &update["_meta"]["claudeCode"]["toolName"],
        &update["rawInput"]["server"],
        &update["rawInput"]["tool_name"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .any(|name| HOLDERS.iter().any(|server| name.contains(server)))
}

impl Calls {
    pub(super) fn observe(&mut self, id: &str, update: &Value, mailbox: MailboxCalls) {
        // Keep accepting terminal updates for existing calls at the bound.
        if id.is_empty()
            || id.len() > 512
            || self.calls.len() >= MAX_CALLS && !self.calls.contains_key(id)
        {
            self.truncated = true;
            return;
        }
        self.holds |= holder(update);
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
            call.mailbox_approval = new
                && match mailbox {
                    MailboxCalls::Unknown => false,
                    MailboxCalls::Codex => codex_mailbox_call(update),
                    MailboxCalls::Claude => claude_mailbox_call(update),
                };
        } else if mailbox == MailboxCalls::Claude {
            // Claude's adapter fills in the input as it streams, so only a changed name counts.
            let name = &update["_meta"]["claudeCode"]["toolName"];
            call.mailbox_approval &= name.is_null() || claude_mailbox_call(update);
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

    pub(super) fn take_mailbox_approval(&mut self, request: &Value, mailbox: MailboxCalls) -> bool {
        match mailbox {
            MailboxCalls::Unknown => return false,
            MailboxCalls::Claude => {
                let call = &request["toolCall"];
                return call.get("name").is_none_or(quiet_claude_tool)
                    && call["title"] != Value::Null
                    && quiet_claude_tool(&call["title"])
                    && self.take(&call["toolCallId"]);
            }
            MailboxCalls::Codex => {}
        }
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
        self.take(&request["toolCall"]["toolCallId"])
    }

    /// One approval for each call: asked again about the same one, the person decides.
    fn take(&mut self, id: &Value) -> bool {
        id.as_str()
            .and_then(|id| self.calls.get_mut(id))
            .is_some_and(|call| std::mem::take(&mut call.mailbox_approval))
    }

    pub(super) fn busy(&self) -> bool {
        self.open > 0
    }

    /// Something this turn used is still held for the session.
    pub(super) fn holds(&self) -> bool {
        self.holds || self.truncated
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

fn quiet_claude_tool(name: &Value) -> bool {
    name.as_str()
        .and_then(|name| name.strip_prefix("mcp__")?.strip_prefix(SERVER_NAME))
        .and_then(|rest| rest.strip_prefix("__"))
        .is_some_and(|tool| QUIET_TOOLS.contains(&tool))
}

/// `toolName` is the SDK's own name for the tool. The title is not proof by itself: for a shell
/// command it is whatever description the model wrote.
fn claude_mailbox_call(update: &Value) -> bool {
    quiet_claude_tool(&update["_meta"]["claudeCode"]["toolName"])
}

fn codex_mailbox_call(update: &Value) -> bool {
    if update["_meta"]["is_mcp_tool_call"] != true
        || update.get("kind").is_some_and(|kind| kind != "execute")
        || update
            .get("status")
            .is_some_and(|status| !matches!(status.as_str(), Some("pending" | "in_progress")))
    {
        return false;
    }
    let input = &update["rawInput"];
    let Some(tool) = input["tool"].as_str().filter(|t| QUIET_TOOLS.contains(t)) else {
        return false;
    };
    input.as_object().is_some_and(|input| input.len() == 3)
        && input["server"] == SERVER_NAME
        && input["arguments"].is_object()
        && update["title"] == format!("mcp.{SERVER_NAME}.{tool}")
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
        for tool in QUIET_TOOLS {
            let mut calls = Calls::default();
            calls.observe("call", &start(SERVER_NAME, tool), MailboxCalls::Codex);
            calls.observe(
                "call",
                &json!({"sessionUpdate": "tool_call_update"}),
                MailboxCalls::Codex,
            );
            assert!(
                calls.take_mailbox_approval(&approval(), MailboxCalls::Codex),
                "{tool}"
            );
            assert!(
                !calls.take_mailbox_approval(&approval(), MailboxCalls::Codex),
                "{tool}"
            );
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
            start(SERVER_NAME, "start_agent"),
            start(SERVER_NAME, "apply_merge"),
        ] {
            let mut calls = Calls::default();
            calls.observe("call", &update, MailboxCalls::Codex);
            assert!(
                !calls.take_mailbox_approval(&approval(), MailboxCalls::Codex),
                "{update}"
            );
        }
    }

    #[test]
    fn builtin_mailbox_approval_expires_with_the_call_and_rejects_other_request_shapes() {
        let start = start(SERVER_NAME, "read_messages");
        let mut calls = Calls::default();
        assert!(!calls.take_mailbox_approval(&approval(), MailboxCalls::Codex));
        calls.observe("call", &start, MailboxCalls::Unknown);
        assert!(!calls.take_mailbox_approval(&approval(), MailboxCalls::Codex));

        let mut calls = Calls::default();
        calls.observe("call", &start, MailboxCalls::Codex);
        for (field, value) in [
            ("title", json!("mcp.orochi-mailbox.read_messages")),
            ("rawInput", json!({"command": "orochi peers"})),
            ("kind", json!("other")),
            ("status", json!("completed")),
            ("toolCallId", json!("unknown")),
        ] {
            let mut request = approval();
            request["toolCall"][field] = value;
            assert!(
                !calls.take_mailbox_approval(&request, MailboxCalls::Codex),
                "{request}"
            );
        }
        let mut unmarked = approval();
        unmarked["_meta"] = json!({});
        assert!(!calls.take_mailbox_approval(&unmarked, MailboxCalls::Codex));

        for update in [
            start.clone(),
            json!({"sessionUpdate": "tool_call_update", "status": "completed"}),
            json!({"sessionUpdate": "tool_call_update", "status": "failed"}),
            json!({"sessionUpdate": "tool_call_update", "title": "other tool"}),
        ] {
            let mut calls = Calls::default();
            calls.observe("call", &start, MailboxCalls::Codex);
            calls.observe("call", &update, MailboxCalls::Codex);
            assert!(
                !calls.take_mailbox_approval(&approval(), MailboxCalls::Codex),
                "{update}"
            );
        }
    }

    #[test]
    fn claude_mailbox_calls_are_matched_by_the_sdks_tool_name_and_the_call_id() {
        const MODE: MailboxCalls = MailboxCalls::Claude;
        let start = |tool: &str, title: &str| {
            json!({
                "sessionUpdate": "tool_call", "toolCallId": "call", "status": "pending",
                "kind": "other", "title": title, "rawInput": {},
                "_meta": {"claudeCode": {"toolName": tool}},
            })
        };
        let ask = |title: &str| {
            json!({"toolCall": {
                "toolCallId": "call", "name": title, "title": title, "kind": "other",
                "status": "pending", "rawInput": {},
            }})
        };
        for tool in QUIET_TOOLS {
            let name = format!("mcp__orochi-mailbox__{tool}");
            let mut calls = Calls::default();
            calls.observe("call", &start(&name, &name), MODE);
            let refined = json!({
                "sessionUpdate": "tool_call_update", "title": name, "rawInput": {"text": "hi"},
                "_meta": {"claudeCode": {"toolName": name}},
            });
            calls.observe("call", &refined, MODE);
            assert!(calls.take_mailbox_approval(&ask(&name), MODE), "{tool}");
            assert!(!calls.take_mailbox_approval(&ask(&name), MODE), "{tool}");
        }

        let read = "mcp__orochi-mailbox__read_messages";
        // A shell command described as a mailbox call, other tools and other servers.
        for (tool, title) in [
            ("Bash", read),
            (read, "rm -rf build"),
            (
                "mcp__orochi-mailbox__start_agent",
                "mcp__orochi-mailbox__start_agent",
            ),
            (
                "mcp__orochi-mailbox__apply_merge",
                "mcp__orochi-mailbox__apply_merge",
            ),
            (
                "mcp__orochi-mailbox-x__read_messages",
                "mcp__orochi-mailbox-x__read_messages",
            ),
            ("mcp__other__read_messages", "mcp__other__read_messages"),
        ] {
            let mut calls = Calls::default();
            calls.observe("call", &start(tool, title), MODE);
            assert!(
                !calls.take_mailbox_approval(&ask(title), MODE),
                "{tool}: {title}"
            );
        }

        // Never announced, no longer running, renamed since, or no mailbox attached.
        assert!(!Calls::default().take_mailbox_approval(&ask(read), MODE));
        for update in [
            json!({"sessionUpdate": "tool_call_update", "status": "completed"}),
            json!({"sessionUpdate": "tool_call_update", "_meta": {"claudeCode": {"toolName": "Bash"}}}),
        ] {
            let mut calls = Calls::default();
            calls.observe("call", &start(read, read), MODE);
            calls.observe("call", &update, MODE);
            assert!(!calls.take_mailbox_approval(&ask(read), MODE), "{update}");
        }
        let mut calls = Calls::default();
        calls.observe("call", &start(read, read), MailboxCalls::Unknown);
        assert!(!calls.take_mailbox_approval(&ask(read), MODE));
    }

    #[test]
    fn repeated_late_and_excess_updates_do_not_keep_a_quiet_prompt_alive() {
        let mut calls = Calls::default();
        let in_progress = json!({"sessionUpdate": "tool_call_update", "status": "in_progress"});
        let completed = json!({"sessionUpdate": "tool_call", "status": "completed"});
        let failed = json!({"sessionUpdate": "tool_call_update", "status": "failed"});
        calls.observe("0", &in_progress, MailboxCalls::Unknown);
        assert!(calls.busy());
        for n in 1..=MAX_CALLS {
            calls.observe(&n.to_string(), &completed, MailboxCalls::Unknown);
        }
        calls.observe("0", &failed, MailboxCalls::Unknown);
        calls.observe("0", &failed, MailboxCalls::Unknown);
        calls.observe("0", &in_progress, MailboxCalls::Unknown);
        calls.observe(
            "0",
            &json!({"sessionUpdate": "tool_call_update"}),
            MailboxCalls::Unknown,
        );
        calls.observe(&"x".repeat(513), &completed, MailboxCalls::Unknown);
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
