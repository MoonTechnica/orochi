"""Deterministic ACP v1 fixture. Never contacts an LLM or executes task text."""
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import time
import uuid

behavior = os.environ.get("MOCK_BEHAVIOR", "success")
log_path = os.environ.get("MOCK_LOG")
if os.environ.get("MOCK_AUTH_METHODS") and sys.argv[1:]:
    # Interactive ACP login restarts this same executable with extra arguments.
    with open(log_path + ".terminal", "a") as out:
        out.write(json.dumps([sys.argv[1:], os.getenv("MOCK_LOGIN"), os.isatty(0)]) + "\n")
    sys.exit(int(os.getenv("MOCK_TERMINAL_STATUS", "0")))
# An agent that keeps state in the folder it was started in, as some real ones do.
if os.environ.get("MOCK_TOUCH"):
    open(os.environ["MOCK_TOUCH"], "w").close()
adviser_turns = 0
adviser_ids = []
models = os.environ.get("MOCK_MODELS", "sol-test,astra-test").split(",")
model = models[0]
# An agent's effort vocabulary is its own (and often its server's): `codex-acp` builds the
# selector from the app-server's supported efforts and `claude-agent-acp` from the SDK's, so a
# fixture has to be able to speak words no policy names.
efforts = os.environ.get("MOCK_EFFORT", "").split(",") if os.environ.get("MOCK_EFFORT") else None


def available_efforts():
    return efforts or (["high", "xhigh"] if "astra" in model else ["low", "medium"])


def default_effort():
    return efforts[0] if efforts else ("high" if "astra" in model else "medium")


reasoning = default_effort()
mode = "ask"
session = "mock-" + uuid.uuid4().hex
asks = False
root = None


mcp_servers = []
broken = []
if log_path and os.path.exists(log_path + ".broken"):
    broken = list(open(log_path + ".broken").read())
offered = []
if behavior == "permission_persist" or os.environ.get("MOCK_CANCELLABLE") or os.environ.get("MOCK_STEERING"):
    # Unbuffered, so waiting on the descriptor sees a line that has already arrived.
    sys.stdin = open(0, "rb", buffering=0)


def mailbox_tools():
    """Minimal MCP client for the orochi-mailbox server attached through session/new."""
    server = next(s for s in mcp_servers if s["name"] == "orochi-mailbox")
    env = dict(os.environ, **{e["name"]: e["value"] for e in server.get("env", [])})
    proc = subprocess.Popen([server["command"], *server["args"]], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True, env=env)
    counter = [0]

    def rpc(method, params):
        counter[0] += 1
        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": counter[0], "method": method, "params": params}) + "\n")
        proc.stdin.flush()
        return json.loads(proc.stdout.readline())

    rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mock", "version": "1"}})
    proc.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
    names = [t["name"] for t in rpc("tools/list", {})["result"]["tools"]]
    offered.extend(names)
    # What a lead may add to Orochi itself comes as one run, after the lead's own tools.
    extend = ["list_extensions", "add_skill", "add_mcp_server", "install_plugin", "remove_extension"]
    if extend[0] in names:
        at = names.index(extend[0])
        assert names[at:at + len(extend)] == extend, names
        names = names[:at] + names[at + len(extend):]
    # `start_agent` is offered to the lead of a console turn, and to nobody else; the manager's
    # tools only beside it.
    assert names[:4] == ["list_peers", "send_message", "read_messages", "set_status"] or names == ["orochi_workspace", "orochi_conversation"], names
    manager = ["set_plan", "list_work", "stop_agent", "merge_trial", "apply_merge"]
    lead = ["start_agent", "finish_workspace", "list_roles", "save_role"]
    sublead = ["start_agent", "finish_workspace"]
    if names[:1] == ["list_peers"]:
        assert names[4:9] == ["post", "read_channel", "read_thread", "share_file", "show"], names
    team = ["list_work", "stop_agent"]
    link = ["list_projects", "message_project"]
    schedule = ["schedule", "list_schedules", "cancel_schedule", "pause_schedule", "resume_schedule"]
    ranks = [[], lead, [*lead, *manager], [*sublead, *team]]
    ranks += [[*r, *schedule] for r in ranks]
    workspace = ["orochi_workspace", "orochi_conversation"]
    ranks += [[*r, *workspace, *writes] for r in ranks
              for writes in ([], ["orochi_action", "find_project_templates", "start_project"])]
    assert names[9:] in [*ranks, *[[*r, *link] for r in ranks]], names

    def tool(tool_name, **arguments):
        reply = rpc("tools/call", {"name": tool_name, "arguments": arguments})["result"]
        assert not reply["isError"], reply
        return json.loads(reply["content"][0]["text"])
    return proc, tool


def mailbox_chat(request):
    try:
        converse(request)
    except BaseException:
        # Surface fixture failures to the test; agent stderr is not shown by Orochi.
        record_failure()
        raise


def record_failure():
    if not log_path:
        return
    import traceback
    with open(log_path + ".err", "a") as out:
        out.write(f"--- pid {os.getpid()} at {time.time():.1f}\n" + traceback.format_exc())


def publish_answer(path, value, **options):
    """The console tests use the answer's existence as their ready signal."""
    staging = path.with_name(f".{path.name}.{uuid.uuid4().hex}")
    staging.write_text(json.dumps(value, **options), encoding="utf-8")
    staging.replace(path)


def schedule_asks(request):
    """A resident asks to be woken later; what Orochi answered goes to a file the test reads."""
    proc, tool = mailbox_tools()
    answers = {
        "good": tool("schedule", watch="git status --short", every="30m", instruction="Report working tree changes", name="news"),
        "fast": tool("schedule", when="every 5m", instruction="poll all day"),
        "watch": tool("schedule", watch="git log -1 --format=%h", every="15m", instruction="Say what landed"),
        "list": tool("list_schedules"),
        "missing": tool("cancel_schedule", id="nope"),
    }
    mine = answers["watch"].get("proposed")
    if mine:
        answers["cancelled"] = tool("cancel_schedule", id=mine)
    text = " ".join(p.get("text", "") for p in request["params"]["prompt"])
    theirs = [r["id"] for r in answers["list"].get("routines", []) if r["made_by"] == "user"]
    for words, name, key in (
        ("pause their routine", "pause_schedule", "pause_theirs"),
        ("resume their routine", "resume_schedule", "resume_theirs"),
        ("stop their routine", "cancel_schedule", "stop_theirs"),
    ):
        if theirs and words in text.lower():
            answers[key] = tool(name, id=theirs[0])
    publish_answer(root / "schedule_answers.json", answers)
    proc.terminate()


def converse(request):
    text = request["params"]["prompt"][0]["text"]
    assert "orochi-mailbox" in text, "missing coordination note"
    proc, tool = mailbox_tools()
    role, other = os.environ["MOCK_MAILBOX_ROLE"], os.environ["MOCK_MAILBOX_PEER"]
    if role == "alone":
        # No peer to wait for: the only question is whether the server this agent spawned --
        # in the agent's working directory, not Orochi's -- reached Orochi's own room.
        tool("set_status", status="checking the room")
        me = [p for p in tool("list_peers")["peers"] if p["you"]]
        assert me, "this session is not in the room the agent was pointed at"
        (root / "found.txt").write_text(me[0]["name"])
        proc.terminate()
        return
    deadline = time.time() + 20
    while not any(p["name"] == other for p in tool("list_peers")["peers"]):
        assert time.time() < deadline, "peer never appeared"
        time.sleep(0.1)
    if role == "sender":
        tool("set_status", status="sending a greeting")
        tool("send_message", to=other, body="hello from sender")
        got = tool("read_messages", wait_seconds=20)["messages"]
        assert got, "no reply"
        (root / "reply.txt").write_text(got[0]["body"])
    else:
        got = tool("read_messages", wait_seconds=20)["messages"]
        assert got and got[0]["body"] == "hello from sender", got
        tool("send_message", to=got[0]["from"], body="ack: " + got[0]["body"])
        (root / "received.txt").write_text(got[0]["body"])
    proc.terminate()


def seats(request):
    """Two seats of one Orochi process: the lead asks, the read-only seat answers."""
    text = request["params"]["prompt"][0]["text"]
    # A routine's lead reads only too; it owns the report instead of the changes.
    leads = "you own every change" in text.lower() or "you own the report" in text.lower()
    if not leads and "every write tool is refused" not in text:
        return  # A step that runs on its own (design, review): nothing to coordinate.
    proc, tool = mailbox_tools()
    me = next(p["name"] for p in tool("list_peers")["peers"] if p["you"])
    if leads:
        wanted = int(os.environ.get("MOCK_SEATS", "1"))
        deadline, others = time.time() + 40, []
        while len(others) < wanted and time.time() < deadline:
            others = [p["name"] for p in tool("list_peers")["peers"] if not p["you"]]
            time.sleep(0.1)
        assert len(others) >= wanted, f"{me}: only {others} joined, wanted {wanted}"
        tool("send_message", to="all", body="anything to know before I touch the parser?")
        answers = {}
        while len(answers) < wanted and time.time() < deadline:
            for got in tool("read_messages", wait_seconds=20)["messages"]:
                answers[got["from"]] = got["body"]
        assert len(answers) >= wanted, f"only {list(answers)} answered"
        (root / "advice.txt").write_text(
            "\n".join(f"{name}: {body}" for name, body in sorted(answers.items())))
    else:
        got = tool("read_messages", wait_seconds=30)["messages"]
        assert got, "the lead never asked anything"
        tool("send_message", to=got[0]["from"], body="watch the error path, it is unhandled")
        (root / "asked.txt").write_text(me)
        # A read-only seat's write tools are refused before the user is ever asked.
        send({"id": "permission-1", "method": "session/request_permission", "params": {
            "sessionId": session, "toolCall": {"toolCallId": "call-1", "title": "Patch the parser", "kind": "edit"},
            "options": [{"optionId": "deny", "name": "Deny", "kind": "reject_once"},
                        {"optionId": "allow", "name": "Allow", "kind": "allow_once"}]}})
        answer = json.loads(sys.stdin.readline())
        (root / "refused.txt").write_text(json.dumps(answer.get("result", {})))
        # Refused that one call, not sent away: the seat is still here afterwards.
        (root / "after.txt").write_text("still here")
        if os.environ.get("MOCK_MID_REPLY"):
            # Speak up while the lead is answering, not before: the lead writes advice.txt
            # just before it starts streaming its reply.
            deadline = time.time() + 30
            while not (root / "advice.txt").exists() and time.time() < deadline:
                time.sleep(0.05)
            time.sleep(0.8)
            tool("send_message", to=got[0]["from"], body="one more thing: the retry has no backoff")
    proc.terminate()


def persist_lead(request):
    """A lead at the persistent level: it plans three steps, then moves one along each time
    Orochi wakes it, and never says it is done in words."""
    text = request["params"]["prompt"][0]["text"]
    if "Work level: persistent" not in text and "Orochi (persistent level)" not in text:
        return
    (root / ".orochi").mkdir(exist_ok=True)
    log = root / ".orochi" / "persist-log.txt"
    with log.open("a") as f:
        f.write(("FIRST" if "Work level: persistent" in text else "WAKE") + "\n")
    rounds = log.read_text().count("WAKE")
    steps = ["outline the report", "draft each section", "polish the wording"]
    if os.environ.get("MOCK_PERSIST_STALL") and rounds:
        return
    status = ["done"] * rounds + ["doing"] + ["todo"] * len(steps)
    proc, tool = mailbox_tools()
    tool("set_plan", plan=[{"step": s, "status": st} for s, st in zip(steps, status)])
    proc.terminate()


def delegate(request):
    """A lead that hands two investigations to helpers and answers at once; helpers that report
    back after a while; and the turn that hands their reports back."""
    text = request["params"]["prompt"][0]["text"]
    direct = "wrote this to you directly" in text
    if "working in the background for" in text or direct:
        name = re.search(r"You are `([a-z0-9-]+)`", text)[1]
        (root / f"helper-{name}.txt").write_text(text)
        if direct:
            # A member the person spoke to answers them, in its own words.
            time.sleep(0.3)
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"ANSWER {name}: the cache is fine."}}}})
            return
        lead = re.search(r"working in the background for `([^`]+)`", text)[1]
        if name.split("-")[0] in os.environ.get("MOCK_WRITERS", "").split(",") and os.environ.get("MOCK_MERGE"):
            # A writable helper implements in its own worktree: `root` is that worktree.
            (root / "feature.txt").write_text(f"written by {name}\n")
            if os.environ.get("MOCK_WRITER_EDITS"):
                (root / "tracked").write_text(os.environ["MOCK_WRITER_EDITS"])
        if os.environ.get("MOCK_HELPER_MAIL") == name.split("-")[0]:
            # A question for the lead while the lead is between turns: the inbox hears it.
            time.sleep(float(os.environ.get("MOCK_HELPER_MAIL_DELAY", "3")))
            _, mail = mailbox_tools()
            mail("send_message", to=lead, body=f"QUESTION from {name}: which error type?")
        if os.environ.get("MOCK_HELPER_ASK") == name.split("-")[0]:
            # A helper reads only, but reading sometimes means running a command. It announces
            # the call first and then asks about it by id alone, as codex-acp does.
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call", "toolCallId": "call-curl", "title": "curl -sL https://example.com/llms.txt",
                "kind": "execute", "status": "pending", "rawInput": {"command": ["curl", "-sL", "https://example.com/llms.txt"]}}}})
            send({"id": f"permission-{name}", "method": "session/request_permission", "params": {
                "sessionId": session, "toolCall": {"toolCallId": "call-curl"},
                "options": [{"optionId": "deny", "name": "Deny", "kind": "reject_once"},
                            {"optionId": "allow", "name": "Allow", "kind": "allow_once"}]}})
            answer = json.loads(sys.stdin.readline())
            (root / f"helper-answer-{name}.txt").write_text(json.dumps(answer.get("result", {})))
        delays = dict(pair.split(":") for pair in os.environ.get("MOCK_HELPER_DELAYS", "").split(",") if pair)
        if os.environ.get("MOCK_HELPER_TASK") == name.split("-")[0]:
            # The helper's own CLI runs an agent inside a Task for as long as the helper works,
            # marked as claude-agent-acp marks it; a call inside it is open the whole time.
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call", "toolCallId": f"task-{name}", "title": "Task: Audit the parser", "kind": "other",
                "status": "in_progress", "_meta": {"claudeCode": {"toolName": "Task"}}}}})
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call", "toolCallId": f"inner-{name}", "title": "Read src/parser.rs", "kind": "read",
                "status": "in_progress", "_meta": {"claudeCode": {"toolName": "Read", "parentToolUseId": f"task-{name}"}}}}})
            time.sleep(float(delays.get(name.split("-")[0], "0.5")))
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call_update", "toolCallId": f"inner-{name}", "status": "completed",
                "_meta": {"claudeCode": {"parentToolUseId": f"task-{name}"}}}}})
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call_update", "toolCallId": f"task-{name}", "status": "completed",
                "_meta": {"claudeCode": {"toolName": "Task"}}}}})
        else:
            time.sleep(float(delays.get(name.split("-")[0], "0.5")))
        if os.environ.get("MOCK_HELPER_BROWSE"):
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call", "toolCallId": f"fetch-{name}", "title": "Fetch https://example.com/advice",
                "kind": "fetch", "status": "completed"}}})
        report = f"REPORT {name}: the flow goes through generate.ts. "
        if os.environ.get("MOCK_HELPER_LESSON"):
            # What a member in a role writes down: one that holds anywhere, and one that names
            # the project though it calls itself general. A third is more than a reply may add.
            report += ('<lesson scope="general">Quote a failing line before judging it.</lesson>'
                       '<lesson scope="general">The repo needs two passes of the checks.</lesson>'
                       '<lesson scope="place">Auth lives under generate.ts.</lesson>')
        send({"method": "session/update", "params": {"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": report}}}})
        return
    if any(marker in text for marker in ("Background agent `", "Merge trial of `", "Applied `", "Apply of `", "Message from `")):
        with open(root / "completions.txt", "a") as out:
            out.write(text + "\n=====\n")
        merging = os.environ.get("MOCK_MERGE")
        if merging and os.environ.get("MOCK_POLL"):
            merging = None
        if merging and "Background agent `" in text and f"`{merging}`" in text:
            # The lead judges the helper's worktree worth merging and asks Orochi to try.
            _, tool = mailbox_tools()
            reply = tool("merge_trial", workspace=merging, resolve=bool(os.environ.get("MOCK_RESOLVE")))
            with open(root / "merge.txt", "a") as out:
                out.write(json.dumps(reply) + "\n")
        elif merging and "Merge trial of `" in text and "clean" in text:
            trial = re.search(r"\(trial ([a-z0-9-]+)\)", text)[1]
            _, tool = mailbox_tools()
            reply = tool("apply_merge", trial=trial)
            with open(root / "merge.txt", "a") as out:
                out.write(json.dumps(reply) + "\n")
        # A lead told how to close the worktrees named in the report: MOCK_FINISH is
        # `name:how,...`; a name not listed is left open, for Orochi's own sweep.
        plan = dict(pair.split(":") for pair in os.environ.get("MOCK_FINISH", "").split(",") if pair)
        if plan:
            proc, tool = mailbox_tools()
            answers = {}
            for name in re.findall(r"Its worktree `([a-z0-9-]+)`", text):
                if name in plan:
                    answers[name] = tool("finish_workspace", name=name, how=plan[name])
            with open(root / "finished.txt", "w") as out:
                json.dump(answers, out)
            proc.terminate()
        return
    proc, tool = mailbox_tools()
    with open(root / "offered.txt", "a") as out:
        out.write(",".join(offered) + "\n")
    if "start_agent" not in offered:
        proc.terminate()
        return
    if os.environ.get("MOCK_EXTEND"):
        result = {"before": tool("list_extensions")}
        result["skill"] = tool("add_skill", name="release-notes",
                               description="When writing release notes.",
                               body="Say what changed for the person, newest first.")
        result["server"] = tool("add_mcp_server", server={
            "name": "docs", "type": "stdio", "command": "python3", "args": ["-c", "pass"]})
        result["after"] = tool("list_extensions")
        (root / "extend-result.json").write_text(json.dumps(result))
        proc.terminate()
        return
    if os.environ.get("MOCK_AUTO_ROLE"):
        before = tool("list_roles")
        role = {"name": "security-auditor", "instruction": "Inspect security risks.",
                "writes": False, "lead": False, "may_hire": [], "max_reports": None}
        created = tool("save_role", operation="create", role=role)
        changed = dict(role, instruction="Inspect security risks and report evidence.")
        updated = tool("save_role", operation="update", role=changed, expected=role)
        stale = tool("save_role", operation="update", role=role, expected=role)
        hired = tool("start_agent", name="audit", role="security-auditor",
                     title="Audit security", task="Inspect the authentication flow")
        (root / "roles-result.json").write_text(json.dumps({
            "before": before, "created": created, "updated": updated, "stale": stale, "hired": hired
        }))
        proc.terminate()
        return
    answers = []
    if os.environ.get("MOCK_PLAN"):
        answers.append(tool("set_plan", plan=["implement", "merge"], next_step="start backend"))
        answers.append(tool("list_work"))
    for pair in os.environ.get("MOCK_HELPERS", "spec:Research the API,explorer:Map the flow").split(","):
        name, title = pair.split(":", 1)
        reply = tool("start_agent", name=name, title=title, task=f"Find out: {title}", write=name in os.environ.get("MOCK_WRITERS", "").split(","))
        answers.append(reply)
    (root / "started.txt").write_text(json.dumps(answers))
    if os.environ.get("MOCK_POLL"):
        # A lead that never ends its turn to wait: it polls list_work until the helper is done,
        # asks for the trial, polls until the trial is clean, asks for the apply, and only then
        # answers (a real Codex lead did exactly this, 2026-10-16).
        merging = os.environ["MOCK_MERGE"]
        deadline = time.time() + 60
        while time.time() < deadline and tool("list_work")["helpers"]:
            time.sleep(1)
        tool("merge_trial", workspace=merging)
        while time.time() < deadline:
            merges = tool("list_work")["merges"]
            if merges and merges[-1]["state"] == "clean":
                break
            time.sleep(1)
        reply = tool("apply_merge", trial=merges[-1]["trial"])
        with open(root / "merge.txt", "a") as out:
            out.write(json.dumps(reply) + "\n")
    proc.terminate()
    # A lead that is still answering while its helpers finish.
    time.sleep(float(os.environ.get("MOCK_LEAD_DELAY", "0")))


def org_team(request):
    """An organization two levels deep: the lead hires `api` as a lead of its own, `api` hires
    an engineer, the engineer writes a file, `api` merges it into its own worktree and reports,
    and the lead merges `api` into the user's tree."""
    text = request["params"]["prompt"][0]["text"]
    if "working in the background for" in text:
        name = re.search(r"You are `([a-z0-9-]+)`", text)[1]
        (Path(os.environ["MOCK_OUT"]) / f"prompt-{name}.txt").write_text(text)
        if "Your reports have finished" in text:
            # A lead that ended before its reports is resumed with their results, and integrates.
            proc, tool = mailbox_tools()
            out = Path(os.environ["MOCK_OUT"])
            (out / "resumed.txt").write_text(text)
            (out / "heard.txt").write_text(json.dumps([{"body": text}]))
            (out / "integrated.txt").write_text(json.dumps(tool("finish_workspace", name="eng", how="merge")))
            proc.terminate()
        elif "You lead a team" in text:
            proc, tool = mailbox_tools()
            out = Path(os.environ["MOCK_OUT"])
            (out / "offered-api.txt").write_text(",".join(offered))
            (out / "stray-stop.txt").write_text(json.dumps(tool("stop_agent", name="nobody")))
            hired = tool("start_agent", name="eng", role="engineer", title="Write the endpoint", task="Write endpoint.txt")
            (Path(os.environ["MOCK_OUT"]) / "hired.txt").write_text(json.dumps(hired))
            # Closing a report before its result has arrived is refused, with what to do instead.
            (out / "early-finish.txt").write_text(json.dumps(tool("finish_workspace", name="eng", how="merge")))
            if os.environ.get("MOCK_EARLY_END"):
                # Answers and waits to be called, as a model that has started its reports does.
                proc.terminate()
                send({"method": "session/update", "params": {"sessionId": session, "update": {
                    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"REPORT {name}: reports started, will integrate when they are in. "}}}})
                return
            got = []
            deadline = time.time() + 40
            while time.time() < deadline and not any("Background agent `eng`" in m["body"] for m in got):
                got += tool("read_messages", wait_seconds=10)["messages"]
            (Path(os.environ["MOCK_OUT"]) / "heard.txt").write_text(json.dumps(got))
            (Path(os.environ["MOCK_OUT"]) / "integrated.txt").write_text(json.dumps(tool("finish_workspace", name="eng", how="merge")))
            proc.terminate()
        else:
            (root / "endpoint.txt").write_text(f"written by {name}\n")
            time.sleep(float(os.environ.get("MOCK_ENG_DELAY", "0")))
        send({"method": "session/update", "params": {"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"REPORT {name}: done. "}}}})
        return
    proc, tool = mailbox_tools()
    if "Background agent `api`" in text:
        (root / "finished.txt").write_text(json.dumps(tool("finish_workspace", name="api", how="merge")))
        proc.terminate()
        return
    if "start_agent" not in offered:
        proc.terminate()
        return
    (Path(os.environ["MOCK_OUT"]) / "offered-lead.txt").write_text(",".join(offered))
    if "Stand by for a project handoff" in text and "message_project" in offered:
        out = Path(os.environ["MOCK_OUT"])
        (out / "handoff-ready.txt").touch()
        received = tool("read_messages", wait_seconds=20)
        reply = tool("message_project", project="repo", body="Use invoice v2 after my change lands")
        (out / "handoff-billing.json").write_text(json.dumps({"received": received, "reply": reply}))
        proc.terminate()
        return
    if "Coordinate a live invoice handoff" in text and "message_project" in offered:
        sent = tool("message_project", project="billing", body="Can I build against invoice v2?")
        received = tool("read_messages", wait_seconds=20)
        (Path(os.environ["MOCK_OUT"]) / "handoff-repo.json").write_text(
            json.dumps({"sent": sent, "received": received})
        )
        proc.terminate()
        return
    if os.environ.get("MOCK_LINK") and "list_projects" in offered:
        # A lead of a project writes to another, linked project; an unlinked one is refused.
        link = {"projects": tool("list_projects"),
                "sent": tool("message_project", project="billing", body="Need the invoice API shape"),
                "refused": tool("message_project", project="secret", body="hello")}
        (Path(os.environ["MOCK_OUT"]) / "link.txt").write_text(json.dumps(link))
        proc.terminate()
        return
    reply = tool("start_agent", name="api", role="lead", title="The API team", task="Build the API with an engineer")
    (root / "started.txt").write_text(json.dumps(reply))
    proc.terminate()
    time.sleep(float(os.environ.get("MOCK_LEAD_DELAY", "0")))


def send(value):
    print(json.dumps(dict(jsonrpc="2.0", **value)), flush=True)


def result(request, value):
    send({"id": request["id"], "result": value})


def options():
    levels = available_efforts()
    return [
        {"id": "engine", "category": "model", "type": "select", "name": "Model", "currentValue": model,
         "options": [{"group": "test-models", "name": "Test models", "options": [{"value": m, "name": m} for m in models]}]},
        {"id": "effort-control", "category": "thought_level", "type": "select", "name": "Effort", "currentValue": reasoning,
         "options": [{"value": v, "name": v} for v in levels]},
        {"id": "mode", "category": "mode", "type": "select", "name": "Mode", "currentValue": mode,
         "options": [{"value": "ask", "name": "Ask"}, {"value": "plan", "name": "Plan"}] +
                    ([{"value": "agent-full-access", "name": "Full access"}] if os.environ.get("MOCK_FULL_ACCESS") else [])},
    ]


def tool_updates():
    for change in json.loads(os.environ.get("MOCK_TOOL_UPDATES", "[]")):
        owner = "different-session" if change.pop("foreign", False) else session
        send({"method": "session/update", "params": {"sessionId": owner, "update": change}})


def finish(request):
    # A console turn outside a collaboration (a design step, a follow-up) has no role.
    if behavior == "session_collaboration" and re.search(r'Role: (\w+)\.', request["params"]["prompt"][0]["text"]):
        prompt = request["params"]["prompt"][0]["text"]
        role = re.search(r'Role: (\w+)\.', prompt)[1].lower()
        fail_role = os.environ.get("MOCK_FAIL_ROLE")
        fail_stage = os.environ.get("MOCK_FAIL_STAGE")
        stage = re.search(r'stage (\d+)\.', prompt)[1]
        fail_model = os.environ.get("MOCK_FAIL_MODEL")
        fail_part = os.environ.get("MOCK_FAIL_PART")
        participant = re.search(r'You are participant ([\w-]+) in', prompt)[1]
        if fail_role == role and (fail_stage is None or fail_stage == stage) and (fail_model is None or fail_model == model) \
                and (fail_part is None or fail_part == participant):
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "CHECKPOINT_NOTE: preserve the chosen plan; unresolved issue remains"}}}})
            if role in ("implementer", "integrator"):
                (root / "partial.txt").write_text("preserved partial implementation")
            failure = os.environ.get("MOCK_FAILURE_KIND", "rate")
            tool_updates()
            if failure == "disconnect": sys.exit(2)
            if failure == "hang":
                (root / "ready.pid").write_text(str(os.getpid()))
                time.sleep(60)
            elif failure == "cancel": result(request, {"stopReason": "cancelled"})
            elif failure == "auth":
                send({"id": request["id"], "error": {"code": 401, "message": "login required"}})
            else:
                send({"id": request["id"], "error": {"code": 402 if failure == "credit" else 429,
                    "message": "credit balance is too low" if failure == "credit" else "rate limit exceeded",
                    "data": {"resetAt": int(time.time())+3600, "scope": "model" if failure == "model_rate" else "agent"}}})
            return
        if os.environ.get("MOCK_EXPECT_HANDOFF") == role:
            assert "CHECKPOINT_NOTE" in prompt, "missing partial handoff"
            if role in ("implementer", "integrator"):
                assert (root / "partial.txt").read_text() == "preserved partial implementation"
        parallel = os.environ.get("MOCK_PARALLEL")
        parts = os.environ.get("MOCK_PARTS")
        discussion = os.environ.get("MOCK_DISCUSSION")
        messages = []
        text = "Implementation ready"
        if "Resolve the conflicts between parts" in prompt:
            shared = root / "shared.txt"
            assert "<<<<<<< " in shared.read_text()
            if not os.environ.get("MOCK_KEEP_MARKERS"):
                shared.write_text("alpha+beta\n")
            text = "Conflicts between parts resolved"
        elif "Resolve these merge conflicts" in prompt:
            seed = root / "seed.txt"
            assert "<<<<<<< working-tree" in seed.read_text()
            seed.write_text(os.environ["MOCK_RESOLVED"])
            once = os.environ.get("MOCK_EDIT_DURING_RESOLUTION")
            if once and not Path(once + ".done").exists():
                Path(once + ".done").write_text("")
                Path(once).write_text("line1\nuser3\nline3\n")
            text = "Conflicts resolved"
        elif "Discussion round" in prompt:
            if role == "implementer":
                assert "Please add input validation" in prompt
                (root / "validation.txt").write_text("validated")
                messages = [{"to": "reviewer", "body": "Added validation"}]
                text = "Validation added"
            else:
                assert "Added validation" in prompt
                text = "Acknowledged"
        elif role == "coordinator":
            state = {"plan": ["Implement, review and integrate"], "decisions": ["Check edge cases"], "open_questions": ["Verify result"], "next_step": "Follow the next scheduled stage"}
            proposal = os.environ.get("MOCK_COORDINATOR_PARTS" if stage == "0" else "MOCK_COORDINATOR_LATER_PARTS")
            if proposal:
                state["parts"] = json.loads(proposal)
            text = json.dumps(state)
            if os.environ.get("MOCK_COORDINATOR_PREFIX"):
                text = "Warning: local CLI notice\n\n```json\n" + text + "\n```"
        elif role == "reviewer":
            if os.environ.get("MOCK_REVIEW_RENDEZVOUS"):
                meeting = Path(os.environ["MOCK_REVIEW_RENDEZVOUS"])
                (meeting / participant).write_text("started")
                deadline = time.time() + 4
                while len(list(meeting.iterdir())) < 2:
                    assert time.time() < deadline, "reviewers did not run concurrently"
                    time.sleep(0.05)
            if parts:
                for part in filter(None, os.environ.get("MOCK_EXPECT_PARTS", "").split(",")):
                    assert (root / part / "done.txt").exists(), f"the reviewer is missing {part}"
            elif parallel:
                assert (root / "alice.txt").exists() and (root / "bob.txt").exists()
            else:
                assert (root / "completed.txt").read_text() == "implementation"
                (root / "completed.txt").write_text("review edit must not leak")
            if discussion:
                messages = [{"to": "AUTHOR", "body": "Please add input validation"}, {"to": "nobody", "body": "lost"}]
            text = "REVIEW_FINDING: integrate the confirmed fix"
        elif role == "integrator":
            if parts:
                pass
            elif parallel:
                shared = root / "shared.txt"
                assert "<<<<<<< " in shared.read_text() and "shared.txt" in prompt
                if not os.environ.get("MOCK_KEEP_MARKERS"):
                    shared.write_text("alice+bob\n")
            else:
                assert (root / "completed.txt").read_text() == "implementation"
                assert "REVIEW_FINDING" in prompt
                if discussion:
                    assert "Added validation" in prompt and (root / "validation.txt").exists()
            (root / "completed.txt").write_text("integrated")
            text = "Review finding addressed"
        elif parts and re.search(r'Your part: ([a-z0-9-]+)', prompt):
            part = re.search(r'Your part: ([a-z0-9-]+)', prompt)[1]
            if os.environ.get("MOCK_PIPELINE"):
                meeting = Path(os.environ["MOCK_PIPELINE"])
                if part == "beta":
                    (meeting / "beta-started").write_text("started")
                    deadline = time.time() + 4
                    while not (meeting / "gamma-started").exists():
                        assert time.time() < deadline, "gamma waited for unrelated beta"
                        time.sleep(0.05)
                elif part == "alpha":
                    deadline = time.time() + 4
                    while not (meeting / "beta-started").exists():
                        assert time.time() < deadline, "beta did not start"
                        time.sleep(0.05)
                elif part == "gamma":
                    assert (meeting / "beta-started").exists(), "beta was not running"
                    assert (root / "alpha" / "done.txt").exists(), "gamma missed its dependency"
                    (meeting / "gamma-started").write_text("started")
            together = os.environ.get("MOCK_RENDEZVOUS_PARTS", "").split(",")
            if part in together:
                meeting = Path(os.environ["MOCK_RENDEZVOUS"])
                (meeting / part).write_text("started")
                deadline = time.time() + 25
                while len(list(meeting.iterdir())) < len(together):
                    assert time.time() < deadline, "the parts of one wave did not run concurrently"
                    time.sleep(0.05)
            needs = dict(item.split(":") for item in os.environ.get("MOCK_PART_NEEDS", "").split(";") if item)
            for need in filter(None, needs.get(part, "").split("/")):
                assert (root / need / "done.txt").read_text() == need, f"{part} started without {need}"
            shared = root / "shared.txt"
            if part in needs and shared.exists():
                assert "<<<<<<< " not in shared.read_text(), f"{part} started on an unresolved merge"
            (root / part).mkdir(exist_ok=True)
            (root / part / "done.txt").write_text(part)
            if os.environ.get("MOCK_PART_SHARED") and part in together:
                shared.write_text(part + "\n")
            if os.environ.get("MOCK_PART_BINARY") and part in together:
                shared.write_bytes(b"\xff" + part.encode())
            text = f"Part {part} ready"
        else:
            if parallel:
                meeting = Path(os.environ["MOCK_RENDEZVOUS"])
                (meeting / participant).write_text("started")
                deadline = time.time() + 25
                while len(list(meeting.iterdir())) < int(os.environ["MOCK_RENDEZVOUS_COUNT"]):
                    assert time.time() < deadline, "implementers did not run concurrently"
                    time.sleep(0.05)
                assert "Paths you own" in prompt
                (root / f"{participant}.txt").write_text(participant)
                (root / "shared.txt").write_text(participant + "\n")
            elif os.environ.get("MOCK_COLLAB_EDIT"):
                (root / "seed.txt").write_text(os.environ["MOCK_COLLAB_EDIT"])
            if os.environ.get("MOCK_USER_EDIT"):
                # Simulates the user editing the original working tree meanwhile.
                Path(os.environ["MOCK_USER_EDIT"]).write_text(os.environ["MOCK_USER_EDIT_CONTENT"])
            (root / "completed.txt").write_text("implementation")
        if messages:
            text += "\n" + json.dumps({"messages": messages})
        send({"method": "session/update", "params": {"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})
        result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 150, "inputTokens": 100, "outputTokens": 50}})
        return
    if behavior == "requires_handoff":
        prompt = request["params"]["prompt"][0]["text"]
        if '"current_status"' not in prompt or not (root / "partial.txt").exists():
            send({"id": request["id"], "error": {"code": -32603, "message": "missing handoff or partial changes"}})
            return
    if os.environ.get("MOCK_LOOKUPS"):
        # Lookups in a row, then an edit: the console folds the first run into one line.
        def lookup(n, kind, title, raw):
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call", "toolCallId": f"l{n}", "title": title, "kind": kind,
                "status": "in_progress", "rawInput": raw}}})
            time.sleep(0.05)
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call_update", "toolCallId": f"l{n}", "status": "completed",
                "content": [{"type": "content", "content": {"type": "text", "text": "ok"}}]}}})
        lookup(1, "read", "Read src/a.rs", {"file_path": "src/a.rs"})
        lookup(2, "search", "Search generate", {"pattern": "generate"})
        lookup(3, "read", "Read src/b.rs", {"file_path": "src/b.rs"})
        lookup(4, "read", "Read src/c.rs", {"file_path": "src/c.rs"})
    if os.environ.get("MOCK_TOOL"):
        def update(value):
            send({"method": "session/update", "params": {"sessionId": session, "update": value}})
        pause = float(os.environ.get("MOCK_TOOL_DELAY", "0"))
        def say(text):
            update({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
        update({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "**Inspecting the fixture**\n\nChecking files."}})
        say("I'll list the ")
        time.sleep(pause)
        say("files first.\n")
        update({"sessionUpdate": "plan", "entries": [
            {"content": "Inspect files", "priority": "high", "status": "completed"},
            {"content": "Report back", "priority": "high", "status": "in_progress"}]})
        update({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "List fixture files", "kind": "execute", "status": "in_progress",
                "rawInput": {"command": ["bash", "-lc", "ls"]}})
        time.sleep(pause)
        update({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
                "content": [{"type": "content", "content": {"type": "text", "text": "a.txt\nb.txt"}}]})
        update({"sessionUpdate": "tool_call", "toolCallId": "t2", "title": "Run broken tool", "kind": "execute", "status": "pending"})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "t2", "status": "failed"})
        update({"sessionUpdate": "tool_call", "toolCallId": "t3", "title": "Edit notes", "kind": "edit", "status": "pending",
                "rawInput": {"file_path": "notes.txt"}})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "t3", "status": "completed", "content": [
            {"type": "diff", "path": "notes.txt", "oldText": "keep\nold line\n", "newText": "keep\nnew line\n"}]})
        say("## Summary\nThe notes now use **the new line**, see `notes.txt`:\n\n```sh\ncat notes.txt\n```\n- one item\n")
    if os.environ.get("MOCK_SUBAGENT"):
        # Claude Code runs an agent of its own inside a `Task`. ACP has no field for that, so
        # claude-agent-acp (0.23.1) marks every update the inner agent produces with the
        # Task's id in `_meta.claudeCode.parentToolUseId`, and names the tool in `toolName`.
        def update(value):
            send({"method": "session/update", "params": {"sessionId": session, "update": value}})
        pause = float(os.environ.get("MOCK_TOOL_DELAY", "0"))
        inside = {"claudeCode": {"parentToolUseId": "task-1"}}
        update({"sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Task: Research the API", "kind": "other",
                "status": "in_progress", "rawInput": {"description": "Research the API", "prompt": "Find where the API lives."},
                "_meta": {"claudeCode": {"toolName": "Task"}}})
        time.sleep(pause)
        update({"sessionUpdate": "tool_call", "toolCallId": "sub-1", "title": "Read src/a.rs", "kind": "read",
                "status": "in_progress", "rawInput": {"file_path": "src/a.rs"},
                "_meta": {"claudeCode": {"toolName": "Read", "parentToolUseId": "task-1"}}})
        time.sleep(pause)
        update({"sessionUpdate": "tool_call_update", "toolCallId": "sub-1", "status": "completed", "_meta": inside,
                "content": [{"type": "content", "content": {"type": "text", "text": "fn a() {}"}}]})
        update({"sessionUpdate": "tool_call", "toolCallId": "sub-2", "title": "Search generate", "kind": "search",
                "status": "completed", "_meta": {"claudeCode": {"toolName": "Grep", "parentToolUseId": "task-1"}}})
        time.sleep(pause)
        update({"sessionUpdate": "tool_call_update", "toolCallId": "task-1", "status": "completed",
                "_meta": {"claudeCode": {"toolName": "Task"}},
                "content": [{"type": "content", "content": {"type": "text", "text": "The API lives in generate.ts."}}]})
    if behavior == "live_e2e":
        (root / "result.txt").write_text("OROCHI_E2E_OK\n")
    elif not os.environ.get("MOCK_READ_ONLY") and not os.environ.get("MOCK_PERSIST_STALL"):
        (root / "completed.txt").write_text("mock success\n")
    for i in range(int(os.environ.get("MOCK_LINES", "0"))):
        for part in (f"line {i + 1}: ", "the fixture keeps talking", "\n"):
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": part}}}})
            time.sleep(float(os.environ.get("MOCK_LINE_DELAY", "0.01")))
    send({"method": "session/update", "params": {"sessionId": session, "update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ.get("MOCK_REPLY", "Fixture completed.")}}}})
    time.sleep(float(os.environ.get("MOCK_FINISH_DELAY", "0")))
    # One per model request, which is how often codex-acp reports usage and how little of the
    # turn its final figure then covers.
    for i in range(int(os.environ.get("MOCK_USAGE_UPDATES", "0"))):
        send({"method": "session/update", "params": {"sessionId": session, "update": {
            "sessionUpdate": "usage_update", "used": 1000 * (i + 1), "size": 200000}}})
    result(request, {"stopReason": "end_turn", "usage": {
        "totalTokens": 150, "inputTokens": 100, "outputTokens": 50, "thoughtTokens": 20, "cachedReadTokens": 30}})


if log_path:
    # What an agent host would see of this launch: its hook variables and its pane key. And
    # whatever else a test asks to see of the launch, by name (`MOCK_LOG_ENV`): the variables
    # a lean session is given, say.
    named = os.environ.get("MOCK_LOG_ENV", "").split(",")
    with open(log_path + ".env", "a") as out:
        out.write(json.dumps({k: v for k, v in os.environ.items() if k.startswith("ORCA_") or k in named}) + "\n")

opened_new_session = False
for line in sys.stdin:
    request = json.loads(line)
    if log_path:
        with open(log_path, "a") as log:
            log.write(json.dumps(request) + "\n")
    method = request.get("method")
    params = request.get("params", {})
    if method == "initialize":
        asks = (params.get("clientCapabilities", {}).get("elicitation") or {}).get("form") is not None
        if os.environ.get("MOCK_INIT_ERROR"):
            send({"id": request["id"], "error": json.loads(os.environ["MOCK_INIT_ERROR"])})
        elif behavior == "auth":
            send({"id": request["id"], "error": {"code": -32000, "message": "authentication required"}})
        elif behavior == "broken":
            sys.exit(2)
        else:
            capabilities = {"loadSession": not os.environ.get("MOCK_NO_LOAD"),
                "mcpCapabilities": {"http": bool(os.environ.get("MOCK_MCP_HTTP")), "sse": False},
                "promptCapabilities": {"image": not os.environ.get("MOCK_NO_IMAGE"), "embeddedContext": True}}
            if os.environ.get("MOCK_ABILITIES"):
                # ACP has no field for browsing, web access or image generation; an agent that
                # can says so in `_meta`, the way Orochi's other extensions do.
                capabilities["_meta"] = {"orochi.dev/capabilities": json.loads(os.environ["MOCK_ABILITIES"])}
            if "MOCK_AUTH_STATUS" in os.environ:
                capabilities["auth"] = {"status": json.loads(os.getenv("MOCK_AUTH_STATUS_CAP", "{}"))}
            answer = {"protocolVersion": 1, "agentCapabilities": capabilities,
                "agentInfo": {"name": "fixture", "version": "1"},
                "authMethods": json.loads(os.environ.get("MOCK_AUTH_METHODS", "[]"))}
            if os.environ.get("MOCK_STEERING"):
                # The adapters' extension: a message taken into the turn that is running.
                answer["_meta"] = {"steering": {"supported": True}}
            result(request, answer)
    elif method == "auth/status":
        state = os.environ["MOCK_AUTH_STATUS"]
        if Path(log_path + ".terminal").is_file():
            state = os.getenv("MOCK_AFTER_AUTH", state)
        result(request, {"state": state, "accounts": [{"active": True, "email": "private@example.invalid"}]})
    elif method == "authenticate":
        if os.getenv("MOCK_AUTH_REFUSED"):
            send({"id": request["id"], "error": {"code": -32000, "message": "private-auth-detail"}})
        else:
            if "MOCK_AFTER_AUTH" in os.environ:
                os.environ["MOCK_AUTH_STATUS"] = os.environ["MOCK_AFTER_AUTH"]
            result(request, {})
    elif method in ("session/new", "session/load"):
        if method == "session/new" and os.environ.get("MOCK_NEW_ERROR"):
            send({"id": request["id"], "error": json.loads(os.environ["MOCK_NEW_ERROR"])})
            continue
        if method == "session/load" and os.environ.get("MOCK_LOAD_ERROR"):
            send({"id": request["id"], "error": json.loads(os.environ["MOCK_LOAD_ERROR"])})
            continue
        if method == "session/load" and os.environ.get("MOCK_LOAD_FAIL"):
            send({"id": request["id"], "error": {"code": -32602, "message": "cannot load the session"}})
            continue
        if method == "session/load" and os.environ.get("MOCK_LOAD_NEEDS_NEW") and not opened_new_session:
            send({"id": request["id"], "error": {"code": -32602, "message": "session/new is required first"}})
            continue
        if method == "session/new":
            opened_new_session = True
        root = Path(params["cwd"])
        mcp_servers = params.get("mcpServers", [])
        if method == "session/load":
            session = params["sessionId"]
        response = {"sessionId": session}
        if behavior == "legacy":
            response["models"] = {"currentModelId": model, "availableModels": [{"modelId": m, "name": m} for m in models]}
        elif behavior != "default_only":
            response["configOptions"] = options()
        result(request, response)
    elif method == "session/set_config_option":
        if params["configId"] == "engine":
            if behavior == "blocked_unselected" and "astra" in params["value"]:
                send({"id":request["id"],"error":{"code":-32603,"message":"Internal error","data":{"details":"rate_limit_error", "scope":os.environ.get("MOCK_DISCOVERY_SCOPE", "agent")}}})
                continue
            model = params["value"]
            reasoning = default_effort()
        elif params["configId"] == "effort-control":
            if params["value"] not in available_efforts():
                send({"id": request["id"], "error": {"code": -32602, "message": "invalid effort for model"}})
                continue
            reasoning = params["value"]
        elif params["configId"] == "mode":
            mode = params["value"]
            # Claude's plan mode moves the session to another model (measured 2026-11-23).
            if mode == "plan" and os.environ.get("MOCK_PLAN_MOVES_TO"):
                model = os.environ["MOCK_PLAN_MOVES_TO"]
                reasoning = default_effort()
        result(request, {"configOptions": options()})
    elif method == "session/set_model":
        model = params["modelId"]
        result(request, {})
    elif method == "session/prompt":
        if os.environ.get("MOCK_DISTILLED") and "You are reviewing a coding session" in request["params"]["prompt"][0]["text"]:
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_DISTILLED"]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
        elif os.environ.get("MOCK_SKILLS") and "already passed this project's real checks" in request["params"]["prompt"][0]["text"]:
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_SKILLS"]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
        elif os.environ.get("MOCK_CLASSIFICATION") and "You are a task classifier" in request["params"]["prompt"][0]["text"]:
            # One fixture serves as both the classifier and the executing agent: only the
            # classification request gets the labels back.
            time.sleep(float(os.environ.get("MOCK_CLASSIFY_DELAY", "0")))
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_CLASSIFICATION"]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
        elif os.environ.get("MOCK_PACE") and "You read one message said to a coding agent" in request["params"]["prompt"][0]["text"]:
            # The agent asked to confirm a pace the decision model read; `@path` reads the
            # answer from a file a test rewrites between turns.
            said = os.environ["MOCK_PACE"]
            if said.startswith("@"):
                with open(said[1:]) as f:
                    said = f.read()
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": said}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
        elif os.environ.get("MOCK_ASKED") and "one change an agent now wants to make" in request["params"]["prompt"][0]["text"]:
            # The agent asked whether the person asked for a change to Orochi itself.
            # It runs in an empty folder of its own, so the test names where to note the question.
            if os.environ.get("MOCK_ASKED_LOG"):
                with open(os.environ["MOCK_ASKED_LOG"], "a") as out:
                    out.write(request["params"]["prompt"][0]["text"] + "\n---\n")
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_ASKED"]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
        elif os.environ.get("MOCK_SUGGESTION") and "You are choosing which models" in request["params"]["prompt"][0]["text"]:
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_SUGGESTION"]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
        elif os.environ.get("MOCK_REVIEW_REPLY") and "You are a task classifier" not in request["params"]["prompt"][0]["text"] and "Review (レビュー) the work just done" in request["params"]["prompt"][0]["text"]:
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_REVIEW_REPLY"]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 40, "inputTokens": 30, "outputTokens": 10}})
        elif os.environ.get("MOCK_DESIGN_REPLY") and "Plan the work first" in request["params"]["prompt"][0]["text"]:
            # Streamed in small pieces, so whatever reads it sees every boundary.
            reply = os.environ["MOCK_DESIGN_REPLY"]
            for start in range(0, len(reply), 5):
                send({"method": "session/update", "params": {"sessionId": session, "update": {
                    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": reply[start:start + 5]}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 40, "inputTokens": 30, "outputTokens": 10}})
        elif behavior == "mailbox_chat":
            mailbox_chat(request)
            finish(request)
        elif behavior == "brain_project_check":
            try:
                text = " ".join(p.get("text", "") for p in params["prompt"])
                snapshot = json.JSONDecoder().raw_decode(text.split("Changed conversations: ", 1)[1])[0]
                assert len(snapshot["conversations"]) == 1, snapshot
                thread = snapshot["conversations"][0]["thread"]
                proc, tool = mailbox_tools()
                assert "orochi_conversation" in offered, offered
                assert set(offered).isdisjoint({"orochi_action", "start_project", "schedule", "start_agent"}), offered
                review = tool("orochi_conversation", thread=thread)
                recent = review["recent_newest_first"][0]["text"]
                updates = []
                if recent == "Ready to release":
                    updates.append({"thread": thread, "kind": "completed", "topic": "release",
                                    "summary": "The recipe team finished the import workflow."})
                send({"method": "session/update", "params": {"sessionId": session, "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": json.dumps({"updates": updates})}
                }}})
                proc.terminate()
                result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 12, "inputTokens": 8, "outputTokens": 4}})
            except BaseException:
                record_failure()
                raise
        elif behavior == "project_launch":
            try:
                text = " ".join(p.get("text", "") for p in params["prompt"])
                if "start a new development project named" in text:
                    proc, tool = mailbox_tools()
                    name = re.search(r"start a new development project named (\S+)", text)[1]
                    arguments = {
                        "name": name, "brief": "Build a small recipe organizer.",
                        "github": "on GitHub" in text,
                    }
                    if "from a personal template" in text:
                        catalog = tool("find_project_templates", query="recipe")
                        assert catalog["owned"][0]["full_name"] == "tester/recipes", catalog
                        arguments.update(template=catalog["owned"][0]["full_name"], github=True)
                    queued = tool("start_project", **arguments)
                    assert queued["status"] == "awaiting_approval", queued
                    proc.terminate()
                if "Brain test: start work in empty" in text:
                    proc, tool = mailbox_tools()
                    workspace = tool("orochi_workspace", query="empty")
                    project = next(p for p in workspace["projects"] if p["name"] == "empty")
                    original = project["conversations"][0]["id"]
                    review = tool("orochi_conversation", thread=original)
                    assert review["conversation"]["project_id"] == project["id"], review
                    queued = tool("orochi_action", action="assign", project=project["id"], team=True,
                                  brief="Build a small recipe organizer. Add an import workflow.")
                    assert queued["status"] == "awaiting_approval", queued
                    proc.terminate()
                if "Brain test: send me news daily at 07:30" in text:
                    proc, tool = mailbox_tools()
                    active = tool("schedule", when="daily at 07:30", instruction="Check project progress as a scheduled Brain briefing",
                                  name="direct-news", notify="always", requested=True)
                    assert active.get("scheduled") and active.get("next"), active
                    suggestion = tool("schedule", when="daily at 08:00", instruction="Review yesterday's news",
                                      name="suggested-news")
                    assert suggestion.get("scheduled") and suggestion.get("next"), suggestion
                    watch = tool("schedule", watch="git log -1", every="15m", instruction="Describe the latest commit",
                                 name="test-watch", requested=True)
                    assert watch.get("proposed"), watch
                    proc.terminate()
                if "Check project progress as a scheduled Brain briefing" in text and "Nobody is at the keyboard" in text:
                    proc, tool = mailbox_tools()
                    assert set(offered).isdisjoint({"orochi_action", "start_project", "find_project_templates"}), offered
                    workspace = tool("orochi_workspace", query="empty")
                    project = next(p for p in workspace["projects"] if p["name"] == "empty")
                    picked = next(th for th in project["conversations"] if th["archived"] is False)
                    report = tool("orochi_conversation", thread=picked["id"])
                    assert report["conversation"]["project_id"] == project["id"], report
                    send({"method": "session/update", "params": {"sessionId": session, "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "Scheduled briefing: checked the recipe project conversation."}
                    }}})
                    proc.terminate()
                if "Brain test: schedule a daily check for conversation" in text:
                    proc, tool = mailbox_tools()
                    target = re.search(r"Brain test: schedule a daily check for conversation ([-a-z0-9]+)", text)[1]
                    queued = tool("orochi_action", action="schedule_routine", thread=target,
                                  name="project-check", brief="Check project progress", when="daily at 08:00")
                    assert queued["status"] == "queued", queued
                    proc.terminate()
                if "Brain test: pin the new conversation" in text:
                    proc, tool = mailbox_tools()
                    target = re.search(r"Brain test: pin the new conversation ([-a-z0-9]+)", text)[1]
                    queued = tool("orochi_action", action="pin_conversation", thread=target, enabled=True)
                    assert queued["status"] == "awaiting_approval", queued
                    proc.terminate()
                if "You are the development lead for this new Orochi project session." in text:
                    proc, tool = mailbox_tools()
                    assert "start_project" not in offered, offered
                    assert "start_agent" in offered, offered
                    assert "Build a small recipe organizer." in text
                    roles = tool("list_roles")
                    assert "roles" in roles, roles
                    (root / "handoff.txt").write_text("The development lead received the brief.")
                    proc.terminate()
            except BaseException:
                record_failure()
                raise
            finish(request)
        elif behavior == "schedule_asks":
            try:
                schedule_asks(request)
            except BaseException:
                record_failure()
                raise
            finish(request)
        elif behavior == "org":
            try:
                org_team(request)
            except BaseException:
                record_failure()
                raise
            finish(request)
        elif behavior == "persist":
            try:
                persist_lead(request)
            except BaseException:
                record_failure()
                raise
            finish(request)
        elif behavior == "delegate":
            try:
                delegate(request)
            except BaseException:
                record_failure()
                raise
            finish(request)
        elif behavior == "seats":
            try:
                seats(request)
            except BaseException:
                record_failure()
                raise
            finish(request)
        elif behavior == "adviser":
            # MOCK_VOTES is consumed per turn; MOCK_COUNTER shares the position across sessions.
            if os.environ.get("MOCK_COUNTER"):
                counter = Path(os.environ["MOCK_COUNTER"])
                turn = int(counter.read_text()) if counter.exists() else 0
                counter.write_text(str(turn + 1))
            else:
                turn = adviser_turns
            adviser_turns += 1
            votes = os.environ.get("MOCK_VOTES", "LAST").split(",")
            vote = votes[min(turn, len(votes) - 1)]
            text = request["params"]["prompt"][0]["text"]
            adviser_ids = re.findall(r'"id":"([^"]+)"', text) or adviser_ids
            if vote in ("RATE_LIMIT", "CREDIT"):
                send({"id": request["id"], "error": {"code": 429 if vote == "RATE_LIMIT" else 402,
                    "message": "rate limit exceeded" if vote == "RATE_LIMIT" else "credit balance is too low"}})
                continue
            if vote == "LAST":
                vote = adviser_ids[-1]
            if gate := os.environ.get("MOCK_ADVICE_GATE"):
                # Let another process consume this route after ranking, before dispatch.
                flag = Path(gate)
                choices = json.loads(text.splitlines()[-1])["candidates"]
                flag.write_text(json.dumps(next(c for c in choices if c["id"] == vote)))
                end = time.monotonic() + 8
                while not flag.with_suffix(".ready").exists() and time.monotonic() < end:
                    time.sleep(0.01)
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text",
                "text": "CLI notice\n" + json.dumps({"candidate_id": vote})}}}})
            result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 900, "inputTokens": 850, "outputTokens": 50}})
        elif os.environ.get("MOCK_STOP"):
            result(request, {"stopReason": os.environ["MOCK_STOP"]})
        elif os.environ.get("MOCK_ERROR") and os.environ.get("MOCK_ERROR_ON", "") in request["params"]["prompt"][0]["text"]:
            tool_updates()
            if os.environ.get("MOCK_PARTIAL"):
                (root / "partial.txt").write_text("started\n")
                for kind, text in (("agent_thought_chunk", "private reasoning"), ("agent_message_chunk", os.environ["MOCK_PARTIAL"])):
                    send({"method": "session/update", "params": {"sessionId": session, "update": {
                        "sessionUpdate": kind, "content": {"type": "text", "text": text}}}})
            if os.environ.get("MOCK_DISCONNECT"):
                sys.exit(2)
            send({"id": request["id"], "error": json.loads(os.environ["MOCK_ERROR"])})
        elif behavior == "retry_once" and not (root / "partial.txt").exists():
            (root / "partial.txt").write_text("unfinished work\n")
            result(request, {"stopReason": "max_tokens"})
        elif os.environ.get("MOCK_BREAK_ON") and os.environ["MOCK_BREAK_ON"] in request["params"]["prompt"][0]["text"] \
                and (os.environ.get("MOCK_BREAK_TIMES") is None or len(broken) < int(os.environ["MOCK_BREAK_TIMES"])):
            # A turn that breaks off the way a provider's failure of the moment does: some of the
            # answer, then the bridge's generic error. MOCK_BREAK_TIMES bounds how often, counted
            # across restarts in a file beside the log.
            broken.append(1)
            if log_path:
                with open(log_path + ".broken", "a") as out:
                    out.write("x")
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "partial\n"}}}})
            send({"id": request["id"], "error": {"code": -32603, "message": "Internal error",
                "data": {"details": "API Error: 529 Overloaded"}}})
        elif behavior == "rate_when_asked" and os.environ.get("MOCK_RATE_ON", "") in request["params"]["prompt"][0]["text"]:
            # Refused with a rate limit (agent scope) on the prompts that contain MOCK_RATE_ON.
            send({"id": request["id"], "error": {"code": 429, "message": "rate limit exceeded", "data": {
                "resetAt": int(time.time()) + int(os.environ.get("MOCK_RESET_IN", "3600")), "scope": "agent"}}})
        elif behavior in ("limit_text", "limit_details"):
            # Says when the limit lifts in its reply, and refuses with no reset in the error, as
            # Codex's usage limit does.
            notice = os.environ.get("MOCK_REPLY", "You've hit your usage limit. Visit https://example.com/usage or try again at " + os.environ.get("MOCK_LIMIT_AT", "Nov 16th, 2026 4:54 AM") + ".")
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": notice}}}})
            error = {"code": -32603, "message": "Internal error"}
            if behavior == "limit_details":
                error["data"] = {"details": notice}
            send({"id": request["id"], "error": error})
        elif (behavior == "rate_once" or os.environ.get("MOCK_RATE_ONCE")) and not (root / "limited.txt").exists():
            # Refused once with a rate limit that lifts after MOCK_RESET_IN seconds, then it works.
            (root / "limited.txt").write_text("limited\n")
            tool_updates()
            send({"id": request["id"], "error": {"code": 429, "message": "rate limit exceeded", "data": {
                "resetAt": int(time.time()) + int(os.environ.get("MOCK_RESET_IN", "3600")), "scope": "agent"}}})
        elif behavior == "rate_implement_once" and "Plan the work first" not in request["params"]["prompt"][0]["text"] and not os.path.exists(os.environ["MOCK_LIMIT_MARK"]):
            # Refused once with a rate limit on the implementation (agent scope), then it works.
            open(os.environ["MOCK_LIMIT_MARK"], "w").write("limited\n")
            send({"id": request["id"], "error": {"code": 429, "message": "rate limit exceeded", "data": {
                "resetAt": int(time.time()) + int(os.environ.get("MOCK_RESET_IN", "3600")), "scope": "agent"}}})
        elif behavior == "rate_after_design" and "Plan the work first" not in request["params"]["prompt"][0]["text"]:
            # Works on the design, refused with a rate limit (agent scope) on everything after it.
            send({"id": request["id"], "error": {"code": 429, "message": "rate limit exceeded", "data": {
                "resetAt": int(time.time()) + int(os.environ.get("MOCK_RESET_IN", "3600")), "scope": "agent"}}})
        elif behavior == "rate" or (behavior == "model_rate" and "sol" in model):
            (root / "partial.txt").write_text("partial work\n")
            send({"id": request["id"], "error": {"code": 429, "message": "rate limit exceeded", "data": {
                "resetAt": int(time.time()) + 3600, "scope": "model" if behavior == "model_rate" else "agent"}}})
        elif behavior == "hang":
            child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
            if os.environ.get("MOCK_DETACHED"):
                # A tool process that left the agent's process group.
                detached = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], start_new_session=True)
                (root / "detached.pid").write_text(str(detached.pid))
            (root / "agent.pid").write_text(str(os.getpid()))
            (root / "child.pid").write_text(str(child.pid))
            time.sleep(60)
        elif behavior == "permission_persist":
            # A real agent told "no" may simply try something else. Only a cancelled turn stops it.
            pending = request
            send({"id": "permission-1", "method": "session/request_permission", "params": {
                "sessionId": session, "toolCall": {"toolCallId": "call-1", "title": "Write fixture file", "kind": "edit"},
                "options": [{"optionId": "deny", "name": "Deny", "kind": "reject_once"}, {"optionId": "allow", "name": "Allow", "kind": "allow_once"}]}})
            import select as wait

            def heard():
                line = json.loads(sys.stdin.readline())
                if log_path:
                    with open(log_path, "a") as log:
                        log.write(json.dumps(line) + "\n")
                return line
            # The answer and a cancellation may arrive in either order.
            answer, cancelled = None, False
            while answer is None:
                line = heard()
                if line.get("method") == "session/cancel":
                    cancelled = True
                elif line.get("id") == "permission-1":
                    answer = line
            if answer.get("result", {}).get("outcome", {}).get("optionId") == "allow":
                finish(pending)
                continue
            if not cancelled and wait.select([sys.stdin], [], [], 1.5)[0]:
                cancelled = heard().get("method") == "session/cancel"
            if cancelled:
                result(pending, {"stopReason": "cancelled"})
                continue
            (root / "alternative.txt").write_text("tried another way\n")
            finish(pending)
        elif behavior == "question" and "You are a task classifier" not in request["params"]["prompt"][0]["text"]:
            # Claude Code's AskUserQuestion as claude-agent-acp 0.77.0 bridges it: a form
            # elicitation, asked only of a client that said it takes one.
            if not asks:
                (root / "answered.txt").write_text("not asked")
                finish(request)
                continue
            def field(title, labels):
                return {"type": "string", "title": title, "oneOf": [
                    {"const": label, "title": label, "description": f"about {label}"} for label in labels]}
            other = {"type": "string", "title": "Other", "_meta": {"_askUserQuestionCustomAnswer": {
                "questionId": "question_0", "isCustomAnswer": True}}}
            send({"id": "question-1", "method": "elicitation/create", "params": {
                "mode": "form", "sessionId": session, "toolCallId": "ask-1",
                "message": "Which database should it use?",
                "requestedSchema": {"type": "object", "properties": {
                    "question_0": field("Database", ["Postgres", "SQLite"]), "question_0_custom": other}}}})
            answer = json.loads(sys.stdin.readline())
            publish_answer(root / "answered.txt", answer.get("result", answer), sort_keys=True)
            finish(request)
        elif behavior == "permission":
            pending = request
            send({"id": "permission-1", "method": "session/request_permission", "params": {
                "sessionId": session, "toolCall": {"toolCallId": "call-1", "title": "Write fixture file", "kind": os.environ.get("MOCK_PERMISSION_KIND", "edit")},
                "options": [{"optionId": "deny", "name": "Deny", "kind": "reject_once"}, {"optionId": "allow", "name": "Allow", "kind": "allow_once"}]}})
        elif behavior == "incomplete":
            result(request, {"stopReason": "max_tokens"})
        elif os.environ.get("MOCK_TOOL_OPEN") and "You are a task classifier" not in request["params"]["prompt"][0]["text"]:
            # A tool call that stays open MOCK_TOOL_OPEN seconds with nothing said meanwhile,
            # as a build does, or an agent of the agent's own that reports only at its end.
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call", "toolCallId": "long-1", "title": "Run the build",
                "kind": "execute", "status": "in_progress"}}})
            time.sleep(float(os.environ["MOCK_TOOL_OPEN"]))
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "tool_call_update", "toolCallId": "long-1", "status": "completed"}}})
            finish(request)
        elif os.environ.get("MOCK_BUSY") and "You are a task classifier" not in request["params"]["prompt"][0]["text"]:
            # A turn that takes MOCK_BUSY seconds and says something twice a second all the
            # while: long, and never quiet.
            until = time.time() + float(os.environ["MOCK_BUSY"])
            while time.time() < until:
                send({"method": "session/update", "params": {"sessionId": session, "update": {
                    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "."}}}})
                time.sleep(0.5)
            if os.environ.get("MOCK_BUSY_SAYS"):
                # The turn's own last words, with nothing of the fixture's after them.
                send({"method": "session/update", "params": {"sessionId": session, "update": {
                    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": os.environ["MOCK_BUSY_SAYS"]}}}})
                result(request, {"stopReason": "end_turn", "usage": {"totalTokens": 20, "inputTokens": 15, "outputTokens": 5}})
            else:
                finish(request)
        elif os.environ.get("MOCK_STEERING") and (root / "steered-limit.txt").exists():
            finish(request)
        elif os.environ.get("MOCK_STEERING") and "You are a task classifier" not in request["params"]["prompt"][0]["text"]:
            # A turn that stays open MOCK_STEERING seconds for `_session/steering`: each
            # message is taken into it and said back, and the first ends the turn.
            import select as wait
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "working\n"}}}})
            until = time.time() + float(os.environ["MOCK_STEERING"])
            while time.time() < until and wait.select([sys.stdin], [], [], max(0, until - time.time()))[0]:
                heard = json.loads(sys.stdin.readline())
                if log_path:
                    with open(log_path, "a") as log:
                        log.write(json.dumps(heard) + "\n")
                if heard.get("method") == "_session/steering":
                    if os.environ.get("MOCK_LOSE_PROMPT_DURING_STEER"):
                        send({"id": heard["id"], "error": {"code": 401, "message": "Steering service login required"}})
                        sys.exit(2)
                    result(heard, {"outcome": "injected"})
                    if os.environ.get("MOCK_FAIL_AFTER_STEER"):
                        time.sleep(0.08)
                        if os.environ["MOCK_FAIL_AFTER_STEER"] == "quota":
                            (root / "steered-limit.txt").write_text("limited\n")
                            send({"id": request["id"], "error": {"code": 429, "message": "usage limit",
                                "data": {"error": {"retryAfterMs": 3500}}}})
                            break
                        send({"id": request["id"], "error": {"code": 503, "message": "service unavailable"}})
                        break
                    send({"method": "session/update", "params": {"sessionId": session, "update": {
                        "sessionUpdate": "agent_message_chunk", "content": {"type": "text",
                            "text": "steered: " + heard["params"]["prompt"][0]["text"] + "\n"}}}})
                    break
                if heard.get("method") == "session/cancel":
                    result(request, {"stopReason": "cancelled"})
                    break
            else:
                finish(request)
                continue
            if heard.get("method") == "_session/steering" and not os.environ.get("MOCK_FAIL_AFTER_STEER"):
                finish(request)
        elif os.environ.get("MOCK_CANCELLABLE") and "Count from 1 to" in request["params"]["prompt"][0]["text"]:
            # A turn that can be stopped in the middle: it begins to answer, then ends as
            # cancelled when `session/cancel` arrives, as the protocol asks of an agent.
            import select as wait
            send({"method": "session/update", "params": {"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "1\n"}}}})
            stopped = False
            if wait.select([sys.stdin], [], [], 10)[0]:
                heard = json.loads(sys.stdin.readline())
                if log_path:
                    with open(log_path, "a") as log:
                        log.write(json.dumps(heard) + "\n")
                stopped = heard.get("method") == "session/cancel"
            result(request, {"stopReason": "cancelled" if stopped else "end_turn"})
        else:
            finish(request)
    elif method == "_session/steering":
        result(request, {"outcome": "promptRequired", "reason": "noRunningTurn"})
    elif method == "session/cancel":
        sys.exit(0)
    elif request.get("id") == "permission-1":
        if request.get("result", {}).get("outcome", {}).get("optionId") == "allow":
            finish(pending)
        else:
            result(pending, {"stopReason": "cancelled"})
    elif "id" in request:
        send({"id": request["id"], "error": {"code": -32601, "message": "method not found"}})
