import { useSyncExternalStore } from 'react';
import { bytesToBase64 } from '../lib/terminalPage';

/**
 * The shells the person has open, each on its own connection to the desktop. A shell belongs
 * to its tab, not to the screen that draws it: leaving the screen keeps it, and coming back
 * replays what it printed meanwhile. Closing the tab (or the app) ends it, since the desktop
 * ends a shell when its connection closes.
 */
export type Phase =
  | { kind: 'connecting' }
  | { kind: 'open' }
  | { kind: 'ended'; code: number | null }
  | { kind: 'failed' };

interface Shell {
  /** The desktop it runs on. */
  owner: string;
  socket: WebSocket | null;
  phase: Phase;
  /** What it printed, base64 chunks in order, for a screen that attaches later. */
  printed: string[];
  size: number;
  hear: ((chunk: string) => void) | null;
}

// A chunk dropped from the front may cut an escape sequence; a few bad cells at the very top
// of a long scrollback is the price of a bound.
const KEEP = 1_500_000;

const shells = new Map<string, Shell>();
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

const set = (shell: Shell, phase: Phase) => {
  shell.phase = phase;
  tell();
};

/** Starts the shell of tab `id` at `url`, in place of whatever that tab had. */
export function startShell(id: string, owner: string, url: string) {
  endShell(id);
  const shell: Shell = {
    owner,
    socket: null,
    phase: { kind: 'connecting' },
    printed: [],
    size: 0,
    hear: null,
  };
  shells.set(id, shell);
  const socket = new WebSocket(url);
  socket.binaryType = 'arraybuffer';
  let opened = false;
  socket.onopen = () => {
    opened = true;
    set(shell, { kind: 'open' });
  };
  socket.onmessage = (event) => {
    if (typeof event.data === 'string') {
      try {
        const said = JSON.parse(event.data);
        if (said.type === 'exit') set(shell, { kind: 'ended', code: said.code ?? null });
      } catch {
        /* not ours */
      }
      return;
    }
    const chunk = bytesToBase64(event.data as ArrayBuffer);
    shell.printed.push(chunk);
    shell.size += chunk.length;
    while (shell.size > KEEP && shell.printed.length > 1)
      shell.size -= shell.printed.shift()!.length;
    shell.hear?.(chunk);
  };
  socket.onclose = () => {
    if (shell.socket !== socket) return;
    shell.socket = null;
    if (shell.phase.kind !== 'ended')
      set(shell, opened ? { kind: 'ended', code: null } : { kind: 'failed' });
  };
  shell.socket = socket;
  tell();
}

/** A screen starts drawing the shell: everything printed so far, then each chunk as it comes. */
export function watchShell(id: string, hear: (chunk: string) => void): string[] {
  const shell = shells.get(id);
  if (!shell) return [];
  shell.hear = hear;
  return [...shell.printed];
}

export function unwatchShell(id: string, hear: (chunk: string) => void) {
  const shell = shells.get(id);
  if (shell?.hear === hear) shell.hear = null;
}

export function tellShell(id: string, message: Record<string, unknown>) {
  const socket = shells.get(id)?.socket;
  if (socket && socket.readyState === 1) socket.send(JSON.stringify(message));
}

export function endShell(id: string) {
  const shell = shells.get(id);
  if (!shell) return;
  shells.delete(id);
  const socket = shell.socket;
  shell.socket = null;
  shell.hear = null;
  socket?.close();
  tell();
}

export function endShellsOf(owner: string) {
  for (const [id, shell] of [...shells]) if (shell.owner === owner) endShell(id);
}

export const hasShell = (id: string) => shells.has(id);

/** Every shell's phase by tab id, the same object until one changes. */
let phases: Record<string, Phase> = {};
let stale = true;
listeners.add(() => {
  stale = true;
});
const snapshot = () => {
  if (stale) {
    phases = Object.fromEntries([...shells].map(([id, shell]) => [id, shell.phase]));
    stale = false;
  }
  return phases;
};

export function useShellPhases(): Record<string, Phase> {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}
