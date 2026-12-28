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
    for (const tab of tabs) if (!next.some((t) => t.id === tab.id)) next = withTab(next, tab);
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
  loaded.delete(machine);
  tell();
  await writeKept(tabsSlot(machine), null, 'document');
}
