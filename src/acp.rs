use crate::{
    agents::{AgentAdapter, AgentError, ErrorKind, ProviderAdapter, QuotaObservation},
    config::{AgentConfig, PermissionMode},
    types::{ExecutionCandidate, Usage},
};
use agent_client_protocol::schema::{ProtocolVersion, v1::*};
use agent_client_protocol::{
    AcpAgent, AcpAgentConfig, Agent, ConnectionTo, JsonRpcRequest, JsonRpcResponse, LineDirection,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{IsTerminal, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinHandle};

mod tool_calls;
mod v2;

use crate::harness::AcpVersion;
use agent_client_protocol::schema::v2 as protocol2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selector {
    pub id: String,
    pub current: String,
    pub values: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCapabilities {
    pub model: String,
    /// The name the agent shows for it (`Fable 5.2`): Claude advertises its newest models
    /// only under an alias (`fable`), and this is where the alias's version is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the agent says the model is for, in its own words (`For your toughest challenges`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub reasoning: Option<Selector>,
    pub modes: Option<Selector>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub session_id: String,
    pub models: Vec<ModelCapabilities>,
    pub load_session: bool,
    /// The agent accepts images in prompts.
    pub image: bool,
    /// The agent accepts embedded file contents in prompts.
    pub embedded: bool,
    pub model_selector: Option<Selector>,
    pub legacy_models: bool,
    /// MCP transports beyond stdio, which every agent must take.
    #[serde(default)]
    pub mcp: crate::mcp::Support,
    /// What the agent says it can do beyond the protocol's own fields, from
    /// `_meta["orochi.dev/capabilities"]` on `initialize`. ACP has nowhere else to put it:
    /// browsing, web access and image generation are not in the schema at all, and an agent
    /// that does not fill this in is not thereby an agent that cannot.
    #[serde(default)]
    pub declared: crate::types::Abilities,
}

/// The display name of each value of a select, groups flattened.
fn option_names(value: &Value, names: &mut std::collections::BTreeMap<String, (Value, Value)>) {
    for v in value.as_array().into_iter().flatten() {
        match v["value"].as_str() {
            Some(value) => {
                names.insert(
                    value.to_owned(),
                    (v["name"].clone(), v["description"].clone()),
                );
            }
            None => option_names(&v["options"], names),
        }
    }
}

/// Flatten ACP select groups without losing opaque IDs.
pub fn option_values(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|v| {
            if let Some(value) = v["value"].as_str() {
                vec![value.to_owned()]
            } else {
                option_values(&v["options"])
            }
        })
        .collect()
}
pub fn selector(state: &Value, category: &str) -> Option<Selector> {
    state["configOptions"]
        .as_array()?
        .iter()
        .find_map(|option| {
            let id = option["configId"]
                .as_str()
                .or_else(|| option["id"].as_str())?;
            let matches = option["category"].as_str() == Some(category)
                || id == category
                || (category == "thought_level"
                    && matches!(
                        id,
                        "reasoning" | "reasoning_effort" | "thinking_level" | "effort"
                    ));
            if !matches || option["type"].as_str() != Some("select") {
                return None;
            }
            let current = option["currentValue"].as_str()?.to_owned();
            let mut values = option_values(&option["options"]);
            if !values.contains(&current) {
                values.push(current.clone());
            }
            Some(Selector {
                id: id.to_owned(),
                current,
                values,
            })
        })
}

/// The foreground ACP exchange is sequential. Steering requests can run in
/// parallel, and their responses must never determine the fate of a prompt.
/// Ignore outgoing parameters, including prompts, tools and attachments.
#[derive(Deserialize)]
struct RequestHeader<'a> {
    id: Value,
    method: &'a str,
}

#[derive(Default)]
struct Observation {
    request_id: Value,
    v2_turn: Option<v2::Turn>,
    session: Value,
    // Keep the original method tags for sign-in. The SDK falls back to
    // untagged Agent for unknown method types and can skip malformed fields.
    auth_methods: Value,
    // The pinned schema predates agentCapabilities.auth.status.
    login_status: bool,
    last_error: Value,
    /// The end of what the agent said for the prompt in hand: a provider sometimes says when a
    /// limit lifts in its reply rather than in the error.
    reply: String,
    usage: Usage,
    quota: Option<QuotaObservation>,
    stream: bool,
    denied: bool,
    /// `usage_update` notifications seen since the turn began.
    requests: u32,
    /// When the agent last said or did anything in this session, and how many of its
    /// permission questions are waiting for an answer: a turn told to keep going is stopped
    /// for going quiet, never for waiting on the person.
    heard: Option<std::time::Instant>,
    waiting: u32,
    /// Tool calls the agent began and has not ended. One of them may be a build, or an agent
    /// of the agent's own that reports nothing until it is done, so a turn is not quiet while
    /// any is open: the harness has its own limit on a tool, and the whole budget is the last.
    calls: tool_calls::Calls,
}

/// Both protocol versions share this envelope. The contents of an update
/// (including a v2 completion error) must survive changes to the SDK schema.
#[derive(Debug, Clone, Serialize, Deserialize, agent_client_protocol::JsonRpcNotification)]
#[notification(method = "session/update")]
#[serde(rename_all = "camelCase")]
struct WireUpdate {
    session_id: String,
    update: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "session/request_permission", response = RequestPermissionResponse)]
#[serde(transparent)]
struct WirePermission(Value);

impl Observation {
    fn update(
        &mut self,
        update: &Value,
        events: &Option<EventSink>,
        provider: crate::types::Provider,
    ) {
        self.heard = Some(std::time::Instant::now());
        if self.stream
            && let ("tool_call" | "tool_call_update", Some(id)) = (
                update["sessionUpdate"].as_str().unwrap_or_default(),
                update["toolCallId"].as_str(),
            )
        {
            self.calls.observe(
                id,
                update["sessionUpdate"] == "tool_call",
                update["status"].as_str(),
            );
        }
        if update["sessionUpdate"] == "config_option_update" {
            self.session["configOptions"] = update["configOptions"].clone();
        }
        if self.stream
            && let Some(events) = events
            && let Some(progress) = progress(update)
        {
            let _ = events.send(ExecutionEvent::Progress(progress));
        }
        if self.stream
            && update["sessionUpdate"] == "agent_message_chunk"
            && let Some(text) = update["content"]["text"].as_str()
        {
            self.reply.push_str(text);
            if self.reply.len() > 4000 {
                let cut = self.reply.len() - 4000;
                let cut = (cut..self.reply.len())
                    .find(|i| self.reply.is_char_boundary(*i))
                    .unwrap_or(cut);
                self.reply.drain(..cut);
            }
            if let Some(events) = events {
                let _ = events.send(ExecutionEvent::Text(
                    text.to_owned(),
                    update["messageId"].as_str().map(str::to_owned),
                ));
            } else {
                print!("{}", text.replace('\u{1b}', "\\x1b"));
                let _ = std::io::stdout().flush();
            }
        }
        if update["sessionUpdate"] == "usage_update" && self.stream {
            self.requests = self.requests.saturating_add(1);
        }
        if let Some(usage) = ProviderAdapter(provider).get_usage(update) {
            self.usage = usage;
        }
        if let Some(quota) = ProviderAdapter(provider).get_quota(update) {
            self.quota = Some(quota);
        }
    }
}

struct Lifecycle(Option<JoinHandle<()>>);
impl Drop for Lifecycle {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "session/set_model", response = RawResponse)]
#[serde(rename_all = "camelCase")]
struct LegacySetModel {
    session_id: String,
    model_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
#[serde(transparent)]
struct RawResponse(Value);

/// ACP v1 optional sign-in check. Only the state matters. Account details
/// are private and must not be used as profile IDs or logged.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "auth/status", response = LoginStatus)]
struct CheckLogin {}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
struct LoginStatus {
    state: String,
}

/// An agent's question for the person (`elicitation/create`): Claude Code's AskUserQuestion,
/// Codex's own, and any MCP server's. Read as plain JSON, because the question must be asked
/// whatever fields a newer adapter adds to it.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "elicitation/create", response = RawResponse)]
#[serde(transparent)]
struct Elicitation(Value);

/// One thing an agent asked, with the answers it offered.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// The form field the answer is returned under.
    pub key: String,
    pub text: String,
    /// The value to answer with, how it reads, and what the agent said of it.
    pub choices: Vec<(Value, String, Option<String>)>,
    /// The field takes a list; one choice is returned as a list of one.
    pub multi: bool,
}

/// The most choices one question may offer; a longer list is not a question to pick from.
const QUESTION_CHOICES: usize = 9;

/// The questions in an elicitation that can be asked as a choice. `None` where the form cannot
/// be answered that way — a URL to visit, a required field of free text, nothing to choose —
/// and it is then declined, which an agent reads as "the person skipped it" and asks in its
/// reply instead. The optional free-text field that accompanies each question ("Other") is
/// left out: declining is how a person answers in their own words.
pub fn questions(request: &Value) -> Option<Vec<Question>> {
    if request["mode"].as_str().is_some_and(|mode| mode != "form") {
        return None;
    }
    let schema = &request["requestedSchema"];
    let properties = schema["properties"].as_object()?;
    let required: Vec<&str> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let message = request["message"].as_str().unwrap_or_default();
    let listed = |options: &Value| -> Vec<(Value, String, Option<String>)> {
        options
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|option| {
                let value = option.get("const").unwrap_or(option);
                let label = option["title"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| value.as_str().map(str::to_owned))
                    .or_else(|| {
                        (value.is_number() || value.is_boolean()).then(|| value.to_string())
                    })?;
                Some((
                    value.clone(),
                    label,
                    option["description"].as_str().map(str::to_owned),
                ))
            })
            .collect()
    };
    let mut asked = Vec::new();
    for (key, property) in properties {
        if property["_meta"]["_askUserQuestionCustomAnswer"].is_object() {
            continue;
        }
        let items = &property["items"];
        let (choices, multi) = if property["type"] == "array" {
            let of = ["anyOf", "oneOf", "enum"]
                .iter()
                .map(|k| listed(&items[*k]))
                .find(|c| !c.is_empty())
                .unwrap_or_default();
            (of, true)
        } else if property["type"] == "boolean" {
            (
                vec![
                    (Value::Bool(true), "Yes".to_owned(), None),
                    (Value::Bool(false), "No".to_owned(), None),
                ],
                false,
            )
        } else {
            let of = ["oneOf", "anyOf", "enum"]
                .iter()
                .map(|k| listed(&property[*k]))
                .find(|c| !c.is_empty())
                .unwrap_or_default();
            (of, false)
        };
        if choices.is_empty() || choices.len() > QUESTION_CHOICES {
            if required.contains(&key.as_str()) {
                return None;
            }
            continue;
        }
        let text = property["description"]
            .as_str()
            .or((properties.len() <= 2)
                .then_some(message)
                .filter(|m| !m.is_empty()))
            .or(property["title"].as_str())
            .unwrap_or(message);
        asked.push(Question {
            key: key.clone(),
            text: text.to_owned(),
            choices,
            multi,
        });
    }
    (!asked.is_empty()).then_some(asked)
}

/// A question in the shape every client already draws and answers: a permission request whose
/// options are the answers. Their kind is `answer`, never `allow_once`, so nothing that
/// approves a tool call by policy — approval `auto`, a routine, a helper's trusted seat — can
/// answer a question for the person; with nobody to ask it is declined.
pub fn question_request(session: &Value, call: Option<&str>, question: &Question) -> Value {
    let detail: Vec<String> = question
        .choices
        .iter()
        .filter_map(|(_, label, said)| Some(format!("{label} — {}", said.as_deref()?)))
        .collect();
    json!({
        "sessionId": session,
        "toolCall": {
            "toolCallId": call.unwrap_or("question"),
            "title": question.text,
            "kind": "other",
        },
        "options": question.choices.iter().enumerate().map(|(index, (_, label, _))| json!({
            "optionId": format!("answer:{index}"), "name": label, "kind": "answer",
        })).collect::<Vec<_>>(),
        "orochi": {"question": true, "detail": detail.join("\n")},
    })
}

/// A question for a client that is asked through `session/request_permission` (an editor
/// talking to `orochi serve`): its answers become options that client will show and accept.
/// Only for the wire to that client — inside Orochi a question's options stay `answer`.
pub fn question_for_editor(request: &mut Value) {
    if request["orochi"]["question"] != true {
        return;
    }
    for option in request["options"].as_array_mut().into_iter().flatten() {
        option["kind"] = "allow_once".into();
    }
    let detail = request["orochi"]["detail"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    if !detail.is_empty() {
        request["toolCall"]["content"] =
            json!([{"type": "content", "content": {"type": "text", "text": detail}}]);
    }
}

/// The answers a question offers, as (option id, label), when `request` is one.
pub fn question_choices(request: &Value) -> Option<Vec<(String, String)>> {
    (request["orochi"]["question"] == true).then(|| {
        request["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                Some((
                    o["optionId"].as_str()?.to_owned(),
                    o["name"].as_str()?.to_owned(),
                ))
            })
            .collect()
    })
}

pub enum ExecutionEvent {
    /// A chunk of the agent's reply, and the `messageId` the chunk belongs to when the agent
    /// sends one — what tells two interleaved messages apart in a stored timeline. Without
    /// one, a reader treats a contiguous run of chunks as one message.
    Text(String, Option<String>),
    Permission(Value, oneshot::Sender<Option<String>>),
    /// The prompt turn ended; no further text follows for it.
    Finished,
    /// Presentation-only progress; consumers may ignore it.
    Progress(Progress),
}

#[derive(Debug, Clone)]
pub enum Progress {
    /// A message handed to the agent in the turn it is in (`_session/steering`): the
    /// person's (`offer` names which of theirs) or another agent's (`from`).
    Steered {
        offer: Option<u64>,
        from: Option<String>,
        text: String,
    },
    /// A chunk of the agent's reasoning text.
    Thinking(String),
    /// A picture or sound the agent put in its reply.
    Media(crate::media::MediaRef),
    /// A file the agent linked to (`resource_link`): a name, kept only if it lies where an
    /// agent's words may point.
    Named(String),
    /// A tool call started or changed. Fields absent from an update stay `None`/empty.
    /// Boxed: it is by far the largest thing a progress event carries, and every other
    /// variant would otherwise pay for it.
    Tool(Box<ToolUpdate>),
    /// Plan entries as (status, content).
    Plan(Vec<(String, String)>),
    Route {
        agent: String,
        provider: crate::types::Provider,
        model: String,
        reasoning: Option<String>,
        resumed: bool,
    },
    Unavailable {
        agent: String,
        error: String,
    },
    /// Something worth one muted line in the transcript, such as a model left alone because
    /// its account is nearly spent.
    Note(String),
    Checking,
    Attempt {
        outcome: crate::types::Outcome,
        checks: Vec<crate::types::CheckResult>,
        /// Whether a check was owed: work was done that could be checked. A turn that changed
        /// nothing, and a seat that may change nothing, owe none, so an empty list there is
        /// not "unverified" but "nothing to verify".
        owed: bool,
        error: Option<String>,
        usage: Usage,
        /// The tail of each failed check's output, by check name. It exists for the one place
        /// check output is kept — the conversation store — and never reaches telemetry.
        output: std::collections::BTreeMap<String, String>,
    },
    /// The agent's own session mode changed (`current_mode_update`), by its doing or ours.
    Mode(String),
    /// `usage_update`: how much of the model's context this session is holding.
    Context {
        used: u64,
        size: Option<u64>,
    },
    /// `available_commands_update`: the agent's own slash commands, as (name, description).
    Commands(Vec<(String, String)>),
    /// `session_info_update`: a title the agent offers for the conversation. Orochi never
    /// asks for one, so this is a title that costs nothing.
    Info(String),
    /// A member of a team this run seated took a session (`ended: false`, with its route) or
    /// gave it back. One channel carries a whole collaboration, so the member is named; it
    /// is for whoever lists the seats, and the store already has the seat as a row.
    Member {
        name: String,
        agent: Option<String>,
        model: Option<String>,
        ended: bool,
    },
    /// An update kind this version does not know, kept as received so that a conversation
    /// recorded today still renders when the protocol grows a kind tomorrow.
    Other(Value),
}

#[derive(Debug, Clone, Default)]
pub struct ToolUpdate {
    pub id: String,
    pub title: Option<String>,
    pub status: Option<String>,
    /// What the tool acts on: `$ command`, a path, a pattern or a URL.
    pub detail: Option<String>,
    /// Text output lines.
    pub output: Option<String>,
    pub diffs: Vec<FileDiff>,
    /// ACP's own classification: read, edit, delete, move, search, execute, think, fetch,
    /// switch_mode, other. It is what a permission decision already turns on, and what lets a
    /// stored timeline group a turn's work without re-reading the title.
    pub kind: Option<String>,
    /// Files the call touched, as (path, line).
    pub locations: Vec<(String, Option<u64>)>,
    /// The call's arguments and result as the agent sent them, for a detail pane. Bounded
    /// where they are stored, not here.
    pub raw_input: Option<Value>,
    pub raw_output: Option<Value>,
    /// The call this one runs inside: a sub-agent's tool call names the `Task` that started
    /// the sub-agent. ACP has no field for it, so it is read from `_meta` where the harness's
    /// descriptor says it is (`[subagents]`); `codex-acp` says nothing of its sub-agents.
    pub parent: Option<String>,
    /// The tool's own name where the adapter gives it, read the same way.
    pub tool_name: Option<String>,
    /// The call starts an agent of the harness's own (Claude Code's `Task`), by the harness's
    /// descriptor: it is listed as one from the moment it starts.
    pub subagent: bool,
    /// Images and audio the call returned as content blocks (a screenshot, a generated
    /// picture). Kept by the recorder (`media.rs`); never part of `output`.
    pub media: Vec<crate::media::MediaRef>,
}

#[derive(Debug, Clone)]
pub struct FileDiff {
    pub path: String,
    pub old: Option<String>,
    pub new: String,
}

fn tool_detail(update: &Value) -> Option<String> {
    let input = &update["rawInput"];
    let command = match &input["command"] {
        Value::String(command) => Some(command.clone()),
        Value::Array(parts) => {
            let parts: Vec<_> = parts.iter().filter_map(Value::as_str).collect();
            // Shell wrappers add nothing a reader needs.
            Some(match parts.as_slice() {
                [shell, flag, script] if flag.starts_with('-') && shell.ends_with("sh") => {
                    (*script).to_owned()
                }
                _ => parts.join(" "),
            })
        }
        _ => None,
    };
    command.map(|c| format!("$ {c}")).or_else(|| {
        [
            "file_path",
            "path",
            "notebook_path",
            "url",
            "pattern",
            "query",
        ]
        .iter()
        .find_map(|key| input[key].as_str().map(str::to_owned))
    })
}

pub fn tool_update(update: &Value) -> Option<ToolUpdate> {
    let text = |key: &str| update[key].as_str().map(str::to_owned);
    let nested = crate::harness::known().nested(&update["_meta"]);
    let mut tool = ToolUpdate {
        id: text("toolCallId")?,
        title: text("title"),
        status: text("status"),
        detail: tool_detail(update),
        kind: text("kind"),
        locations: update["locations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| Some((l["path"].as_str()?.to_owned(), l["line"].as_u64())))
            .collect(),
        raw_input: update.get("rawInput").filter(|v| !v.is_null()).cloned(),
        raw_output: update.get("rawOutput").filter(|v| !v.is_null()).cloned(),
        parent: nested.parent,
        tool_name: nested.tool_name,
        subagent: nested.starts_agent,
        ..Default::default()
    };
    let mut lines = Vec::new();
    for item in update["content"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("content") => {
                if let Some(text) = item["content"]["text"].as_str() {
                    lines.push(text);
                } else if let Some(media) = crate::media::from_block(&item["content"], "result") {
                    tool.media.push(media);
                } else if let Some(uri) = crate::media::link_of(&item["content"]) {
                    // A link to a file is a name like any other: the recorder looks at what it
                    // points to, inside the places an agent's words may point.
                    lines.push(uri);
                }
            }
            Some("diff") => {
                if let (Some(path), Some(new)) = (item["path"].as_str(), item["newText"].as_str()) {
                    tool.diffs.push(FileDiff {
                        path: path.into(),
                        old: item["oldText"].as_str().map(str::to_owned),
                        new: new.into(),
                    });
                }
            }
            _ => {}
        }
    }
    // codex-acp gives an MCP tool's result only as `rawOutput` (`{"result": CallToolResult}`)
    // and no `content` at all, so neither a screenshot a tool returned nor the words of its
    // result (the path `share_file` answers with) reached anything that reads a call's
    // content. The blocks are the same shape as ACP's, so they are read here, once, as if
    // the adapter had passed them on.
    if let Some(raw) = &tool.raw_output {
        let (had_media, had_words) = (!tool.media.is_empty(), !lines.is_empty());
        let blocks = [&raw["result"]["content"], &raw["content"], raw];
        for block in blocks.into_iter().filter_map(Value::as_array).flatten() {
            if !had_media && let Some(media) = crate::media::from_block(block, "result") {
                tool.media.push(media);
            } else if !had_words
                && block["type"] == "text"
                && let Some(text) = block["text"].as_str()
            {
                lines.push(text);
            }
        }
    }
    tool.output = (!lines.is_empty()).then(|| lines.join("\n"));
    Some(tool)
}

/// An MCP server an agent could not start, as codex-acp forwards it: a failed "tool call"
/// titled `mcp__<server>__startup`. The server's name and why, the adapter's label removed.
pub fn server_trouble(update: &Value) -> Option<(String, String)> {
    let server = update["title"]
        .as_str()?
        .strip_prefix("mcp__")?
        .strip_suffix("__startup")?;
    if update["status"].as_str().is_some_and(|s| s != "failed") {
        return None;
    }
    let said = update["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|item| item["content"]["text"].as_str())
        .unwrap_or("no reason given");
    let said = said
        .rsplit_once("forwarded startup error]")
        .map_or(said, |(_, rest)| rest)
        .trim();
    let prefix = format!("MCP server `{server}` failed to start:");
    let said = said.strip_prefix(&prefix).unwrap_or(said).trim();
    let why: String = said.chars().take(300).collect();
    Some((server.to_owned(), why))
}

fn progress(update: &Value) -> Option<Progress> {
    match update["sessionUpdate"].as_str()? {
        "agent_thought_chunk" => Some(Progress::Thinking(
            update["content"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )),
        "tool_call" | "tool_call_update" => {
            // A server that did not start is not a tool call that failed: codex-acp reports
            // each as one, on every turn, and five such rows a turn buried in the trace was
            // how a person was (not) told their servers were missing. Said once, in words.
            if let Some((server, why)) = server_trouble(update) {
                static SAID: std::sync::Mutex<std::collections::BTreeSet<String>> =
                    std::sync::Mutex::new(std::collections::BTreeSet::new());
                let note = format!("MCP server `{server}` did not start for this agent: {why}");
                return SAID
                    .lock()
                    .expect("said servers")
                    .insert(note.clone())
                    .then_some(Progress::Note(note));
            }
            tool_update(update).map(|t| Progress::Tool(Box::new(t)))
        }
        "plan" => Some(Progress::Plan(
            update["entries"]
                .as_array()?
                .iter()
                .filter_map(|e| Some((e["status"].as_str()?.into(), e["content"].as_str()?.into())))
                .collect(),
        )),
        "current_mode_update" => Some(Progress::Mode(update["currentModeId"].as_str()?.into())),
        "usage_update" => Some(Progress::Context {
            used: update["used"].as_u64()?,
            size: update["size"].as_u64(),
        }),
        "available_commands_update" => Some(Progress::Commands(
            update["availableCommands"]
                .as_array()?
                .iter()
                .filter_map(|c| {
                    Some((
                        c["name"].as_str()?.to_owned(),
                        c["description"].as_str().unwrap_or_default().to_owned(),
                    ))
                })
                .collect(),
        )),
        "session_info_update" => Some(Progress::Info(update["title"].as_str()?.into())),
        // Chunks and `config_option_update` are handled by the caller, which has the state
        // they change; anything else is kept verbatim rather than dropped.
        "agent_message_chunk" => crate::media::from_block(&update["content"], "reply")
            .map(Progress::Media)
            .or_else(|| {
                crate::media::link_of(&update["content"]).map(|uri| Progress::Named(uri.to_owned()))
            }),
        "user_message_chunk" | "config_option_update" => None,
        _ => Some(Progress::Other(update.clone())),
    }
}

pub type EventSink = tokio::sync::mpsc::UnboundedSender<ExecutionEvent>;

/// Messages for a turn that is already running. ACP has no request for one, but the adapters
/// share an extension, `_session/steering`, advertised as `_meta.steering.supported` on
/// `initialize` (read 2026-12-18 in claude-agent-acp 0.77.0 and codex-acp 1.10.0): the agent
/// takes the message into the turn in hand at a point of its own choosing. Orochi hands over
/// what the person sends meanwhile and what other agents send it, and decides nothing more.
#[derive(Default)]
pub struct Steering {
    offered: Mutex<(u64, std::collections::VecDeque<(u64, String)>)>,
    // Acknowledged user updates have left the queue. Retain them only for
    // this turn so that a replacement also receives the latest instructions.
    accepted: Mutex<String>,
    arrived: tokio::sync::Notify,
}
impl Steering {
    /// Offers a message to the running turn. It is taken only by an agent that steers; the
    /// caller keeps its own copy until `Progress::Steered` names this offer.
    pub fn offer(&self, text: &str) -> u64 {
        let mut offered = self.offered.lock().expect("steering mutex");
        offered.0 += 1;
        let id = offered.0;
        offered.1.push_back((id, text.to_owned()));
        drop(offered);
        self.arrived.notify_one();
        id
    }
    /// Takes back every offer not yet handed over.
    pub fn withdraw(&self) {
        self.offered.lock().expect("steering mutex").1.clear();
    }
    fn accept(&self, text: &str) {
        let mut updates = self.accepted.lock().expect("steering mutex");
        if !updates.is_empty() {
            updates.push('\n');
        }
        updates.push_str(text);
        if updates.len() > 16_384 {
            let start = updates.ceil_char_boundary(updates.len() - 16_384);
            *updates = updates[start..].to_owned();
        }
    }
    pub(crate) fn accepted(&self) -> String {
        self.accepted.lock().expect("steering mutex").clone()
    }
    async fn next(&self) -> (u64, String) {
        loop {
            if let Some(next) = self.offered.lock().expect("steering mutex").1.pop_front() {
                return next;
            }
            self.arrived.notified().await;
        }
    }
}
const STEER_METHOD: &str = "_session/steering";
/// How often a working agent's mail is looked for, and how long after one delivery before the
/// next: each delivery interrupts what it was generating, so a talkative peer is heard in
/// batches, while a single message arrives within a few seconds.
const MAIL_LOOK: Duration = Duration::from_secs(3);
const MAIL_EVERY: Duration = Duration::from_secs(20);
const STEER_TIMEOUT: Duration = Duration::from_secs(60);
const STEER_TRIES: u32 = 4;
const STEER_SETTLE: Duration = Duration::from_secs(5);
const STEER_AGAIN: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub(crate) struct ResumeSession<'a> {
    pub id: &'a str,
    pub servers: &'a [crate::config::McpServerConfig],
    pub meta: Option<&'a Meta>,
}

/// What an agent's models offered when they were last enumerated, and the list it advertised
/// then. While it advertises the same list, what each model offers is read from here rather
/// than by switching a session through every model to look (Claude Code: thirteen models,
/// 27 s of a 30 s budget, measured 2026-12-19), which is also what lets a session under way
/// be given another model without that wait on every message.
#[derive(Clone, Copy, Default)]
pub(crate) struct Seen<'a> {
    pub models: &'a [ModelCapabilities],
    pub offered: &'a [String],
    pub identity: &'a str,
    /// A scheduled run needs the selectors of roster members only. Explicit discovery
    /// still visits every model and an explicit --model always wins.
    pub roster_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Execution,
    Isolated,
    Login,
    Registration,
}

pub struct Client {
    events: Option<EventSink>,
    /// This session's mailbox identity; agents in one process are separate peers.
    peer: Option<crate::mailbox::SessionPeer>,
    /// The MCP servers this session is given beyond the mailbox, and the ones this agent
    /// turned out not to take, as (name, reason). Both are settled once, from the capabilities
    /// it advertised.
    mcp: Vec<McpServer>,
    mcp_skipped: Vec<(String, String)>,
    pub config: AgentConfig,
    discovery_model: Option<String>,
    roster_only: bool,
    /// Roster exclusions are still shown, unlike models the adapter failed to select.
    pub(crate) unprobed: std::collections::BTreeMap<String, crate::discovery::Shown>,
    /// See `Seen`.
    seen: Vec<ModelCapabilities>,
    seen_offered: Vec<String>,
    /// The models the agent advertised this time, switched to or not.
    pub(crate) offered: Vec<String>,
    /// The models were read from what was remembered, not asked of the agent this time.
    pub(crate) from_memory: bool,
    connection: ConnectionTo<Agent>,
    observations: Arc<Mutex<Observation>>,
    lifecycle: Lifecycle,
    shutdown: Option<oneshot::Sender<()>>,
    pub capabilities: Capabilities,
    /// What the agent answered `initialize` with, as it sent it: the part of an agent that a
    /// conformance check reads and nothing else needs whole.
    pub advertised: Value,
    loaded: bool,
    timeout: Duration,
    /// Set for a turn that keeps going (the persistent level): the prompt is stopped once the
    /// agent has been quiet this long, and its own timeout is then the whole budget.
    pub quiet: Option<Duration>,
    /// What the person sends while the turn runs, where the caller has a way to send it.
    pub steering: Option<Arc<Steering>>,
    /// Sent as `_meta` on `session/new`: what an isolated session is for, in the words its
    /// adapter reads (`discovery::lean`). An agent that does not know the keys ignores them,
    /// as ACP requires of `_meta`.
    session_meta: Option<Meta>,
    #[cfg_attr(not(unix), allow(dead_code))]
    lease: Option<std::path::PathBuf>,
    /// Where this session works, and whether it may only look: what the browser tools it is
    /// offered are told.
    browser: Option<(bool, std::path::PathBuf)>,
}
impl Drop for Client {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        // SDK's AcpAgent guard kills the entire process group when the task drops.
        if let Some(task) = &self.lifecycle.0 {
            task.abort();
        }
        self.release();
    }
}

impl Client {
    pub async fn start(
        config: AgentConfig,
        root: &Path,
        permission: PermissionMode,
        timeout: Duration,
    ) -> Result<Self, AgentError> {
        Self::start_with_events(config, root, permission, timeout, None).await
    }
    pub async fn start_with_events(
        config: AgentConfig,
        root: &Path,
        permission: PermissionMode,
        timeout: Duration,
        events: Option<EventSink>,
    ) -> Result<Self, AgentError> {
        Self::start_with_model(config, root, permission, timeout, events, None).await
    }
    pub async fn start_with_model(
        config: AgentConfig,
        root: &Path,
        permission: PermissionMode,
        timeout: Duration,
        events: Option<EventSink>,
        model: Option<&str>,
    ) -> Result<Self, AgentError> {
        Self::start_named(
            config,
            root,
            permission,
            timeout,
            events,
            model,
            None,
            false,
            vec![],
        )
        .await
    }
    /// `peer` names this session in the mailbox (a collaboration role, say); a `read_only`
    /// session is refused the tools that would change the workspace; `mcp` is what the user
    /// configured this run to give it beyond the mailbox.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_named(
        config: AgentConfig,
        root: &Path,
        permission: PermissionMode,
        timeout: Duration,
        events: Option<EventSink>,
        model: Option<&str>,
        peer: Option<&str>,
        read_only: bool,
        mcp: Vec<crate::config::McpServerConfig>,
    ) -> Result<Self, AgentError> {
        Self::start_named_with_resume(
            config,
            root,
            permission,
            timeout,
            events,
            model,
            peer,
            read_only,
            mcp,
            None,
            Seen::default(),
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_named_with_resume(
        config: AgentConfig,
        root: &Path,
        permission: PermissionMode,
        timeout: Duration,
        events: Option<EventSink>,
        model: Option<&str>,
        peer: Option<&str>,
        read_only: bool,
        mcp: Vec<crate::config::McpServerConfig>,
        resume: Option<ResumeSession<'_>>,
        seen: Seen<'_>,
    ) -> Result<Self, AgentError> {
        Self::start_inner(
            config,
            root,
            permission,
            timeout,
            events,
            model,
            Purpose::Execution,
            peer,
            read_only,
            mcp,
            None,
            resume,
            seen,
        )
        .await
    }
    /// Start without Orochi's coordination tools (routing advisers). `meta` goes on
    /// `session/new` as `_meta`, which is where an adapter reads what the session is for.
    pub async fn start_isolated(
        config: AgentConfig,
        root: &Path,
        timeout: Duration,
        events: Option<EventSink>,
        model: Option<&str>,
        meta: Option<Meta>,
    ) -> Result<Self, AgentError> {
        Self::start_inner(
            config,
            root,
            PermissionMode::Deny,
            timeout,
            events,
            model,
            Purpose::Isolated,
            None,
            false,
            vec![],
            meta,
            None,
            Seen::default(),
        )
        .await
    }
    /// Like `start_isolated`, but a read-only seat: searching and fetching are allowed, writing
    /// is refused, and a command is asked about through `events` — which an adviser answers
    /// with no — so the session can read the web and nothing else.
    pub async fn start_researcher(
        config: AgentConfig,
        root: &Path,
        timeout: Duration,
        events: Option<EventSink>,
        model: Option<&str>,
    ) -> Result<Self, AgentError> {
        Self::start_inner(
            config,
            root,
            PermissionMode::Ask,
            timeout,
            events,
            model,
            Purpose::Isolated,
            None,
            true,
            vec![],
            None,
            None,
            Seen::default(),
        )
        .await
    }
    /// A session for looking at the agent itself (`harness::check`): isolated as an adviser's
    /// is, in a folder of its own, every permission refused. `resume` loads an earlier session
    /// of the same kind, which is how `session/load` is measured rather than believed.
    pub(crate) async fn start_probe(
        config: AgentConfig,
        root: &Path,
        timeout: Duration,
        events: Option<EventSink>,
        resume: Option<&str>,
    ) -> Result<Self, AgentError> {
        Self::start_inner(
            config,
            root,
            PermissionMode::Deny,
            timeout,
            events,
            None,
            Purpose::Isolated,
            None,
            false,
            vec![],
            None,
            resume.map(|id| ResumeSession {
                id,
                servers: &[],
                meta: None,
            }),
            Seen::default(),
        )
        .await
    }
    /// /login negotiates authentication with the configured program only.
    /// There is no session, model probe, mailbox, MCP server, prompt or tool prompt.
    pub(crate) async fn for_login(
        config: AgentConfig,
        root: &Path,
        timeout: Duration,
    ) -> Result<Self, AgentError> {
        Self::start_inner(
            config,
            root,
            PermissionMode::Deny,
            timeout,
            None,
            None,
            Purpose::Login,
            None,
            true,
            vec![],
            None,
            None,
            Seen::default(),
        )
        .await
    }
    /// A user-requested local registration must pass initialize before an
    /// authentication error from session/new can count as evidence of ACP.
    pub(crate) async fn for_registration(
        config: AgentConfig,
        root: &Path,
        timeout: Duration,
    ) -> Result<Self, AgentError> {
        Self::start_inner(
            config,
            root,
            PermissionMode::Deny,
            timeout,
            None,
            None,
            Purpose::Registration,
            None,
            true,
            vec![],
            None,
            None,
            Seen::default(),
        )
        .await
    }

    async fn sign_in(&self, request: AuthenticateRequest) -> Result<(), AgentError> {
        if self.config.acp_version.is_v1() {
            self.request(request).await?;
        } else {
            self.request(protocol2::LoginAuthRequest::try_from(request).map_err(v2::conversion)?)
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn authenticate(&mut self, id: AuthMethodId) -> Result<(), AgentError> {
        self.timeout = Duration::from_secs(600);
        self.sign_in(AuthenticateRequest::new(id)).await
    }

    /// Advisory and foreground-only. Never add a status round trip to routing.
    /// An unavailable, future or indeterminate response does not imply logout.
    pub(crate) async fn login_status(&self) -> Option<bool> {
        if !self
            .observations
            .lock()
            .expect("observation mutex")
            .login_status
        {
            return None;
        }
        let response = tokio::time::timeout(Duration::from_secs(5), self.request(CheckLogin {}))
            .await
            .ok()?
            .ok()?;
        match response.state.as_str() {
            "authenticated" | "not_required" => Some(true),
            "unauthenticated" => Some(false),
            _ => None,
        }
    }

    /// Whether the session in hand is one that was loaded, not opened.
    pub fn resumed(&self) -> bool {
        self.loaded
    }
    /// A way to stop the turn in hand from outside the future that is waiting on it.
    pub fn canceller(&self) -> impl Fn() + Send + 'static {
        let (connection, session) = (
            self.connection.clone(),
            self.capabilities.session_id.clone(),
        );
        move || {
            let _ = connection.send_notification(CancelNotification::new(session.clone()));
        }
    }
    #[allow(clippy::too_many_arguments)]
    async fn start_inner(
        config: AgentConfig,
        root: &Path,
        permission: PermissionMode,
        timeout: Duration,
        events: Option<EventSink>,
        model: Option<&str>,
        purpose: Purpose,
        peer: Option<&str>,
        read_only: bool,
        mcp: Vec<crate::config::McpServerConfig>,
        session_meta: Option<Meta>,
        resume: Option<ResumeSession<'_>>,
        seen: Seen<'_>,
    ) -> Result<Self, AgentError> {
        if let Some(gate) = crate::harness::disabled_acp_gate(&config) {
            return Err(AgentError::new(
                ErrorKind::Unavailable,
                format!("Muse Code ACP is disabled by {gate}."),
            ));
        }
        let isolated = purpose != Purpose::Execution;
        let login = purpose == Purpose::Login;
        let version = config.acp_version;
        let observations = Arc::new(Mutex::new(Observation::default()));
        let debug_state = observations.clone();
        let provider = config.provider;
        let (command, args) = (config.command.clone(), config.args.clone());
        #[cfg(unix)]
        let (mut command, mut args) = (command, args);
        #[cfg(unix)]
        let lease = crate::process::wrap(&mut command, &mut args);
        #[cfg(not(unix))]
        let lease = None;
        let agent = AcpAgent::new(
            AcpAgentConfig::new(command)
                .args(args)
                .envs(crate::pane::quiet_hooks())
                .envs(config.env.clone())
                .envs(
                    isolated
                        .then(|| root.to_str())
                        .flatten()
                        .map(|root| (crate::process::LAUNCH_DIR.to_owned(), root.to_owned())),
                ),
        )
        .with_debug(move |line, direction| {
            if direction == LineDirection::Stdin {
                if let Ok(header) = serde_json::from_str::<RequestHeader<'_>>(line)
                    && header.method != STEER_METHOD
                    && !header.id.is_null()
                {
                    debug_state.lock().expect("observation mutex").request_id = header.id;
                }
                return;
            }
            if login && direction == LineDirection::Stderr {
                // An agent may print a device code or link here. Only the
                // owner's terminal sees it, never an activity or chat event.
                eprintln!(
                    "{}",
                    line.chars()
                        .filter(|c| !c.is_control())
                        .take(4096)
                        .collect::<String>()
                );
            }
            // Streaming notifications already have a typed listener below.
            if direction != LineDirection::Stdout
                || !(line.contains("\"result\"") || line.contains("\"error\""))
            {
                return;
            }
            let Ok(mut value) = serde_json::from_str::<Value>(line) else {
                return;
            };
            let mut state = debug_state.lock().expect("observation mutex");
            if state.request_id.is_null()
                || value["id"] != state.request_id
                || value.get("method").is_some()
            {
                return;
            }
            if login && value.pointer("/result/protocolVersion").is_some() {
                state.login_status = value
                    .pointer(match version {
                        AcpVersion::V1 => "/result/agentCapabilities/auth/status",
                        AcpVersion::V2 => "/result/capabilities/auth/status",
                    })
                    .is_some_and(Value::is_object);
            }
            if let Some(methods) = value.pointer_mut("/result/authMethods") {
                state.auth_methods = methods.take();
            }
            if let Some(error) = value.get("error") {
                state.last_error = error.clone();
            }
            if let Some(result) = value.get("result") {
                if result.get("sessionId").is_some() {
                    state.session = result.clone();
                } else {
                    for key in ["configOptions", "models"] {
                        if let Some(value) = result.get(key) {
                            state.session[key] = value.clone();
                        }
                    }
                }
                let adapter = ProviderAdapter(provider);
                if let Some(usage) = adapter.get_usage(result) {
                    state.usage = usage;
                }
                if let Some(quota) = adapter.get_quota(result) {
                    state.quota = Some(quota);
                }
            }
        });
        let notification_events = events.clone();
        let permission_events = events.clone();
        let notification_state = observations.clone();
        let permission_state = observations.clone();
        let question_events = events.clone();
        let asks = events.is_some() && !isolated;
        let question_state = observations.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let lifecycle = Lifecycle(Some(tokio::spawn(async move {
            let builder = match version {
                AcpVersion::V1 => agent_client_protocol::Client.builder(),
                AcpVersion::V2 => agent_client_protocol::Client.v2(),
            };
            let result = builder
                .on_receive_notification(
                    async move |notification: WireUpdate, _cx| {
                        let mut state = notification_state.lock().expect("observation mutex");
                        if state.session["sessionId"] != notification.session_id
                            || !notification.update.is_object()
                        {
                            return Ok(());
                        }
                        if version.is_v1() {
                            state.update(&notification.update, &notification_events, provider);
                        } else {
                            state.update_v2(notification.update, &notification_events, provider);
                        }
                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                )
                .on_receive_request(
                    async move |request: WirePermission, responder, _connection| {
                        let value = match version {
                            AcpVersion::V1 => {
                                serde_json::from_value::<RequestPermissionRequest>(request.0)
                                    .ok()
                                    .and_then(|request| serde_json::to_value(request).ok())
                            }
                            AcpVersion::V2 => v2::permission(request.0),
                        };
                        let Some(value) = value else {
                            permission_state.lock().expect("observation mutex").denied = true;
                            return responder.respond(RequestPermissionResponse::new(
                                RequestPermissionOutcome::Cancelled,
                            ));
                        };
                        let active = {
                            let mut state = permission_state.lock().expect("observation mutex");
                            state.waiting += 1;
                            state.stream && value["sessionId"] == state.session["sessionId"]
                        };
                        // A read-only session may look at anything and change nothing.
                        let writes = !matches!(
                            value["toolCall"]["kind"].as_str(),
                            Some("read" | "search" | "fetch" | "think") | None
                        );
                        // A command may write, so a read-only seat asks unless the approval mode
                        // is auto (the console's default): the user chose not to be asked.
                        // A request that does not say what it is (codex-acp names the call by
                        // id alone) is not taken for a read either: it is asked about.
                        let runs = matches!(
                            value["toolCall"]["kind"].as_str(),
                            Some("execute" | "other") | None
                        );
                        let decision = if active {
                            if read_only
                                && runs
                                && permission != PermissionMode::Allow
                                && !coordination_tool(&value)
                                && let Some(events) = &permission_events
                            {
                                let (tx, rx) = oneshot::channel();
                                let mut asked = value.clone();
                                asked["orochi"] = serde_json::json!({"readOnly": true});
                                let answer =
                                    if events.send(ExecutionEvent::Permission(asked, tx)).is_ok() {
                                        rx.await.ok().flatten()
                                    } else {
                                        None
                                    };
                                answer.or_else(|| reject_once_option(&value))
                            } else if read_only && writes && !runs && !coordination_tool(&value) {
                                // Said, not merely done: an agent told "no" explains itself in
                                // its own words, and a reader is left guessing who refused it
                                // and why. This seat cannot write, and that is Orochi's answer.
                                if let Some(events) = &permission_events {
                                    let what = value["toolCall"]["title"]
                                        .as_str()
                                        .unwrap_or("that")
                                        .to_owned();
                                    let _ = events.send(ExecutionEvent::Progress(Progress::Note(
                                        format!(
                                            "refused {what}: this seat is here to read and \
                                             comment, and may change nothing"
                                        ),
                                    )));
                                }
                                // Refuse the call, not the agent. Cancelling ends the turn, and
                                // a seat whose whole job is to talk was being sent away the
                                // first time it reached for a file — so nothing was ever said.
                                reject_once_option(&value)
                            } else if coordination_tool(&value) {
                                allow_once_option(&value)
                            } else if let Some(events) = &permission_events
                                && permission == PermissionMode::Ask
                                && (!read_only || writes)
                            {
                                let (tx, rx) = oneshot::channel();
                                if events
                                    .send(ExecutionEvent::Permission(value.clone(), tx))
                                    .is_ok()
                                {
                                    rx.await.ok().flatten()
                                } else {
                                    None
                                }
                            } else {
                                // Reading is what a read-only seat is for, so it is never asked
                                // about; its commands are (above) unless the mode is auto.
                                let mode =
                                    if read_only && !writes && permission == PermissionMode::Ask {
                                        PermissionMode::Allow
                                    } else {
                                        permission
                                    };
                                choose_permission(&value, mode).await
                            }
                        } else {
                            None
                        };
                        {
                            let mut state = permission_state.lock().expect("observation mutex");
                            state.waiting = state.waiting.saturating_sub(1);
                            state.heard = Some(std::time::Instant::now());
                        }
                        let outcome = if let Some(id) = decision {
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id))
                        } else {
                            permission_state.lock().expect("observation mutex").denied = true;
                            RequestPermissionOutcome::Cancelled
                        };
                        responder.respond(RequestPermissionResponse::new(outcome))
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .on_receive_request(
                    async move |request: Elicitation, responder, _connection| {
                        let request = request.0;
                        let active = {
                            let mut state = question_state.lock().expect("observation mutex");
                            state.waiting += 1;
                            state.stream && request["sessionId"] == state.session["sessionId"]
                        };
                        let mut content = serde_json::Map::new();
                        let mut answered = false;
                        if active
                            && let Some(events) = &question_events
                            && let Some(asked) = questions(&request)
                        {
                            answered = true;
                            for question in &asked {
                                let (tx, rx) = oneshot::channel();
                                let shown = question_request(
                                    &request["sessionId"],
                                    request["toolCallId"].as_str(),
                                    question,
                                );
                                let picked =
                                    if events.send(ExecutionEvent::Permission(shown, tx)).is_ok() {
                                        rx.await.ok().flatten()
                                    } else {
                                        None
                                    };
                                let value = picked
                                    .as_deref()
                                    .and_then(|id| {
                                        id.strip_prefix("answer:")?.parse::<usize>().ok()
                                    })
                                    .and_then(|index| question.choices.get(index))
                                    .map(|(value, ..)| value.clone());
                                // One question left unanswered leaves the form unanswered:
                                // half a form is not what the agent asked for.
                                let Some(value) = value else {
                                    answered = false;
                                    break;
                                };
                                content.insert(
                                    question.key.clone(),
                                    if question.multi {
                                        json!([value])
                                    } else {
                                        value
                                    },
                                );
                            }
                        }
                        {
                            let mut state = question_state.lock().expect("observation mutex");
                            state.waiting = state.waiting.saturating_sub(1);
                            state.heard = Some(std::time::Instant::now());
                        }
                        responder.respond(RawResponse(if answered {
                            json!({"action": "accept", "content": content})
                        } else {
                            json!({"action": "decline"})
                        }))
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .connect_with(agent, move |connection: ConnectionTo<Agent>| async move {
                    let _ = ready_tx.send(connection);
                    let _ = shutdown_rx.await;
                    Ok(())
                })
                .await;
            if let Err(error) = result {
                tracing::debug!(%error, "ACP connection ended");
            }
        })));
        let connection = match tokio::time::timeout(timeout, ready_rx).await {
            Ok(Ok(connection)) => connection,
            other => {
                if let Some(task) = lifecycle.0.as_ref() {
                    task.abort();
                }
                #[cfg(unix)]
                if let Some(lease) = &lease {
                    crate::process::release(lease);
                }
                // Which of the two it was, in words: `Ok(Err(RecvError(())))` reached the
                // person's screen as the reason four agents were unavailable.
                let why = match other {
                    Err(_) => format!("it did not answer within {} s", timeout.as_secs()),
                    _ => "its process ended before it answered".to_owned(),
                };
                return Err(AgentError::new(
                    ErrorKind::Unavailable,
                    format!("could not start {}: {why}", config.id),
                ));
            }
        };
        let mut client = Self {
            events,
            // Routing advisers get no tools beyond the agent's own.
            peer: (!isolated)
                .then(|| crate::mailbox::register_session_at(peer, root))
                .flatten(),
            mcp: vec![],
            mcp_skipped: vec![],
            discovery_model: model.map(str::to_owned),
            roster_only: seen.roster_only && model.is_none() && !config.models.is_empty(),
            unprobed: Default::default(),
            seen: Vec::new(),
            seen_offered: Vec::new(),
            offered: Vec::new(),
            from_memory: false,
            config,
            connection,
            observations,
            lifecycle,
            shutdown: Some(shutdown_tx),
            advertised: Value::Null,
            loaded: false,
            quiet: None,
            steering: None,
            capabilities: Capabilities {
                session_id: String::new(),
                models: vec![],
                load_session: false,
                image: false,
                embedded: false,
                model_selector: None,
                legacy_models: false,
                mcp: crate::mcp::Support::default(),
                declared: crate::types::Abilities::default(),
            },
            timeout,
            session_meta,
            lease,
            browser: (!isolated).then(|| (read_only, root.to_path_buf())),
        };
        let initialize = InitializeRequest::new(ProtocolVersion::V1)
            .client_info(Implementation::new("orochi", env!("CARGO_PKG_VERSION")))
            // Said only where a question has somewhere to go: an agent told its
            // client takes questions asks them as a form and not in its reply.
            .client_capabilities(if login {
                ClientCapabilities::new().auth(
                    AuthCapabilities::new().terminal(crate::login::safe_program(&client.config)),
                )
            } else if asks {
                ClientCapabilities::new().elicitation(
                    ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()),
                )
            } else {
                ClientCapabilities::new()
            });
        let mut advertised = if version.is_v1() {
            let initialized = client.request(initialize).await?;
            if initialized.protocol_version != ProtocolVersion::V1 {
                return Err(AgentError::new(
                    ErrorKind::Configuration,
                    "agent did not negotiate ACP v1",
                ));
            }
            serde_json::to_value(initialized).unwrap_or_default()
        } else {
            client.initialize_v2(initialize).await?
        };
        if login
            || advertised["authMethods"]
                .as_array()
                .is_some_and(|methods| !methods.is_empty())
        {
            let methods = client
                .observations
                .lock()
                .expect("observation mutex")
                .auth_methods
                .take();
            if methods.is_array() {
                advertised["authMethods"] = methods;
            }
        }
        if version == AcpVersion::V2 {
            v2::normalize_auth(&mut advertised);
        }
        client.advertised = advertised;
        if login {
            return Ok(client);
        }
        let advertised = &client.advertised;
        if purpose != Purpose::Registration
            && let Some(request) = crate::login::stored(&client.config, &advertised["authMethods"])
        {
            client.sign_in(request).await?;
        }
        if !seen.models.is_empty() && seen.identity == client.discovery_identity() {
            client.seen = seen.models.to_vec();
            client.seen_offered = seen.offered.to_vec();
        }
        let agent_capabilities = &advertised["agentCapabilities"];
        client.capabilities.load_session =
            agent_capabilities["loadSession"].as_bool().unwrap_or(false);
        let prompt = &agent_capabilities["promptCapabilities"];
        client.capabilities.image = prompt["image"].as_bool().unwrap_or(false);
        client.capabilities.embedded = prompt["embeddedContext"].as_bool().unwrap_or(false);
        // An agent's own word on what it can do, wherever it chose to put it: `initialize`
        // carries `_meta`, and so does `agentCapabilities` inside it.
        client.capabilities.declared = [
            advertised.pointer("/_meta/orochi.dev~1capabilities"),
            advertised.pointer("/agentCapabilities/_meta/orochi.dev~1capabilities"),
        ]
        .into_iter()
        .flatten()
        .find_map(|declared| serde_json::from_value(declared.clone()).ok())
        .unwrap_or_default();
        let advertised_mcp = &agent_capabilities["mcpCapabilities"];
        client.capabilities.mcp = crate::mcp::Support {
            stdio: version.is_v1() || advertised_mcp["stdio"] == true,
            http: advertised_mcp["http"].as_bool().unwrap_or(false),
            sse: advertised_mcp["sse"].as_bool().unwrap_or(false),
        };
        if purpose == Purpose::Registration {
            return Ok(client);
        }
        if !client.capabilities.mcp.stdio {
            // Our mailbox uses a stdio MCP server. Do not announce an
            // unreachable teammate or start a relay for it.
            client.peer = None;
        }
        // Routing advisers get no tools beyond the agent's own, so they are given no servers.
        if !isolated {
            client.attach_execution_servers(mcp);
        }
        if client.config.sandboxed
            && let Some(peer) = &mut client.peer
        {
            peer.relay = Some(crate::mailbox::relay::Relay::start(peer, root).map_err(
                |error| {
                    AgentError::new(
                        ErrorKind::Configuration,
                        format!("cannot start sandbox mailbox relay: {error:#}"),
                    )
                },
            )?);
        }
        if let Some(resume) = resume.filter(|_| client.capabilities.load_session) {
            let attached = client.mcp.len();
            let skipped = client.mcp_skipped.len();
            let original_meta = client.session_meta.take();
            client.session_meta = resume.meta.cloned();
            client.attach_execution_servers(resume.servers.to_vec());
            match client.load_session(resume.id, root).await {
                Ok(()) if !client.capabilities.models.is_empty() => return Ok(client),
                Ok(()) => tracing::debug!("loaded session did not advertise the recorded model"),
                Err(error) if error.kind != ErrorKind::Configuration => return Err(error),
                Err(error) => tracing::debug!(%error, "direct session load failed"),
            }
            // Some adapters need session/new before session/load or only publish model
            // options on new. Keep the existing discovery and execution setup for them.
            client.session_meta = original_meta;
            client.mcp.truncate(attached);
            client.mcp_skipped.truncate(skipped);
            client
                .observations
                .lock()
                .expect("observation mutex")
                .session = Value::Null;
        }
        client.new_session(root).await?;
        Ok(client)
    }
    async fn request<R: JsonRpcRequest>(&self, request: R) -> Result<R::Response, AgentError> {
        self.observations
            .lock()
            .expect("observation mutex")
            .last_error = Value::Null;
        match tokio::time::timeout(
            self.timeout,
            self.connection.send_request(request).block_task(),
        )
        .await
        {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(error)) => Err(self.classify(&error.to_string(), false)),
            Err(_) => Err(AgentError::new(ErrorKind::Timeout, "ACP request timed out")),
        }
    }
    fn classify(&self, error: &str, prompt: bool) -> AgentError {
        let observed = self.observations.lock().expect("observation mutex");
        let now = crate::types::now();
        let adapter = ProviderAdapter(self.config.provider);
        let mut classified = adapter.classify_error(&observed.last_error, error, now);
        if prompt {
            adapter.apply_failure_reply(&mut classified, &observed.reply, now);
        }
        classified.for_agent(&self.config)
    }
    pub(crate) fn partial_reply(&self) -> String {
        let observed = self.observations.lock().expect("observation mutex");
        ProviderAdapter(self.config.provider).partial_reply(&observed.reply)
    }
    pub(crate) fn tool_activity(&self) -> crate::context::ToolActivity {
        self.observations
            .lock()
            .expect("observation mutex")
            .calls
            .summary()
    }
    pub(crate) fn discovery_identity(&self) -> String {
        let identity = crate::context::hash(&[
            self.config.provider.as_str().as_bytes(),
            self.config.command.as_bytes(),
            &serde_json::to_vec(&self.config.args).unwrap_or_default(),
            &[self.config.sandboxed as u8],
            self.advertised["agentInfo"].to_string().as_bytes(),
            self.advertised["agentCapabilities"]["mcpCapabilities"]
                .to_string()
                .as_bytes(),
            self.advertised["agentCapabilities"]["_meta"]["orochi.dev/capabilities"]
                .to_string()
                .as_bytes(),
            self.advertised["_meta"]["orochi.dev/capabilities"]
                .to_string()
                .as_bytes(),
        ]);
        if self.config.acp_version.is_v1() {
            identity
        } else {
            format!("v2:{identity}")
        }
    }
    pub(crate) fn disconnected(&self) -> bool {
        self.connection.is_incoming_closed()
    }
    fn select(&self, category: &str) -> Option<Selector> {
        selector(
            &self.observations.lock().expect("observation mutex").session,
            category,
        )
    }
    fn state(&self) -> Value {
        self.observations
            .lock()
            .expect("observation mutex")
            .session
            .clone()
    }
    pub fn quota(&self) -> Option<QuotaObservation> {
        self.observations
            .lock()
            .expect("observation mutex")
            .quota
            .clone()
    }
    /// What the agent reported for the turn, and how many times it reported anything: the
    /// second is the only thing in the record that says whether the first covers the turn or
    /// one request of it (`Usage::requests`).
    pub fn usage(&self) -> Usage {
        let state = self.observations.lock().expect("observation mutex");
        Usage {
            requests: (state.requests > 0).then_some(state.requests),
            ..state.usage.clone()
        }
    }
    pub fn current_model(&self) -> Option<String> {
        let observation = self.observations.lock().expect("observation mutex");
        let state = &observation.session;
        selector(state, "model")
            .map(|s| s.current)
            .or_else(|| state["models"]["currentModelId"].as_str().map(String::from))
    }
    pub fn current_reasoning(&self) -> Option<String> {
        self.select("thought_level").map(|s| s.current)
    }
    pub fn current_mode(&self) -> Option<String> {
        self.mode_selector().map(|s| s.current)
    }
    fn mode_selector(&self) -> Option<Selector> {
        let observation = self.observations.lock().expect("observation mutex");
        let state = &observation.session;
        selector(state, "mode").or_else(|| {
            let modes = &state["modes"];
            Some(Selector {
                id: "mode".into(),
                current: modes["currentModeId"].as_str()?.into(),
                values: modes["availableModes"]
                    .as_array()?
                    .iter()
                    .filter_map(|v| v["id"].as_str().map(String::from))
                    .collect(),
            })
        })
    }
    /// What this session gets beyond the agent's own tools: the mailbox server for its own
    /// peer first — a routing adviser has neither — then the MCP servers configured for this
    /// run, minus the ones this agent cannot take.
    fn coordination(&self) -> Vec<McpServer> {
        if !self.capabilities.mcp.stdio {
            return self.mcp.clone();
        }
        let mut servers = match self.peer.as_ref().and_then(|peer| {
            peer.relay
                .as_ref()
                .map(|relay| relay.server())
                .or_else(|| crate::mailbox::server_for(peer))
        }) {
            Some((name, command, args)) => vec![McpServer::Stdio(
                McpServerStdio::new(name, command).args(args),
            )],
            None => vec![],
        };
        #[cfg(unix)]
        if let Some((read_only, cwd)) = &self.browser
            && self.peer.is_some()
            // A sandboxed agent runs inside the VM, which cannot run this machine's executable.
            && !self.config.sandboxed
            && let Some((name, command, args)) = crate::browser::server_for(
                *read_only,
                cwd,
                self.peer.as_ref().map_or("agent", |peer| peer.name.as_str()),
            )
        {
            servers.push(McpServer::Stdio(
                McpServerStdio::new(name, command).args(args),
            ));
        }
        // The iOS Simulator tools reach the same sessions the browser's do.
        #[cfg(unix)]
        if let Some((read_only, cwd)) = &self.browser
            && self.peer.is_some()
            && !self.config.sandboxed
            && let Some((name, command, args)) = crate::simulator::server_for(
                *read_only,
                cwd,
                self.peer
                    .as_ref()
                    .map_or("agent", |peer| peer.name.as_str()),
            )
        {
            servers.push(McpServer::Stdio(
                McpServerStdio::new(name, command).args(args),
            ));
        }
        // The Android emulator's tools, the same way.
        #[cfg(unix)]
        if let Some((read_only, cwd)) = &self.browser
            && self.peer.is_some()
            && !self.config.sandboxed
            && let Some((name, command, args)) = crate::emulator::server_for(
                *read_only,
                cwd,
                self.peer
                    .as_ref()
                    .map_or("agent", |peer| peer.name.as_str()),
            )
        {
            servers.push(McpServer::Stdio(
                McpServerStdio::new(name, command).args(args),
            ));
        }
        servers.extend(self.mcp.iter().cloned());
        servers
    }
    /// Only the selected client gets execution metadata and MCP credentials.
    pub(crate) fn prepare_execution(
        &mut self,
        servers: Vec<crate::config::McpServerConfig>,
        meta: Option<&Meta>,
    ) -> bool {
        self.session_meta = meta.cloned();
        self.attach_execution_servers(servers) || meta.is_some()
    }

    /// Attach execution-only servers after candidate discovery, before opening its real session.
    pub fn attach_execution_servers(
        &mut self,
        servers: Vec<crate::config::McpServerConfig>,
    ) -> bool {
        let (attached, skipped) =
            crate::mcp::attach_for(&servers, self.capabilities.mcp, self.config.sandboxed);
        let changed = !attached.is_empty();
        self.mcp.extend(attached);
        self.mcp_skipped.extend(skipped);
        changed
    }

    /// What this agent can do beyond the protocol: what the user configured for it, plus what
    /// it declared itself.
    pub fn abilities(&self) -> crate::types::Abilities {
        self.config.abilities().or(self.capabilities.declared)
    }
    /// MCP servers this agent did not get, as (name, reason), for whoever is reporting.
    pub fn mcp_skipped(&self) -> &[(String, String)] {
        &self.mcp_skipped
    }
    /// Coordination instructions naming this session's peer.
    /// This session's identity in the room, so the seat it fills can be joined to what it
    /// says there.
    pub fn peer_id(&self) -> Option<&str> {
        self.peer.as_ref().map(|peer| peer.id.as_str())
    }
    pub fn peer_note(&self) -> Option<String> {
        self.peer.as_ref().and_then(crate::mailbox::prompt_note_for)
    }
    /// Joins the mailbox as this session and tells other agents what it is running.
    pub fn announce_route(&mut self, agent: &str, model: &str) {
        if let Some(peer) = &mut self.peer {
            crate::mailbox::announce_route(peer, agent, model);
        }
    }
    pub async fn new_session(&mut self, root: &Path) -> Result<(), AgentError> {
        let request = NewSessionRequest::new(root)
            .mcp_servers(self.coordination())
            .meta(self.session_meta.clone());
        self.capabilities.session_id = if self.config.acp_version.is_v1() {
            self.request(request).await?.session_id.to_string()
        } else {
            self.request(protocol2::NewSessionRequest::try_from(request).map_err(v2::conversion)?)
                .await?
                .session_id
                .to_string()
        };
        if self.capabilities.session_id.trim().is_empty() {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "ACP session/new returned an empty session ID",
            ));
        }
        self.loaded = false;
        // Raw response retained by the SDK observer also preserves legacy model fields.
        self.discover().await
    }
    pub async fn load_session(&mut self, session: &str, root: &Path) -> Result<(), AgentError> {
        if !self.capabilities.load_session {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent does not support session/load",
            ));
        }
        self.observations.lock().expect("observation mutex").session =
            json!({"sessionId": session});
        // A reloaded session needs the mailbox server again; it is not carried over.
        let request = LoadSessionRequest::new(session.to_owned(), root)
            .mcp_servers(self.coordination())
            .meta(self.session_meta.clone());
        let mut state = if self.config.acp_version.is_v1() {
            serde_json::to_value(self.request(request).await?)
        } else {
            let request =
                protocol2::ResumeSessionRequest::try_from(request).map_err(v2::conversion)?;
            serde_json::to_value(self.request(request).await?)
        }
        .unwrap_or_default();
        state["sessionId"] = json!(session);
        {
            let mut observed = self.observations.lock().expect("observation mutex");
            // Legacy model advertisements are not fields on the typed load response.
            if let Some(models) = observed.session.get("models") {
                state["models"] = models.clone();
            }
            observed.session = state;
        }
        self.capabilities.session_id = session.into();
        self.loaded = true;
        self.discover().await
    }
    async fn set_config(&self, id: &str, value: &str) -> Result<(), AgentError> {
        let request = SetSessionConfigOptionRequest::new(
            self.capabilities.session_id.clone(),
            id.to_owned(),
            value,
        );
        let options = if self.config.acp_version.is_v1() {
            serde_json::to_value(self.request(request).await?.config_options)
        } else {
            let request = protocol2::SetSessionConfigOptionRequest::try_from(request)
                .map_err(v2::conversion)?;
            serde_json::to_value(self.request(request).await?.config_options)
        };
        self.observations.lock().expect("observation mutex").session["configOptions"] =
            options.unwrap_or_default();
        Ok(())
    }
    async fn set_model(&self, model: &str) -> Result<(), AgentError> {
        if model == "agent-default" {
            return Ok(());
        }
        if let Some(select) = self.select("model") {
            if !select.values.iter().any(|v| v == model) {
                return Err(AgentError::new(
                    ErrorKind::Configuration,
                    format!("model no longer advertised: {model}"),
                ));
            }
            // Reassert cached selections on load (the previous turn may have
            // changed the model) and when an adapter can switch models. A fresh
            // single-model session already gave us its only live selection.
            if select.current != model
                || (self.from_memory && (self.loaded || select.values.len() > 1))
            {
                self.set_config(&select.id, model).await?;
            }
        } else if self.capabilities.legacy_models {
            self.request(LegacySetModel {
                session_id: self.capabilities.session_id.clone(),
                model_id: model.into(),
            })
            .await?;
            self.observations.lock().expect("observation mutex").session["models"]["currentModelId"] =
                json!(model);
        } else {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent has no model selector",
            ));
        }
        if self.current_model().as_deref() != Some(model) {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent did not apply selected model",
            ));
        }
        Ok(())
    }
    pub async fn use_model(&self, model: &str) -> Result<(), AgentError> {
        self.set_model(model).await
    }
    pub async fn use_reasoning(&self, level: &str) -> Result<(), AgentError> {
        let Some(select) = self.select("thought_level") else {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "selected model does not expose reasoning",
            ));
        };
        if !select.values.iter().any(|v| v == level) {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "reasoning is not supported by this model",
            ));
        }
        if select.current != level {
            self.set_config(&select.id, level).await?;
        }
        if self.current_reasoning().as_deref() != Some(level) {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent did not apply selected reasoning",
            ));
        }
        Ok(())
    }
    pub async fn discover(&mut self) -> Result<(), AgentError> {
        let state = self.state();
        let model_selector = selector(&state, "model");
        self.capabilities.legacy_models =
            model_selector.is_none() && state["models"]["availableModels"].is_array();
        let original = self.current_model();
        let models = if let Some(s) = &model_selector {
            s.values.clone()
        } else if self.capabilities.legacy_models {
            state["models"]["availableModels"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v["modelId"].as_str().map(String::from))
                .collect()
        } else {
            vec!["agent-default".into()]
        };
        if models.len() > 128 {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent advertised too many models",
            ));
        }
        let mut names = std::collections::BTreeMap::new();
        if let Some(s) = &model_selector {
            for option in state["configOptions"].as_array().into_iter().flatten() {
                if option["configId"]
                    .as_str()
                    .or_else(|| option["id"].as_str())
                    == Some(s.id.as_str())
                {
                    option_names(&option["options"], &mut names);
                }
            }
        } else {
            for v in state["models"]["availableModels"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(id) = v["modelId"].as_str() {
                    names.insert(id.to_owned(), (v["name"].clone(), v["description"].clone()));
                }
            }
        }
        // Every model remembered is still offered: what each offers is taken as remembered.
        // `configure` still checks the choice against what the session says when it is set.
        let same = |a: &[String], b: &[String]| {
            a.len() == b.len() && a.iter().all(|model| b.contains(model))
        };
        // Reopening a session with execution tools must not switch through the entire
        // roster again. The live model, mode and effort are checked by configure().
        let cached = if !self.capabilities.models.is_empty() && same(&self.offered, &models) {
            &self.capabilities.models
        } else if self.discovery_model.is_none() && same(&self.seen_offered, &models) {
            &self.seen
        } else {
            &[][..]
        };
        self.offered.clone_from(&models);
        let compatible = |old: &Option<Selector>, live: Option<Selector>| match (old, live) {
            // Effort order defines the ladder. A changed default on a new
            // session also matters. Loaded sessions may have their own choice.
            (Some(old), Some(live)) => {
                old.id == live.id
                    && old.values == live.values
                    && (self.loaded || old.current == live.current)
            }
            (None, None) => true,
            _ => false,
        };
        if !cached.is_empty()
            && cached.iter().all(|m| {
                let shown = names.get(&m.model);
                m.name.as_deref() == shown.and_then(|(name, _)| name.as_str())
                    && m.description.as_deref() == shown.and_then(|(_, d)| d.as_str())
                    && (original.as_deref().unwrap_or("agent-default") != m.model
                        || (compatible(&m.reasoning, selector(&state, "thought_level"))
                            && compatible(&m.modes, self.mode_selector())))
            })
        {
            self.capabilities.model_selector = model_selector;
            self.capabilities.models = cached.to_vec();
            self.from_memory = true;
            return Ok(());
        }
        self.from_memory = false;
        self.unprobed.clear();
        let mut discovered = Vec::new();
        let mut limited: Option<AgentError> = None;
        for model in models
            .into_iter()
            .filter(|m| {
                self.discovery_model
                    .as_ref()
                    .is_none_or(|wanted| wanted == m)
            })
            .collect::<Vec<_>>()
        {
            if self.roster_only && !self.config.admits(&model) {
                let shown = names.get(&model);
                self.unprobed.insert(
                    model,
                    crate::discovery::Shown {
                        name: shown.and_then(|(name, _)| name.as_str().map(String::from)),
                        description: shown.and_then(|(_, desc)| desc.as_str().map(String::from)),
                    },
                );
                continue;
            }
            // ACP configuration is model-dependent: inspect every admitted model's selectors.
            if let Err(error) = self.set_model(&model).await {
                if error.kind == ErrorKind::Configuration {
                    continue;
                }
                // A limit met on switching to one model is that model's, until every model
                // says it: Claude's Fable week runs out while its other models have plenty, and
                // enumerating must not fail the whole agent for it.
                // The same for a model the agent lists and then cannot switch to (measured
                // 2026-12-19: Claude Code listed `claude-fable-5-1` and answered "Couldn't
                // confirm model … with the API", which took every Claude model with it).
                if self.discovery_model.is_none()
                    && matches!(
                        error.kind,
                        ErrorKind::RateLimit | ErrorKind::Other | ErrorKind::Unavailable
                    )
                {
                    limited = Some(error);
                    continue;
                }
                return Err(error);
            }
            discovered.push(ModelCapabilities {
                name: names
                    .get(&model)
                    .and_then(|(n, _)| n.as_str().map(String::from)),
                description: names
                    .get(&model)
                    .and_then(|(_, d)| d.as_str().map(String::from)),
                model,
                reasoning: self.select("thought_level"),
                modes: self.mode_selector(),
            });
        }
        // Every model said it: that is the account's limit, not one model's.
        if discovered.is_empty()
            && let Some(error) = limited
        {
            return Err(error);
        }
        if let Some(original) = original
            .filter(|m| self.discovery_model.is_none() && discovered.iter().any(|d| &d.model == m))
        {
            self.set_model(&original).await?;
        }
        self.capabilities.model_selector = model_selector;
        self.capabilities.models = discovered;
        Ok(())
    }
    pub async fn configure(&self, candidate: &ExecutionCandidate) -> Result<(), AgentError> {
        self.set_model(&candidate.model).await?;
        if let Some(mode) = &candidate.mode {
            if let Some(select) = self.select("mode") {
                if !select.values.contains(mode) {
                    return Err(AgentError::new(
                        ErrorKind::Configuration,
                        "mode is no longer available",
                    ));
                }
                if select.current != *mode {
                    self.set_config(&select.id, mode).await?;
                }
            } else if let Some(select) = self.mode_selector() {
                if !select.values.contains(mode) {
                    return Err(AgentError::new(
                        ErrorKind::Configuration,
                        "unknown session mode",
                    ));
                }
                if select.current != *mode {
                    let response = self
                        .request(SetSessionModeRequest::new(
                            self.capabilities.session_id.clone(),
                            mode.clone(),
                        ))
                        .await?;
                    let _ = response;
                    self.observations.lock().expect("observation mutex").session["modes"]["currentModeId"] =
                        json!(mode);
                }
            } else {
                return Err(AgentError::new(
                    ErrorKind::Configuration,
                    "agent does not expose session modes",
                ));
            }
        }
        if let Some(reasoning) = &candidate.reasoning_level {
            let Some(select) = self.select("thought_level") else {
                return Err(AgentError::new(
                    ErrorKind::Configuration,
                    "selected model does not expose reasoning",
                ));
            };
            if !select.values.contains(reasoning) {
                return Err(AgentError::new(
                    ErrorKind::Configuration,
                    "reasoning is no longer supported by this model",
                ));
            }
            if select.current != *reasoning {
                self.set_config(&select.id, reasoning).await?;
            }
        }
        if candidate.model != "agent-default"
            && self.current_model().as_deref() != Some(&candidate.model)
            || self.current_reasoning() != candidate.reasoning_level
            || self.current_mode() != candidate.mode
        {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent changed dependent configuration; route must be rebuilt",
            ));
        }
        Ok(())
    }
    /// Session modes the agent offers for the model in use (its own approval modes).
    pub fn modes(&self) -> Vec<String> {
        self.mode_selector().map(|s| s.values).unwrap_or_default()
    }

    /// The reasoning levels the model in use offers, in the order the agent advertised them.
    pub fn efforts(&self) -> Vec<String> {
        self.select("thought_level")
            .map(|s| s.values)
            .unwrap_or_default()
    }

    pub async fn prompt(&mut self, prompt: String, timeout: Duration) -> Result<bool, AgentError> {
        self.prompt_with(prompt, &[], timeout).await
    }

    /// Sends the prompt with the files it carries: images inline when the agent takes them,
    /// text embedded when it takes embedded context, and a resource link otherwise.
    pub async fn prompt_with(
        &mut self,
        prompt: String,
        attachments: &[crate::types::Attachment],
        timeout: Duration,
    ) -> Result<bool, AgentError> {
        {
            let mut o = self.observations.lock().expect("observation mutex");
            o.stream = true;
            o.denied = false;
            o.usage = Usage::default();
            o.requests = 0;
            o.last_error = Value::Null;
            o.reply.clear();
            o.heard = Some(std::time::Instant::now());
            o.waiting = 0;
            o.calls = tool_calls::Calls::default();
        }
        let mut blocks = vec![ContentBlock::Text(TextContent::new(prompt))];
        for attachment in attachments {
            blocks.push(self.attachment_block(attachment));
        }
        let request = PromptRequest::new(self.capabilities.session_id.clone(), blocks);
        let (deliver, handing) = self.deliver();
        tokio::pin!(deliver);
        let observations = self.observations.clone();
        let quiet = self.quiet;
        // Resolves once the agent has said and done nothing for `quiet` with no question and
        // no tool call open.
        let gone_quiet = async move {
            let Some(quiet) = quiet else {
                return std::future::pending::<()>().await;
            };
            loop {
                let wait = {
                    let o = observations.lock().expect("observation mutex");
                    let since = o.heard.map_or(Duration::ZERO, |h| h.elapsed());
                    if o.waiting == 0 && !o.calls.busy() && since >= quiet {
                        return;
                    }
                    quiet.saturating_sub(since).max(Duration::from_secs(1))
                };
                tokio::time::sleep(wait).await;
            }
        };
        let turn = async {
            if self.config.acp_version.is_v1() {
                self.connection
                    .send_request(request)
                    .block_task()
                    .await
                    .map(|response| response.stop_reason)
                    .map_err(|err| self.classify(&err.to_string(), true))
            } else {
                self.prompt_v2(request).await
            }
        };
        // Both protocols enqueue session/prompt on the first poll of `turn`.
        // A queued instruction can already be ready. Poll the prompt first so
        // steering cannot reach an idle agent ahead of the turn it belongs to.
        let result = tokio::select! {
            biased;
            result = tokio::time::timeout(timeout, turn) => match result {
                Ok(Ok(reason)) => match reason {
                    StopReason::EndTurn => Ok(true),
                    StopReason::MaxTokens => Ok(false),
                    StopReason::MaxTurnRequests => Err(AgentError::new(ErrorKind::TurnLimit, "agent reached its request limit for this turn")),
                    StopReason::Refusal => Err(AgentError::new(ErrorKind::Refusal, "agent declined the request")),
                    StopReason::Cancelled => Err(AgentError::new(ErrorKind::Cancelled, "agent cancelled the turn")),
                    _ => Err(AgentError::new(ErrorKind::Cancelled, "agent stopped the turn")),
                },
                Ok(Err(error)) => Err(error),
                Err(_) => { self.cancel(); Err(AgentError::new(ErrorKind::Timeout, "agent prompt timed out")) }
            },
            _ = tokio::signal::ctrl_c() => { self.cancel(); Err(AgentError::new(ErrorKind::Cancelled, "interrupted")) }
            _ = gone_quiet => { self.cancel(); Err(AgentError::new(ErrorKind::Timeout, "agent went quiet and was stopped")) }
            _ = &mut deliver => unreachable!("delivery never ends on its own"),
        };
        // A message being handed over as the turn ends has an answer on its way: without it
        // the message would be said again as the next turn.
        let _ = tokio::time::timeout(STEER_SETTLE, async {
            while handing.load(std::sync::atomic::Ordering::Relaxed) {
                tokio::select! {
                    _ = &mut deliver => {}
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
            }
        })
        .await;
        let denied = {
            let mut state = self.observations.lock().expect("observation mutex");
            state.stream = false;
            state.v2_turn = None;
            state.denied
        };
        if let Some(events) = &self.events {
            // Let a consumer polling in this task close the stream before callers report on it.
            if events.send(ExecutionEvent::Finished).is_ok() {
                tokio::task::yield_now().await;
            }
        } else {
            println!();
        }
        // A bridge can report a transport error in response to the cancel
        // following a denial. It must never turn that denial into a handoff.
        if denied {
            return Err(AgentError::new(
                ErrorKind::Cancelled,
                "permission denied; execution stopped",
            ));
        }
        result
    }
    fn attachment_block(&self, attachment: &crate::types::Attachment) -> ContentBlock {
        let uri = format!("file://{}", attachment.path.display());
        let link =
            || ContentBlock::ResourceLink(ResourceLink::new(attachment.name.clone(), uri.clone()));
        if attachment.bytes > MAX_ATTACHMENT_BYTES {
            return link();
        }
        let mime = attachment
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        match (attachment.image, self.capabilities.image) {
            (true, true) => match std::fs::read(&attachment.path) {
                Ok(bytes) => ContentBlock::Image(ImageContent::new(
                    base64(&bytes),
                    match mime.as_deref() {
                        Some("png") => "image/png",
                        Some("gif") => "image/gif",
                        Some("webp") => "image/webp",
                        Some("bmp") => "image/bmp",
                        _ => "image/jpeg",
                    },
                )),
                Err(_) => link(),
            },
            (true, false) => link(),
            (false, _) if self.capabilities.embedded => match std::fs::read(&attachment.path) {
                // Only text is embedded; anything else is a link the agent can open itself.
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => ContentBlock::Resource(EmbeddedResource::new(
                        EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(
                            text, uri,
                        )),
                    )),
                    Err(_) => link(),
                },
                Err(_) => link(),
            },
            (false, _) => link(),
        }
    }

    /// Whether the agent takes a message into a turn that is running.
    pub fn steers(&self) -> bool {
        self.advertised
            .pointer("/_meta/steering/supported")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
    /// Hands the running turn what arrives for it: the person's messages (`steering`) and this
    /// session's mail. Never resolves; it is dropped with the turn. An agent that does not
    /// steer is handed nothing, so the person's message waits for the turn's end and mail for
    /// the agent to read it, as before.
    fn deliver(
        &self,
    ) -> (
        impl Future<Output = ()> + use<>,
        Arc<std::sync::atomic::AtomicBool>,
    ) {
        let handing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let busy = handing.clone();
        let supported = self.steers();
        let connection = self.connection.clone();
        let session = self.capabilities.session_id.to_string();
        let events = self.events.clone();
        let offered = self.steering.clone();
        let peer = self.peer.as_ref().map(|peer| peer.id.clone());
        let delivery = async move {
            if !supported {
                return std::future::pending().await;
            }
            let mut mail_due = tokio::time::Instant::now() + MAIL_LOOK;
            loop {
                let person = async {
                    match &offered {
                        Some(offered) => offered.next().await,
                        None => std::future::pending().await,
                    }
                };
                let (offer, from, text, last) = tokio::select! {
                    (offer, text) = person => (Some(offer), None, text, None),
                    _ = tokio::time::sleep_until(mail_due), if peer.is_some() => {
                        mail_due = tokio::time::Instant::now() + MAIL_LOOK;
                        let mail = crate::mailbox::waiting(peer.as_deref().unwrap_or_default());
                        let Some(last) = mail.last().map(|message| message.id) else {
                            continue;
                        };
                        mail_due = tokio::time::Instant::now() + MAIL_EVERY;
                        let mut from: Vec<&str> = mail.iter().map(|m| m.from.as_str()).collect();
                        from.dedup();
                        let said: Vec<String> = mail
                            .iter()
                            .map(|m| format!("From {}:\n{}", m.from, m.body))
                            .collect();
                        let text = format!(
                            "While you work, this arrived for you. Take it into account and carry on with what you were doing; answer with send_message only if it asks for an answer.\n\n{}",
                            said.join("\n\n")
                        );
                        (None, Some(from.join(", ")), text, Some(last))
                    }
                };
                // `promptRequired` is no turn to take it: this one has not begun on the agent's
                // side yet (asked again shortly), or has ended underneath, and then the message
                // stays where it was for the next turn or the agent's own reading.
                let mut taken = false;
                busy.store(true, std::sync::atomic::Ordering::Relaxed);
                for attempt in 0..STEER_TRIES {
                    if attempt > 0 {
                        tokio::time::sleep(STEER_AGAIN).await;
                    }
                    let Ok(request) = agent_client_protocol::UntypedMessage::new(
                        STEER_METHOD,
                        json!({
                            "sessionId": session,
                            "prompt": [{"type": "text", "text": text}],
                            "_meta": {"steering": {"idleBehavior": "promptRequired"}},
                        }),
                    ) else {
                        break;
                    };
                    let answered = tokio::time::timeout(
                        STEER_TIMEOUT,
                        connection.send_request(request).block_task(),
                    )
                    .await;
                    match answered {
                        Ok(Ok(answer)) => match answer["outcome"].as_str() {
                            Some("injected" | "startedNewTurn") => {
                                taken = true;
                                break;
                            }
                            Some("promptRequired") => {}
                            _ => break,
                        },
                        _ => break,
                    }
                }
                if !taken {
                    busy.store(false, std::sync::atomic::Ordering::Relaxed);
                    continue;
                }
                if let (Some(peer), Some(last)) = (&peer, last) {
                    crate::mailbox::taken(peer, last);
                }
                if offer.is_some()
                    && let Some(person) = &offered
                {
                    person.accept(&text);
                }
                // What an agent said is its own thread's; the person's words are shown as theirs.
                let shown = match &from {
                    Some(_) => String::new(),
                    None => text,
                };
                if let Some(events) = &events {
                    let _ = events.send(ExecutionEvent::Progress(Progress::Steered {
                        offer,
                        from,
                        text: shown,
                    }));
                }
                busy.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        };
        (delivery, handing)
    }

    pub fn cancel(&self) {
        let _ = self.connection.send_notification(CancelNotification::new(
            self.capabilities.session_id.clone(),
        ));
    }
    pub async fn stop(&mut self) {
        if self.config.acp_version == AcpVersion::V2 && !self.capabilities.session_id.is_empty() {
            let request = protocol2::CloseSessionRequest::new(self.capabilities.session_id.clone());
            let _ = tokio::time::timeout(Duration::from_secs(1), self.request(request)).await;
        }
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.lifecycle.0.take() {
            task.abort();
            let _ = task.await;
        }
        self.release();
    }
    fn release(&mut self) {
        #[cfg(unix)]
        if let Some(lease) = self.lease.take() {
            crate::process::release(&lease);
        }
    }
}

/// Only a one-time grant is ever selected, never an "always allow" option.
pub(crate) fn allow_once_option(request: &Value) -> Option<String> {
    request["options"]
        .as_array()?
        .iter()
        .find(|v| v["kind"] == "allow_once")?["optionId"]
        .as_str()
        .map(String::from)
}

/// Saying no to one call, which is not the same as sending the agent away. An agent offers
/// this option precisely so it can be refused and carry on.
pub(crate) fn reject_once_option(request: &Value) -> Option<String> {
    request["options"]
        .as_array()?
        .iter()
        .find(|v| v["kind"] == "reject_once")?["optionId"]
        .as_str()
        .map(String::from)
}

/// Orochi's own mailbox tools only talk to other agents: they touch nothing to approve.
pub fn coordination_tool(request: &Value) -> bool {
    let title = request["toolCall"]["title"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if title.contains("orochi-mailbox") || title.contains("orochi_mailbox") {
        return true;
    }
    // Leaving a mode is not doing anything. A read-only seat is put into the agent's own plan
    // mode, and the one call that ends it and delivers the answer counts as a write — so
    // refusing it walled the seat in with its own conclusion and killed the turn (2026-09-21).
    let named = format!(
        "{title} {}",
        request["toolCall"]["rawInput"]["tool_name"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
    );
    // The call is named for what the agent shows the user — "Approve Plan" on Claude — and not
    // for the tool behind it, so both are looked at.
    [
        "exitplanmode",
        "exit_plan_mode",
        "exit plan mode",
        "approve plan",
        "plan mode",
    ]
    .iter()
    .any(|mode| named.contains(mode))
}

pub(crate) fn describe_permission(request: &Value) -> String {
    serde_json::to_string_pretty(&request["toolCall"])
        .unwrap_or_default()
        .replace('\u{1b}', "\\x1b")
}

const MAX_ATTACHMENT_BYTES: u64 = 8 * 1024 * 1024;

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let triple = chunk.iter().enumerate().fold(0u32, |value, (index, byte)| {
            value | (u32::from(*byte) << (16 - 8 * index))
        });
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[(triple >> (18 - 6 * index) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// How a run with nobody listening answers a permission request. The conversation store sits
/// in the path of every event now, so it answers this way too rather than swallowing the
/// question: putting a recorder between an agent and its user must not change who decides.
pub(crate) async fn choose_permission(request: &Value, mode: PermissionMode) -> Option<String> {
    let id = allow_once_option(request)?;
    match mode {
        PermissionMode::Allow => Some(id),
        PermissionMode::Deny => None,
        PermissionMode::Ask => {
            if !std::io::stdin().is_terminal() {
                eprintln!(
                    "permission requested without a terminal; use --permission allow or deny explicitly"
                );
                return None;
            }
            eprintln!("\nPermission request:\n{}", describe_permission(request));
            eprint!("Allow once? [y/N] ");
            let _ = std::io::stderr().flush();
            let (tx, rx) = oneshot::channel();
            // Detached input thread avoids making Tokio shutdown wait on a blocked stdin read.
            std::thread::spawn(move || {
                let mut input = String::new();
                let _ = std::io::stdin().read_line(&mut input);
                let _ = tx.send(input);
            });
            let input = rx.await.ok()?;
            matches!(input.trim().to_lowercase().as_str(), "y" | "yes").then_some(id)
        }
    }
}
