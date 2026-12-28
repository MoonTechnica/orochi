import { useEffect, useMemo, useSyncExternalStore } from 'react';
import { packTabs, tabsSlot, unpackTabs, withTab, withoutTab, type Tab } from '@orochi/core';
import { readKept, writeKept } from '../lib/cache';
import { useSession } from './session';
import { endShellsOf } from './terminals';

// One list per conversation of one desktop, held here so every screen that shows it (the
// conversation, each viewer, the drawer) reads the same one and hears the same changes. A
// desktop's lists are written as one file, so forgetting the desktop forgets them all.
export interface TabScope {
  machine: string;
  thread: string;
}

const machines = new Map<string, Map<string, Tab[]>>();
const loaded = new Set<string>();
const listeners = new Set<() => void>();
const NONE: Tab[] = [];

const tell = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const threadsOf = (machine: string) => {
  let threads = machines.get(machine);
  if (!threads) machines.set(machine, (threads = new Map()));
  return threads;
};

const change = (scope: TabScope, next: Tab[]) => {
  const threads = threadsOf(scope.machine);
  threads.set(scope.thread, next);
  tell();
  void writeKept(tabsSlot(scope.machine), packTabs(threads), 'document');
};

async function load(machine: string) {
  if (loaded.has(machine)) return;
  loaded.add(machine);
  const kept = unpackTabs(await readKept(tabsSlot(machine), 'document'));
  if (!kept.size || !loaded.has(machine)) return;
  // What was opened before the read came back stays; what was kept joins it.
  const threads = threadsOf(machine);
  for (const [thread, tabs] of kept) {
    let next = threads.get(thread) ?? [];
    // Simulator tabs are now derived from booted devices, never stale snapshots.
    for (const tab of tabs)
      if (tab.kind !== 'simulator' && !next.some((t) => t.id === tab.id)) next = withTab(next, tab);
    threads.set(thread, next);
  }
  tell();
}

/** Where a conversation's tabs are kept, or null with no desktop. */
export function useTabScope(thread: string | null | undefined): TabScope | null {
  const { active } = useSession();
  const machine = active?.key;
  useEffect(() => {
    if (machine) void load(machine);
  }, [machine]);
  // The same object while it names the same place, so an effect can depend on it.
  return useMemo(() => (machine && thread ? { machine, thread } : null), [machine, thread]);
}

export const tabsOf = (scope: TabScope): Tab[] =>
  machines.get(scope.machine)?.get(scope.thread) ?? NONE;

export function useTabs(scope: TabScope | null): Tab[] {
  const read = () => (scope ? tabsOf(scope) : NONE);
  return useSyncExternalStore(subscribe, read, read);
}

/** Opens a tab or brings it up to date. A change of nothing tells nobody. */
export function openTab(scope: TabScope, tab: Omit<Tab, 'at'>) {
  const now = tabsOf(scope);
  const had = now.find((t) => t.id === tab.id);
  if (
    had &&
    had.device === tab.device &&
    had.title === tab.title &&
    had.detail === tab.detail &&
    had.kind !== 'file'
  )
    return;
  change(scope, withTab(now, { ...tab, at: Date.now() }));
}

export function closeTab(scope: TabScope, id: string) {
  const now = tabsOf(scope);
  if (now.some((t) => t.id === id)) change(scope, withoutTab(now, id));
}

/** Nothing opened on a desktop stays once it is gone: its shells end and its lists go. */
export async function forgetTabs(machine: string) {
  endShellsOf(machine);
  machines.delete(machine);
  hiddenPages.delete(machine);
  void writeKept(previewSlot(machine), null);
  loaded.delete(machine);
  tell();
  await writeKept(tabsSlot(machine), null, 'document');
}

// Closing a preview only changes this phone. The agent owns its browser session.
const hiddenPages = new Map<string, readonly string[]>();
const previewSlot = (machine: string) => 'orochi.previews.' + machine;
const emptyPages: readonly string[] = [];
export function useHiddenPages(thread: string, kind: 'page' | 'simulator' = 'page') {
  const machine = useSession().active?.key;
  const read = () => (machine ? (hiddenPages.get(machine) ?? emptyPages) : emptyPages);
  const pages = useSyncExternalStore(subscribe, read, read);
  useEffect(() => {
    if (!machine || hiddenPages.has(machine)) return;
    let live = true;
    void readKept(previewSlot(machine)).then((raw) => {
      if (!live || hiddenPages.has(machine)) return;
      let list: string[] = [];
      try {
        const parsed = JSON.parse(raw ?? '[]');
        if (Array.isArray(parsed)) list = parsed.filter((item) => typeof item === 'string');
      } catch {
        /* cache miss */
      }
      hiddenPages.set(machine, list);
      tell();
    });
    return () => {
      live = false;
    };
  }, [machine]);
  const key = (agent: string) =>
    JSON.stringify(kind === 'page' ? [thread, agent] : [thread, kind, agent]);
  return {
    hidden: (agent: string) => pages.includes(key(agent)),
    hide: (agent: string, hide: boolean) => {
      if (!machine) return;
      const next = read().filter((item) => item !== key(agent));
      if (hide) next.push(key(agent));
      const bounded = next.slice(-256);
      hiddenPages.set(machine, bounded);
      tell();
      void writeKept(previewSlot(machine), JSON.stringify(bounded));
    },
  };
}
