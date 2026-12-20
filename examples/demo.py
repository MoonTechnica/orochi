"""Try a profile and verify one execution in a temporary, account-free ACP workspace."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile

if __package__:
    from ._mock_workspace import CONFIG, FIXTURE, ROOT, environment
else:
    from _mock_workspace import CONFIG, FIXTURE, ROOT, environment


def main():
    binary = ROOT / "target/debug/orochi"
    if not binary.exists():
        raise SystemExit("Run cargo build --locked first.")

    with tempfile.TemporaryDirectory(prefix="orochi-demo-") as temp:
        work = Path(temp)
        env = environment(work)
        repo = work / "repo"
        repo.mkdir()
        skill = work / "data/skills/endpoint"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text(
            "---\nname: endpoint\ndescription: Check endpoint changes\n---\nCheck error handling.\n",
            encoding="utf-8",
        )
        config = work / "config.toml"
        log = work / "mock.jsonl"
        hook = work / "record.py"
        hook.write_text('''import json, sys
from pathlib import Path

event = json.load(sys.stdin)
assert "task" not in event
with Path(__file__).with_suffix(".log").open("a") as output:
    print(event["event"], file=output)
if event["event"] == "before_prompt":
    print("Check error handling in the tests.")
''', encoding="utf-8")
        # JSON string escaping is also valid for these TOML basic strings.
        python = json.dumps(sys.executable)
        config.write_text(f"""{CONFIG}
[scheduler]
permission = "deny"
[[agents]]
id = "demo"
provider = "openai"
command = {python}
args = [{json.dumps(str(FIXTURE))}]
[agents.env]
MOCK_LOG = {json.dumps(str(log))}

[[profiles]]
name = "endpoint"
tasks = ["implementation"]
effort = "simple"
skills = ["endpoint"]
mcp = []
system_prompt = "Report the checks you ran."

[[profiles.hooks]]
event = "before_prompt"
command = {python}
args = [{json.dumps(str(hook))}]
[[profiles.hooks]]
event = "after_prompt"
command = {python}
args = [{json.dumps(str(hook))}]

[[evaluator.checks]]
name = "tests"
command = {python}
args = ["-c", "from pathlib import Path; assert Path('completed.txt').exists()"]
""", encoding="utf-8")
        base = [binary, "--config", config, "--data-dir", work / "data", "--cwd", repo]

        def run(*args, quiet=False):
            print("\n$ orochi " + " ".join(args), flush=True)
            subprocess.run([*base, *args], check=True, env=env, timeout=60,
                           stdout=subprocess.DEVNULL if quiet else None)

        task = "Implement a small endpoint"
        run("profiles")
        run("extensions")
        run("agents", "--discover", quiet=True)
        run("roster", "show")
        discovery = log.read_bytes()
        run("--dry-run", "--offline", "--json", task)
        if log.read_bytes() != discovery or hook.with_suffix(".log").exists():
            raise RuntimeError("offline preview ran an agent or a hook")
        run(task)
        run("status")
        run("sessions")
        calls = [json.loads(line) for line in log.read_text().splitlines()]
        prompts = [call["params"]["prompt"] for call in calls if call["method"] == "session/prompt"]
        if len(prompts) != 1:
            raise RuntimeError("expected exactly one mock execution")
        prompt = json.dumps(prompts[0])
        for expected in [task, "Report the checks you ran.", "Check error handling in the tests.", "SKILL.md"]:
            if expected not in prompt:
                raise RuntimeError(f"missing on the mock execution: {expected}")
        if hook.with_suffix(".log").read_text().splitlines() != ["before_prompt", "after_prompt"]:
            raise RuntimeError("expected one hook before the mock prompt and one after")
        print("\nVerified offline preview, one mock prompt, profile instructions, skill and both hooks.")


if __name__ == "__main__":
    main()
