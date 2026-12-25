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
