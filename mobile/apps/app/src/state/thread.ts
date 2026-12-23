import { useCallback, useEffect, useRef, useState } from 'react';
import { RemoteError, type Api, type Member, type Said, type Thread } from '@orochi/protocol';
import {
  applyUpdate,
  packConversation,
  unpackConversation,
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
  reload(): Promise<void>;
}

// What each desktop last gave, for every screen of a conversation and for coming back to it: the
// next read is then only what changed.
const HELD = 4;
const held = new Map<string, HeldConversation>();
// A desktop from before `conversation` is read the old way, and asked again in a while.
const older = new Map<string, number>();
const OLDER_FOR = 5 * 60 * 1000;

async function readConversationOf(api: Api, machine: string, id: string) {
  const slot = `${machine} ${id}`;
  if ((older.get(machine) ?? 0) < Date.now()) {
    try {
      const last = held.get(slot) ?? null;
      let update = await api.conversation(id, last?.version);
      let next = update && applyUpdate(last, update);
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
      return { thread: next?.thread ?? null, said: next?.said ?? [], members: next?.members ?? [] };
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
  return { thread, said, members };
}

/** One conversation, kept fresh by the change feed. */
export function useThreadData(id: string): ThreadData {
  const { api, revoked, active } = useSession();
  const key = active?.key;
  const { onChanged } = useData();
  const [thread, setThread] = useState<Thread | null>(null);
  const [said, setSaid] = useState<Said[]>([]);
  const [members, setMembers] = useState<Member[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [cachedAt, setCachedAt] = useState<number | null>(null);
  const answered = useRef(false);
  const keep = useRef<{ timer: ReturnType<typeof setTimeout>; write: () => void } | null>(null);
  const busy = useRef(false);
  const again = useRef(false);

  const reload = useCallback(async () => {
    if (!api) return;
    if (busy.current) {
      again.current = true;
      return;
    }
    busy.current = true;
    try {
      const { thread: th, said: room, members: mem } = await readConversationOf(api, key ?? '', id);
      setThread(th);
      setSaid(room);
      setMembers(mem);
      setError(null);
      answered.current = true;
      setCachedAt(null);
      // Kept for reading offline, a moment after the last change: a turn changes many times.
      if (key && th) {
        if (keep.current) clearTimeout(keep.current.timer);
        const write = () => {
          keep.current = null;
          const text = packConversation({ thread: th, said: room, members: mem }, Date.now());
          if (text) void writeConversation(key, id, text);
        };
        keep.current = { timer: setTimeout(write, 1500), write };
      }
    } catch (e: any) {
      setError(String(e?.message ?? e));
      if (e?.status === 401) revoked(key);
    } finally {
      busy.current = false;
      setLoading(false);
      if (again.current) {
        again.current = false;
        reload();
      }
    }
  }, [api, id, revoked, key]);

  useEffect(() => {
    setLoading(true);
    reload();
  }, [reload]);

  // What was read last time is on the screen until the desktop answers, and stays if it cannot.
  useEffect(() => {
    if (!key) return;
    let live = true;
    answered.current = false;
    setCachedAt(null);
    void readConversation(key, id).then((raw) => {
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

  useEffect(
    () => onChanged((ids) => (ids.length === 0 || ids.includes(id)) && reload()),
    [onChanged, id, reload],
  );

  return { thread, said, members, loading, error, cachedAt, reload };
}
