# Harness management

Orochi does not run an agent loop of its own. The loop — calling the model, running its tools,
keeping its context — belongs to the coding CLIs it drives: Claude Code, Codex, Antigravity,
OpenCode, Grok Build, Cursor and anything else that speaks the [Agent Client Protocol](https://agentclientprotocol.com).
Orochi is the layer above them: which harness takes a request, on which model and at what effort,
who works beside it, what is remembered, what is merged, and what the work cost.

This page covers the part of that layer that is about the harnesses themselves: describing one,
asking one what it supports, adding one, and presenting all of them to an editor as a single agent.
For per-task model selection, reasoning, instructions, tools and hooks, see
[Execution profiles](execution-profiles.md).

Two things are deliberately **not** done:

- Orochi has no model loop and no model API client for coding work.
- A harness that does not speak ACP is not integrated one by one. It needs an ACP adapter in
  front of it; Orochi speaks ACP and nothing else to an agent.

## A harness is a file

A TOML file describes each harness. [Agent sign-in](agent-sign-in.md) also covers native login commands for registry agents and ACP authentication.

Look for the descriptor under
`harnesses/<id>.toml` in the source tree for the bundled ones, `<data>/harnesses/<id>.toml` for
the ones added on a machine. An installed file replaces the bundled one of the same id, so a
correction does not need a release. `orochi agents show <id>` prints the one in use.

| Section | What it says | Read by |
|---|---|---|
| `id`, `name`, `provider`, `command`, `args`, `env`, `aliases` | what the harness is and how its ACP server is started | discovery, the default agent list |
| `preset` | it is in the default agent list | `Config::default` |
| `off` | listed, but not routed to until the person turns it on | `Config::default` |
| `detected` | written by `agents detect` for a command found here, and removed by it when the command is gone | `agents detect` |
| `web`, `browser`, `image` | what it can do that ACP has no field for | the scorer's capability gate |
| `[native]` | the vendor's CLI and the variable its bridge finds it by | discovery |
| `[adapter]` | the ACP bridge Orochi installs: an npm package at one version, a PyPI package at one version, or one archive per platform with its SHA-256 | discovery |
| `[lean]` | how the harness is asked a bare question without its coding prompt | classifier, advisers, roster |
| `[prompt_meta]` | how to append `{instruction}` to the adapter's system prompt | execution sessions on new and load |
| `[errors]` | its wording for a spent account; whether a failure is about one model | error classification, cooldowns |
| `[usage]` | whether a token figure covers the turn or one model request | `orochi runs`, the conformance check |
| `[subagents]` | where in `_meta` an agent it runs inside a tool call names its parent | the live task tree |
| `[quota]` | which read-only probe reads what the account has left | quota refresh |
| `[signin]` | `login` names the native CLI and fixed arguments. `acp` lists advertised methods that can reuse an existing sign-in without interaction. The remaining fields describe account variables and files, including `carried` (support files), `providers` (a provider config file) and `sandbox_dir` (the folder in the sandbox credential store). | local sign-in, ACP initialization, setup, sandbox mounts |
| `unattended_mode` | the session mode that runs without asking, taken where the person allowed everything | the scheduler |
| `reads` | repository files it reads as its own configuration | the context cache key |
| `skills` | its skill folder under the home directory | the skills note |
| `color` | its provider's colour in the console | the console |
| `[install]` | how `orochi setup` puts its CLI in | setup |
| `sources` | where each line was read | people |

An `[[agents]]` entry finds its descriptor by one rule: the harness it names (`harness = "codex"`),
else the file name of its command (the harness's command, its native CLI or an alias), else its
own id where the provider is the same, else a harness whose id is a whole word of the entry's id
under the same provider (`work-codex` is a Codex; `codexer` is not). An entry that matches nothing is still a working agent —
ACP is enough to route to it — and the check below says what is unknown about it.

A descriptor is refused when it could run or carry something it does not say: a command with a
path in it, a package name that is not one, a version that is not a version, an archive over
plain http or without a checksum, a sign-in file outside the home directory.

## Asking a harness what it supports

A scheduled run probes the models on its roster and keeps the names of the others for the
roster editor. Explicit discovery visits the full list. For up to a day Orochi can reuse
the selectors when the launch, ACP identity, advertised models and current selectors agree.
A failed model probe shortens that window to five minutes. Expanding the roster to include
an unprobed model triggers discovery again. Opening a session for the selected tools can reuse
the probes made earlier in that run. Orochi checks the settings on the live execution session.

`orochi --dry-run --offline "Review the API"` can inspect an older snapshot. It prints the
age of the data and starts no agents. See [the limits of a preview](execution-profiles.md#preview-a-route).

```sh
orochi agents check                 # enabled, installed agents only
orochi agents check muse-code       # also works for a detected CLI before enabling it
orochi agents check codex --prompt  # also one short turn, a cancelled turn and a reload
orochi --json agents check
```

An explicit check of a disabled, detected CLI can start that program without enabling
it or installing anything. Bulk checks skip disabled agents. A check with `--prompt`
requires an enabled agent and can use model quota.

Without `--prompt` the check starts the agent, opens a session in an empty temporary folder and
reads what it advertises: `session/load`, the model selector and its models, the effort words and
where they sit on Orochi's ladder, a level that keeps working, session modes, images and embedded
context in a prompt, MCP over http and sse. It then says, line by line, what Orochi does about
each answer — `ok`, a `note`, or a `gap`:

```text
codex — Codex 1.10.0
  opened a session in 3950 ms; described by harnesses/codex.toml
  ok   loads its own sessions: a conversation continues in the session it began in
  ok   9 models to route between
  ok   an effort axis in words Orochi reads
  ok   `persistent` keeps working: the persistent level takes it
  ok   session modes: read-only, agent, agent-full-access
  ok   a bare question is asked in its own words
  gap  its token figure covers one model request: a turn's cost is a lower bound
```

The agent's process is started in that empty folder too, as every agent Orochi asks a question
of its own is (advisers, the classifier): one that keeps state wherever it is started —
measured: fast-agent leaves `.fast-agent/` — must not leave it in the folder Orochi was run from.

`--prompt` spends a little of the account: a one-word question (does it answer, how long, what
usage it reports and in how many updates), a long answer cancelled at its first text (does
`session/cancel` end the turn as `cancelled`), and the same session loaded by a fresh process.
Each report is kept as `<data>/harnesses/checked/<agent>.json`.

## Adding a harness from the ACP registry

```sh
orochi agents catalog [query]    # reviewed startup commands and sources, offline
orochi agents registry [query]   # live registry with install options for this machine
orochi agents add <id> [--provider NAME] [--no-install]
orochi agents remove <id>
```

`add` reads the entry from the [ACP registry](https://agentclientprotocol.com/get-started/registry),
prepares the adapter in Orochi's own cache, saves the descriptor, and runs the check.
An interrupted installation leaves the existing roster intact. A completed installation
that needs login stays available for sign-in. With `--no-install` or automatic additions
disabled, Orochi can save the descriptor without installing the agent. An existing
local registration with the same ID is protected. Use `orochi --json agents add <id>` to distinguish `ready`,
`needs_login`, `check_failed`, `configured` (installation skipped) and `manual`
(automatic additions disabled). A failed check or a pending login exits with status 1.

The available installation methods depend on the published distribution.

| The registry offers | Orochi |
|---|---|
| an archive for this platform **with** a SHA-256 | downloads it, checks the sum before unpacking |
| an npm package at an exact version | installs it with install scripts disabled |
| a Python package (`uvx`) at an exact version | installs it with `uv` from wheels only (`--only-binary :all:`, PyPI, no user configuration) into its own folder; macOS and Linux |
| no usable distribution with a valid checksum or exact package version | refuses and gives the reason |
| an agent Orochi already has built in | says which one |

Large downloads can resume on the next attempt if the server accepts byte ranges.
Orochi checks the full SHA-256, including previously saved bytes, before installation.
New harnesses default to their registry ID as provider. Known launchers retain their
reviewed provider, such as `meta` for Muse Code.

## Register a trusted local ACP command

An agent can be registered before it appears in either public list. Supply the actual
stdio launch command after `--`. The steps below assume a locally installed Docker
Agent and an existing team file.

```sh
orochi agents catalog docker
orochi agents register my-team --name "My team" -- docker agent serve acp "/absolute/path/my team.yaml"
orochi agents check my-team
orochi roster set my-team
```

Use a separate ID for each configuration of a shared executable. `--provider NAME` groups
cost and routing history and `--protocol v2` opts into the ACP v2 preview. Both options
go before `--`. The default protocol is v1. Use `acp_version = "v2"` on an `[[agents]]`
entry if managing it directly in TOML. See [protocol versions](acp-coverage.md#protocol-versions).

Orochi looks up the program once and records its absolute path. It starts the CLI with
separate arguments in an empty temporary directory, declines permission requests and
sends no prompt. The program still has its ordinary operating system permissions.
Keep credentials out of arguments. Use the program's own login or credential manager.
Replace setup placeholders and supply a trusted path before running a command.

Orochi saves the registration after `initialize` negotiates the requested protocol
and `session/new` returns a valid session or requests authentication. In the latter
case, sign in with `orochi login my-team` and run the check again. Registration works
with automatic discovery disabled. It leaves routing disabled until you enable the
agent. `orochi agents remove my-team` removes the local descriptor, its check and the
roster entry bound to it. The external executable and team file stay on disk.

## Agents already on the machine

```sh
orochi agents detect           # check installed commands against the ACP registry
orochi agents detect --offline # scan known commands without contacting the registry
orochi roster set <id>         # turn one on
```

An ACP agent that is already installed is listed without being asked for. Once a day (after a
run's discovery, and when the window opens) Orochi reads the ACP registry and looks on its search
path for the reviewed commands. For entries new to Orochi, it also looks for the archive
executable or a command named for the package. A match gets a descriptor that starts the
program where it is. Detection installs nothing. Optional bundled harnesses (Gemini CLI,
Grok Build, Cursor and Muse Code) can be discovered the same way.

**Find installed CLIs** on the desktop and `agents detect --offline` use the same local scan.
They check the bundled harnesses, [reviewed registry commands](../harnesses/acp-commands.json)
and [additional documented commands](../harnesses/acp-agents.json). The [coverage
notes](acp-coverage.md) list sources, exceptions and how to repeat the audit.
A version here identifies the registry entry. Detection never runs a program to
inspect its version or contact its provider. A local scan keeps the next registry update due.

If a CLI offers ACP directly as well as through a separate bridge, a descriptor can
specify `[native]` with `command` and `acp_args`. For example, the Antigravity preset
uses `agy acp` when `agy_acp_server.par` is absent. An explicit path or custom
arguments take precedence.

**Everything found this way starts off.** A program found by its name has not been chosen by
anyone, so it is in the agent list with `enabled = false` and is never started for work until it
is turned on (`orochi roster set <id>`, or its checkbox in the window). On by default are
Codex, Claude Code and Antigravity only; OpenCode is a bundled preset that is listed and off. An agent added on purpose
with `agents add` is on.

A found agent whose command is gone is taken off the list at the next look. One removed by hand
(`agents remove`, the window's Remove) is not put back. Nothing bundled, added or written by
hand is ever replaced or removed. `discovery.detect = false` turns the look off; with
`discovery.auto_add = false` nothing found would be listed, so nothing is looked for.

## Differences Orochi absorbs

| Difference | Where it is settled |
|---|---|
| Effort words differ per harness and per model | `effort::Ladder` places them on five rungs |
| A token figure covers the turn (Claude) or one request (Codex) | `[usage] covers`; `orochi runs` adds `usage_covers: "request"` and never scales the figure |
| Only some harnesses say which tool call an inner agent belongs to | `[subagents]` paths, read from every harness's own `_meta` namespace |
| `session/load` is optional | a conversation continues in its session where offered, else from a bounded transcript |
| Remote MCP transports are optional | the session's server list is settled from `mcpCapabilities` |
| Images and embedded files in a prompt are optional | an agent that takes neither is given a link |
| Only some harnesses take a message into a turn that is running | `_meta.steering.supported`; where absent the message waits, as below |

## Saying something to an agent that is working

A turn can run for hours. ACP has `session/prompt` and `session/cancel` and nothing for a turn
already under way, but the adapters share an extension: `_session/steering`, advertised on
`initialize` as `_meta.steering.supported`. The agent takes the message into the turn it is in,
at a point of its own choosing, and carries on. Direct corrections take priority over
ordinary mail. Only confirmed delivery updates the request used for later rounds.

An automatic assignment remains in channel and member history. Only its assignee
and named mentions receive it in their inboxes. Explicit broadcasts, direct messages
and mentions still reach their intended recipients. Each seat gets coordination
instructions for its role. Use `list_peers` for current routes and checkout paths.

| What is said | To an agent that steers | To one that does not |
|---|---|---|
| A message the person sends while the lead works (terminal, window, phone, `orochi threads send`) | handed to the running turn; it leaves the queue and is kept as the person's message in that turn | queued, and sent as the next turn when this one ends |
| A message from another agent, or a post that mentions the agent (`send_message`, `post`) | handed to the running turn within a few seconds; after a delivery the next is at least 20 seconds later, several messages at once; it is then read | waits until the agent calls `read_messages` |

Details that matter:

- Only words are handed over. A `/command` is Orochi's own, and a message with files attached is
  sent as a turn of its own.
- The request is sent with `idleBehavior: "promptRequired"`, so a turn that ended a moment before
  is never answered by starting a turn nobody is running: the message stays queued, or unread.
- Up, which takes queued messages back into the input, also takes back what has not been handed
  over yet. Esc still stops the turn.
- A helper and a seat beside the lead receive corrections through their own mailbox.
  Unconfirmed instructions stay queued. Lines already piped in before execution
  can still be offered to a steering adapter. Merely having them queued does not
  cancel a planned phase or handoff.
- `orochi agents check` reports it under `steering`.

The seat beside the lead honors the user's permission mode. For local Codex ACP
1.10.0 and for Claude's adapter, Orochi grants `allow_once` for the tools of its own
mailbox that only talk to the team, look at its work or note the agent's plan:
`list_peers`, `send_message`, `read_messages`, `set_status`, `post`, `read_channel`,
`read_thread`, `list_roles`, `list_work` and `set_plan`. The approval must match a
known call in the same active session by ID and by the adapter's own metadata
(`is_mcp_tool_call` for Codex, `claudeCode.toolName` for Claude). A title alone cannot
authorize a call. Mailbox tools that start, stop, merge, schedule or install something,
integration tools and third-party servers still follow the usual permission rules.

Explicit skill exclusions and MCP restrictions narrow automatic selection. If a
required server is excluded, the affected route is unavailable. Orochi's built-in
coordination mailbox remains separate from project server selection.

### Persistent requests

A new request in the same thread starts with fresh progress and plan state.
Continuations keep the current request, including trailing constraints and accepted
corrections. Orochi looks for plan progress and changes in file contents. Rewriting
identical contents or alternating between the same two states stops the loop after
two rounds without new progress. The bounded scan skips symlinks and samples large
files, so a change outside the samples can go undetected.

## When an agent stops on an error

An interrupted chat keeps one task, activity seat and workspace lock while the scheduler
looks for a replacement. Each attempt has a separate route, usage record and outcome.
The scheduler uses this turn's own failure, even when other seats finish concurrently.

1. **Authentication** pauses the selected agent's work and requests [sign-in](agent-sign-in.md).
   No cooldown is added. A failed background probe can request sign-in without blocking
   a healthy unrelated candidate. No login runs unattended.
2. **Cancellation, refusal, a permission denial or a turn limit** stops the work.
   A stop from `session/new` or `session/load` during parallel discovery also stops
   the request, even when another adapter is already ready. Orochi checks the
   structured error on the matching RPC even if its message is missing.
   A policy denial stops dispatch. A finished
   conversation reply with failing checks waits for review.
3. **Unavailable agent, broken stream, timeout, exhausted tokens, a usage limit or a
   configuration failure** triggers selection of a fresh eligible agent. The new route is
   scored with its own model, effort, mode, tools, skills and profile. Explicit one-shot
   pins, collaboration restrictions and capability gates still apply.
4. **No alternative** can leave a recoverable single route. A different model may still be
   usable after a model-scoped limit. A transient interruption can resume within
   `scheduler.max_attempts` and `scheduler.retry_wait_secs`. A chat can hand work to
   each available agent once even if same-route retries are disabled. A collaboration
   plan uses its explicit attempt budget and `fallback` setting.

The handoff includes relevant conversation history, the current request, acknowledged
mid-turn instructions, the latest public reply fragment, pre-existing changes, current
files, diff statistics and checks. Provider diagnostics, thoughts, authorization state
and session IDs stay out of the handoff. The new agent verifies the workspace, including
edits made before the previous agent stopped. Unacknowledged user updates stay queued.

An HTTP 504 returned by the bridge follows normal service failover. After a
writing lead goes quiet, Orochi stops its adapter before another writer
takes the same seat. It prefers a different eligible agent, then a fresh session
on a different model within the attempt budget and the user's selectors. A change
of effort or mode cannot qualify the timed-out model. Report and persistent wakes
for this request also exclude failed routes. If no replacement can finish, Orochi
keeps the work and reports for the user's next instruction and suppresses automatic
restarts. A separate request can still use a healthy route.

The replacement can correct a running direct report with `send_message` and
`steer=true`. The recorded assignment and active seats establish this relationship.
In `list_work`, the current request's finished direct workspaces include the report
and its review `workspace_id`, even if the worker finished before the handoff.
Review the changes against the latest instructions and pass the accepted names
and IDs to `finish_team`. Listing preserves the report. Receipt of the integration
result prevents a second wake for the same report.

The dry-run JSON `staffing` and the live lead brief use the same staffing
estimate. It weighs independent deliverables, related paths and work domains
against the cost of another session. The live brief also accounts for occupied
seats and account pressure. For a two-seat budget, independent implementation
can use the second seat for a writer instead of an automatic reading peer.
Read-only assignments and explicit requests for a reading peer still use
reading seats.

When an account has less than 15 percent left and its reset is at least a day
away or unknown, staffing stays at one unless another provider has a runnable
route with measured headroom. A second model or alias of the constrained
provider, a pending login, and unknown quota do not establish headroom.
The plan records the reason and the live limit.

With organization hiring enabled, broad work that exceeds the root lead's
direct-report limit can be divided among writing leads. The estimate gives the
total writers, direct writers and writing leads, and the size and depth of each
branch. `org.max_depth` counts levels below the root lead. Each writing lead
implements part of its assignment, uses `start_team` for disjoint outputs
within its scope, and integrates accepted results with `finish_team` before
reporting to its parent. Each parent forwards corrections to the direct reports
whose work is affected. A flat team remains appropriate when the work fits.

An implementation helper in an isolated Git worktree can also report incomplete
work on `end_turn`. Its final public reply must explicitly say that it could not
make the edits or end with `OROCHI_HANDOFF`, and Orochi must verify that the
worktree is unchanged. A question, a pending approval, sign-in or decision, and
a policy refusal take precedence over the marker. Skipped tests alone do not qualify.

Orochi keeps the assignment, seat and worktree and tries one eligible replacement,
preferring another agent and then a different model. Changing effort alone does
not qualify. Pins, permissions, usage limits, cancellation and the attempt budget
still apply. If there is no replacement or the replacement also leaves the work
incomplete, the lead receives the report and the worktree is preserved. This
outcome does not count as a service outage or a negative routing example.

For an account limit, Orochi uses a future reset timestamp, then a positive retry interval,
then a reset in the provider's error or in the failed turn's streamed notice. Claude can give
a day, a clock and an IANA time zone. Codex can give a local date and clock. If the time
cannot be read reliably, the usual backoff applies. An overlapping run cannot shorten an
active cooldown. A normal answer can discuss usage limits without triggering this behavior.

The [connection checks](routing-validation-20261220.md#live-acp-checks) captured a real
Claude weekly limit. Automated tests replay the message format and check the handoff,
after hook, persisted cooldown and return to eligibility without spending provider quota.

## One agent to an editor: `orochi serve`

`orochi serve` is an ACP agent on stdio. To the client it is one agent; each prompt is routed to
a harness by the same scheduler as every other run.

- **Advertised:** `loadSession` (where the conversation store is on), `promptCapabilities.image`
  and `embeddedContext`.
- **Sign-in** uses [the same local coordinator](agent-sign-in.md) in both gateway modes.
  When a turn requires authentication, the editor receives ACP error `-32000`.
  Clients advertising `auth.terminal` can open `orochi serve --login` in a terminal.
  The gateway never takes a password or an OAuth callback from the editor.
- **What the client sees of the harness:** its tool calls (title, kind, status, locations, diffs,
  output), its plan and its thinking, as the session updates they arrived as; which agent and
  model took the prompt arrives as a thought.
- **`session/load`:** a gateway session is a thread in `activity.sqlite3`, so another `orochi serve`
  process can load it; the conversation is replayed to the client and continues in that thread.
  Which thread a session is lives in `<data>/gateway/sessions.json` — ids and the folder only.
- **Selectors:** two config options. `harness`: `auto` (the scheduler's choice per prompt) or one
  configured agent, which is what `--agent` is on the command line. `level`: `light`, `standard`,
  `thorough` or `persistent`, offered where the conversation store is on.

### The level and the team over ACP

A gateway session starts at `light`: one agent, one scheduler turn, as before. Past it the prompt
is not run by the gateway at all. It is queued as a turn of the session's thread and **the
console runs it** — the same `orochi host --thread <id>` the desktop window uses — so phases,
the seat beside the lead, helpers, merges and the persistent wake loop are the console's own and
cannot drift from it. The gateway is then a client of the conversation store
(`src/gateway/hosted.rs`):

| In the store | To the editor |
|---|---|
| the lead's reply | message chunks |
| another seat's reply, a route | thoughts, prefixed with the seat's role |
| tool calls, their diffs and output | `tool_call` / `tool_call_update` |
| a seat's plan, the lead's managed plan | `plan` |
| a permission question, an apply question | `session/request_permission`; the answer is written back |
| `session/cancel` | a `stop` control; the prompt ends `cancelled` |

The prompt stays open until the thread has no queued or running turn, no open question and no
helper at work, so one persistent prompt covers every round the lead is woken for. MCP servers
the editor passed on `session/new` are kept in `<data>/gateway/mcp/<thread>.json` (0600) for the
host to add to every agent it starts, and removed when the gateway ends, which also stops the
hosts it started.

## In the window

**Settings → Agents and models** lists harnesses, their agents and the last check.
**Check** sends no prompt. **Add from the ACP registry…** also searches documented
commands outside the registry and works offline with the bundled catalog. **Configure…**
opens a setup form, with one argument per line. Use **Add local ACP agent…** for
an unlisted CLI. Review the executable and arguments before choosing **Check and register**.

## Status

**Implemented and tested** against the ACP fixture (`tests/harness.rs`, through the real binary
and the library): descriptors and their lookup, refusals, the registry mapping, `agents check`
with and without `--prompt`, `agents add`/`remove` against a local registry including a tampered
archive and a Python package installed by a fake `uv`, the gateway's forwarding, images,
`session/load` and the selectors, and a hosted gateway session at `thorough` (phases and the
second seat), with the editor's MCP servers, with a permission question allowed, denied and a
cancel, and at `persistent` (one prompt across the wake rounds). The window's screen is covered
by `desktop/tests/ui.test.mjs`.

**Run against real agents on one Mac (2026-12-17), without `--prompt`:** Claude Agent 0.77.0
(14 models, load, modes, lean, usage per turn), Codex 1.10.0 (9 models, a `persistent` level,
usage per request), OpenCode 2.0.30 (14 models; no lean wording, usage coverage unknown, no quota
probe). Antigravity could not be asked: it answered `authentication`. `orochi agents registry`
was read from the real registry.

**Added from the real registry into a scratch data folder (2026-12-17):** `pi-acp` (npm, 7 MB;
installed, then could not be asked because its own CLI `pi` is not on this Mac), `goose` (archive
with checksum, 176 MB; installed, and answered `Internal error` when asked to open a session with
no provider configured) and `fast-agent` (a Python package through `uv`, 239 MB; installed and
checked — it loads sessions, offers no model selector and no effort axis). The two large ones
first failed at the 120 s limit meant for a bridge, which is why an agent that is its own
download now gets 15 minutes.

**Detection on this Mac (2026-12-17), real registry, scratch data folder:** nothing found — none
of the registry's other agents is installed here, so a real agent found this way has not been
seen; the fixture test finds one, lists it off, turns it on and opens a session on it.

**Steering (2026-12-18).** Read in the installed adapters' source: `claude-agent-acp` 0.77.0 and
`codex-acp` 1.10.0 both implement `_session/steering` and advertise it; `orochi agents check`
without `--prompt` reports it for both real agents and reports its absence for OpenCode 2.0.30.
Tested against the fixture through the real binary (`tests/mailbox.rs`): a message typed during a
turn, a message a client queues during a turn under `orochi host`, mail for a working agent, and
an agent that does not steer.

**Measured on real agents (2026-12-18), scratch data folder, one Mac:** while Claude (`haiku`) and
then Codex (`gpt-6-luna`) were each writing a 500-word answer, a second message typed into the
console ("end your whole reply with the exact word BANANA") was handed to the running turn — one
`session/prompt`, one turn in the store holding both messages — and both replies ended with the
word. A note left with `orochi peers --say … --to` for a Codex session that was writing reached
its running turn the same way (the reply ended with the word asked for). The first try of that
one missed: mail was then looked for only every 20 seconds and the turn ended first, which is why
it is now looked for every 3. **Not run:** steering during a tool call or an open permission
question, a turn of hours, the `persistent` level, Antigravity, and the window or a phone as the
sender (the fixture test covers the row a client writes).

**Not run:** `agents check --prompt` against a real account; a turn on any of the three agents
above; `orochi serve` with a real editor after these changes; the window's screen in the real
window (its UI test passes); anything on Linux or Windows.

**Still named in code, on purpose:** parsers of one vendor's format are that vendor's — the
Claude Code plugin shape (`plugins.rs`), each quota probe's output, Claude Code's approval wording
for repository MCP servers. The sandbox image creates a credential store per CLI it carries
(`sandbox/host.sh`); a test holds that list equal to the descriptors that ask for one.

**Not built:**

- A harness added on a machine is not put into the sandbox image, so it runs on the host only.
- Python packages on Windows (the launcher is a shell script).
- A helper's own text is not streamed to the editor as a message; it reaches the lead, whose
  reply is.
