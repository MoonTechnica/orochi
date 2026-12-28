import type {
  Member,
  Mention,
  ProjectRow,
  ResidentRow,
  Said,
  Thread,
  ThreadStatus,
} from '@orochi/protocol';

/**
 * What a desktop last said, kept on the phone so its lists are there before it answers again.
 * Only what is still true an hour later: projects with their conversations, assistants and
 * mentions. Open approvals, live seats and tasks are true only now and are never kept.
 */
export interface LastKnown {
  at: number;
  projects: ProjectRow[];
  residents: ResidentRow[];
  mentions: Mention[];
}

const VERSION = 1;
/** A record over this is thinned, and one that cannot be thinned under it is not written. */
export const CACHE_MAX_CHARS = 200_000;
const KEEP = [Infinity, 40, 12, 4];

/** The slot a desktop's last word is kept in. */
export const cacheSlot = (machineKey: string) => `orochi.last.${machineKey}`;

/** The record as text within `limit`, the least recent conversations of a project going first. */
export function packLastKnown(
  data: Omit<LastKnown, 'at'>,
  now: number,
  limit = CACHE_MAX_CHARS,
): string | null {
  for (const keep of KEEP) {
    const projects = data.projects.map((project) => ({
      ...project,
      threads:
        project.threads.length <= keep
          ? project.threads
          : [...project.threads].sort((a, b) => b.updated_at - a.updated_at).slice(0, keep),
    }));
    const text = JSON.stringify({
      v: VERSION,
      at: now,
      projects,
      residents: data.residents,
      mentions: keep === Infinity ? data.mentions : data.mentions.slice(0, keep),
    });
    if (text.length <= limit) return text;
  }
  return null;
}

/** A stored record, or null for one that is missing, damaged or from another version. */
export function unpackLastKnown(raw: string | null | undefined): LastKnown | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw);
    if (value?.v !== VERSION || typeof value.at !== 'number') return null;
    if (![value.projects, value.residents, value.mentions].every(Array.isArray)) return null;
    if (!value.projects.every((p: ProjectRow) => p && Array.isArray(p.threads))) return null;
    return {
      at: value.at,
      projects: value.projects,
      residents: value.residents,
      mentions: value.mentions,
    };
  } catch {
    return null;
  }
}

/**
 * One conversation as it was last read, kept so it can be read again while its desktop cannot
 * be reached. It is a record of what was said, not of what is happening: nothing in it is
 * running, asking or waiting, so nothing drawn from it can be answered or looks live.
 */
export interface LastConversation {
  at: number;
  thread: Thread;
  said: Said[];
  members: Member[];
}

/** How many conversations are kept, the most recently opened. */
export const CONVERSATIONS_KEPT = 6;
export const CONVERSATION_MAX_CHARS = 400_000;
const KEEP_ITEMS = [Infinity, 400, 150, 60];
const LIVE: ThreadStatus[] = ['working', 'needs_you', 'queued', 'held', 'background'];
const ENDED = ['done', 'failed', 'cancelled', 'interrupted', 'stopped'];

export const conversationSlot = (machineKey: string, thread: string) =>
  `orochi.conv.${machineKey}.${thread}`;

/** The conversation with everything that was true only at that moment taken out. */
export function settled(data: Omit<LastConversation, 'at'>): Omit<LastConversation, 'at'> {
  const row = data.thread.thread;
  return {
    thread: {
      ...data.thread,
      running_turn: null,
      thread: {
        ...row,
        status: LIVE.includes(row.status) ? 'idle' : row.status,
        asking: 0,
        seats: 0,
        background: 0,
        doing: null,
        running_since: null,
        held_until: null,
        held_since: null,
      },
      seats: data.thread.seats.map((seat) => ({
        ...seat,
        state: ENDED.includes(seat.state) ? seat.state : 'unknown',
        doing: null,
        peer_status: null,
      })),
    },
    said: data.said,
    members: data.members.map((member) => ({
      ...member,
      live: false,
      doing: null,
      needs: null,
      state: ENDED.includes(member.state) ? member.state : 'unknown',
    })),
  };
}

/** The settled conversation as text within `limit`, its oldest items and lines going first. */
export function packConversation(
  data: Omit<LastConversation, 'at'>,
  now: number,
  limit = CONVERSATION_MAX_CHARS,
): string | null {
  const calm = settled(data);
  for (const keep of KEEP_ITEMS) {
    const items = keep === Infinity ? calm.thread.items : calm.thread.items.slice(-keep);
    // A large log can exceed the cache budget in text alone. Avoid a
    // multi-megabyte stringify on the UI thread when it cannot possibly fit.
    let chars = 0;
    for (const item of items) {
      chars += item.text?.length ?? 0;
      if (chars > limit) break;
    }
    if (chars > limit) continue;
    const turns = keep === Infinity ? null : new Set(items.map((item) => item.turn));
    const text = JSON.stringify({
      v: VERSION,
      at: now,
      thread: {
        ...calm.thread,
        items,
        files: !turns ? calm.thread.files : calm.thread.files.filter((f) => turns.has(f.turn)),
      },
      said: keep === Infinity ? calm.said : calm.said.slice(-keep),
      members: calm.members,
    });
    if (text.length <= limit) return text;
  }
  return null;
}

export function unpackConversation(raw: string | null | undefined): LastConversation | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw);
    if (value?.v !== VERSION || typeof value.at !== 'number') return null;
    const thread = value.thread;
    if (!thread?.thread?.id || ![thread.items, thread.seats, thread.files].every(Array.isArray))
      return null;
    if (!Array.isArray(value.said) || !Array.isArray(value.members)) return null;
    // Settled again on the way out: a record is never trusted to be calm.
    return { at: value.at, ...settled({ thread, said: value.said, members: value.members }) };
  } catch {
    return null;
  }
}

/** Which conversations are kept, newest first. */
export interface KeptConversation {
  machine: string;
  thread: string;
  at: number;
}

export const CONVERSATION_INDEX = 'orochi.conv.index';

/** The index with this conversation at its head, and the ones that fell off its end. */
export function keepConversation(
  index: readonly KeptConversation[],
  machine: string,
  thread: string,
  now: number,
  max = CONVERSATIONS_KEPT,
): { index: KeptConversation[]; dropped: KeptConversation[] } {
  const next = [
    { machine, thread, at: now },
    ...index.filter((k) => !(k.machine === machine && k.thread === thread)),
  ];
  return { index: next.slice(0, max), dropped: next.slice(max) };
}

/** The index without one desktop's conversations, and those conversations. */
export function dropConversationsOf(
  index: readonly KeptConversation[],
  machine: string,
): { index: KeptConversation[]; dropped: KeptConversation[] } {
  return {
    index: index.filter((k) => k.machine !== machine),
    dropped: index.filter((k) => k.machine === machine),
  };
}

export function unpackConversationIndex(raw: string | null | undefined): KeptConversation[] {
  if (!raw) return [];
  try {
    const value = JSON.parse(raw);
    if (!Array.isArray(value)) return [];
    return value.filter(
      (k) =>
        k &&
        typeof k.machine === 'string' &&
        typeof k.thread === 'string' &&
        typeof k.at === 'number',
    );
  } catch {
    return [];
  }
}

export type LinkNotice = 'connecting' | 'reconnecting' | 'offline' | null;

/**
 * What a workspace screen says about its desktop above its content: nothing while the socket is
 * up and reads succeed, that the lists are the last ones known when a read failed, and that it
 * is on its way back otherwise. A first connection with nothing to show says nothing here (the
 * screen's own placeholder does).
 */
export function linkNotice(link: {
  connection: 'connecting' | 'open' | 'closed';
  /** This desktop has answered since the screen opened. */
  loaded: boolean;
  /** The last read failed. */
  failed: boolean;
  /** What is shown came from the phone's own record. */
  stale: boolean;
}): LinkNotice {
  if (link.failed) return 'offline';
  if (link.connection === 'open') return null;
  if (link.loaded) return 'reconnecting';
  return link.stale ? 'connecting' : null;
}

/** Cached messages can arrive before the first HTTP response. They never
 * authorize a send, and their presence alone says nothing about connectivity. */
export function conversationAccess(
  cachedAt: number | null,
  hasThread: boolean,
  failed: boolean,
  paired: boolean,
) {
  if (cachedAt !== null && (failed || !paired)) return 'offline';
  if (cachedAt !== null || !hasThread || !paired) return 'pending';
  return 'live';
}
