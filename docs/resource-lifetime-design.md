# What Orochi and its agents leave running, and when it ends

The user's request (2026-12-24): what is no longer needed is given back, what the agents start
included. Measured that day on a 64 GB Mac that had become unusable (24 of 25.6 GB of swap in use):

| Held | Size | Why it was still there |
|---|---|---|
| `llama-server` for the decision model | 8.6 GB | started without `-c`, so it reserved a 262,144-token context; the model is 3 GB on disk |
| A desktop editor, five windows | 17 GB | at least one opened by an agent with `open -a` and never closed |
| `devenv` and `node` processes | 16 GB | among them dev servers agents started with `nohup … & disown`, which leaves the agent's process tree |
| iOS Simulator | 5.4 GB | a simulator `simulator_attach` boots was never shut down |
| the window's page | 1–3.5 GB | it read the whole conversation (22 MB) at every change |

## Rules

1. **Everything started has an owner and an end.** An agent's processes belong to its lease, the
   lease to a conversation. What is not a process of ours (a simulator, an app) is written down
   where it is started.
2. **Short memory shortens the wait, it never changes who may be ended.** `resources::room` reads
   the machine: `plenty`, `tight`, `short`.
3. **What may be in use, may hold unsaved work or is the person's is never ended by Orochi.** An
   app is only listed, and closed by the agent that opened it or by a press.
4. **Whoever is affected is told.** The agent hears at its next message what it left and what was
   stopped; the person sees everything under Settings → Resources and in `orochi resources`.

## Lifetimes

| What | Plenty | Tight | Short |
|---|---|---|---|
| Agent kept for the next message | `scheduler.keep_warm_secs` (600) | 60 s | ended with its turn |
| Decision model | `decision.idle_secs` (1800) | 120 s | 30 s |
| Process an agent detached | `resources.left_secs` (3600) | `resources.tight_secs` (600) | 60 s |
| Simulator Orochi booted | the same | the same | the same |
| Browser tab of the person's, unseen | 60 min | 10 min | 1 min |
| Looking models up (a whole agent session) | runs | waits | waits |
| A further helper beside a running one | started | started | refused, with the reason |
| Another agent | started | a helper waits, below a fifth free | waits |
| App an agent opened | listed | listed | listed |

The clock of something left starts at the last of: the agent's end, the end of the conversation's
latest turn, and the last time it was seen in use. A turn that runs or waits stops the clock. A
deleted conversation ends it at once. In use means a client is connected to a port it listens on;
for a device, that a session drives it, someone watches it, or Simulator.app is open.

## Starting another agent

Every agent is a process of about 520 MB (Claude, measured), so what makes a machine unusable with
many teams is their number, and it was not bounded. `resources::admit` stands before a turn starts
its agents, wherever it runs, and holds only what is new: nothing that runs is ended for it.

- Those that wait are in one line for the whole machine (`<data>/starting.json`, behind a file
  lock): what the person asked for first, then helpers, each in the order it came.
- What the person asked for starts while the machine is not `short`; a helper leaves a fifth of the
  memory free. Swap alone holds nobody, since it stays used long after a shortage.
- An agent let in counts as 600 MB for twenty seconds, before a reading shows it. Thirty started
  at once would otherwise all find room.
- Nobody waits for nothing: with no other agent up it starts at once, and a helper starts beside
  one other, which may be the lead waiting for it.
- Nobody waits for ever: after `resources.wait_secs` (600; a fifth of it for the person's; 0 never
  waits) it starts anyway, at most one a minute.
- A turn that takes up its own agent, kept from the message before, does not wait.

The conversation says *Waiting for free memory* (the `memory` stage) and so does a helper in the
lists of agents (`v_roster.doing`). Routing advisers, classifiers and account readings are not
held: they are short. Not measured: a machine really filled by real agents.

## An agent that grew

The user's word (2026-12-25): an agent such as Codex comes to hold tens of gigabytes, and how well
memory is given back decides whether Orochi can be used at all. An agent's memory is in three
places, and each has its own way back (`resources::Weight`, the agent's own footprint and that of
everything under its lease):

| Where it is | What gives it back |
|---|---|
| The agent's own process (a leak, a long session) | Only its end. Between two messages it is not kept (`Client::rest`) once it and what it started hold `resources.agent_mb` (3072; half while memory is tight; 0 never looks): it ends with its turn, the conversation says so, and the next message loads the same session in a new process. Every round of work at the persistent level is a turn, so hours of work pass through this. |
| What it started and still has (a server, a watcher, a build) | Only the agent knows what the work still needs. While memory is not plentiful and those hold the limit, it is told in the turn it is in, with names, pids and sizes, at most every fifteen minutes (`acp::Client::deliver`, agents that take a message into a running turn). |
| What it left behind | As before: `<data>/left/`, by time. |

During a turn the agent itself is never ended for its size: a tool call or an answer under way
would be lost. Where it alone holds the limit while memory is short, the conversation says once
that it is started again when the turn ends.

Measured: a Claude with its servers holds 0.5 to 1.4 GB. **Not measured:** a real agent that
grew, a real agent ending something on being told, what a restart costs a long Codex session.
**Not built:** ending a grown agent in the middle of a turn that runs for hours, and limiting the
MCP servers each agent starts (35 to 200 MB each, measured).

## Orochi's own memory

On macOS 27.2.1 a buffer of some megabytes that grew as it was written stayed in the process's
footprint after it was dropped, as much again each time (forty of 30 MB: 1,149 MB): the system's
`realloc` of a large block. A conversation made into JSON is such a buffer, in the window at every
read. `returning.rs` is the allocator of every Orochi program there and moves such a block by hand
(61 MB for the same forty, no slower); reading every conversation four times held 537 MB before
and 177 MB after, no longer growing. SQLite's own allocations are not covered.

## How a process is known to be an agent's

`process::supervise` follows the agent's process tree twice a second, which misses what leaves it
faster than that. So each launch carries `OROCHI_LEASE=<id>`, which everything started below it
inherits, and the supervisor reads it from every process it has not seen. macOS hides the
environment of its own protected programs (`/bin/sleep`), which only the tree can follow.

Orochi's own servers for the whole machine (the browser, the decision model), which an agent's
tool may be the first to start, are never the agent's, and the mark is taken off them.

A supervisor ends a process group only where it leads it. Found while testing this: started in a
shell's group, it ended everything else the shell was running.

A process whose parents no longer lead to the agent is **detached**. When the agent of a
conversation's own session ends, the rest of its tree is ended as before and the detached ones are
written to `<data>/left/`, where one process per machine (`orochi --internal-leftovers`) keeps
time. Helpers, one-shot runs and agents that crashed leave nothing. A process with a terminal
(a `tmux` someone is attached to) is let go of altogether.

`<data>/left/` holds program names and ports, never a command line.

An Android emulator is a child of the agent's own tool server and ends with it.

## Memory, processor and graphics of Orochi's own

- **The decision model** runs with `--ctx-size 32768 --parallel 4 --kv-unified`. Measured
  2026-12-24 on lev: 1.5 GB against 8.6 GB, and three by-hand checks (model and effort, scale,
  dispatch) printed the same answers in the same time.
- **An updated server is replaced.** A decision server whose program file changed ends once it has
  not been asked for 30 seconds, and the next question starts the new one. After the update to
  0.1.62 the old one, 8.4 GB, was still being used.
- **Agents give way.** An agent, everything it starts and the checks Orochi runs have a lower
  priority (`nice` 10, `process::give_way`). Builds and tests of several agents take every core, and
  at the same priority everything else waited. Measured with 36 busy processes on 18 cores, two runs
  each, for a few milliseconds of another program's work: 95th percentile 33 to 44 ms at the same
  priority, about 8 ms at the lower one, 7 ms with nothing running. With cores to spare they are as
  fast as before. A development server an agent leaves, and a browser its tool was the first to
  start, have it too, since a priority cannot be raised again without root.
- **An agent holds one session.** Orochi opens one to read what an agent offers and another to work
  in, and the first stayed open. Claude Code runs a process per session with every MCP server beside
  it, so each agent was there twice. It is closed (`session/close`, where the agent takes it) once
  the other is open: 1,076 MB with both, 520 MB with one, measured on the real adapter.
- **The window reads what changed.** `Activity::thread_since` answers from a point of the `changes`
  feed with the rows that moved and how many there are now; a holder whose count differs reads the
  whole again. What the window never draws (a call's raw output, an agent's list of commands) is
  left out.
- **The window never waits for the store.** What an agent is doing is looked up by its attempt
  (`items_attempt`), not by reading every item there is: with 14,787 items the list of a
  conversation's team took 1,630 ms and now takes under 1 ms, measured on a copy of a store in use.
  It was read at every change, on the thread that draws, so the window stood still while agents
  worked and got slower with every conversation. Reads run on another thread as well.
- **A program is asked what it can do once**, until its file changes. Reading the settings had
  started a 313 MB CLI again each time.
- **The window holds what is shown.** It is given the first 2,000 characters of a tool's result and
  asks for the rest when someone opens it, and the steps of a folded section are made when it is
  unfolded. One long conversation was 30.2 MB and is 7.3 MB (measured on the same copy).
- **What is polled does nothing while nothing changed.** The window reads at most three times a
  second, and every two seconds while hidden. A conversation's host reads its store when something
  was committed to it, or once a second; it had read the seats at work ten times a second, 15 ms
  each on a store in use without the index and 0.2 ms with it. The simulators are listed only
  while an agent drives one or the tab is open: listing them starts three programs and takes about
  200 ms, and was done every four seconds. Folders without a readable `HEAD` ask `git` at most
  every ten seconds instead of at every change (32 ms a read of the sidebar, now 3 ms).
- **A host whose store was deleted leaves**, and Brain's going on by itself is counted in the
  process as well as in the store, so it ends where the store cannot be written.
- **A window nobody can see** asks for no browser frames and pauses its animations
  (`data-unseen`), so it asks nothing of the graphics processor.
- **A browser tab unseen for long** is closed and opened again at its address when shown. What was
  typed into the page is lost.

`orochi resources` and Settings → Resources show memory, processor and (macOS) graphics use, each
thing held with its conversation and when it ends, and stop it on request.

## Not covered

How many builds run at once and what they take (only the start of agents waits for memory), the disk they write to, containers an agent starts, a remote machine's processes, Windows, an app opened by a script
outside the project whose command and output do not name it, and the memory of apps that are not
Orochi's.
