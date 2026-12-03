#!/usr/bin/env python3
"""A stand-in for `xcrun simctl`: a few simulators, a log of what was asked."""
import json, os, signal, sys, time

D = os.environ["FAKE_SIM_DIR"]
A = sys.argv[1:]
with open(os.path.join(D, "xcrun.log"), "a") as f:
    f.write(json.dumps(A) + "\n")
state_file = os.path.join(D, "state.json")
DEVICES = [
    ("AAAAAAAA-0000-0000-0000-000000000001", "iPhone 18 Pro", "iOS-27-0"),
    ("AAAAAAAA-0000-0000-0000-000000000002", "iPad mini", "iOS-27-0"),
    ("AAAAAAAA-0000-0000-0000-000000000003", "iPhone Air", "iOS-27-0"),
]
extra_file = os.path.join(D, "extra.json")
EXTRA = json.load(open(extra_file)) if os.path.exists(extra_file) else []
DEVICES += [tuple(e) for e in EXTRA]


def kind(name):
    return "com.apple.CoreSimulator.SimDeviceType." + name.replace(" ", "-")


def add(name, rt):
    udid = "BBBBBBBB-0000-0000-0000-%012d" % (len(EXTRA) + 1)
    EXTRA.append([udid, name, rt])
    json.dump(EXTRA, open(extra_file, "w"))
    return udid
if os.path.exists(state_file):
    booted = set(json.load(open(state_file)))
else:
    booted = {DEVICES[0][0]}


def save():
    json.dump(sorted(booted), open(state_file, "w"))


if not A or A[0] != "simctl":
    sys.exit(2)
cmd = A[1:]
if cmd[0] == "help":
    print("usage: simctl")
elif cmd[:3] == ["list", "devices", "available"]:
    runtimes = {}
    for udid, name, rt in DEVICES:
        runtimes.setdefault("com.apple.CoreSimulator.SimRuntime." + rt, []).append(
            {"udid": udid, "name": name, "state": "Booted" if udid in booted else "Shutdown", "isAvailable": True,
             "deviceTypeIdentifier": kind(name)}
        )
    print(json.dumps({"devices": runtimes}))
elif cmd[0] == "bootstatus":
    booted.add(cmd[1]); save()
elif cmd[0] == "shutdown":
    booted.discard(cmd[1]); save()
elif cmd[0] == "io" and cmd[2] == "screenshot":
    open(cmd[-1], "wb").write(b"\x89PNG\r\n\x1a\nfake" if cmd[-1].endswith(".png") else b"\xff\xd8\xff\xe0fake")
    print("Wrote screenshot to: " + cmd[-1], file=sys.stderr)
elif cmd[0] == "launch":
    print([c for c in cmd[1:] if not c.startswith("--")][1] + ": 4242")
elif cmd[0] == "spawn" and cmd[2:4] == ["log", "show"]:
    for i in range(300):
        print(f"2026-12-03 10:00:{i % 60:02d} MyApp[1] line {i}")
elif cmd[0] == "pbcopy":
    open(os.path.join(D, "pasteboard"), "wb").write(sys.stdin.buffer.read())
elif cmd[0] == "create":
    print(add(cmd[1], cmd[3].rsplit(".", 1)[1]))
elif cmd[0] == "clone":
    if cmd[1] in booted:
        print("Unable to clone device in current state: Booted", file=sys.stderr); sys.exit(1)
    print(add(cmd[2], "iOS-27-0"))
elif cmd[0] == "delete":
    EXTRA[:] = [e for e in EXTRA if e[0] != cmd[1]]
    json.dump(EXTRA, open(extra_file, "w")); booted.discard(cmd[1]); save()
elif cmd[0] == "io" and cmd[2] == "recordVideo":
    open(cmd[-1], "wb").write(b"fake-mp4-start")
    def finish(*_):
        open(cmd[-1], "ab").write(b"-end"); sys.exit(0)
    signal.signal(signal.SIGINT, finish)
    for _ in range(600):
        time.sleep(0.1)
elif cmd[0] in ("install", "terminate", "openurl", "privacy"):
    pass
else:
    print("unknown " + " ".join(cmd), file=sys.stderr); sys.exit(1)
