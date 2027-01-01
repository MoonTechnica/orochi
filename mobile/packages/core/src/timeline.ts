import { leadNow } from './people';
import type {
  ItemRow,
  LiveSeat,
  LiveTask,
  MediaData,
  Member,
  Prompt,
  Said,
  SentFile,
  Thread,
} from '@orochi/protocol';
import { asidesOf, brief, dutyOf, reportsOf, withoutStatus } from './duties';
import { sentFiles, sentInPost } from './media';
import { memberState, type MemberState } from './status';
import { A2UI, surfaceOf, type Surface } from './surface';
import { toMs } from './time';

const lowered = (v: unknown) => String(v ?? '').toLowerCase();

export interface Voice {
  root?: string;
  replyCount?: number;
  who: string;
  to: string | null;
  role: string | null;
  /** What the lead was doing when it said this (`duties.ts`): the name stays `lead`. */
  duty?: string | null;
  agent: string | null;
  provider: string | null;
  model: string | null;
  at: number | null;
  text: string;
  mine: boolean;
  mentions: string[];
  mentionsYou: boolean;
  /** Also sent to the channel from a member's thread (`broadcast`). */
  broadcast?: boolean;
  /** The member whose thread this post belongs to (an assignment, or a reply also sent to the channel). */
  thread?: string | null;
  /** Sent while a turn was running: the desktop holds it until that turn ends. */
  queued?: boolean;
  /** What the person sent with it. */
  files?: SentFile[];
  /** Names of the pictures and recordings its turn has in the conversation already. */
  shown?: string[];
}

export interface BarData {
  name: string;
  agent: string | null;
  provider: string | null;
  faces: { agent: string; provider: string | null }[];
  replies: number;
  lastAt: number | null;
  state: MemberState;
  needs: string | null;
}

const projectLaunchLabels: Record<string, string> = {
  awaiting_approval: 'Waiting for approval',
  queued: 'Project creation queued',
  preparing: 'Preparing the project',
  started: 'Development session started',
  declined: 'Project creation declined',
  failed: 'Could not start the project',
};

const brainActionLabels: Record<string, string> = {
  awaiting_approval: 'Waiting for approval',
  queued: 'Queued',
  waiting: 'Waiting for earlier work',
  running: 'In progress',
  completed: 'Completed',
  declined: 'Declined',
  failed: 'Could not complete the action',
};

/// Where the work a hand-over waits for stands. Keep alike with the window's `waitStates`.
export const waitStates: Record<string, string> = {
  working: 'team at work',
  asking: 'asked a question, not answered yet',
  finished: 'finished',
  failed: 'ended in failure',
  not_started: 'not started yet',
};

/// Where work Orochi Brain handed over stands, once its card says it was handed over.
const handedOver: Record<string, string> = {
  working: 'Team at work',
  completed: 'Work finished',
  failed: 'Work ended in failure',
  stopped: 'Work stopped',
  taken: 'Continued by you',
};

export type Entry =
  | { type: 'post'; key: string; voice: Voice; run: boolean; turn: string | null }
  | {
      type: 'project';
      action?: boolean;
      project?: string;
      key: string;
      name: string;
      path: string;
      repository: string | null;
      status: string;
      thread: string | null;
      error: string;
      at: number;
      /** What a hand-over that has not started waits for. */
      waits?: { project: string; title: string; state: string }[];
    }
  | {
      type: 'brain-check-report';
      key: string;
      turn: string;
      at: number;
      updates: { thread: string; project: string; title: string; summary: string; kind?: string }[];
    }
  | { type: 'bar'; key: string; bar: BarData }
  | { type: 'route'; key: string; text: string; resumed: boolean }
  | { type: 'work'; key: string; items: ItemRow[]; tools: number; thoughts: number }
  | { type: 'aside'; key: string; notes: ItemRow[]; label: string | null }
  /** Why a turn ended without its work, said in the open. */
  | { type: 'trouble'; key: string; text: string }
  | {
      type: 'checks';
      key: string;
      outcome: string | null;
      checks: { name: string; passed: boolean; unavailable?: boolean; tail?: string }[];
    }
  | { type: 'media'; key: string; media: MediaData; at: number }
  /** An interface an agent composed; `live` until the person has said something after it. */
  | { type: 'surface'; key: string; surface: Surface; live: boolean }
  | { type: 'reports'; key: string; origin: string; names: string[] }
  | { type: 'foot'; key: string; ms: number; endedAt: number; files: number }
  | {
      type: 'live';
      key: string;
      seats: { role: string; duty?: string | null; member?: string | null; what: string }[];
      starting: boolean;
      /** No turn runs: Orochi is about to take the work up again by itself. */
      carrying?: boolean;
      /** What the turn waits for before its agent says anything; empty once it has. */
      steps: StartStep[];
      /** The conversation's first message, whose wait is drawn step by step. */
      first: boolean;
    }
  | { type: 'ask'; key: string; prompt: Prompt }
  | { type: 'day'; key: string; at: number }
  | { type: 'new'; key: string };

/** One part of the wait before an agent begins; `to` is where the next one began. */
export interface StartStep {
  key: string;
  label: string;
  detail?: string;
  state: 'done' | 'running' | 'pending';
  from?: number;
  to?: number;
}

const START_STEPS: [string, string][] = [
  ['open', 'Preparing the conversation'],
  ['reading', 'Reading the request'],
  ['memory', 'Waiting for free memory'],
  ['sandbox', 'Preparing the sandbox'],
  ['agents', 'Choosing the agent'],
  ['start', 'Starting the agent'],
];
const SAID = ['agent_message', 'thought', 'tool_call', 'plan', 'media', 'surface', 'checks'];

/** A member a turn was given to in the lead's place: its seat is the turn's own. */
export const inCharge = (seat: { lead: boolean; background: boolean; origin?: string | null }) =>
  !seat.lead && !seat.background && seat.origin === 'user-channel';

/** Which rows are a turn's own: its lead's, or the member's it was given to. The window's copy is
 * `turnsOwn` in `desktop/src/app.js`; keep them alike. */
export function turnsOwn(thread: Thread) {
  const given = new Set(thread.seats.filter(inCharge).map((s) => `${s.turn}/${s.ordinal}`));
  return (item: { member?: string | null; lane?: number | null; turn: string }) =>
    (!item.member && !((item.lane ?? 0) > 0)) || given.has(`${item.turn}/${item.lane}`);
}

/** Where a turn is in that wait, or nothing once its lead has said or done anything. The
 * window's copy is `startSteps` in `desktop/src/app.js`; keep them alike. */
export function startSteps(thread: Thread, turn: string): StartStep[] {
  if (
    thread.seats.some(
      (s) =>
        s.turn === turn &&
        (s.lead || inCharge(s)) &&
        (s.doing || s.peer_status || s.state === 'checking'),
    )
  )
    return [];
  const own = turnsOwn(thread);
  const items = thread.items.filter((i) => i.turn === turn && own(i));
  const asked = items.find((i) => i.kind === 'user_message')?.at;
  if (!asked) return [];
  if (items.some((i) => SAID.includes(i.kind) || (i.kind === 'note' && i.status === 'failed'))) {
    return [];
  }
  const begun = new Map<string, number>([['open', asked]]);
  for (const i of items) {
    if (i.kind === 'stage' && !begun.has(i.text)) begun.set(i.text, i.at);
  }
  // A stopped VM is most of that wait, and is said as what it is.
  const vm = items.find((i) => i.kind === 'note' && i.text.startsWith('starting the sandbox VM'));
  if (vm && !begun.has('sandbox')) begun.set('sandbox', vm.at);
  const route = items.find((i) => i.kind === 'route');
  if (route) begun.set('start', route.at);
  const known = START_STEPS.map(([key]) => key).filter((key) => begun.has(key));
  const last = START_STEPS.findIndex(([key]) => key === known.at(-1));
  return START_STEPS.flatMap(([key, label], index): StartStep[] => {
    const from = begun.get(key);
    if (from !== undefined) {
      const next = known[known.indexOf(key) + 1];
      return [
        {
          key,
          label: key === 'sandbox' && vm && !next ? 'Starting the sandbox VM' : label,
          detail: key === 'start' ? route?.data?.agent : undefined,
          from,
          to: next ? begun.get(next) : undefined,
          state: next ? 'done' : 'running',
        },
      ];
    }
    // Most conversations wait for neither of these, so each is listed only once it has begun.
    return index > last && key !== 'sandbox' && key !== 'memory'
      ? [{ key, label, state: 'pending' }]
      : [];
  });
}

export interface TimelineInput {
  thread: Thread;
  said: Said[];
  members: Member[];
  prompts?: Prompt[];
  live?: LiveSeat[];
}

export const named = (line: { role?: string | null; who: string }) => line.role || line.who;

/** Index once for all members. Number paragraphs separately for each recipient. */
function addressed(thread: Thread, asides: ReturnType<typeof asidesOf>) {
  const rows = new Map<string, Said[]>();
  if (!asides.size) return rows;
  for (const i of thread.items) {
    const parts = asides.get(i.seq)?.to;
    if (!parts) continue;
    const count = new Map<string, number>();
    for (const a of parts)
      for (const name of new Set(a.whom)) {
        const n = count.get(name) ?? 0;
        count.set(name, n + 1);
        let list = rows.get(name);
        if (!list) rows.set(name, (list = []));
        list.push({
          seq: i.seq + n / 100,
          kind: 'message',
          who: 'lead',
          whom: null,
          via: 'lead',
          text: withoutStatus(a.text),
          at: i.at,
          role: 'lead',
          model: i.model,
          agent: i.agent,
          provider: i.provider,
          parent: null,
          member: name,
          mentions: a.whom,
          broadcast: false,
        });
      }
  }
  return rows;
}

function barFor(name: string, said: Said[], members: Member[], asides: Said[]): BarData {
  const key = lowered(name);
  const m = members.find((x) => lowered(x.name) === key);
  const rows = said.filter(
    (l) => l.kind === 'message' && lowered(l.member) === key && l.via !== 'handoff',
  );
  const faces: BarData['faces'] = [];
  const seen = new Set<string>();
  if (m?.agent) {
    faces.push({ agent: m.agent, provider: m.provider });
    seen.add(`${m.agent}/${m.provider}`);
  }
  for (const r of rows) {
    const id = `${r.agent}/${r.provider}`;
    if (!r.agent || seen.has(id)) continue;
    seen.add(id);
    faces.push({ agent: r.agent, provider: r.provider });
  }
  return {
    name,
    agent: m?.agent ?? null,
    provider: m?.provider ?? null,
    faces,
    replies: (m ? m.replies : rows.length) + asides.length,
    lastAt:
      Math.max(
        (m?.last_reply_at ? toMs(m.last_reply_at) : rows.at(-1)?.at) ?? 0,
        asides.at(-1)?.at ?? 0,
      ) || null,
    state: memberState(m),
    needs: m?.needs ?? null,
  };
}

/** Which names a completion turn's text carries reports from. */
export function reportNames(body: string, said: Said[], members: Member[]): string[] {
  const names = new Map<string, string>();
  for (const m of members) names.set(lowered(m.name), m.name);
  for (const l of said) if (l.via === 'handoff' && l.member) names.set(lowered(l.member), l.member);
  return [...names.entries()]
    .filter(([key]) =>
      new RegExp(`(^|[^\\w])${key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}($|[^\\w])`, 'i').test(
        body || '',
      ),
    )
    .map(([, name]) => name);
}

/**
 * The channel as the desktop draws it (`drawTimeline`): the person's messages, the lead's
 * replies, one assignment per member with a bar under it, and what members posted to the channel.
 * A member's own work and replies belong to its thread and are not in the body.
 */
function replyCounts(input: Pick<TimelineInput, 'thread' | 'said'>) {
  const counts = new Map<string, number>();
  for (const rows of [input.thread.items, input.said])
    for (const row of rows) {
      if (row.reply_root && ['user_message', 'agent_message', 'message'].includes(row.kind)) {
        counts.set(row.reply_root, (counts.get(row.reply_root) ?? 0) + 1);
      }
    }
  return counts;
}
export function buildTimeline(input: TimelineInput): Entry[] {
  const counts = replyCounts(input);
  if (counts.size)
    input = {
      ...input,
      thread: { ...input.thread, items: input.thread.items.filter((i) => !i.reply_root) },
      said: input.said.filter((i) => !i.reply_root),
    };
  const { thread, said, members } = input;
  const out: Entry[] = [];
  // The turn each entry belongs to, parallel to `out`; turns that overlap in time are regrouped
  // at the end so a turn's footer lands under that turn's own entries.
  const tags: (string | null)[] = [];
  let tagNow: string | null = null;
  const push = (entry: Entry, turn: string | null = tagNow) => {
    out.push(entry);
    tags.push(turn);
  };
  let pending: ItemRow[] = [];
  let notes: ItemRow[] = [];
  const turnFirst = new Map<string, ItemRow>();
  const flush = () => {
    if (pending.length) {
      push(
        {
          type: 'work',
          key: `w${pending[0]!.seq}`,
          items: pending,
          tools: pending.filter((i) => i.kind === 'tool_call').length,
          thoughts: pending.filter((i) => i.kind === 'thought').length,
        },
        pending[0]!.turn,
      );
    }
    pending = [];
    if (notes.length)
      push({ type: 'aside', key: `a${notes[0]!.seq}`, notes, label: null }, notes[0]!.turn);
    notes = [];
  };

  const queued = queuedTurns(thread);

  const spoken = said
    .filter((l) => l.kind === 'message')
    .map((l) => ({ ...l, k: 'said' as const }));
  const handedOff = new Set(
    spoken.filter((l) => l.via === 'handoff' && l.member).map((l) => lowered(l.member)),
  );
  const roles = new Map(said.map((l) => [l.who, l.role] as const).filter(([, r]) => r));
  const working = new Set(
    members
      .filter(
        (m) =>
          m.live &&
          thread.seats.some(
            (s) => s.seat_id === m.seat_id && s.background && !s.origin?.startsWith('user-'),
          ),
      )
      .map((m) => lowered(m.name)),
  );
  const latestAssignment = new Map(
    spoken.filter((l) => l.via === 'handoff' && l.member).map((l) => [lowered(l.member), l]),
  );
  const barred = new Set<string>();
  const bar = (name: string) => {
    if (barred.has(lowered(name))) return;
    barred.add(lowered(name));
    push({
      type: 'bar',
      key: `bar-${lowered(name)}`,
      bar: barFor(name, said, members, directed.get(lowered(name)) ?? []),
    });
  };

  const stream = [...thread.items.map((i) => ({ ...i, k: 'item' as const })), ...spoken].sort(
    (a, b) => (a.at ?? 0) - (b.at ?? 0) || (a.seq ?? 0) - (b.seq ?? 0),
  );

  const repliesInChannel = new Set(
    thread.seats
      .filter((s) => s.origin === 'user-channel')
      .flatMap((s) => [s.seat_id, `${s.turn}/${s.ordinal}`]),
  );
  const reports = reportsOf(thread);
  const asides = asidesOf(thread, members);
  const directed = addressed(thread, asides);
  const isOwn = turnsOwn(thread);
  let doing: string | null = null;
  let voice: string | null = null;
  let lastSaid = 0;
  const shownAt = new Map<string, number>();
  const media = new Map<string, string[]>();
  const ends = new Map<string, { count: number; at: number }>();
  const files = new Map<string, number>();
  for (const f of thread.files) if (f.turn) files.set(f.turn, (files.get(f.turn) ?? 0) + 1);
  for (const item of thread.items) {
    if (item.kind === 'user_message') lastSaid = Math.max(lastSaid, item.seq);
    if (item.kind !== 'stage') {
      const end = ends.get(item.turn);
      if (end) {
        end.count++;
        end.at = item.at;
      } else ends.set(item.turn, { count: 1, at: item.at });
    }
    if (item.kind === 'media' && typeof item.data?.name === 'string' && item.data.name) {
      let list = media.get(item.turn);
      if (!list) media.set(item.turn, (list = []));
      list.push(item.data.name);
    }
    const surface = surfaceOf(item);
    if (surface) shownAt.set(surface.surfaceId, item.seq);
  }
  const post = (v: Voice, run: boolean, key: string) => {
    const root = (key.startsWith('s') ? 'm:' : 'i:') + key.slice(1);
    push({
      type: 'post',
      key,
      voice: { ...v, root, replyCount: counts.get(root) },
      run,
      turn: tagNow,
    });
  };

  for (const item of stream) {
    if (item.k === 'item') {
      if (item.kind === 'user_message') tagNow = item.turn;
      else if (isOwn(item) && item.turn) {
        if (pending.length && pending[0]!.turn !== item.turn) flush();
        if (notes.length && notes[0]!.turn !== item.turn) flush();
        tagNow = item.turn;
      }
    }
    if (item.k === 'said') {
      const key = item.member ? lowered(item.member) : null;
      if (key && item.via === 'handoff' && barred.has(key)) continue;
      if (key && item.via !== 'handoff' && !item.broadcast) {
        if (!handedOff.has(key) && !barred.has(key)) {
          flush();
          bar(item.member!);
          voice = null;
        }
        continue;
      }
      flush();
      const who = named(item);
      const to =
        item.via === 'handoff'
          ? null
          : !item.whom || item.whom === 'all'
            ? 'everyone'
            : roles.get(item.whom) || item.whom;
      post(
        {
          who,
          to,
          role: item.role,
          agent: item.agent,
          provider: item.provider,
          model: item.model,
          at: item.at,
          ...(item.via === 'user' ? sentInPost(item.text) : { text: item.text }),
          mine: item.via === 'user',
          mentions: item.mentions,
          mentionsYou: item.mentions.includes('you'),
          broadcast: Boolean(item.broadcast && item.member),
          thread: item.member ?? null,
        },
        voice === who && item.via !== 'handoff',
        `s${item.seq}`,
      );
      voice = who;
      if (
        key &&
        (item.via === 'handoff' || !handedOff.has(key)) &&
        (!working.has(key) || !handedOff.has(key) || latestAssignment.get(key) === item)
      ) {
        bar(item.member!);
        voice = null;
      }
      continue;
    }
    const directReply =
      item.kind === 'agent_message' &&
      item.member &&
      repliesInChannel.has(item.seat_id ?? `${item.turn}/${item.lane}`);
    const report = item.kind === 'agent_message' && reports.has(item.seq);
    if (!directReply && !report && !isOwn(item)) continue;
    // What the lead said to a member is a reply in that member's thread.
    const aside = item.kind === 'agent_message' ? asides.get(item.seq) : undefined;
    if (aside && !aside.rest) continue;
    if (item.kind === 'user_message') {
      flush();
      if (!turnFirst.has(item.turn)) turnFirst.set(item.turn, item);
      // What the person said into a turn that was running is theirs, whoever began the turn.
      const origin = item.data?.steered ? null : item.turn_origin;
      // A routine's wake, or the greeting asked of an assistant just turned on, is Orochi's
      // text, not something anyone said: what it produced is the reply under it.
      if (
        origin === 'routine' ||
        origin === 'greeting' ||
        origin === 'persist' ||
        origin === 'brain_result' ||
        origin === 'brain_event' ||
        origin === 'brain_escalation'
      ) {
        voice = null;
        continue;
      }
      if (origin === 'background' || origin === 'merge' || origin === 'mail') {
        push({
          type: 'reports',
          key: `r${item.seq}`,
          origin,
          names: reportNames(item.text, said, members),
        });
        voice = null;
        continue;
      }
      const who = [
        'project_launch',
        'brain_dispatch',
        'brain_team',
        'brain_follow_up',
        'brain_answer',
      ].includes(origin ?? '')
        ? 'Orochi Brain'
        : 'you';
      post(
        {
          who,
          to: null,
          role: null,
          agent: null,
          provider: null,
          model: null,
          at: item.at,
          // A press of a surface's button is the person's message with the action under it.
          text: A2UI.spoken(item.text),
          mine: who === 'you',
          mentions: [],
          mentionsYou: false,
          queued: queued.has(item.turn) || undefined,
          files: sentFiles(item),
        },
        false,
        `u${item.seq}`,
      );
      voice = who;
      continue;
    }
    if (item.kind === 'stage') continue;
    if (item.kind === 'thought' || item.kind === 'tool_call' || item.kind === 'plan') {
      pending.push(item);
      continue;
    }
    // Why a turn ended without its work is not a note on how the route was chosen.
    if (item.kind === 'note' && item.status === 'failed') {
      flush();
      push({ type: 'trouble', key: `x${item.seq}`, text: item.text });
      voice = null;
      continue;
    }
    if (item.kind === 'note' || item.kind === 'unavailable') {
      notes.push(item);
      continue;
    }
    if (item.kind === 'brain_check_report' && Array.isArray(item.data?.updates)) {
      flush();
      push({
        type: 'brain-check-report',
        key: `brain-check${item.seq}`,
        turn: item.turn,
        at: item.at,
        updates: item.data.updates,
      });
      voice = null;
      continue;
    }
    if (item.kind === 'brain_action' && item.data?.title) {
      flush();
      push({
        type: 'project',
        action: true,
        key: `brain${item.seq}`,
        name: item.data.title,
        path: item.data.detail?.split('\n', 1)[0] ?? '',
        repository: null,
        thread: item.data.thread ?? null,
        project: item.data.project ?? undefined,
        waits: item.status === 'waiting' ? (item.data.waits ?? undefined) : undefined,
        status:
          (item.status === 'completed' && handedOver[item.data.outcome ?? '']) ||
          (brainActionLabels[item.status ?? ''] ?? ''),
        error: item.text,
        at: item.at,
      });
      voice = null;
      continue;
    }
    if (item.kind === 'project_launch' && item.data?.launch) {
      flush();
      push({
        type: 'project',
        key: `p${item.seq}`,
        name: item.data.launch.name,
        path: item.data.root,
        repository: item.data.repository,
        thread: item.data.thread,
        status:
          (item.status === 'started' && handedOver[item.data.outcome ?? '']) ||
          (projectLaunchLabels[item.status ?? ''] ?? ''),
        error: item.text,
        at: item.at,
      });
      voice = null;
      continue;
    }
    if (item.failed && item.text) {
      flush();
      push({
        type: 'aside',
        key: `f${item.seq}`,
        notes: [item],
        label: 'an attempt that failed, and what it said',
      });
      voice = null;
      continue;
    }
    flush();
    if (item.kind === 'route') {
      const d = item.data || {};
      push({
        type: 'route',
        key: `ro${item.seq}`,
        text: [d.agent, d.model, d.reasoning].filter(Boolean).join(' · '),
        resumed: !!d.resumed,
      });
    } else if (item.kind === 'agent_message') {
      const own = directReply || report;
      const who = (own && item.member) || 'lead';
      const duty = own ? null : dutyOf(item.role);
      post(
        {
          who,
          to: null,
          role: who,
          duty,
          agent: item.agent,
          provider: item.provider,
          model: item.model,
          at: item.at,
          text: report ? brief(withoutStatus(item.text)) : withoutStatus(aside?.rest || item.text),
          mine: false,
          mentions: [],
          mentionsYou: false,
          thread: own ? item.member : null,
          // Only what it names, so a picture arriving draws no other post again.
          shown: (media.get(item.turn) ?? []).filter((name) => item.text.includes(name)),
        },
        voice === who && doing === duty && !report,
        `m${item.seq}`,
      );
      voice = who;
      doing = duty;
    } else if (item.kind === 'checks') {
      const d = item.data || {};
      push({
        type: 'checks',
        key: `c${item.seq}`,
        outcome: d.outcome ?? null,
        checks: d.checks || [],
      });
    } else if (item.kind === 'media' && item.data?.sha) {
      push({ type: 'media', key: `md${item.seq}`, media: item.data as MediaData, at: item.at });
    } else if (item.kind === 'surface') {
      const surface = surfaceOf(item);
      if (surface && !surface.deleted && shownAt.get(surface.surfaceId) === item.seq)
        push({ type: 'surface', key: `sf${item.seq}`, surface, live: item.seq > lastSaid });
    }
  }
  flush();

  // Regroup by turn (first appearance orders the turns; untagged entries stay with the turn
  // before them), then put each finished turn's footer under its own entries.
  let carry: string | null = null;
  const turns = new Map<string | null, Entry[]>();
  out.forEach((entry, i) => {
    carry = tags[i] || carry;
    let entries = turns.get(carry);
    if (!entries) turns.set(carry, (entries = []));
    entries.push(entry);
  });
  out.length = 0;
  const running =
    thread.running_turn !== undefined
      ? thread.running_turn
      : thread.thread.status === 'working'
        ? thread.items.at(-1)?.turn
        : null;
  for (const [id, entries] of turns) {
    for (const entry of entries) out.push(entry);
    if (!id || id === running) continue;
    const first = turnFirst.get(id);
    const end = ends.get(id);
    if (!first || !end || end.count < 2) continue;
    out.push({
      type: 'foot',
      key: 'ft' + id,
      ms: end.at - first.at,
      endedAt: end.at,
      files: files.get(id) ?? 0,
    });
  }

  // What waits is read after what is happening: the working line, then the messages behind it.
  const waiting = out.filter((e) => e.type === 'post' && e.voice.queued);
  if (waiting.length) {
    const rest = out.filter((e) => !waiting.includes(e));
    out.length = 0;
    out.push(...rest);
  }
  // A live member can arrive before the handoff or outside the loaded page.
  for (const m of members) if (working.has(lowered(m.name))) bar(m.name);
  const status = thread.thread.status;
  const starting = running || (status === 'queued' ? thread.items.at(-1)?.turn : null);
  const steps =
    starting && (status === 'working' || status === 'queued') ? startSteps(thread, starting) : [];
  const first = steps.length > 0 && thread.items.every((i) => i.turn === starting);
  if (status === 'working' || first) {
    const room = thread.seats.filter(
      (s) => s.turn === running && !['done', 'failed', 'cancelled'].includes(s.state),
    );
    const seat = room.find((s) => !s.background);
    if (seat || !room.length || first)
      out.push({
        type: 'live',
        key: 'live',
        starting: !seat || first,
        steps,
        first,
        seats: seat
          ? [
              {
                role: seat.lead ? 'lead' : seat.role,
                duty: seat.lead ? dutyOf(seat.role) : null,
                member: seat.member,
                what: seat.peer_status || seat.doing?.split('\n')[0] || seat.state,
              },
            ]
          : [],
      });
  } else if (thread.thread.carrying)
    out.push({
      type: 'live',
      key: 'live',
      starting: true,
      carrying: true,
      steps: [],
      first: false,
      seats: [],
    });
  out.push(...waiting);
  for (const p of (input.prompts ?? []).filter((p) => p.thread_id === thread.thread.id)) {
    out.push({ type: 'ask', key: `ask${p.id}`, prompt: p });
  }
  return out;
}

/**
 * The turns that are only a message waiting: sent after the running turn began, with nothing
 * under them yet. Known only where the desktop names its running turn (`running_turn`).
 */
export function queuedTurns(thread: Thread): Set<string> {
  const out = new Set<string>();
  const running = thread.running_turn;
  if (!running) return out;
  const sizes = new Map<string, number>();
  for (const item of thread.items) sizes.set(item.turn, (sizes.get(item.turn) ?? 0) + 1);
  const began = thread.items.find((item) => item.turn === running)?.seq ?? Infinity;
  for (const item of thread.items)
    if (
      item.kind === 'user_message' &&
      item.turn !== running &&
      item.seq > began &&
      sizes.get(item.turn) === 1 &&
      !item.turn_origin
    )
      out.add(item.turn);
  return out;
}

/** The thread panel: assignment, replies and the member's own work in time order. */
export type ThreadLine =
  | { type: 'parent'; key: string; voice: Voice }
  | { type: 'post'; key: string; voice: Voice; run: boolean; report: boolean }
  | { type: 'work'; key: string; items: ItemRow[]; tools: number; thoughts: number }
  | { type: 'divider'; key: string; at: number; where: string | null }
  | { type: 'day'; key: string; at: number }
  | { type: 'new'; key: string };

/** Share the scans of the channel across all of its thread summaries. */
export function memberIndex({ thread, said, members }: TimelineInput) {
  function byMember<T extends { member?: string | null }>(rows: T[]) {
    const result = new Map<string, T[]>();
    for (const row of rows) {
      if (!row.member) continue;
      const key = lowered(row.member);
      let list = result.get(key);
      if (!list) result.set(key, (list = []));
      list.push(row);
    }
    return result;
  }
  const counts = replyCounts({ thread, said });
  if (counts.size) {
    thread = { ...thread, items: thread.items.filter((i) => !i.reply_root) };
    said = said.filter((i) => !i.reply_root);
  }
  return {
    counts,
    items: byMember(thread.items),
    messages: byMember(said.filter((l) => l.kind === 'message')),
    directed: addressed(thread, asidesOf(thread, members)),
  };
}

export function buildMemberThread(
  input: TimelineInput & { name: string },
  index = memberIndex(input),
): {
  head: BarData;
  lines: ThreadLine[];
} {
  const { thread, members, name } = input;
  const key = lowered(name);
  const messages = index.messages.get(key) ?? [];
  const asides = index.directed.get(key) ?? [];
  const handoffs = messages.filter((l) => l.via === 'handoff');
  const m = members.find((x) => lowered(x.name) === key);
  const lead = leadNow(thread.thread.agents);
  // No thread inside a thread: only replies written before are still reached from here.
  const target = (root: string) =>
    index.counts.get(root) ? { root, replyCount: index.counts.get(root) } : {};
  const asVoice = (l: Said, extra: Partial<Voice> = {}): Voice => ({
    ...target(l.via === 'lead' ? 'i:' + Math.floor(l.seq) : 'm:' + l.seq),
    who: named(l),
    to: null,
    role: l.role,
    agent: l.agent ?? lead?.agent ?? null,
    provider: l.provider ?? lead?.provider ?? null,
    model: l.model,
    at: l.at,
    ...(l.via === 'user' ? sentInPost(l.text) : { text: l.text }),
    mine: l.via === 'user',
    mentions: l.mentions,
    mentionsYou: l.mentions.includes('you'),
    broadcast: l.broadcast,
    thread: l.broadcast ? name : null,
    ...extra,
  });
  const lines: ThreadLine[] = [];
  const parent = handoffs[0];
  if (parent) lines.push({ type: 'parent', key: `p${parent.seq}`, voice: asVoice(parent) });
  else if (m?.title)
    lines.push({
      type: 'parent',
      key: 'p-title',
      voice: {
        who: 'lead',
        to: null,
        role: 'lead',
        agent: lead?.agent ?? null,
        provider: lead?.provider ?? null,
        model: null,
        at: null,
        text: `@${name} ${m.title}`,
        mine: false,
        mentions: [name],
        mentionsYou: false,
      },
    });

  type Raw = (Said & { k: 'said' }) | (Said & { k: 'again' }) | (ItemRow & { k: 'item' });
  const raw: Raw[] = [
    ...messages.filter((l) => l.via !== 'handoff').map((l) => ({ ...l, k: 'said' as const })),
    ...asides.map((l) => ({ ...l, member: name, k: 'said' as const })),
    ...handoffs.slice(1).map((l) => ({ ...l, k: 'again' as const })),
    ...(index.items.get(key) ?? []).map((i) => ({ ...i, k: 'item' as const })),
  ].sort((a, b) => (a.at ?? 0) - (b.at ?? 0) || (a.seq ?? 0) - (b.seq ?? 0));
  const items = raw.filter((l): l is ItemRow & { k: 'item' } => l.k === 'item');
  const last = new Set<ItemRow>();
  const liveIds = new Set(members.filter((m) => m.live).map((m) => m.seat_id));
  let final = true;
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i]!;
    if (item.kind === 'route') final = true;
    if (item.kind !== 'agent_message') continue;
    if (final && !(item.seat_id && liveIds.has(item.seat_id))) last.add(item);
    final = false;
  }

  let pending: ItemRow[] = [];
  let routed = false;
  let voice: string | null = null;
  let againAt = -Infinity;
  const flush = () => {
    if (pending.length)
      lines.push({
        type: 'work',
        key: `tw${pending[0]!.seq}`,
        items: pending,
        tools: pending.filter((i) => i.kind === 'tool_call').length,
        thoughts: pending.filter((i) => i.kind === 'thought').length,
      });
    pending = [];
  };
  for (const line of raw) {
    if (line.k === 'again') {
      flush();
      lines.push({ type: 'divider', key: `d${line.seq}`, at: line.at, where: null });
      lines.push({
        type: 'post',
        key: `ag${line.seq}`,
        voice: asVoice(line),
        run: false,
        report: false,
      });
      againAt = line.at;
      voice = null;
      continue;
    }
    if (line.k === 'said') {
      flush();
      const who = named(line);
      lines.push({
        type: 'post',
        key: `${line.via === 'lead' ? 'l' : 's'}${line.seq}`,
        voice: asVoice(line),
        run: voice === who,
        report: false,
      });
      voice = who;
      continue;
    }
    if (line.kind === 'thought' || line.kind === 'tool_call' || line.kind === 'plan') {
      pending.push(line);
      continue;
    }
    flush();
    if (line.kind === 'route') {
      if (routed && line.at - againAt > 120000) {
        const d = line.data || {};
        const where = [d.agent, d.model, d.reasoning].filter(Boolean).join(' · ');
        lines.push({ type: 'divider', key: `dr${line.seq}`, at: line.at, where: where || null });
        voice = null;
      }
      routed = true;
    } else if (line.kind === 'agent_message') {
      const who = line.role || name;
      lines.push({
        type: 'post',
        key: `i${line.seq}`,
        voice: {
          ...target('i:' + line.seq),
          who,
          to: null,
          role: line.role,
          agent: line.agent,
          provider: line.provider,
          model: line.model,
          at: line.at,
          text: line.text,
          mine: false,
          mentions: [],
          mentionsYou: false,
        },
        run: voice === who,
        report: last.has(line),
      });
      voice = who;
    }
  }
  flush();
  return { head: barFor(name, messages, members, asides), lines };
}

/** Threads (members) that are running or have something waiting on the person. */
export function activeMembers(members: Member[]): Member[] {
  return members.filter((m) => m.live || m.needs || m.state === 'asking');
}

/** The agents a seat's own CLI runs inside its tool calls, as the activity tree draws them. */
export const tasksOf = (seatId: string, tasks: LiveTask[]) =>
  tasks.filter((t) => t.seat_id === seatId);

/** A single message, independent of other conversations with the same speaker. */
export function messageLines({ thread, said }: TimelineInput, root: string): ThreadLine[] {
  const seq = Number(root.slice(2));
  const source = root.startsWith('i:')
    ? thread.items.find((i) => i.seq === seq)
    : said.find((i) => i.seq === seq && i.kind === 'message');
  if (!source) return [];
  const voice = (row: ItemRow | Said): Voice => {
    const mine = 'via' in row ? row.via === 'user' : row.kind === 'user_message';
    return {
      mine,
      who: mine ? 'you' : 'via' in row ? named(row) : row.member || 'lead',
      text: row.text,
      at: row.at,
      role: row.role,
      agent: row.agent,
      model: row.model,
      provider: row.provider,
      to: null,
      mentions: 'via' in row ? row.mentions : [],
      mentionsYou: false,
      ...('turn' in row && mine ? { files: sentFiles(row) } : {}),
    };
  };
  const lines: ThreadLine[] = [{ type: 'parent', key: root, voice: voice(source) }];
  const replies = [
    ...thread.items.filter(
      (i) =>
        i.reply_root === root &&
        (['user_message', 'agent_message'].includes(i.kind) ||
          (i.kind === 'note' && i.status === 'failed')),
    ),
    ...said.filter((i) => i.reply_root === root),
  ];
  replies.sort((a, b) => (a.at ?? 0) - (b.at ?? 0) || a.seq - b.seq);
  for (const row of replies)
    lines.push({
      type: 'post',
      key: row.kind + row.seq,
      voice: voice(row),
      run: false,
      report: false,
    });
  return lines;
}
