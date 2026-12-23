import type { ConversationUpdate, Member, Said, Thread } from '@orochi/protocol';

/** A conversation as its desktop last gave it, with the version that names it there. */
export interface HeldConversation {
  version: string;
  thread: Thread;
  said: Said[];
  members: Member[];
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
  if (update.items.length || update.gone.length) {
    const next = new Map(items.map((item) => [item.seq, item]));
    for (const seq of update.gone) next.delete(seq);
    for (const item of update.items) next.set(item.seq, item);
    items = [...next.values()].sort((a, b) => a.seq - b.seq);
  }
  const said = from?.said ?? [];
  return {
    version: update.version,
    thread: {
      thread: update.thread,
      running_turn: update.running_turn,
      level: update.level,
      items,
      seats: update.seats ?? from?.thread.seats ?? [],
      files: update.files ?? from?.thread.files ?? [],
    },
    said:
      from && !update.said.length && update.said_kept === said.length
        ? said
        : [...said.slice(0, update.said_kept), ...update.said],
    members: update.members ?? from?.members ?? [],
  };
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
  return next.map((row) => {
    const old = known.get(row.key);
    return old && same(old, row) ? old : row;
  });
}
