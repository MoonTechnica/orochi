import { expect, test } from 'vitest';
import {
  BROWSER_TAB,
  FILE_TABS,
  TAB_THREADS,
  fileTab,
  mediaTab,
  nextTerminal,
  packTabs,
  unpackTabs,
  withTab,
  withoutTab,
  type Tab,
} from '../src/tabs';

const file = (path: string, at: number): Tab => ({
  id: fileTab(path),
  kind: 'file',
  title: path.split('/').pop()!,
  path,
  at,
});
const shell = (n: number): Tab => ({ id: `term-${n}`, kind: 'terminal', title: '', n, at: n });
const browser: Tab = { id: BROWSER_TAB, kind: 'browser', title: 'Example', at: 3 };

test('tabs are listed shells first, then the browser, then files newest first', () => {
  let tabs: Tab[] = [];
  for (const tab of [file('a.rs', 1), browser, shell(2), file('b.rs', 5), shell(1)])
    tabs = withTab(tabs, tab);
  expect(tabs.map((t) => t.id)).toEqual(['term-1', 'term-2', 'browser', 'file:b.rs', 'file:a.rs']);
});

test('opening what is open again replaces it, and only the newest files are kept', () => {
  let tabs: Tab[] = [browser];
  for (let i = 0; i < FILE_TABS + 1; i++) tabs = withTab(tabs, file(`f${i}.ts`, 10 + i));
  // A picture from the conversation takes a place among them, as a file does.
  const shot: Tab = { id: mediaTab('m1'), kind: 'media', title: 'shot.png', media: 'm1', at: 50 };
  tabs = withTab(tabs, shot);
  tabs = withTab(tabs, { ...browser, title: 'Later', at: 99 });
  expect(tabs.filter((t) => t.kind === 'file')).toHaveLength(FILE_TABS - 1);
  expect(tabs.find((t) => t.kind !== 'browser')).toEqual(shot);
  expect(tabs.some((t) => t.id === 'file:f0.ts' || t.id === 'file:f1.ts')).toBe(false);
  expect(tabs.filter((t) => t.kind === 'browser').map((t) => t.title)).toEqual(['Later']);
  expect(withoutTab(tabs, BROWSER_TAB).some((t) => t.kind === 'browser')).toBe(false);
});

test('a new shell takes the lowest number that is free', () => {
  expect(nextTerminal([])).toBe(1);
  expect(nextTerminal([shell(1), shell(3), browser])).toBe(2);
});

test('shells are never written down, and what is read back is checked', () => {
  const open = new Map([
    ['t1', [shell(1), browser, file('a.rs', 1)]],
    ['t2', [shell(1)]],
  ]);
  const kept = unpackTabs(packTabs(open));
  expect([...kept.keys()]).toEqual(['t1']);
  expect(kept.get('t1')!.map((t) => t.id)).toEqual(['browser', 'file:a.rs']);
  expect(packTabs(new Map([['t2', [shell(1)]]]))).toBeNull();
  expect(unpackTabs('{"t":[{"id":"x","kind":"terminal","title":"","at":1},7,null]}').size).toBe(0);
  expect(unpackTabs('[1]').size).toBe(0);
  expect(unpackTabs('nonsense').size).toBe(0);
  expect(unpackTabs(null).size).toBe(0);
});

test('only the most recently used conversations are remembered', () => {
  const open = new Map<string, Tab[]>();
  for (let i = 0; i < TAB_THREADS + 3; i++) open.set(`t${i}`, [file('a.rs', i)]);
  const kept = unpackTabs(packTabs(open));
  expect(kept.size).toBe(TAB_THREADS);
  expect(kept.has('t0')).toBe(false);
  expect(kept.has(`t${TAB_THREADS + 2}`)).toBe(true);
});
