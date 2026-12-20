# Routing performance and ACP verification

Remeasured on 2026-12-21 on macOS arm64 with Rust 1.96.0 and Python 3.14.6. The reference
binary came from `a357c35`. The updated binary came from the local application bundle.
Both binaries used the same release profile. The benchmarks
use local processes and synthetic data. The [live checks](#live-acp-checks) were separate.

## Route preview

Median elapsed milliseconds, including CLI startup. The live preview also starts a Python
ACP adapter. The offline preview reads the saved capabilities and the same local history.
Each trial checks that the expected number of candidates survived selection.

| Advertised models | On roster | Runs per build | Reference | Updated | Reduction | Updated offline |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 1 | 13 | 127.9 | 95.0 | 25.7% | 66.1 |
| 32 | 32 | 21 | 129.8 | 96.0 | 26.0% | 66.9 |
| 32 | 4 | 21 | 127.9 | 95.0 | 25.7% | 66.5 |
| 128 | 128 | 13 | 146.1 | 96.3 | 34.1% | 68.0 |

## ACP configuration requests

Count of `session/set_config_option` messages in an execution with one mock MCP definition.
The first execution starts with no saved capabilities. The next uses the saved snapshot.
Each execution sent one prompt to the fixture. Neither preview sent a prompt. Offline
preview made zero ACP calls.

| Advertised | On roster | First, reference | First, updated | Next, reference | Next, updated |
|---:|---:|---:|---:|---:|---:|
| 1 | 1 | 0 | 0 | 1 | 0 |
| 32 | 32 | 65 | 33 | 1 | 1 |
| 32 | 4 | 65 | 5 | 1 | 1 |
| 128 | 128 | 257 | 129 | 1 | 1 |

For scheduled work Orochi probes admitted models and reuses the results when opening
the execution session with the selected tools. A fresh session that already has its only
advertised model selected needs no model change. An explicit `agents --discover` still
inspects the full roster.

## Quota refresh

Median elapsed milliseconds across nine forced refreshes per build, including CLI and
process startup. Each local Python command waits 120 ms and returns one valid quota
window. The benchmark checks that every agent is read once and that the report keeps
the configured order. No ACP sessions start.

| Agents | Reference | Updated | Reduction | Peak concurrent checks, updated |
|---:|---:|---:|---:|---:|
| 1 | 162.1 | 163.2 | -0.7% | 1 |
| 4 | 625.5 | 166.3 | 73.4% | 4 |
| 8 | 1274.9 | 323.0 | 74.7% | 4 |

The reference checked one account at a time. With just one account there is no
parallel work and the median was 1.1 ms higher. With four and eight accounts,
concurrent reads cut the total time by about three quarters. Normal execution
can also skip a check when a reading is fresh or an account is cooling down.
The forced refresh measures only the work of reading all the accounts.

## Reproduce the comparison

Build the reference checkout separately with `cargo build --release --locked` and set
`OLD` to the absolute path of its executable. Run the following in the updated checkout.

```sh
cargo build --release --locked
while read -r models admitted runs; do
    python3 examples/benchmark_routing.py --binary target/release/orochi \
        --compare "$OLD" --models "$models" --admit "$admitted" --runs "$runs"
done <<'CASES'
1 1 13
32 32 21
32 4 21
128 128 13
CASES

for agents in 1 4 8; do
    python3 examples/benchmark_quota.py --binary target/release/orochi \
        --compare "$OLD" --agents "$agents" --delay-ms 120 --runs 9
done
```

The [routing](../examples/benchmark_routing.py) and [quota](../examples/benchmark_quota.py)
benchmarks alternate the build order on successive trials. Each build has its own temporary
home and database. The routing benchmark also creates a Git repository and 64 extra
history rows copied from one of its mock runs. Timing depends on the host and
background load. These numbers measure local scheduling and process overhead. They
cannot predict provider latency, answer quality or token savings.

## Additional checks

- Eight local adapters advertised 128 candidates in a workspace with 100 skills. Live
  and offline previews selected the same model and exact reasoning setting for a Japanese
  review request. Disabling its agent left 112 candidates with the review restrictions
  intact. Re-enabling it restored the preferred route. One adapter received a prompt.
- Four rounds of concurrent CLI edits changed five profiles and six model notes each.
  All 44 edits survived. The examples in the [profile guide](execution-profiles.md)
  produced the expected review and implementation plans.
- A timed-out before hook and its subprocess both stopped. Two hooks whose combined
  UTF-8 output exceeded the budget stopped dispatch before any prompt.
- The desktop editor and offline CLI integration were exercised with fixture data.
- Four simultaneous CLI processes shared one successful quota check. A pinned run
  skipped unrelated readers. A slow reader left other slots free for new checks.
  Tests also covered missing readings and manual refresh during a cooldown. Both an
  interrupt and a timeout stopped the probe and its subprocess and released the lock.
- Six simultaneous previews shared seven readers across six workspaces. Each reader
  ran once per trial, including trials with empty and failed responses. The routine
  implementation request kept seven routes. The service-wide refactor kept fourteen.
- The reset and handoff checks passed with the host set to UTC, Asia/Tokyo,
  America/Los_Angeles, Europe/Berlin and Asia/Kathmandu.

## Live ACP checks

Each adapter had a separate temporary workspace, configuration and database. A guard
allowed one `session/prompt` per adapter. The request used synthetic text, three distinct
markers, a local MCP server with an empty tools list and no external tool calls. Both
adapters completed discovery and the MCP initialization and listing exchange.

| Adapter | Observed result |
|---|---|
| Codex ACP 1.10.0 | The selected model, read-only mode and low reasoning were sent. The reply matched the three markers from the system instructions, before hook and skill entry. The after hook received `completed`. |
| Claude Agent ACP 0.77.0 | The session carried the native system instruction and the prompt carried the hook and skill markers. The provider returned a weekly quota limit. No model answer or automatic live handoff was verified. |

Claude streamed a quota notice and wrapped the same notice in `-32603`. The first check
showed Orochi classified it as `other`. Subsequent tests replayed that format with
synthetic dates, including a reply-only variant. The after hook received `rate_limit`.
One backup handled the request without a second prompt to the limited account. The CLI
skipped that account until the reported reset. The native quota panel and the ACP reader
share [date and time zone cases](../tests/fixtures/quota_resets.json).

The checks used existing sign-ins. They do not test a fresh OAuth login, remote MCP
tools, provider answer quality or live failover between the services.

## Agent handoff and sign-in

The [handoff tests](../tests/cli_e2e/handoff.rs) use local ACP fixtures. They exercise
session load, a partial response, a writer that loses its connection, instructions accepted
mid-turn, timeouts, overload, quota exhaustion and a replacement that also fails. The
replacement receives the public work and relevant history once. Refusal, cancellation and
permission denial stop the work. Authentication failures request sign-in on the affected
account. An unavailable authentication service can still trigger a handoff.

The [recovery guide](agent-recovery.md) describes the decisions users see. The
2026-12-21 follow-up used local programs and synthetic accounts for these checks.

| Situation | Observed behavior |
|---|---|
| The last slot is consumed while the router considers a request | With an execution budget of one, the sole routing vote was followed by one dispatch to a model with room. |
| Two agents fail in succession | The next agent received both public drafts and the counts of successful, failed and uncertain tool calls. Private tool arguments, IDs and thoughts were excluded from the summary. |
| An unrelated steering request returns 401 during a disconnect | The failed prompt retained its own cause and handed off. The separate RPC did not force login for the prompt. |
| The next agent needs sign-in or lacks a required MCP server | The blocked route received no prompt. A pending login was reported when the available replacement required it. |
| The user's next action follows an interruption | A follow-up alone left the interrupted run unlabelled. An explicit `/reroute` recorded the user's decision. |
| A bridge wraps a refusal, cancellation or per-turn stop | No agent tried to complete the stopped request. Both ACP gateway paths preserved the reason and left no auto-resume after the final reply. |
| A service is down and no replacement can work | Persistent mode stopped without starting a new round. A working persistent task still continued to completion. |
| Several quota windows overlap | The calculation used the last deadline for a model and the first viable route. Uninstalled presets, disabled agents, advisers and superseded versions did not hide a valid wait. |
| A team exhausts quota during implementation | The saved phase, public progress and accepted instructions survived the wait. The completed design was not run twice. |
| A read-only routine resumes under a more permissive default | The same turn retained read-only seats before and after a host restart. The fixture could not create its proposed file. Legacy data had to match the original request. |
| A schedule fires during a wait | A pending firing stayed out of the failure streak. Pausing or removing another schedule in that conversation left the first wait intact. Three actual failures still paused a routine. |
| A wait is cancelled | Terminal Esc, a new conversation and desktop cancellation dropped the pending request. A stale cancellation could not stop a later request sharing the same reset time. |

The desktop preview at 860 × 520 showed a Japanese waiting status, a reset-time
tooltip and a cancellation button. A pending conversation appeared outside **Done**.
After Esc in an empty composer the label changed to **中断** and the button disappeared.
The preview used a local Tauri substitute. The [desktop store tests](../desktop/src-tauri/tests/views.rs)
and a separate CLI host test exercised the SQLite state transitions.

In another test the packaged CLI held a request and its host was killed. The CLI
cancelled the request with the host offline. After a restart and the quota reset,
the cancelled turn stayed interrupted. The next request completed once and the
store contained no pending holds or stop commands.

The tool tests verify what the receiving model is told. They cannot verify whether an
external service committed a payment, message or deployment, or guarantee its
deduplication behavior.

The [sign-in tests](../tests/cli_e2e/login.rs) cover the foreground terminal, the chat
composer, profile grouping, cancellation, queued sign-ins, terminal and agent-managed ACP
methods, and both gateway modes. Local fixtures for Grok Build and Cursor record the native
ACP arguments, `initialize`, selection of the advertised existing credential and the order
of new and resumed sessions. An unauthorized request during `agents check` also appears in
`orochi login --list`. Login never sends `session/prompt`.

- An ACP program advertising `auth/status` can report that another window already
  signed in. The pending batch then skips its OAuth flow. An explicit name still
  requests renewal. Tests cover an unknown state, a missing or malformed capability,
  and both sign-in methods returning success while the agent still requires login.
  The terminal output contained none of the fixture's account details.
- A clean temporary home contained stand-ins for every known program. The offline scan
  detected 40 optional commands, three bundled harnesses and the [37 local registry
  definitions](../harnesses/acp-commands.json). All started disabled. The packaged CLI
  resolved 35 native sign-in commands. A pseudo-terminal verified the executable and
  argument list of each command, including a fast-agent provider choice. The Grok and
  Cursor aliases started two programs in total.
- In a second check of the packaged CLI, both Grok and Cursor fixtures initially
  rejected their stored credentials. One `login` command opened both native programs
  in the same pseudo-terminal. A second `login` opened neither. On the next user
  instruction, Grok wrote a partial file and returned status 529. Cursor received the
  original instruction, progress marker and workspace changes. Both routes used the
  same MCP allowlist and their own profile hooks. The fixture recorded one prompt per
  agent and four hook calls. No private diagnostic or thought appeared in Cursor's
  input. A separate ACP status fixture left no account details in the data directory.
- The Japanese desktop preview used a local substitute for Tauri calls. At 860 × 520
  the installed CLI list, checkboxes, sign-in buttons and connection errors were visible
  and interactive. The composer notice and batch action were also checked at 1040 × 680.
  Desktop Rust tests cover loading the changed roster, safely quoting the command that
  opens in Terminal, and reading pending requests from another process.
- A separate macOS check took the desktop's actual sign-in command through an
  AppleScript string and zsh in a pseudo-terminal. The bundled CLI opened the two
  fixtures once each, even with aliases and paths containing Japanese characters,
  spaces, quotes and shell punctuation. The check rejected four invalid selections.
  It sent no Apple events to Terminal and did not test the OS automation permission.
- The Apple Silicon app was packaged locally. The bundled CLI matched the tested
  release executable byte for byte. The local ad hoc signature passed
  `codesign --verify --deep --strict`. Distribution signing, notarization and replacing
  an installed app were outside this check.
- The standalone terminal launcher passed Rust type checks for Linux x86-64 and
  Windows x86-64 MSVC. Tests on the Mac exercised the Linux launcher arguments,
  including paths with quotes, spaces and shell punctuation. The complete application
  and the OS terminal windows were not run on Linux or Windows.

The [command guide](agent-sign-in.md) lists sources and account boundaries. No real
Grok or Cursor CLI was installed on the test machine. These checks did not authorize a
provider account, test a real OAuth callback or use model capacity.

## Regression suite

| Suite | Passed | Skipped |
|---|---:|---:|
| Main Rust workspace | 808 | 13 |
| Desktop Rust tests | 120 | 0 |
| Desktop JavaScript tests | 288 | 1 |

The main workspace passed 807 tests in the first group and the terminal wrapper
separately. All 56 terminal cases passed in 430.3 seconds. The desktop Rust suite
includes the JavaScript wrapper. The counts overlap. Skips cover live agents and
decision models, Chrome, Servo and a simulator connected to a phone.

During a parallel build Tauri copied the previous release CLI over the debug command
under test in a shared Cargo target directory. Two tests for the new `auth/status`
exchange failed on that older executable. Rebuilding the debug CLI and comparing it
with Cargo's test binary before and after the rerun resolved both failures. Use separate
target directories when packaging and testing different builds concurrently.

One parallel run caught the resident fixture reading an empty answer between file
creation and the JSON write. The fixture now publishes a complete answer by rename.
The rerun passed that case and the terminal question case that reads the same kind of
answer. Two terminal checks now wait for the recorded turn to complete and stop the
host. A separate case verifies that a request held past the idle deadline keeps its
host alive until the limit lifts and that the host exits when idle.

The recovery changes exposed two cases during testing. An interruption could lose the
link to the last run before an explicit `/reroute`. A plain follow-up now leaves
the record untouched, while `/reroute` still marks the interrupted run. The test
for pausing a failing routine had used quota exhaustion to simulate a permanent
failure. It now uses an invalid request and tests pending quota waits separately.

Formatting and Clippy with warnings denied passed for the CLI and desktop workspaces.
The Intel Mac target also passed
`cargo check --locked --target x86_64-apple-darwin --all-targets` for the main
workspace. Runtime tests ran on Apple Silicon.
