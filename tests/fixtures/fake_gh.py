#!/usr/bin/env python3
"""A `gh` that answers `gh api` from files: `fake_gh.py <dir> api [--hostname H] <path>`.

`<dir>/<path without its query, '/' as '_'>.json` is the answer; no such file is GitHub's 404.
`<dir>/signed-out` makes every call fail the way `gh` does with nobody signed in. Each call's
arguments are appended to `<dir>/calls.log`, one line each.

With `--input -` the call is a POST: what came on stdin is kept as `<dir>/posted.json` and
answered as the comment GitHub would have made of it, unless `<dir>/read-only` exists, which
refuses it as GitHub refuses someone who may not write.
"""
import json
import pathlib
import sys

home = pathlib.Path(sys.argv[1])
args = sys.argv[2:]
with open(home / "calls.log", "a") as log:
    log.write(" ".join(args) + "\n")
if (home / "signed-out").exists():
    sys.stderr.write("To get started with GitHub CLI, please run:  gh auth login\n")
    sys.exit(4)
if args[:2] == ["issue", "view"] and (home / "projects.json").exists():
    print((home / "projects.json").read_text())
    sys.exit(0)
if not args or args[0] != "api":
    sys.stderr.write(f"unknown command {args[:1]}\n")
    sys.exit(1)
if "--input" in args:
    sent = sys.stdin.read()
    if (home / "read-only").exists():
        sys.stdout.write('{"message":"Resource not accessible"}')
        sys.stderr.write("gh: Resource not accessible by personal access token (HTTP 403)\n")
        sys.exit(1)
    (home / "posted.json").write_text(sent)
    json.dump(
        {
            "user": {"login": "octocat"},
            "body": json.loads(sent)["body"],
            "created_at": "2026-12-04T12:00:00Z",
            "html_url": "https://github.com/acme/widgets/issues/9#issuecomment-99",
        },
        sys.stdout,
    )
    sys.exit(0)
path = args[-1].split("?")[0]
answer = home / (path.replace("/", "_") + ".json")
if not answer.exists():
    sys.stdout.write('{"message":"Not Found"}')
    sys.stderr.write("gh: Not Found (HTTP 404)\n")
    sys.exit(1)
sys.stdout.write(answer.read_text())
