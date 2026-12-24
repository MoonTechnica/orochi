# What a harness of harnesses owes the person

Dated 2026-12-18. Orochi owns no agent loop (`docs/harness-management.md`): it starts other
harnesses and stands between them and the person. That position has duties of its own, and
this document lists them, says what was found broken when the user's own record was read
against them, and what was built. It separates **implemented and tested here**, **read from
an adapter's source**, **measured with a real agent**, and **not measured**.

## 1. Where the list came from

Not from a design exercise: from `activity.sqlite3` of the machine Orochi is used on (three
conversations, 50 turns, 637 tool calls, 2026-11-09 to 2026-12-18), read for everything that
was produced or went wrong and did not reach the person. What was found:

| Found in the record | Count | What the person saw |
| --- | --- | --- |
| A screenshot a Codex tool returned was dropped | every one | "I took it" and no picture |
| `share_file` answered "it is in the person's chat now" and nothing was | 3 of 3 (all Codex) | nothing |
| `share_file` refused a file in `/tmp` as "not in the temporary directory" | 1 | nothing |
| `browser_screenshot` with `path` failed, "Operation not permitted" | 2 | nothing |
| An agent's question "couldn't be shown to the user in this client" | 1 | nothing |
| A message waited 36 minutes for a host, and its footer read "worked for 37m 48s" | 1 | no reason |
| A routine's turn failed with nothing said | 3 | a failed turn, no reason |
| "could not start claude: Ok(Err(RecvError(())))" | 4 | that text |
| An MCP server that did not start, reported as a failed tool call | 115 rows over 21 turns | rows folded into the trace |
| `send_message` refused for `message` in place of `body` | 1 | nothing |

One root cause covers the first two rows. ACP gives a tool call's result as `content`;
`codex-acp` 1.10.0 gives an MCP tool's result only as `rawOutput`
(`rawOutput: createMcpRawOutput(event.item.result, event.item.error)`, read in its
`dist/index.js`), and Orochi read pictures and words from `content` alone. So nothing a
Codex MCP tool returned was ever read: not a screenshot, and not the path `share_file`
answers with, which is what the recorder kept the file by.

## 2. The duties

**D1. What an agent produced reaches the person.** A picture a tool returned, a file an agent
handed over, a file its reply names. Whichever adapter carried it, in whatever field.

**D2. Orochi says only what is so.** A tool of Orochi's own that answers "it is in the
person's chat" has put it there. A refusal says which rule was broken, so the agent can put
it right instead of trying the same thing again.

**D3. A question an agent asks reaches the person, and the answer goes back.** Never answered
for them by a policy that approves tool calls.

**D4. Nothing waits or fails without a reason, said where the person is looking.** Not on a
process's stderr, not in a log, not as a debug rendering of a Rust value.

**D5. What is shown is what happened.** Time spent waiting is not time spent working; a
server that did not start is not a tool call that failed.

**D6. An agent that words a call slightly wrong is still understood** where the meaning is
not in doubt. Each CLI sees Orochi's tools differently (Claude Code defers their schemas).

## 3. What was built

### D1, D2: reports

- `acp::tool_update` reads `rawOutput` as an MCP `CallToolResult` (`result.content`,
  `content`, or a bare list) where the call's `content` gave no pictures or no words. It is
  read there, once, so everything downstream (the recorder, the console, files a result
  names) sees one shape. A picture in both is taken once.
- `share_file` keeps the file and writes its row itself (`activity::share_media`, from the
  mailbox's process, which already has the store open and can find its peer's attempt). The
  recorder still reads the same thing from the result where an adapter passes it on; the row
  is keyed by the file's hash, so both writing is one row. The tool's answer is one of three,
  and "it is in the person's chat now" is given only when the row was written.
- The caption an agent gives `share_file` is kept (`data.caption`) and drawn above the file's
  name in the window and above the file on the phone (`EntryMedia`; type-checked only
  by reading, never run on a phone). It was accepted and dropped before.
- `media::temp_roots` is the process's temporary directory and, on Unix, `/tmp`.
  `media::shareable` refuses with which of three things was wrong: no such file, not media by
  its name, or outside the project folder and the temporary directories.
- `browser_screenshot` with `path` is written by the session's own relay process
  (`browser/server.rs`), not by the broker. The broker is one per machine and keeps whatever
  confinement its first caller had. **Read as the cause, not reproduced**: the two failures
  were in a Codex session, whose tools run sandboxed. An absolute path inside the project
  folder is taken as the relative one.

### D3: questions

ACP has `elicitation/create` for this (behind `unstable_elicitation` in the Rust crate, which
is now enabled). `claude-agent-acp` 0.77.0 turns Claude Code's AskUserQuestion into a form
elicitation when the client advertises `elicitation.form`, and removes the tool entirely when
it does not; `codex-acp` 1.10.0 does the same for Codex's user-input request and for MCP
servers' forms, and keeps tool approvals on `session/request_permission` (both read in their
`dist`). Orochi advertised nothing, so no agent could ask.

- Orochi advertises `elicitation.form` for a session that has somewhere to report to and is
  not an isolated adviser.
- `acp::questions` reads a form's fields that offer a choice: `oneOf`/`anyOf`/`enum`, a
  boolean, a list of such (answered as a list of one). The optional free-text companion of
  each question is left out. A URL to visit, a form with nothing to choose, more than nine
  choices on a required field, or a required field of free text is **declined**, which both
  adapters report to the model as "the person skipped it".
- Each question is asked as a permission-shaped request (`acp::question_request`) whose
  options are the answers, so every client that draws a permission draws it: the window and
  the phone as buttons, an editor through `orochi serve` as permission options
  (`acp::question_for_editor`), the terminal as its own panel ("The agent asks", digits,
  arrows, Esc skips and stops nothing).
- The options' kind is `answer`, never `allow_once`. Everything that approves a tool call by
  policy looks for `allow_once`: approval `auto`, a routine's policy, a helper's trusted
  seat. None of them can answer a question, and with nobody to ask it is declined.
- One question left unanswered declines the form.

### D4: reasons

- `chat::host::spawn`, when the host exits at once, writes a `note` under each queued turn of
  the thread (`Activity::host_failed`) with what the host said on its way out, rewrites the
  same note while the cause lasts, and the host that does start removes it
  (`Activity::register_host`). It also returns `Ok` where another host took the thread in the
  meantime. Every caller goes through `spawn`: the window, the phone, the keeper's routines,
  `threads send`, the gateway.
- A host that fails says so itself (`chat::host::run`), and `spawn` watches one that is still
  starting for as long as its caller lives. It used to look once, after 400 ms: opening a
  large store alone took longer, so four failed starts in a row were reported by nobody
  (2026-12-24). A reason already said is not written again, since a write wakes the clients
  and a client that sees a waiting message starts a host.
- A conversation whose folder was removed (a worktree deleted after its merge) goes on in its
  project's main folder: the thread is moved there (`Activity::move_thread`) with a note, a
  new agent session is given what was said so far, and the agent is told once. A folder on a
  disk that is not connected was not removed: the conversation stays and the note names the
  disk. With the project's folder gone too, the note says that.
- An agent that does not start says "its process ended before it answered" or "it did not
  answer within N s".

### D5: what is shown

- A turn's footer in the window counts work from the first thing done after the message, and
  says "waited" beside it where that was a minute or more.
- `acp::server_trouble` reads `mcp__<server>__startup` as what it is, and it becomes one
  note, "MCP server `figma` did not start for this agent: …", once per process for each
  server and reason.

### D6

- `send_message` takes `message` where `body` is absent.

## 4. Tests

`tests/media.rs` (`a_picture_only_in_a_tool_calls_raw_output_is_media`,
`a_shared_file_is_put_in_the_conversation_by_the_mailbox_itself_with_its_caption`),
`tests/activity.rs`
(`a_host_that_cannot_start_says_why_under_the_waiting_message_until_one_does`),
`tests/harness.rs` (the two parsers), `tests/cli_e2e.rs`
(`an_agents_question_waits_for_the_person_and_their_pick_goes_back_as_the_forms_answer`,
with `MOCK_BEHAVIOR=question` in `mock_acp.py`), and `tests/test_chat_terminal.py`
(`test_an_agents_question_is_asked_with_its_answers_and_esc_skips_without_stopping`).

## 5. Measured with a real agent

2026-12-18, the debug build, real Codex (`codex-acp` 1.10.0, `gpt-6-luna`), one-shot runs
with a data directory of their own and the browser off:

- **A Computer Use screenshot arrives as a picture.** Asked to take one of Finder, Codex
  called `mcp.cua_repl.js`; the call's row was followed by a `media` row (a 342 KiB JPEG,
  `source: inline`), kept under `activity-media/`. The same call's words are now its output.
- **`share_file` puts the file in the conversation.** Given a JPEG in `/tmp` and a caption,
  the tool answered "it is in the person's chat now", and the store holds the `media` row
  with the caption (`source: path`).

Not measured:

- A real Claude asking through AskUserQuestion, and what it does when declined.
- The window and the phone drawing any of this: a question (drawn by the code that draws a
  permission, which was not changed), a caption, the footer, a host's note.
- `browser_screenshot` with `path` from a sandboxed Codex session.

## 6. Not built

- **Typing an answer to a question.** A form that needs text is declined and asked in the
  reply. A multi-select takes one pick.
- **URL elicitations** (an MCP server asking the person to visit an address).
- **Forwarding an elicitation to an editor as an elicitation**; it goes as a permission.
- **A queued message whose host never starts because no client is open.** The note is
  written when something tries to start the host; nothing tries on a timer except for
  routines.
- **Whether a reply is a report.** Nothing checks that a finished turn told the person what
  was done; that is the lead's reply, and long work is looked over by `look_over`.
- **The pace reading that took 39 seconds and was wrong** in the same record ("もう一度やって",
  "do it again", read as a request to hurry and confirmed by an agent). Not changed: it is a
  judgement of two models, and no measurement was made.
- **A config written by a newer Orochi stops an older host** (`deny_unknown_fields`); it is
  now said in the conversation, and not otherwise handled.
