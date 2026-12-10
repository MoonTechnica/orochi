"""A stand-in for `limactl`: one VM whose state is a file (`absent` before it is created),
`start` / `stop` / `list --json`, `shell … incus …` handed to the fake `incus` beside it, and
any other `shell` command (the host setup script) taken as done. `Booting` is a VM Lima
already lists as Running whose guest does not answer yet, as a real one is while it starts."""
import json
import os
import sys

state = os.environ["FAKE_LIMA_STATE"]
log = os.environ["FAKE_LIMA_LOG"]
args = sys.argv[1:]
with open(log, "a") as f:
    f.write(json.dumps(args) + "\n")
status = open(state).read().strip() if os.path.exists(state) else "Stopped"
if args[:1] == ["list"]:
    if status != "absent":
        print(json.dumps({"name": "sbx-host", "status": "Running" if status == "Booting" else status}))
elif args[:1] == ["start"]:
    open(state, "w").write("Running")
elif args[:1] == ["stop"]:
    open(state, "w").write("Stopped")
elif args[:1] == ["shell"]:
    if status == "Booting":
        sys.stderr.write("ssh: connect to host 127.0.0.1 port 65405: Connection refused\n")
        sys.exit(255)
    if status != "Running":
        sys.stderr.write("instance is not running\n")
        sys.exit(1)
    if "incus" not in args:
        sys.stdin.read()
        sys.exit(0)
    rest = args[args.index("incus") + 1:]
    os.execv(os.environ["FAKE_INCUS"], [os.environ["FAKE_INCUS"]] + rest)
else:
    sys.exit(2)
