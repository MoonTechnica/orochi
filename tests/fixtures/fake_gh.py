#!/usr/bin/env python3
"""A `gh` that answers `gh api` from files: `fake_gh.py <dir> api [--hostname H] <path>`.

`<dir>/<path without its query, '/' as '_'>.json` is the answer; no such file is GitHub's 404.
`<dir>/signed-out` makes every call fail the way `gh` does with nobody signed in. Each call's
arguments are appended to `<dir>/calls.log`, one line each.
"""
import pathlib
import sys

home = pathlib.Path(sys.argv[1])
args = sys.argv[2:]
with open(home / "calls.log", "a") as log:
    log.write(" ".join(args) + "\n")
if (home / "signed-out").exists():
    sys.stderr.write("To get started with GitHub CLI, please run:  gh auth login\n")
    sys.exit(4)
if not args or args[0] != "api":
    sys.stderr.write(f"unknown command {args[:1]}\n")
    sys.exit(1)
path = args[-1].split("?")[0]
answer = home / (path.replace("/", "_") + ".json")
if not answer.exists():
    sys.stdout.write('{"message":"Not Found"}')
    sys.stderr.write("gh: Not Found (HTTP 404)\n")
    sys.exit(1)
sys.stdout.write(answer.read_text())
