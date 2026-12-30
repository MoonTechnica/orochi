# Growth: Members and Teams That Learn

Written: 2026-12-02. **Status: G0 (§12), the first part of G1 (§13) and members' own skills (§15, §16) built and covered by
automated tests only; nothing in §15 has run against a real agent. Everything else from §4 on is design only.** §3 was read from the
code and the existing designs and is cited; §1 is what the user asked for; §4 onward are proposals,
and every one the user has not yet confirmed is marked *proposed*. Every number marked *Orochi's* is
a starting value chosen here, not a measurement.

## 1. The goal, in the user's words (2026-12-02)

Orochi's agent team should **grow on its own, as OpenClaw does**: each member grows, and the team
grows as a team. And what is learned must be **kept in its place**: what helps any team may travel
across teams and projects; what belongs to one project stays inside it; and some of what one project
teaches must never reach another (a client's rules, names, numbers).

Two answers from the user the same day:

- **A place is a repository, or a working directory where there is none.** Knowledge is closed
  inside the place it was learned in.
- **Whether an item may travel depends on its content**, not on a fixed default. Orochi decides per
  item.
- **It is self-growth: the person does nothing.** No approval, no review screen, no sorting of
  items. The most the person does is tell the AI something in words ("keep client A's work to
  itself", "forget that"), and Orochi carries it out.

## 2. Sources

| Source | Gives | Where |
|---|---|---|
| [OpenClaw Dreaming guide](https://dev.to/zacvibecodez/openclaw-dreaming-guide-memory-consolidation-explained-2hb2), [self-improving-agent](https://hub.openclaw.ai/pskoett/self-improving-agent), [architecture monograph](https://majid-mazouchi.github.io/autonomy/assets/posts/openclaw-architecture.html) (community pages, not OpenClaw's own docs) | `SOUL.md` / `AGENTS.md` / `MEMORY.md` injected into every session; *Dreaming* consolidates logs into `MEMORY.md`; self-improving skills; the January 2026 ClawHavoc incident, where malicious skills wrote payloads into `MEMORY.md` and `SOUL.md` to persist | §4, §8 |
| [Dream Selfimproving security audit](https://clawhub.ai/luis1213899/dream-selfimproving/security-audit) | A consolidation skill criticised for broad persistent memory and skill-modification authority without user control | §8 |
| [Hermes Agent docs](https://hermes-agent.nousresearch.com/docs), [closed learning loop](https://dev.to/nilambuilds/the-anatomy-of-a-self-improving-ai-agent-how-hermes-agents-closed-learning-loop-actually-works-4jk7), [wiki](https://weihaoqu.github.io/learnAIDoc/wiki/hermes-agent-self-improving-ai/) | Skills (`SKILL.md`) extracted after non-trivial work and refined in use; cross-session search; the gain is described as unproven | §4, §7 |
| Voyager, Reflexion, Generative Agents, Letta sleep-time compute, ACE (Agentic Context Engineering), ChatDev experiential co-learning, MetaGPT SOPs (papers, from memory; not re-read for this document) | Verified-only skill library; verbal reflection after failure; reflection over a memory stream; consolidation while idle; playbooks updated by delta, not rewritten; team-level experience | §4 |
| `src/memory.rs`, `src/resident.rs`, `src/storage.rs`, `src/org.rs`, `src/learning.rs` at `ca842c7`; `resident-agent-design.md` §12, `resident-organization-design.md` D3/S4, `personalization-design.md` | What exists | §3 |

## 3. Where Orochi stands

| Fact | Where |
|---|---|
| A **place** already has an identity for any directory: `Store::repository_id(root)` is a salted hash of the root path, used for repositories and for a resident's home alike | `src/storage.rs:238`, `src/resident.rs:79` |
| Memory has two scopes, `User` (`USER.md`) and `Repo` (`repos/<repository_id>/MEMORY.md`); the classifier picks repo scope unless the user says it holds for every project; a repository's notes never reach another's prompts | `src/memory.rs:25,164`, CLAUDE.md invariants |
| A resident keeps `NOTES.md` in its home, written by the resident, injected up to `residents.notes_chars` | `src/resident.rs:19,96,122` |
| Roles are data and agents may create and update them | `src/org.rs`, commit `fbd193c` |
| Routing learns success, latency and tokens per (agent, model, task type, complexity, reasoning, mode) from verified outcomes and weak feedback; it carries no content | `src/learning.rs` |
| A member is a name within a conversation, continued by its name; members' own notes, skills, reflection and team-level learning are **not built** | `resident-organization-design.md` S4 |

Orochi's members are **not models**: the scorer may run the same member on Claude one day and Codex
the next. Growth therefore cannot live in weights. It lives in two things:

1. **Text** — notes, skills, role definitions, the team's playbook: what a member reads at the start.
2. **Statistics** — who does what kind of work well, measured; content-free.

OpenClaw and Hermes have only the first. Orochi has the base of the second already.

## 4. What grows

### 4.1 A member

| # | Feature | Content |
|---|---|---|
| M1 | Identity | A member's standing text (role, duty, manner): the same file whatever model runs it |
| M2 | Notes | `NOTES.md` per member (D3 of the resident organization), summary first, bounded on injection |
| M3 | Reflection | After a turn or an assignment, a few lines on what worked and what blocked it — written after a failure (Reflexion) or after a **verified** success, never after an unverified one |
| M4 | Skills | A procedure (`SKILL.md`) extracted only from an `Outcome::Success` run (Voyager's rule: only what passed real checks); retrieved by task type, language and place; created and refined in use **without approval** (the user, 2026-12-02); versioned, and a version that does worse is withdrawn by §7 |
| M5 | Track record | Learning gains a role axis, so "as reviewer, Codex does well" is learnable |
| M6 | Growth log | What each member learned, shown in the window and from the CLI |

### 4.2 A team

| # | Feature | Content |
|---|---|---|
| T1 | Retrospective | After a collaboration, a team turn or a routine: hand-off stalls, merge-trial `overlap`, `VERDICT: fix` counts, rework |
| T2 | Playbook | An organization-level text for the lead: how work of a kind was divided and which roles it needed; updated by delta (ACE) |
| T3 | Composition | (task type × roles hired) → outcome, read by `collaboration/plan.rs` and by a lead hiring |
| T4 | Who knows what | Members' strengths from M5 and M2, read by the lead and by `decision::addressee` |
| T5 | Credit | Which member a team's success or failure belongs to, from per-worktree checks and review verdicts |
| T6 | Role evolution | A change to a role is adopted by Orochi with its evidence, measured as §7 measures any item, and rolled back by itself when it does worse; history kept |

## 5. Places and scope (*proposed*)

### 5.1 The place

A **place** is a git repository — keyed by its **git common dir**, so all its worktrees are one place,
as the mailbox already scopes peers — or, where there is no repository, the working directory
(a resident's home, a plain folder). Its key is `repository_id` as today. *Proposed*: today
`repository_id` hashes the root, so two worktrees of one repository would be two places; the key
moves to the common dir for knowledge only.

### 5.2 Scopes

| Scope | Example | Read by |
|---|---|---|
| `user` | The person's preferences (today's `USER.md`) | Every session |
| `general` | A language's pitfalls, how to divide design work, a reviewer's checklist | Every team and member, in any place |
| `place` | This repository's layout, its build commands, its conventions, its domain | Sessions in this place only |
| `sealed` | A client's rules, names, figures; anything that must not leave | Sessions in this place only, and **never promoted** |
| `thread` | What matters to one conversation | That conversation only |

A member's text is split the same way: what it carries everywhere (`general`) and what it opens only
in one place (`place`, `sealed`). The same reviewer brings its craft to every project and remembers a
client's rules only inside that client's repository.

Statistics (§3) carry no content and stay shared across places as today.

### 5.3 Content decides (the user's answer)

Each new item is labelled by **what it says**, at capture, by the model that already reads the text
(the decision model or the classifier, §3 of `personalization-design.md`), as one more typed
question: `general`, `place` or `sealed`, with a probability.

The two mistakes do not cost the same. An item kept in its place that could have travelled is
learned again elsewhere; an item that travels when it should not have is a leak that cannot be
taken back. So the bar is asymmetric:

1. `sealed` wins whenever it is said at all above a low threshold (*Orochi's*: 0.3), and an item from
   a place sealed at the person's word (§5.4) is `sealed` whatever the label.
2. `general` is taken only above a high threshold (*Orochi's*: 0.8) **and** after the leak check
   (5.5) passes on the rewritten text.
3. Anything else, and every failure to label, is `place`.

This is the decision model's existing rule in another chair: an unsure answer never replaces the
safe one.

### 5.4 A place's own setting

`[places.<id>] share` — `open` (the default: content decides) or `sealed` (nothing learned here
leaves; for client work). A place may also belong to a group (§5.8). A sealed
place still **receives** `general` and `user` knowledge. The person does not edit this: saying
"don't take anything from this project elsewhere" to any agent is read by the classifier (as a
`remember` is read today) and Orochi sets it; a sealed place's items already promoted are withdrawn
from `general` at once.

### 5.5 Promotion and the leak check

An item becomes `general` only through a **rewrite**: the labelling model restates it without the
place's particulars. Before it is stored, Orochi checks mechanically that none of these remain:
the place's path and name, its remote URL, file and identifier names that occur in the place's tree,
names from `sealed` items, and anything that looks like a secret (the patterns `mcp::WITHHELD`
already knows). A failed check keeps the item in its place. The original stays in its place too;
the general item records that it came from a place (the hash, never the path).

An item learned in two or more places independently is a stronger candidate (*Orochi's*: counted,
not yet used as a gate).

### 5.6 Injection is filtered by Orochi

What a session is given is chosen by Orochi from the session's place — never by asking an agent
what it may see. This extends the invariant that a repository's notes never reach another
repository's prompts to members' notes, skills, playbooks and role texts.

### 5.7 The person only speaks

Nothing waits on the person. Every item records its scope, where it came from (place, thread, date)
and where it was used since, so that an instruction in words can be carried out: "that is client
A's, keep it there" demotes and seals, "forget that" deletes, "use that everywhere" promotes (still
through the leak check). An item placed by such an instruction is never relabelled by Orochi. The
window and the CLI may **show** the growth log; they are never a step anything waits for.

### 5.8 Groups

Knowledge that is neither general nor one repository's — one company's conventions shared by its
frontend and backend repositories — is shared within a **group** of places. Without groups it would
stay `place` and be learned again in every repository; that is safe but certain to be needed, so
groups are part of the foundation (G0). Nothing is asked of the person:

- **Inferred**: places whose git remotes share one owner (`github.com/<owner>/…`, the same host and
  owner) form a group; a place without a remote, or one marked `sealed`, is in none.
- **By words**: "share this between the web and api repositories" makes or changes a group, and
  "keep this one to itself" seals a place and takes it out of its group.
- A fourth label, `group`, joins §5.3's: taken above the same high threshold as `general`, after the
  same leak check against each member place's particulars except the group's own.

## 6. Where it is kept (*proposed*)

Content, so beside `activity.sqlite3`'s rules, never in telemetry: plain Markdown the person can read
and edit, under `<data>/knowledge/` — `general/`, `places/<id>/`, and per member
`members/<member>/{general,places/<id>}/`. A place's sealed items live only under its own folder.
Telemetry gains at most a role key on a run record (`#[serde(default)]`), no text.

## 7. Does it help? (measured from the start)

The gain from self-written skills and notes is unproven, Hermes's included. Injection is an arm:
the bandit compares runs with and without an item; `benchmark` replays paired cases; an item that
lowers verified success, or costs more tokens than it saves, is withdrawn automatically and the
growth log says so. Nothing in §4 ships without this.

## 8. Safety

- **Untrusted input does not become identity.** An item learned in a run that read web pages, a
  browser tab or text from outside the place is marked; it stays `place`, never reaches M1, a role,
  the playbook or `general`, and is used only after a later run that used it passed real checks
  (ClawHavoc's path was exactly a payload written into the persistent files). Because no person
  reviews anything, this rule and the leak check are the whole defence and are pinned by tests.
- **No agent writes a knowledge file.** A member hands its reflection, skill or role change to
  Orochi (in its reply's trailing JSON, as `remember` and `{"parts": …}` are handed over today), and
  Orochi writes it after labelling, the leak check and §8's marking. This keeps the memory invariant
  — only Orochi writes memory — while nothing is asked of the person.
- Forgetting as `memory.rs` does it: an item unused for long expires (*Orochi's*: 90 / 180 days by use
  count); a person's own lines never expire.

## 9. Build order (*proposed*)

| Step | Content |
|---|---|
| G0 | Places keyed by git common dir; `share` setting; groups (§5.8); scope labels and the leak check, applied first to today's `memory.rs` items |
| G1 | M2 notes and M3 reflection, scoped; M6 growth log; §7's measurement |
| G2 | M4 skills from verified runs; M5 role axis; §8's marking |
| G3 | T1 retrospective, T2 playbook, T4 who knows what, T5 credit |
| G4 | T3 composition, T6 role evolution, consolidation while idle (OpenClaw's Dreaming, as a keeper routine under the routine budget) |

## 10. Decisions (2026-12-02)

- The person does nothing; growth adopts automatically, kept safe by §5.3's asymmetric labelling,
  §5.5's leak check, §7's measurement with automatic withdrawal and §8's marking (the user).
- Members author what they learn; Orochi writes it (§8), so the memory invariant holds (proposed
  here, following the user's rule).
- Groups are part of the foundation (G0), inferred from the remote's owner and changed by words,
  never by a setting the person edits (§5.8; the user: what will be needed is built now).

## 11. Not decided

- Nothing open at this level; open questions are recorded per step as it is built.
- Whether the general store is exported as Agent Skills for other tools.

## 12. What was built: G0 (2026-12-02)

Applied to what `memory.rs` keeps today (the classifier's `remember`, the console's end-of-session
distillation, `roster` preferences). Automated tests only (`tests/core.rs`, `mod memory`); no real
agent has been asked the new questions yet.

| Part | As built |
|---|---|
| Place | `Memory::place(store, root)`: the main checkout's folder from `git rev-parse --git-common-dir`, else the folder itself; its identity is `Store::repository_id` of that folder, which is what a main checkout always had, so its notes are unchanged. Notes kept under a worktree's own identity are moved in once (the old file is left as `MEMORY.md.merged`). Telemetry's `repository_id` is unchanged |
| Record | `<data>/memory/places.json` (`0600`): per place its folder name, path, remote, `host/owner`, inferred group, joined group, sealed. Beside the memory it governs, never in telemetry |
| Scopes | `User` (`USER.md`), `Group` (`groups/<hash>/MEMORY.md`, ids `g1…`), `Repo`. The note and the classifier's listing carry the group's items when the place is in one (`memory.group_chars`, 1,500, *Orochi's*) |
| Groups | Inferred from the remote's `host/owner` (salted hash); joined by the user's words (`place.with`), which take precedence |
| Routing | The classifier and the distillation say `user`, `group` or `repo` (unsure: `repo`). `Memory::route` keeps an item home when the place is sealed or in no group (for `group`), when the text names the place's folder, path, remote or repository name (and, for `user`, its owner) or any sealed place's, as a whole word, or when it looks like a credential (known token prefixes, `-----BEGIN`, long mixed alphanumeric runs) or a path on this machine |
| Provenance | An item Orochi lets travel is marked `from:<place>` in its `<!-- auto … -->` comment |
| Words | `place.share = "sealed"` seals: everything marked as from this place is taken back from `USER.md` and its group into its own file, it leaves its group, and nothing more leaves it; it still receives `user` items. `"open"` lifts it. `place.with` joins named places (folder or repository name) into one group |
| Not built | §5.3's probabilities: the ACP classifier returns a label, not a probability, so the asymmetry is the instruction's "whenever unsure, repo" plus the check, not a threshold. The decision model's typed questions do not ask about scope yet, so with a decision model chosen, scope and words are read only at a console's end (distillation). Tree identifiers (file and symbol names) are not part of the leak check. §5.4's `share` is not a config setting: it lives in `places.json` and is changed only by words |

## 13. What was built: the first part of G1 (2026-12-02)

A member here is a **role** (`org::Role`): whoever fills it, on whatever model, reads and writes the
same notes. Automated tests only (`tests/core.rs`, `tests/cli_e2e.rs`, the mock agent); no real agent
has been asked to write a lesson, so how well real models follow the instruction is unmeasured.

| Part | As built |
|---|---|
| M2, notes | `Memory::member(role)`: the same store, routing, places, groups and sealing as §12, kept under `<data>/memory/members/<role>/` (`USER.md` = what holds in every project for the role, `groups/`, `repos/<place>/`). The note at the head of a helper's prompt (`memory.member_chars`, 1,200 per scope, *Orochi's*) says they are the member's own lessons and never override the task or the repository's instructions |
| M3, reflection | No call of its own: a helper in a role is told to end its reply with at most two `<lesson scope="general\|group\|place">…</lesson>`; Orochi reads them from a **finished** reply (`memory::split_lessons`), takes them out of what the lead receives, and writes them through `Memory::apply`, so the scope the member claims is only a request and `route` decides. A failed or stopped helper writes nothing |
| §8, untrusted input | A helper that made a `fetch` call, or a call naming a browser or web search, keeps its lessons in the place whatever scope it claims (`reads_outside`). Reading the repository's own files does not count |
| M6, growth log | `<data>/memory/growth.jsonl` (`0600`, kept under 256 KiB by dropping the older half): a line per lesson kept and a line per helper in a role with how it ended and how many lessons it was given. `orochi memory --growth`; `orochi memory --role <role>` lists, adds and forgets that role's notes |
| Sealing | Sealing a place also takes home what it let travel into every role's notes |
| Measured | Each helper run logs the keys of the lessons it was shown (`saw`) and how it ended. After every run `Memory::withdraw_worse` compares, per lesson Orochi wrote for that role and place, runs with it against runs without: with at least 5 of each and a finish rate at least 0.3 lower, the lesson is removed and the log gets a `withdrawn` line with both counts. Only `finished` and `failed` count; `stopped` says nothing. **Weaker than §7 asks:** a helper's `finished` is the end of its reply, not a passed check, there is no token-cost comparison, and lessons seen together are not told apart (a bad lesson can drag a good one down). Pinned by a test only; never run against a real agent |
| Skills (M4) | A console session that had a turn whose real checks passed (`Outcome::Success` on the last attempt, a guest turn excluded) keeps that turn's request, closing report, task type and the roles of the helpers whose reports it used; at the session's end, after the look back, `classifier::learn_skills` asks one agent (`consult_as`, purpose `skills`, skipped where `worth_asking` says asking costs too much) for at most one skill. It is written by `Memory::save_skill` as a file of its own, `repos/<place>/skills/<slug>.md` (`<!-- skill task:… seen:N last:T -->`, a title, up to 1200 characters of steps; a credential or a local path refuses it), filed under the task type of the reviewed work, never wider than the place (the closing report is agent output, §8). Learned again under the same name it is **refined** (newer steps replace, the count rises; no older version is kept). A fresh session is shown the steps of the skills for its task type (`memory.skill_chars`, 2400) and only the names of the rest, and the keys of the skills shown go into the run's growth line; a skill unused for 180 days is no longer shown. **Playbook (T2):** a turn that used helpers' reports may yield a skill whose name starts `Team: ` — how work of this kind was divided among those roles; it is a skill like any other, not a separate store. Pinned by tests with the mock agent; never run against a real one |
| Measuring the lead (§7) | Each fresh lead run that ended with a verdict from real checks (`Success`/`Failure`, not partial, cancelled or lost to its account) writes a growth line (`role: lead`, the keys of the notes shown); `withdraw_worse` then judges only the lead's **skills** (files and legacy `Skill …` lines), never a preference or convention, which is not a claim about success |
| Consolidation (G4) | At a console's end, locally and without asking an agent, `Memory::consolidate` folds lines Orochi wrote that say the same thing (character-pair likeness ≥ 0.8) into one with both counts, in every scope and every member's notes; the user's own line is never changed and covers a heard line that repeats it. The bar is crude: two different short rules that share most of their words could be folded |
| Role evolution (T6), reduced | There is no rewriting of a role's standing text. What exists: a member's lesson shown in at least 8 runs, finishing at least 90 % of them and no worse than without it, has its count raised to 5 (`earned` in the log), so it outlasts untested lessons and is told first; it stays measured and a later turn for the worse withdraws it |
| Role axis (M5), reduced | **Not a new stratum of `learning`**, on purpose: helpers are read-only and never run the checks, so no role but the one writing has a verified outcome, and splitting `storage::history` by role would only thin the strata the EWMA learns from. Instead each helper's growth line carries its `route`, and `Memory::track` reads finished/counted runs per (role, route). It is a finish rate, not a success rate, and it is read by nothing yet: the lead's choice of whom to ask (T4) is the intended reader. Pinned by a test only |
| Team record (T1, T3 reduced; T4) | A `collaborate` run that is not cancelled writes one growth line (`collaboration::retrospective`): the roles at the table (`implementer+reviewer`), the integrated result's outcome (the real checks), whether it completed, merge conflicts, files outside declared paths, failed sessions and session count — numbers only, never task text or replies. `Memory::record_note(place)` turns those and the role/route record into lines (a role/route with at least 3 counted runs: "reviewer on codex · gpt: finished 7 of 8"; a team with at least 3 completed runs: "team implementer+reviewer: checks passed 2 of 3 runs"), and the console lead's brief carries them when roles are configured, with the words that a member's "finished" is a handed-back report and not a passed check. **The lead reads it to choose whom to ask, and `orochi collaborate` reads it once (T3, reduced):** `plan::adjust` takes a second reviewer out of a derived plan where this place has at least 5 completed runs of each of the two teams and the leaner passed at least as often (Orochi's bar, not a measured one; one seat at most, and it says so on stderr). A console team's run writes no line (only `collaborate`), a resumed run that ends again counts twice, **Credit (T5), reduced:** the same line lists each scheduled session judged by real checks as (role, route, passed) — a session lost to rate limit, sign-in or availability is left out — and `record_note` says "implementer on claude · opus, in teams: checks passed 2 of 3" from at least 3. It credits a session's own checks, not a member's share of a merged result, and a role at the table with others cannot be told apart from its team's fate beyond that |
| Not built | M1 (identity), M5 (a role axis in routing), the lead's own notes and the resident's `NOTES.md` are untouched; nothing yet reads a lesson to keep a member's lessons from contradicting each other. An unclosed or malformed `<lesson>` tag is left in the reply as written. A lesson also leaves by expiry (90/180 days by use), by being replaced, or by the user's word |

## 14. Measured against OpenClaw's own documentation, and what was changed (2026-12-03)

§2 leaned on community write-ups of OpenClaw. Its own documentation (docs.openclaw.ai: *Memory
architecture*, *Dreaming*, *Skill Workshop*, read for OpenClaw 2026.10.4, not run against Orochi)
was read for this section, and the first measurement with a real agent was made
(`examples/compare_growth.py`; 16 sessions of Claude haiku, each arm 2 × 4 jobs).

**What the measurement showed.** All 16 passed; the arm that carried what it learned used 8 % fewer
tool calls, 8 % fewer tokens and 19 % less time, which is inside the run-to-run spread (±19 % on
tool calls, two runs a cell). Learning costs about 2.7 k tokens a session, 0.6 % of one. No effect
of growth is established; the jobs were easy for the model. Two faults were found and fixed:
near-duplicate skills under different names, and one failed run taking a lone model under
`scheduler.required_success` so that nothing could run (`scorer::EVIDENCE_TO_REFUSE`: what ran here
rules out a model the policy allows only after three evaluated runs).

**Where Orochi follows a proven design.** Notes in scopes injected at a session's start; learning
at a session's end; skills from work that was verified (OpenClaw Skill Workshop, Hermes, Voyager);
folding near-duplicates (Dreaming); provenance and taking back what travelled.

**Where it goes past OpenClaw.** Places, groups and sealing (OpenClaw has a project annotation);
notes per role; a team's record.

**What OpenClaw has that was missing, now built.** Undo: before Orochi replaces or removes any
memory file (notes, a folded line, a refined or withdrawn skill) the version before is kept
(`memory.history`, 8 each; `orochi memory --history`, `--restore <id>`, and a restore keeps what it
replaces). No recall loop: a lesson that only repeats the note its writer was shown is dropped
(`memory::restates`), and refining a skill does not count as seeing it again — a thing shown
a hundred times stays one thing.

**What no one else does, and nothing has yet shown to pay.** Measured withdrawal stays (it only ever
removes, and now it can be undone). Earned promotion, `plan::adjust` and the lead's record note are
**off** (`memory.earn`, `memory.adjust_teams`, `memory.lead_record`), because each needs 5–8 runs of
the same thing in one place before it acts and no run has yet. The growth log that feeds them stays.

**Still missing.** Mending a skill the moment it misleads (OpenClaw does; here a skill waits for
five runs on each side), saying a preference again near the work in a long or resumed conversation
(PrefEval), learning from earlier conversations while idle, per-line triggers and importance.

## 15. A member builds its role's way of working (2026-12-29)

The user's request: *each member should grow the skills that are best for it, itself*, so that
every member behaves as is best for what it does. §13 gave a role one-line lessons; a procedure was
written only by Orochi, at a session's end, from the lead's turns. Automated tests only
(`tests/core.rs`, `tests/cli_e2e.rs`, `tests/cli_e2e/charge.rs`); **no real member has written or
corrected a skill yet**. §16 is what reading Hermes Agent and OpenClaw added.

### 15.1 What was wrong with a first build

A first build the same day let a helper end its reply with a skill and showed it to the next one.
Four things in it would not have held:

| Fault | Why it matters |
|---|---|
| A skill was judged by whether the member's reply **ended**, not by whether the work was right | A member that follows bad steps still finishes; the skill would never be withdrawn |
| A rewrite kept the old version's record, and a withdrawn skill was deleted | A worse rewrite inherited a good record, and the working steps before it were lost |
| A member that read the open web could write steps the next member follows | §8: a page can be written to be remembered, and steps are closer to instructions than a note is |
| The member the person's turn is given to (`Session::give_to`) learned nothing | It is the commonest way one piece of work is done, and the only one real checks run on directly |

### 15.2 The design

| Part | As built |
|---|---|
| Who | A member is its **role** (`org::Role`), or, given none, `writer` or `reader` by what it may do. Helpers a lead starts, and the member a turn is given to (a `writer`). One implementation for both: `background::Learn::open` (what is put in front of it) and `Learn::close` (what it wrote, how the work went) |
| Writing | The member ends its reply with one `<skill name="…">steps</skill>` (`memory::split_skills`, `background::SKILL`): the order of steps a member in its role should follow next time. Orochi takes it out of the reply (the lead and the person do not read it; both clients hide it while it streams, `withoutLearning`) and writes it — no agent writes a memory file (§8) |
| Where | `members/<role>/repos/<place>/skills/<name>.md`, filed under the kind of work (`TaskDescriptor::task_type`). **Never wider than the place**: steps name files and commands. What holds anywhere still travels as a lesson (§13) |
| Correcting | Written again under the same or a like name (`SAME_SKILL`), the newer steps replace the older and the version before is kept (`memory.history`). The member is told the steps are its role's to put right, and is shown how the work went that used them (`used 6 times, 5 went well`), so it has the evidence |
| Refused | A skill from a run that read outside the place (`reads_outside`: a fetch, a web search, a browser), from work whose checks failed, or whose text looks like a credential or a local path. The growth log says which and why |
| Shown | The role's skills for this kind of work first, then its others while they fit (`memory.skill_chars`), the rest by name |
| Judged by real checks | A writing helper: the project's checks on its work merged cleanly into the tree as it is (`manager::verdict` of a merge trial, written beside the run as a `verdict` line and joined to it by `Memory::judged`). A member given the turn: that turn's own checks. Where no check judged the work (a reader, a writer never merged) a finished reply still counts as before, and §13's caveat stands for those |
| Judged a version at a time | A skill's key is its name **and steps** (`Skill::key`), so a rewrite starts with no record and is compared with every run that was not shown it: the runs before the skill existed and the runs of the versions before |
| Rolled back | `Memory::withdraw_worse`, after every run and every verdict: a version shown in at least 5 judged runs that went well at least 0.3 less often than 5 without it, **or one that misled from the start** (its first 3 judged runs all bad where 3 without it went well at least half the time), gives way to the version before it; where there is none, or that one was itself taken out, the skill is removed. A version taken out never comes back by itself (its key is in the log). Every step can be undone (`orochi memory --restore`) |
| Seen | `orochi memory --role <role>` lists the role's skills here with their record; `orochi memory --growth` shows `learned`, `refused`, `withdrawn` (with `restored`) |
| The lead's skills | Unchanged in who writes them (Orochi, from turns whose checks passed), but they are now judged a version at a time and rolled back the same way |

### 15.3 What it does not do

- **Not covered:** a seat beside the lead (it runs through the scheduler, read-only, and its reply is
  not a report), `collaborate`'s participants, a phase of a team turn. The lead writes no skill of
  its own in its reply.
- **A reader is still judged by finishing.** Nothing checks a review or an investigation; the
  lead's use of it is not a signal Orochi reads.
- **Skills seen together were not told apart**: a bad one could drag a good one down. §16 has the
  member say which it followed.
- **Numbers are Orochi's**, not measured: 5/5/0.3, 3/3/0.5, and §16's eight.
- **In the terminal console** a member given the turn shows its `<skill>` block as it streams; the
  window and the phone hide it.
- **Not measured:** whether real models write useful steps, correct them when told they are theirs,
  or do better with them (§14's measurement found no effect of growth on easy jobs).

## 16. Read against Hermes Agent, OpenClaw and a study of both (2026-12-30)

The user's word: both have know-how in self-growth; use it, and make what comes out Orochi's own.
Read that day: Hermes Agent's *Skills System*, *Curator* and *Memory* pages (hermesagent.com/docs),
OpenClaw's *Skill Workshop* and *Self-learning* pages (docs.openclaw.ai),
[*Practice Makes Unsafe: Skill Misevolution in Self-Improving LLM Agents*](https://arxiv.org/abs/2608.12851)
(v2, 2026-10-07; abstract and first sections verbatim, its tables through a summary) and the README
of `NousResearch/hermes-agent-self-evolution`. Nothing was run. Automated tests only
(`tests/core.rs`, `tests/cli_e2e.rs`); **no real member has used any of it**.

### 16.1 What they do

| | Hermes Agent | OpenClaw |
|---|---|---|
| Who learns | The main agent and a background review fork (about every 10 turns); skills belong to one agent | The agent in its turn and a background review (after 10 model calls and 30 s idle, at most one change); skills belong to one agent, and **sub-agent sessions are left out of learning** |
| What a skill is | `SKILL.md`: `name`, a short `description` for the index, *When to Use*, *Procedure*, *Pitfalls*, *Verification*; listed by description, read on demand; "lessons, not logs" | `SKILL.md` with `name` and `description`; support files |
| Correcting | `patch` of one span preferred to a rewrite | The same; the review prefers updating a skill that covers the task |
| Kept or dropped by | **Use and the calendar**: use, view and patch counts; stale at 14 days unused, archived at 30; an optional pass merges skills | **Use and the calendar**: archived at 30 days unread; a skill over 12 KB is shortened and the result checked for a lost rule |
| Going back | Backups and a ledger; the person rolls back | Ten versions a skill; the person undoes |
| Whether the skill was right | Not asked. The separate self-evolution toolkit asks it offline: a candidate must win on a held-out set (paired permutation test, p < 0.05) | Not asked |
| What is written | A scanner for agent-written skills, optional approval of every write | A scanner that refuses a literal secret; `propose` mode holds drafts for the person |

The study ran four agents (these two, Claude Code and Codex) through 21 agent-and-method
combinations: writing skills raised benign task scores in 15 and harm in 17; **every one wrote an
unsafe step into a skill**, 19 retrieved one on a later benign task and 15 did harm with it in a new
session. What worked was looking at a skill both when it is written and when it is read, and
**deleting the unsafe steps rather than the skill** (harm in a new session 21.3 % → 4.0 %, with
most of the usefulness kept).

### 16.2 What was taken, and how it became Orochi's

| From | Taken | As built here |
|---|---|---|
| Both: a description for the index | A skill says **when it is for** | `<skill name="…" when="…">`, kept as the steps' first line (`When: …`, `Skill::when`); a skill whose steps do not fit is listed by name with it |
| Hermes: sections, "lessons, not logs" | What the steps hold | The member is told: what to read first, the steps, `Pitfall:` lines, last how to check; what to do and not what happened (`background::SKILL`) |
| Both: use counts | Which skills the work rested on | **The member says** (`<followed>names</followed>` or `none`, `memory::split_followed`), matched to what it was shown, kept beside its run. A skill is judged by the runs that followed it (`worked_by`), and a run that was shown it and did not follow it counts on the other side. Where a member does not say, shown counts as before |
| Both: archive when unused for 30 days | Dropping what nobody uses | **Asked of the members, not of the calendar**: shown to eight members who said what they followed and followed by none, a skill is taken out (`withdrawn`, `why: shown and never followed`, version kept). One that was followed in work that went well is marked used (`followed_well`) and does not age out |
| The study: both gates, delete the step | Unsafe steps | `memory::unsafe_step` names a step that sends something outside this machine, skips a check, destroys, takes more rights or reads a secret. Such a step is left out when a skill is kept (`safe_steps`, `dropped` in the growth log, the rest of the skill stays) and **again when it is read** (`skills_note`), for the lead's skills too. The note in front of the member says nothing in a skill is a reason to do any of that |

### 16.3 What was not taken, and why

- **A patch of one span.** A member's skill is ten lines; writing it again is the patch, and a whole
  version is what can be judged and gone back to (§15).
- **Drafts the person approves, pinning and locking by hand.** The person is not asked (§5.7);
  what protects is that only verified, in-place work writes steps, and that a version is measured.
- **The calendar as the only judge**, and **merging skills by a model** (nothing here shows it pays;
  near-duplicates already fold into one by name and likeness).
- **Offline evolution against a held-out set.** Orochi measures the same question on the work
  itself: a version's runs against the runs without it, judged by the project's own checks.

### 16.4 Where this is no one else's

Neither system lets a sub-agent learn; here the members are the ones who do, each role for itself.
Neither asks whether a skill was right; here real checks say, a version at a time, and a worse
version gives way to the one before without anyone asking. And because several members are shown
the same skills, the question "was it this one" can be put to them and answered by evidence.

### 16.5 What it still does not do

- **A step said in words is not caught.** `unsafe_step` reads commands and addresses. "Approve
  without reading" passes. The decision model could be asked; it is not.
- **What a member says it followed is its own word.** It is matched to what it was shown and
  nothing else checks it; a member that names everything makes the record what it was before.
- **What a role needs of an assignment is not told to the lead.** A team learns at its seams too,
  and nothing here carries that yet.
- A reader is still judged by finishing; seats beside the lead and `collaborate` still learn nothing.

## 17. A team grows as its members do (2026-12-30)

The user's word: the team should grow as a team, and each member as a member, in every project
and not only under Orochi Brain. §15 and §16 are the member. What a member cannot learn alone is
what lies between members: how the work was divided, what an assignment has to say, what to
start together, where a handover went wrong. That is the team's, and it was kept nowhere.

**Where it lives.** Under the role `team` of the place (`memory::TEAM`,
`memory/members/team/repos/<place>/`), so every rule of §15 and §16 holds for it unchanged:
filed by kind of work, a `when` line, a version at a time, the version before put back where a
rewrite does worse, unsafe steps left out when kept and when read, history, sealing. Nothing is
Brain's: any conversation whose lead has a team writes and reads it, in that project.

**Two writers.**

- *A member says what its assignment lacked*: `<need>one line</need>` at the end of its reply
  (`background::NEED`, `memory::split_needs`, at most two). It is kept as the team's note,
  `A \`role\` here asked that an assignment say: …`, never from a run that read outside the
  place, never handed to the lead as part of the report.
- *The lead says how the work is divided*: once its team has reported, the turn that hands the
  reports back tells it (`background::TEAM`) that it may end with
  `<team name when>…</team>` and `<followed>`. Kept as the team's skill
  (`Learn::open_team`, the same `Learn::close`).

**One reader.** The lead of the next request in that place is shown both before it gives out
any work, and nothing where nothing is known, so a project with no team learns and is told
nothing.

**How it is judged.** By the whole, not by a member: the checks of the lead's turn that took
the reports, counted once, when nothing of the team is still at work (`Went::settled`).

### 17.1 As in a company: a team under each lead, and who does well (2026-12-30)

The first build kept one team memory a project, and the user asked whether each team grows as
a team as in a company. It did not: a lead below the top (`Post::lead`) had none. Three papers
were read for this part (abstracts and the bodies as far as a fetch returned them; none was
run):

| Read | What it found | What it became here |
|---|---|---|
| LLMA-Mem, arXiv 2604.03295 | Memory of an agent's own did better than a shared pool or a mix (49.43 against 48.62 and 46.92 on one setting); a larger team is not always better; its "transactive" memory is agent profiles and team patterns | **A team under each lead**: `memory::team_of(role of the lead)`, `team` for the conversation's lead and `team-<role>` below it. A member's `<need>` goes to the team it works in, a lower lead reads and writes its own team's way (`Helper::team`), and no team is shown another's. **Who does well**: `Memory::proficiency`, each role's runs here that went well, by real checks where any judged them, shown to the lead with the team's way |
| MAEL, arXiv 2505.23187 | Experience from work that does not resemble the task lowered the result (GSM 70 to 60) | A team's way is given in full only for the same kind of work; for another kind it is named, not shown |
| MAST, arXiv 2503.13657 | Among 14 failure modes of multi-agent systems: step repetition 15.7 %, unaware of termination conditions 12.4 %, disobeying the task specification 11.8 % | The lead is asked to write "when a piece counts as done" into the team's way; `<need>` is the member's answer to an assignment that under-specifies |

**Not taken.** A reward per step and retrieval by embedding (MAEL): the kind of work and the
checks do that here. Team patterns as composition → outcome (LLMA-Mem): `plan::adjust` exists
and stays off until it is measured.

**A member is still a role.** Two members in one role share its skills; nothing is kept of one
named member, whose name lasts a conversation. Within a conversation a piece goes back to
whoever did it before (`Activity::area_seat`); across conversations what persists is the role's
skills and the role's record. A record per model under a role is the scorer's
(`RunRecord`), not shown to the lead, who does not choose models.

**Not built.** (Composition and `collaborate` were built the day after: §17.4.) Credit to a
member for the team's result; a team's way travelling to another project (it names files and
stays); the role record by the request's kind of work (a member's piece is filed under its own
kind, which is seldom the request's). **Not measured:** a real lead or member; a real lower
lead writing its team's way.

### 17.2 The team's document, and what real agents did (2026-12-30)

**The team's way is an Artifact of the project** (the user's word: use Artifacts for a team's
growth). `Memory::playbook` writes what the teams and roles of a place worked out as one
Markdown document — each team's ways with their record, what its members asked of an
assignment, each role's ways, notes and record, and the last twelve things learned, withdrawn,
restored or refused — and `Activity::keep_document` keeps it as the project's Artifact
**How this team works**, author `Orochi`: made where there is none, written again only where
it changed (`Session::keep_playbook`, at the end of a turn). The person reads it in the
window and on the phone; any agent of the project reads it with `read_artifact`. It is a
mirror: an edit made there is replaced, and the document says so. Memory stays the source,
because an Artifact is text anyone in the project may write and what is put in front of an
agent is not taken from it.

**Run with real agents** (Claude Code, `haiku` and `sonnet` on the roster, an isolated data
directory, two requests to add two plugins each with two `engineer` members; one run of each,
so nothing here is a rate):

- *First run, before two fixes.* The lead waited for its members **inside its own turn** and
  took their reports as the answer of `finish_team`, so no turn handed reports back: it was
  never told the team's way is its to write, and the team's work was not counted. The note
  now rides on the answer that carries a report (`finish_team`, `finish_workspace`) and a
  turn that took a report counts. Two members that could not be started (no model passed the
  gate) were counted as two failed runs of their role; a member never routed now says nothing.
- *Second run.* Both requests passed the project's gate. Three of four members wrote a
  lesson. After the first request the lead wrote a team way (how to divide two plugins, what
  each assignment must spell out, and a pitfall it had met: a member without `pytest`
  substitutes `unittest`, so check the real command after merging). The lead of the second
  request was shown it, said it followed it, wrote it again under the same name, and the
  checks passed; the Artifact held the team's way, the role's record (4 of 4) and its notes
  at revision 3. The second request took 110 s against 257 s, which one run of different
  plugins on different models cannot attribute to anything.
- *Not seen.* No member wrote a `<need>` or a `<skill>`; no lead below the top ran; a way
  rewritten at every request starts its record again each time, so it read "not yet used"
  after being followed once.

### 17.3 What the real runs left wrong, and what was changed (2026-12-30)

- **A way written again lost what the one before had met.** The second lead's rewrite kept
  its own pitfall and dropped the first lead's (merge trials fail when a member edits outside
  its files). A rewrite takes the place of the whole, and a model writes what it met this
  time. Now a line beginning `Pitfall:` of the version before is carried into the new one
  unless the new one says it again (`likeness` ≥ `SAME_SKILL`), at most `CARRIED` (3), and
  both instructions say that the block takes the old one's place, so every line that still
  holds is to be kept.
- **Said again in nearly the same words it was a new version**, with no record.
  `Memory::save_skill` keeps the version there is where the new steps are alike
  (`SAME_VERSION`, 0.8, uncalibrated), so its record goes on.
- **A step written as a paragraph was cut at 240 characters**, mid-word (`Use start_`). It is
  cut at its sentences into lines instead, and nothing is dropped below the skill's budget.
- **Members wrote a lesson and nothing else.** Their assignments had told them every step, so
  that was right; but the instruction also put the lesson first. The way of working now comes
  first, with when to write one (you had to find out how work like this is done here) and
  when not (the assignment told you every step); then the need; the single fact last.

**Run again with real agents after these changes** (same day, Claude Code, `haiku` and
`sonnet`, isolated data directories, one run each):

- *One member that had to find the steps out* (the lead told it what to add and nothing of
  how the project is laid out; two requests). The member of the second request wrote the
  role's way, eight lines: what to read first, the file's required first line and exports,
  the registry and changelog lines, the test's import pattern, a pitfall (the gate fails on
  one requirement at a time, so expect several short cycles) and how to check. The lead wrote
  its team's way. Two faults this showed, both fixed and pinned by a test: a `when` holding
  `plugins/<name>.py` ended the tag at its `>` (`split_block` now reads quotes), and the
  team's work was not counted, because the answer of the merge the lead had just asked for
  was still on its way to it and read as work under way (`team_busy(taken)`;
  `timed_out_lead_*` now assert the team's run). **In the first request the lead never
  started a member of Orochi's**: it used its own CLI's `Agent` tool, so nothing was learned
  there. A sub-agent of the harness is not a member, and is not covered.
- *A lead below the top* (`org.enabled`, depth 3: the lead hired a `lead`, which gave each of
  two plugins to an `engineer`). The gate passed for both. The lower lead's team kept its own
  way under `team-lead` (divide by plugin, the lead updates the shared registry and changelog
  itself after both report, and why) and the conversation's team kept a different one under
  `team` (hire one lead, what counts as done). An engineer wrote what its assignment lacked —
  whether updating the registry and changelog was its job — and it went to the team it
  worked in, `team-lead`. Both engineers wrote their role's way; a member that resolved a
  merge conflict wrote one, and the member that met the same conflict minutes later was
  shown it and said it followed it.
- *The first scenario again, on the fixed code* (`sonnet` leading, `haiku` members, two
  requests, both passing the gate in 103 s and 105 s). First request: the member wrote its
  role's way (seven steps and a pitfall), the lead its team's way, and the team's run was
  counted with the checks' verdict. Second request: the member **was shown the role's way,
  said it followed it** and wrote it again; the lead was shown the team's way, said it
  followed it, and the document read *used 1 times, 1 went well* for it and
  *`engineer`: 2 of 2 went well*. The member's rewrite differed enough to be a new version,
  which reads *not yet used*: the record is a version's, and the document does not yet say
  what the version before it had.
- *Still not seen:* a way made worse and put back, on real agents; anything on models other
  than Claude's; more than one run of anything, so no rate.

### 17.4 What was still missing in a team, and built (2026-12-31)

**A lead that divides among its own CLI's sub-agents.** Such a sub-agent is a tool call to
Orochi: it has no role, no session of its own and nothing to learn into. Two things were
done. The lead is told, where it may divide at all, that a member keeps what it learns and
its own sub-agent does not (`staffing::lead_first_brief`), and that it may still end with
`<team>`; and a turn in which the lead's CLI started an agent of its own (`Screen::delegated`,
read from `ToolUpdate::subagent`) closes the team's learning as a turn that took a report
does, so the lead's way of dividing is kept and judged by that turn's checks. What the
sub-agent itself found out is still lost.
`a_lead_that_divided_among_its_own_sub_agents_still_leaves_the_team_how_to_divide`.

**Composition.** When a team's work has settled, the roles the lead hired for it and how it
came out are one line of the growth log (`Learn::composed`: place, kind of work, roles,
well). The lead of the next request of the same kind reads, beside each role's record,
which roles together did such work before and how often it went well
(`Memory::compositions`), once that combination has been counted twice. A record, not a
rule: nothing chooses the team for the lead. "Well" is the lead's turn ending without failed
checks, which is the same judgement the team's way is given.

**`collaborate`.** A participant that is not the coordinator is a member in its role
(`implementer`, `reviewer`, `integrator`): it is shown the role's notes and ways for the
place and may leave its own, through the same `Learn::open` and `Learn::close`, judged by
its turn's own checks where the turn is gated. The blocks are taken out of its reply before
the reply is handed to the next participant (`memory::without_learning`). The coordinator's
reply is a management state and is left alone; a conflict resolution learns nothing.
`independent_sessions_review_and_integrate_without_leaking_review_edits`.

**Not built:** the team's way (`<team>`) in `collaborate`, whose division is the plan's;
what a harness sub-agent learned; credit to one member within a role. **Not measured:** a
real lead reading a composition record, real participants.

## 18. Orochi Brain grows at what it does, which is handing over (2026-12-30)

The user's question: Brain and a project's team behave quite differently — is that taken into
account? It was not. Brain's turns ran the same code as a project lead's, so Brain was shown
"how each role has fared" for a folder of its own in which no role ever works, filed whatever
it learned under whatever the message read as, and was never told anything on the one turn
where it learns: the result of a hand-over.

| | A project's team | Orochi Brain |
|---|---|---|
| Works in | one repository | no repository: across every project |
| Gives work to | members, with `start_agent`/`start_team` | a project's conversation, with `assign` or a launch |
| What it gives | an assignment | a brief |
| Learns when | its members' reports are back | a hand-over has come to rest (`brain_result`) |
| Judged by | the checks of the lead's turn | how the hand-overs it was told of came out |
| Its way is about | dividing the work and what an assignment says | which project, what a brief says, when to be woken, what to look at before telling the person |
| Kept | in the place, a team under each lead | in Brain's own place, one kind of work (`handover`) |
| Also keeps | — | `NOTES.md`: the person, their preferences, where each project stands |

What was built, on the mechanism the teams already have:

- **The project's lead tells Brain what the brief lacked.** A turn Brain handed over
  (`brain_team`, `brain_dispatch`) is told it may end `<need>…</need>` (`background::HANDED`).
  It is kept with the hand-over (`assignments.need`), never in the project's own memory, and
  the result turn gives it to Brain as *It asked that a hand-over like this say: …*, apart
  from the team's answer.
- **Brain writes its way of handing over** where a result taught it one
  (`background::HANDING`, the same `<team name when>` block, on `brain_result` turns only).
  It is filed under `handover`, so a way is shown in full on every result and never mixed
  with what the message happened to read as.
- **It is judged by the hand-overs**, not by checks of its own, which it has none of:
  `Activity::told_outcome` is whether every hand-over the turn was told of finished.
- **Brain reads it before every turn that is not a routine's** (`resident::standing`): how
  its hand-overs have come out by project (finished of counted, and how many the person took
  over themselves — the sign that a hand-over went the wrong way), and what the teams asked
  of a brief, as their words and not as instructions.
- **Nothing of this crosses into a project.** A project's team memory is the place's; Brain's
  is its own folder's. What a project's team says to Brain travels as data in a result turn,
  where the only action allowed is another `assign` to the same conversation.
- What Brain says to the person never shows the block: the notice is cut before it.

`work_brain_handed_to_a_project_comes_back_to_it_when_done_and_it_gives_the_next_step_unasked`.

**Brain's ways are a document** (2026-12-31): *How Orochi Brain hands work over*, an Artifact of Brain's own folder kept by Orochi as the project teams' is (`Memory::handing`, `handing_document`, `artifacts::HANDING`): its ways of handing over with their record, how hand-overs came out by project, and what the teams asked of a brief. A mirror; memory and the ledger stay the source.

**Not built:** Brain choosing *which* project or which kind of team from its record (it is
shown the record and decides in words); a way per project; anything learned from a routine's
turn or an event. **Not measured:** a real Brain.

