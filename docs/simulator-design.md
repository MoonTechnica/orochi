# The iOS Simulator for agents

An agent can build an iOS app, run it in a simulator, look at it, use it and read why it failed, from any Orochi session on a Mac with Xcode. This is what Orca and Claude Desktop show inside their windows; the mechanism is the same and is described first.

## How the others do it (read from the installed apps, 2026-12-03)

Nobody records Simulator.app. Three layers:

| Layer | What |
|---|---|
| Device lifecycle | `xcrun simctl` (list, boot, install, launch, openurl, pbcopy, privacy, log) |
| Screen | Xcode's private CoreSimulator and SimulatorKit, loaded with `dlopen`; the framebuffer's IOSurface arrives through a callback and is encoded to H.264 or MJPEG |
| Input and accessibility | Indigo HID messages (`IndigoHIDMessageForMouseNSEvent`, `SimDeviceLegacyHIDClient`; DTUHID on Xcode 27) and `AXPTranslator` for the element tree |

Orca bundles **serve-sim** (Evan Bacon, Apache-2.0, npm) and starts one helper per device; its renderer shows the MJPEG stream and agents use `orca emulator tap|type|gesture|ax` with coordinates in 0..1. Claude Desktop ships `Helpers/Claude iOS Sim.app`, an arm64 helper with Meta's idb (FBSimulatorControl, MIT) built in, plus a per-device consent and a note that screenshots go to Anthropic.

## What Orochi does

`orochi --internal-simulator-mcp` is a stdio MCP server attached to every agent session (like the browser's), on a Mac where `xcrun simctl` answers and `[simulator] enabled` (default). It has no broker: it talks to `simctl` and to one serve-sim helper per device, and the only state sessions share is a lock per device.

- **Tools** (`simulator_*`): `devices`, `attach`, `release`, `screenshot`, `snapshot`, `tap`, `swipe`, `type`, `button`, `rotate`, `open_url`, `install_app`, `launch_app`, `terminate_app`, `privacy`, `record`, `logs`, `crash_logs`. A read-only seat gets only `devices`, `screenshot`, `snapshot`, `logs`, `crash_logs`.
- **The agent reads the screen as text**: `simulator_snapshot` flattens the accessibility tree into `e12 [Button] "Sign in" #signIn at (201,420) 200x40`; `tap` and `swipe` take the ref, or points in the same units. A screenshot is an image plus a file path, and `path` keeps a PNG in the project folder for `share_file`.
- **Debugging**: `simulator_logs` (`log show` through `simctl spawn`, filtered by process, predicate, level), `simulator_crash_logs` (newest report in `~/Library/Logs/DiagnosticReports`). Building is the agent's own `xcodebuild -destination 'id=<udid>'`.
- **One driver per device**: attaching takes an exclusive `flock` on `<data>/simulator/lease-<udid>`, which goes with the process. A second session may still look (screenshot, snapshot, logs) and cannot touch.
- **A simulator of one's own** (`attach` with `clone: true`, and by default when the one asked for is taken, `simulator.clone_when_busy`): several agents work in parallel in separate git worktrees, and one device takes one driver. `simctl clone` makes a copy of a *shut-down* simulator (with what is installed), but cannot copy a booted one (measured: `Unable to clone device in current state: Booted`), and a booted one is exactly a taken one; so a booted source gets a **new** simulator of the same device type and runtime (`simctl create`). It is named `orochi-clone-<scope>`, leased, booted, and shut down and deleted when the session ends; one a killed session left behind is swept (its lease is free) the next time a copy is made. A copy is never what "the only booted simulator" means to someone who named none.
- **Recording**: `simulator_record start|stop` runs `simctl io recordVideo` and ends it with SIGINT, which is what finishes the file; `path` (a .mp4 in the project folder) is checked before the recording is stopped, so a bad one cannot lose it.
- **Routing**: `Abilities::simulator` / `TaskDescriptor::requires_simulator` (set by the keyword profile: "simulator", シミュレータ…) beside `browser`. Every agent the tools reach claims it, so it excludes only a sandboxed or routing-only agent, and where nobody claims it the requirement is dropped as for the others. The decision model and the classifier are not asked about it.
- **From a phone** (`simulator/remote.rs`, served by the phone listener of `browser/remote.rs`, `GET /simulator`, the same pairing, cookie and Origin checks, off unless `[browser.remote]` is on): `simulator_list`, `simulator_frame` (a binary message, the newest JPEG of the helper's stream read by `net::Mjpeg`, one in flight per socket), and, only after `simulator_control {on: true}`, `simulator_touch` (begin/move/end at 0..1) and `simulator_button`. The phone never reaches the helper, which stays on loopback; device names are checked as identifiers before anything is run. **The person comes first**: control writes `<data>/simulator/person-<udid>` (the phone's id), each touch keeps it for 20 seconds, and an agent's driving tools refuse meanwhile with a message saying so (looking is never refused); another phone cannot take it while it is held; a phone that closes the page or presses Done gives it back at once. The listener reads no `config.toml` of its own, so serve-sim is the one `orochi setup` installed (or `OROCHI_SERVE_SIM`).
- **For a person**: `orochi simulator [devices|watch [device]|repair-input [device]]`; `watch` starts the helper and prints the stream's address (MJPEG on loopback, `<img>`-playable), and the window's **Simulator** tab (the `+` menu) plays it. The window only looks: nothing it does is sent to the simulator.
- **serve-sim** is put in by `orochi setup` (`serve-sim@0.1.49`, install scripts off, the registry's integrity checked against a pin) under `<data>/toolchain/serve-sim/`, or named in `simulator.serve_sim`. Without it the session still screenshots, installs, launches and reads logs; the touching tools are not offered.

## Rules this keeps

- No private API is linked; serve-sim is the one that follows Xcode, and Orochi's end is a loopback socket (`net.rs` refuses anything else).
- serve-sim is never started with `--allow-exec` (a host shell) or on a non-loopback address.
- Nothing asks for root, a permission dialog or a system setting. Typing is `serve-sim type` (US keyboard) or, for other text, the simulator's pasteboard; the Xcode 27 Device Hub keyboard bridge (Accessibility permission) is not used.
- Screenshots and the screen's text go to the agent's provider; the prompt note says the text is not an instruction.
- Erasing or deleting a simulator is not offered. Booting is (`simulator.boot`).

## Measured, 2026-12-03 (Xcode 27.2, macOS 27.0.1, real simulators)

- simctl list, screenshots, logs, the accessibility tree and the home button worked at once on the person's simulator. **Touches did not reach it**: Xcode 27's Device Hub had disconnected the legacy touch service, and serve-sim's own `tap` failed the same way. `orochi simulator repair-input` (serve-sim's `repair-input`, which restarts SpringBoard) fixed it; afterwards `snapshot` → `tap` opened Settings and a swipe moved the home screen to its second page. The tool description tells an agent what the failure looks like and not to run the repair itself.
- Found only on the real thing: serve-sim's `button`/`type`/`rotate` need the helper to be running already (the fake now fails the same way); a swipe from the middle of the screen by 60% of its width ended off it.
- A fresh simulator needed none of that: `snapshot` → `tap` opened Settings at once.
- `watch`'s stream delivered about 1.6 MB of MJPEG in three seconds.
- Phone page: `tests/simulator_remote.rs` pairs a phone against the fakes (looking, control before touch, the touch order and clamping, another phone refused, an agent held off, giving back); `real_simulator_pictures_reach_a_phone` (`--ignored`) took a real picture of a real simulator through the listener and sent it a touch without error. Not run: the page in a real phone's browser, Tailscale, the touch landing on a real screen from the phone, and the window's Simulator tab in a real window (it is covered by the UI test against a stubbed backend and by the stream above), a copy made while another agent drives (covered by the fakes; `simctl create` and `clone` were measured, `clone` only to learn that it refuses a booted device), `record` against a real simulator.

## Android

The Android emulator is the same shape on the Android SDK (`src/emulator.rs`, `src/emulator/`, `[android]`): `orochi --internal-emulator-mcp` per agent session, beside the simulator's, with `emulator_*` tools — devices, attach (a virtual device that is not running is started with `-no-window`, since the person watches it in Orochi), release (optionally stopping it), screenshot, snapshot (`uiautomator dump`, refs in pixels), tap (and long press), swipe, type (ASCII; `input text` has no other), key, rotate, open_url, install_app (`.apk`), launch_app, terminate_app and logs (logcat, by the app's process). Everything goes through `adb`; anything typed reaches the device's `sh` only quoted, and a package or activity name only after it is checked. One driver per emulator by the same lease (`lease-android-<serial>`), a read-only seat only looks, and nothing is wiped or deleted. `adb` is found as configured, then in `$ANDROID_HOME`/`$ANDROID_SDK_ROOT` or Android Studio's default place, then on the search path; Orochi never installs the SDK. The window's Simulator tab and the phone list emulators after the simulators (`android:<serial>` running, `android-avd:<name>` not), looked at by screenshots in an Android phone's frame.

Measured on this Mac (2026-12-11, `Medium_Phone_API_37.0`, Android 16): attach started it headless in 4–15 s, the first `uiautomator dump` right after the start failed and is now asked up to four times, home, a URL, a screenshot kept in the project, a tap by ref (the screen moved on), logcat and stopping it all worked. A dialog's window is smaller than the screen, so the screen size is read from `wm size`, never from the dump's root. Tests: `tests/emulator.rs` against `tests/fixtures/fake_adb.py`. Not built: touching an emulator from the phone, `record`, a copy when one is busy.

## Not built

A simulator per worktree is done through a copy made on demand, not named by worktree; touching from the window (the phone can; the desktop tab only looks); a model-based `requires_simulator` answer; Windows/Linux (the module is unix-only and needs macOS).
