import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { AppState } from 'react-native';
import type {
  ConnectionState,
  LiveSeat,
  LiveTask,
  Mention,
  ProjectRow,
  Prompt,
  ResidentRow,
  ServerEvent,
} from '@orochi/protocol';
import { packLastKnown, unpackLastKnown } from '@orochi/core';
import { readLastKnown, writeLastKnown } from '../lib/cache';
import { useSession } from './session';

interface DataValue {
  projects: ProjectRow[];
  residents: ResidentRow[];
  prompts: Prompt[];
  mentions: Mention[];
  seats: LiveSeat[];
  tasks: LiveTask[];
  connection: ConnectionState;
  /** This desktop has answered since the app showed it. */
  loaded: boolean;
  /** The lists are the phone's own record of this desktop (ms it was written), not yet confirmed. */
  staleSince: number | null;
  /** When this desktop last answered, or when the record shown was written (ms). */
  seenAt: number | null;
  error: string | null;
  refresh(): Promise<void>;
  /** Called with the thread ids a `changed` event named (empty list: everything). */
  onChanged(listener: (ids: string[]) => void): () => void;
}

const Ctx = createContext<DataValue | null>(null);

export function DataProvider({ children }: { children: React.ReactNode }) {
  const { api, client, revoked, active } = useSession();
  const key = active?.key;
  const repair = !!active?.needsRepair;
  const [projects, setProjects] = useState<ProjectRow[]>([]);
  const [residents, setResidents] = useState<ResidentRow[]>([]);
  const [prompts, setPrompts] = useState<Prompt[]>([]);
  const [mentions, setMentions] = useState<Mention[]>([]);
  const [seats, setSeats] = useState<LiveSeat[]>([]);
  const [tasks, setTasks] = useState<LiveTask[]>([]);
  const [connection, setConnection] = useState<ConnectionState>('closed');
  const [loaded, setLoaded] = useState(false);
  const [staleSince, setStaleSince] = useState<number | null>(null);
  const [seenAt, setSeenAt] = useState<number | null>(null);
  const answered = useRef(false);
  const keep = useRef<{ timer: ReturnType<typeof setTimeout> | null; text: string | null }>({
    timer: null,
    text: null,
  });
  const [error, setError] = useState<string | null>(null);
  const listeners = useRef(new Set<(ids: string[]) => void>());

  const refresh = useCallback(async () => {
    if (!api || repair) return;
    try {
      const [p, pr, m, s, k, r] = await Promise.all([
        api.sidebar(),
        api.openPrompts(),
        api.mentions(),
        api.liveSeats(),
        api.liveTasks(),
        api.residents().catch(() => null),
      ]);
      setProjects(p);
      if (Array.isArray(r)) setResidents(r);
      setPrompts(pr);
      setMentions(m);
      setSeats(s);
      setTasks(k);
      setError(null);
      setLoaded(true);
      answered.current = true;
      setStaleSince(null);
      setSeenAt(Date.now());
      // Written at most every few seconds: a busy desktop changes many times a second.
      if (key) {
        keep.current.text = packLastKnown(
          { projects: p, residents: Array.isArray(r) ? r : [], mentions: m },
          Date.now(),
        );
        keep.current.timer ??= setTimeout(() => {
          keep.current.timer = null;
          if (keep.current.text) void writeLastKnown(key, keep.current.text);
        }, 3000);
      }
    } catch (e: any) {
      setError(String(e?.message ?? e));
      if (e?.status === 401) await revoked(key);
    }
  }, [api, revoked, key, repair]);

  useEffect(() => {
    setLoaded(false);
    refresh();
  }, [refresh]);

  // What this desktop last said is on the screen before it answers; its answer replaces it.
  useEffect(() => {
    if (!key || repair) return;
    let live = true;
    readLastKnown(key).then((raw) => {
      const last = unpackLastKnown(raw);
      if (!live || !last || answered.current) return;
      setProjects(last.projects);
      setResidents(last.residents);
      setMentions(last.mentions);
      setStaleSince(last.at);
      setSeenAt(last.at);
    });
    const pending = keep.current;
    return () => {
      live = false;
      if (pending.timer) clearTimeout(pending.timer);
      pending.timer = null;
    };
  }, [key, repair]);

  useEffect(() => {
    if (!client || repair) return;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const soon = (ids: string[]) => {
      listeners.current.forEach((l) => l(ids));
      if (timer) return;
      timer = setTimeout(() => {
        timer = null;
        refresh();
      }, 250);
    };
    const sub = client.subscribe(
      (event: ServerEvent) => {
        if (event.type === 'changed') soon(event.threads);
        else if (event.type === 'prompts') soon([]);
        else if (event.type === 'hello') soon([]);
      },
      setConnection,
      () => revoked(key),
    );
    // A socket that is down must not leave the lists stale.
    const poll = setInterval(() => refresh(), 20000);
    const app = AppState.addEventListener('change', (s) => s === 'active' && soon([]));
    return () => {
      sub.close();
      clearInterval(poll);
      app.remove();
      if (timer) clearTimeout(timer);
    };
  }, [client, refresh, revoked, key, repair]);

  const onChanged = useCallback((listener: (ids: string[]) => void) => {
    listeners.current.add(listener);
    return () => {
      listeners.current.delete(listener);
    };
  }, []);

  const value = useMemo(
    () => ({
      projects,
      residents,
      prompts,
      mentions,
      seats,
      tasks,
      connection,
      loaded,
      staleSince,
      seenAt,
      error,
      refresh,
      onChanged,
    }),
    [
      projects,
      residents,
      prompts,
      mentions,
      seats,
      tasks,
      connection,
      loaded,
      staleSince,
      seenAt,
      error,
      refresh,
      onChanged,
    ],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useData(): DataValue {
  const v = useContext(Ctx);
  if (!v) throw new Error('DataProvider missing');
  return v;
}
