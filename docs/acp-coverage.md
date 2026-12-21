# ACP coverage

Orochi starts Agent Client Protocol agents over stdio. A model name, a provider API,
an MCP server or a CLI that can answer a question is insufficient evidence of this
interface. The [ACP Registry guide](https://agentclientprotocol.com/get-started/registry)
describes published distributions. The [manual setup list](https://agentclientprotocol.com/get-started/agents)
also points to agents distributed elsewhere.

## Find and check an agent

| What you want to know | Command | What happens |
|---|---|---|
| Which launch commands have been reviewed? | `orochi --json agents catalog [query]` | Reads bundled data without loading user configuration, opening databases or starting agents. |
| What can I add today? | `orochi agents registry [query]` | Reads the live registry and selects an install method for this platform. |
| What is installed here? | `orochi agents detect --offline` | Looks for executables. New matches start disabled. |
| Can I add my own launcher? | `orochi agents register my-agent -- /path/to/agent acp` | Checks the supplied command before saving it disabled. |
| Does my CLI speak ACP? | `orochi agents check <id>` | Starts the named agent and requests a session in a temporary directory. A disabled, detected CLI stays disabled. |
| Which account command will open? | `orochi --json login <id>` | Shows the plan without executing it. |
| How do I route work to it? | `orochi roster set <id>` | Enables the agent for work. |

In the desktop app, open **Settings → Agents and models → Add from the ACP registry…**.
Search by name, manual directory name, registry ID or executable. **Setup guide** opens the reviewed upstream page.
If the registry is unreachable, the local list remains searchable. Use **Find installed
CLIs** after installing a local-only agent. A matching filename cannot prove the identity
or version of a program. Check its source before starting it.

For a command that needs arguments, choose **Configure…** and replace the placeholders.
For a new agent, select **Add local ACP agent…**. Enter the executable and one argument
per line. A path with spaces stays on one line without quotes. **Check and register**
uses the [same handshake as the terminal](harness-management.md#register-a-trusted-local-acp-command).
Credentials belong in the agent's own login or credential manager. Arguments are
visible in the process list and saved on disk.

The default check sends no `session/prompt`. An agent may still contact its provider
during startup. Use `--prompt` only when you want a real turn that can consume quota.
Orochi learns models, effort options and tools from the live session where advertised.
See [harness management](harness-management.md) for the capabilities in each report.

## Protocol versions

Orochi launches local ACP servers over stdio. Version 1 is the default.
The [v2 preview](https://agentclientprotocol.com/protocol/v2/migration) is selected
for Plurnk. Other v2 agents can be registered from the desktop version selector or
with `orochi agents register my-v2 --protocol v2 -- /path/to/agent acp`.
Both versions can participate in a single team. The editor-facing `orochi serve`
interface remains v1.

On v2, a prompt receipt confirms insertion. Orochi also waits for the session to
return to idle and handles errors reported in the idle notification. A disconnected
server cannot complete a turn by sending a receipt alone. Session continuation uses
`session/resume` with replay, and historical messages stay out of the new reply.
Orochi forwards stdio or HTTP MCP servers only where the agent advertises that
transport. File permissions, cancellation, login requests and handoff decisions
use the same policies as v1. Server-specific extensions and direct network-only
transports are outside this check.

## Try Muse Code

[Meta's Muse Code](https://meta-models.github.io/muse-code-sdk/1.4/guides/editors-acp/)
provides experimental ACP v1 over stdio through `muse acp`. Its Orochi ID is
`muse-code`. [Muse Spark Code](https://github.com/RandyNorthrup/muse-spark-code/blob/main/docs/acp.md)
and [muse-acp](https://github.com/sanjay3290/muse-acp) are separate community
projects. Each has its own catalog ID. Use `muse-code` to start Meta's CLI directly.

For an existing installation, run the following steps as needed.

```sh
orochi agents detect --offline
orochi agents check muse-code
orochi login muse-code          # if Muse requests a login
orochi agents check muse-code
orochi roster set muse-code     # when ready for work
```

If Muse is absent, check `orochi agents registry muse-code`. Where a pinned build is
available, `orochi agents add muse-code` downloads it, verifies its SHA-256, adds it
as an enabled agent and checks it. An authentication error after installation means
you can sign in and check again. You do not need to repeat the download.

Orochi uses the official `muse login` command and leaves device approval to the user.
The check does not initiate interactive ACP authentication, force the ACP feature
gate open or pass `--trust-workspace`. Project instructions, MCP servers, hooks and
skills remain subject to Muse's workspace trust rules. Orochi also looks for
[user skills](https://meta-models.github.io/muse-code-sdk/next/guides/extend/skills/)
in `$XDG_CONFIG_HOME/muse/skills` or `~/.config/muse/skills` by default.
If the check names `MUSE_EXPERIMENTAL_ACP` or `MUSE_EXPERIMENTAL_SDK_ENABLED`,
the local setting has disabled ACP. Signing in cannot change that setting.
Check `muse acp --help` in the same environment for build or policy restrictions.

On Apple Silicon, the registry's 1.5.1 build passed SHA-256 and macOS signature
verification (Meta Platforms, Inc.). In an isolated, signed-out home, the real
binary answered `initialize` with protocol version 1 and method `muse-login`.
`session/new` returned `-32000`. Orochi reported `authentication` and offered
`muse login`. With the ACP gate explicitly disabled, the CLI exited with code 5.
An interrupted local replay of the signed download resumed from byte 8,388,608.
The second attempt verified the full file and reported `needs_login`. This test
did not submit a prompt, approve a device or exercise signed-in models.

## Review of 2026-12-21

The [published index](https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json)
contained 46 IDs. The two OpenCode entries use `opencode acp` and the two Kimi
entries use `kimi acp`. Each pair appears once in local discovery. The resulting
44 launches comprise eight bundled harnesses and
[36 additional registry commands](../harnesses/acp-commands.json).
The [58 manual entries](../harnesses/acp-directory.json) overlap with 25 of these
launches. Each manual entry maps to one searchable local ID. The complete catalog
has 114 launches, including 37 documented separately by their publishers.

| Source | Preset or detectable command | Requires configuration | Total |
|---|---:|---:|---:|
| Registry, including overlapping manual entries | 44 | 0 | 44 |
| Manual directory only | 27 | 6 | 33 |
| Further documented ACP servers and adapters | 30 | 7 | 37 |
| Total | 101 | 13 | 114 |

The [57 additional commands](../harnesses/acp-agents.json) and
[13 templates](../harnesses/acp-configured.json) carry links to their setup
instructions or source. They include [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/bundle/acp-app/README.md),
[Letta](https://github.com/letta-ai/letta-acp), [gptme](https://gptme.org/docs/acp.html)
and [TRAE CLI](https://docs.trae.cn/cli_agent-client-protocol).
The catalog identifies a launch method. Installation, authentication and model
availability depend on the specific build and account.

The distribution choices below were observed on Apple Silicon macOS. A machine
with a different platform or a newer registry can have different results.
Across eight platform targets, the audit matched 143 binary command names. Six
other builds use the separately managed Antigravity integration. The two Python
wheel entry points, `fast-agent-acp` and `minion-code`, were also checked against
their pinned packages without running package code.

| Handling | IDs | Registry entries |
|---|---:|---|
| Existing built-in integration | 8 | antigravity-acp, claude-acp, codex-acp, cursor, gemini, grok-build, opencode, opencode-v2 |
| Archive with a SHA-256 | 14 | amp-acp, autohand, crow-cli, gitlab-duo, goose, harn, kilo, kimchi, kimi, kiro, mistral-vibe, muse-code, poolside, sigit |
| Exact npm version | 16 | auggie, bob, cline, codebuddy-code, deepagents, dimcode, dirac, factory-droid, github-copilot-cli, glm-acp-agent, kimi-code, minimax-code, nova, pi-acp, qoder, qwen-code |
| Exact Python version, wheels only | 2 | fast-agent, minion-code |
| Install by hand | 6 | cortex-code, corust-agent, devin, junie, stakpak, vtcode |

The [siGit](https://github.com/getsigit/sigit) launch includes `--acp` and
[Copilot](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server)
uses `--acp --stdio`. Orochi leaves the fast-agent model and the Muse ACP gate
to the user's settings. Package names can differ from executable names, so the
review checks npm's published `bin` mappings too. Where a package provides several
commands, Orochi chooses a reviewed ACP command that the pinned package actually
publishes. If those names disappear, installation stops before running a different tool.

### Where the user chooses the launch

- Docker Agent, fount, Kaagum, localharness, acp-llm-adapter and Agent Bridge
  need a file, a trusted key command, a backend, a local identity or a connection
  setting. Fill in the template with values for your installation. Keep the actual
  key outside the command. A trusted command that retrieves a key is sensitive too.
- ZenCODE, Eda, AI Game Dev, Sentry Junior, Lintang, Orion Code and Shardflux use
  executable names that can also identify unrelated programs. The templates ask
  for an absolute path. Finding a common executable such as `docker`, `zen` or
  `shard` does not register a new agent.
- The six **Install by hand** entries in the distribution table describe who
  installs the software. Each has a known local command once installed. The
  13 templates above describe launch configuration, a separate question.
- AgentPark supports both `agentpark-acp` and `agentpark acp`. ZCode's community
  bridge uses `zcode-acp server` or `zcode-acp-server`. The server subcommand is
  important because the bare command can launch the desktop app.
- Perplexity's [Computer CLI](https://github.com/perplexityai/perplexity/blob/main/docs/reference/cli-commands.md)
  and [Search CLI](https://github.com/perplexityai/perplexity-cli) had no verified
  Agent Client Protocol server command in this review. Neither `perplexity` nor
  `pplx` is inferred to be an ACP agent. The independent
  [Perplexity ACP project](https://github.com/Care-MJT/perplexity-acp) uses a
  managed browser session. Orochi does not install or operate that integration.

### Runtime checks without model inference

- The signed Muse build returned a valid v1 handshake and requested login as
  described above.
- The [Plurnk CLI](https://github.com/plurnk/plurnk/blob/main/src/cli-acp.ts)
  14.0.0 bridge connected to a local test daemon built with
  [the ACP TypeScript SDK](https://github.com/agentclientprotocol/typescript-sdk)
  2.15.0. The real bridge and the standalone SDK peer completed a v2 turn, accepted
  cancellation and resumed a session in a new process. The daemon supplied fixed
  responses. No Plurnk account or model backend was involved.
- [acp-llm-adapter](https://github.com/euri10/acp-llm-adapter) 0.10.4 with
  `serve --backend mock` completed a v1 turn and reloaded the session. Its
  immediate response ended without confirming cancellation. The check reports
  that separately from a timeout. A second test pointed its streaming backend
  at a loopback-only fixture. On both v1 and v2 the adapter returned a short
  reply, acknowledged cancellation of a slower reply and reloaded the session.
  The fixture observed both streaming connections close early.
- With those two CLIs in a scratch roster, a simulated rate limit from the
  Plurnk daemon triggered exactly one handoff to acp-llm-adapter. The original
  request appeared once. Tests cover unexpected disconnects and expired
  credentials separately. Expired credentials produce a sign-in request.

These checks used isolated homes. They exercise local protocol handling.
Signed-in behavior, usage limits and permission enforcement inside each third-party
program still depend on the installed version and the user's account.

### Repeat the audit

```sh
cargo test --locked --test acp_catalog
cargo test --locked --test harness --test acp_v2
cargo test --locked --test acp_catalog -- --ignored --nocapture
```

The Unix harness tests supply local stand-ins for the 101 direct launches and
substitute example configuration into the 13 templates. They check arguments,
initialization, session creation and model discovery, verify the absence of prompts
during registration and verify that registration leaves the roster disabled.
The v2 tests also cover reordered replies, repeated messages, permissions, transport
capabilities, disconnects and cancellation.

The last command reads the public registry, the manual directory and npm metadata.
It checks ID and name coverage, launch arguments, environment choices, platform
binaries and package commands. It runs no downloaded programs. For an offline audit
set `OROCHI_REGISTRY_SNAPSHOT` to the registry JSON file,
`OROCHI_ACP_DIRECTORY_SNAPSHOT` to the upstream
[manual directory MDX](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/get-started/agents.mdx)
and `OROCHI_NPM_BINS_SNAPSHOT` to a JSON file mapping each npm-backed registry ID
to that release's `bin` field.
