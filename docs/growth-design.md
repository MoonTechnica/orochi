# Growth: Members and Teams That Learn

Written: 2026-12-02. **Status: G0 (§12) and the first part of G1 (§13) built and covered by automated
tests only; nothing has run against a real agent. Everything else from §4 on is design only.** §3 was read from the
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
