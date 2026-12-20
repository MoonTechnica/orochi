"""Measure concurrent quota refresh using Python timers and isolated local data."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

if __package__:
    from ._mock_workspace import CONFIG, FIXTURE, ROOT, environment
else:
    from _mock_workspace import CONFIG, FIXTURE, ROOT, environment


PROBE = """import json, sys, time
start = time.monotonic_ns()
time.sleep(int(sys.argv[1]) / 1000)
with open(sys.argv[2], 'a') as log:
    print(start, time.monotonic_ns(), file=log)
print(json.dumps({'schema_version': 1, 'windows': [
    {'bucket': 'local', 'remaining': 0.6, 'model': None, 'reset_at': None, 'affects_routing': True}
]}))
"""


class Trial:
    def __init__(self, root, binary, args):
        root.mkdir()
        self.env = environment(root)
        self.log = root / "times.log"
        self.acp_log = root / "acp.log"
        self.command = [binary.resolve(strict=True), "--config", root / "config.toml",
                        "--data-dir", root / "data", "--cwd", root, "quota", "--refresh"]
        self.ids = [f"fixture-{i}" for i in range(args.agents)]
        self.samples = []
        self.peaks = []
        probe_args = ["-c", PROBE, str(args.delay_ms), str(self.log)]
        config = CONFIG + "".join(f"""
[[agents]]
id = "{agent}"
provider = "openai"
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(FIXTURE))}]
[agents.env]
MOCK_LOG = {json.dumps(str(self.acp_log))}
[[quota.probes]]
agent = "{agent}"
kind = "command"
command = {json.dumps(sys.executable)}
args = {json.dumps(probe_args)}
""" for agent in self.ids)
        (root / "config.toml").write_text(config, encoding="utf-8")

    def run(self):
        self.log.write_text("")
        start = time.perf_counter()
        data = subprocess.check_output(self.command, env=self.env, timeout=120)
        self.samples.append((time.perf_counter() - start) * 1000)
        probes = json.loads(data)["probes"]
        if [p["agent"] for p in probes if p["status"] == "fresh"] != self.ids or self.acp_log.exists():
            raise RuntimeError("Unexpected agent invocation, failed check or changed report order")
        events = []
        for line in self.log.read_text().splitlines():
            start_ns, end_ns = map(int, line.split())
            events.extend([(start_ns, 1), (end_ns, -1)])
        if len(events) != 2 * len(self.ids):
            raise RuntimeError("Expected one local check per agent")
        active = peak = 0
        for _, delta in sorted(events):
            active += delta
            peak = max(peak, active)
        self.peaks.append(peak)

    def report(self):
        return {"binary": str(self.command[0]), "median_ms": round(statistics.median(self.samples), 1),
                "peak_checks": max(self.peaks)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/orochi")
    parser.add_argument("--compare", type=Path)
    parser.add_argument("--agents", type=int, default=8)
    parser.add_argument("--runs", type=int, default=9)
    parser.add_argument("--delay-ms", type=int, default=120)
    args = parser.parse_args()
    if not (1 <= args.agents <= 32 and args.runs > 0 and 1 <= args.delay_ms <= 2000):
        parser.error("use 1 to 32 agents, a positive run count and a delay of 1 to 2000 ms")
    with tempfile.TemporaryDirectory() as folder:
        trials = [Trial(Path(folder) / "current", args.binary, args)]
        if args.compare:
            trials.append(Trial(Path(folder) / "reference", args.compare, args))
        for n in range(args.runs):
            for trial in reversed(trials) if n % 2 else trials:
                trial.run()
        print(json.dumps({"agents": args.agents, "runs": args.runs, "delay_ms": args.delay_ms,
                          "trials": [t.report() for t in trials]}, indent=2))


if __name__ == "__main__":
    main()
