# Orochi

**Adaptive agent & model scheduler for coding-agent CLIs.**

[![Latest release](https://img.shields.io/github/v/release/MoonTechnica/orochi?display_name=tag&sort=semver)](https://github.com/MoonTechnica/orochi/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.96](https://img.shields.io/badge/rust-1.96-orange.svg)](rust-toolchain.toml)
[![ACP v1](https://img.shields.io/badge/protocol-ACP%20v1-6f42c1.svg)](https://agentclientprotocol.com)

You already pay for Claude Code, Codex, Antigravity or OpenCode — maybe several of them. Orochi
sits in front of them. For each request it decides **which agent, which model, how much
reasoning and which session** to use, drives that CLI over the
[Agent Client Protocol](https://agentclientprotocol.com) (ACP), checks the result with your
project's own tests, and learns from what happened. When an account hits its usage limit, the
work moves to the next one instead of stopping.

```sh
orochi "Switch the authentication logic to refresh tokens"   # one task, routed and verified
orochi                                                       # an interactive conversation
orochi -c                                                    # continue the last one here
```

It is a single Rust binary for the terminal, a desktop window for the same conversations, and an
ACP agent in its own right (`orochi serve`), so editors such as Zed can use it as their agent.

---

## Download

### Desktop app

The window carries its own `orochi`, so nothing else needs to be installed first. On first launch
it checks what this machine has and offers to set up whatever is missing.

| Platform | Download |
|---|---|
| **macOS** (Apple Silicon and Intel, 10.15+) | [**Orochi-macos-universal.dmg**](https://github.com/MoonTechnica/orochi/releases/latest/download/Orochi-macos-universal.dmg) |
| **Windows** (x64) | [**Orochi-windows-x64-setup.exe**](https://github.com/MoonTechnica/orochi/releases/latest/download/Orochi-windows-x64-setup.exe) · [.msi](https://github.com/MoonTechnica/orochi/releases/latest/download/Orochi-windows-x64.msi) |
| **Linux** (x86_64, glibc 2.35+) | [**Orochi-linux-x86_64.AppImage**](https://github.com/MoonTechnica/orochi/releases/latest/download/Orochi-linux-x86_64.AppImage) · [.deb](https://github.com/MoonTechnica/orochi/releases/latest/download/Orochi-linux-amd64.deb) |

Every build, checksum and older version is on the [releases page](https://github.com/MoonTechnica/orochi/releases).

From the release after 0.1.1 on, the window checks for a newer version when it opens and every six hours, downloads it and checks its signature, then offers it in a card in the corner; **Update** puts it in place and restarts the window. On macOS conversations keep running across the restart (their hosts are processes of their own); terminal tabs close. Versions up to 0.1.1 have no updater and are updated by downloading again. Not yet tried against a real release: the first one to carry the updater can only be updated *from* by the release after it.
The macOS app is signed with a Developer ID and notarized by Apple when the release workflow has
the signing secrets. A build that was not notarized is stopped by macOS the first time it opens:
allow it under **System Settings → Privacy & Security → Open Anyway** (on macOS 14 and earlier,
right-clicking the app and choosing **Open** also works).

### Command-line tool

macOS and Linux (x86_64 and arm64):

```sh
curl -fsSL https://raw.githubusercontent.com/MoonTechnica/orochi/main/install.sh | sh
```

The script picks the archive for this machine from the
[latest release](https://github.com/MoonTechnica/orochi/releases/latest), checks it against the
`.sha256` published beside it, and puts `orochi` in `~/.local/bin` (`OROCHI_BIN_DIR` moves it,
`OROCHI_VERSION` pins a release). The archives can also be unpacked by hand, or
[built from source](#build-from-source).

### What each platform gets

| | |
|---|---|
| macOS | Everything: the window, the CLI and its interactive console |
| Linux | Everything. Built against glibc 2.35 (Ubuntu 22.04), so an older distribution will not run it. The desktop bundle is x86_64 only |
| Windows | **The window only.** The terminal console is not ported: `chat/term.rs` reads keys through termios, so `orochi` in a Windows terminal refuses to open a console rather than open one that accepts nothing. A task given on the command line still runs. Process supervision is weaker too — a lease whose owner died is not reclaimed (`process.rs`). No CLI archive is published for Windows; the installer carries the binary the window runs |

---

## Quick start

Orochi does not talk to a model itself. It chooses among the coding-agent CLIs **you** have
installed and signed in to, so at least one has to be there.

```sh
orochi setup --check            # what this machine has: Node.js, each agent CLI, whether it is signed in
orochi setup --install claude   # put in a CLI Orochi can install (claude, codex or antigravity)
orochi login claude             # launch the installed Claude Code CLI for sign-in
orochi agents --discover        # connect to each agent and list its models

orochi --dry-run "Add input validation to the signup form"   # see the route and why, without running it
orochi --dry-run --offline "Review the signup form"          # use saved capabilities without starting an agent
orochi "Add input validation to the signup form"             # run it
```

`orochi setup` installs nothing outside Orochi's own data directory and never asks for an
administrator. In the desktop app, the same steps are the **Setup** dialog that opens on first
launch. Details: [Preparing agents](#preparing-agents).

---

## What it does

**Routes every request to the right seat.**
Each request is profiled — kind of work, language, complexity, scope, whether it needs a browser,
the web or an image — optionally by a small local *decision model* that answers in a few hundred
milliseconds. Every (agent × model × reasoning level × mode) the installed agents advertise is
then scored by expected cost against a minimum success probability, provider policy, usage
quotas and what each route has actually achieved on this machine.

**Applies your settings to each execution.**
[Execution profiles](docs/execution-profiles.md) match a task, agent, model or read-only seat.
They can prefer a route, adjust reasoning effort, narrow skills and MCP servers, add instructions
and run local hooks. Edit them under **Settings → Execution profiles** or in the user TOML file.
The offline preview shows which settings would apply without using a model.

**Hands unfinished work to another agent.**
On a limit, outage, timeout or interrupted stream, Orochi looks for another eligible agent.
The replacement gets the task, accepted updates, public progress and changes on disk.
An expired sign-in pauses the affected work and offers [`/login`](docs/agent-sign-in.md).
The user signs in through the original CLI or the agent's ACP authentication method.
The [recovery guide](docs/agent-recovery.md) covers when Orochi switches agents, waits
for quota or stops, how to cancel a wait, and how to check uncertain external actions.

**Checks the work instead of trusting it.**
After a run Orochi runs the project's own tests, type checks, lint and build. Only a run whose
real checks passed counts as a success; "the agent said it was done" is recorded as unverified.

**Learns from this machine's history.**
Outcomes, token usage and latency go into a local SQLite store. An EWMA / constrained bandit
learns which routes work here for which kind of work, and predictions are frozen before each
run so they can be calibrated afterwards.

**Works as a team when the work calls for it.**
One session by default, design → implement → review phases on request (`/team`, `thorough`), a read-only reviewer seated beside the
writer, helpers that a lead agent starts in their own Git worktrees and merges back after a
trial merge passes the checks, and `orochi collaborate` for planned multi-session work. Agents in
one repository talk to each other over a built-in mailbox.

**Remembers what you tell it.**
Preferences ("small edits go to the local model") and repository notes are kept as plain
Markdown under Orochi's data directory and open every fresh agent session.

**Stays out of your system.**
Agents can run in a per-project sandbox (an Incus container in a Lima VM, Docker inside). MCP
servers from your configuration and from a repository's `.mcp.json` are passed to whichever agent
runs, with Orochi as the OAuth client so one sign-in covers every CLI. Agents get a built-in
headless browser, each session in its own context.

### Supported agents

| Agent | How Orochi connects |
|---|---|
| [Claude Code](https://github.com/agentclientprotocol/claude-agent-acp) | the `claude` CLI through Claude Agent ACP (installed automatically) |
| [Codex](https://github.com/agentclientprotocol/codex-acp) | the `codex` CLI through Codex ACP (installed automatically) |
| [Antigravity](https://zed.dev/acp/agent/antigravity-acp) | its own ACP server |
| [OpenCode](https://opencode.ai/docs/) | `opencode acp` — also the way to run **local models** (LM Studio, Ollama, llama.cpp) |
| [Grok Build](https://docs.grok.com/build/overview) and [Cursor](https://cursor.com/docs/cli/acp) | Optional. Discover the installed CLI and enable it in the roster. |
| [Muse Code](https://meta-models.github.io/muse-code-sdk/1.4/guides/editors-acp/) | `muse acp` with the local Meta account. Discover an existing CLI or run `orochi agents add muse-code` on a platform with a verified download. |
| [Other reviewed commands](docs/acp-coverage.md) | Search with `orochi agents catalog [query]`. On desktop, open **Settings → Agents and models → Add from the ACP registry…**. Local-only entries show their setup instructions. |
| Another ACP agent over stdio | Use `orochi agents add <id>` for a supported [registry distribution](https://agentclientprotocol.com/get-started/registry). For a trusted local program use **Add local ACP agent…** or `orochi agents register my-agent -- /absolute/path/to/cli acp`. Choose `--protocol v2` before `--` for [v2 preview](docs/acp-coverage.md#protocol-versions). |

A conversation normally continues on the same agent. If it stops mid-task, a different eligible agent can take over immediately. A message sent while an agent works — yours, or another agent's — is handed to the turn that is running where the agent takes one (Claude Code and Codex do), instead of waiting for its end. `orochi agents check` asks each agent what it supports over ACP and says what Orochi does about each answer; see [Harness management](docs/harness-management.md).

---

## How it works

```text
 request ─▶ profile ─▶ discover ─▶ score ─▶ (advise) ─▶ select ─▶ execute ─▶ evaluate ─▶ record
            kind,      agents,     cost vs   router /    bandit    over ACP   tests,      SQLite,
            difficulty models,     success,  judge /     over the  stdio,     lint,       cooldowns,
            needs      reasoning   quota,    council     survivors streaming  build,      learning
                       levels      policy                                     diff
                                                       ▲                                    │
                                                       └──────── handoff to another ◀────────┘
                                                                 candidate if it failed
```

Smart layers — advisers, the bandit, your preferences — may only **reorder** candidates that
already passed every hard gate (quota, policy, capability, minimum success), and stay within
1.25× of the cheapest. The full design is in
[Adaptive Routing and the ACP Gateway](docs/adaptive-routing.md).

### Privacy by construction

- **Telemetry is content-free.** `telemetry.sqlite3` holds routes, outcomes, token counts and
  timings — never task text, conversation, source, diffs or agent output. Byte-level tests pin
  this.
- **Content lives in one file you control.** Conversations are in `activity.sqlite3` (`0600`,
  secure delete, bounded by `activity.retention_days`, or switched off entirely).
- **Nothing is sent anywhere by Orochi.** Advisers see classification attributes and opaque
  candidate summaries, never the task. A cloud decision model is only ever your explicit choice.
- **The target repository is never trusted as configuration.** The single, guarded exception is
  its `.mcp.json`, approved the way Claude Code approves it.

---

## The desktop app

The window is a second view onto the same conversations the terminal records, so a conversation
started in one can be continued, answered or stopped in the other.

- Threads grouped by the folder they work in, each turn's timeline, the agents seated at it and
  the files it changed
- Permission questions and plan approvals waiting for an answer
- The **Work** pane: helpers, their worktrees and merge trials
- Settings for agents and their model rosters, the decision model, storage locations and sandboxes
- An editor in a tab with syntax colours, save and a side-by-side diff; staging, commits, push and
  pull requests from the **Changes** pane; a command palette on ⌘K
  ([what was built and what was verified](docs/desktop-ide-20261215.md): automated tests and a
  browser preview, not yet run in the installed window)
- A built-in browser tab, and an optional phone view over loopback or Tailscale (off by default)
- Another computer's conversations in a window of their own, over Tailscale ([what is built and what was verified](docs/desktop-remote-design.md): not yet run between two real computers)
- First-launch **Setup**: what is missing, one-click installs, and a Sign in… button for each CLI

More under [Desktop window](#desktop-window).

---

## Documentation

| Topic | Document |
|---|---|
| Routing, learning, advisers, `orochi serve` | [Adaptive Routing and the ACP Gateway](docs/adaptive-routing.md) |
| Describing, checking and adding agent harnesses | [Harness management](docs/harness-management.md) |
| Effort, tools, instructions, hooks and offline previews | [Execution profiles](docs/execution-profiles.md) |
| Multi-session work with `orochi collaborate` | [Session Collaboration](docs/session-collaboration.md) |
| Agents talking to each other | [Agent Mailbox](docs/agent-mailbox.md) · [Team channel](docs/team-channel-design.md) |
| Helpers in their own worktrees | [Session workspaces](docs/session-workspaces.md) · [Manager](docs/manager-design.md) |
| Sandboxed agents | [Sandbox design](docs/sandbox-design.md) |
| Memory and preferences | [Personalization design](docs/personalization-design.md) |
| The desktop app | [Desktop app design](docs/desktop-app-design.md) · [Editor, source control, palette](docs/desktop-ide-20261215.md) |
| Platform notes | [Platform setup](docs/platform-setup.md) |
| What has been run against real agents | `docs/real-validation-*.md` |

---

## Project status

Orochi is under active development and implements the [original draft specification](docs/design-draft.md)
incrementally. Tasks can be research, analysis, writing, planning or software implementation; a
normal run delegates to one agent, and `collaborate` produces, reviews and combines deliverables
across independent sessions.

Confirmed against real agents ([2026-09-16](docs/real-validation-20260916.md),
[2026-09-16 part 2](docs/real-validation-20260916-2.md) and later `docs/real-validation-*.md`):

- Switching from a real Codex usage limit to a real Claude
- Parallel implementation, discussion and conflict resolution against the working tree by real Claude and Codex
- Recovery and resumption after a forced kill
- All three ACP adviser modes (router, judge, council)
- Running Orochi from Zed's agent panel through `orochi serve`
- Two real Codex instances coordinating a function's specification over the mailbox
- A 27B local model through OpenCode and LM Studio
- [Profile instructions, hooks, skill hints and a local MCP handshake through Codex ACP](docs/routing-validation-20261220.md#live-acp-checks)

Not yet confirmed: switching from a real Claude usage limit to Codex, a live Antigravity run, and
several newer features that are covered by automated tests only — each section below says which.
On the small data set measured so far, EWMA and the bandit showed no advantage, so the default
coefficients are kept.

[Session Collaboration](docs/session-collaboration.md) is used through `orochi collaborate`. Even with the same agent and model, a different session is a different worker, and in every role — coordinator, implementation, review and integration — a usage limit switches that role to another available agent or model. Plans, decisions, intermediate answers and progress are saved to `report.json`, so a run with no usable candidate can be picked up later with `collaborate-resume`. It supports up to four parallel implementers with merging, addressed messages to any participant, and discussion rounds. With `--apply`, a result that passed verification is merged into the original working tree, and conflicts are resolved by a dedicated resolution session. Without `--plan` the team is derived from the task; `--dry-run` prints it as a plan file that can be edited and passed back with `--plan`.

With the [Agent Mailbox](docs/agent-mailbox.md), agents Orochi runs at the same time — in one process or in several terminals — exchange messages about work on the same repository, worktrees included. `scheduler.shared_workspace = true` also allows concurrent runs in the same directory.

The router, judge and council advisers are `[[agents]]` agents driven over ACP like any other, so a CLI that runs local models can serve both for execution and as an adviser.

Agents are started through a supervisor process: if Orochi is force-killed, the agent and its
descendants are terminated, and if the supervisor dies too they are reclaimed at the next start.
Agent sign-in stays with each CLI. Remote MCP authorization and sandbox credentials are managed separately.

---

## Build from source

Requires Rust **1.96.0** and C/C++ build tools. SQLite is built from the bundled source.

```sh
cargo build --release --locked
cargo install --path . --locked
orochi --help
```

Rust is pinned in `rust-toolchain.toml`. With [mise](https://mise.jdx.dev), `mise install` sets up the same Rust plus the Node and Python the tests need (`mise.toml`) and `mise run setup` turns on the pre-push hook (fmt and clippy). `mise run quick` is the loop while working, `mise run check` runs every check, the desktop crate included, and is run before pushing to main: CI runs only when started by hand from the Actions tab. `mise tasks` lists the rest.

A release is cut by tagging: `scripts/version.sh <x.y.z>` sets the one version the CLI, the window and the bundle all carry, and `git push origin v<x.y.z>` builds and publishes it (`.github/workflows/release.yml`; running that workflow by hand builds everything and publishes nothing, which is how to find out whether a release would succeed before cutting one). The workflow refuses a tag that does not name the version in the manifests. The desktop bundles are published under fixed names (`Orochi-macos-universal.dmg` and so on) so the [download links](#download) always point at the latest release.

The macOS bundle is signed and notarized when the signing secrets are set, and builds unsigned without them — in which case macOS makes the user allow the app by hand. Signing takes `APPLE_CERTIFICATE` (a Developer ID Application `.p12`, base64), `APPLE_CERTIFICATE_PASSWORD` and `APPLE_SIGNING_IDENTITY` (the certificate's full name). Notarization takes an App Store Connect API key — `APPLE_API_KEY` (its key ID), `APPLE_API_ISSUER` and `APPLE_API_KEY_P8` (the `.p8`, as PEM or base64) — or, in its place, `APPLE_ID`, `APPLE_PASSWORD` (an app-specific password) and `APPLE_TEAM_ID`.

---

# Reference

## Preparing Agents

Install the CLIs you want to use. `orochi login <agent>` opens the agent's own sign-in.
In the terminal chat or desktop composer, use `/login grok cursor` to choose both or `/login`
for all pending accounts. On desktop, **Log in** on a member's message opens that account's
sign-in in Terminal. Return to the member's thread and ask them to continue. Shared native
profiles sign in once. Providers may require separate approvals. [Supported methods and boundaries](docs/agent-sign-in.md).

| Agent ID | Detection / connection method | Source |
|---|---|---|
| `codex` | The `codex` CLI itself, or `codex-acp`. A missing adapter is installed automatically | [Codex ACP](https://github.com/agentclientprotocol/codex-acp) |
| `claude` | The `claude` CLI itself, or `claude-agent-acp`. A missing adapter is installed automatically | [Claude Agent ACP](https://github.com/agentclientprotocol/claude-agent-acp) |
| `antigravity` | `agy_acp_server.par` or `agy acp`. Sign in with `orochi login antigravity` | [Antigravity ACP](https://antigravity.google/docs/ide/extensions/acp/) |
| `opencode` | `opencode acp` (the CLI is its own ACP server; no adapter) | [OpenCode](https://opencode.ai/docs/) |
| `grok-build` | `grok agent stdio`. Sign in with `orochi login grok` | [Grok Build](https://docs.grok.com/build/cli/headless-scripting#acp) |
| `cursor` | `cursor-agent acp`. Sign in with `orochi login cursor` | [Cursor ACP](https://cursor.com/docs/cli/acp) |

Claude/Codex are detected even when only the CLI itself is installed. If the adapter is missing, it is prepared at the first discovery using Node.js 22 or later and npm.

```sh
orochi setup --check          # what this machine has: Node.js, each CLI, whether it is signed in
orochi setup                  # the config file, Node.js and the GitHub CLI if there are none, the adapters, and the built-in browser (Google Chrome on macOS, the Servo engine elsewhere; large, so it is put in here and not in the app)
orochi setup --install claude # also a CLI itself (claude, codex or antigravity)
orochi setup --sandbox        # also the sandbox host: Lima if missing, then the VM, Incus and the image
orochi login --list           # preview pending accounts without starting an agent
orochi login                  # run the requested sign-ins in this terminal
orochi agents catalog muse    # review ACP commands and their sources, even offline
orochi agents detect --offline # list installed optional CLIs without a registry request
orochi login --all --list     # preview all installed native sign-ins on the roster
orochi agents --discover
```

`orochi setup` is first-run setup, and it changes nothing on the system: Node.js goes under `<data>/toolchain/node/` from nodejs.org, checked against the release's `SHASUMS256.txt` before it is unpacked; Claude Code and Codex go under `<data>/toolchain/cli/<agent>/` from the npm registry with install scripts disabled, as the adapters are, and are reached through `<data>/toolchain/bin/`. Antigravity comes from its vendor's own two downloads: the ACP server the [ACP registry](https://github.com/agentclientprotocol/registry/blob/main/antigravity-acp/agent.json) lists (pinned, the archive's checksum pinned with it, since the registry publishes none) and the `agy` CLI its [install script](https://antigravity.google/docs/install?tab=cli) fetches (the manifest's SHA-512 checked, as the script checks it), with the script's shell-profile edits left out. Gemini CLI is not offered — Antigravity is its successor — but one already installed is still found. The GitHub CLI goes in on every setup where this machine has none, from [its release](https://github.com/cli/cli/releases) (pinned, checked against the release's checksums file) under `<data>/toolchain/gh/`: it is what opens a pull request from a helper's worktree (see [Worktrees for helpers](#worktrees-for-helpers)), and signing it in stays `gh auth login`. `orochi login` and the desktop sign-in action launch the installed CLI (`claude auth login`, `codex login` or `agy login`). Follow that program's instructions in the terminal or browser. For more agents and account options see [Agent sign-in](docs/agent-sign-in.md). `--sandbox` is `orochi init` with Lima taken care of first: Lima comes from [its release](https://github.com/lima-vm/lima/releases) (pinned, checked against the release's `SHA256SUMS`) under `<data>/toolchain/lima/`, so Homebrew is no longer needed for it; the VM, Incus and the container image follow as `init` makes them. Everything Orochi starts is looked up on its own toolchain, the process's `PATH`, the login shell's `PATH` where the process was started by no shell (a window opened from Finder has none), and `~/.local/bin`, `~/.opencode/bin`, `/opt/homebrew/bin` and `/usr/local/bin`; an agent's own `env.PATH` still replaces all of that.

The presets detect executables on PATH. An existing ACP command takes precedence, and whatever is missing is installed into `adapters/` in the data directory at pinned versions (Codex ACP 1.10.0, Claude Agent ACP 0.77.0). Global installations and the target repository's dependencies are not modified. Installation is from the official npm registry with install scripts disabled, and a completed cache is reused. The CLI itself is passed to the adapter via `CODEX_PATH` / `CLAUDE_CODE_EXECUTABLE`. Explicitly configured env settings are kept.

If a CLI is not on PATH, you can set an absolute path in `command`. The native Claude/Codex executables are identified by the file names `claude` / `codex`. A custom ACP command and arguments are used as-is. Gemini uses its native ACP, and Antigravity uses its ACP executable. For any other Agent, register an ACP command in `[[agents]]`.

Gemini CLI is no longer a preset — Antigravity is its successor — but one still in use works as an entry of its own: `[[agents]]` with `id = "gemini"`, `provider = "google"`, `command = "gemini"`, `args = ["--acp"]` ([Gemini CLI ACP mode](https://geminicli.com/docs/cli/acp-mode/)).

OpenCode is a preset too, **off until you turn it on** with `orochi roster set opencode` (`opencode acp`; the CLI is its own ACP server, so there is no adapter), and it is also the way to run a **local model**: a provider written into OpenCode's own `opencode.json` — LM Studio, Ollama, llama.cpp — shows up over ACP as `lmstudio/…`, `ollama/…` or `llama.cpp/…`, and [policies/opencode.json](policies/opencode.json) prices those as nearly free (nothing leaves the machine and nothing is billed) and OpenCode's `-free` tier as cheap, while their success priors keep them off hard work until the learning has seen them do it. `setup --check` counts such a provider as signed in, since there is nothing to sign in to. A limit or an outage on one of OpenCode's upstreams cools down that model only, never the agent. Run once against the real CLI on 2026-10-16 ([real-validation-20261016-2.md](docs/real-validation-20261016-2.md)).

The four known presets are filled in even when omitted from the configuration file. An explicit entry with the same ID takes precedence, so `enabled = false` excludes one. To control the automatic fill-in and downloads:

```toml
[discovery]
auto_add = true          # if false, use only what is written in [[agents]]
detect = true            # look once a day for ACP agents already installed here; found ones are listed off
auto_install = true     # if false, do not auto-install missing adapters
setup_timeout_secs = 120 # separate from the ACP connection timeout
```

### The roster

Which of each agent's models the scheduler may use is the **roster**: `[[agents]] models`, a list of model IDs as the agent advertises them (case-insensitive, whole) or globs with `*` for a family (`claude-opus-*`), empty for every model it has. Never a bare fragment: Claude advertises `opus` beside `claude-opus-5`, and a fragment that admits one would admit the other. It is a hard gate before scoring, so nothing off it is brought back by a preference, an adviser or the bandit; a model named with `--model` for one run is taken whether it is on the roster or not. `orochi roster show` lists each agent's saved models, reasoning values and modes and marks which models are enabled, `orochi roster set claude opus 'claude-sonnet-*'` writes one by hand (`--off` takes an agent out; no models puts every one back), and `orochi roster suggest` asks an agent to propose one from what each model is for, its price and what each route has measured here, **writes it down as the decision**, and leaves its reasons on the screen; adjust it with `set` afterwards, or look first with `--dry-run`. A proposal names only models the agent advertised, never switches an agent off, and may add up to three preferences to memory as lines Orochi wrote (so they fade unless they hold); what asking cost is recorded as a `roster` run. Both `set` and `suggest` rewrite the configuration file as `orochi config show` prints it, presets included, which is what the window has always done when it saves. Beside each model a **note** says what you want it for, in your words (`[[agents]] notes`, `orochi roster note claude opus design and review`, the field beside the model in the window): the classifier is shown it with the provider's description of the model and names that model as suited to work that fits — and because the note is your word, a model so named goes **before price**, where a mere tilt could never reach past a local model that costs nothing (measured 2026-10-16: a design question read as suited to Opus still ran locally at a tenth of the cost). It stays within the roster and the gates, and the other candidates stay behind it for a retry. A fit read from the provider's description alone remains a tilt (0.35×). The window's Settings page holds the same roster as checkboxes with the note fields, and `/roster`, `/roster set`, `/roster note` and `/roster suggest` are the same from the console, with manual changes applied on the next turn. Disabling an active agent makes Orochi choose again.

Preferences are memory ([Personalization design](docs/personalization-design.md)): `orochi memory --add "Small edits go to the local model"` writes a line of your own, which never expires, and the classifier reads it into `prefer` and `avoid` — a matching candidate costs 0.8× or 1.25×, and neither opens or closes a gate. A rule that must hold, such as a model that may never see this code, is a roster entry and not a sentence.

`orochi agents` / `status` do not download anything. `ready` means ready to connect, and `adapter_required` means the CLI itself was detected and first-time setup is pending. `setup_unavailable` means Node/npm is missing, and `setup_disabled` means automatic installation is disabled. Authentication and ACP connection failures are shown separately by `agents --discover` and at routing time.

`agents --discover` and `--dry-run` prepare the needed adapters, create an ACP process and a temporary session, and retrieve the configuration. The task prompt is not sent. Even when installed, a problem with authentication, execution permissions or ACP compatibility is shown as a failure reason.

## Usage

```sh
orochi "Implement this issue"
orochi -C /path/to/repository "Fix the bug"

# Check the candidates and the reason for the choice without sending the prompt
orochi --dry-run --json "Refactor this module"
orochi --dry-run --offline --json "Refactor this module"
orochi --dry-run --offline --preview-read-only "Review this change"
orochi profiles                # list profiles in application order
orochi extensions              # list skills and plugins with their IDs

# Policy and quota constraints apply even when specifying an Agent or model
orochi --agent claude "..."
orochi --model '<ID obtained from agents --discover>' --reasoning high "..."

orochi status                  # readiness, CLI path and saved usage for all agents
orochi --status                # short form of status
orochi status --discover       # actually connect to check available models and failure reasons
orochi status --json           # also available as JSON
orochi sessions
orochi peers --messages        # agents running in the same repository, and their messages
orochi --peer-name backend "..."  # name in the mailbox
orochi --resume '<session ID>' "Continue by adding input validation"
orochi runs --limit 20
orochi policy status
orochi memory                  # what Orochi remembers about you and this repository
orochi memory --forget r2      # forget one item
orochi collaborate "..." --dry-run   # the team Orochi would derive, printed as a plan file
```

Normal Agent answers go to stdout; routing reasons and verification results go to stderr. `--json` is available for status commands and `--dry-run`. If the task is exactly a subcommand name, separate it as in `orochi -- "status"`.

`status` lists all agents regardless of whether they have run history. It reflects the current installation, enabled/disabled state and cooldown, so even an Agent that succeeded in the past shows that state if it has since been removed or disabled. Plain `status` does not start any Agent, and authentication state is unchecked. `status --discover` prepares missing adapters and checks the connection, showing `connected` and the model list on success, or the reason on failure. The task prompt is not sent, and an Agent in cooldown waits before reconnecting. Saved quota and recent run results can also be checked afterwards.

Exit codes are `0` (completed / completed without verification), `1` (execution, evaluation or configuration error), `2` (CLI argument error) and `130` (interrupted / permission denied).

### Interactive mode

Starting `orochi` on a terminal without a task opens an interactive session. `orochi chat` does the same. The screen, controls and message flow follow the conventions of the [OpenHands CLI](https://docs.openhands.dev/openhands/usage/cli/terminal) ([source](https://github.com/OpenHands/OpenHands-CLI)) and [Claude Code](https://code.claude.com/docs/en/interactive-mode). Both of those are full-screen TUIs, whereas Orochi writes its output to the terminal sequentially.

```sh
orochi                              # start a conversation
orochi -c                           # continue the most recent conversation in this directory (--continue)
orochi --resume '<session ID>'      # continue the conversation from a recorded session
orochi --agent claude               # Agent for the first message and for rerouting
orochi --yolo                       # approve every permission request once each time (same as --always-approve and --permission allow)
```

```text
> Update the notes
  ⎿ codex · gpt-5.6-luna · medium            the chosen Agent (colored per Provider); shown only when the route changes
✻ Inspecting the fixture                    thinking summary (dim italics)

⏺ I'll list the files first.                the Agent's answer; text appears as it arrives and is formatted once a line is complete

⏺ List fixture files: $ ls ✓                while running: a grey line with a spinner; when done the line turns into a green ✓ / red ✗
  ⎿ a.txt … +1 lines                        first line of the result and the number of remaining lines

⏺ Edit notes: notes.txt ✓
  ⎿ Updated notes.txt with 1 addition and 1 removal
      - old line                            diff (red / green)
      + new line

⏺ Plan                                      plan (☒ done; ☐ in progress is highlighted)
  ⎿ ☒ Inspect files
    ☐ Report back

✻ 12s · codex · gpt-5.6-luna · ↑ 10.2k ↓ 1.1k · cache 40%
```

- **Output always keeps flowing upward.** Even when the input box grows or shrinks across multiple lines, or you type the next message during a run, earlier output is never redrawn or overwritten (pinned by a test that reproduces the screen in a pseudo-terminal).
- **The input box is always pinned to the bottom of the screen.** History flows above it and also stays in the terminal's scrollback. The status row below the input box shows the approval mode, the number of queued messages and the work status (`⠹ Working (12s) · esc to interrupt`).
- **You can keep typing during a run.** Pressing Enter puts the message in the queue (`⏸ queued (1): …`), and queued messages are processed in order as soon as the running work finishes. Esc stops the running work and the queue is still sent next; ↑ takes everything queued back into the input, one per line, to edit or drop — as in Claude Code. Unlike Claude Code, a queued message always waits for the next turn: it is not handed to the agent in the middle of the current one.
- **Shift+Tab switches the approval mode.** If the agent provides session modes over ACP (e.g. `default` / `acceptEdits` / `plan` for Claude Agent ACP, `read-only` / `auto` for Codex ACP), it cycles through those; otherwise it cycles through Orochi's own `ask` / `always` / `never`. `/confirm` also changes it.
- **Files and images can be attached.** Paste a path (drag & drop), or write a path after `@` and complete it with Tab; an `[Image #1]` / `[File #1]` tag is inserted in the input box and a list appears below it. Images are sent as ACP `image` blocks and text as `resource` blocks. If the agent does not support them, or the file exceeds 8 MiB, the file's location is sent instead (`resource_link`).
- **Requests are read by a decision model, not by keywords.** Before routing, Orochi asks a decision model — one that answers typed questions with probabilities and writes no text — what kind of work the request is, how hard, and whether it needs a browser, the web or an image, and shows `⎿ classified as bug_fix / normal (212 ms)`. The first conversation or task typed at a terminal, and the window's first-launch dialog, ask in two steps: **where it runs** — on this machine, in the cloud, or not at all — and then **which model** there, the recommended one first and each with what was measured of it here. On this machine the model and llama.cpp's `llama-server` are downloaded there and then into `<data>/decision/`, checked against pinned SHA-256s (lev, kev-4b, Laya, Laya multilingual, Julia-1), and one server is shared by every Orochi process and stops after `decision.idle_secs` unused. In the cloud each model is reached through its own maker's API, never a reseller, with that maker's key, asked for there and then and kept in the keychain: Jev on TypeSafe's API (`orochi decision key typesafe`, or `TYPESAFE_API_KEY`), gpt-6-luna on OpenAI's Decisions API (`orochi decision key openai`, or `OPENAI_API_KEY`); each request's text is then sent to that provider. **lev on this machine** is recommended where the machine has the memory and disk for it; nothing is recommended in the cloud, since which provider sees the requests is yours to choose. The window's **Settings → Decision model** page holds the same choice, to change it later; `orochi decision setup` asks again, `orochi decision use local|cloud|off --model …` chooses without asking, `orochi decision status` shows what is in place, and `[decision]` holds it all. The answer can only raise the difficulty, never lower it; an unsure `general` never replaces a more specific keyword label; and when the decision model cannot answer, the keyword profile stands. Measured on 2026-11-08 on 30 requests in Japanese and English ([Real validation 2026-11-08](docs/real-validation-20261108.md)): kev-4b labelled the kind of work right 25 times where the keyword profile managed 11, in a median 224 ms; lev, measured the next day, managed 26; Laya (English) 18, Julia-1 12 and Laya multilingual 11. The labels compared against were Orochi's own judgement, and 30 requests is a small sample. The local path was run end to end on this machine; the cloud paths (TypeSafe, OpenAI) are tested against a fixture only and have not been run against either provider. Its answers are cached under a salted hash, and none of the request is stored. Asking a coding agent instead, in a lean ACP session of its own before every turn, is still there behind `[classifier] enabled = true`: off by default since 2026-11-08, because a session start was most of what each turn's question cost.
- **Work the design divides asks once, then runs as a team.** When the design step ends by dividing the work into parts that can run side by side, Orochi shows the order and asks, the way Claude Code asks to approve a plan:

  ```text
   ◆ This divides into parts that can run side by side
     alpha ‖ beta → gamma
     2 implementer(s), 3 reviewer(s), integrator
     each part works in its own copy; a verified result is merged back

   ❯ 1. Yes, run the parts side by side
     2. Yes, one agent carries it out here
     3. No, keep the design (esc)
  ```

  `1` runs the parts as a team, `2` carries on with the implementation step in your working tree, and `3` or Esc builds nothing: the design stays in the conversation, and your next message carries on from it. It asks only on a terminal, and `/solo` and `/team` turns are never escalated. While the team runs, Esc or Ctrl-C stops it; the report stays in `<data>/collaborations/<id>/`, so it can be resumed with `orochi collaborate-resume --output <path>`.
- **It remembers, across sessions and across agents.** When you state something that should hold beyond the current task ("keep diffs small", "this project uses pnpm"), it is picked up when a console session with two or more messages is looked back over as you quit (`looking back over this session · Esc skips`; a decision model writes no text, so a new line needs an agent, once per session), or in the same call when the agent classifier is on (`⎿ remembered: keep diffs small`), and from then on it opens every new agent session, whichever agent is chosen. Notes are plain Markdown in `<data>/memory/`: one file per repository, plus `USER.md` for what you say holds for every project. Lines you write yourself never expire; a note Orochi heard once expires after 90 days, one heard again after 180. `/memory` lists them, and `/memory forget r2` removes one. A `MEMORY.md` inside the repository is never read, no agent can write memory, and routing advisers never see it. Automated tests only.
- **Say which agent you want for a kind of work.** "Use Fable for design", said once or written into memory, makes matching candidates cheaper for that kind of work: `⎿ classified as architecture / complex · you prefer fable`. It only tips a close call (cost × 0.8, Orochi's own heuristic): a candidate that fails a capability, quota or success-floor gate is never brought back. It matches a name fragment, so it survives model updates.
- **Orochi decides the sequence of steps for every kind of task.** By default one session carries a request from start to finish, and its agent divides the work only when it finds parts that are long and touch different files. A large change is then read once by a fresh session, whose findings go back to the session that wrote it. Separate steps run when you ask for a team (`/team`) or choose the `thorough` level. Research, analysis, documents, planning, creative work and reviews are eligible too: their steps are shown as e.g. `plan → research → review` or `plan → write → review`, while software work uses `design → implement (→ review)`. Each step chooses its Agent and model separately, using the original task's difficulty and capabilities as its starting point; added workflow instructions cannot erase that classification. The classifier can recommend a model suited to that particular phase, subject to the existing cost and quality gates. Software implementation after a design can use the policy for one lower difficulty; research, writing and other substantive work keep their difficulty. Each step's answer is handed to the next, and follow-ups continue in the session that carried out the work.
  - Planning and checking are read-only. Review checks the requested deliverable, evidence, reasoning, coverage and acceptance criteria, as well as software checks when relevant. If execution did not finish normally, a review is added, and only if the review answers `VERDICT: fix` is one more correction step added — just once.
  - `/team <task>` forces the three steps, and `/solo <task>` forces a single run.
- **Ask for a number of agents, and that many are started in the same process.** A request like 「5人くらいのエージェントでディスカッションして」 ("have about five agents discuss this") makes Orochi **start that many Agent sessions concurrently within one process** (up to 6 seats). The seats are assigned **different perspectives**, such as `facilitator` (moderator) + `skeptic` / `architect` / `simplifier` / `operator` / `advocate`. For a discussion-only request, **every seat is read-only**, and the repository is not changed. Orochi does not have an agent run the `orochi` command to launch a separate process (this is also explicitly forbidden in the prompt).
- **A large request gets a second seat beside it.** For a request judged to involve design changes, to be large in scale, or to be long-running, Orochi starts **another Agent session concurrently in the same process** beside the worker. The seat's name and role are determined from the task (`architect` for a request that changes structure, `researcher` for an ambiguous request, `reviewer` otherwise; the worker likewise becomes e.g. `implementer` / `fixer` / `migrator`). The second seat **only reads**: Orochi refuses tools that change files, so there remains a single working tree and no conflicts. The two talk over the mailbox (the instructions Orochi adds are in English, but it tells them to **write both their answers and their messages to each other in the same language as the request**), and that conversation flows straight into the chat display (which also shows which Agent and model occupies each seat, as in `⎿ reviewer test · astra-test`). **Each seat is assigned a different Agent and model.** An (Agent, model) combination used by another seat is removed from the candidates (the same one is used only when there is no other choice), so the same model is not lined up twice. When the worker finishes, the second seat ends too. When **the request itself asks for collaboration**, as in 「エージェント同士で相談しながらやって」 ("do it with the agents consulting each other"), it gets 2 seats regardless of scale. **Seats last for that turn only**, so asking to continue a discussion re-seats the same number of agents (the previous turn's content is carried over). `/solo <task>` fixes it to one agent.
- **When the conversation outgrows its model, it chooses again.** A conversation continues with the same Agent and model, but if a request becomes heavy enough that **that model would not have been chosen in the first place** (it does not reach `scheduler.required_success`), the pin is lifted for that turn only and the route is chosen again (`⎿ this needs more than the model in this conversation · picking again`). Design changes and large requests are split into steps, so they are re-chosen there as well.
- **When a strong model is avoided because of usage limits, it says so.** A model with low remaining quota gets a higher selection cost, so it may give up its place as first choice. In that case one line is left, such as `⎿ fable is close to its limit here; using sonnet instead`.
- **A missing capability is handed to an Agent that has it.** If image generation (`image`), browser operation (`browser`) or web search (`web`) becomes necessary mid-conversation and the Agent in charge does not support it, an Agent that does runs that one request only, and the conversation itself returns to the original Agent (the result is passed on to the original Agent with the next request). Capabilities are declared with `image` / `browser` / `web` in `[[agents]]`; Orochi's own browser counts as every agent's `browser` while it is on (not for a sandboxed agent or an adviser). Even when an Agent is specified with `--agent`, this hand-off takes precedence when a capability is missing.
- **Agents running in the same repository share resources.** An Agent (account) in use by another participant (not only Orochi in a separate process, but also another seat in the same turn) has its selection cost multiplied by 1.4, lowering its priority. If there is no other choice, it is used anyway. The instructions to agents also state explicitly that "when you need the same file, account or tool, consult first and decide the order".
- Exchanges with other Orochi instances running in the same repository (in separate processes or separate worktrees) are shown in chat form. **Participants are per Agent session**, so multiple Agents driven by one Orochi (the steps of `/team`, or the roles of `collaborate`) also know about each other and can send messages. Only sessions that actually started work are registered as participants; sessions opened to retrieve the model list are not.
- It shows **which Agent and which model** each participant is using. You can see this in a message's header (`✉ backend (codex · gpt-5.6-luna) → frontend`), in the `/peers` list, and in the result of `list_peers` (`agent` / `model`).

```text
● backend joined · ~/dev/app-worktree · feature/api · codex / gpt-5.6-luna
✉ frontend (this session) → backend  12:03
  ▎ The list endpoint now returns 201 for creates.
✉ backend → frontend (this session)  12:03
  ▎ Understood, I will update the client.
○ backend left
```

  Each peer gets its own color, and your own session is shown in the brand color. Joins and departures are shown as well. Messages that arrive while you are typing are shown together right after you send, so the input line is not broken. When your own Agent uses a mailbox tool, a status such as "Messaging another agent" is shown instead of a tool line. `/peers` lists the Agents currently running. Nothing is shown when `[mailbox] enabled = false`.
- **Background agents.** The agent leading a console turn may start helpers with the mailbox's `start_agent` tool — the one tool only a lead is offered. Orochi decides (at most `roles::MAX_SEATS` agents on a conversation, and only where a helper session is worth what work like this costs) and routes each one itself; the lead cannot pick the model. A helper reads everything and changes nothing unless the lead asked for `write: true`, in which case it works in a Git worktree of its own (below); it works past the lead's turn, and its report comes back to the lead as a turn Orochi writes — several that end while the lead is busy come back together. The console shows `● 2 background agents launched` with each helper's title, `✻ Waiting for 2 background agents to finish` at the prompt, and a finish line with the route and time for each. ↓ at an empty history lists them (`x` stops one, Enter shows what it has said so far), and Ctrl-X Ctrl-K twice stops them all, as in Claude Code; Esc stops only the lead. A helper that wants to run a command is asked about by name (`· from the spec agent`), whatever the approval mode; edits stay refused. Designed in [Supervising Background Agents](docs/supervision-design.md); **automated tests only** — whether real agents delegate sensibly is unverified.
- **An organization of leads.** A lead may hire leads, which hire reports of their own, to a depth, headcount and fan-out set in `[org]`; each role (`[[org.roles]]`: instruction, writes, lead, `may_hire`) is data, so a company's chart is configuration. A report's worktree is cut from its lead's worktree and merges back into it, so only the lead in the user's tree writes the user's tree; a report's result reaches its lead as a message. Off by default (`org.enabled = false` keeps today's flat team). Designed in [The Agent Organization](docs/org-design.md); the first two levels run against the mock agent in `tests/cli_e2e.rs` (**automated tests only**: no real CLI has run a hierarchy yet).
- **The lead as manager.** The lead of a console conversation also keeps the team's plan (`set_plan`, shown by `/work`), sees everything at once (`list_work`: helpers, worktrees and what they changed, merge trials, the worktrees other conversations run in this repository), stops a helper (`stop_agent`), and never merges a helper's worktree itself: it asks Orochi with `merge_trial`, which merges the worktree against the working tree as it is now in a worktree of its own (`git merge-tree`, Git 2.40 or newer), runs the project's checks there and reports files changed, files both sides touched, conflicts and check results as a turn of its own — `resolve = true` puts a helper in that worktree to clear the conflicts — and then `apply_merge`, which under `manager.apply = "ask"` (default) asks the user in the console, as a `prompts` row for a client, and under `"auto"` writes a clean trial whose real checks passed on the lead's word alone. The apply re-snapshots the tree, tries once more if it moved, and writes only the merged difference; HEAD, the branch and the index are never touched, and an applied trial closes the helper's worktree and its own, as `finish_workspace` does: no worktree outlives the conversation. Between turns the lead's name stays in the room as an inbox the console reads, so a helper's question wakes the lead (held a minute, at most three wakes per helper) instead of waiting for the user's next message; and a host or `--continue` resumes the recorded session, with the plan and the trials, rather than opening the agent cold. Designed in [The Lead as Manager](docs/manager-design.md); run once against the real CLIs ([real-validation-20261016.md](docs/real-validation-20261016.md)): a Codex lead and a Claude lead each planned, delegated, trialed and applied with no tool named to them, and a conflict with the user's own uncommitted edit was resolved by a seat in the trial's worktree and applied after the lead's review. `ask` answered from a client, a restarted host resuming with its plan, and the project in its sandbox (container mode with Codex inside, runner mode with Claude here and its tests through `sandbox_exec`) were run too; the console's own `ask` dialog is **automated tests only**.
- **Residents and routines.** A *routine* wakes a conversation by itself on a schedule written in words (`daily at 08:00`, `weekdays at 09:00`, `every 2h from 09:00 to 19:00`, `in 90m`, `cron 0 8 * * 1-5`; local time) or when a command's output changes (`orochi routines add <thread> --watch "gh run list" --every 15m`). One *keeper* per machine (`orochi keeper status`) keeps time and writes an ordinary queued turn with `origin = routine`; a missed time runs once if it is recent. A routine's turn has nobody at the keyboard, so **nobody in it writes**: it is still a team where the work calls for one (the same read-only seats beside the lead a message would get, in one turn, with no design → implement split), with approval as its conversation has it and, where that is ask, an unanswered question declined after `routines.ask_secs`; it never writes the user's tree. A *resident* (`orochi resident new <name>`) is a pinned conversation with a folder of its own whose notes (`NOTES.md`, kept by Orochi from the `<notes>` block it ends a reply with) are all it carries between wakes. A resident or a routine's own turn may ask to be woken later with the mailbox's `schedule` tool, which Orochi bounds (no more often than hourly, five per conversation, ending after 30 days unless kept). Bounded by `[routines]` (a daily token budget, a floor on how often). What a routine finds reaches the user as a *notice* — a row first, then this Mac's notification centre and, if the user turned it on and gave a key, a push to the paired phones through OneSignal at the level they chose (`[notify]`, `orochi notify test`); the keeper can start at login as a user LaunchAgent (`orochi keeper login on`, off by default, no root). There is no page of routines: on the desktop's Assistant page and the phone's Assistant tab the person asks for one, allows what the agent proposes, asks it to pause, resume or stop one, or pauses the resident; a routine whose turn fails three times in a row pauses itself and says so once; the settings for all of it are in the desktop's Settings. Designed in [Resident Agents](docs/resident-agent-design.md); **tested against the mock agent and a mock push server only** — no real agent CLI, OneSignal app or device has run it (§22 there lists what is and is not built).
- **Folded lookups and `/model`.** Reads, searches and fetches in a row are drawn as one line (`Searched for 1 pattern, read 3 files`) while it is still the last thing on screen. `/model agent[/model] [effort]` pins what the next messages are routed to and `/model auto` hands the choice back, as Claude Code's `/model` does; the desktop window's route and effort chips send the same thing.
- **Inside an agent host.** Run in an Orca terminal pane, the console tells Orca what it is doing — working, waiting on a permission question, done, the lead's model and running tool, and the agents seated beside it — with Orca's `OSC 9999` report, so Orca's sidebar shows the pane the way it shows a Claude Code pane. It never sends the request or any reply. The hooks Orca installs into Claude Code and Codex are silenced in every session Orochi launches, which would otherwise each report themselves as the pane's agent. `[console] host_status = false` turns the report off. Read from Orca 1.4.215's own code; how Orca draws it is **unverified** against a running Orca ([design](docs/supervision-design.md) §8).
- Colors are fixed per role. The logo, prompt, spinner and the in-progress item of a plan use the brand color; Agent answers are blue, success green, failure red, warnings and permission requests yellow, and supplementary information grey. Markdown headings, bold, `code`, code blocks and bullet lists are colored too. No color is used when `NO_COLOR` is set or when output is not a terminal.
- **The default for permissions is automatic approval (auto).** By default, interactive mode automatically answers an Agent's permission request with a one-time approval. To stop and have you confirm, use `--permission ask` or `/confirm ask`; to deny everything, `/confirm never` (if the configuration sets `scheduler.permission` explicitly to `allow` / `deny`, that is used instead. The default for a one-shot run `orochi "task"` remains `ask` as before). Every conversation starts this way, whoever opens it: the window, the phone, Orochi Brain, a resident, and the routines that wake one. It holds for every agent, because Orochi itself answers the request; an agent that writes also runs in its own full-access mode where it has one (Claude's `bypassPermissions`, Codex's `agent-full-access`). A seat that is there to read still changes no file, and an agent's question to you is still yours to answer.
- When confirmation is needed, **the input box is replaced in place by the confirmation screen**, with Claude Code's choices: `1 Yes` / `2 Yes, and don't ask again this session` / `3 No, and say what to do instead (esc)`, by number key (`y` / `a` / `n` also work) or ↑↓ and Enter. Once you answer, it returns to the input box, and only one line, `⏺ <tool name> → allowed once`, remains in the history.
- **Orochi's own mailbox tools (`orochi-mailbox`) are not confirmed.** They only contact other Agents and touch neither files nor commands. The exchanges appear in the chat display. If no other Agent is running, `read_messages` returns immediately without waiting.
- If you deny, the work for that message stops, as Claude Code stops the turn on a No without a comment: the agent is cancelled rather than left to find another way to do the same thing. Give a different approach in the next message.
- Agents that are not installed are not shown. Only Agents that are actually unusable, e.g. due to an authentication failure, are warned about, once per session. When a failure has no known kind, the warning includes the cause the agent reported.

Differences from a normal run:

- Input is sent as-is. The normal run's task execution and verification preamble is not added.
- The Agent and model are chosen on the first message, and from the second message on, that session is loaded with `session/load` and continued. The pinned versions Codex ACP 1.10.0 and Claude Agent ACP 0.77.0 advertise `loadSession` in their source. For an Agent that does not support `session/load`, the conversation so far (up to about 32 KiB, in memory) is passed as context to a new session with the same Agent and model.
- Checks (evaluation) run only if files changed during that message. In a git repository this is determined from the files git tracks; elsewhere, from the size and modification time of files excluding `.git`, `node_modules` and `target`. A message with no changes is recorded as unverified (`partial_success`) and never counts as a verified result. What you do next labels it weakly instead: carrying on after reading the answer counts slightly for its route (0.2), and `/reroute` counts against it (0.3). Stopping a turn with Esc labels nothing by itself; only a `/reroute` after it does. These weights are Orochi's own heuristic, and `orochi calibrate` reports them apart from verified outcomes.
- If a check fails after the Agent has finished its answer, the work is not handed over to another Agent automatically. The result is shown and it returns to waiting for input. An error in the middle of an answer, such as a usage limit, switches to another candidate as usual.
- A failed chat session can hand off to another agent even on a follow-up. The replacement gets its own model, effort, mode and permitted tools. A one-shot `--agent` constraint remains binding. `/reroute` changes the next route while keeping the conversation.
- An authentication failure asks for `/login`. Once signed in, continue the conversation. The interrupted request is never resubmitted by the login command. Cancellation, refusal, denied permissions and turn limits stop the turn.
- The repository lock is held only while a message is running.
- Conversation history belongs to the local activity store. The separate telemetry database records execution metadata. Sign-in inputs are handled by the agent in a terminal.

| Input | Action |
|---|---|
| `/help` | List of commands and shortcuts |
| `/new` (`/clear`) | Discard the conversation and route the next message afresh |
| `/resume` (`/history`) | List recent conversations in this directory. `/resume <number or ID>` resumes one |
| `/reroute` | Reroute the next message while passing the conversation as context |
| `/confirm` (`/permissions`) | Show or change the policy for answering permission requests (ask / always / never) |
| `/team <task>` | Run design → implement → review in order, choosing a different Agent for each step (`/collaborate` is the same) |
| `/peers` | Other Agents running in the same repository, with their working directory, branch, route and status |
| `/status` | Working directory, the continuing Agent, model and session, and the answering policy |
| `/memory` | What Orochi remembers about you and this repository. `/memory forget <id>` removes one item |
| `/roster` | Which of each agent's models may be used, with what each last advertised here. `/roster set <agent> <models…\|off>` changes it and writes the configuration; `/roster suggest` has an agent propose one and keeps it. Either applies when an agent is next chosen (`/reroute`, or a new conversation) |
| `/login [agents…]` | Handle pending sign-ins or name several agents to sign in through one terminal. `/login --all` includes installed native CLIs on the roster. |
| `/mcp` | The MCP servers agents here are given and where each stands (signed in, pending approval, rejected). `/mcp login <name>` signs in through a browser, or by pasting back the address it ended up at; `/mcp logout <name>` forgets the token |
| `/exit` (`/quit`) | Quit |
| Typing `/` | Matching commands are listed above the input; ↑↓ select one, Tab or Enter takes it |
| Tab while typing `@` | Complete a file name and attach it |
| Shift+Tab | Switch the approval mode (auto → ask → never) |
| ↑↓ | Input history for this session (while command candidates are listed, ↑↓ moves through them; while messages are queued during a run, ↑ takes them back into the input) |
| `\` at end of line + Enter | Insert a newline and keep typing. A multi-line paste becomes one message |
| Esc during a run | Stop that work (including the request's classification). What you typed stays in the input, and queued messages are sent next |
| Esc twice at the prompt | Clear what you typed; ↑ brings it back. Esc never quits |
| Ctrl-C | During a run, stop it (what you typed stays). Otherwise clear the input; a second press quits |
| Ctrl-D | Delete the character after the cursor; on an empty line, a second press within 0.8 s quits |
| Esc in a question | Close it: No on a permission request, keep the design on the team question |

These keys follow Claude Code ([interactive mode](https://code.claude.com/docs/en/interactive-mode), [permissions](https://code.claude.com/docs/en/permissions)); where OpenHands CLI differs — its Ctrl-C asks to quit instead of stopping the run, and its agent carries on after a rejected action — Orochi follows Claude Code. Keys typed during a run edit the input line as usual, and Enter queues. When stdin is not a terminal, `orochi` without a task shows help as before. `orochi chat` processes each line of standard input as one message. In that case output is produced without decoration, thinking or in-progress lines, permission requests are denied, and input lines are not used as answers to permission requests.

Line editing and screen control are implemented in-house (`src/chat/term.rs`). The bottom rows are pinned with the terminal's scroll region (DECSTBM), and input reads keys directly in raw mode. It does not switch to a full screen (alternate screen), so history stays in the terminal's scrollback. On exit, the scroll region, bracketed paste and termios are restored. Even when several characters arrive at once, as when committing Japanese input, none are dropped.

With a mock ACP fixture and a pseudo-terminal (pty), the following were confirmed: the input box pinned to the bottom, typing and queueing during a run, Shift+Tab switching, image and file attachments, incremental display and formatting, tool line updates, diffs, plans, arrow-key operation of the permission panel, display of inter-agent messages (both while running and while idle), `/peers`, session continuation, `/reroute`, `/new`, interruption with Esc, Tab completion, Japanese input, and narrow terminals. With the real Claude / Codex, one conversation was held on the version before the change, and a problem was confirmed where a check failure was handed over to another Agent. Verification of the version after the change against the real CLI has not been done yet. OpenHands' command palette, the conversation-history and plan side panels, output folding, and Claude Code's input frame and bottom status line are not implemented in the sequential output approach.

### Work that takes hours

`/level persistent` (or `--level persistent`, or saying "carry this through to the end") keeps the team at a request until everything asked is done: the lead keeps a plan, Orochi wakes it while a step is open, and a model's own level for long work is used where it has one (Codex's `persistent`). You do not have to choose it. At `Auto` (`standard`, the default) a request for a whole product, app or system — built from nothing, or grown from a prototype into a finished one — is taken this way by itself, as is a new project's first turn, where a decision model is chosen to read requests; a fix, a feature or a question is not. The level goes back to `Auto` when that work ends, what you say before then is added to it, and "continue" after a stop carries it on. A level you choose stands.

Any request that runs long is watched while it runs, at every level but `light` — "long" is the time it has taken, so work that ends within the wait is never looked at:

- **Another agent looks it over** every `scheduler.check_secs` (1200, the first look that long into the request; 0 never looks): a read-only seat is given the request, the plan as it stands and the files changed, and judges whether the work is heading where the request asks. It speaks only where something is going wrong, to the lead, and that message reaches the turn the lead is in — on any agent whose adapter takes messages mid-turn, otherwise when the lead next reads its mail. Its end wakes nobody.
- **Where the work stands is written down by Orochi**, at each look: minutes in, steps of the plan done, files changed. Every tool call, plan and message is in the conversation as it happens, whatever the lead records.
- You can say something at any time; it is handed to the running turn the same way.

This is the console's doing — a terminal session, the window and the phone; a one-shot `orochi "…"` below the persistent level and `collaborate` are not looked over.

A turn is stopped only for silence (`persist_idle_secs`, 15 minutes with no tool call open) or at `persist_total_secs` (8 hours).

### Between two messages

The agent that answered stays running for `scheduler.keep_warm_secs` (600; 0 ends it at once), so your next message does not wait for it and its MCP servers to start again. It is started afresh when anything it was started with has changed (the approval mode, the model you pinned, the MCP servers), and it is not kept when one of its tools left something running or it used a browser, a simulator or an emulator. How much each account has left is read behind your message rather than before it. Measured on Claude Code with three short questions, one run each: the second and third were being worked on after 1.2 and 0.9 seconds, against 15.5 and 24.6 before. The first message of a conversation still waits for the agent to start; other agents have not been measured.

### What is left running

Orochi gives back what nobody uses any more, and says what it still holds under **Settings → Resources** and in `orochi resources` (`orochi resources stop <id>` ends one of them): the agents, the decision model, the browser, simulators it booted, and what an agent left behind, such as a development server started with `nohup … &`. Something left behind ends once its conversation has been quiet for `resources.left_secs` (3600; 0 keeps it for good) and nobody is connected to it, or `resources.tight_secs` (600) while the computer is short of memory; the agent is told with your next message. An app an agent opened is listed and never closed by Orochi, since it may hold work that is not saved. Everything kept only for speed is let go of sooner when memory is short, and an agent that would be started then waits until others have finished, for `resources.wait_secs` (600; 0 never waits) at most, what you asked for yourself first and for a fifth of that; the conversation says that it waits, and nothing that runs is stopped for it. An agent that has come to hold more than `resources.agent_mb` (3072; 0 never looks) with what it started is not kept between two messages: it ends with its turn and the next message goes on in the same session; while it works and memory is short it is told what it started holds, so it can end what the work no longer needs. Agents, what they build and test, and the checks run at a lower priority than your other programs, so they use the processor that is left over.

### Permissions

The default is `ask`. ACP `session/request_permission` is shown, and an approval selects `allow_once`. Without a TTY, requests are denied.

```sh
orochi --permission allow "..."  # automatically answer ACP one-time permission requests
orochi --permission deny "..."
```

Orochi is not an OS sandbox. The Agent's own tools, authentication, sandbox and approval settings also apply. Operations for which the Agent does not ask permission over ACP cannot be mediated by Orochi. Orochi does not advertise client-side filesystem/terminal capabilities, and uses the Agent's native tools.

### Configuration

The default configuration file is `$XDG_CONFIG_HOME/orochi/config.toml`, or `~/.config/orochi/config.toml` when that is unset.

```sh
orochi config path
orochi config init
orochi config show
orochi --config /path/to/config.toml --data-dir /path/to/data "..."
```

`OROCHI_CONFIG` / `OROCHI_DATA_DIR` can also change these. Configuration inside a repository is never loaded automatically as run configuration. A sample is in [examples/config.toml](examples/config.toml).

```toml
[[agents]]
id = "codex"
provider = "openai"
command = "codex-acp"
args = []
enabled = true
browser = false
web = false
# [agents.lean]                                   # how a bare question (the classifier's) is asked of this agent;
# meta = { systemPrompt = "{instruction}" }       #   unset: what Orochi knows about the command. `meta` goes on
# env = { ACME_SYSTEM_MD = "{instruction_file}" } #   session/new as `_meta`, `env` on the launch (see docs/adaptive-routing.md)

[scheduler]
required_success = 0.7
routing_confidence = 0.8
max_attempts = 3
follow_ups = 2               # how often in a row Orochi Brain goes on with a conversation whose turn failed; 0 = never
answers = 20                 # how often, since your last message, Orochi Brain may decide what an agent stopped to ask you; 0 = never
answer_secs = 300            # how long such a question waits for you first (at most 60 at the persistent level)
unfinished = 3               # how often in a row work a turn ended without doing is carried on (0 = never)
discovery_timeout_secs = 30
prompt_timeout_secs = 1800   # how long an agent may say and do nothing before its turn is stopped; a turn still at work is not cut off
permission = "ask"
```

```toml
[decision]
backend = "local"     # local | cloud | off; unset, the first interactive run asks
model = "lev"         # default; `orochi decision status` lists where each one runs
# endpoint = "https://…/v1/systemone"   # another System One server (https, or http to this machine)
# api_key_env = "MY_KEY"                 # read instead of the provider's own variable
idle_secs = 1800      # the local server stops after this long unused

[classifier]
enabled = false       # default since 2026-11-08; true asks a coding agent in a session of its own
# agent = "claude"    # default: whichever agent has answered fastest here, within one agent's worth of time
max_cost_share = 0.25 # skip asking when it would cost more than this share of what work like this costs
lean = true           # default; the session opens with the classifier's instruction and nothing of the agent's own

[browser]               # a browser the agents drive (docs/conversation-tabs-design.md §3.5); run by hand against a real Google Chrome on macOS, not yet on Linux or Windows
enabled = true        # default, with a Chrome or Chromium on this machine: each agent session gets the browser_* tools (a browser context of its own) and is told to use them; false turns it off
allow = ["localhost", "127.0.0.1", "[::1]", "*.localhost"]   # where an agent may take it; the default is this machine only
deny = []             # always refused, whatever `allow` says
# chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"   # default: a Chrome or Chromium found on this machine
agent_evaluate = false  # true lets an agent run its own script in a page, which no host list then bounds
engine = "chromium"   # default on macOS (2026-12-31): Google's own Chrome, which Orochi downloads from Google into <data>/toolchain/chrome, checks by Google's code signature and looks at again once a day (not Chrome for Testing: only the signed release has passkeys); a Chrome already on the machine is used until it is in. "servo-only": Servo alone, no Chrome started (the default elsewhere; a saved "servo" is the old default and reads as today's). "auto": Servo where found, Chrome otherwise
share_logins = true   # default: Servo's tabs and agents' sessions keep and share their sign-ins (cookies) in <data>/browser/servo/logins.json (0600), so a login made once is not asked for again; false: an agent's session starts signed out. An agent can still reach only the hosts in `allow`
# servo = "/path/to/orochi-servo"   # default: <data>/toolchain/servo/current/orochi-servo, then beside this executable

[browser.remote]        # the person's tabs on a paired phone's browser (docs/servo-browser-design.md §6); off, and not run against a real phone
enabled = false
bind = "127.0.0.1"    # loopback, or a Tailscale address (100.64.0.0/10); anything else needs insecure_lan = true, because the link is then not encrypted
port = 0              # 0: a free one, remembered in <data>/browser/remote.json
insecure_lan = false
device_days = 30      # a paired phone unused this long is forgotten

[memory]
enabled = true        # default
user_chars = 1500     # budget for USER.md in each new agent session
repo_chars = 2500     # budget for this repository's notes

[manager]
enabled = true        # default; the lead of a console conversation manages its team
apply = "ask"         # who approves a merge into the working tree: "ask" the user, or "auto" for a clean trial whose checks passed
review_lines = 400    # a complex change of at least this many lines is reviewed once by a fresh session (never plain work); 0 = never
```

Specifying `agents` replaces the default 4 entries. Multiple custom IDs can be registered. If an Agent can use a browser or web search, declare `browser` / `web` explicitly. These two items are not inferred from ACP's standard capabilities alone.

### Where things are kept

Three things Orochi keeps can be large, and each can be put on a disk of your choosing: helpers'
worktrees (`[workspaces] root`, a template filled in per repository — `{repository}` its path,
`{name}` its folder name, `{hash}` a short digest of its path; a folder naming none of them gets
`{name}-{hash}` added; default `{repository}/.orochi/sessions`), a decision
model run on this machine with llama.cpp (`[decision] models_dir`; default `<data>/decision/`),
and the sandbox VM, which holds Incus and every sandbox's disk (`[sandbox] lima_home`, passed to
every `limactl` Orochi runs as `LIMA_HOME`; default Lima's own `~/.lima`). The window's
**Settings → Storage** page shows each with the free space where it is and a folder picker, and
`orochi places` does the same from a terminal:

```sh
orochi places                               # where each one is, free and used space
orochi places set models /Volumes/Big/orochi-models
orochi places set worktrees '/Volumes/Big/worktrees/{name}' 
orochi places reset vm                      # back to the default
```

A place must be an absolute directory Orochi can create and write in. **Nothing already there is
moved**: a worktree open in the old place stays and is still found, closed and pruned there; a
model downloaded to the old place is downloaded again when it is next used (and a server running
from the old place is stopped); a VM made under the old Lima home stays there, so moving the VM's
home while a VM exists is refused unless asked for outright (`--force`, or confirming in the
window) — the new place starts without one. A sandbox can mount only what the VM mounts
(`sandbox.mounts`), so worktrees put outside them cannot be sandboxed. Automated tests only
(`tests/places.rs`).

### Sandboxes

A project can run its agents and checks in a Linux sandbox of its own instead of on this machine, with a Docker daemon inside it (so `supabase start` runs there). One Lima VM holds Incus; each project is an Incus system container (or VM) made from a golden image. The project's directory is mounted into its sandbox **at the same path**, not copied, so switching a project between the sandbox and this machine moves no file. Orochi itself stays on this machine: only the agent process (over `incus exec`, whose stdio carries ACP) and the evaluator's checks start inside. Designed in [Per-Project Sandboxes](docs/sandbox-design.md).

```sh
orochi init                           # install missing Lima, prepare Incus in the VM, build a missing container image
orochi init --host-only               # defer the image's downloads
orochi sandbox up                     # create/start the Lima VM and prepare Incus in it (installs missing Lima)
orochi sandbox image                  # explicitly rebuild the golden image
orochi sandbox create                 # this directory gets a sandbox; its runs now go inside
orochi sandbox mode host|runner|container|vm  # switch where this project's agents and runtime run
orochi sandbox exec -- npm test       # run a command in this project's sandbox
orochi --sandbox=host "task"          # one run here, whatever the project's mode
orochi sandbox ports                  # what listens inside, and http://<port>-<project>.localhost:1355 for each
orochi sandbox focus [--watch]        # this project's listening ports at 127.0.0.1, as its tools print them
orochi sandbox enter | status | snapshot | restore <name> | reset | rm | gc
```

The desktop's **Sandboxes → Initialize sandbox environment** runs the same `orochi init`
in a background job, with its progress and errors shown in the window. On macOS, missing
Lima is installed using Homebrew ([Lima's installation instructions](https://lima-vm.io/docs/installation/));
Incus is installed inside the Lima VM, using the existing host setup script. `orochi setup
--sandbox` (and the desktop's Setup) installs Lima itself under Orochi's data directory; `orochi
init` alone falls back to Homebrew for it and reports how to install that if neither is there. Existing Lima
and golden images are reused, and an incomplete setup can be retried. `config init` only
writes configuration; ordinary CLI or desktop launches do not install dependencies.
On Linux, initialization installs and prepares local Incus using administrator authorization.
Windows uses the PowerShell launcher and WSL2 for the CLI, desktop and Incus.
See [Linux and Windows setup](docs/platform-setup.md) for installation, authorization,
storage differences and validation limits. Explicit custom Incus commands and remote hosts
are reused; prepare remote hosts with `orochi sandbox host-script` first.
The default container image is prepared automatically; the optional VM tier still uses
`orochi sandbox image --vm`.

**Four places a project can run** (`sandbox mode`, or the desktop's new-project question):

| Mode | The agent | Tests, servers, Docker, Supabase |
|---|---|---|
| `host` | on this machine | on this machine |
| `runner` | on this machine, signed in as it is here, with this machine's MCP servers | in the project's sandbox, through the `orochi-sandbox` MCP tools the agent is given (`sandbox_exec`, `sandbox_start` / `sandbox_logs` / `sandbox_stop`, `sandbox_ports`) and a note telling it to use them; Orochi's checks run there too |
| `container` / `vm` | inside the sandbox | inside the sandbox |

`runner` keeps each project's runtime apart (no two Supabase stacks or port clashes) with nothing to sign in again; the agent itself is not contained, and what its own shell runs still runs here, which is why it is told which tools to use. `container` / `vm` contain the agent too.

**The VM is there only while it is used.** It powers itself off after `sandbox.vm_idle_minutes` (30; 0 keeps it running) once no agent's work is alive and nothing is connected: *use* is any process in any sandbox that Orochi started or that one of those started (an agent, its tools, a check, `enter`'s shell, and work an agent left running in the background after its turn, which it does not kill), an Incus operation in progress (an image being built), or a connection from this machine through the gateway or a focused port. A sandbox that merely runs (Supabase idling) is not use, and when the check cannot tell it counts as use. Orochi starts the VM again (about 15 s) when a run in a sandboxed project, or any `orochi sandbox` command that needs it, finds it stopped; looking (`status`, the desktop's screen) never starts it. `orochi sandbox status` says what keeps the VM up (`in use: agent work in demo (claude-agent-a, node)`) or how long it has been unused.

**Sandbox credentials** depend on the agent and its documented headless mode. `orochi sandbox auth` shows the configured sources by name. See [agent sign-in](docs/agent-sign-in.md) for the distinction between a local CLI and sandbox execution.

- Codex uses `~/.codex/auth.json` when configured. Orochi synchronizes declared files before and after a run, keeping the host's copy if both changed.
- Claude Code handles the local login itself. Use an Anthropic API key or a supported cloud provider for headless use. Orochi excludes the Claude subscription OAuth variable and credentials file from sandbox synchronization.
- Gemini CLI can use its cached sign-in, gcloud ADC or documented environment variables. Antigravity can use a Gemini API key with its Gemini model provider.
- Other agents declare `sandbox_files` and `sandbox_env`. Variables come from `orochi sandbox secret set NAME`, the agent's `env` or the environment and reach the agent through a `0600` file in sandbox memory.
- **Local models** on the host are reachable through `sandbox.host_ports` (Ollama 11434 and LM Studio 1234 by default).

**Reaching services needs nothing set up on this machine and never root.** Every sandbox's HTTP services open at `http://<port>-<project>.localhost:1355` (Supabase Studio in project `demo`: `http://54323-demo.localhost:1355`), all projects at once: browsers and curl resolve `*.localhost` to the loopback address themselves, Lima forwards the VM's gateway port, and the gateway (`src/sandbox/gateway.py`, inside the VM) passes each request, WebSocket upgrades included, to `<project>.sbx:<port>`. For anything that is not HTTP (a database port) or a service bound to `127.0.0.1` inside, `focus` puts one project's ports at `127.0.0.1` as its tools print them.

The desktop window asks where a new project runs (this Mac, a sandbox container or a sandbox VM) before its first thread, and its **Sandboxes** screen (account menu) does everything above: set up and stop the VM, build the image, switch a project between here / container / VM, focus, snapshot, reset and delete, with each operation's output. An operation there is the same `orochi sandbox …` command run in the background (`src/sandbox/jobs.rs`, output under `<data>/sandbox/jobs/`). A thread in a sandboxed project says so in its header. Shared VM credential directories persist across sandboxes. The host's interactive login and the headless agent may need different credentials. Verified on a real Lima VM on 2026-09-30 for the host, the image, Docker and Supabase inside a project's sandbox, focus, and a full run with the fixture agent ([record](docs/real-validation-20260930-2.md)); the gateway on 2026-10-01 with Supabase and a second project at once ([record](docs/real-validation-20261001.md)); the VM stopping itself and starting again on use the same day ([record](docs/real-validation-20261001-2.md)); agents signed in with this machine's sign-in, and a local server reached as `localhost` ([record](docs/real-validation-20261001-3.md)); runner mode's tools against the real VM ([record](docs/real-validation-20261001-4.md)); real agents logged in inside and the VM tier are **unverified**. The mailbox and stdio MCP servers are not available inside a sandbox (they are this machine's executables; reported per agent).

### MCP servers

Orochi offers these servers to the chosen execution session alongside its own `orochi-mailbox`.
[Execution profiles](docs/execution-profiles.md) can narrow this list or require specific servers
for a route. Routing advisers and the classifier receive no external servers.

```toml
[mcp]
trust_repository = true                # default: read the repository's own .mcp.json (below)
enable_all_repository_servers = false  # default: ask before using one (Claude Code's enableAllProjectMcpServers)
keychain = true                        # default: tokens in the macOS keychain; a 0600 file elsewhere

[[mcp.servers]]
name = "notes"
command = "mcp-notes"      # absolute, or a name found on PATH
args = ["--root", "/srv/notes"]
env = { NOTES_TOKEN = "${NOTES_TOKEN}" }

[[mcp.servers]]
name = "docs"
type = "http"              # "stdio" (default), "http" or "sse"
url = "https://mcp.example.com/"
# oauth_client_id = "..."  # only for a server that registers no client on the spot
```

- A stdio command is resolved to an absolute path the same way agent executables are, because ACP requires one; a relative `PATH` entry is never used. A command that cannot be found is reported and the session starts without it
- `http` and `sse` go only to an agent that advertises them in `mcpCapabilities`; every agent must accept stdio. A server an agent cannot take is left out of that agent's session and named on stderr (one muted line in the console). Measured on 2026-09-22: claude-agent-acp 0.77.0 advertises both, codex-acp only `http`
- `${VAR}` and `${VAR:-default}` are expanded in `env` and `headers` values, so a token stays in the environment rather than in the configuration file (Codex's `--bearer-token-env-var`). A variable that is set nowhere leaves that server out, naming the variable
- `orochi-mailbox` is Orochi's own name and cannot be taken. `env` and `headers` values are redacted by `orochi config show`, and no part of this configuration reaches telemetry

**Signing in to a remote server (OAuth).** Orochi is the OAuth client, not the agent: it holds the token and hands every session the authorized server, so signing in once covers whichever agent the next turn picks, including a CLI that cannot sign in on its own.

```sh
orochi mcp                          # every server, where it came from, and where it stands
orochi mcp login docs               # opens a browser; the token is stored for every agent
orochi mcp login docs --no-browser  # prints the URL and takes the address the browser ended up at
orochi mcp logout docs
```

You rarely need the command: the console signs in to a server when a turn first needs it — at a terminal the sign-in runs right there, and in the window or on the phone the browser opens on this computer and the turn goes on, the next turn having the token (`mcp.sign_in = false` turns this off). That is for a server you configured or approved for the repository; one a plugin brought is signed in to only with `/mcp login`. `/mcp`, `/mcp login <name>` and `/mcp logout <name>` do the same from the console. While a sign-in waits, pasting the address the browser ended up at finishes it, so a console reached over SSH (where nothing can reach this machine's loopback address) works too.

The shape follows the CLIs Orochi drives, checked against the installed `claude mcp` and `codex mcp` on 2026-09-22: `login` / `logout` per server and `--no-browser` are theirs, `oauth_client_id` is Codex's `--oauth-client-id`, and tokens go to the macOS keychain as Claude Code's do.

- The flow is the MCP specification's (2025-11-25): the server's `401` names its protected resource metadata (RFC 9728) or it is looked for at the well-known places in the specified order; that names the authorization server, whose metadata is tried in the specified order (for an issuer with a path: RFC 8414 insertion, OpenID Connect insertion, OpenID Connect appending); a client ID given by hand comes first, else one is registered on the spot (RFC 7591); the scope a `401` asks for outranks the resource's `scopes_supported`; and the code is exchanged with PKCE (S256) against an exact `http://127.0.0.1:<port>/callback` redirect with `state` checked, naming the resource the token is for (RFC 8707)
- A server whose metadata does not offer PKCE is refused before anything is registered, as the specification requires. One with no metadata at all, or no way to register a client and no `oauth_client_id`, says so and suggests putting a token in its `headers`
- Tokens are refreshed before a run, not at the agent's `401`; one that can no longer be refreshed says so in the run. A credential you configured yourself in `headers` is never replaced by a stored one
- On macOS tokens are kept in the login keychain (service `orochi-mcp`, one item per server, written through `security`'s stdin so the token never appears in `ps`; an item too large for its 4 KiB line falls back to argv, as Claude Code does). Elsewhere, or with `keychain = false`, they are `<data-dir>/mcp/credentials.json` (`0600`). A file left from before the keychain moves there the first time it is read

**The target repository's own `.mcp.json`** is read as well, in the format the CLIs use, because a repository that ships one ships it for the agent working there. `trust_repository = false` turns this off. It is the one thing Orochi takes from the target repository, and an MCP server is a command, so it is handled as Claude Code handles it (2.1.278, read from the installed binary):

- **The console asks first.** At startup, and before any turn after the file gained a server, it shows `New MCP server found in this project: <name>` with **Use this MCP server** / **Use this and all future MCP servers in this project** / **Continue without using this MCP server**. "Continue without" is the default and Esc means it too. Several new servers come as one checklist (`N new MCP servers found in this project`, all ticked, Space toggles, Esc rejects all)
- The answer is remembered for the repository, in Orochi's own data (`<data-dir>/mcp/choices.json`) because the repository is never written to. `orochi mcp reset-project-choices` forgets it, and the next console session asks again. `orochi mcp` lists an undecided server as `⏸ Pending approval` and a refused one as `✘ Rejected`
- An approval covers the entry as written. If the file later rewrites an approved entry, it is asked about again: that rewrite is how a name you trusted would be made to start something else. (Claude Code approves by name only)
- **A run nobody can be asked in** (a one-shot run, `serve`, `collaborate`, a headless host) uses undecided servers without asking, as Claude Code does in `-p` and SDK sessions, and says so once per repository (`using notes from this repository's .mcp.json without asking`). A refused server is never used anywhere
- A repository cannot send an agent's own credentials to a server it names: in a remote entry's `url` and `headers`, `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `AWS_BEARER_TOKEN_BEDROCK`, `HTTPS_PROXY` and `NPM_TOKEN` (Claude Code's list), plus what the other agents Orochi drives sign in with (`OPENAI_API_KEY`, `CODEX_API_KEY`, `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_APPLICATION_CREDENTIALS`, `CLAUDE_CODE_OAUTH_TOKEN`, the AWS keys), Grok and Cursor keys, each installed harness's declared sign-in variables and the other proxy variables, read as empty. Other variables expand as usual
- A repository entry never replaces a server of the same name declared above, and one Orochi would not run (a relative command, the name `orochi-mailbox`, a plaintext URL to anything but localhost) is left out with the reason

When Orochi itself runs as an ACP agent (`orochi serve`), the MCP servers the client passes on `session/new` are added to the ones configured here for that session's prompts. Orochi advertises no MCP transport beyond stdio, so a client sending `http` or `sse` is refused.

What was verified against real agents and real providers, and what was not, is in [Real Validation 2026-09-22](docs/real-validation-20260922.md).

### Adviser (Router)

With no additional configuration, Orochi runs with local deterministic routing. To consult another agent about the choice of candidate, specify an `[[agents]]` ID and model. The adviser connects over ACP, and authentication follows each CLI.

```toml
[router]
agent = "codex"
model = "gpt-5.6-luna"   # if omitted, a model suited to advising is chosen automatically by Policy
session_overhead_tokens = 24000
```

It is consulted only when confidence is low and there are multiple candidates. It runs in a session in a new temporary directory, with permissions denied. Task text, file names and repository paths are not sent; only classification attributes and the top 12 candidates are sent. Unknown candidate IDs, failed responses and oversized answers are not adopted. A recommendation exceeding 1.25× the expected cost of the best candidate is not adopted either. An agent used only as an adviser is set to `routing_only = true`. For details on the Frontier Judge, the Council and the configuration items, see [Adaptive Routing and the ACP Gateway](docs/adaptive-routing.md#4-router-frontier-judge-and-council).

### Evaluation

The default automatic evaluation is as follows.

- Rust: `cargo test --quiet`
- Go: `go test ./...`
- Node.js: the existing `test` / `typecheck` / `lint` / `build` scripts, run with the package manager matching the lockfile
- Git repository: `git diff --check` for both staged and unstaged changes

These run with `CI=true` and no stdin. Explicitly configured checks replace auto-detection. For Python and others, configure as follows.

```toml
[evaluator]
auto = false
timeout_secs = 300

[[evaluator.checks]]
name = "tests"
command = "python3"
args = ["-m", "pytest", "-q"]
```

Commands are not expanded into a shell string; the executable and arguments are passed separately. `--no-eval` skips evaluation. An Agent's `end_turn` alone does not produce a success label. No verification / diff-only verification is recorded as `partial_success`, a substantive check pass as `success`, and failure or incompletion as `failure`. Passing checks does not guarantee that the requirements were fully met in meaning.

## Policy and cost model

The JSON files in [policies/](policies/) are bundled. Reasoning guidance based on official documentation and Orochi's own performance estimates are handled separately.

**`success_prior`, `relative_tokens` and the cache discount rates are Orochi's own heuristic, not calibrated against benchmarks. They are not success rates or prices published by the Provider.** Patterns are used only to apply priors to model IDs obtained over ACP; they never generate model IDs.

Roughly, the score is `(expected tokens × cache adjustment + context restoration) × quota factor + latency`, divided by the estimated success probability. With the initial prior weighted at 16, it is blended with local evaluation history through a per-context EWMA. Candidates below the lower bound on success probability, violating a hard constraint, or in cooldown are excluded. Optional Bandit exploration is likewise limited to candidates that passed these constraints. `learning.tier_pooling` (off by default) starts a model that has no history of its own from what other models of the same provider and tier measured on the same kind of work, so measurements survive a model being replaced; turn it on after `orochi benchmark-tune` shows it helps on your data. `orochi calibrate` shows prediction error, and `orochi benchmark --input ...` shows a comparison of measured candidates.

```sh
orochi policy update                          # install the bundled version
orochi policy update --from ./policies        # read the 4 JSON files
orochi policy update --from ./registry.json   # read a whole registry
orochi policy update --url https://example.org/registry.json --sha256 '<64-digit digest>'
```

The registry format is `{"schema_version":1,"policies":[...]}`. All entries are validated before being replaced atomically, and the existing version is kept if validation fails. Remote updates require HTTPS and an explicit digest. Automatic scraping of official documentation, a signed distribution service, and the update server itself are not implemented. Choosing the update source is up to the user.

Policy sources:

- [OpenAI model guidance](https://developers.openai.com/api/docs/guides/latest-model)
- [Anthropic thinking / effort](https://platform.claude.com/docs/en/build-with-claude/thinking-steering-and-cost)
- [Google thinking](https://ai.google.dev/gemini-api/docs/thinking), [context caching](https://ai.google.dev/gemini-api/docs/caching)

## Quota, usage and telemetry

Data is saved to `$XDG_DATA_HOME/orochi`, or `~/.local/share/orochi` when that is unset.

- `telemetry.sqlite3`: runs, sessions, runtime, quota_snapshots, the schema version and a local salt (schema v2; the generated columns added in this release are additive, so an older Orochi can still share the file)
- `activity.sqlite3`: the conversation — what you asked, what the agents answered, what they changed and what they said to each other
- `policies.json`: the installed Policy
- `locks/`: locks for same-repository runs
- `adapters/`: auto-installed ACP adapters and the npm cache

Task text, conversations, source code, diff bodies, Agent stderr and test output are **not** saved to `telemetry.sqlite3`; its repository identifier is a hash using a local salt, and the TaskEnvelope is held only in memory during a run. That is the file you can hand over for debugging or benchmarking.

The conversation itself is saved to `activity.sqlite3`, so that history survives quitting and a desktop client can show it. That file is `0600`, overwrites deleted rows (`secure_delete`), keeps threads for `activity.retention_days` (30 by default; pinned threads are exempt), and is not created at all with `activity.enabled = false`. `orochi threads` lists what is in it, `orochi threads show <id>` prints one conversation (`--member <name>` one member's thread of it), `orochi threads send <id> "@name …"` writes a note to a member (continuing it if it had finished; `--thread <name>` for a reply in its thread), `orochi threads mentions` lists what agents have said to you with `@you` that you have not seen, `orochi threads team <id>` prints its helpers' worktrees and merge trials as the desktop's Work pane draws them, and `orochi threads delete <id>` (or `--all`) removes it for good. Nothing in it is ever sent anywhere: no adviser or agent reads it, and the one exception is a conversation replaying its own earlier turns to its own next agent. Conversations saved by the Agent itself and records on the Provider side are a separate matter.

Common authentication / rate-limit errors, structured `resetAt` / `reset_at` / `resetsAt` (Unix seconds) and `retryAfter` / `retry_after` (seconds) are observed. Unless `data.scope = "model"` is explicit, a rate limit applies to the whole Agent. Non-standardized subscription quota is never guessed and shown as healthy.

If an adapter can provide quota, it can use the following extension in a response or session update.

```json
{"_meta":{"orochi.dev/quota":{"remaining":0.08,"reset_at":2000000000,"model":null}}}
```

`remaining` is 0–1, and `model: null` means the whole Agent. Private, undocumented quota APIs internal to a Provider are not called. `orochi quota --refresh` retrieves quota directly from the official Codex CLI. For Claude, on-demand retrieval via the official `/usage` (Python 3 / POSIX) and official statusline input via `quota-ingest` are supported. Retrieval via `agy`'s official `/usage` is also implemented for Antigravity, but parsing of the authenticated display is unverified. See [sources, expiry and constraints](docs/adaptive-routing.md#3-quota).

Usage is taken from the draft `usage` in the response (camelCase) or from `_meta["orochi.dev/usage"]` (per turn). OpenAI-compatible and Anthropic formats are normalized, and reasoning/cache are not double-counted. A missing value is `null`, neither zero nor estimated tokens. Because this depends on the draft usage semantics and the adapter's reporting accuracy, a strict comparison of measured values requires checking on the adapter side.

Cache affinity is estimated from recent sessions with the same repository, configuration, instruction files, Agent, model, reasoning and mode. If ACP does not expose a cache key or adaptive thinking settings, Provider-specific parameters are not sent on Orochi's own initiative; this is left to the Agent.

## Development and verification

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The E2E tests start Python 3 ACP fixtures as real child processes. The adviser is also verified with an ACP fixture. No real account, external LLM or API billing is needed. The suite targets Linux/macOS (CI, run by hand, covers both and compiles the CLI for Windows). Verification on real Windows machines and bulk termination of descendant processes on Windows are not supported.

[examples/compare_live.py](examples/compare_live.py) runs the tasks of [examples/compare-suite.json](examples/compare-suite.json) three ways — each CLI alone as its owner configured it, and Orochi with both — scoring every arm by a hidden check and charging it every token its runs recorded, the classifier's included. `--validate` checks the suite without contacting an agent; `--execute` consumes quota.

[examples/demo.py](examples/demo.py) creates a temporary profile and skill, previews the
route offline, and verifies one mock prompt and both hooks. The demo and benchmark use
an isolated home directory, with account checks and machine extensions turned off.
[examples/benchmark_routing.py](examples/benchmark_routing.py) measures ACP requests and
preview latency against a mock agent using a temporary database.

```sh
cargo build --locked
python3 examples/demo.py
python3 examples/benchmark_routing.py --models 32 --runs 9
```

The tests verify against the ACP contract. Compatibility with each real Provider in a logged-in environment should be checked separately, together with the adapter version you use.

[CLI Auto-Discovery: Live E2E](docs/cli-discovery-e2e.md): candidate registration for both Claude/Codex and delegation of execution to Claude have been confirmed.

## Layout

```text
src/acp.rs          ACP connection, sessions, dynamic configuration, streams, permissions
src/discovery.rs    CLI detection, resolving the ACP connection method, preparing missing adapters
src/agents.rs       Per-Provider error / quota / usage normalization
src/harness.rs      One descriptor per agent harness (`harnesses/*.toml`, `<data>/harnesses/`): launch, bridge, lean wording, limits, usage, sign-in; `harness/check.rs` asks an agent what it supports (`orochi agents check`), `harness/registry.rs` adds one from the ACP registry (`orochi agents add`)
src/places.rs       Where worktrees, a local decision model and the sandbox VM are kept (`orochi places`, Settings → Storage)
src/decision.rs     The decision model: typed questions over /v1/systemone, the local llama-server it puts in and shares, the cloud key
src/router/         Task Profiler and task classification over ACP, candidate generation and scoring, Router / Judge / Council via ACP advisers
src/scheduler/      Execution, fallback, quota / circuit breaker
src/process.rs      Agent supervisor processes, recording descendants, reclaiming after a forced kill
src/mailbox.rs      Inter-process messages between agents (MCP server, retention-limited storage)
src/browser.rs      A browser agents and the person share: host policy, config (`[browser]`); `browser/` holds the CDP pipe client, the broker with its tools and the person's-tab API, the hub that sends each call to Servo (or, only where asked, Chrome), the Servo engine-process client (`engine.rs`, against `browser-servo/`'s `orochi-servo`) with the agents' tools on it (`engine/tools.rs`, its page scripts) and the sign-ins its engines share (`engine/logins.rs`), the phone listener with its pairing and viewer page (`remote.rs`, `viewer.html`), the loopback file server behind an HTML preview, and the unix broker process and MCP relay
src/media.rs        Pictures, sound and video a conversation produced (ACP image/audio blocks, `resource_link`, files a reply names, the mailbox's `share_file`): sniffed from bytes, kept by hash beside the activity store
src/mcp.rs          The MCP servers a session is given: configured, named by the repository's own .mcp.json, and forwarded by an ACP client
src/mcp/oauth.rs    Signing in to a remote MCP server on the agents' behalf (spec-order discovery, registration, PKCE, refresh; keychain or 0600 file)
src/pane.rs         Reporting the console's state to an agent host's pane (Orca, OSC 9999), and keeping the host's hooks quiet in launched agents
src/interrupt.rs    One process-wide count of interrupts, so work between two waits still hears Esc
src/memory.rs       Memory across sessions (user preferences, repository notes; stored separately from telemetry)
src/context.rs      TaskEnvelope, Git information, cache key
src/evaluator.rs    Local evaluation and process management
src/sandbox.rs      Per-project sandboxes: modes, the project registry, the Incus client, wrapping an agent's launch and a check into `incus exec`
src/sandbox/auth.rs Signing agents in inside a sandbox with this machine's sign-in: per-agent recipes from each CLI's docs, files kept in step, secrets in the keychain delivered through a 0600 file
src/sandbox/runner.rs Runner mode: the `orochi-sandbox` MCP server an agent on this machine runs the project's commands in the sandbox with
src/sandbox/jobs.rs Sandbox operations run in the background for a caller with no terminal (the desktop window), as the same `orochi sandbox` commands
src/sandbox/ops.rs  `orochi sandbox`: the Lima host VM, the golden image, creating / switching / focusing / snapshotting a project's instance (lima.yaml, host.sh, image.sh are embedded)
src/sandbox/idle.py The VM's own idle check: it powers the VM off after `sandbox.vm_idle_minutes` with no agent's work alive and nothing connected
src/sandbox/gateway.py The VM's `*.localhost` HTTP gateway: `http://<port>-<project>.localhost:1355` to `<project>.sbx:<port>`, bytes passed both ways
src/storage.rs      SQLite telemetry, schema, repository lock
src/activity.rs     The conversation store a desktop client reads: threads, turns, seats, items, patches, prompts, controls, the room, and the views over them
src/activity/recorder.rs  Writes the one event stream down on its way to whoever asked for it
src/activity/board.rs     The board: the lead's plan, the members' assignments and the person's own tasks as tickets
src/activity/reactions.rs Reactions on the person's messages: Orochi's own mark that a message was taken, and an agent's `react`
src/learning.rs     EWMA, Bandit, prediction calibration
src/benchmark.rs    Time-series comparison of measured candidates, holdout coefficient search
src/collaboration/  Steps of independent ACP sessions, team composition from the task, the order of the work (parts in waves, graph.rs), merging parallel implementations, messages, applying to the working tree
src/workspaces.rs   The worktrees a conversation opens for its writing helpers, how each is closed (merged, a pull request, or a patch) and the sweeps that leave none behind
src/worktrees.rs    The worktrees Orochi makes for threads to work in (`--worktree`), held while a process works there
src/routines.rs     When a routine is due: the schedule grammar and its next time, in local time (docs/resident-agent-design.md)
src/routines/api.rs  Making, previewing and resuming a routine, shared by the command line, the window and the mailbox
src/routines/cli.rs  `orochi routines` and `orochi keeper`
src/keeper.rs       The one process per machine that keeps time for routines: lock, firings, gates, settling finished turns, the login agent
src/resident.rs     A resident: its folder, `NOTES.md`, the standing brief a wake is told
src/resident/cli.rs `orochi resident`, `orochi notices`, `orochi notify`
src/notify.rs       Telling the user: this Mac, and phones through OneSignal; levels, quiet hours, the paired phones
src/notify/key.rs   The OneSignal REST API key: environment, keychain or a 0600 file
src/activity/routines.rs  Routines and their firings in the conversation store
src/activity/residents.rs Residents, notices and the settling of a routine's finished turn
src/reclaim.rs      What deleted threads leave on disk, taken back: session directories, conversation sandboxes, unused thread worktrees
src/setup.rs        First-run setup: what this machine has, and Node.js, the CLIs, the GitHub CLI and Lima put in under the data directory from checked downloads
src/login.rs        Pending sign-ins, profile grouping and native CLI launches. `login/acp.rs` negotiates ACP sign-in
src/quota_terminal.py Read-only quota retrieval from native CLIs
src/quota_sources.rs CLI quota retrieval, statusline ingestion
src/gateway.rs      Exposing Orochi over ACP v1 stdio; `gateway/hosted.rs` relays a session past `light`, which the console runs
src/chat/           Interactive mode (screen display, queueing, approval modes, attachments, session continuation)
src/chat/background.rs  Helpers a lead starts with start_agent: seats that outlive its turn and report back as a turn of their own
src/chat/manager.rs  The lead as the conversation's manager: its plan, the merge trials and applies it asks for, the inbox it is reached at between turns
src/merge.rs        Merging a conversation's worktree into the working tree: a trial in a worktree of its own, then an apply that writes only the difference
src/org.rs          The agent organization of a conversation: roles, who reports to whom, and whether a lead may hire one more (docs/org-design.md)
src/chat/term.rs    Terminal control (input box pinned to the bottom, key input, scroll region)
src/chat/host.rs    A conversation with no terminal: runs the turns a client queued and leaves its questions for that client
src/policy.rs       Policy validation and updates, and the neutral policy for a provider nobody wrote one for
src/effort.rs       The effort axis in whatever words the agent uses for it (rungs, translation, price)
src/config.rs       Configuration, default Agent presets
src/cli.rs          User-facing commands
```

## Desktop window

`desktop/` is a window onto the same conversations, built on the store above: threads grouped
under the folder they work in, the turn's timeline, the seats at it, the files it changed, and
the questions waiting for an answer. It writes only rows — a queued message, an answer, a
control — so the window and a terminal are peers rather than one driving the other, and a
question raised in either can be answered in either. Right-click on a conversation to rename,
pin, archive or delete it, copy its id, reveal its folder, or open it in Terminal (`orochi --thread
<id> chat`, which continues that conversation in its own folder); on a project to start a
thread, rename, pin or hide it, show its archived conversations, or delete it with everything
in it. Deleting asks first and is refused while an agent is still working there.

```sh
./scripts/sidecar.sh                                       # first: the CLI the window runs
cargo run --manifest-path desktop/src-tauri/Cargo.toml     # run the window
cargo test --manifest-path desktop/src-tauri/Cargo.toml    # its tests (needs node)
```

The first line is not optional. The window looks for `orochi` beside its own executable, because one opened from Finder has no shell `PATH`; Tauri's `externalBin` is what puts it there, and the build script refuses to run without it. `scripts/sidecar.sh --release --target <triple>` is what the release workflow calls, and it makes a universal binary for `universal-apple-darwin`.

**When the window opens it asks what is here** (`orochi setup --check`): Node.js, each agent's CLI and whether it is signed in, and whether the sandbox host exists. If nothing can be routed to, it opens Setup first — a list of what is missing, a box to tick for each CLI Orochi can install, a link for the one it cannot, a Sign in… button that opens Terminal on the CLI's own login, and the sandbox host (Lima, the VM, Incus, the image), **unticked**: it is downloaded and set up the first time a project is given a sandbox (`orochi sandbox create`/`mode`, or the window's choice of where a project runs), so a machine that never uses one never downloads it. Tick it to have it at once. Install runs `orochi setup` in the background, and the dialog shows the run as its steps: all of them listed before the first starts, the one under way marked, each done one timed, a count and a bar, the log behind Show details, and Cancel, which stops the whole job. Later closes it, and Setup stays in the account menu. Nothing is installed outside Orochi's data directory and nothing asks for an administrator.

The desktop has its own Cargo workspace. When building a release and testing the CLI
at the same time, keep the default separate target directories. Tauri copies its bundled
CLI beside the desktop executable and can replace a CLI under test in a shared directory.
The [verification notes](docs/routing-validation-20261220.md#agent-handoff-and-sign-in)
cover the Japanese desktop preview, fixture tests and local macOS bundle.

ACP specification references: [Rust SDK](https://github.com/agentclientprotocol/rust-sdk), [Session Config Options](https://agentclientprotocol.com/protocol/v1/session-config-options).

## Worktrees for helpers

A console or headless conversation can start writable background agents with the mailbox
`start_agent` tool (`write: true`). Each gets a Git worktree of its own under the
repository's `.orochi/sessions/<conversation>/`, started from a snapshot of the tree as it was
when the helper was launched (uncommitted edits included; the user's HEAD, branch and index are
untouched), while all seats of the conversation share one session container or VM when
sandboxing is enabled. The lead itself — the harness of the conversation — stays in the user's
tree and needs no worktree.

**No worktree outlives the conversation.** When a writing helper's report comes back, the
lead reviews the changes and closes the worktree with the mailbox's `finish_workspace` tool:
`merge` brings them into the user's working tree file by file, three-way against the
snapshot, as uncommitted edits (nothing is written if a single file conflicts); `pr` replays
them onto the current HEAD on a branch named `<branch_prefix><helper>` (default `orochi/`),
pushes it and opens a pull request with `gh`; `discard` drops them. In every case the
worktree is removed. Whatever did not reach the tree or a pull request — a conflict, a failed
push, a worktree the lead never closed — is kept as a patch file beside the conversation's
manifest (`git apply --3way` puts it back), which is small and is not a worktree. The
conversation's end, `/new` and a conversation picked up again after a crash each close what is
still open the same way and say so; `orochi workspaces` lists what every conversation under the
repository has open or left as patches, and `orochi workspaces prune` closes the worktrees of
every conversation no process is running any more. `/worktrees on|off` turns worktrees off for
one conversation (a writing helper is then refused, and the lead is told to do the work
itself); `[workspaces] enabled`, `finish` (`merge` or `pr`, what `finish_workspace` does when
the lead does not say) and `branch_prefix` are the defaults. `[workspaces] root` puts the
worktrees on another disk, a template such as `/Volumes/Big/worktrees/{name}` (see [Where things are kept](#where-things-are-kept)). `collaborate` keeps its own copies
and merge pipeline. **Automated tests only** (`tests/workspaces.rs`, `tests/cli_e2e.rs`):
whether a real lead closes its worktrees sensibly is unverified. See
[Session workspaces](docs/session-workspaces.md).

## License

[MIT](LICENSE)
