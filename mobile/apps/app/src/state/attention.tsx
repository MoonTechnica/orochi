import React, { createContext, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { AppState } from 'react-native';
import {
  RemoteClient,
  api,
  baseUrl,
  type LiveSeat,
  type LiveTask,
  type Mention,
  type ProjectRow,
  type Prompt,
  type ResidentRow,
} from '@orochi/protocol';
import {
  buildHome,
  packLastKnown,
  titleIn,
  unpackLastKnown,
  type Home,
  type Machine,
  type MachineSnapshot,
  seatLabel,
} from '@orochi/core';
import { readLastKnown, writeLastKnown } from '../lib/cache';
import { useData } from './data';
import { usePrefs } from './prefs';
import { useSession } from './session';

export type MachineState = 'online' | 'connecting' | 'offline' | 'repair';

export interface Waiting {
  machineKey: string;
  machineName: string;
  kind: 'prompt' | 'mention';
  id: string;
  thread: string;
  title: string;
  body: string;
}

interface Seen {
  state: MachineState;
  error: string | null;
  /** When it last answered, or when the record shown was written (ms). */
  seenAt: number | null;
  projects: ProjectRow[];
  residents: ResidentRow[];
  prompts: Prompt[];
  mentions: Mention[];
  seats: LiveSeat[];
  tasks: LiveTask[];
}

const blank = (state: MachineState, error: string | null = null): Seen => ({
  state,
  error,
  seenAt: null,
  projects: [],
  residents: [],
  prompts: [],
  mentions: [],
  seats: [],
  tasks: [],
});

interface AttentionValue {
  states: Record<string, MachineState>;
  /** What the machines other than the active one have waiting, read by polling. */
  others: Record<string, Seen>;
  waiting: Waiting[];
  /** Every desktop's last word, the active one live and the others polled. */
  home: Home;
  snapshots: MachineSnapshot[];
  /** Reads the active machine again and polls the others now. */
  refreshAll(): Promise<void>;
}

const Ctx = createContext<AttentionValue | null>(null);
const EVERY = 20000;

/**
 * The active machine is read live by `DataProvider` (WebSocket). The others are only polled
 * (open questions and mentions), and only while the app is in the foreground: no socket is
 * held for a machine nobody is looking at.
 */
export function AttentionProvider({ children }: { children: React.ReactNode }) {
  const { machines, active, revoked } = useSession();
  const { t } = usePrefs();
  const {
    connection,
    error,
    loaded,
    prompts,
    mentions,
    projects,
    residents,
    seats,
    tasks,
    seenAt,
    refresh,
  } = useData();
  const [others, setOthers] = useState<Record<string, Seen>>({});
  const watch = useMemo(
    () => machines.filter((m) => m.key !== active?.key),
    [machines, active?.key],
  );
  const signature = watch
    .map((m) => `${m.key}|${m.host}|${m.port}|${m.token}|${m.needsRepair ? 1 : 0}`)
    .join(',');
  const live = useRef(true);
  const pollNow = useRef<() => Promise<void>>(async () => {});

  useEffect(() => {
    live.current = true;
    const one = async (m: Machine) => {
      if (m.needsRepair) {
        setOthers((o) => ({ ...o, [m.key]: blank('repair') }));
        return;
      }
      const a = api(
        new RemoteClient({ base: baseUrl(m.host, m.port), token: m.token, timeoutMs: 6000 }),
      );
      try {
        const [sidebar, p, me, seatList, taskList, residentList] = await Promise.all([
          a.sidebar(),
          a.openPrompts(),
          a.mentions(),
          a.liveSeats(),
          a.liveTasks(),
          a.residents().catch(() => null),
        ]);
        const residentRows = Array.isArray(residentList) ? residentList : [];
        const kept = packLastKnown(
          { projects: sidebar, residents: residentRows, mentions: me },
          Date.now(),
        );
        if (kept) void writeLastKnown(m.key, kept);
        if (live.current)
          setOthers((o) => ({
            ...o,
            [m.key]: {
              state: 'online',
              error: null,
              seenAt: Date.now(),
              projects: sidebar,
              residents: Array.isArray(residentList) ? residentList : (o[m.key]?.residents ?? []),
              prompts: p,
              mentions: me,
              seats: seatList,
              tasks: taskList,
            },
          }));
      } catch (e: any) {
        if (!live.current) return;
        if (e?.status === 401) revoked(m.key);
        setOthers((o) => ({
          ...o,
          [m.key]: {
            ...(o[m.key] ?? blank('offline')),
            state: e?.status === 401 ? 'repair' : 'offline',
            error: String(e?.message ?? e),
          },
        }));
      }
    };
    // Until a desktop answers, Home shows what it said last.
    for (const m of watch) {
      if (m.needsRepair) continue;
      void readLastKnown(m.key).then((raw) => {
        const last = unpackLastKnown(raw);
        if (!last || !live.current) return;
        setOthers((o) =>
          o[m.key]
            ? o
            : {
                ...o,
                [m.key]: {
                  ...blank('connecting'),
                  seenAt: last.at,
                  projects: last.projects,
                  residents: last.residents,
                  mentions: last.mentions,
                },
              },
        );
      });
    }
    const all = () => AppState.currentState === 'active' && watch.forEach(one);
    pollNow.current = async () => {
      await Promise.all(watch.map(one));
    };
    all();
    const timer = setInterval(all, EVERY);
    const app = AppState.addEventListener('change', (s) => s === 'active' && all());
    return () => {
      live.current = false;
      clearInterval(timer);
      app.remove();
    };
  }, [signature]); // eslint-disable-line react-hooks/exhaustive-deps

  const value = useMemo<AttentionValue>(() => {
    const states: Record<string, MachineState> = {};
    const store = { machines, activeKey: active?.key ?? null };
    const waiting: Waiting[] = [];
    const add = (m: Machine, p: Prompt[], me: Mention[], at: ProjectRow[]) => {
      const rows = new Map(at.flatMap((x) => x.threads).map((th) => [th.id, th]));
      const machineName = titleIn(store, m);
      for (const x of p)
        waiting.push({
          machineKey: m.key,
          machineName,
          kind: 'prompt',
          id: `p${x.id}`,
          thread: x.thread_id,
          title: x.thread_title || x.project,
          body: x.title || '',
        });
      for (const x of me)
        waiting.push({
          machineKey: m.key,
          machineName,
          kind: 'mention',
          id: `m${x.message_id}`,
          thread: x.thread_id,
          title: t('{who} mentioned you').replace(
            '{who}',
            seatLabel(rows.get(x.thread_id), x.member ?? x.who, t),
          ),
          body: x.text.slice(0, 140),
        });
    };
    for (const m of machines) {
      if (m.key === active?.key) {
        states[m.key] = m.needsRepair
          ? 'repair'
          : error && connection !== 'open'
            ? 'offline'
            : connection === 'open'
              ? 'online'
              : connection === 'connecting' || !loaded
                ? 'connecting'
                : 'offline';
        if (!m.needsRepair) add(m, prompts, mentions, projects);
      } else {
        const seen = others[m.key];
        states[m.key] = m.needsRepair ? 'repair' : (seen?.state ?? 'connecting');
        if (seen && !m.needsRepair) add(m, seen.prompts, seen.mentions, seen.projects);
      }
    }
    const snapshots: MachineSnapshot[] = machines.map((m) => {
      const name = titleIn(store, m);
      if (m.key === active?.key)
        return {
          key: m.key,
          name,
          state: states[m.key],
          error: m.needsRepair ? null : error,
          seenAt: m.needsRepair ? null : seenAt,
          projects: m.needsRepair ? [] : projects,
          residents: m.needsRepair ? [] : residents,
          prompts: m.needsRepair ? [] : prompts,
          mentions: m.needsRepair ? [] : mentions,
          seats: m.needsRepair ? [] : seats,
          tasks: m.needsRepair ? [] : tasks,
        };
      const seen = others[m.key] ?? blank(m.needsRepair ? 'repair' : 'connecting');
      return { key: m.key, name, ...seen, state: states[m.key] };
    });
    const refreshAll = async () => {
      await Promise.all([refresh(), pollNow.current()]);
    };
    return { states, others, waiting, snapshots, home: buildHome(snapshots), refreshAll };
  }, [
    machines,
    active?.key,
    others,
    connection,
    error,
    loaded,
    prompts,
    mentions,
    projects,
    residents,
    seats,
    tasks,
    seenAt,
    refresh,
    t,
  ]);

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useAttention(): AttentionValue {
  const v = useContext(Ctx);
  if (!v) throw new Error('AttentionProvider missing');
  return v;
}
