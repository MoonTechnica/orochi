"""Deterministic ACP v2 stdio peer. No network, SDK, credentials or inference."""
import json
import os
import sys
import time


def write(**payload):
    print(json.dumps(dict(jsonrpc="2.0", **payload)), flush=True)


def update(update_kind, session="s2", **params):
    write(method="session/update", params=dict(sessionId=session, update=dict(sessionUpdate=update_kind, **params)))


def log(request):
    if os.getenv("MOCK_LOG"):
        with open(os.environ["MOCK_LOG"], "a") as f:
            print(json.dumps(request), file=f)


def text(value):
    return dict(type="text", text=value)


def options():
    return [dict(type="select", configId="which", category="model", name="Model", currentValue=model,
                 options=[dict(value=x, name=x) for x in ("one", "two")])]


model = "one"
authenticated = False
waiting_for_steering = False
for line in sys.stdin:
    req = json.loads(line)
    log(req)
    mid = req.get("id")
    method, p = req.get("method"), req.get("params", {})

    def answer(**params):
        write(id=mid, result=params)

    if method == "initialize":
        if os.getenv("V2_WRONG_VERSION"):
            answer(protocolVersion=1, agentCapabilities={})
            continue
        assert p["protocolVersion"] == 2 and p["info"]["name"] == "orochi"
        assert "clientCapabilities" not in p
        caps = dict(session=dict(prompt=dict(image={}, embeddedContext={})), auth={"status": {}})
        if os.getenv("V2_MCP"):
            caps["session"]["mcp"] = {transport: {} for transport in os.environ["V2_MCP"].split(",")}
        if os.getenv("V2_NO_SESSION"):
            del caps["session"]
        meta = {"_meta": {"steering": {"supported": True}}} if os.getenv("MOCK_STEERING") else {}
        answer(protocolVersion=2, info=dict(name="Test V2", version="0.2.0"), capabilities=caps, **meta,
               authMethods=[dict(type="agent", methodId="official", name="Sign in")])
    elif method == "auth/status":
        answer(state="authenticated" if authenticated else "unauthenticated")
    elif method == "auth/login":
        assert p["methodId"] == "official"
        authenticated = True
        answer()
    elif method in ("session/new", "session/resume"):
        assert os.path.isabs(p["cwd"])
        assert all(t["type"] in ("stdio", "http") for t in p.get("mcpServers", []))
        if not os.getenv("V2_MCP"):
            assert not p.get("mcpServers")
        if os.getenv("V2_AUTH"):
            write(id=mid, error=dict(code=-32000, message="Authentication required"))
        elif os.getenv("V2_NO_ID"):
            answer(sessionId="  ")
        elif method == "session/resume":
            assert p["sessionId"] == "s2" and p["replayFrom"] == {"type": "start"}
            update("agent_message", messageId="old", content=[text("history")])
            update("state_update", state="idle")
            answer(configOptions=options())
        else:
            answer(sessionId="s2", configOptions=options())
    elif method == "session/set_config_option":
        assert p["type"] == "id" and p["configId"] == "which"
        model = p["value"]
        answer(configOptions=options())
    elif method == "session/prompt":
        prompt = os.environ.get("V2_OUTCOME", p["prompt"][0]["text"])
        update("state_update", state="idle", stopReason="cancelled")
        update("state_update", state="running")
        update("user_message", messageId="u", content=[text(prompt)])
        update("state_update", session="elsewhere", state="idle", stopReason="cancelled")
        if prompt != "early":
            answer(messageId="u" if prompt != "empty" else "")
        if prompt == "drop":
            sys.exit(0)
        if prompt == "wait":
            waiting_for_steering = bool(os.getenv("MOCK_STEERING"))
            continue
        if prompt in ("denied", "allowed", "malformed", "other-session"):
            write(id="p", method="session/request_permission", params={
                "sessionId": "elsewhere" if prompt == "other-session" else "s2", "title": "Write a file?",
                "subject": {"type": "unknown" if prompt == "malformed" else "tool_call",
                            "toolCall": {"kind": "edit", "toolCallId": "t"}},
                "options": [{"kind": "allow_once", "name": "Allow", "optionId": "once"}],
            })
            decision = json.loads(next(sys.stdin))
            log(decision)
            if prompt == "allowed":
                assert decision["result"]["outcome"] == {"outcome": "selected", "optionId": "once"}
            else:
                assert decision["result"]["outcome"]["outcome"] == "cancelled"
        if prompt in ("quota", "expired"):
            error = (dict(code=-32603, message="rate limit reached") if prompt == "quota"
                     else dict(code=-32000, message="authentication required"))
            update("state_update", state="idle", stopReason="error", error=error)
            continue
        update("tool_call_update", toolCallId="t", title="Read", kind="read", status="in_progress")
        update("agent_message_chunk", messageId="m", content=text("Hi"))
        # Plurnk and other peers may acknowledge after all updates. Delaying the
        # idle in the other case prevents a racy client from passing by luck.
        if prompt != "early":
            time.sleep(0.04)
        update("agent_message", messageId="m", content=[text("Hi"), text(" there")])
        update("tool_call_update", toolCallId="t", status="completed")
        update("state_update", state="idle", stopReason=prompt if prompt in ("refusal", "max_tokens", "cancelled") else "end_turn")
        if prompt == "early":
            answer(messageId="u")
    elif method == "_session/steering" and os.getenv("MOCK_STEERING"):
        if waiting_for_steering:
            waiting_for_steering = False
            answer(outcome="injected")
            update("state_update", state="idle", stopReason="end_turn")
        else:
            answer(outcome="promptRequired", reason="noRunningTurn")
    elif method == "session/cancel":
        update("state_update", state="idle", stopReason="cancelled")
    elif method == "session/close":
        answer()
    else:
        write(id=mid, error=dict(code=-32601, message="unknown method"))
