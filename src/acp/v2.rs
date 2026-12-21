//! ACP v2 preview. Keep one execution, permission and handoff path for both
//! versions. Only the negotiation, wire shapes and end-of-turn signal differ.
use super::*;
use crate::types::Provider;
use std::collections::BTreeMap;

pub(super) fn conversion(error: protocol2::conversion::ProtocolConversionError) -> AgentError {
    AgentError::new(
        ErrorKind::Configuration,
        format!("ACP v2 conversion failed: {error}"),
    )
}

// The current v2 spec requires the inserted message ID. The SDK's preview
// PromptResponse predates that field. It also predates idle.error.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "session/prompt", response = Receipt)]
#[serde(transparent)]
struct Insert(protocol2::PromptRequest);

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    message_id: String,
}

impl Client {
    pub(super) async fn initialize_v2(
        &self,
        request: InitializeRequest,
    ) -> Result<Value, AgentError> {
        let mut request = protocol2::InitializeRequest::try_from(request).map_err(conversion)?;
        request.protocol_version = ProtocolVersion::V2;
        let initialized = self.request(request).await?;
        if initialized.protocol_version != ProtocolVersion::V2
            || initialized.capabilities.session.is_none()
        {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "agent did not negotiate ACP v2 sessions",
            ));
        }
        // Expose the same capability keys to routing and reports. A v2 feature
        // is an object, including an empty object, instead of a v1 boolean.
        let mut value = json!(initialized);
        let caps = &value["capabilities"];
        let session = &caps["session"];
        let prompt = &session["prompt"];
        let mcp = &session["mcp"];
        let mut methods = json!({"resume": {}, "close": {}, "list": {}});
        for key in ["fork", "delete", "additionalDirectories"] {
            if session[key].is_object() {
                methods[key] = session[key].clone();
            }
        }
        value["agentCapabilities"] = json!({
            "loadSession": true,
            "promptCapabilities": {
                "image": prompt["image"].is_object(),
                "audio": prompt["audio"].is_object(),
                "embeddedContext": prompt["embeddedContext"].is_object(),
            },
            "mcpCapabilities": {"stdio": mcp["stdio"].is_object(), "http": mcp["http"].is_object()},
            "sessionCapabilities": methods,
            "_meta": caps["_meta"]
        });
        value["agentInfo"] = value["info"].take();
        Ok(value)
    }

    pub(super) async fn prompt_v2(&self, request: PromptRequest) -> Result<StopReason, AgentError> {
        let request = Insert(protocol2::PromptRequest::try_from(request).map_err(conversion)?);
        let (tx, rx) = oneshot::channel();
        // Arm before writing. In particular a locally handled slash command
        // may finish and send idle before the insertion receipt arrives.
        self.observations.lock().expect("observation mutex").v2_turn = Some(Turn {
            completion: Some(tx),
            ..Default::default()
        });
        let receipt = self
            .connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|err| self.classify(&err.to_string(), true))?;
        if receipt.message_id.trim().is_empty() {
            return Err(AgentError::new(
                ErrorKind::Configuration,
                "ACP v2 prompt receipt has no message ID",
            ));
        }
        let idle = tokio::select! {
            biased;
            completion = rx => completion.ok(),
            _ = self.connection.incoming_closed() => None,
        }
        .ok_or_else(|| {
            AgentError::new(
                ErrorKind::Unavailable,
                "ACP v2 agent disconnected before idle",
            )
        })?;
        match idle["stopReason"].as_str() {
            Some("error") => {
                self.observations
                    .lock()
                    .expect("observation mutex")
                    .last_error = idle["error"].clone();
                Err(self.classify("ACP v2 agent failed during the turn", true))
            }
            // Including the reason is recommended, not mandatory.
            None if idle["stopReason"].is_null() => Ok(StopReason::EndTurn),
            _ => serde_json::from_value(idle["stopReason"].clone()).map_err(|_| {
                AgentError::new(ErrorKind::Configuration, "unrecognized ACP v2 stop reason")
            }),
        }
    }
}

/// Keep the raw method type so a future type can never turn into an
/// automatically selected login. A v1 id supplied alongside methodId is ignored.
pub(super) fn normalize_auth(advertised: &mut Value) {
    if let Some(methods) = advertised["authMethods"].as_array_mut() {
        methods.retain_mut(|method| {
            if method["methodId"].as_str().is_none_or(str::is_empty) {
                return false;
            }
            method["id"] = method["methodId"].take();
            true
        });
    }
}

/// Preserve the agent's explanation and separate it from tool state. Never
/// infer that a request without an identified operation is a read.
pub(super) fn permission(value: Value) -> Option<Value> {
    let request: protocol2::RequestPermissionRequest = serde_json::from_value(value).ok()?;
    let mut request = json!(request);
    let title = request["title"].as_str()?.to_owned();
    let subject = &request["subject"];
    let mut tool = match subject["type"].as_str() {
        Some("tool_call") if subject["toolCall"].is_object() => subject["toolCall"].clone(),
        Some("command") => json!({
            "kind": "execute", "toolCallId": subject["toolCallId"],
            "rawInput": {"command": subject["command"], "cwd": subject["cwd"]}
        }),
        None if subject.is_null() => json!({"kind":"other"}),
        _ => return None,
    };
    tool["title"] = json!(title);
    request["toolCall"] = tool;
    Some(request)
}

#[derive(Default)]
pub(super) struct Turn {
    completion: Option<oneshot::Sender<Value>>,
    active: bool,
    // Per-message offsets keep an upsert that follows chunks from printing
    // the same text twice. No prompt or response content is retained here.
    emitted: BTreeMap<(bool, String), usize>,
}

impl Observation {
    pub(super) fn update_v2(
        &mut self,
        mut update: Value,
        events: &Option<EventSink>,
        provider: Provider,
    ) {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        if kind == "config_option_update" {
            self.update(&update, events, provider);
            return;
        }
        let Some(turn) = self
            .v2_turn
            .as_mut()
            .filter(|turn| turn.completion.is_some())
        else {
            // No permission, text or state from history replay belongs to a new turn.
            return;
        };
        match kind {
            "state_update" => match update["state"].as_str() {
                Some("running" | "requires_action") => turn.active = true,
                Some("idle") if turn.active || update["stopReason"] == "error" => {
                    if let Some(tx) = turn.completion.take() {
                        let _ = tx.send(update.clone());
                    }
                }
                _ => return,
            },
            "user_message" | "user_message_chunk" => turn.active = true,
            "agent_message_chunk" | "agent_thought_chunk" | "agent_message" | "agent_thought" => {
                let Some(id) = update["messageId"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 1024)
                else {
                    return;
                };
                turn.active = true;
                let thought = kind.starts_with("agent_thought");
                let key = (thought, id.to_owned());
                let mut offset = turn.emitted.get(&key).copied().unwrap_or(0);
                if kind.ends_with("_chunk") {
                    offset = offset
                        .saturating_add(update["content"]["text"].as_str().map_or(0, str::len));
                    if turn.emitted.len() < 4096 || turn.emitted.contains_key(&key) {
                        turn.emitted.insert(key, offset);
                    }
                } else {
                    let Some(content) = update["content"].as_array() else {
                        return;
                    };
                    let mut skip = offset;
                    let mut chunks = Vec::new();
                    for block in content {
                        let mut block = block.clone();
                        if let Some(text) = block["text"].as_str() {
                            if skip >= text.len() {
                                skip -= text.len();
                                continue;
                            }
                            let Some(suffix) = text.get(skip..) else {
                                continue;
                            };
                            skip = 0;
                            offset = offset.saturating_add(suffix.len());
                            block["text"] = json!(suffix);
                        }
                        chunks.push(json!({
                            "sessionUpdate": if thought {"agent_thought_chunk"} else {"agent_message_chunk"},
                            "messageId":id,"content":block
                        }));
                    }
                    if turn.emitted.len() < 4096 || turn.emitted.contains_key(&key) {
                        turn.emitted.insert(key, offset);
                    }
                    for chunk in chunks {
                        self.update(&chunk, events, provider);
                    }
                    return;
                }
            }
            "plan_update" => update["sessionUpdate"] = json!("plan"),
            "plan_removed" => update = json!({"sessionUpdate":"plan","entries":[]}),
            "tool_call_update" if update.get("title").is_some() => {
                update["sessionUpdate"] = json!("tool_call")
            }
            _ => {}
        }
        self.update(&update, events, provider);
    }
}
