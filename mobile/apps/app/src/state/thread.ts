import { useVisibleScreen } from './visible';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { RemoteError, type Api, type Member, type Said, type Thread } from '@orochi/protocol';
import {
  applyUpdate,
  conversationAccess,
  packConversation,
  unpackConversation,
  withEarlier,
  type HeldConversation,
} from '@orochi/core';
import { readConversation, writeConversation } from '../lib/cache';
import { useData } from './data';
import { useSession } from './session';

export interface ThreadData {
  thread: Thread | null;
  said: Said[];
  members: Member[];
  loading: boolean;
  error: string | null;
  /**
   * What is shown is the phone's own record of the conversation (ms it was written), which its
   * desktop has not confirmed: read it, do not act on it.
   */
  cachedAt: number | null;
  access: ReturnType<typeof conversationAccess>;
  /** The desktop has turns before the ones held; `loadEarlier` reads the next of them. */
  earlier: boolean;
  loadEarlier(): Promise<void>;
  reload(): Promise<void>;
}

// What each desktop last gave, for every screen of a conversation and for coming back to it: the
// next read is then only what changed.
const HELD = 4;
const held = new Map<string, HeldConversation>();
// A desktop from before `conversation` is read the old way, and asked again in a while.
const older = new Map<string, number>();
const OLDER_FOR = 5 * 60 * 1000;

// A tab switch can mount the next screen before the last request finishes.
const reads = new WeakMap<Api, Map<string, ReturnType<typeof fetchConversation>>>();
function readConversationOf(api: Api, machine: string, id: string) {
  let pending = reads.get(api);
  if (!pending) reads.set(api, (pending = new Map()));
  const work = pending.get(id);
  if (work) return work;
  const next = fetchConversation(api, machine, id).finally(() => pending.delete(id));
  pending.set(id, next);
  return next;
}

async function fetchConversation(api: Api, machine: string, id: string) {
  const slot = `${machine} ${id}`;
  if ((older.get(machine) ?? 0) < Date.now()) {
    try {
      const last = held.get(slot) ?? null;
      let update = await api.conversation(id, last?.version);
      // Turns before may have been read meanwhile: they are of the same version.
      const now = held.get(slot) ?? null;
      const onto = now && last && now.version === last.version ? now : last;
      let next = update && applyUpdate(onto, update);
      if (update && !next) {
        update = await api.conversation(id);
        next = update && applyUpdate(null, update);
      }
      held.delete(slot);
      if (next) held.set(slot, next);
      for (const old of held.keys()) {
        if (held.size <= HELD) break;
        held.delete(old);
      }
      return {
        thread: next?.thread ?? null,
        said: next?.said ?? [],
        members: next?.members ?? [],
        earlier: !!next?.earlier,
      };
    } catch (e) {
      if (!(e instanceof RemoteError) || e.status !== 404) throw e;
      older.set(machine, Date.now() + OLDER_FOR);
    }
  }
  const [thread, said, members] = await Promise.all([
    api.thread(id),
    api.room(id),
    api.members(id),
  ]);
  return { thread, said, members, earlier: false };
}

/** The turns before the ones held, put in front of them. Null where there are none to read. */
async function fetchEarlier(api: Api, machine: string, id: string) {
  const slot = `${machine} ${id}`;
  const last = held.get(slot);
  if (!last?.earlier || last.from == null) return null;
  const turns = await api.earlier(id, last.from, last.fromSeq);
  const now = held.get(slot);
  if (!turns || !now || now.from !== last.from) return null;
  const next = withEarlier(now, turns);
  held.set(slot, next);
  return next;
}

/** One conversation, kept fresh by the change feed. */
export function useThreadData(id: string): ThreadData {
  const { api, revoked, active } = useSession();
  const key = active?.key;
  const focused = useVisibleScreen();
  const { onChanged } = useData();
  const [thread, setThread] = useState<Thread | null>(null);
  const [said, setSaid] = useState<Said[]>([]);
  const [members, setMembers] = useState<Member[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [cachedAt, setCachedAt] = useState<number | null>(null);
  const [earlier, setEarlier] = useState(false);
  const reading = useRef(false);
  const answered = useRef(false);
  const keep = useRef<{ timer: ReturnType<typeof setTimeout>; write: () => void } | null>(null);
  const state = useMemo(
    () => ({
      busy: false,
      cancel: undefined as undefined | (() => void),
      again: false,
      live: true,
      last: null as Pick<ThreadData, 'thread' | 'said' | 'members'> | null,
    }),
    [api, id, key],
  );
  useEffect(() => {
    state.live = true;
    return () => {
      state.live = false;
    };
  }, [state]);

  const reload = useCallback(async () => {
    if (!api) return;
    if (state.busy) {
      state.again = true;
      return;
    }
    state.cancel?.();
    state.busy = true;
    try {
      const {
        thread: th,
        said: room,
        members: mem,
        earlier: more,
      } = await readConversationOf(api, key ?? '', id);
      if (!state.live) return;
      setEarlier(more);
      const prev = state.last;
      state.last = { thread: th, said: room, members: mem };
      setThread(th);
      setSaid(room);
      setMembers(mem);
      setError(null);
      answered.current = true;
      setCachedAt(null);
      // Kept for reading offline, a moment after the last change: a turn changes many times.
      if (key && th && (prev?.thread !== th || prev.said !== room || prev.members !== mem)) {
        if (keep.current) clearTimeout(keep.current.timer);
        const write = () => {
          keep.current = null;
          const text = packConversation({ thread: th, said: room, members: mem }, Date.now());
          if (text) void writeConversation(key, id, text);
        };
        keep.current = { timer: setTimeout(write, 1500), write };
      }
    } catch (e: any) {
      if (!state.live) return;
      setError(String(e?.message ?? e));
      if (e?.status === 401) revoked(key);
    } finally {
      state.busy = false;
      if (state.live) setLoading(false);
      if (state.live && state.again) {
        state.again = false;
        reload();
      }
    }
  }, [api, id, revoked, key, state]);

  useEffect(() => {
    if (!focused) return;
    if (!state.last) setLoading(true);
    void reload();
  }, [reload, focused, state]);

  // What was read last time is on the screen until the desktop answers, and stays if it cannot.
  useEffect(() => {
    if (!key) return;
    let live = true;
    answered.current = false;
    setCachedAt(null);
    void readConversation(key, id).then((raw) => {
      if (!live || answered.current) return;
      const last = unpackConversation(raw);
      if (!live || !last || answered.current) return;
      setThread(last.thread);
      setSaid(last.said);
      setMembers(last.members);
      setCachedAt(last.at);
    });
    return () => {
      live = false;
      // Leaving a conversation writes what was pending rather than losing it.
      const pending = keep.current;
      if (pending) {
        clearTimeout(pending.timer);
        pending.write();
      }
    };
  }, [key, id]);

  useEffect(() => {
    if (!focused) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const off = onChanged((ids) => {
      if ((ids.length && !ids.includes(id)) || timer) return;
      // Coalesce the send acknowledgement and change-feed burst. A read that
      // starts after a notification already includes that change.
      timer = setTimeout(() => {
        timer = undefined;
        void reload();
      }, 80);
      state.cancel = () => {
        clearTimeout(timer);
        timer = undefined;
      };
    });
    return () => {
      off();
      state.cancel?.();
      state.cancel = undefined;
    };
  }, [onChanged, id, reload, focused, state]);

  const loadEarlier = useCallback(async () => {
    if (!api || reading.current) return;
    reading.current = true;
    try {
      const next = await fetchEarlier(api, key ?? '', id);
      if (!state.live || !next) return;
      if (state.last) state.last = { ...state.last, thread: next.thread };
      setThread(next.thread);
      setEarlier(!!next.earlier);
    } catch {
      // The row stays, to be pressed again.
    } finally {
      reading.current = false;
    }
  }, [api, id, key, state]);

  const access = conversationAccess(cachedAt, !!thread, error !== null, !!api);
  return {
    thread,
    said,
    members,
    loading,
    error,
    cachedAt,
    access,
    earlier,
    loadEarlier,
    reload,
  };
}
