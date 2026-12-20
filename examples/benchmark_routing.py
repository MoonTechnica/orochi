#!/usr/bin/env python3
"""Measure the local router with a synthetic ACP agent and a temporary history.

Run from a checkout after cargo build --locked. Use --compare PATH to interleave
a second build. The measurements include CLI and mock process startup. No model,
real account, project, user config or installed extension participates.
"""
import argparse
import collections
import contextlib
import json
from pathlib import Path
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time

if __package__:
    from ._mock_workspace import CONFIG, FIXTURE, ROOT, environment
else:
    from _mock_workspace import CONFIG, FIXTURE, ROOT, environment


class Trial:
    def __init__(self, binary, root, models, admitted):
        self.binary = binary.resolve(strict=True)
        self.models = admitted
        self.samples = collections.defaultdict(list)
        self.root = root
        root.mkdir()
        self.env = environment(root)
        self.log = root / "acp.log"
        self.repo = root / "repo"
        subprocess.run(["git", "init", "-q", self.repo], check=True, env=self.env)
        self.config = root / "config.toml"
        # No version suffixes that would cause older members of one family to drop out.
        ids = [f"sol-test-{chr(97 + i % 26)}-{chr(97 + i // 26)}" for i in range(models)]
        self.config.write_text(f"""
{CONFIG}
[[mcp.servers]]
name = "fixture"
command = "true"
[[agents]]
id = "mock"
provider = "openai"
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(FIXTURE))}]
models = {json.dumps(ids[:admitted] if admitted < models else [])}
[agents.env]
MOCK_LOG = {json.dumps(str(self.log))}
MOCK_MODELS = "{','.join(ids)}"
""", encoding="utf-8")
        help_text = subprocess.check_output([self.binary, "--help"], env=self.env)
        self.offline = b"--offline" in help_text
        self.counts = {phase: self.run(phase) for phase in ("cold", "warm")}
        # Populate each build's own database using copies of one fixture run.
        # Only writable columns are returned by table_info on a generated-column table.
        with contextlib.closing(sqlite3.connect(root / "data/telemetry.sqlite3")) as db:
            columns = ",".join(row[1] for row in db.execute("PRAGMA table_info(runs)"))
            values = dict(zip(columns.split(","), db.execute(f"SELECT {columns} FROM runs LIMIT 1").fetchone()))
            placeholders = ",".join("?" for _ in values)
            for n in range(64):
                values["id"] = f"fixture-{n}"
                db.execute(f"INSERT INTO runs ({columns}) VALUES ({placeholders})", tuple(values.values()))
            db.commit()

    def run(self, phase):
        self.log.write_text("")
        args = [self.binary, "--config", self.config, "--data-dir", self.root / "data", "--cwd", self.repo]
        if phase in ("preview", "offline"):
            args += ["--dry-run", "--json"]
        if phase == "offline":
            args.append("--offline")
        start = time.perf_counter()
        result = subprocess.run(args + ["Implement endpoint"], env=self.env, capture_output=True, timeout=60)
        elapsed = (time.perf_counter() - start) * 1000
        if result.returncode:
            raise RuntimeError(result.stderr.decode(errors="replace"))
        calls = collections.Counter(json.loads(line)["method"] for line in self.log.read_text().splitlines())
        if phase in ("preview", "offline"):
            plan = json.loads(result.stdout)
            if calls["session/prompt"] or (phase == "offline" and calls):
                raise RuntimeError(f"unexpected ACP calls during {phase}: {calls}")
            self.candidates = len(plan["candidates"])
            if self.candidates != self.models:
                raise RuntimeError(f"expected {self.models} routes, saw {self.candidates} during {phase}")
            self.samples[phase].append(elapsed)
        elif calls["session/prompt"] != 1:
            raise RuntimeError(f"unexpected number of mock prompts: {calls}")
        return calls

    def report(self):
        return {
            "binary": str(self.binary),
            "candidates": self.candidates,
            "acp_calls": self.counts,
            "median_ms": {key: round(statistics.median(values), 1) for key, values in self.samples.items()},
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/orochi")
    parser.add_argument("--compare", type=Path)
    parser.add_argument("--models", type=int, default=32)
    parser.add_argument("--admit", type=int, help="limit the roster to the first N models")
    parser.add_argument("--runs", type=int, default=9)
    args = parser.parse_args()
    if not (1 <= args.models <= 128 and args.runs > 0):
        parser.error("use 1 to 128 models and at least one run")
    admitted = args.models if args.admit is None else args.admit
    if not 1 <= admitted <= args.models:
        parser.error("--admit must be between 1 and --models")
    with tempfile.TemporaryDirectory() as folder:
        trials = [Trial(args.binary, Path(folder) / "current", args.models, admitted)]
        if args.compare:
            trials.append(Trial(args.compare, Path(folder) / "reference", args.models, admitted))
        for i in range(args.runs):
            for trial in reversed(trials) if i % 2 else trials:
                trial.run("preview")
            for trial in trials:
                if trial.offline:
                    trial.run("offline")
        print(json.dumps({"runs": args.runs, "models": args.models, "admitted": admitted, "trials": [
            trial.report() for trial in trials
        ]}, indent=2))


if __name__ == "__main__":
    main()
