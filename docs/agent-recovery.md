# When an agent stops

Orochi uses the reason for the interruption to decide who can continue a request.
An ACP conversation may span several agents. Each agent uses its own session,
supported models, effort settings and authentication.

| What happened | What Orochi does | What you can do |
|---|---|---|
| An agent disappears, times out, loses its connection or reports overload | Looks for another eligible agent. A failed session load can transfer the conversation without a new prompt to the broken session. | Check which agent took over in the conversation. |
| A model is rejected or has its own limit | Excludes the rejected model. A different eligible agent has priority. A different model on the original agent may be usable within the attempt budget. | Check the model roster and any required tools if no candidate qualifies. |
| Another job consumes the selected model's allowance during routing | Ranks the remaining models again before dispatch. A skipped dispatch costs no execution attempt or second routing vote. | No action is needed when another candidate is available. |
| Every available route has exhausted its quota | A chat or desktop host can hold the request until the first eligible route is due to recover. The reset time is an estimate when the provider gives no deadline. | Wait, cancel, or send a new request. |
| All routes are down or incompatible | Reports the blockage and leaves work on disk. Persistent mode stops once usable replacements are exhausted. | Fix the service or configuration and give the next instruction. |
| The selected agent needs sign-in | Records a request for that account. A sign-in command does not send the task again. | Use [`/login`](agent-sign-in.md), complete the provider's flow, then tell Orochi to continue. |
| The user cancels, permission is denied, or the agent returns an explicit refusal or turn limit | Ends the turn. Orochi respects that decision across agents. | Start a new turn if appropriate. |
| The connection ends after a tool call | Passes counts of completed, failed and unresolved calls with the public progress. | Check the external system before repeating anything that might already have happened. |
| A check fails, or an agent broke off and nobody could replace it, in a conversation of the desktop app | Orochi Brain reads the request, the end of the reply, what failed and the plan, and either tells the team how to go on or tells you what it needs from you. At most `scheduler.follow_ups` times in a row (2; 0 turns it off), counted again from your next message. After a service failure it waits first: 12, then 120 times `scheduler.retry_wait_secs` (1 and 10 minutes). | Nothing where it goes on. Answer where it asks. |
| A check's program cannot be started | Says so. It is not counted as a failure of the work, and nothing is learned from it. | Install the program, or name the check in `[evaluator]`. |

Brain never goes on after you stopped the work, a permission was denied, an agent refused, or a
sign-in is needed. A one-shot command, a terminal conversation, an editor's session and the light
level are left to whoever started them. The question goes to an agent you have enabled, with the
request and the check's output in it, and costs what a short question costs there.

At the persistent level a request Orochi Brain hands to a conversation is carried on until its
plan is done, as one you wrote yourself is.

At the persistent level a failed check goes to the lead rather than to Brain. The checks run
after the lead's turn has ended, so the lead does not see them: the next wake carries what the
failed check printed, and the request is not ended by the lead's `STATUS: done` or by a finished
plan while a check fails. After three such rounds in a row it stops and says the checks still
fail. Automated tests only; not measured with a real agent.

## When an agent stops to ask

Work does not stand still because you are away. In a conversation of the desktop app, at any
level but light:

| What happened | What Orochi does | What you can do |
|---|---|---|
| A reply ends in a question to you, or the lead reports `STATUS: blocked` | Waits `scheduler.answer_secs` (300) for you, not at all at the persistent level. Then Orochi Brain reads your request, what you have said since, what is remembered of you and the reply, decides what can be undone (a design, a name, an order of work) and the work goes on. | Answer first, or say afterwards what you want instead: the decision stands in the conversation as Orochi Brain's message. |
| An agent asks a question with answers to pick from | Orochi Brain picks one after the same wait, a minute at most at the persistent level, and notes which and why. | Pick one yourself first. |
| Only you can do it: a payment, a sign-in, publishing or sending something outside, deleting what cannot be got back, or something you said you would decide | Mentions you with what is needed, and goes on with everything that does not depend on it. | Do it and say so. At the persistent level your answer goes on with the same request. |
| A turn ends without asking anything, and its reply says the work you asked for is not done (not begun, left half way, handed to nobody, promised for later) | Orochi Brain reads your request and the end of the reply at once and has the work carried on, at most `scheduler.unfinished` times (3; 0 turns this off) between two messages of yours. What the reply lists as not checked, or offers to do next, is not work left. | Nothing. Stop the conversation to end it. |
| All that is left is to wait for something | The lead ends its reply with `STATUS: wait 40m` or `STATUS: wait 22:20` (a day at most) and Orochi wakes it then. The wait is kept in the store: after an update or a restart the keeper starts the conversation again, where routines are enabled. | Stop the conversation, or say something: that takes its place. |

Orochi Brain decides at most `scheduler.answers` times (20; 0 turns all of this off) between two
messages of yours. A lead that is blocked again just as it was when it was last answered is left
to you. Where no agent can be asked, Brain is asked again after 1, 5, 15, 30 and 60 minutes.

A tool call that needs approval is never answered this way: that is the approval mode's. That
Brain leaves payments and publishing to you rests on its instruction and on what the agents are
told, not on a lock; what an agent may run is still what the approval mode allows. Nothing is
decided in a discussion, by a routine, in a terminal conversation or in an editor's session.

Automated tests cover the mechanism. The judgement was tried on six invented situations with
Claude Haiku (2026-12-26): all six as intended, after two corrections of the instruction. It is
not measured in real work. Whether a reply leaves work undone was tried on thirteen endings with
the local decision model and six with a real agent (2026-12-31), the first of them taken from
turns that had stopped unfinished: all as intended, one run each.

## What follows the work

The replacement gets the task, relevant conversation history, accepted changes to
the instructions, a bounded excerpt of the public draft and workspace context.
Orochi treats partial replies and repository content as untrusted input. The tool
summary omits call IDs, arguments and results. An agent's private reasoning is
excluded. Review public text and workspace contents before allowing another provider
to process sensitive work.

Orochi applies the replacement's [execution profiles](execution-profiles.md) and
checks the candidate's required MCP servers and capabilities. Put requirements that
must hold across providers on a task profile that matches all of them. A local
hook executes with the privileges of the Orochi process and can run on successive
attempts. Use hooks that can safely run again.

An interrupted tool call may already have sent a message, charged a payment or
published a deployment. The handoff tells the next agent to check external state
and ask the user when the outcome is uncertain. A prompt cannot guarantee exactly
one external action. For important writes, use a service that offers an operation
ID, a status lookup or an idempotency key.

## Manage a quota wait

- **Desktop** shows a clock and a waiting status. Hover over the status for the
  local reset time. Choose **Cancel wait** in the composer or the conversation
  menu. Esc in an empty message box also cancels the wait. A stale button applies
  only to the wait originally displayed.
- **Terminal chat** accepts Esc with an empty composer or Ctrl-C to cancel a
  wait. A new request replaces the pending one. Starting another conversation
  with `/new` or switching with `/resume` releases the previous wait.
  From a separate terminal, use `orochi threads interrupt <thread-id>`.
- **Host restart** can restore a saved wait when activity recording is available.
  It resumes the original turn and the unfinished phase of a team workflow.
  The original read-only restriction of a routine survives changes to the
  conversation default. A malformed checkpoint or a stale owner stops recovery.
  A wait kept only in memory ends with its process.
- **Schedules** cannot replace an existing wait on the same thread. A pending
  firing is excluded from final reports and the failure streak. Pausing or
  deleting its routine withdraws the pending firing. A different routine
  cannot cancel it.

The scheduler uses the latest active account, model and matching tier deadline
for each route, then chooses the earliest eligible route. Service outages and
authentication failures have separate handling. The active roster excludes
superseded versions unless explicitly selected.

## Caller boundaries

A one-shot CLI request respects an explicit agent pin. A collaboration respects
its allowed agents, fallback setting and attempt budget. In an interactive
conversation a preferred agent can hand work to another eligible agent. A
bounded retry can still apply when no replacement is eligible and the error
allows it.

For an editor using `orochi serve`, the editor owns the next request once an ACP
response has been returned. The light and hosted paths return ACP stop reasons
for cancellation, refusal and the per-turn request limit. Sign-in returns
`-32000`. Quota exhaustion returns `-32603` with `data.status = 429`,
`data.type = "rate_limit"` and an optional `data.resetAt` in Unix seconds.
Orochi never schedules a second execution of the answered RPC.

See the [verification notes](routing-validation-20261220.md#agent-handoff-and-sign-in)
for fixture coverage and the separate live checks.
