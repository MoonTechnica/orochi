# The board

Written 2026-12-25, at the user's request: the window's **Plan** tab listed the lead's steps as
numbered lines with no status, and nothing in the window said what the team had to do or how far
it had got. The tab is now a **board**: tickets in four lanes that move as the agents work, and
the person can put tasks of their own on it.

This document is the requirements, the design, and what was and was not checked.

## 1. What it has to do

| # | Requirement | Where it is met |
|---|---|---|
| R1 | Show what the team has to do and where each piece stands, at a glance | Four lanes: to do, doing, blocked, done; a progress bar and `done / all` in the head; the same count on the tab while the pane is out of sight |
| R2 | Be worth looking at in an ordinary conversation, not only where a lead keeps a plan | The lead's own checklist (ACP `plan` updates, which most agents send unasked) is the board where it kept no plan with `set_plan` |
| R3 | Show who is doing what | A ticket carries the member doing it (face and name), what that member is on, and how far its own checklist has got |
| R4 | Move in real time | The board is part of the `team` snapshot the window already reads at every change; a ticket that changed lane is animated there |
| R5 | The person can add tasks | A task is added, reworded, moved, deleted and handed to the team from the board |
| R6 | Cost nothing extra | No new request: the old pane asked `board` once per change, the new one asks nothing. Drawn only while in sight; a ticket's node is kept while the ticket says the same |
| R7 | Stay true | A ticket is moved by whoever it belongs to. The person cannot drag an agent's ticket to "done": the board would then say something nobody did |
| R8 | The side pane can be resized by mouse | See §6 |

## 2. What a ticket is

Nothing on the board is a record of its own except the person's tasks. `activity::board`
(`src/activity/board.rs`) joins five sources into `Team::board`, in this order:

| `by` | Source | Status comes from |
|---|---|---|
| `lead` | A step of the lead's plan (`set_plan`, `threads.management`) | The step's status as the lead last gave it |
| `you` | A row of `tasks`, the person's own | The person, or the lead once a step of its plan names the task: whoever moved it last |
| `member` | A member with an assignment (`v_members.title`) that no plan step names as `owner` | Its seat: live is doing; `done` is done; `failed` and `cancelled` are blocked, with `failed` / `stopped` as the note |
| `agent` | The newest ACP `plan` item of the lead's seat in its last three turns, only where the lead kept no plan | `pending` / `in_progress` / `completed` |
| `part` | The parts the newest divided turn was cut into (`parts`) | The part's state |

A helper that only looks over running work (`chat::look_over`) is Orochi's own check and is no
ticket.

Each ticket has an `id` that is the same at every reading (`s:<the step's words>`, `t<number>`,
`m:<member>`, `a:<the entry's words>`, `p:<part>`), which is what lets a client keep and move a
card instead of drawing the board again.

### What `set_plan` gained

A step given as an object may carry, besides `step` and `status`:

- `owner`: the helper doing it, by name. The member's assignment is then that ticket, with the
  member's face, live state and checklist progress, and not a second one.
- `task`: the number of the person's task this step is. A step opening `#3` says the same.
- `note`: why it is blocked or what it waits for.

`Plan::at` records, per step, when it came to its status: a step keeps its time while the lead
writes the plan again and gets a new one when its status changes. These are parallel vectors
beside `plan` and `status`, as `status` already was, all `#[serde(default)]`, so a plan saved by
an older version reads as before.

`set_plan`'s answer lists the person's tasks (`tasks_of_the_user`) so the lead can name them.

## 3. The person's tasks

`tasks` (`thread_id`, `n`, `title`, `status`, `asked_at`, `told_at`, timestamps) lives in
`activity.sqlite3`: the person's words, so content, never telemetry. `n` counts from one within
the conversation, so the person and the lead can both say `#3`. At most 200 per conversation,
2,000 characters each. Deleted with the conversation.

Only the window writes this table and only the host writes the plan, so neither reads, changes
and writes back what the other owns.

**Adding and asking are two things, and adding while the team works does both.**

- At rest, a new task is put in *To do* marked *not asked yet*. Nothing is sent to anyone.
- *Ask the team* hands it over: the task is marked asked (and under way if it was to do) and a
  message in the person's own language (`Please take task #3 on the board: …`) is sent as any
  message is. A turn under way receives it as steering does; otherwise it starts a turn.
- While the conversation is working, adding a task asks for it at once. The field says which of
  the two will happen before Enter is pressed.

No new way into a running agent was built for this: the message is the person's message.

**What makes an agent use the board.** Three of the five kinds of ticket need nothing from the
agent: a member's assignment, the parts of a divided turn, and the lead's own checklist (ACP
`plan` updates, which Claude Code and Codex send unasked for multi-step work). The lead's note
(`mailbox::prompt_note_for`, a manager) says, in one sentence (the note is held under 2,500 characters by a test), that the person
watches a board, to keep its own todo list current while it works alone, and to keep `set_plan`
with an `owner` per step once it has helpers or stages; it said only "for work in several long
stages" before.
The persistent level's brief already required the plan and now names `owner`.

**Measured 2026-12-25, one run:** a real Claude (Haiku) asked for a small command-line program
(four files and their tests) under that note wrote no plan and no checklist, so its board was
empty for the ten minutes it worked. Words do not make a board, so three things are Orochi's own:

- **A request is a ticket** (`board::requests`, `by: "request"`): each message of the person's,
  with the turns Orochi ran for it afterwards, is `todo` while it waits, `doing` while any turn of
  it runs, `done` when it ended having changed a file or taken a minute (`WORK_MS`: a word of
  thanks is no ticket), and `blocked` where it failed or was stopped after changing something. The
  newest is left out where the lead's own steps or checklist already describe that work, and a
  request that is a board task or a member's piece is not shown twice. Its title is read through
  `items_said`, an index of the messages alone, so nothing scans the conversation. On the same
  recorded run the board then showed the request under way.
- **A ticket says where it fell behind** (`Ticket::behind`): `ended` on a step whose owner is no
  longer working while the step is still open, `idle` on anything under way while no turn runs and
  no member works. The window marks both.
- **The lead is told** (`Activity::behind`): in the answer to `set_plan` (a helper at work that no
  step names, a helper that ended on an open step, an asked task that is no step) and at the start
  of its next turn (those, and what was left as doing). A step with no `owner` that is a member's
  assignment word for word is that member's, so the pair is one ticket.

Not measured: a real lead acting on what it is told, a real lead with helpers, Codex (its account
was spent that day).

**What the agent is told.** The agent of the next turn is told once (`Activity::tell_tasks`,
beside the leftover note in `chat::Session::execute`) which tasks were asked for, with their
numbers, and to carry each as a step with `task` where it keeps a plan.

**The persistent level.** A task that was asked for and that no step of the plan is counts as an
open step (`Plan::with_tasks`), so the lead is woken for it like any other. A task never asked
for is a note to self and keeps nobody working.

**Who wins.** Where a step of the lead's plan is the person's task (by number, or in the same
words), the ticket keeps the person's wording and stands where it was moved last: the step's
`at` against the task's `updated_at`. The person reopening a task the lead called done is
therefore the last word until the lead moves it again.

## 4. The window

`desktop/src/app.js`, "The board". The **Plan** tab is **Board**.

- **Lanes** stack in a narrow pane and stand side by side from 640 px (a container query, so it
  follows the pane and not the window). The button in the head widens the pane to fit them and
  puts it back.
- **A ticket** shows its title (three lines; a press opens it whole), what its owner is doing
  now, a note, and one line of marks: who, the task number, the owner's checklist progress,
  *waiting for you* where the member asks something, and how long it has stood there.
- **Done** shows the four finished last; the rest are asked for.
- **Next step, open questions and decisions** of the lead's plan are on the board too. The old
  pane showed only the next step.
- **Side by side, the lanes reach the foot of the pane**, so the whole height takes a dropped
  ticket. Under them (the user's request the same day: the lower half was empty):
  **By owner**, one row per holder (the lead, each member, the person) with what it is on now
  and how many of its tickets stand where, shown from two holders up, and a press leaves only
  that holder's tickets lit; and **Recent moves**, the six tickets that changed last, newest
  first, a press opening the ticket. Both are read from the tickets already there.
- **The person's own ticket** can be dragged to another lane, and has *Ask the team*, *Move*,
  *Edit* and *Delete* when opened and on a right-click. Dragging follows the pointer on the
  window, as the panel edges do, because HTML drag and drop is taken by the webview for files.
- **An agent's ticket** offers nothing but, for a member's, the way into its thread.
- **Enter** adds a task; Enter that settles an input method's composition does not.

Colour follows the window's palette: near black and white, and red only for what is stuck. Where
a ticket stands is said by its lane and its mark.

### Cost

- The board rides in `team`, which was already read once per change. The `board` command the old
  pane called once per change is no longer called.
- Out of sight the pane is not drawn; only the tab's count is set.
- A drawing is skipped when what it would show is the same string as last time. Otherwise each
  ticket's node is reused unless that ticket changed, and lanes are arranged with `arrange`,
  which moves only what is out of place.
- No timer. "12m" on a ticket under way is brought up to date when something is drawn anyway.
- In the core: the person's tasks by primary key; each member's and the lead's newest checklist
  through `items_attempt` (`max(id)` over `attempt_id, kind`), never a scan of `items`
  (`the_board_is_read_without_scanning_the_conversation`).

## 5. Elsewhere

- `orochi threads team <id>` prints the tickets that are not plan steps as `board [status] …`
  under the plan it already printed.
- The phone's server allows `task_add`, `task_set`, `task_delete` and `task_ask`, and `team`
  carries the board, so another computer's window has the same board.

## 6. The side pane's edge

Resizing existed: `#side-resizer`, dragged, with the arrow keys, double-click to reset. It was
reported as missing. Read from the stylesheet: the handle was seven pixels with four of them over
the conversation, where the conversation's scroll bar is, leaving three to take hold of. It is now
twelve wide with eight inside the pane, and the pane may be as wide as 1,100 px (it was 640)
short of the conversation's readable column, which is what the four lanes need.

## 7. Checked, and not

Checked by tests: the join and its rules (`tests/activity.rs`, two tests), the window's drawing,
adding, asking, moving and deleting, and that kept tickets are the same nodes
(`desktop/tests/ui.test.mjs`, four tests).

Checked by hand in Chrome against `desktop/src/preview.html`, with a real mouse: stacked and
side-by-side layouts, dragging a ticket to another lane, dragging the pane's edge from inside
the pane.

**Not checked:**

- The real window (WKWebView): the animation, the container query and the edge were seen in
  Chrome only.
- A real agent: that a lead gives `owner` and `task` in `set_plan`, and that it marks a task
  done. Where it does neither, a member's ticket and a plan step can say the same work twice,
  and the person's ticket stays where the person left it.
- A task asked for while an agent that does not steer is in its turn.

**Not built:**

- On the phone: moving a ticket by dragging (a sheet lists the lanes), who holds what and what
  moved last, and the count on the tab.
- Ordering tickets within a lane by hand, due dates, labels, assigning a task to a member from
  the board.
- The person moving an agent's ticket (§1, R7), or commenting on one.
- A one-shot `orochi "…"` and `collaborate` record no person's tasks; their plan steps, members
  and parts are on the board as for any conversation.

## The phone (2026-12-26)

The conversation's **Work** tab opens with the board (`mobile/apps/app/src/ui/Board.tsx`, logic
in `mobile/packages/core/src/board.ts`), read from the same `team` answer the tab already asked
for, so it costs no request of its own. The lanes stand **side by side in the window's order and
are swiped across** (the user's word the same day: one under another, a board was a list), each a
little narrower than the screen so the next shows at the edge, with the four lanes and their
counts as tabs above that follow the swipe and jump to a lane when pressed. It **opens on Doing**,
else on Blocked: a phone is looked at to learn what is under way and what is stuck. A ticket carries what
the window's does (owner, what it is on, its own checklist, the marks, how long). The person adds
a task in the field above the lanes, and a press on a task of their own lists asking the team,
the lanes, editing and deleting; a press on a member's ticket opens its thread. A desktop older
than the board sends none, and the tab shows what it showed before.

**One board for a computer, and one for all of them** (the user's design 2026-12-26: across
computers on the phone's home, one computer's on its own screen). `Activity::boards` answers what
is still open in every conversation of a computer in one request (`boards` on the phone's server):
conversations under way or touched within `BOARDS_DAYS` (14), the `BOARDS_MAX` (40) touched last,
only those with a ticket not done, each with its `done`/`total`. The phone's home has a **Work**
tab (`all-work.tsx`) that asks every paired desktop, and a desktop's own screen has one
(`(sections)/work.tsx`) that asks that desktop; both draw `BoardAcross`: the lanes without Done
(what is finished is counted, not listed), each ticket under its conversation's name (and the
computer's, where there are several), what waits on the person first, and a press opens the
conversation. It is read while the tab is in sight: every 20 s, and on one computer's screen also
0.6 s after anything changed there. At rest it costs a desktop one read of up to 40 boards each
time; nothing reads it while no phone shows the tab. A desktop older than this answers an error
and is named under the board as needing an update.

Checked: the logic's tests, the app's type check, and the web build at a phone's width against
`tools/mock-server.mjs` (which now keeps tasks): adding, the sheet, asking, the lane it opens
on, a lane tab's press and the tabs following a scroll, both boards of many conversations and a
press on a ticket there opening its conversation. **Not checked:** a
real phone, a real desktop.
