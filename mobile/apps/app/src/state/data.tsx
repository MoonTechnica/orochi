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
  EventSubscription,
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
  reconnectIfNeeded(): void;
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
  const [stream, setStream] = useState<ConnectionState>('closed');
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

  // Commands and reads use authenticated HTTP. The change feed only
  // accelerates updates and can be blocked independently on mobile networks.
  const connection: ConnectionState = repair || error ? 'closed' : loaded ? 'open' : 'connecting';
  const pollingFast = stream !== 'open' || Boolean(error);
  const events = useRef<EventSubscription | null>(null);
  const generation = useRef(0);
  const pendingRead = useRef<Promise<void> | null>(null);
  const reconnectIfNeeded = useCallback(() => {
    if (repair) return;
    generation.current++;
    pendingRead.current = null;
    if (stream !== 'open' || error) events.current?.reconnect();
    listeners.current.forEach((notify) => notify([]));
  }, [repair, stream, error]);

  const refresh = useCallback((): Promise<void> => {
    if (!api || repair) return Promise.resolve();
    if (pendingRead.current) return pendingRead.current;
    const run = ++generation.current;
    const current = () => run === generation.current;
    // A slow secondary request must not withhold the project list. Keep
    // previous data on transient errors, but never keep stale approval actions.
    async function read<T>(
      source: Promise<T>,
      apply: (value: T) => void,
      failed?: (error: Error) => void,
    ) {
      try {
        const value = await source;
        if (current()) apply(value);
      } catch (e: any) {
        if (!current()) return;
        if (e?.status === 401) {
          generation.current++;
          pendingRead.current = null;
          await revoked(key);
        } else {
          failed?.(e);
        }
      }
    }
    const work = Promise.all([
      read(
        api.sidebar(),
        (value) => {
          answered.current = true;
          setProjects(value);
          setLoaded(true);
          setStaleSince(null);
          setSeenAt(Date.now());
          setError(null);
        },
        (e) => setError(String(e?.message ?? e)),
      ),
      read(api.openPrompts(), setPrompts, () => setPrompts([])),
      read(api.mentions(), setMentions),
      read(api.liveSeats(), setSeats),
      read(api.liveTasks(), setTasks),
      read(api.residents(), (value) => {
        if (Array.isArray(value)) setResidents(value);
      }),
    ])
      .then(() => {})
      .finally(() => {
        if (current()) pendingRead.current = null;
      });
    pendingRead.current = work;
    return work;
  }, [api, revoked, key, repair]);

  useEffect(() => {
    setLoaded(false);
    setError(null);
    answered.current = false;
    void refresh();
    return () => {
      generation.current++;
      pendingRead.current = null;
    };
  }, [refresh]);

  useEffect(() => {
    if (!key || repair || !loaded || error || !seenAt) return;
    keep.current.text = packLastKnown({ projects, residents, mentions }, seenAt);
    keep.current.timer ??= setTimeout(() => {
      keep.current.timer = null;
      if (keep.current.text) void writeLastKnown(key, keep.current.text);
    }, 3000);
  }, [key, repair, loaded, error, seenAt, projects, residents, mentions]);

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
      pending.text = null;
    };
  }, [key, repair]);

  useEffect(() => {
    if (!client || repair) return;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let disposed = false;
    let queued = false;
    const update = async () => {
      // An event can arrive after sidebar responded while a secondary read
      // is still running. Coalesce such events into one trailing refresh.
      if (queued) return;
      if (pendingRead.current) {
        queued = true;
        const previous = generation.current;
        await pendingRead.current;
        queued = false;
        if (disposed || previous !== generation.current) return;
      }
      void refresh();
    };
    const soon = (ids: string[]) => {
      listeners.current.forEach((l) => l(ids));
      if (timer) return;
      timer = setTimeout(() => {
        timer = null;
        void update();
      }, 250);
    };
    const sub = client.subscribe(
      (event: ServerEvent) => {
        if (event.type === 'changed') soon(event.threads);
        else if (event.type === 'prompts') soon([]);
        else if (event.type === 'hello') soon([]);
      },
      setStream,
      // A socket policy close alone must never erase local drafts.
      // Confirm revocation via an authenticated HTTP response.
      () => soon([]),
    );
    events.current = sub;

    // A sleeping phone may still report an open socket on its old network.
    let slept = AppState.currentState === 'background';
    const app = AppState.addEventListener('change', (s) => {
      if (s === 'background') slept = true;
      if (s !== 'active') return;
      if (slept) {
        generation.current++;
        pendingRead.current = null;
        sub.reconnect();
      }
      slept = false;
      soon([]);
    });
    return () => {
      disposed = true;
      events.current = null;
      sub.close();
      app.remove();
      if (timer) clearTimeout(timer);
    };
  }, [client, refresh, repair]);

  useEffect(() => {
    if (!client || repair) return;
    const poll = setInterval(
      () => {
        if (AppState.currentState !== 'active') return;
        void refresh();
        listeners.current.forEach((notify) => notify([]));
      },
      pollingFast ? 5000 : 20000,
    );
    return () => clearInterval(poll);
  }, [client, repair, refresh, pollingFast]);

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
      reconnectIfNeeded,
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
      reconnectIfNeeded,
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
