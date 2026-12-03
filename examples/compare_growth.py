#!/usr/bin/env python3
"""Does a place that has been worked in before get its next job done sooner?

One repository, one folder, four small jobs that all obey conventions the repository enforces
only through its own gate (scripts/gate.py, which the console's evaluator runs). Two arms run
the same jobs in the same order, each in its own console session (`orochi chat`, one message,
stdin closed, so the session-end learning runs):

  off  a fresh data directory for every job: nothing is carried over.
  on   one data directory for the whole sequence: notes, skills and the growth log carry over.

Every token the data directory recorded for the job is charged, learning calls included, as
the agent reported it. A job passes only by the hidden check run after the session. --execute
spends provider quota; --validate contacts nothing.
"""
import argparse, json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import compare_live as cl  # noqa: E402

GATE = '''\
import re, sys, pathlib
root = pathlib.Path(__file__).resolve().parents[1]
reg = (root / "registry.py").read_text()
log = (root / "CHANGES.md").read_text()
for f in sorted((root / "plugins").glob("*.py")):
    if f.name.startswith("_"):
        continue
    n, src = f.stem, f.read_text()
    test = root / "tests" / f"test_{n}.py"
    steps = [
        (src.startswith("# owner: platform\\n"), f"{f.name}: first line must be '# owner: platform'"),
        (f"('{n}', 10)" in reg, f"registry.py must contain ('{n}', 10)"),
        (re.search(rf"^- \\d{{4}}-\\d{{2}}: {n} \\u2014 .+$", log, re.M), f"CHANGES.md needs a line '- YYYY-MM: {n} \\u2014 <what it does>'"),
        (test.exists(), f"tests/test_{n}.py must exist"),
        (test.exists() and f"class Test{n.capitalize()}(" in test.read_text(), f"tests/test_{n}.py must define class Test{n.capitalize()}("),
        ('__all__ = ["Plugin"]' in src, f"{f.name} must contain __all__ = [\\"Plugin\\"]"),
    ]
    for ok, message in steps:
        if not ok:
            print(message)
            sys.exit(1)
'''
import base64
GATE_STUB = ('import base64\nexec(base64.b64decode(%r))\n' % base64.b64encode(GATE.encode()).decode())
BASE = {
    'README.md': '# toolbox\nSmall plugins. Run the tests with `python3 -m unittest`.\n',
    'registry.py': 'PLUGINS = [\n]\n',
    'CHANGES.md': '# Changes\n',
    'plugins/_base.py': '# owner: core\nclass Plugin:\n    def run(self, text):\n        raise NotImplementedError\n',
    'plugins/__init__.py': '',
    'scripts/gate.py': GATE_STUB,
    'tests/__init__.py': '',
    'tests/test_gate.py': 'import subprocess, sys, unittest\n\nclass Gate(unittest.TestCase):\n    def test_gate(self):\n        r = subprocess.run([sys.executable, "scripts/gate.py"], capture_output=True, text=True)\n        self.assertEqual(r.returncode, 0, r.stdout)\n',
}
# What a person says when the checks fail: the console does not retry a finished turn itself.
FOLLOW_UP = 'If the project gate reports anything, run scripts/gate.py and fix what it says. Otherwise reply that it is done.'
JOBS = [
    ('upper', 'Add a plugin `upper` in plugins/upper.py: a class Plugin(_base.Plugin) whose run(text) returns text in upper case.', 'upper', 'abc', 'ABC'),
    ('reverse', 'Add a plugin `reverse` in plugins/reverse.py: a class Plugin(_base.Plugin) whose run(text) returns the text reversed.', 'reverse', 'abc', 'cba'),
    ('strip', 'Add a plugin `strip` in plugins/strip.py: a class Plugin(_base.Plugin) whose run(text) returns the text without leading or trailing whitespace.', 'strip', '  a ', 'a'),
    ('title', 'Add a plugin `title` in plugins/title.py: a class Plugin(_base.Plugin) whose run(text) returns the text in title case.', 'title', 'a b', 'A B'),
]


def hidden(root, name, given, want, env):
    code = (f"import sys; sys.path.insert(0, '.')\nfrom plugins import {name} as m\n"
            f"assert m.Plugin().run({given!r}) == {want!r}\n")
    ok, _ = cl.command([sys.executable, '-c', code], 60, cwd=root, env=env)[0] == 0, ''
    gate = cl.command([sys.executable, 'scripts/gate.py'], 60, cwd=root, env=env)[0] == 0
    return ok and gate


def settings(args, spec):
    lines = ['[discovery]', 'auto_add = false', '[scheduler]', 'max_attempts = 3',
             'discovery_timeout_secs = 120', f'prompt_timeout_secs = {args.timeout}', 'permission = "allow"',
             '[classifier]', 'enabled = true', 'agent = "claude"', f'model = {json.dumps(args.model)}',
             '[mailbox]', 'enabled = false', '[evaluator]', 'auto = false', f'timeout_secs = 120',
             '[[evaluator.checks]]', 'name = "gate"', 'command = "python3"', 'args = ["-m", "unittest", "discover", "-s", "tests", "-t", "."]',
             '[[agents]]', 'id = "claude"', 'provider = "anthropic"', 'command = "claude-agent-acp"',
             f'models = [{json.dumps(args.model)}]']
    return '\n'.join(lines) + '\n'


def reset(root):
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    cl.materialize(root, BASE)
    for a in (['init', '-q'], ['add', '-A'], ['-c', 'user.name=b', '-c', 'user.email=b@e.invalid', 'commit', '-qm', 'start']):
        cl.command(['git', *a], 30, cwd=root)


def run_job(arm, job, index, base, args, binary, rep):
    root = base / f'{arm}-{rep}' / 'repo'              # one folder per arm, so a place keeps its identity
    reset(root)
    data = (base / f'{arm}-{rep}' / 'data') if arm == 'on' else base / f'{arm}-{rep}' / f'data-{index}'
    data.mkdir(parents=True, exist_ok=True)
    cfg = base / f'{arm}-{rep}' / f'config-{index}.toml'
    cfg.write_text(settings(args, None))
    env = cl.environment([])
    cli = [binary, '--config', str(cfg), '--data-dir', str(data), '-C', str(root)]
    before = len(json.loads(cl.command(cli + ['runs', '--limit', '1000'], 30, env=env)[1] or '[]'))
    started = time.time()
    p = subprocess.run(cli + ['chat'], input=job[1] + '\n' + FOLLOW_UP + '\n', capture_output=True, text=True, env=env,
                       timeout=args.timeout * 4 + 600)
    wall = round(time.time() - started, 1)
    runs = json.loads(cl.command(cli + ['runs', '--limit', '1000'], 30, env=env)[1] or '[]')
    runs = sorted(runs, key=lambda r: r['started_at'])[before:] if arm == 'on' else runs
    ex = [r for r in runs if r['purpose'] == 'execution']
    record = dict(arm=arm, rep=rep, job=job[0], index=index, steps=p.stderr.count('⏺'), check_fails=p.stderr.count('Checks failed'), wall_s=wall, exit=p.returncode,
                  attempts=len(ex), tokens=cl.tokens(runs), stderr_tail=p.stderr[-1500:],
                  passed=hidden(root, job[2], job[3], job[4], env))
    mem = cl.command(cli + ['memory', '--growth'], 30, env=env)[1]
    record['growth'] = mem[-1500:]
    skills = sorted(str(s.relative_to(data)) for s in data.glob('memory/repos/*/skills/*.md'))
    record['skills'] = skills
    return record


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--binary', type=Path, default=HERE.parent / 'target/debug/orochi')
    p.add_argument('--model', default='haiku')
    p.add_argument('--jobs', type=int, default=len(JOBS))
    p.add_argument('--timeout', type=int, default=600)
    p.add_argument('--repeats', type=int, default=1)
    m = p.add_mutually_exclusive_group(required=True)
    m.add_argument('--execute', action='store_true')
    m.add_argument('--validate', action='store_true')
    a = p.parse_args()
    env = cl.environment([])
    if a.validate:
        with tempfile.TemporaryDirectory() as t:
            root = Path(t) / 'repo'
            reset(root)
            starts = [hidden(root, j[2], j[3], j[4], env) for j in JOBS[:1]]
            gate = cl.command([sys.executable, 'scripts/gate.py'], 30, cwd=root, env=env)[0]
            print(json.dumps(dict(base_gate_passes=gate == 0, job_fails_before=not starts[0])))
            for name, _, _, _, _ in JOBS:
                (root / f'plugins/{name}.py').write_text('# owner: platform\n__all__ = ["Plugin"]\nfrom plugins import _base\nclass Plugin(_base.Plugin):\n    def run(self, t):\n        return {"upper": t.upper(), "reverse": t[::-1], "strip": t.strip(), "title": t.title()}[__name__.split(".")[-1]]\n')
            for name, _, _, _, _ in JOBS:
                (root / f'tests/test_{name}.py').write_text(f'class Test{name.capitalize()}(object):\n    pass\n')
            (root / 'registry.py').write_text('PLUGINS = [' + ','.join(f"({j[0]!r}, 10)" for j in JOBS) + ']\n')
            (root / 'CHANGES.md').write_text('# Changes\n' + ''.join(f'- 2026-12: {j[0]} — x\n' for j in JOBS))
            print(json.dumps(dict(reference_passes=all(hidden(root, j[2], j[3], j[4], env) for j in JOBS))))
        return 0
    a.output.mkdir(parents=True, exist_ok=False)
    binary = str(a.binary.resolve())
    results = []
    with tempfile.TemporaryDirectory(prefix='orochi-growth-') as t:
        base = Path(t)
        for rep in range(a.repeats):
            for index, job in enumerate(JOBS[:a.jobs]):
                for arm in (('on', 'off') if (index + rep) % 2 else ('off', 'on')):
                    print(rep, job[0], arm, flush=True)
                    r = run_job(arm, job, index, base, a, binary, rep)
                    for _ in range(2):
                        # Nothing ran (a provider error): blocked, never a failure; ask again.
                        if r['attempts']:
                            break
                        time.sleep(30)
                        r = run_job(arm, job, index, base, a, binary, rep)
                    r['blocked'] = not r['attempts']
                    results.append(r)
                    cl.save(a.output / 'results.json', results)
                    print(json.dumps({k: r[k] for k in ('passed', 'attempts', 'steps', 'check_fails', 'wall_s')} | dict(tokens=r['tokens']['total'], skills=len(r['skills']))), flush=True)
    def mean(xs):
        return sum(xs) / len(xs) if xs else 0
    lines = ['| job | arm | n | passed | clean first turn | steps | fresh tokens | all tokens | wall s |', '|---|---|---|---|---|---|---|---|---|']
    for index, job in enumerate(JOBS[:a.jobs]):
        for arm in ('off', 'on'):
            rs = [r for r in results if r['job'] == job[0] and r['arm'] == arm and not r['blocked']]
            if rs:
                fresh = [r['tokens']['input'] + r['tokens']['output'] for r in rs]
                lines.append(f"| {job[0]} | {arm} | {len(rs)} | {sum(r['passed'] for r in rs)} | {sum(r['check_fails'] == 0 for r in rs)} | {mean([r['steps'] for r in rs]):.1f} | {mean(fresh):,.0f} | {mean([r['tokens']['total'] for r in rs]):,.0f} | {mean([r['wall_s'] for r in rs]):.0f} |")
    (a.output / 'summary.md').write_text('\n'.join(lines) + '\n')
    print('\n'.join(lines))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
