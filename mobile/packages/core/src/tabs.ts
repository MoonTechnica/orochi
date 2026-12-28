/**
 * What the person has open inside one conversation, beside the chat itself: shells, their
 * browser pages, simulators, and the files, pictures and recordings they are looking at. The phone's answer to the window's tab strip — a list, since a strip
 * does not fit a phone.
 */
export type TabKind = 'terminal' | 'browser' | 'simulator' | 'file' | 'media';

export interface Tab {
  /** Stable identity, independent of the current URL or selected simulator. */
  id: string;
  kind: TabKind;
  /** A file name, device name or page title. */
  title: string;
  detail?: string;
  /** Stable number within this kind of tool and conversation. */
  n?: number;
  device?: string;
  path?: string;
  /** The conversation's media item a `media` tab shows. */
  media?: string;
  /** What a file or media tab holds, for its mark. */
  shows?: 'text' | 'image' | 'video' | 'audio';
  /** When it was last opened. */
  at: number;
}

/** Files and media accumulate by being looked at; only the most recent are worth a row. */
export const FILE_TABS = 5;

export const BROWSER_TAB = 'browser';
export const newToolId = (kind: 'web' | 'sim' | 'term') =>
  `${kind}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;

export function availableSimulator(tabs: readonly Tab[], devices: readonly { udid: string }[]) {
  const used = new Set(tabs.filter((t) => t.kind === 'simulator').map((t) => t.device));
  return (devices.find((d) => !used.has(d.udid)) ?? devices[0])?.udid;
}

export const fileTab = (path: string) => `file:${path}`;
export const mediaTab = (id: string) => `media:${id}`;
const looked = (t: Tab) => t.kind === 'file' || t.kind === 'media';

const ORDER: Record<TabKind, number> = { terminal: 0, browser: 1, simulator: 2, file: 3, media: 3 };

/** Shells by number, then the browser, then files and media newest first. */
export function orderTabs(tabs: readonly Tab[]): Tab[] {
  return [...tabs].sort(
    (a, b) => ORDER[a.kind] - ORDER[b.kind] || (!looked(a) ? (a.n ?? 0) - (b.n ?? 0) : b.at - a.at),
  );
}

/** Opens a tab, or brings what is already open up to date; the oldest files give way. */
export function withTab(tabs: readonly Tab[], tab: Tab): Tab[] {
  if (tab.kind === 'browser' || tab.kind === 'simulator') {
    const same = tabs.filter((t) => t.kind === tab.kind);
    const used = new Set(same.map((t) => t.n));
    let n = 1;
    while (used.has(n)) n++;
    tab = { ...tab, n: same.find((t) => t.id === tab.id)?.n ?? tab.n ?? n };
  }
  const next = [...tabs.filter((t) => t.id !== tab.id), tab];
  const files = next.filter(looked).sort((a, b) => b.at - a.at);
  const dropped = new Set(files.slice(FILE_TABS).map((t) => t.id));
  return orderTabs(next.filter((t) => !dropped.has(t.id)));
}

export const withoutTab = (tabs: readonly Tab[], id: string): Tab[] =>
  tabs.filter((t) => t.id !== id);

/** The lowest number no open shell of the conversation has. */
export function nextTerminal(tabs: readonly Tab[]): number {
  const used = new Set(tabs.filter((t) => t.kind === 'terminal').map((t) => t.n));
  let n = 1;
  while (used.has(n)) n++;
  return n;
}

/** Conversations whose tabs are remembered, per desktop: the most recently used. */
export const TAB_THREADS = 40;

const newest = (tabs: readonly Tab[]) => tabs.reduce((at, t) => Math.max(at, t.at), 0);

/**
 * One desktop's tabs by conversation, as written down. A shell lives only as long as the app
 * does, so it is never kept; neither is a conversation with nothing open.
 */
export function packTabs(threads: ReadonlyMap<string, readonly Tab[]>): string | null {
  const kept = [...threads]
    .map(([thread, tabs]) => [thread, tabs.filter((t) => t.kind !== 'terminal')] as const)
    .filter(([, tabs]) => tabs.length > 0)
    .sort((a, b) => newest(b[1]) - newest(a[1]))
    .slice(0, TAB_THREADS);
  return kept.length ? JSON.stringify(Object.fromEntries(kept)) : null;
}

export function unpackTabs(text: string | null): Map<string, Tab[]> {
  const out = new Map<string, Tab[]>();
  if (!text) return out;
  try {
    const read: unknown = JSON.parse(text);
    if (!read || typeof read !== 'object' || Array.isArray(read)) return out;
    for (const [thread, tabs] of Object.entries(read)) {
      if (!Array.isArray(tabs)) continue;
      const good = tabs.filter(
        (t): t is Tab =>
          !!t &&
          typeof t.id === 'string' &&
          (t.kind === 'browser' || t.kind === 'simulator' || looked(t)) &&
          typeof t.title === 'string' &&
          typeof t.at === 'number' &&
          (t.kind !== 'browser' || hasPage(t.detail) || hasPage(t.title)),
      );
      if (good.length) out.set(thread, orderTabs(good));
    }
  } catch {
    /* unreadable: nothing was open */
  }
  return out;
}

export const tabsSlot = (machineKey: string) => `tabs:${machineKey}`;

/** Prefer the next page, then the preceding page when closing the last one. */
export function adjacentTab(ids: readonly string[], active: string): string | undefined {
  const index = ids.indexOf(active);
  return ids[index + 1] ?? ids[index - 1];
}
export function hasPage(url?: string) {
  return Boolean(url?.trim() && !/^about:(blank|srcdoc)(?:[?#]|$)/i.test(url.trim()));
}
