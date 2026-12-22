# Sign in to agents

When sign-in interrupts a desktop conversation, choose **Log in** on the affected
member's message. The same request appears in the channel and the member's thread.
It opens the sign-in for that account in Terminal. Follow the vendor's instructions
there or in the browser it opens. Return to the conversation and ask the member to
continue. Signing in cannot resubmit an interrupted prompt or repeat an action on disk.

To handle all pending accounts in one terminal, enter `/login` in chat, the desktop
composer or a member's reply box. The desktop also offers a batch above the composer
when several accounts are pending or a request has no message in this conversation.
Orochi creates the button locally from a recorded authentication failure. Only the
conversation ID and message number go back to the desktop. It checks the request
again before opening Terminal, and the CLI checks again before starting sign-in.
Once the request is closed, the message stays in the history without a button.
The [recovery guide](agent-recovery.md) covers the other cases, including service
outages, quota waits and checks to make before repeating an external action.

The desktop app uses Terminal on macOS, a desktop terminal on Linux and a new console
for the bundled CLI on Windows. Linux needs `xdg-terminal-exec`, `x-terminal-emulator`
or a supported terminal such as GNOME Terminal, Konsole or xterm in `/usr/bin`.
Windows discovery checks native `.exe` programs. A provider available only through a
shell wrapper may need its own manual setup.

| Action | Terminal | Chat and desktop |
|---|---|---|
| See pending accounts without contacting them | `orochi login --list` | The sign-in notice lists them |
| Handle the pending accounts | `orochi login` | `/login` or **Sign in…** |
| Open a specific sign-in | `orochi login cursor` | `/login cursor` |
| Sign in to several agents in order | `orochi login grok cursor` | `/login grok cursor` |
| Include every installed native CLI on the roster | `orochi login --all` | `/login --all` |
| Preview a specific sign-in | `orochi login grok --json` | Use the terminal for a preview |
| Authorize a remote MCP server | `orochi mcp login docs` | `/mcp login docs` in the terminal or **MCP** in Settings |

**Never paste a password, key, verification code or callback URL into a chat message.**
Orochi starts the installed agent and leaves the authentication steps to that program.
Interactive sign-in requires a local terminal. A piped prompt, a queued remote command and
a model's output cannot open one. Setup can also open sign-in for an installed agent.
**Sign in together…** in Setup lists installed accounts with an unknown or missing sign-in
alongside those that requested one. It leaves accounts known to be signed in alone.

Use `orochi login --all --list` to inspect a batch first. Explicit `--all` includes
installed native commands on the roster even if disabled or already signed in. An
ACP-only program joins a batch only after an authentication failure or when named.
All names are checked before starting a batch. The default `/login` handles only
pending requests for enabled agents, even when used in an editor. An authentication
failure in `orochi agents check` also records a request. To sign in to a disabled
agent, name it explicitly or use its **Sign in…** button.

## Grok Build and Cursor

Install the [Grok CLI](https://docs.grok.com/build/overview) or the
[Cursor CLI](https://cursor.com/docs/cli/installation). Either can be signed in before it
is enabled for work. Detection lists installed optional agents with routing off.

```sh
orochi login grok cursor
orochi agents detect --offline
orochi roster set grok-build
orochi roster set cursor
```

The offline scan checks the [reviewed ACP commands](acp-coverage.md), including local-only CLIs.
Use `orochi agents detect` without `--offline` to include newer entries in the ACP registry.
Run only the commands for the agents you want. In the desktop app, open **Settings → Agents and models**
and choose **Find installed CLIs**. This local scan never launches an agent. Select
**Sign in…** beside the desired CLI and enable its checkbox when ready. Use **Refresh
models** to update the model list. A manually managed configuration with automatic
additions disabled can use these entries.

```toml
[[agents]]
id = "grok-build"
provider = "xai"
command = "grok"
args = ["agent", "stdio"]

[[agents]]
id = "cursor"
provider = "cursor"
command = "cursor-agent"
args = ["acp"]
```

- [Grok Build](https://docs.grok.com/build/cli/headless-scripting#acp) starts with
  `grok agent stdio`. After `initialize` Orochi selects the advertised `xai.api_key`
  when `XAI_API_KEY` is already set, otherwise `cached_token` when offered. It sends
  `_meta.headless = true`. The CLI reads the credential.
- [Cursor](https://cursor.com/docs/cli/acp) starts with `cursor-agent acp`. Orochi selects
  [`cursor_login`](https://youtrack.jetbrains.com/issue/IJAI-3864) if advertised. The
  [native login](https://docs.grok.com/build/agents-window/cloud-agent/self-hosted/worker-reference)
  is `cursor-agent login`. For a Cursor installation named `agent`, configure its full
  executable path with `harness = "cursor"`. Detection avoids this ambiguous name.
- Selection happens before `session/new` or `session/load` on each connection. A rejected
  credential produces a sign-in request. It never starts browser authorization automatically.

## Muse Code

The [official Meta CLI](https://meta-models.github.io/muse-code-sdk/1.4/guides/editors-acp/)
starts over stdio with `muse acp`. In Settings, choose **Find installed CLIs**,
then **Sign in…** on Muse Code. In a conversation, choose **Log in** on the
affected member's message or enter `/login muse-code`. Orochi starts `muse login`
in a local terminal. Approve the device in the browser as instructed by Muse.
One CLI sign-in serves members using the same local account and configuration.
An ACP check never starts device approval. If ACP is disabled, review the CLI's
settings before checking again. See [ACP coverage](acp-coverage.md#try-muse-code)
for a check that sends no model prompt.

## Native sign-in commands

The configured agent ID takes precedence. These are the native commands for known
executables or registry aliases, including agents installed separately. The links describe
the vendors' current interfaces. Local versions and supported account types can vary.

| Agent | Program opened in Terminal |
|---|---|
| [Codex](https://developers.openai.com/codex/cli/reference/) | `codex login` |
| [Claude Code](https://code.claude.com/docs/en/authentication) | `claude auth login` |
| [Grok Build](https://docs.grok.com/build/cli/reference) | `grok login` |
| [Cursor](https://cursor.com/docs/cli/acp) | `cursor-agent login` |
| [Antigravity](https://antigravity.google/docs/cli/reference/) | `agy login`. [Current CLIs](https://antigravity.google/docs/ide/extensions/acp/) switch default `agy_acp_server.par` installs to `agy acp` when `agy --help` advertises `acp`; older CLIs and custom commands are preserved. Setup checks only the exit status of `agy login --status` for keychain-backed Google sign-in. |
| [OpenCode](https://opencode.ai/docs/cli/) | `opencode auth login` |
| [GitHub Copilot](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference) | `copilot login` |
| [GitLab Duo](https://docs.gitlab.com/user/gitlab_duo_cli/use/) | `glab auth login` |
| [Amp](https://ampcode.com/docs/cli) | `amp login` |
| [Augment](https://docs.augmentcode.com/cli/setup-auggie/authentication) | `auggie auth login` |
| [Cline](https://docs.cline.bot/getting-started/installing-cline) | `cline auth` |
| [Cortex Code](https://docs.snowflake.com/en/user-guide/cortex-code/cortex-code-acp) | `cortex auth login` |
| [Devin](https://docs.devin.ai/cli/acp/jetbrains) | `devin auth login` |
| [Dexto](https://github.com/truffle-ai/dexto/blob/main/docs/docs/guides/cli/acp.md) | `dexto login` |
| [Dim](https://dimagent.cn/en/docs/cli) | `dim auth login` |
| [Dirac](https://github.com/dirac-run/dirac) | `dirac auth` |
| [Kilo](https://kilo.ai/docs/code-with-ai/platforms/cli-reference) | `kilo account login` |
| [Kimi and Kimi Code](https://moonshotai.github.io/kimi-code/en/reference/kimi-command.html) | `kimi login` |
| [Kiro](https://kiro.dev/docs/cli/reference/cli-commands/) | `kiro-cli login` |
| [MiMo Code](https://github.com/XiaomiMiMo/MiMo-Code/blob/main/packages/cli/src/acp/agent.ts) | `mimo auth login` |
| [Muse Code](https://meta-models.github.io/muse-code-sdk/1.4/guides/editors-acp/) | `muse login` |
| [Ante](https://github.com/AntigmaLabs/ante/tree/main/ante-acp) | `ante auth login` |
| [Command Code](https://commandcode.ai/docs/quickstart) | `command-code login`, also available through the detected `commandcode` or `cmdc` |
| [Hermes Agent](https://github.com/NousResearch/hermes-agent) | `hermes auth`, then select an account |
| [Mercury CLI](https://github.com/Whq02/MercuryCLI/blob/main/docs/AUTOMATION.md) | `mercury acp --login` |
| [OpenClaw](https://docs.openclaw.ai/cli/models) | `openclaw models auth add`, then select the provider |
| [OpenHands](https://github.com/OpenHands/OpenHands-CLI) | `openhands login` for OpenHands Cloud |
| [Palgu](https://www.npmjs.com/package/@palgu/agent) | `palgu-agent acp login` |
| [Sentry Junior](https://www.npmjs.com/package/@sentry/junior) | `junior acp setup` |
| [TODOforAI](https://www.npmjs.com/package/@todoforai/cli) | `tfa-cli login` or the detected alias |
| [TRAE CLI](https://docs.trae.cn/cli_troubleshooting) | `traecli login` |
| [WrongStack](https://github.com/WrongStack/WrongStack/blob/main/docs/subcommands/auth.md) | `wstack auth` to configure provider credentials |
| [Qoder](https://docs.qoder.com/cli/sdk/authentication) | `qodercli login` |
| [Mistral Vibe](https://docs.mistral.ai/getting-started/quickstarts/vibe-code/install-cli) | `vibe --setup` |
| [Poolside](https://docs.poolside.ai/cli/pool) | `pool login` |
| [MiniMax Code](https://github.com/MiniMax-AI/minimax-code) | `mcode login`, preserving the selected MiniMax profile |
| [goose](https://goose-docs.ai/docs/getting-started/providers/) | `goose configure`, then select the provider |
| [fast-agent](https://fast-agent.ai/models/llm_providers/) | `fast-agent auth provider login` with `copilot`, `codex` or [`xai`](https://fast-agent.ai/models/providers/xai/). Choose the provider in Terminal if the profile leaves it open. |

The following programs present an interactive menu. Finish sign-in there and exit the
program to return to Orochi. The exit code tells Orochi that the program finished. The
next real use confirms whether that account can work. Orochi sends no test prompt.

| Interactive programs | Action inside the program |
|---|---|
| [IBM Bob](https://bob.ibm.com/docs/shell/getting-started/install-and-setup) (`bob`), [Junie](https://junie.jetbrains.com/docs/junie-cli.html) (`junie`) | Follow the first-run sign-in |
| [Gemini CLI](https://geminicli.com/docs/get-started/authentication/) (`gemini`), [Qwen Code](https://qwenlm.github.io/qwen-code-docs/en/users/configuration/auth/) (`qwen`), [VT Code](https://github.com/vinhnx/VTCode/blob/main/docs/user-guide/commands.md) (`vtcode`) | Choose authentication or type `/auth` |
| [Autohand](https://docs.autohand.ai/working-with-autohand-code/slash-commands) (`autohand`), [CodeBuddy](https://www.codebuddy.ai/docs/cli/slash-commands) (`codebuddy`), [Factory Droid](https://docs.factory.com/droid-cli/cli-reference) (`droid`), [Kimchi](https://docs.kimchi.dev/docs/coding-getting-started) (`kimchi`), [Pi](https://docs.pi.dev/latest/subscriptions) (`pi`) | Use the sign-in menu or `/login` |

## Other ACP agents

Orochi supports [ACP v1 authentication](https://agentclientprotocol.com/protocol/v1/authentication)
and the [v2 preview](https://agentclientprotocol.com/protocol/v2/migration)
for installed agents without a native recipe. `orochi login <agent>` starts only the configured
program in an empty temporary directory and reads `initialize.authMethods`. It does not open
a work session, attach Orochi's MCP servers, select a model or send a prompt.

- A method of type `agent` or one with no type uses `authenticate` on v1 or
  `auth/login` on v2 with the chosen method ID.
  The agent handles its OAuth callback or device flow. If several methods qualify, select
  one in the terminal.
- A `terminal` method uses the original executable and arguments with the advertised extra
  arguments passed separately. Orochi restricts environment changes to login mode flags.
  Success requires exit code zero and a fresh ACP initialization. The client never calls
  `authenticate` for this method.
- Unknown methods, secret-entry methods (`env_var`) and unsafe terminal recipes are skipped.
  If no interactive method remains, use the agent's documented setup. An OAuth-enabled
  backend alone does not tell Orochi which sign-in command or account to choose.

When the ACP program advertises `agentCapabilities.auth.status` on v1 or
`capabilities.auth.status` on v2, the foreground
coordinator can read `auth/status`. During a pending batch it skips another sign-in if
the agent reports `authenticated` or `not_required`. An agent can report configured
credentials that have expired. Use `/login <agent>` to renew them explicitly. If the
agent still reports `unauthenticated` after the command finishes, the request stays
pending. Unknown states leave the normal sign-in flow unchanged. Orochi discards the
account details and never adds this check to normal routing or offline previews.

A [local harness descriptor](harness-management.md) can declare the CLI's documented
command and any noninteractive method required on subsequent connections. Omit `acp` when
the CLI loads its credentials automatically. Only register methods known to reuse an
existing sign-in without starting a user interaction.

```toml
[signin]
login = "example auth login"
acp = [{ method = "existing_login" }]
```

The command starts with the harness's own executable or a declared alias, followed by
fixed arguments. A gateway running `orochi serve` returns ACP error `-32000` for a turn
blocked on sign-in. Editors that advertise `clientCapabilities.auth.terminal` can launch
the same gateway command with `--login` appended. All other editors can direct the user
to `orochi login` in a separate terminal.

## Account boundaries

- Each pending record stores the agent ID and observation time. Native profiles with the
  same executable, command and configured credential directories share a login. Different
  `HOME`, `CODEX_HOME` or `CLAUDE_CONFIG_DIR` values keep accounts separate. Custom ACP
  launches are grouped only when their program, arguments, environment, provider and harness
  match. An older command finishing cannot clear a newer request.
- If a pending sign-in fails, the batch proceeds and keeps that request. Cancelling a
  native command or ACP terminal stops the batch. Authentication errors do not create a
  cooldown. Signing in cannot remove an actual usage limit.
- **Claude Code** opens the unmodified CLI on the user's machine. Orochi does not implement
  a Claude.ai OAuth client, capture subscription credentials or transfer them to other
  agents. For products using the Agent SDK or headless sandbox integrations, follow
  [Anthropic's authentication guidance](https://code.claude.com/docs/en/agent-sdk/overview)
  and [legal and compliance guidance](https://code.claude.com/docs/en/legal-and-compliance).
  Use an API key or a supported cloud provider for those integrations. The sandbox excludes
  `CLAUDE_CODE_OAUTH_TOKEN` and `.claude/.credentials.json`.
- Remote MCP servers have their own OAuth lifecycle and credential store. A single server
  authorization can serve sessions allowed to use it. Agent sign-in leaves it untouched.
