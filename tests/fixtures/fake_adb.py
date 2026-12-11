#!/usr/bin/env python3
"""A stand-in for the Android SDK's `adb` and `emulator`: one virtual device that may be
running, a log of what was asked. Which one it is comes from the name it is run by."""
import base64, json, os, sys

D = os.environ["FAKE_ADB_DIR"]
RUNNING = os.path.join(D, "running")
args = sys.argv[1:]
with open(os.path.join(D, "adb.log"), "a") as log:
    log.write(json.dumps(args) + "\n")

PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
UI = """<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0"><node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="dev.example" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[0,0][1080,2400]"><node index="0" text="Sign in" resource-id="dev.example:id/title" class="android.widget.TextView" package="dev.example" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[100,200][980,300]" /><node index="1" text="" resource-id="dev.example:id/email" class="android.widget.EditText" package="dev.example" content-desc="Email" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[100,400][980,520]" /><node index="2" text="Continue &amp; go" resource-id="dev.example:id/go" class="android.widget.Button" package="dev.example" content-desc="" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[100,600][980,720]" /></node></hierarchy>"""

name = os.path.basename(sys.argv[0])
if name.startswith("fake_emulator"):
    if args == ["-list-avds"]:
        print("Pixel_9_API_36")
        sys.exit(0)
    if args[:2] == ["-avd", "Pixel_9_API_36"]:
        open(RUNNING, "w").write("1")
        sys.exit(0)
    sys.exit(1)

serial = None
if args[:1] == ["-s"]:
    serial, args = args[1], args[2:]
running = os.path.exists(RUNNING)

if args == ["devices"]:
    print("List of devices attached")
    if running:
        print("emulator-5554\tdevice")
    sys.exit(0)
if serial and (serial != "emulator-5554" or not running):
    print(f"adb: device '{serial}' not found", file=sys.stderr)
    sys.exit(1)
if args == ["emu", "avd", "name"]:
    print("Pixel_9_API_36\nOK")
elif args == ["emu", "kill"]:
    os.remove(RUNNING)
    print("OK: killing emulator, bye bye")
elif args[:1] == ["exec-out"] and args[1:] == ["screencap", "-p"]:
    sys.stdout.buffer.write(PNG)
elif args[:1] == ["install"]:
    print("Success")
elif args[:1] == ["shell"]:
    line = args[1]
    if line.startswith("getprop ro.build.version.release"):
        print("16")
    elif line.startswith("getprop sys.boot_completed"):
        print("1")
    elif line.startswith("uiautomator dump"):
        print(UI)
    elif line == "wm size":
        print("Physical size: 1080x2400")
    elif line.startswith("pidof "):
        print("4242" if line.endswith("dev.example") else "")
    elif line.startswith("logcat"):
        print("12-11 10:00:00.000  4242  4242 E Example: it broke")
    # input, am, monkey, settings: nothing to say
else:
    print("unknown command", file=sys.stderr)
    sys.exit(1)
