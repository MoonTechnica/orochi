# Orochi Brain against OpenClaw and Dots: what is missing, and what was built

Written: 2026-12-29. The user's request: make Orochi Brain as good as OpenClaw and OpenAI's Dots or
better, with the person never the bottleneck and the team doing the work. This page is the list of
what was missing, read from the code at `f0a1a4e` and from the two products' own pages on
2026-12-29 (OpenClaw: docs.openclaw.ai, release notes to v2026.12.22; Dots: OpenAI's help article
and the ChatGPT release notes to 2026-12-23). Neither product was run.

## Where Orochi is already ahead

A team per piece of work (roles, a board, members who take one piece after another, worktrees and
merge trials), a model chosen for each task across vendors, review by another model, work carried
on when a turn breaks off or ends in a question, a phone and a second desktop on the same store.
Dots has one dot per person and hands coding to Codex; OpenClaw's sub-agents report to a parent and
its team preset is four fixed agents.

## The list

| # | Missing | Who has it | State |
|---|---|---|---|
| 1 | Work Brain hands over comes back to it: `completed` on an assignment's card meant *queued*, nothing tied a hand-over to its end, and Brain heard of it at the next 30-minute check | Dots (Activity, results in the task), OpenClaw (sub-agents announce) | **Built** (§1) |
| 2 | Brain goes on with the next step without the person | Both | **Built**, bounded (§1) |
| 3 | Brain's notes and standing instruction in a direct conversation: they were read only on a routine's wake | Both (`MEMORY.md`, dot memory) | **Built** (§2) |
| 4 | Answering "what did we decide" from what was said: the search returned conversations without the words | OpenClaw `sessions_search`, `memory_search` | **Built** (§2) |
| 5 | Something outside wakes Brain (a hook, CI, a script) | OpenClaw `/hooks/wake`, `system event` | **Built** as a command, no listener (§3) |
| 6 | A place to see what Brain handed over and how it ended | Dots Activity | **Built**: the card of each hand-over in Brain's conversation says *Team at work*, then how it ended, in the window and on the phone; `orochi resident handed`; Brain's own view |
| 7 | Talking to it outside the app: Telegram, Slack, WhatsApp, iMessage, e-mail | Both | **Not wanted** (the user's word 2026-12-29: that is what the phone app is for) |
| 8 | E-mail in and out (an address of its own, a Gmail trigger) | Both | **Not needed for now** (the user's word 2026-12-29) |
| 9 | Spoken replies, a call, a wake word | Both | **Not needed for now** (the user's word 2026-12-29) |
| 10 | Following a meeting | Dots (Business) | **Not needed for now** (the user's word 2026-12-29) |
| 11 | A routine's turn that changes things: reach is `read` unless `orochi resident reach` is typed | Both act by default | The default is unchanged; chosen in the window since 2026-12-31 (§10.2), not on the phone |
| 12 | Daily notes, and notes of each member | OpenClaw | Not built (`docs/growth-design.md`) |
| 13 | Driving the person's own desktop apps | Dots (local computer), OpenClaw nodes | Not built |
| 14 | A catalogue of connectors, payments | Dots | Non-goals (`docs/resident-agent-design.md` §4): MCP servers, and money stays the person's |

## 1. A hand-over is followed to its end

`activity/assignments.rs`. An `assign` action and a project launch each write an `assignments` row
(Brain's conversation, the project conversation, the turn, the brief). The conversation that does
the work is the one that knows when it is over: its console, with nothing running, held, waited
for, asked or carried on (`Session::report_to_brain`, one read when a hand-over may be owed and
then nothing), settles the row. The keeper does the same for a conversation whose host is gone
(`keeper::hand_back`). The outcome is read from the store: `completed`, `failed`, `stopped` (the
person stopped it) or `taken` (the person wrote there after the hand-over); the last two are closed
without a word, since the person was there.

What came back is one turn in Brain's conversation, origin `brain_result`, with each project's
brief, how long it took, its checks and the lead's last words, marked as data. Brain tells the
person in a few sentences, or gives **the same conversation** its next step: on such a turn
`orochi_action` takes only an `assign` to a conversation Brain handed work to before
(`Action::continues`, `assigned_before`). Everything else still needs the person's own message,
because what a project's team wrote is in that turn. What Brain says reaches the person as a
message from Brain (`work_notice_brain_result`), a mention where it says `@you`. The project check
leaves out conversations that report this way, so nothing is said twice.

Tested: `work_brain_handed_to_a_project_comes_back_to_it_when_done_and_it_gives_the_next_step_unasked`.
**Not measured:** a real agent choosing between reporting and going on; a hand-over at the
persistent level over hours.

## 2. What Brain keeps is in front of it

`resident::standing`: a message of the person's, a result and an event open with the standing
instruction, `NOTES.md` (which Brain now edits itself in a direct turn, in its own folder; a
routine's read-only turn still ends with `<notes>`), and the hand-overs still under way. Said
again only when it changed (`Session::standing_told`). `orochi_workspace` returns the words a
search matched (`said_in_conversations`) and the recent hand-overs (`handed_over`).

## 3. A program can wake it

`orochi resident event "<what happened>" [--from ci] [--name assistant]` (`-` reads stdin) queues a
turn, origin `brain_event`, and starts Brain's host. The words are data: the turn is not the
person's, so no workspace action is taken on it. Brain tells the person what needs them and
answers a bare `OK` otherwise, which makes no notice. At most twenty wait. There is **no listener**:
nothing of Orochi's is reachable from the internet (`docs/resident-agent-design.md` §4), so a
webhook from outside needs something of the person's own in front of this command.
`orochi resident handed` lists the hand-overs.

## 4. The card follows the work

The card of an `assign` or a project launch carries `data.outcome` once the work is handed over:
`working`, then `completed`, `failed`, `stopped` or `taken`. It is read from `assignments` at every
rewrite of the card (`update` in `brain.rs` and `projects.rs`) and written when the row settles; a
first build kept it in the job and the job's last write put `working` back over a finished one.
Both clients show it in place of *Completed* / *Development session started* (`handedOver` in
`app.js` and `timeline.ts`, keep them alike). **Not measured:** the real window, a real phone.

## 5. Orca Bots

Read 2026-12-29 from orca.dev/docs/bots and from the installed app's bundle (Orca 1.4.324,
`out/cli/specs/*.js`); the app was not run, and the docs pages came through a summarising fetch.
A bot is a named agent in a folder (`~/.orca/bots/<folder>`: `SOUL.md`, `MEMORY.md`,
`memory/<topic>.md`, a journal) on one computer, on the person's own Claude Code or Codex sign-in.
It is the closest of the three to Brain: it sits on coding agents in worktrees and hands code work
to workers that report back.

| What Orca Bots has | Orochi Brain |
|---|---|
| A worker reports `worker_done` once and the coordinator is woken | Built today (§1) |
| **Items**: a tracker per bot (planned, in progress, waiting, needs you, done), each with what done means and links to workers and PRs; `done` refused while a worker or PR is open | The hand-over ledger and its cards (§4), the board per conversation. *Needs you* across conversations was already there (the sidebar's filter, the phone's Work tab, notices). **Missing:** done-means per item |
| **Waiting names what wakes it**: a one-shot wait on an event or a deadline (`--once --by`), a PR watch (CI finished, conflict, merge, review) | `STATUS: wait 40m` inside a conversation (`chat/follow.rs`). **Built for hand-overs** (§6): `check_in` on an `assign`. An event that wakes it about one hand-over: `orochi resident event` |
| **Events**: GitHub (issues, PRs, CI, reviews, merges), Linear, Slack, new mail, calendar; webhooks through Orca Cloud; a `--precheck` command that skips a scheduled run | `orochi resident event` (§3), which a `gh` hook or a script calls. **Missing:** watching GitHub without a script, a precheck |
| **Look around**: a read-only pass that lists at most five suggestions | **Built** (§7): the project check may add up to three `suggestion` updates |
| **Nightly memory upkeep**: a pass with no tools, `MEMORY.md` kept to about sixty lines, what is dropped archived, undo | **Built**, by Brain itself and not at night (§7): past 80 % of `notes_chars` it is told to archive and rewrite the file. No undo beyond the archive |
| Several bots, 24 templates, a bot proposing another bot, group rooms, bot-to-bot hand-offs | One Brain and named residents; roles inside a team. Templates **missing**; more bots not asked for |
| Chats of its own beside the home chat, sharing one memory | One conversation. **Missing** |
| Import from OpenClaw, Hermes, OpenBot | Not built |
| Slack, Discord, Telegram, Feishu, iMessage, Linear, GitHub mentions | Not wanted (row 7) |
| Full access by default; rules ("merge only when asked") are instructions | Read-only routine turns by default; the person's own message for a workspace action |
| Who can ask: teammates on the owner's access | One person |

Where Orochi stays ahead of it: the model chosen per task across vendors, a team with roles and a
board rather than workers under one coordinator, review by another model, merge trials, and work
that goes on when a turn ends in a question.

What is left of this: templates, chats of its own, import. New issues and pull requests reach
Brain without a script since 2026-12-31 (§10.2); anything else on GitHub still takes a hook
calling `orochi resident event`.

## 6. A hand-over that is late wakes Brain

`orochi_action assign` takes `check_in` (5 to 10,080 minutes). A hand-over still under way at that
time is told to Brain once, in a `brain_result` turn (`Activity::overdue_assignments`, from the
keeper's `hand_back`; one read while nothing is late): Brain looks with `orochi_conversation`,
answers a bare `OK` where the team is getting on, and otherwise gives that conversation a
correction, which it may on such a turn (§1). Without `check_in` nothing changes: Brain is woken
when the work comes to rest. **Not measured:** a real agent choosing a time, or judging a team
stalled.

## 7. Suggestions, and notes that stay readable

The project check (`brain/checks.rs`) may add updates of kind `suggestion`: a next step the record
shows is worth taking and nobody asked for. At most three a check (`SUGGESTIONS`), counted before
repeats are dropped, deduplicated by topic like the rest, and labelled in the report card on both
clients. A suggestion is offered, never taken: the check's turn is read-only.

`NOTES.md` was cut at `residents.notes_chars` (6,000) with nothing said, so what Brain wrote last
was what it stopped seeing. Past 80 % of that (`resident::UPKEEP`), `standing` tells Brain to copy
the file to the end of `NOTES.archive.md` and rewrite it to half the budget, keeping the person's
preferences word for word. **Not measured:** a real agent doing either; whether a turn Orochi
started (`brain_result`, `brain_event`) may write Brain's folder was not checked.

## 8. Each member builds its role's way of working

The user's request 2026-12-29: every member should behave as is best for what it does, and grow
that itself. Designed and recorded in `growth-design.md` §15: a member writes and corrects its
role's skills, real checks judge the work that followed them, and a version that does worse gives
way to the one before it, with nobody asked.

## 9. Brain is not a project lead, and does not learn like one

Brain's turns ran the code of a project lead's, so it was shown how roles fare in a folder
where no role works and was told nothing on the turn where it has something to learn. What
Brain does is hand work over, so that is what it grows at (`docs/growth-design.md` §18):

- a project's lead may say what Brain's brief left out, and Brain is shown it, as the team's
  words, in the result and before its later turns;
- on a result Brain may write down how such work should be handed over — which project, what
  the brief must say, when to be woken, what to look at before telling the person — and it is
  judged by how the hand-overs came out, a version at a time, like any team's way;
- before each turn it reads how its hand-overs have come out by project, with how many the
  person took over themselves.

A project's team keeps growing in its own place, as before; nothing of Brain's is put in a
project's memory and nothing of a project's in Brain's except as data in a result.

## 10. Brain above the projects, as headquarters above departments (2026-12-30)

The user's picture: Brain directs, each project is a department. What went down was there
(hand-overs, results, a late hand-over, the project check); what was missing was what goes
up, what goes across, and what holds everywhere.

**A department asks headquarters** (`chat/follow.rs`, `escalate`). When a project's team
cannot go on and the person has not answered, the question used to go to a model with the
conversation's record and nothing else, under Brain's name. Where a resident is there
(`residents.escalate`, on), it now goes to **Brain's own conversation** as a turn of origin
`brain_escalation`: Brain has its notes, the person's standing instruction and policy, may
look at that conversation and any other (`orochi_conversation`, `orochi_workspace`), can
change nothing in that turn, and answers one line and the same JSON. The project's host
looks for the answer (one row, every `BRAIN_LOOK` seconds, only while one is owed), and what
Brain decided goes on in the team's conversation as before (`brain_answer`). With no
resident, a paused one, or no answer in `residents.escalate_secs` (five minutes), a model is asked as
before, now shown the policy. Nobody is notified of the answer itself: it is said to the
team. Work Brain handed over itself never took this path and still does not: its turn has an
outside owner, so a question it ends in goes back to Brain as the result, which answers with
`assign`.

**Headquarters knows its departments.** `orochi_workspace` gives each project a `team`
(`Memory::standing_of`, read without recording anything of the folder): how each role there
has fared and which ways its teams keep, by name and what they are for — never the steps,
which are the project's. Brain is told to look before it hands work over.

**Work across departments** (`after` on `assign`). A hand-over may name earlier hand-overs
of the same Brain by the id their action returned. It waits (`waiting` on its card), starts
by itself when the newest work in each of those conversations has finished, opens with its
own brief and then what those teams ended with (marked as their words, not instructions),
and is never started if one of them failed. **A team that ended asking has not finished**
(`assignments.asks`): what waits for it stays, Brain is told at once and answers that team,
and the rest starts when the answer's work is done. Brain is told of a chain once, when the
last of it is at rest. Released in `settle_assignments`, looked at by Brain's host
(`brain::advance`, `Ready`).

**What holds everywhere** (`resident::POLICY`). `POLICY.md` in Brain's folder is what the
person said holds for all their projects. Orochi takes it only as it stands after a turn
**the person began**, without any line that sends outside, skips a check, destroys, takes
more rights or reads a secret (`memory::unsafe_step`), cut at 1,500 characters, into
`<data>/memory/POLICY.md`; a change made in any other turn — where Brain read a team's or a
program's words — is put back. Every fresh agent session in every project opens with it,
named as the person's and as older than the request in front of it.

`brain_stands_above_the_projects_which_ask_it_wait_for_each_other_and_keep_its_policy`.

### 10.1 What was left open, and closed (2026-12-31)

**A waiting hand-over says what it waits for.** `Activity::waits_for` reads, for each
hand-over it names, the project, what was asked and where it stands (`working`, `asking`,
`finished`, `failed`, `not_started`); it is on the card (`data.waits`, written when the
hand-over is set to wait and again whenever a hand-over of that Brain settles) and drawn by
the window and the phone (`waitStates`, keep them alike). Brain is shown the same list in
front of its turns (`resident::standing`), with the conversation to answer.

**A chain held by a question does not wait for good.** Brain is told at once and answers
the team with `assign`. Where it does not — the question is the person's — the person is
told once, as a mention in the conversation that asked, how much work waits on it
(`Activity::settle_held`, `assignments.held_told`); when that conversation has gone on and
no longer ends asking, `asks` becomes 2 and what waited starts by itself with what the team
ended with. Looked for by the keeper beside the overdue hand-overs: at rest one pass over
`assignments`. A dependent registered after its predecessor had already ended asking is
not told to Brain again; the person is.

**The person writes the policy themselves** (`resident::write_policy`): *Policy for all
projects* in Brain's bar in the window, and `orochi resident policy [words|-]`. Brain's file
and the copy every project reads are written at once, the same lines are left out and named.
On this computer only: another computer's is written there.

**One department asks about another.** Two ways, and they differ on purpose. Projects the
person linked (`org.links`) already message each other's leads directly
(`list_projects`, `message_project`); that was there. For any other project a lead has
`ask_department {project, question}`: the question goes to Brain's own conversation
(origin `brain_escalation`, look only), Brain reads that project and its reply is the tool's
answer, marked as information. Nothing is changed in the other project on a team's word:
work there is the person's or Brain's to hand over. With no Brain the tool says so.

**A question Brain did not get to is taken back** (`Activity::withdraw_turn`,
`residents.escalate_secs`, 300): a turn nothing has run under is marked `withdrawn`, and
the host that already holds it in its queue drops it (`Session::run_turn`), so Brain does
not answer later what a model answered. One that Brain had begun is left to finish; its
answer is read by nobody and changes nothing. A turn Orochi queues for Brain is written
with its origin in one transaction (`queue_for_brain`): between two writes a host took it
for the person's message and handed it to the turn it was in.

`a_chain_held_by_a_question_is_raised_to_the_person_and_goes_on_when_they_answer`,
`a_question_brain_does_not_get_to_in_time_is_taken_back_and_answered_by_a_model`, the
window's `a hand-over that waits says what it waits for…`.

### 10.2 The rest of the list (2026-12-31)

**The policy is written from the phone and from another computer's window too**
(`resident_policy`, `save_resident_policy` on the phone's server; *Policy for all projects*
in the phone's Brain menu). A phone could already change it by telling Brain, so the command
gives it nothing new; the same lines are left out.

**A lead below the top asks about another project too**: `ask_department` is offered to
every seat that may start members, not only the conversation's lead.

**Work made to wait on a question Brain had already heard of is told to Brain again**, once
(`assignments.held_brain`), before the person is: when Brain heard of the question nothing
waited for it, so it had no reason to answer.
`work_made_to_wait_on_a_question_brain_already_heard_is_told_to_brain_again_first`.

**New issues and pull requests are told to Brain with no script** (`github/watch.rs`,
`residents.github_secs`, 900; 0 never looks): the keeper asks the `gh` the person is signed
in to for the newest open issues of each project's repository and queues what is new as an
event (`brain_event`: words as data, no action allowed, Brain tells the person what needs
them). A repository seen for the first time tells nothing. What is kept is the newest number
seen per repository (`<data>/brain/github.json`), never what was read. At rest: one `gh api`
call a repository every quarter of an hour, and none where no project has a GitHub remote,
`gh` is missing or nobody is signed in. Not looked at: comments, reviews, CI runs, labels.
`new_issues_and_pull_requests_are_told_to_brain_and_what_was_open_before_is_not_news`.

**What scheduled work may change is chosen in the window** (the *Scheduled work* menu in a
resident's bar, `set_resident_reach`; the CLI's `orochi resident reach` was the only way).
At the computer itself only: it gives rights there.

**Brain's ways of handing over are a document** (`docs/growth-design.md` §18).

### 10.3 A real Brain above two real teams (2026-12-31)

One isolated data directory, Claude Code only (`haiku` and `sonnet` on the roster), a
resident with the policy "Every Python function has a one-line docstring", projects `api`
and `web`, and one message to Brain: hand `slug.py` to api and, **after it**, `page.py` to
web following the rule api settled on. Four runs; the first three each failed for a reason
no mock had shown, and each was fixed where it was:

1. **Brain never found its tools.** With many MCP servers configured Claude Code lists none
   of their tools and loads one only by its full name; asked for `orochi_workspace`, a Haiku
   found nothing and did both teams' work itself. Claude Code's descriptor now has an `mcp_hint`, as Codex's has for the same reason:
   the full name a tool is loaded by, and that a tool not listed is held back, not missing.
2. **A query of several words found no project.** `orochi_workspace("api web projects")`
   matched the whole string against each name. Any word of the query that names a project
   now finds it.
3. **Brain started writers of its own.** `start_team` is offered to it, its folder is no
   repository, the refusal said only that, and it wrote both projects' files itself. A
   resident's request for a writer is now refused with the way to hand the work over, and
   its note says a project's files are never its to write.
   `brain_is_refused_writers_of_its_own_and_told_to_hand_the_work_to_the_projects_team`.

The fourth run did what the design says: refused a writer, Brain handed api its work
(`assign`), named a wrong id in `after` once, was refused and named the right one; web's
card waited showing what for; api's team finished, web's started with what api had settled
and wrote the same rule; one `brain_result` turn told Brain both were done, about four
minutes after the message. Both files carry the policy's docstring. Each team worked in its
conversation's own worktree and branch, as a hand-over does; api's agent wrote into the
main folder by an absolute path instead.

**Up.** A person's conversation in api that ended with a question (`slug` or `slugify`?)
and nobody answering was raised to Brain's own conversation (`brain_escalation`); Brain
answered `done`: the request had said to ask one question and stop, so nothing was owed.
The route is measured; a decision made in the person's place is not, since the first
attempt at this the lead simply decided for itself and never asked.

**A decision in the person's place** (the same day, four more runs on the same data).
Brain's notes were given one fact no project knew ("a slug or a title is never longer than
60 characters"), and api was asked for `truncate(text, limit=DEFAULT)` with DEFAULT to be
asked for.

1. The real lead did not end its reply with the question: it used its CLI's own question
   tool (an ACP elicitation, three answers: 50, 80, another number). That path asked a
   model once (`chat/answer.rs`), never Brain's conversation; the model knew nothing, left
   it to the person, and the turn stood open for over ten minutes with the answer in
   Brain's notes. **Fixed:** an agent's own question goes to Brain's own conversation first
   (`Job::raise`, the same `brain_escalation`), a model only where there is no Brain or it
   is silent for `residents.escalate_secs`; and where the agent gave a field for an answer
   in words (`_askUserQuestionCustomAnswer`), Brain may give one (`"say"`, stored as
   `typed:<words>`), since the right answer was none of the three.
2. Asked, Brain answered `ask`: the request had said "you must not pick it yourself".
   Both instructions now say that passing on the person's own word from the notes or the
   policy is not deciding for them.
3. Brain then answered 60, naming the day it was said — and the real team refused it as
   "injected", because its request said the person alone answers. That request was mine
   and unnatural; a team that holds to the person's explicit word against Brain's is not
   a fault.
4. With the request a person would write ("DEFAULT is our usual maximum; if you do not
   know it, ask"): the lead asked through its question tool, Brain answered "60" from its
   notes 2026-12-30 (this time among the answers offered), the note in the conversation
   says so, and the same turn wrote `truncate` with `DEFAULT = 60` and 26 passing tests.
   Nobody was asked.

**Not measured:** Brain answering in its own words on a real agent (run 4 offered the
right answer), a Codex question, `ask_department`, a chain held by a question, GitHub
events, other vendors' models, more than one run of each passing case.

**Not built:** the phone choosing what scheduled work may change. **Not measured:** the real
window, a real phone (its typecheck and tests pass; nothing was run on a device), GitHub
itself (the test answers from files).
