# Harness management

Orochi does not run an agent loop of its own. The loop — calling the model, running its tools,
keeping its context — belongs to the coding CLIs it drives: Claude Code, Codex, Antigravity,
OpenCode and anything else that speaks the [Agent Client Protocol](https://agentclientprotocol.com).
Orochi is the layer above them: which harness takes a request, on which model and at what effort,
who works beside it, what is remembered, what is merged, and what the work cost.

This page covers the part of that layer that is about the harnesses themselves: describing one,
asking one what it supports, adding one, and presenting all of them to an editor as a single agent.

Two things are deliberately **not** done:

- Orochi has no model loop and no model API client for coding work.
- A harness that does not speak ACP is not integrated one by one. It needs an ACP adapter in
  front of it; Orochi speaks ACP and nothing else to an agent.

## A harness is a file

Everything Orochi knows about one harness that the protocol does not say is in one TOML file:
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
| `[errors]` | its wording for a spent account; whether a failure is about one model | error classification, cooldowns |
| `[usage]` | whether a token figure covers the turn or one model request | `orochi runs`, the conformance check |
| `[subagents]` | where in `_meta` an agent it runs inside a tool call names its parent | the live task tree |
| `[quota]` | which read-only probe reads what the account has left | quota refresh |
| `[signin]` | the files and variables its sign-in lives in, how to sign in; `carried` (files taken into a sandbox that are not a sign-in), `providers` (a config file whose providers count as one), `sandbox_dir` (its folder in the sandbox image's credential store), `[signin.token]` (a command that prints a long-lived token for sandboxes) | setup, sandbox sign-in, sandbox mounts |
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

```sh
orochi agents check                 # every configured agent; sends no prompt
orochi agents check codex --prompt  # also one short turn, a cancelled turn and a reload
orochi --json agents check
```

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
orochi agents registry [query]   # what the registry lists, and how each would be put in
orochi agents add <id> [--provider NAME] [--no-install]
orochi agents remove <id>
```

`add` reads the entry from the [ACP registry](https://agentclientprotocol.com/registry), writes a
descriptor, installs the adapter into Orochi's own cache, and runs the check. The agent is then
in the default list like a bundled one; no configuration is written.

Only what is pinned and can be verified is installed:

| The registry offers | Orochi |
|---|---|
| an archive for this platform **with** a SHA-256 | downloads it, checks the sum before unpacking |
| an npm package at an exact version | installs it with install scripts disabled |
| a Python package (`uvx`) at an exact version | installs it with `uv` from wheels only (`--only-binary :all:`, PyPI, no user configuration) into its own folder; macOS and Linux |
| an archive without a checksum, or a Python package with no exact version | refuses, names the reason and the project's page |
| an agent Orochi already has built in | says which one |

The provider defaults to the registry id, so a new harness gets its own learning strata and
generic policy priors rather than borrowing another vendor's.

## Agents already on the machine

```sh
orochi agents detect     # look now; also done once a day on its own
orochi roster set <id>   # turn one on
```

An ACP agent that is already installed is listed without being asked for. Once a day (after a
run's discovery, and when the window opens) Orochi reads the ACP registry and looks on its search
path for each entry's command — the executable its archive holds, else the command named after
its npm or Python package. One that is there gets a descriptor that starts it where it is, with
the registry's own arguments; nothing is installed. A harness Orochi describes but does not list
by default (Gemini CLI) is listed the same way.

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
at a point of its own choosing, and carries on. Orochi hands the message over and decides nothing
else — there is no "urgent" mark, no approval and no extra seat watching the work.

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
- A helper and a seat beside the lead are reached the same way through their mail; a sandboxed
  agent has no mailbox and is not.
- `orochi agents check` reports it under `steering`.

## When an agent stops on an error

An API error, a dropped stream or a crashed CLI ends a turn with an error rather than an answer.
What Orochi does, in order:

1. **Another candidate at once**, where the route is free to change (a first turn, a one-shot
   run): the next model or agent that passed every gate takes the task.
2. **The same agent again, after a wait**, where there is no other candidate (a conversation
   keeps its agent and model): `scheduler.retry_wait_secs` × the attempts made (5 s, then 10 s),
   up to `scheduler.max_attempts` (3). Where the agent loads sessions the retry runs in the
   session that broke off and is told to carry on from where it stopped; otherwise it gets the
   task again with a note that an attempt failed.
3. **Another agent**, in a console conversation whose agent still failed: the model that broke is
   left out of routing for ten minutes and the request goes on with whoever is picked next, from
   the conversation's transcript — the same path an account that ran out takes.

A usage limit, a rejected sign-in and an unreachable provider cool the account down and skip
step 2. A turn the agent *finished* is never retried in a conversation, whatever its checks said.

Tested against the fixture (`tests/mailbox.rs`). Not measured against a real provider error:
none could be produced on demand.

## One agent to an editor: `orochi serve`

`orochi serve` is an ACP agent on stdio. To the client it is one agent; each prompt is routed to
a harness by the same scheduler as every other run.

- **Advertised:** `loadSession` (where the conversation store is on), `promptCapabilities.image`
  and `embeddedContext`.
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

Settings → Agents and models lists every harness under the roster: the agents it describes, what
each answered when last checked, a **Check** per agent (no prompt, so nothing is spent), and
**Add from the ACP registry…**, which lists the registry and offers Add only for what Orochi
would install. Checking, the registry and adding run the CLI's own commands.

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
