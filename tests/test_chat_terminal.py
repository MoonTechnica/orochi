"""What the chat actually draws, read back through a terminal model.

The pinned input and the transcript share one screen, so redraw bugs only show as overwritten
or leftover rows — never as a wrong string in a log. This drives the real binary in a pty with
the mock agent and reads the resulting screen.
"""
import fcntl
import importlib.util
import json
import os
import pty
import re
import select
import struct
import sqlite3
import subprocess
import sys
import tempfile
import termios
import time
import unittest
from pathlib import Path

TESTS = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("screen", TESTS / "screen.py")
screen_module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(screen_module)

ROWS, COLS = 24, 80
BINARY = os.environ.get("OROCHI_BIN", str(TESTS.parent / "target/debug/orochi"))
# Ceilings, not pacing: every wait returns the moment its condition holds, so a generous one
# costs nothing on a fast machine and is the difference between a real failure and a loaded
# runner on a slow one. A three-seat turn starts three agent sessions and 60s was not enough
# for it on macOS CI (2026-09-24), which failed in a different test each time it ran.
START, TURN = 60, 180

# Only the local fixtures may run. The developer's tools, account probes and
# notifications must not affect the terminal or consume the developer's quota.
ISOLATED = """
[discovery]
auto_add = false
detect = false
auto_install = false
[extensions]
machine = false
[quota]
refresh_before_run = false
[research]
enabled = false
[notify]
mac = false
keychain = false
[mcp]
keychain = false
sign_in = false
[browser]
enabled = false
[simulator]
enabled = false
[android]
enabled = false
"""


def scratch():
    folder = tempfile.TemporaryDirectory()
    unittest.addModuleCleanup(folder.cleanup)
    return Path(folder.name)


def config(
    dir: Path, lines: int, delay: float = 0.01, finish: float = 0.0, seats: int = 0
) -> Path:
    path = dir / "config.toml"
    path.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = {"true" if seats else "false"}
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "{"seats" if seats else "success"}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_SEATS = "{seats}"
MOCK_LINES = "{lines}"
MOCK_LINE_DELAY = "{delay}"
MOCK_FINISH_DELAY = "{finish}"
MOCK_MID_REPLY = "{"1" if seats else ""}"
""")
    return path


def chat(messages, lines, wait=True, delay=0.01, finish=0.0, seats=0, env=None, raw=None):
    """Sends each message and returns every row the session drew, oldest first. With
    `wait=False` the next message is typed while the agent is still streaming, so it queues.
    `env` adds to the session's environment; `raw`, a list, receives every byte it wrote."""
    dir = scratch()
    (dir / "repo").mkdir()
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    process = subprocess.Popen(
        [BINARY, "--config", str(config(dir, lines, delay, finish, seats)), "--data-dir", str(dir / "data"),
         "-C", str(dir / "repo"), "chat"],
        stdin=slave, stdout=slave, stderr=slave, close_fds=True,
        env=dict(os.environ, TERM="xterm-256color", COLUMNS=str(COLS), LINES=str(ROWS),
                 **(env or {})))
    os.close(slave)
    screen = screen_module.Screen(ROWS, COLS)

    def pump(seconds, until=None):
        end = time.time() + seconds
        while time.time() < end:
            if until and until(screen):
                return
            readable, _, _ = select.select([master], [], [], 0.2)
            if not readable:
                continue
            try:
                data = os.read(master, 65536)
            except OSError:
                return
            if not data:
                return
            if raw is not None:
                raw.append(data)
            screen.feed(data.decode("utf-8", "replace"))

    try:
        done = lambda s, n: sum("Fixture completed." in row for row in s.text()) >= n
        pump(START, until=lambda s: "What would you like to work on?" in "\n".join(s.text()))
        # `wait=False` types the next message while a row is half written, which is when a
        # queued line can land on top of the agent's own text.
        open_row = lambda s: any(
            re.search(r"line \d+:$", row) or row.endswith("Fixture completed.") for row in s.text()
        )
        for index, message in enumerate(messages, start=1):
            # Typed, not pasted: the input area grows row by row, exactly as a person sees it.
            for start in range(0, len(message), 8):
                os.write(master, message[start:start + 8].encode())
                pump(0.05)
            # Wait until the whole message is on screen: a long one wraps the input over
            # several rows, and those rows are freed again the moment it is sent.
            pump(START, until=lambda s: any(message[-8:] in row for row in s.text()))
            os.write(master, b"\n")
            if wait:
                pump(TURN, until=lambda s: done(s, index))
            elif index < len(messages):
                pump(TURN, until=open_row)
        pump(TURN, until=lambda s: done(s, len(messages)))
        if not done(screen, len(messages)):
            # Said plainly, because the assertion that follows would otherwise read as a
            # drawing bug: a turn that never finished leaves a screen with nothing on it.
            raise AssertionError(
                f"only {sum('Fixture completed.' in r for r in screen.text())} of "
                f"{len(messages)} turns finished within {TURN}s:\n" + "\n".join(screen.text())
            )
        os.write(master, b"\x04\x04")
        pump(5)
    finally:
        process.terminate()
        process.wait(timeout=10)
        os.close(master)
    return screen.text()


def typing(chunks, lines=1, during_turn=False):
    """Types each chunk into a live session and returns the screen after each one, so a test
    can see the pinned area grow and shrink rather than only its final state."""
    dir = scratch()
    (dir / "repo").mkdir()
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    process = subprocess.Popen(
        [BINARY, "--config", str(config(dir, lines, 0.01, 0.0, 0)), "--data-dir", str(dir / "data"),
         "-C", str(dir / "repo"), "chat"],
        stdin=slave, stdout=slave, stderr=slave, close_fds=True,
        env=dict(os.environ, TERM="xterm-256color", COLUMNS=str(COLS), LINES=str(ROWS)))
    os.close(slave)
    screen = screen_module.Screen(ROWS, COLS)

    def pump(seconds, until=None):
        end = time.time() + seconds
        while time.time() < end:
            if until and until(screen):
                return
            readable, _, _ = select.select([master], [], [], 0.2)
            if not readable:
                continue
            try:
                data = os.read(master, 65536)
            except OSError:
                return
            if not data:
                return
            screen.feed(data.decode("utf-8", "replace"))

    shots = []
    try:
        pump(START, until=lambda s: "What would you like to work on?" in "\n".join(s.text()))
        if during_turn:
            # Candidates have to survive the agent streaming into the transcript above them.
            os.write(master, b"keep talking\n")
            pump(START, until=lambda s: any("the fixture keeps talking" in r for r in s.text()))
        for chunk in chunks:
            os.write(master, chunk.encode())
            pump(1.5)
            shots.append(list(screen.text()))
        os.write(master, b"\x04\x04")
        pump(5)
    finally:
        process.terminate()
        process.wait(timeout=10)
        os.close(master)
    return shots


def divided(env="", stop_at=None, answer=b"\n", follow=None, raw=None, host=False):
    """A design step that divides the work, the question answered with `answer` (Enter takes
    the team), and whatever runs next. `env` adds fixture settings; with `stop_at`, Ctrl-C is
    pressed once that text is on screen; `follow` is sent as the next message; `raw`, a list,
    receives every byte written, and `host` runs the session in an agent host's pane. Returns
    every row drawn, the repository, the data directory and the prompts the agents received."""
    dir = scratch()
    repo = dir / "repo"
    repo.mkdir()
    meeting = dir / "rendezvous"
    meeting.mkdir()
    parts = [
        {"id": "alpha", "brief": "build alpha", "paths": ["alpha"]},
        {"id": "beta", "brief": "build beta", "paths": ["beta"]},
        {"id": "gamma", "brief": "build gamma", "paths": ["gamma"], "after": ["alpha", "beta"]},
    ]
    design = "Build alpha and beta side by side, then gamma.\n```json\n" + json.dumps({"parts": parts}) + "\n```\n"
    path = dir / "config.toml"
    path.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[[evaluator.checks]]
name = "integrated"
command = "python3"
args = ["-c", "from pathlib import Path; assert Path('completed.txt').read_text() == 'integrated'"]
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
level = "thorough"
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "session_collaboration"
MOCK_MODELS = "sol-test,astra-test"
MOCK_DESIGN_REPLY = {json.dumps(design)}
MOCK_PARTS = "1"
MOCK_PART_NEEDS = "gamma:alpha/beta"
MOCK_EXPECT_PARTS = "alpha,beta,gamma"
MOCK_RENDEZVOUS = "{meeting}"
MOCK_LOG = "{dir / 'agent.jsonl'}"
{env or 'MOCK_RENDEZVOUS_PARTS = "alpha,beta"'}
""")
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    process = subprocess.Popen(
        [BINARY, "--config", str(path), "--data-dir", str(dir / "data"), "-C", str(repo), "chat"],
        stdin=slave, stdout=slave, stderr=slave, close_fds=True,
        env=dict(os.environ, TERM="xterm-256color", COLUMNS=str(COLS), LINES=str(ROWS),
                 **({"ORCA_PANE_KEY": "tab:1"} if host else {})))
    os.close(slave)
    screen = screen_module.Screen(ROWS, COLS)

    def pump(seconds, until=None):
        end = time.time() + seconds
        while time.time() < end:
            if until and until(screen):
                return
            readable, _, _ = select.select([master], [], [], 0.2)
            if not readable:
                continue
            try:
                data = os.read(master, 65536)
            except OSError:
                return
            if not data:
                return
            if raw is not None:
                raw.append(data)
            if follow:
                follow_output.extend(data)
            screen.feed(data.decode("utf-8", "replace"))

    shown = lambda text: lambda s: any(text in row for row in s.text())
    follow_output = bytearray()
    try:
        pump(START, until=shown("What would you like to work on?"))
        os.write(master, b"rewrite the entire architecture from scratch")
        pump(START, until=shown("from scratch"))
        os.write(master, b"\n")
        pump(TURN, until=shown("This divides into parts"))
        os.write(master, answer)
        completed = lambda n: lambda s: sum("Fixture completed." in row for row in s.text()) >= n
        if answer == b"\n":
            if stop_at:
                pump(TURN, until=shown(stop_at))
                os.write(master, b"\x03")
            pump(120, until=lambda s: shown("team finished")(s) or shown("team stopped")(s))
        elif answer == b"\x1b":
            pump(TURN, until=shown("keeping the design"))
        else:
            # One agent carries on: implementation, then its review.
            pump(TURN, until=completed(2))
        if follow:
            done = sum("Fixture completed." in row for row in screen.text())
            for start in range(0, len(follow), 8):
                os.write(master, follow[start:start + 8].encode())
                pump(0.05)
            follow_output.clear()
            os.write(master, b"\n")
            # A continuation after Esc can produce another design. The
            # terminal waits for a choice there, so waiting for an answer
            # to finish instead used the entire 180-second test timeout.
            question = b"This divides into parts"
            pump(TURN, until=lambda s: completed(done + 1)(s) or question in follow_output)
            if question in follow_output:
                follow_output.clear()
                os.write(master, b"\x1b")
                pump(TURN, until=lambda _: b"keeping the design" in follow_output)
        os.write(master, b"\x04\x04")
        pump(5)
    finally:
        process.terminate()
        process.wait(timeout=10)
        os.close(master)
    prompts = [
        request["params"]["prompt"][0]["text"]
        for request in map(json.loads, (dir / "agent.jsonl").read_text().splitlines())
        if request.get("method") == "session/prompt"
    ]
    return screen.text(), repo, dir / "data", prompts


def reports(raw):
    """The OSC 9999 reports in the bytes a session wrote, oldest first."""
    data = b"".join(raw).decode("utf-8", "replace")
    return [json.loads(m) for m in re.findall(r"\x1b\]9999;(.*?)\x07", data)]


class Console:
    """One live session in a pty, driven a key at a time."""

    def __init__(self, behavior="success", env=None, lines=0, delay=0.01, classifier=False, args=(),
                 files=None, mailbox=False, host=False, backup=False, rate_limited=(),
                 rate_behavior="rate", decision_endpoint=None, limited_env=None):
        """`host` runs the session as an agent host's pane runs it, so `reports()` has what it
        was told. `backup` adds a second, working agent beside the first, whose prompts land in
        `self.backup_log`."""
        self.dir = scratch()
        self.raw = []
        self.repo = self.dir / "repo"
        self.repo.mkdir()
        # What the repository holds before the session starts, such as its own .mcp.json.
        for name, text in (files or {}).items():
            (self.repo / name).write_text(text)
        self.log = self.dir / "agent.jsonl"
        self.backup_log = self.dir / "backup.jsonl"
        # Sorted after the first agent, so on a tie of price and fit the first one is chosen.
        # Agents that refuse every prompt with a rate limit, each with its own log.
        limited_lines = "\n".join(f"{key} = {json.dumps(value)}" for key, value in (limited_env or {}).items())
        limited = "".join(f"""
[[agents]]
id = "{name}"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "{rate_behavior}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{self.dir / (name + '.jsonl')}"
{limited_lines}
""" for name in rate_limited)
        backup_text = limited + (f"""
[[agents]]
id = "zz-backup"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "success"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{self.backup_log}"
""" if backup else "")
        # A decision model that answers from `decision_endpoint` (a fake System One server), or none.
        decision_block = (f'[decision]\nbackend = "local"\nmodel = "lev"\nendpoint = {json.dumps(decision_endpoint)}\n'
                          if decision_endpoint else '[decision]\nbackend = "off"\n')
        extra = "\n".join(f"{key} = {json.dumps(value)}" for key, value in (env or {}).items())
        path = self.dir / "config.toml"
        path.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
{decision_block}
[classifier]
enabled = {"true" if classifier else "false"}
[mailbox]
enabled = {"true" if mailbox else "false"}
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "{behavior}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LINES = "{lines}"
MOCK_LINE_DELAY = "{delay}"
MOCK_LOG = "{self.log}"
{extra}
{backup_text}
""")
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        self.process = subprocess.Popen(
            [BINARY, "--config", str(path), "--data-dir", str(self.dir / "data"),
             "-C", str(self.repo), *args, "chat"],
            stdin=slave, stdout=slave, stderr=slave, close_fds=True,
            env=dict(os.environ, TERM="xterm-256color", COLUMNS=str(COLS), LINES=str(ROWS),
                     **({"ORCA_PANE_KEY": "tab:1"} if host else {})))
        os.close(slave)
        self.screen = screen_module.Screen(ROWS, COLS)
        self.wait("What would you like to work on?")

    def pump(self, seconds, until=None):
        end = time.time() + seconds
        while time.time() < end:
            if until and until(self.screen):
                return
            readable, _, _ = select.select([self.master], [], [], 0.05)
            if not readable:
                if self.process.poll() is not None:
                    return
                continue
            try:
                data = os.read(self.master, 65536)
            except OSError:
                return
            if not data:
                return
            self.raw.append(data)
            self.screen.feed(data.decode("utf-8", "replace"))

    def reports(self):
        """What the console told its host's pane, oldest first (`pane.rs`)."""
        return reports(self.raw)

    def seats(self):
        """The pane's seats by name, as last reported."""
        return {seat["id"]: seat for seat in self.reports()[-1].get("subagents", [])}

    def shown(self, text):
        return any(text in row for row in self.screen.text())

    def wait(self, text, seconds=TURN):
        self.pump(seconds, until=lambda s: self.shown(text))
        assert self.shown(text), f"never showed {text!r}:\n" + "\n".join(self.screen.text())

    def flows(self, text):
        """`text` read across the rows it wrapped onto: where a line breaks depends on what
        precedes it (a temporary directory's length, say), which differs by platform."""
        joined = " ".join(" ".join(row.split()) for row in self.screen.text())
        return " ".join(text.split()) in joined

    def wait_flowing(self, text, seconds=TURN):
        self.pump(seconds, until=lambda s: self.flows(text))
        assert self.flows(text), f"never showed {text!r}:\n" + "\n".join(self.screen.text())

    def type(self, text):
        for start in range(0, len(text), 8):
            os.write(self.master, text[start:start + 8].encode())
            self.pump(0.05)
        self.pump(0.3)

    def key(self, data, settle=0.4):
        os.write(self.master, data)
        self.pump(settle)

    def esc(self, settle=0.4):
        # A lone Esc: nothing may follow within the decoder's 40 ms, or it reads a sequence.
        self.key(b"\x1b", settle)

    def input(self):
        """The pinned input, first row to last: it starts at the last row that opens with >."""
        rows = self.screen.text()
        starts = [index for index, row in enumerate(rows) if row.startswith(">")]
        return rows[starts[-1]:] if starts else []

    def alive(self):
        return self.process.poll() is None

    def exited(self, seconds=10):
        end = time.time() + seconds
        while time.time() < end and self.alive():
            self.pump(0.2)
        return not self.alive()

    def requests(self, method):
        if not self.log.exists():
            return []
        return [r for r in map(json.loads, self.log.read_text().splitlines()) if r.get("method") == method]

    def prompts(self):
        return [r["params"]["prompt"][0]["text"] for r in self.requests("session/prompt")]

    def rows(self):
        return "\n".join(self.screen.text())

    def close(self):
        if self.alive():
            self.process.terminate()
            self.process.wait(timeout=10)
        os.close(self.master)


def _prompts(path):
    """The prompts a mock agent received, from its log (empty when it received none)."""
    if not Path(path).exists():
        return []
    return [r["params"]["prompt"][0]["text"] for r in
            (json.loads(line) for line in Path(path).read_text().splitlines())
            if r.get("method") == "session/prompt"]


def _answered_host(common, thread, work, *, after="", timeout=150):
    """Wait for the completed turn. Only HeldRequest needs the host's idle timeout."""
    path = work / "host.log"
    with path.open("w") as log:
        host = subprocess.Popen([*common, "host", "--thread", thread], stdout=log,
                                stderr=subprocess.STDOUT)
        db = sqlite3.connect(work / "data" / "activity.sqlite3")
        try:
            end = time.monotonic() + timeout
            while time.monotonic() < end:
                text = path.read_text(errors="replace")
                answer = text.partition(after)[2] if after else text
                if "Fixture completed" in answer:
                    last = db.execute(
                        "SELECT state FROM turns WHERE thread_id=? ORDER BY ordinal DESC LIMIT 1",
                        (thread,),
                    ).fetchone()
                    if last == ("completed",):
                        subprocess.run([*common, "threads", "stop", thread], check=True,
                                       capture_output=True, timeout=15)
                        host.wait(timeout=15)
                        return path.read_text()
                if host.poll() is not None:
                    break
                time.sleep(0.1)
            raise AssertionError("host never recorded the answer:\n" + path.read_text(errors="replace"))
        finally:
            db.close()
            if host.poll() is None:
                host.terminate()
                host.wait(timeout=10)


class HeldRequest(unittest.TestCase):
    def test_a_request_held_for_a_limit_keeps_its_host_up_until_the_limit_lifts(self):
        # A host with nothing to do stops after host_idle_secs (60 s at the least). A request held
        # for a limit keeps the host up until the limit lifts; the request then goes on and
        # completes, and the host stops once it has been idle again.
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        config = work / "config.toml"
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[activity]
host_idle_secs = 60
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "rate_once"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / 'agent.jsonl'}"
MOCK_RESET_IN = "90"
""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
        listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                           capture_output=True, text=True).stdout)
        thread = listed["projects"][0]["threads"][0]["id"]
        subprocess.run([*common, "threads", "send", "--no-host", thread, "Summarize the README"], check=True,
                       capture_output=True)
        log = open(work / "host.log", "w")
        host = subprocess.Popen([*common, "host", "--thread", thread], stdout=log,
                                stderr=subprocess.STDOUT)
        try:
            # Past the idle time, while the limit still holds the request: the host is up.
            time.sleep(75)
            self.assertIsNone(host.poll(), (work / "host.log").read_text())
            # The limit lifts, the request resumes and completes.
            deadline = time.time() + 60
            while time.time() < deadline and "Fixture completed" not in (work / "host.log").read_text():
                time.sleep(2)
            text = (work / "host.log").read_text()
            self.assertIn("resuming the request held", text)
            self.assertIn("Fixture completed", text)
            # Then idle, the host stops on its own.
            host.wait(timeout=120)
        finally:
            if host.poll() is None:
                host.terminate()
                host.wait(timeout=10)
            log.close()


class HeldRequestAfterRefusals(unittest.TestCase):
    def test_a_request_whose_agents_refuse_is_held_and_completes_when_one_has_room(self):
        # Two agents accept the design and refuse everything after it; the first agent is out of
        # quota for 20 s after its first refusal. With nobody to take the implementation the
        # request is held, and it completes once the first agent has room again.
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        agent = lambda name, behavior, reset: f"""
[[agents]]
id = "{name}"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "{behavior}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / (name + '.jsonl')}"
MOCK_RESET_IN = "{reset}"
"""
        config = work / "config.toml"
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[activity]
host_idle_secs = 60
{agent("test", "rate_once", 20)}{agent("zz-second", "rate_after_design", 3600)}{agent("zz-third", "rate_after_design", 3600)}""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
        listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                           capture_output=True, text=True).stdout)
        thread = listed["projects"][0]["threads"][0]["id"]
        subprocess.run([*common, "threads", "send", "--no-host", thread, "Implement a small endpoint"], check=True,
                       capture_output=True)
        log = open(work / "host.log", "w")
        host = subprocess.Popen([*common, "host", "--thread", thread], stdout=log,
                                stderr=subprocess.STDOUT)
        try:
            deadline = time.time() + 240
            while time.time() < deadline and "Fixture completed" not in (work / "host.log").read_text():
                time.sleep(3)
            text = (work / "host.log").read_text()
            self.assertIn("Fixture completed", text)
            self.assertNotIn("review step", text)
        finally:
            if host.poll() is None:
                host.terminate()
                host.wait(timeout=10)
            log.close()


class HeldTeamChain(unittest.TestCase):
    def test_a_team_step_refused_by_each_agent_in_turn_is_held_then_completes(self):
        # One attempt per agent, so the scheduler gives each refusal back to the team, which
        # carries the step on with the next agent with room. Two agents refuse every
        # implementation, the third refuses its first one; with all three refused the step is held
        # until the third has room again, and it completes then.
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        agent = lambda name, behavior, reset, extra="": f"""
[[agents]]
id = "{name}"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "{behavior}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / (name + '.jsonl')}"
MOCK_RESET_IN = "{reset}"
{extra}
"""
        config = work / "config.toml"
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
max_attempts = 1
[activity]
host_idle_secs = 60
{agent("zz-second", "rate_after_design", 3600)}{agent("zz-third", "rate_after_design", 3600)}{agent("test", "rate_implement_once", 20, f'MOCK_LIMIT_MARK = "{work / "test.mark"}"')}""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
        listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                           capture_output=True, text=True).stdout)
        thread = listed["projects"][0]["threads"][0]["id"]
        # Asked for as a team: design, then implement.
        subprocess.run([*common, "threads", "send", "--no-host", thread,
                        "/team Rewrite the entire architecture from scratch across the repository"],
                       check=True, capture_output=True)
        text = _answered_host(common, thread, work, after="resuming the request held", timeout=240)
        self.assertIn("implement step", text, text)
        self.assertIn("every agent is out of quota", text)
        self.assertIn("resuming the request held", text)
        self.assertIn("Fixture completed", text)
        # Count both transfers even when the terminal wrapped a long notice.
        self.assertGreaterEqual(" ".join(text.split()).count("carrying this step on with another agent"), 2, text)
        prompts = [r["params"]["prompt"][0]["text"]
                   for log in work.glob("*.jsonl") for r in map(json.loads, log.read_text().splitlines())
                   if r.get("method") == "session/prompt"]
        self.assertEqual(sum("Plan the work first" in p for p in prompts), 1, text)


class HeldRequestPersists(unittest.TestCase):
    def test_a_request_held_for_a_limit_resumes_in_a_host_started_after_the_first_stopped(self):
        # The hold is kept in the store: a host that stops while the request waits does not lose
        # it, and a host started later resumes it when the limit lifts.
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        config = work / "config.toml"
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[activity]
host_idle_secs = 60
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "rate_once"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / 'agent.jsonl'}"
MOCK_RESET_IN = "20"
MOCK_TOOL_UPDATES = '[{{"sessionUpdate":"tool_call","toolCallId":"hidden","title":"hidden","kind":"execute","status":"pending","rawInput":"never-in-resume"}}]'
""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
        listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                           capture_output=True, text=True).stdout)
        thread = listed["projects"][0]["threads"][0]["id"]
        subprocess.run([*common, "threads", "send", "--no-host", thread, "Summarize the README"], check=True,
                       capture_output=True)
        first_log = open(work / "host1.log", "w")
        first = subprocess.Popen([*common, "host", "--thread", thread], stdout=first_log,
                                 stderr=subprocess.STDOUT)
        second = None
        second_log = None
        try:
            deadline = time.time() + 60
            while time.time() < deadline and "every agent is out of quota" not in (work / "host1.log").read_text():
                time.sleep(1)
            self.assertIn("every agent is out of quota", (work / "host1.log").read_text())
            # The first host stops while the request waits.
            first.terminate()
            first.wait(timeout=20)
            first_log.close()
            second_log = open(work / "host2.log", "w")
            second = subprocess.Popen([*common, "host", "--thread", thread], stdout=second_log,
                                      stderr=subprocess.STDOUT)
            deadline = time.time() + 150
            while time.time() < deadline and "Fixture completed" not in (work / "host2.log").read_text():
                time.sleep(2)
            text = (work / "host2.log").read_text()
            self.assertIn("resuming the request held", text)
            self.assertIn("Fixture completed", text)
            prompts = [r["params"]["prompt"][0]["text"] for r in map(
                json.loads, (work / "agent.jsonl").read_text().splitlines()) if r.get("method") == "session/prompt"]
            # Whether work was left may be asked of a model once the turn is over.
            prompts = [p for p in prompts if not p.startswith("You are Orochi Brain")]
            self.assertIn('"unknown":1', prompts[-1])
            self.assertIn("verify the external state", prompts[-1])
            self.assertNotIn("never-in-resume", prompts[-1])
        finally:
            for proc in (first, second):
                if proc is not None and proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=10)
            if second_log is not None:
                second_log.close()


class LimitTextSaysWhenItLifts(unittest.TestCase):
    def test_a_limit_whose_error_gives_no_reset_takes_the_date_the_agent_says_it_lifts(self):
        # The error gives no reset; the reply says "try again at <tomorrow> 4:54 AM". The
        # cooldown is that time, not a short back-off that would retry a limit that still holds.
        import datetime
        # Tomorrow, so the date is in the future whenever this runs.
        lifts = datetime.datetime.now().replace(hour=4, minute=54, second=0, microsecond=0) \
            + datetime.timedelta(days=1)
        said = f"{lifts:%b} {lifts.day}th, {lifts.year} 4:54 AM"
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        config = work / "config.toml"
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "off"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[activity]
host_idle_secs = 60
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "limit_text"
MOCK_LIMIT_AT = "{said}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / 'agent.jsonl'}"
""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
        listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                           capture_output=True, text=True).stdout)
        thread = listed["projects"][0]["threads"][0]["id"]
        subprocess.run([*common, "threads", "send", "--no-host", thread, "Summarize the README"], check=True,
                       capture_output=True)
        log = open(work / "host.log", "w")
        host = subprocess.Popen([*common, "host", "--thread", thread], stdout=log,
                                stderr=subprocess.STDOUT)
        try:
            deadline = time.time() + 90
            while time.time() < deadline and "every agent is out of quota" not in (work / "host.log").read_text():
                time.sleep(2)
            self.assertIn("every agent is out of quota", (work / "host.log").read_text())
            expected = time.mktime(lifts.timetuple())
            con = sqlite3.connect(work / "data" / "telemetry.sqlite3")
            record = json.loads(con.execute(
                "SELECT record FROM runtime WHERE agent='test' AND model='*'").fetchone()[0])
            con.close()
            self.assertEqual(int(record["cooldown_until"]), int(expected))
        finally:
            host.terminate()
            host.wait(timeout=10)
            log.close()


class PinnedAgentAlreadySpent(unittest.TestCase):
    def test_a_conversation_pinned_to_an_agent_already_out_of_quota_goes_to_the_one_the_decision_model_picks(self):
        # Before the request is even tried: the conversation is pinned to an agent whose account is
        # already cooling down. The decision model names the agent with room, and it carries on.
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        answers = work / "answers.json"
        answers.write_text(json.dumps({"handover": "zz-backup"}))
        decisions = work / "decisions.jsonl"
        fake = subprocess.Popen(
            [sys.executable, str(TESTS / "fixtures/fake_systemone.py")],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            env=dict(os.environ, MOCK_SYSTEMONE_ANSWERS=str(answers), MOCK_SYSTEMONE_LOG=str(decisions)))
        with fake.stdout as ready:
            url = ready.readline().strip() + "/v1/systemone"
        config = work / "config.toml"
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "local"
model = "lev"
endpoint = "{url}"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[activity]
host_idle_secs = 60
[[agents]]
id = "test"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "success"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / 'agent.jsonl'}"
[[agents]]
id = "zz-backup"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "success"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / 'backup.jsonl'}"
[[agents]]
id = "zz-third"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "success"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / 'third.jsonl'}"
""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        try:
            subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
            listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                               capture_output=True, text=True).stdout)
            thread = listed["projects"][0]["threads"][0]["id"]
            # The conversation is pinned to `test`, whose account is cooling down for an hour.
            data = work / "data"
            cooling = {"agent": "test", "model": "*", "status": "cooldown", "quota_estimate": None,
                       "reset_at": None, "cooldown_until": int(time.time()) + 3600,
                       "last_success_at": None, "last_failure_at": int(time.time()),
                       "consecutive_failures": 1, "rate_limit_count": 1}
            con = sqlite3.connect(data / "telemetry.sqlite3")
            con.execute("INSERT OR REPLACE INTO runtime (agent, model, record) VALUES ('test', '*', ?)",
                        (json.dumps(cooling),))
            con.commit()
            con.close()
            con = sqlite3.connect(data / "activity.sqlite3")
            con.execute("UPDATE threads SET continuation=? WHERE id=?",
                        (json.dumps({"agent": "test", "model": "sol-test", "session_id": "pinned-scratch",
                                     "loadable": False}), thread))
            con.commit()
            con.close()
            subprocess.run([*common, "threads", "send", "--no-host", thread, "Summarize the README"], check=True,
                           capture_output=True)
            text = _answered_host(common, thread, work)
            self.assertIn("test is out of quota for now", text)
            self.assertIn("the decision model picks zz-backup to carry this on", text)
            self.assertIn("Fixture completed", text)
            asked = [json.loads(line) for line in decisions.read_text().splitlines() if "handover" in line]
            self.assertTrue(asked, "the decision model was asked which agent carries on")
            offered = asked[-1]["request"]["questions"]["handover"]["criteria"]
            self.assertIn("zz-backup", offered)
            self.assertIn("zz-third", offered)
            self.assertNotIn("test", offered, "the agent that is out of quota is not offered")
            self.assertTrue(any("Summarize the README" in p for p in _prompts(work / "backup.jsonl")), text)
            self.assertFalse(any("Summarize the README" in p for p in _prompts(work / "agent.jsonl")),
                             "the agent that is out of quota is not tried")
        finally:
            fake.terminate()
            fake.wait(timeout=10)


class FailedTurns(unittest.TestCase):
    def test_esc_or_a_new_conversation_gives_up_the_held_request(self):
        for leave in ("escape", "new"):
            with self.subTest(leave=leave):
                c = Console(behavior="rate_once", env={"MOCK_RESET_IN": "4"})
                try:
                    c.type("Summarize the README")
                    c.key(b"\r")
                    c.wait("every agent is out of quota", seconds=20)
                    if leave == "escape":
                        c.key(b"\x1b")
                    else:
                        c.type("/new")
                        c.key(b"\r")
                    c.wait("cancelled the held request", seconds=7)
                    c.pump(5)
                    self.assertEqual(len(c.prompts()), 1, c.rows())
                finally:
                    c.close()

    def test_a_held_request_keeps_accepted_updates_once(self):
        c = Console(env={"MOCK_STEERING": "20", "MOCK_FAIL_AFTER_STEER": "quota"})
        try:
            c.type("Summarize the README")
            c.key(b"\r")
            c.wait("working", seconds=20)
            c.type("Only use the second section")
            c.key(b"\r")
            c.wait("every agent is out of quota", seconds=25)
            c.wait("resuming the request held", seconds=20)
            c.wait("Fixture completed", seconds=25)
            prompts = c.prompts()
            self.assertEqual(len(prompts), 2, c.rows())
            self.assertEqual(prompts[-1].count("Only use the second section"), 1, prompts[-1])
            self.assertIn("verify the external state", prompts[-1])
        finally:
            c.close()

    def test_a_turn_no_agent_could_take_leaves_the_conversation_open(self):
        c = Console(behavior="auth")
        try:
            c.type("hello")
            c.key(b"\r")
            c.wait("no eligible execution candidate")
            c.pump(2)
            self.assertTrue(c.alive(), c.rows())
            self.assertTrue(c.input(), "the prompt is back: " + c.rows())
        finally:
            c.close()

    def test_a_turn_whose_agents_all_hit_usage_limits_in_turn_is_carried_on_until_one_has_room(self):
        # Two more agents are out of quota too (every prompt refused). Each is replaced in turn,
        # until the working one answers.
        c = Console(behavior="rate", backup=True, rate_limited=("test-b",))
        try:
            c.type("Summarize the README")
            c.key(b"\r")
            c.wait("Fixture completed", seconds=TURN * 3)
            rows = c.rows()
            self.assertGreaterEqual(rows.count("the agent hit its rate limit"), 2, rows)
            self.assertTrue(c.shown("Trying zz-backup"), rows)
            prompts = [r["params"]["prompt"][0]["text"] for r in
                       (json.loads(line) for line in c.backup_log.read_text().splitlines())
                       if r.get("method") == "session/prompt"] if c.backup_log.exists() else []
            self.assertTrue(any("Summarize the README" in p for p in prompts), rows)
        finally:
            c.close()

    def test_a_request_held_for_every_limit_resumes_by_itself_when_the_first_lifts(self):
        # The only agent is out of quota until a few seconds on. The request is held, and it
        # goes again without anyone sending it, once the limit has lifted.
        c = Console(behavior="rate_once", env={"MOCK_RESET_IN": "6"})
        try:
            c.type("Summarize the README")
            c.key(b"\r")
            c.wait("every agent is out of quota", seconds=TURN)
            c.wait("resuming the request held", seconds=TURN * 2)
            c.wait("Fixture completed", seconds=TURN)
            prompts = [p for p in c.prompts() if "Summarize the README" in p]
            self.assertEqual(len(prompts), 2, c.rows())
        finally:
            c.close()

    def test_a_team_whose_every_agent_is_refused_the_implementation_stops_before_review(self):
        # The design works; every agent is then refused the implementation with a rate limit.
        # The team stops there: the review step never runs on an unfinished implementation, and
        # the request is held until the first limit lifts.
        c = Console(behavior="rate_after_design", rate_limited=("zz-second",),
                    rate_behavior="rate_after_design")
        try:
            c.type("Implement a small endpoint")
            c.key(b"\r")
            c.wait("every agent is out of quota", seconds=TURN * 4)
            rows = c.rows()
            self.assertFalse(any("review step" in row for row in rows), rows)
        finally:
            c.close()

    def test_a_team_goes_on_to_completion_when_an_agent_with_room_is_there(self):
        # Which agent takes each step is the scheduler's choice, so this checks the outcome: the
        # refused agent does not stop a team that has another agent with room.
        c = Console(behavior="rate_after_design", backup=True)
        try:
            c.type("Implement a small endpoint")
            c.key(b"\r")
            c.wait("Fixture completed", seconds=TURN * 4)
            self.assertFalse(any("team stops here" in row for row in c.screen.text()), c.rows())
        finally:
            c.close()

    def test_a_team_phase_is_given_to_the_agent_the_decision_model_picks(self):
        # A request made with /team runs in phases; the decision model (a fake one
        # here) names the backup for the first phase, and the log shows it was asked.
        work = scratch()
        answers = work / "answers.json"
        answers.write_text(json.dumps({"handover": "zz-backup"}))
        decisions = work / "decisions.jsonl"
        fake = subprocess.Popen(
            [sys.executable, str(TESTS / "fixtures/fake_systemone.py")],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            env=dict(os.environ, MOCK_SYSTEMONE_ANSWERS=str(answers), MOCK_SYSTEMONE_LOG=str(decisions)))
        with fake.stdout as ready:
            url = ready.readline().strip() + "/v1/systemone"
        c = Console(behavior="success", backup=True, decision_endpoint=url)
        try:
            c.type("/team Rewrite the entire architecture from scratch across the repository")
            c.key(b"\r")
            c.wait("the decision model picks zz-backup for this work", seconds=TURN * 4)
            c.wait("Fixture completed", seconds=TURN * 4)
            asked = [json.loads(line) for line in decisions.read_text().splitlines() if "handover" in line]
            self.assertTrue(asked, "the decision model was asked for the phase")
        finally:
            c.close()
            fake.terminate()
            fake.wait(timeout=10)

    def test_a_conversation_whose_agent_runs_out_is_handed_on_to_the_agent_the_decision_model_picks(self):
        # The conversation is pinned to `test`, which is refused the request while it runs (a
        # rate limit). The decision model, here a fake one, names one of the agents with room, and
        # it is offered only those: `test` is not among them, and the request completes there.
        work = scratch()
        repo = work / "repo"
        repo.mkdir()
        (repo / "README.md").write_text("# readme\n")
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init"]):
            subprocess.run(["git", *args], cwd=repo, check=True)
        answers = work / "answers.json"
        answers.write_text(json.dumps({"handover": "zz-backup"}))
        decisions = work / "decisions.jsonl"
        fake = subprocess.Popen(
            [sys.executable, str(TESTS / "fixtures/fake_systemone.py")],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            env=dict(os.environ, MOCK_SYSTEMONE_ANSWERS=str(answers), MOCK_SYSTEMONE_LOG=str(decisions)))
        with fake.stdout as ready:
            url = ready.readline().strip() + "/v1/systemone"
        config = work / "config.toml"
        agent = lambda name, behavior: f"""
[[agents]]
id = "{name}"
provider = "openai"
command = "python3"
args = ["{TESTS / 'fixtures/mock_acp.py'}"]
[agents.env]
MOCK_BEHAVIOR = "{behavior}"
MOCK_MODELS = "sol-test,astra-test"
MOCK_LOG = "{work / (name + '.jsonl')}"
MOCK_RATE_ON = "Summarize"
"""
        config.write_text(f"""
{ISOLATED}
[evaluator]
auto = false
[decision]
backend = "local"
model = "lev"
endpoint = "{url}"
[classifier]
enabled = false
[mailbox]
enabled = false
[scheduler]
discovery_timeout_secs = 20
prompt_timeout_secs = 40
[activity]
host_idle_secs = 60
{agent("test", "rate_when_asked")}{agent("zz-backup", "success")}{agent("zz-third", "success")}""")
        common = [BINARY, "--config", str(config), "--data-dir", str(work / "data"), "-C", str(repo)]
        try:
            subprocess.run([*common, "threads", "new"], check=True, capture_output=True)
            listed = json.loads(subprocess.run([*common, "threads", "--json"], check=True,
                                               capture_output=True, text=True).stdout)
            thread = listed["projects"][0]["threads"][0]["id"]
            # Pinned to `test`, as a conversation is after its first answer.
            con = sqlite3.connect(work / "data" / "activity.sqlite3")
            con.execute("UPDATE threads SET continuation=? WHERE id=?",
                        (json.dumps({"agent": "test", "model": "sol-test", "session_id": "pinned-scratch",
                                     "loadable": False}), thread))
            con.commit()
            con.close()
            subprocess.run([*common, "threads", "send", "--no-host", thread, "Summarize the README"], check=True,
                           capture_output=True)
            text = _answered_host(common, thread, work)
            self.assertIn("test hit its usage limit", text)
            self.assertIn("the decision model picks zz-backup to carry this on", text)
            self.assertIn("Fixture completed", text)
            self.assertTrue(any("Summarize the README" in p for p in _prompts(work / "zz-backup.jsonl")), text)
            asked = [json.loads(line) for line in decisions.read_text().splitlines() if "handover" in line]
            self.assertTrue(asked, "the decision model was asked which agent carries on")
            offered = asked[-1]["request"]["questions"]["handover"]["criteria"]
            self.assertIn("zz-backup", offered)
            self.assertIn("zz-third", offered)
            self.assertNotIn("test", offered, "the agent that ran out is not offered")
        finally:
            fake.terminate()
            fake.wait(timeout=10)

    def test_a_turn_that_hits_a_usage_limit_is_carried_on_by_another_agent(self):
        # The first agent is out of quota (every prompt is refused with a rate limit). The same
        # request is then handed to the other agent, and the conversation moves to it.
        c = Console(behavior="rate", backup=True)
        try:
            c.type("Summarize the README")
            c.key(b"\r")
            c.wait("Fixture completed", seconds=TURN * 2)
            self.assertTrue(c.shown("Trying zz-backup"), c.rows())
            prompts = [r["params"]["prompt"][0]["text"] for r in
                       (json.loads(line) for line in c.backup_log.read_text().splitlines())
                       if r.get("method") == "session/prompt"] if c.backup_log.exists() else []
            self.assertTrue(any("Summarize the README" in p for p in prompts), c.rows())
        finally:
            c.close()


class Lookups(unittest.TestCase):
    def test_reads_and_searches_in_a_row_are_one_line(self):
        c = Console(env={"MOCK_LOOKUPS": "1"})
        try:
            c.type("Look around")
            c.key(b"\r")
            c.wait("Fixture completed.")
            rows = c.screen.text()
            folded = [row for row in rows if "Searched for 1 pattern, read 3 files" in row]
            self.assertEqual(len(folded), 1, c.rows())
            # The status row names whatever is running; the transcript keeps only the fold.
            transcript = [row for row in rows if "(shift+tab)" not in row]
            self.assertFalse([row for row in transcript if "src/b.rs" in row], c.rows())
        finally:
            c.close()


class BackgroundAgents(unittest.TestCase):
    """Helpers a lead starts outlive its turn; the console lists them, stops them, and asks
    the user for them."""

    def test_down_lists_the_helpers_x_stops_one_and_the_chord_twice_stops_the_rest(self):
        c = Console(behavior="delegate", mailbox=True, env={
            "MOCK_HELPERS": "spec:Research the API,explorer:Map the flow",
            "MOCK_HELPER_DELAYS": "spec:60,explorer:60",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("2 team members launched")
            c.wait("Waiting for 2 team members to finish")
            c.key(b"\x1b[B")
            c.wait("Team members")
            self.assertTrue(c.shown("x to stop"), c.rows())
            self.assertTrue(c.shown("spec") and c.shown("explorer"), c.rows())
            c.key(b"x")
            c.wait("stopped by the user")
            c.esc()
            c.wait("Waiting for 1 team member to finish")
            c.key(b"\x18\x0b")
            c.wait("Press ctrl+x ctrl+k again to stop team members")
            c.key(b"\x18\x0b")
            c.wait("2 agents finished")
            # Stopped, they have nothing to report, and saying so is not worth a turn of its
            # own: the lead hears it with the next message.
            self.assertFalse(c.shown("handing back what"), c.rows())
            self.assertEqual(len(c.prompts()), 3, "the lead and the two helpers, nothing more")
            c.type("What did they find?")
            c.key(b"\r")
            c.pump(TURN, until=lambda s: len(c.prompts()) >= 4)
            last = c.prompts()[-1]
            self.assertIn("What did they find?", last)
            self.assertIn("Team member `spec` (Research the API) was stopped by the user", last)
            self.assertIn("Team member `explorer` (Map the flow) was stopped by the user", last)
        finally:
            c.close()

    def test_at_lists_the_members_and_tab_takes_one_and_what_was_said_in_a_thread_stays_there(self):
        c = Console(behavior="delegate", mailbox=True, env={
            "MOCK_HELPERS": "spec:Research the API,explorer:Map the flow",
            "MOCK_HELPER_DELAYS": "spec:60,explorer:60",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("2 team members launched")
            c.wait("Waiting for 2 team members to finish")
            # What the lead said to a member is one line in the channel, not the whole of it.
            self.assertTrue(c.shown("spec's thread") and c.shown("explorer's thread"), c.rows())
            # The members' threads have a row of their own above the input, at 80 columns too.
            rows = c.screen.text()
            thread_row = [i for i, row in enumerate(rows) if row.startswith("💬 spec ●")]
            self.assertTrue(thread_row and "explorer ●" in rows[thread_row[0]], c.rows())
            self.assertLess(thread_row[0], max(i for i, row in enumerate(rows) if row.startswith(">")))
            def candidates(name):
                return [row for row in c.screen.text() if row.startswith(f"  @{name}")]

            c.type("@sp")
            c.pump(TURN, until=lambda s: bool(candidates("spec")))
            self.assertTrue(candidates("spec"), c.rows())
            self.assertIn("working", candidates("spec")[0])
            self.assertFalse(candidates("explorer"), "only what matches what was typed")
            c.key(b"\t")
            self.assertTrue(
                any(row.startswith(">") and "@spec" in row for row in c.screen.text()),
                c.rows(),
            )
            self.assertFalse(candidates("spec"), "taking one closes the list")
        finally:
            c.close()

    def test_mentioning_a_member_that_finished_continues_it_and_it_answers_the_person_itself(self):
        c = Console(behavior="delegate", mailbox=True, env={
            "MOCK_HELPERS": "spec:Research the API",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("spec's thread")
            c.wait("handing back what spec reported")
            c.pump(10)
            before = len([p for p in c.prompts() if "Team member `" in p])
            c.type("@spec also check the cache")
            c.key(b"\r")
            c.wait("spec is replying")
            # The member is asked as the person spoke to it, in the channel; the lead is not asked.
            c.pump(60, until=lambda s: any(
                "The user wrote to you in the conversation's channel: @spec also check the cache" in p
                for p in c.prompts()
            ))
            asked = [p for p in c.prompts() if "wrote this to you directly" in p]
            self.assertEqual(len(asked), 1, [p[-200:] for p in c.prompts()])
            self.assertIn('You are peer "spec"', asked[0])
            # It answers the person itself, in the transcript, and nobody relays it.
            c.wait("ANSWER spec: the cache is fine.")
            c.pump(5)
            self.assertEqual(
                len([p for p in c.prompts() if "Team member `" in p]), before,
                "the lead is not woken to hand the answer back",
            )
            # The lead hears of it when it is next asked something.
            c.type("thanks, carry on")
            c.key(b"\r")
            c.pump(60, until=lambda s: any("answered the user directly" in p for p in c.prompts()))
            lead = [p for p in c.prompts() if "answered the user directly" in p]
            self.assertEqual(len(lead), 1, [p[-200:] for p in c.prompts()])
            self.assertIn("The user told `spec` directly, in the channel", lead[0])
            db = sqlite3.connect(c.dir / "data" / "activity.sqlite3")
            self.addCleanup(db.close)
            self.assertEqual(
                db.execute("SELECT seats FROM v_members WHERE name='spec'").fetchall(), [(2,)]
            )
            self.assertEqual(
                db.execute(
                    "SELECT origin FROM seats WHERE member='spec' AND continues IS NOT NULL"
                ).fetchall(),
                [("user-channel",)],
            )
            self.assertEqual(
                db.execute(
                    "SELECT member FROM messages WHERE body='@spec also check the cache'"
                ).fetchall(),
                [(None,)],
                "what was said in the channel stays in the channel",
            )
        finally:
            c.close()

    def test_a_line_typed_in_an_open_thread_is_a_reply_in_it(self):
        c = Console(behavior="delegate", mailbox=True, env={
            "MOCK_HELPERS": "spec:Research the API",
            "MOCK_HELPER_DELAYS": "spec:60",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("Waiting for 1 team member to finish")
            c.key(b"\x1b[B")
            c.wait("Team members")
            c.key(b"\r")
            c.type("use the cache")
            self.assertTrue(c.shown("reply ›") and c.shown("use the cache"), c.rows())
            c.key(b"\r")
            c.esc()
            c.esc()
            db = sqlite3.connect(c.dir / "data" / "activity.sqlite3")
            self.addCleanup(db.close)
            rows = db.execute(
                "SELECT member, via, body FROM messages WHERE body LIKE '%use the cache%'"
            ).fetchall()
            self.assertEqual(rows, [("spec", "user", "use the cache")])
        finally:
            c.close()

    def test_down_lists_a_member_that_finished_and_a_reply_there_continues_it(self):
        c = Console(behavior="delegate", mailbox=True, env={
            "MOCK_HELPERS": "spec:Research the API",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("handing back what spec reported")
            c.pump(10)
            c.key(b"\x1b[B")
            c.wait("Team members")
            self.assertTrue(c.shown("spec") and c.shown("replies"), c.rows())
            c.key(b"\r")
            self.assertTrue(c.shown("done") and c.shown("reply ›"), c.rows())
            c.type("also the cache")
            c.key(b"\r")
            c.esc()
            c.esc()
            c.wait("spec is replying")
        finally:
            c.close()

    def test_a_helper_that_wants_to_run_a_command_is_asked_about_by_name(self):
        c = Console(behavior="delegate", mailbox=True, args=("--permission", "ask"), env={
            "MOCK_HELPERS": "spec:Research the API",
            "MOCK_HELPER_ASK": "spec",
            "MOCK_HELPER_DELAYS": "spec:0.2",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("· from the spec agent")
            self.assertTrue(c.shown("spec is read only"), c.rows())
            self.assertTrue(c.shown("curl -sL https://example.com/llms.txt"), c.rows())
            c.key(b"1")
            c.wait("allowed once")
            answer = c.repo / "helper-answer-spec.txt"
            c.pump(TURN, until=lambda s: answer.exists())
            self.assertIn("allow", answer.read_text())
        finally:
            c.close()

    def test_down_draws_each_helper_with_its_title_and_the_agents_its_cli_runs_inside_tasks_under_it(self):
        c = Console(behavior="delegate", mailbox=True, env={
            "MOCK_HELPERS": "spec:Research the API",
            "MOCK_HELPER_TASK": "spec",
            "MOCK_HELPER_DELAYS": "spec:60",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("Waiting for 1 team member")
            c.wait("· 1 sub-agent")
            c.key(b"\x1b[B")
            c.wait("Team members")
            self.assertTrue(c.shown("spec") and c.shown("Research the API"), c.rows())
            self.assertTrue(c.shown("⎿ sub-agent  Audit the parser"), c.rows())
            self.assertTrue(c.shown("src/parser.rs"), c.rows())
            self.assertEqual(len(c.prompts()), 2, "the Task is the helper's own CLI's, not a session of Orochi's")
        finally:
            c.close()

    def test_inside_a_host_pane_the_helpers_are_its_seats_blocked_while_one_asks_and_idle_while_a_report_waits(self):
        c = Console(behavior="delegate", mailbox=True, host=True, args=("--permission", "ask"), env={
            "MOCK_HELPERS": "spec:Research the API,explorer:Map the flow",
            "MOCK_HELPER_ASK": "spec",
            "MOCK_HELPER_DELAYS": "spec:0.2,explorer:60",
        })
        try:
            c.type("Make the model selectable")
            c.key(b"\r")
            c.wait("· from the spec agent")
            # The rest of the team goes on talking — explorer routes, the lead's turn ends —
            # and each of those rebuilds the listing; the seat waiting on the user stays so.
            c.pump(1.5)
            seats = c.seats()
            self.assertEqual(seats["spec"]["state"], "blocked", c.reports()[-3:])
            self.assertEqual(seats["spec"]["description"], "Research the API")
            self.assertEqual(seats["explorer"]["state"], "working", c.reports()[-3:])
            self.assertEqual(c.reports()[-1]["state"], "blocked")
            c.key(b"1")
            c.wait("allowed once")
            # spec reports right after; explorer keeps it waiting, so its report is held for
            # the lead and its seat reads idle until it goes back, rather than vanishing.
            # Under load explorer may still be discovering its route when spec's report lands.
            c.pump(TURN, until=lambda s:
                c.seats().get("spec", {}).get("state") == "idle"
                and c.seats().get("explorer", {}).get("agentType") is not None)
            seats = c.seats()
            self.assertEqual(seats["spec"]["state"], "idle", c.reports()[-3:])
            self.assertEqual(seats["spec"]["description"], "Research the API")
            self.assertEqual(seats["explorer"]["state"], "working")
            last = c.reports()[-1]
            self.assertEqual((last["state"], last.get("workingMode")), ("working", "monitoring"), last)
            self.assertTrue(all(seat["agentType"] == "test" for seat in seats.values()), seats)
        finally:
            c.close()

    def test_inside_a_host_pane_an_agent_the_leads_cli_runs_in_a_task_is_a_seat_and_its_calls_stay_off_the_leads_tool_line(self):
        c = Console(host=True, env={"MOCK_SUBAGENT": "1", "MOCK_TOOL_DELAY": "0.4"})
        try:
            c.type("Look into the API")
            c.key(b"\r")
            c.wait("Fixture completed.")
            c.pump(0.6)
            reports = c.reports()
            listed = [r for r in reports if r.get("subagents")]
            self.assertTrue(listed, reports)
            (seat,) = listed[0]["subagents"]
            self.assertEqual(seat["id"], "task-1")
            self.assertEqual(seat["description"], "Research the API")
            self.assertEqual((seat["state"], seat["agentType"], seat["model"]), ("working", "test", "sol-test"), seat)
            # The Task is the lead's tool; what runs inside it is not.
            self.assertTrue(any(r.get("toolName", "").startswith("Task") for r in reports), reports)
            self.assertFalse([r for r in reports if r.get("toolName") in ("Read", "Search")], reports)
            self.assertFalse(reports[-1].get("subagents"), "gone with the Task")
            rows = c.screen.text()
            self.assertTrue([row for row in rows if "Research the API" in row and "2 tool calls inside" in row], c.rows())
            self.assertFalse([row for row in rows if "src/a.rs" in row or "Search generate" in row],
                             "a sub-agent's calls are a count on the Task's row, not rows of their own")
        finally:
            c.close()


class ScreenModel(unittest.TestCase):
    """The screen these tests read the console back through has to survive a pty read that
    ends mid-escape. It did not: the ESC was dropped and the rest of the sequence drawn as
    text, so a correct redraw read back as a stale row and the suite failed at whatever rate
    the reads happened to split (macOS CI, 2026-09-24)."""

    def test_a_sequence_split_across_reads_draws_the_same_as_an_unsplit_one(self):
        whole = "ab\x1b[2;1Hcd\x1b[Kef\x1b[1;1Hgh"
        one = screen_module.Screen(rows=3, cols=10)
        one.feed(whole)
        for at in range(1, len(whole)):
            split = screen_module.Screen(rows=3, cols=10)
            split.feed(whole[:at])
            split.feed(whole[at:])
            self.assertEqual(split.text(), one.text(), f"split after {whole[:at]!r}")

    def test_an_escape_the_screen_does_not_know_is_still_skipped(self):
        # Only a tail that could still grow into a sequence is held over. An escape this
        # screen has no rule for is passed over exactly as it always was — the ESC alone —
        # and is not buffered waiting for a completion that will never come.
        one = screen_module.Screen(rows=2, cols=10)
        one.feed("a\x1bZb")
        self.assertEqual(one.text()[0], "aZb")
        self.assertEqual(one.pending, "")


class ChatTerminal(unittest.TestCase):
    def test_command_candidates_appear_above_the_input_and_free_their_rows(self):
        # "/n" matches, "/nzz" matches nothing, and backspacing returns to the match.
        shown, gone, back = typing(["/n", "zz", "\x7f\x7f"])

        def rows(screen):
            return [row for row in screen if row.strip()]

        listed = [row for row in rows(shown) if "/new" in row]
        self.assertTrue(listed, "\n".join(rows(shown)))
        # The candidate sits above the line being typed, which still shows what was typed.
        input_row = max(i for i, row in enumerate(shown) if row.strip().endswith("/n"))
        self.assertLess(
            max(i for i, row in enumerate(shown) if "/new" in row), input_row,
            "\n".join(rows(shown)),
        )
        # Nothing matches, so every candidate row is given back and cleared: a freed row must
        # not keep the text it had.
        self.assertFalse([row for row in gone if "/new" in row], "\n".join(rows(gone)))
        self.assertTrue([row for row in back if "/new" in row], "\n".join(rows(back)))

    def test_command_candidates_survive_an_agent_streaming_above_them(self):
        # Typed while a turn is running, which is its own key path and its own repainting.
        (shown,) = typing(["/n"], lines=30, during_turn=True)
        self.assertTrue(
            [row for row in shown if "/new" in row],
            "\n".join(row for row in shown if row.strip()),
        )

    def test_inside_a_host_pane_the_console_reports_its_state_and_nothing_else(self):
        # A pane an agent host opened carries its key; the console then says what it is doing
        # in OSC 9999, which the host strips from the screen.
        raw = []
        rows = chat(["秘密の依頼 ABC-123"], lines=2, env={"ORCA_PANE_KEY": "tab:1"}, raw=raw)
        data = b"".join(raw).decode("utf-8", "replace")
        reports = [json.loads(m) for m in re.findall(r"\x1b\]9999;(.*?)\x07", data)]
        states = [r["state"] for r in reports]
        self.assertIn("working", states, data[-2000:])
        self.assertEqual(states[-1], "done", states)
        self.assertTrue(all(r["agentType"] == "orochi" for r in reports))
        self.assertTrue(any(r.get("model", "").startswith("test · ") for r in reports), reports)
        self.assertIn("turnCompletedAt", reports[-1])
        # Never the request, never the reply.
        for report in reports:
            text = json.dumps(report, ensure_ascii=False)
            self.assertNotIn("ABC-123", text)
            self.assertNotIn("Fixture completed", text)
        # The sequence draws nothing.
        self.assertFalse([row for row in rows if "9999" in row], "\n".join(rows))

    def test_a_turn_ends_with_how_long_it_took_and_when(self):
        rows = chat(["hello"], lines=1)
        footer = [row for row in rows if row.startswith("✻ Worked for ")]
        self.assertEqual(len(footer), 1, "\n".join(rows))
        self.assertRegex(footer[0], r"^✻ Worked for \d+s · done \d\d:\d\d · test · sol-test")

    def test_outside_a_host_pane_the_console_reports_nothing(self):
        raw = []
        env = {k: "" for k in ("ORCA_PANE_KEY",)}
        chat(["hello"], lines=1, env=env, raw=raw)
        self.assertNotIn(b"\x1b]9999;", b"".join(raw))

    def test_messages_from_other_agents_slot_between_rows_of_the_reply(self):
        rows = chat(["3人のエージェントでディスカッションして"], lines=8, delay=0.4, seats=2)
        body = [row for row in rows if "the fixture keeps talking" in row]
        self.assertEqual(len(body), 8, "\n".join(rows))
        # The reply is one block: a message arriving mid-answer does not start it again.
        self.assertEqual(sum(row.startswith("⏺ ") for row in body), 1, "\n".join(rows))
        mail = [index for index, row in enumerate(rows) if row.startswith("✉ ")]
        first, last = rows.index(body[0]), rows.index(body[-1])
        self.assertTrue(any(first < index < last for index in mail), "\n".join(rows))


    def test_a_message_typed_mid_turn_never_lands_on_what_the_agent_is_writing(self):
        rows = chat(
            ["最初の依頼です。", "実行中に入力した二つ目の依頼です。"],
            lines=10,
            wait=False,
            delay=0.3,
            finish=2.0,
        )
        streamed = [row for row in rows if "the fixture keeps talking" in row]
        for row in streamed:
            self.assertRegex(row, r"^\s*(⏺ )?line \d+: the fixture keeps talking$")
        self.assertTrue(any("queued (1)" in row for row in rows), "\n".join(rows))
        # The queued line must not eat the row the agent was writing.
        self.assertEqual(sum("Fixture completed." in row for row in rows), 2, "\n".join(rows))
        self.assertEqual(len(streamed), 20, "\n".join(rows))

    def test_every_turn_flows_on_without_overwriting_the_last_one(self):
        # Long enough to wrap: the input grows to several rows and shrinks back on Enter.
        # Long enough to wrap the input over several rows, so sending it frees more rows than
        # the echo covers: whatever is left there is what the next lines are written on top of.
        messages = ["一回目です。" + "長めの依頼を書いて折り返させます。" * 6,
                    "二回目です。" + "こちらも長めに書いて折り返させます。" * 6]
        rows = chat(messages, lines=12)
        streamed = [row for row in rows if "the fixture keeps talking" in row]
        self.assertEqual(len(streamed), 12 * len(messages), "\n".join(rows))
        # Nothing else may share a streamed row: leftovers of an earlier draw would land here.
        for row in streamed:
            self.assertRegex(row, r"^\s*(⏺ )?line \d+: the fixture keeps talking$")
        self.assertEqual(sum(row.startswith("> ") for row in rows), len(messages), "\n".join(rows))
        self.assertEqual(
            sum("Fixture completed." in row for row in rows), len(messages), "\n".join(rows)
        )
        # The input area shrinks back on Enter: none of what was typed may survive anywhere
        # but in its own echo or in a queued line.
        for row in rows:
            if "折り返させます" in row:
                self.assertTrue(
                    row.startswith("> ") or "queued" in row, f"leftover input in {row!r}"
                )
        for index in range(1, 13):
            self.assertEqual(
                sum(row.endswith(f"line {index}: the fixture keeps talking") for row in rows),
                len(messages),
                "\n".join(rows),
            )

    def test_a_design_that_divides_the_work_is_offered_and_run_side_by_side(self):
        rows, repo, _, _ = divided()
        text = "\n".join(rows)
        # Asked once, after the design and with the order it would run in.
        self.assertTrue(any("alpha ‖ beta → gamma" in row for row in rows), text)
        self.assertTrue(any("team finished · result merged" in row for row in rows), text)
        # The division is for Orochi; the design itself stays in the transcript.
        self.assertTrue(any("Build alpha and beta side by side" in row for row in rows), text)
        self.assertFalse(any('"parts"' in row or "```" in row for row in rows), text)
        for part in ("alpha", "beta", "gamma"):
            self.assertEqual((repo / part / "done.txt").read_text(), part)
        self.assertEqual((repo / "completed.txt").read_text(), "integrated")

    def test_inside_a_host_pane_a_teams_members_are_its_seats_while_they_hold_sessions(self):
        raw = []
        rows, _, _, _ = divided(raw=raw, host=True)
        self.assertTrue(any("team finished · result merged" in row for row in rows), "\n".join(rows))
        seen = reports(raw)
        seated = [r for r in seen if r.get("subagents")]
        self.assertTrue(seated, seen)
        # alpha and beta run side by side, so at some point two members held sessions at once.
        self.assertTrue(any(len(r["subagents"]) >= 2 for r in seated), [r["subagents"] for r in seated])
        for seat in (seat for r in seated for seat in r["subagents"]):
            self.assertEqual((seat["state"], seat["agentType"]), ("working", "test"), seat)
            self.assertTrue(seat["model"].endswith("-test"), seat)
        self.assertTrue(all(r["state"] == "working" for r in seated), "a team at work is the pane working")
        self.assertEqual(seen[-1]["state"], "done")
        self.assertFalse(seen[-1].get("subagents"), "the team's seats go with the team")

    def test_interrupting_a_running_team_stops_it_and_leaves_it_resumable(self):
        rows, repo, data, _ = divided(
            env='MOCK_FAIL_ROLE = "implementer"\nMOCK_FAIL_PART = "alpha"\nMOCK_FAILURE_KIND = "hang"',
            stop_at="Stage 0, alpha",
        )
        text = "\n".join(rows)
        self.assertTrue(any("team stopped" in row for row in rows), text)
        self.assertTrue(any("collaborate-resume" in row for row in rows), text)
        (report,) = (data / "collaborations").glob("*/report.json")
        self.assertEqual(json.loads(report.read_text())["status"], "cancelled")
        self.assertFalse((repo / "alpha").exists())
    def test_esc_on_the_team_question_keeps_the_design_and_runs_nothing(self):
        # As declining a plan in Claude Code: nothing is built, and the next message carries on
        # from the design.
        rows, repo, data, prompts = divided(answer=b"\x1b", follow="go on")
        text = "\n".join(rows)
        self.assertFalse((data / "collaborations").exists(), text)
        self.assertFalse(any("following the plan above" in p for p in prompts), prompts)
        self.assertTrue(any("keeping the design" in row for row in rows), text)
        self.assertIn("Build alpha and beta side by side", prompts[-1])
        # A bare "go on" carries the user's earlier request with it (`is_bare_continuation`), so
        # the prompt names the request it continues rather than ending with the bare words.
        self.assertIn("go on", prompts[-1], prompts[-1])
        self.assertIn("Continue the user's earlier request:", prompts[-1], prompts[-1])
        self.assertIn("Plan the work first", prompts[-1], prompts[-1])

    def test_choosing_one_agent_carries_on_in_the_working_tree(self):
        rows, repo, data, prompts = divided(answer=b"2")
        self.assertFalse((data / "collaborations").exists(), "\n".join(rows))
        self.assertTrue(any("following the plan above" in p for p in prompts), prompts)


class ConsoleKeys(unittest.TestCase):
    """Esc, Ctrl-C, Ctrl-D and queued messages behave as in Claude Code
    (code.claude.com/docs/en/interactive-mode, /permissions)."""

    def test_level_opens_a_menu_like_codexs_reasoning_picker_and_the_choice_stays_in_sight(self):
        # `/level` lists how far Orochi takes a request, the current one marked, as Codex lists
        # its reasoning levels; ↓ and Enter choose, and a level other than the usual one stays
        # on the status row.
        c = Console()
        try:
            c.type("/level")
            c.key(b"\r")
            c.wait("How far should Orochi take each request?")
            screen = c.rows()
            for label in ["Light", "Auto (current)", "Thorough", "Persistent"]:
                self.assertIn(label, screen, screen)
            self.assertIn("Keep the team working until everything asked is done", screen, screen)
            for _ in range(2):
                c.key(b"\x1b[B", settle=0.15)
            c.key(b"\r")
            c.wait("level: Persistent")
            self.assertIn("Persistent · /level", c.rows(), c.rows())
            c.type("/level standard")
            c.key(b"\r")
            c.wait("level: Auto")
            c.pump(0.3)
            self.assertNotIn("Persistent · /level", c.rows(), c.rows())
        finally:
            c.close()

    def test_esc_at_an_idle_prompt_never_exits_and_twice_clears_the_draft(self):
        c = Console()
        try:
            c.type("draft text")
            c.esc()
            self.assertTrue(c.alive())
            self.assertIn("draft text", c.input()[0], c.rows())
            c.esc(settle=0.15)
            c.esc()
            self.assertNotIn("draft text", " ".join(c.input()), c.rows())
            # The cleared draft went to history.
            c.key(b"\x1b[A")
            self.assertIn("draft text", c.input()[0], c.rows())
            for _ in range(4):
                c.esc(settle=0.15)
            c.pump(0.5)
            self.assertTrue(c.alive(), c.rows())
        finally:
            c.close()

    def test_ctrl_c_clears_the_input_first_and_exits_on_the_second_press(self):
        c = Console()
        try:
            c.type("half a thought")
            c.key(b"\x03")
            self.assertNotIn("half a thought", " ".join(c.input()), c.rows())
            self.assertTrue(c.shown("Press Ctrl-C again to exit"), c.rows())
            self.assertTrue(c.alive())
            c.key(b"\x03")
            self.assertTrue(c.exited(), c.rows())
        finally:
            c.close()

    def test_ctrl_d_deletes_forward_and_asks_before_exiting(self):
        c = Console()
        try:
            c.type("ab")
            c.key(b"\x01")
            c.key(b"\x04")
            self.assertEqual(c.input()[0], "> b", c.rows())
            c.key(b"\x05")
            c.key(b"\x7f")
            c.key(b"\x04")
            self.assertTrue(c.shown("Press Ctrl-D again to exit"), c.rows())
            self.assertTrue(c.alive())
            # Too late to count as the second press: it asks again.
            time.sleep(1.0)
            c.key(b"\x04", settle=0.1)
            self.assertTrue(c.alive(), c.rows())
            c.key(b"\x04", settle=0.1)
            self.assertTrue(c.exited(), c.rows())
        finally:
            c.close()

    def test_ctrl_c_during_a_turn_stops_it_and_keeps_what_was_typed(self):
        c = Console(lines=60, delay=0.15)
        try:
            c.type("start working")
            c.key(b"\n")
            c.wait("line 2:")
            c.type("half typed")
            c.key(b"\x03")
            c.wait("Interrupted")
            self.assertIn("half typed", c.input()[0], c.rows())
            self.assertFalse(c.shown("line 60:"), c.rows())
            self.assertTrue(c.alive())
        finally:
            c.close()

    def test_esc_stops_the_turn_and_sends_what_was_queued_next(self):
        c = Console(lines=60, delay=0.15)
        try:
            c.type("first")
            c.key(b"\n")
            c.wait("line 2:")
            c.type("second")
            c.key(b"\n")
            c.wait("queued (1)")
            c.esc()
            c.wait("Interrupted")
            c.pump(START, until=lambda s: len(c.prompts()) >= 2)
            prompts = c.prompts()
            self.assertEqual(len(prompts), 2, prompts)
            self.assertTrue(prompts[1].rstrip().endswith("second"), prompts[1])
        finally:
            c.close()

    def test_up_takes_back_what_was_queued(self):
        c = Console(lines=60, delay=0.15)
        try:
            c.type("first")
            c.key(b"\n")
            c.wait("line 2:")
            for index, text in enumerate(["second", "third"], start=1):
                c.type(text)
                c.key(b"\n")
                c.wait(f"queued ({index})")
            c.key(b"\x1b[A")
            pinned = c.input()
            self.assertIn("second", pinned[0], c.rows())
            self.assertTrue(any("third" in row for row in pinned), c.rows())
            c.esc()
            c.wait("Interrupted")
            c.pump(2)
            # Nothing is left in the queue to send on its own.
            self.assertEqual(len(c.prompts()), 1, c.prompts())
            c.key(b"\n")
            c.pump(START, until=lambda s: len(c.prompts()) >= 2)
            self.assertIn("second\nthird", c.prompts()[1])
        finally:
            c.close()

    def test_esc_on_a_permission_prompt_declines_and_stops_the_turn(self):
        # The console answers permission requests itself unless asked to stop and ask.
        c = Console(behavior="permission_persist", args=("--permission", "ask"))
        try:
            c.type("edit the notes")
            c.key(b"\n")
            c.wait("Permission required")
            # The choices read as Claude Code's, with No last and on Esc.
            self.assertTrue(c.shown("1. Yes"), c.rows())
            self.assertTrue(c.shown("2. Yes, and don't ask again this session"), c.rows())
            self.assertTrue(c.shown("3. No, and say what to do instead (esc)"), c.rows())
            c.esc()
            c.wait("Stopped because the request was denied")
            # The panel grew over the transcript and shrank again; what was above it stays.
            self.assertTrue(c.shown("> edit the notes"), c.rows())
            self.assertTrue(c.shown("test · sol-test"), c.rows())
            # Told only "no", the fixture would try another way after 1.5 s; a stopped turn
            # never gets there.
            c.pump(2.5)
            self.assertFalse((c.repo / "alternative.txt").exists(), c.rows())
        finally:
            c.close()

    def test_an_agents_question_is_asked_with_its_answers_and_esc_skips_without_stopping(self):
        # Asked whatever the approval mode is: the default approves tool calls by itself, and
        # no mode knows the person's answer.
        c = Console(behavior="question")
        try:
            c.type("add a store")
            c.key(b"\n")
            c.wait("The agent asks")
            self.assertTrue(c.shown("Which database should it use?"), c.rows())
            self.assertTrue(c.shown("1. Postgres"), c.rows())
            self.assertTrue(c.shown("2. SQLite"), c.rows())
            self.assertTrue(c.shown("3. Skip, and answer in my own words (esc)"), c.rows())
            c.key(b"2")
            c.pump(START, until=lambda s: (c.repo / "answered.txt").exists())
            self.assertEqual(
                (c.repo / "answered.txt").read_text(),
                '{"action": "accept", "content": {"question_0": "SQLite"}}')
            c.wait("SQLite")
            (c.repo / "answered.txt").unlink()
            c.pump(START, until=lambda s: len(c.prompts()) >= 1 and not c.shown("The agent asks"))
            # Skipped, the agent is told so and carries on: nothing is stopped.
            c.type("and another")
            c.key(b"\n")
            c.wait("The agent asks")
            c.esc()
            c.pump(START, until=lambda s: (c.repo / "answered.txt").exists())
            self.assertEqual((c.repo / "answered.txt").read_text(), '{"action": "decline"}')
            c.wait("skipped")
            self.assertFalse(c.shown("Stopped because the request was denied"), c.rows())
            self.assertTrue(c.alive())
        finally:
            c.close()

    def test_esc_while_the_request_is_classified_starts_no_agent(self):
        c = Console(classifier=True, env={
            "MOCK_CLASSIFICATION": '{"task_type":"implementation","complexity":"normal","ambiguity":0.1}',
            "MOCK_CLASSIFY_DELAY": "3",
        })
        try:
            c.type("add a health endpoint")
            c.key(b"\n")
            c.pump(START, until=lambda s: len(c.prompts()) >= 1)
            c.esc()
            c.wait("Interrupted")
            c.pump(4)
            prompts = c.prompts()
            self.assertEqual(len(prompts), 1, prompts)
            self.assertIn("You are a task classifier", prompts[0])
            self.assertTrue(c.alive())
        finally:
            c.close()


if __name__ == "__main__":
    unittest.main()


class RepositoryMcpServers(unittest.TestCase):
    """A repository's own .mcp.json servers are asked about as Claude Code 2.1.278 asks: before
    they are used, with its wording and options, "Continue without" focused by default, Esc as
    "no", and the answer remembered for the repository."""

    ONE = json.dumps({"mcpServers": {"notes": {"command": "python3", "args": ["-c", "pass"]}}})
    TWO = json.dumps({"mcpServers": {"alpha": {"command": "python3"}, "beta": {"command": "python3"}}})

    def given(self, c):
        """The MCP servers the agent's session was opened with."""
        c.type("hello")
        c.key(b"\n")
        c.wait("Fixture completed.")
        return [s["name"] for s in c.requests("session/new")[-1]["params"].get("mcpServers", [])]

    def test_a_repository_server_is_asked_about_first_and_esc_refuses_it_for_good(self):
        c = Console(files={".mcp.json": self.ONE})
        try:
            c.wait("New MCP server found in this project: notes")
            # Each option is waited for, not merely looked for: they are drawn after the
            # heading, so a read that lands between the two saw a half-drawn dialog and
            # failed on a console that was about to be right (macOS CI, 2026-09-24).
            for option in ("Use this MCP server", "Use this and all future MCP servers in this project",
                           "Continue without using this MCP server"):
                c.wait(option)
            self.assertTrue(any("❯" in row and "Continue without using this MCP server" in row
                                for row in c.screen.text()), "no is the default:\n" + c.rows())
            c.esc()
            c.wait("not using notes")
            self.assertEqual(self.given(c), [], c.rows())
            choices = json.loads((c.dir / "data/mcp/choices.json").read_text())
            self.assertEqual([list(v["disabled"]) for v in choices.values()], [["notes"]])
        finally:
            c.close()

    def test_an_approved_repository_server_reaches_the_agent(self):
        c = Console(files={".mcp.json": self.ONE})
        try:
            c.wait("New MCP server found in this project: notes")
            c.key(b"1")
            c.wait("using notes from this repository's .mcp.json")
            self.assertEqual(self.given(c), ["notes"], c.rows())
        finally:
            c.close()

    def test_several_new_servers_are_one_checklist_every_one_ticked_to_begin_with(self):
        c = Console(files={".mcp.json": self.TWO})
        try:
            c.wait("2 new MCP servers found in this project")
            # Waited for, for the same reason: the checklist is drawn after its heading.
            c.wait("Select any you wish to enable.")
            c.wait("[✔] alpha")
            c.wait("[✔] beta")
            c.key(b" ")
            c.wait("[ ] alpha")
            c.key(b"\n")
            c.wait("using beta from this repository's .mcp.json")
            self.assertEqual(self.given(c), ["beta"], c.rows())
        finally:
            c.close()


class Roster(unittest.TestCase):
    def test_the_roster_is_shown_set_and_proposed_from_the_console_and_binds_the_next_turn(self):
        c = Console(env={"MOCK_SUGGESTION": json.dumps(
            {"roster": {"test": ["sol-test", "made-up"]}, "preferences": [], "why": "sol measured best"})})
        try:
            c.type("/roster")
            c.key(b"\r")
            c.wait("not discovered here yet")
            c.type("Hello")
            c.key(b"\r")
            c.wait("Fixture completed.")
            c.type("/roster")
            c.key(b"\r")
            c.wait("* sol-test")
            self.assertTrue(c.shown("* astra-test"), c.rows())
            c.type("/roster set test astra-test")
            c.key(b"\r")
            c.wait_flowing("applies when an agent is next chosen")
            self.assertIn('models = ["astra-test"]', (c.dir / "config.toml").read_text())
            # The conversation keeps its session until an agent is chosen again.
            c.type("/reroute")
            c.key(b"\r")
            c.pump(0.5)
            c.type("Again")
            c.key(b"\r")
            c.wait("Fixture completed.")
            self.assertTrue(c.shown("test · astra-test"), c.rows())
            c.type("/roster suggest")
            c.key(b"\r")
            c.wait("sol measured best")
            c.wait("roster: test sol-test")
            rosters = [line for line in (c.dir / "config.toml").read_text().splitlines()
                       if line.startswith("models = ")]
            self.assertEqual(rosters, ['models = ["sol-test"]'], "a model never advertised is dropped")
            c.type("/reroute")
            c.key(b"\r")
            c.pump(0.5)
            c.type("Once more")
            c.key(b"\r")
            c.wait("Fixture completed.")
            self.assertTrue(c.shown("test · sol-test"), c.rows())
        finally:
            c.close()


class StatusRow(unittest.TestCase):
    def test_a_click_on_the_refresh_button_reads_the_accounts_again(self):
        c = Console()
        try:
            c.wait("⟳ /usage")
            rows = c.screen.text()
            index = next(i for i, row in enumerate(rows) if "⟳ /usage" in row)
            column = rows[index].index("⟳") + 1
            # A press and its release, as a terminal sends them, at the button's cell.
            c.key(f"\x1b[<0;{column};{index + 1}M".encode())
            c.key(f"\x1b[<0;{column};{index + 1}m".encode())
            c.wait("read 0 account(s)")
            self.assertTrue(c.alive(), c.rows())
        finally:
            c.close()
