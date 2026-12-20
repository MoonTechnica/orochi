# Execution profiles

An execution profile tells Orochi how to handle a particular kind of work on a particular
agent or model. The coding CLI still runs its own model and tools. Orochi chooses the route,
configures the ACP session, supplies instructions and runs any local hooks you selected.

## Start with a small profile

Open **Settings → Execution profiles** or add the following tables to the end of the user
configuration printed by `orochi config path`. A fresh installation has no profiles. Adjust
the agent IDs and skill names to match `orochi roster show` and `orochi extensions`.

```toml
[[profiles]]
name = "review"
tasks = ["review"]
effort = "complex"
skills = ["review*", "testing"]
mcp = []
system_prompt = """
Report defects in order of severity. Give a file and line for each one.
State which checks you ran and which checks remain.
"""

[[profiles]]
name = "prefer-reviewer"
agents = ["claude"]
tasks = ["review"]
prefer = true

[[profiles]]
name = "short-docs"
tasks = ["documentation"]
complexities = ["simple", "normal"]
effort = "simple"
skills = ["docs*"]
```

The first profile applies to any review, including a fallback. The second prefers Claude for
reviews when eligible. If another agent takes the work it gets the same review instructions
and restrictions. The third changes effort only for the two smaller classes of documentation.

```sh
orochi roster show --json
orochi profiles
orochi profiles disable prefer-reviewer
orochi profiles enable prefer-reviewer
orochi profiles --json
orochi extensions --json
orochi extensions disable skill:orochi/testing
orochi extensions enable skill:orochi/testing
```

Use the complete ID from the listing for a skill or plugin. These commands read local files
without starting an agent. Listings omit hook commands and arguments, instruction text and
skill bodies. Like the other configuration editors, a save validates and rewrites the TOML,
so comments and hand formatting can be lost. The desktop editor refuses stale changes if
another window or the CLI has edited the profiles. A running conversation reads roster,
profile and tool changes on its next turn. Disabling its current agent makes Orochi choose
again. Work already in progress keeps its settings.

## Preview a route

```sh
orochi --dry-run --offline "Review the API"
orochi --dry-run --offline --json --agent claude "Review the API"
orochi --dry-run --offline --preview-read-only "Review the API"
```

The desktop preview uses the same command. Choose a folder, optionally select an agent and
model, and enter a task. Selecting a model shows its saved reasoning values and session modes.
Leave both automatic to test your routing rules, or compare explicit values like
`--reasoning high` and `--mode plan`. For a read-only seat Orochi chooses its own read-only mode when
available. The preview concerns a single seat. It does not run the team's planning stages.

| Command | What happens |
|---|---|
| `orochi agents --discover` | Starts configured ACP adapters and inspects all advertised models. Use this to refresh saved capabilities. |
| `orochi --dry-run "…"` | Uses live ACP discovery and can refresh quota or consult your configured decision model. It sends no execution prompt and runs no profile hook. |
| `orochi --dry-run --offline "…"` | Uses saved model capabilities, local task profiling, local history and saved quota. No agent, decision model, account refresh or hook starts. |

Offline preview reports the time of the selected snapshot. It can use stale data. It skips
agents without compatible saved capabilities and fails if none are usable. Changing a launch
command, widening a roster or switching between host and sandbox can require a refresh. A
live run can choose differently as account availability, classification and advisory input
change. A preview cannot verify a login, test remote connectivity or prove a hook will succeed.

Both previews use the same rule for potential prompt cache reuse. The agent, model, reasoning,
mode, seat type, project instructions, matching system instructions, skill filters, selected
MCP definitions and before-hook settings must be compatible with a recent successful or
partially successful session. A changed rule for an unrelated task leaves this estimate
alone. A provider can still miss its cache, for example when a hook returns new text.
This estimate affects ranking only. Older saved sessions can still be resumed.

With `--json`, check `descriptor` for the local task classification, `candidates` for ranked
choices and explanations, and `execution` for the first choice's settings. `profile_blocks`
explains unmet MCP or reasoning requirements. `discovery_failures` lists missing agents. The preview omits
instruction text, hook command lines and MCP credentials. Task metadata can contain filenames.

## Match and combine profiles

Orochi evaluates enabled profiles in file order for each candidate and each attempt. Within
one filter any entry can match. Different filters must all match. An empty selector matches
everything. Names support case-insensitive whole IDs and `*` globs.

| Setting | Meaning |
|---|---|
| `name`, `disabled` | A distinct profile name up to 128 bytes. Set `disabled = true` to keep it inactive. |
| `agents`, `models` | Agent and model IDs such as `["codex", "work-*"]` and `["gpt-*"]`. |
| `tasks`, `languages` | Match `descriptor.task_type` and `descriptor.language`. Examples include `review`, `implementation`, `bug_fix` and `rust`. |
| `complexities` | Any of `simple`, `normal`, `complex`, `extreme`. |
| `read_only` | Match seats Orochi marked read-only with `true`, other seats with `false`, or omit to cover both. This selects a seat and grants no permissions. |
| `prefer` | Move eligible matches into the preferred group. Quota, capability, policy and success gates still apply. Use the roster to restrict models. |
| `effort` | Map one of the four complexity levels to the reasoning values the selected model offers. |
| `reasoning` | Require a specific value from the model's ACP `thought_level` options. Models without that option are ineligible. |
| `skills`, `mcp` | Omit to inherit, use `[]` to offer none, or name allowed skills and servers. A tool must pass **every** matching list. |
| `require_mcp` | Exact server names. All must be available to that route, allowed by the matching lists and usable with the adapter's transports and sandbox placement. |
| `system_prompt` | Append matching instructions in order, up to 32,768 characters across the configuration. |
| `hooks` | Run trusted local commands in profile order for each event. The whole configuration may contain up to 32 hooks. |

### Reasoning by model

`orochi roster show` lists reasoning values and modes from the last probe of each model.
For example, a roster entry might show `high, xhigh`. Use `reasoning = "xhigh"` in a profile
limited to that model to require exactly that value. Prefer `effort = "extreme"` to ask
for the appropriate high setting across models with different vocabularies.

Set at most one of `effort` and `reasoning` per profile. The last matching profile that sets
either wins. It also takes precedence over the previous session's default when resuming a
task. An explicit `--reasoning` overrides the profile. The persistent level takes precedence
where the model offers it and policy allows it. Opt into persistence with `--level persistent`.
Profile rules cannot enable it.

### Required servers

For example, to require a particular server on **every** investigation route, add a profile
matching the task alone. Adding an agent filter would leave other agents eligible without it.

```toml
[[profiles]]
name = "reference"
tasks = ["investigation"]
mcp = ["docs", "search-*"]
require_mcp = ["docs"]
```

### Tool and instruction boundaries

- Skill filters accept a name or full ID. Orochi offers enabled skills and plugin commands
  as a list of files. If the list exceeds `extensions.note_chars`, explicit `$skill` and
  `/plugin:command` names come first, then names and words related to the task. A resumed
  session gets only explicitly requested entries. Set the budget to zero to omit the list.
- MCP filters cover external servers from the user configuration, plugins, the repository
  and an upstream ACP client. Existing repository trust and approval settings still apply.
  A required server check verifies local availability and transport support. The remote
  service can still require sign-in or be down.
- Project and plugin manifests must be regular files of at most 8 MiB. If the saved
  project approval file cannot be read, Orochi omits repository MCP servers and preserves
  the file. Configured and installed plugin servers remain available.
- Filters govern what Orochi supplies this time. The CLI may discover tools itself, recall
  earlier context or read files it has access to. These lists cannot replace a permissions
  policy or sandbox. Orochi's internal coordination and runtime tools are separate.
- In an agent sandbox Orochi omits host skill paths and host stdio servers. Host hooks are
  unavailable there. A before hook blocks dispatch and an after hook reports a warning.
- ACP v1 has no standard system role. An adapter can declare an append template in its
  [harness descriptor](harness-management.md). The bundled Claude adapter uses
  `_meta.systemPrompt.append` on session creation and load. Other adapters receive a
  preamble in the task prompt. `native_system_prompt` indicates the metadata path selected
  by Orochi. An adapter may ignore unknown metadata. Classifiers and routing advisers
  receive no execution instructions or hooks.

## Local hooks

Only configure executables you trust. A hook has the privileges and environment of the
Orochi process and runs in the working directory of the attempt. Use an absolute path
for a specific program. A bare name is resolved through Orochi's search path. Orochi
passes arguments directly without expanding shell expressions. Repository and plugin
hook declarations are never imported as execution hooks.

```toml
[[profiles]]
name = "local-checks"
tasks = ["implementation", "bug_fix"]
read_only = false

[[profiles.hooks]]
event = "before_prompt"
command = "/opt/example/check-project"
args = ["--brief"]
timeout_secs = 5

[[profiles.hooks]]
event = "after_prompt"
command = "/opt/example/record-result"
```

Replace both example paths before enabling this profile. Each hook receives one JSON object
and a newline on stdin. Fields are `event`, `profile`, `attempt` (one-based), `agent`,
`model`, `reasoning`, `mode`, `task_type`, `language`, `complexity`, `read_only` and `resumed`.
Only `include_task = true` adds `task`. Hooks do not receive the agent's reply. A timeout
can be 1 to 300 seconds and defaults to 10.

A before hook runs after session setup and before the prompt. Its UTF-8 stdout adds context
to the task, so anything written there can reach the model. Each output and the combined
context have an 8,192-byte limit. A failure stops the request without handing it to a
different agent. After hooks receive `result` as `completed`, `unfinished` or an error kind
before project checks. Their output is discarded. A notification failure produces a warning
and cannot rerun completed work. Cancellation may stop the hook sequence early.

## Measure without a model

```sh
cargo build --locked
python3 examples/demo.py
python3 examples/benchmark_routing.py --models 32 --runs 9
python3 examples/benchmark_quota.py --agents 8 --delay-ms 120 --runs 9
```

The demo uses a temporary home directory, configuration, project, skill and Python ACP
fixture. It verifies the offline preview sends no ACP requests and runs no hooks, then
checks one mock prompt for the profile instructions, skill and before-hook output.
It also checks the after hook ran once. It leaves your own settings untouched.

For the benchmark, pass `--compare /path/to/older/orochi` to alternate measurements with another build.
Add `--admit 4` to limit the roster to the first four advertised models.
The routing script uses a temporary repository, two mock prompts per build and 64 additional
synthetic history rows. It reports ACP message counts and median preview time, including
process startup. The quota script uses local Python processes with a fixed delay and
checks the number of invocations and report order. It starts no ACP agents. Both scripts
measure local overhead independently of model quality or provider response time.

[Local measurements and verification on 2026-12-20 and 2026-12-21](routing-validation-20261220.md)
cover both release builds, from one to 128 advertised models.
