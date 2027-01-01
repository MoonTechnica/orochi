import type { ConversationUpdate, EarlierTurns, Member, Said, Thread } from '@orochi/protocol';

/** A conversation as its desktop last gave it, with the version that names it there. */
export interface HeldConversation {
  version: string;
  thread: Thread;
  said: Said[];
  members: Member[];
  /** The first turn held, the row it is held from, and whether the desktop has more before. */
  from?: number | null;
  fromSeq?: number | null;
  earlier?: boolean;
}

/** `held` with the turns before it put in front. Rows already held stay as they are. */
export function withEarlier(held: HeldConversation, turns: EarlierTurns): HeldConversation {
  const first = held.thread.items[0]?.seq ?? Infinity;
  const older = turns.items.filter((row) => row.seq < first);
  return {
    ...held,
    thread: older.length
      ? { ...held.thread, items: [...older, ...held.thread.items] }
      : held.thread,
    from: turns.from ?? null,
    fromSeq: turns.from_seq ?? null,
    earlier: !!turns.earlier,
  };
}

function priorHeader(from: HeldConversation | null, next: Thread['thread']) {
  const prev = from?.thread.thread;
  if (!prev) return next;
  if (same(prev, next)) return prev;
  return same(prev.agents, next.agents) ? { ...next, agents: prev.agents } : next;
}

/**
 * The conversation after an update: the update itself where it is whole, else `held` with what
 * changed put in. Null when the update builds on something else than what is held, which is
 * then to be asked for whole. What did not change stays the same object, so nothing drawn from
 * it is drawn again.
 */
export function applyUpdate(
  held: HeldConversation | null,
  update: ConversationUpdate,
): HeldConversation | null {
  if (update.base && update.base !== held?.version) return null;
  const from = update.base ? held : null;
  let items = from?.thread.items ?? [];
  // Most streaming updates append or replace just the tail. Keep the general
  // merge for deletions, out-of-order batches, and historical edits.
  const last = items.at(-1);
  const first = update.items[0];
  if (
    last &&
    first &&
    !update.gone.length &&
    first.seq >= last.seq &&
    update.items.every((row, i) => !i || row.seq > update.items[i - 1]!.seq)
  ) {
    items = first.seq === last.seq ? items.slice(0, -1) : items.slice();
    for (const row of update.items) items.push(row);
  } else if (update.items.length || update.gone.length) {
    const next = new Map(items.map((item) => [item.seq, item]));
    for (const seq of update.gone) next.delete(seq);
    for (const item of update.items) next.set(item.seq, item);
    items = [...next.values()].sort((a, b) => a.seq - b.seq);
  }
  const said = from?.said ?? [];
  const thread: Thread = {
    thread: priorHeader(from, update.thread),
    running_turn: update.running_turn,
    level: update.level,
    items,
    seats: update.seats ?? from?.thread.seats ?? [],
    files: update.files ?? from?.thread.files ?? [],
  };
  // Version hashes omit the thread header and running turn. Compare these
  // even on an empty delta, without walking the unchanged history.
  const prior = from?.thread;
  const unchanged =
    prior &&
    items === prior.items &&
    thread.seats === prior.seats &&
    thread.files === prior.files &&
    thread.level === prior.level &&
    thread.running_turn === prior.running_turn &&
    thread.thread === prior.thread;
  return {
    // What changed says nothing of where the part begins: turns read since are still held.
    from: from ? from.from : (update.from ?? null),
    fromSeq: from ? from.fromSeq : (update.from_seq ?? null),
    earlier: from ? from.earlier : !!update.earlier,
    version: update.version,
    thread: unchanged ? prior : thread,
    said:
      from && !update.said.length && update.said_kept === said.length
        ? said
        : [...said.slice(0, update.said_kept), ...update.said],
    members: update.members ?? from?.members ?? [],
  };
}

/** Retain the previous JSON snapshot when polling returned the same data. */
export function retainSnapshot<T>(before: T, next: T): T {
  return same(before, next) ? before : next;
}

const same = (a: unknown, b: unknown): boolean => {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object') return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every((key) => key in b && same((a as any)[key], (b as any)[key]))
  );
};

/** The new rows, each being the row drawn before wherever it says the same thing. */
export function keepRows<T extends { key: string }>(before: readonly T[], next: T[]): T[] {
  const known = new Map(before.map((row) => [row.key, row]));
  let unchanged = before.length === next.length;
  const result = next.map((row, i) => {
    const old = known.get(row.key);
    const kept = old && same(old, row) ? old : row;
    if (kept !== before[i]) unchanged = false;
    return kept;
  });
  return unchanged && Array.isArray(before) ? before : result;
}
