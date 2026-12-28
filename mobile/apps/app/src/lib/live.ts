import { useVisibleScreen } from '../state/visible';
import { hasPage, retainSnapshot } from '@orochi/core';
import { Alert } from 'react-native';
import { usePrefs } from '../state/prefs';
import { useHiddenPages } from '../state/tabs';
import { useEffect, useRef, useState } from 'react';
import type { AgentPage, Simulator } from '@orochi/protocol';
import { useSession } from '../state/session';

/**
 * What a conversation's agents drive on the desktop, read the way the window's tabs read it:
 * the page each agent's browser is on and the simulators they drive, and frames of either.
 * Looking only.
 */
const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** Polls `read` every `every` ms while mounted; the last answer, null until one. `key` names
 *  what is read, so a different conversation starts afresh. */
function usePoll<T>(key: string | null, read: () => Promise<T>, every: number): T | null {
  const [value, setValue] = useState<T | null>(null);
  const visible = useVisibleScreen();
  const reader = useRef(read);
  reader.current = read;
  useEffect(() => {
    setValue(null);
  }, [key]);
  useEffect(() => {
    if (!visible || key === null) return;
    let alive = true;
    (async () => {
      while (alive) {
        try {
          const next = await reader.current();
          if (alive)
            setValue((old) => (key.startsWith('sims:') ? retainSnapshot(old, next) : next));
        } catch {
          /* the desktop may be older or asleep: the next round says */
        }
        await pause(every);
      }
    })();
    return () => {
      alive = false;
    };
  }, [key, every, visible]);
  return value;
}

const pageChanges = new Set<(thread: string, agent: string) => void>();

// The broker owns the page. Desktops predating view_close on shared
// tabs can only dismiss the preview locally until they are updated.
export function useClosePage(thread: string) {
  const { api } = useSession();
  const { hide } = useHiddenPages(thread);
  const { t } = usePrefs();
  return async (agent: string) => {
    if (!api) return false;
    try {
      await api.agentAct(thread, agent, 'view_close');
      pageChanges.forEach((notify) => notify(thread, agent));
      return true;
    } catch (e) {
      if (e instanceof Error && /is not done to an agent's page|unknown command/i.test(e.message)) {
        hide(agent, true);
        Alert.alert(
          t('Update the desktop to close this tab everywhere. The preview is hidden here.'),
        );
        return true;
      }
      Alert.alert(t('Could not close tab'), e instanceof Error ? e.message : String(e));
      return false;
    }
  };
}

/** The pages this conversation's agents have open. `off` when the desktop's browser is off. */
export function usePages(thread: string, every = 2000) {
  const { api } = useSession();
  const listed = usePoll(api ? `pages:${thread}` : null, () => api!.agentPages(thread), every);
  const { hidden, hide } = useHiddenPages(thread);
  // Hide a closed page immediately, then trust the next list (the same
  // browser may already have opened another page).
  const [removed, setRemoved] = useState<{ list: typeof listed; ids: string[] } | null>(null);
  useEffect(() => {
    const notify = (where: string, agent: string) => {
      if (thread === where)
        setRemoved((last) => ({
          list: listed,
          ids: [...(last?.list === listed ? last.ids : []), agent],
        }));
    };
    pageChanges.add(notify);
    return () => {
      pageChanges.delete(notify);
    };
  }, [thread, listed]);
  const live = listed?.agents?.filter(
    (p) => hasPage(p.url) && !(removed?.list === listed && removed.ids.includes(p.scope)),
  );
  return {
    pages: live?.filter((p) => !hidden(p.scope)) ?? null,
    closed: live?.filter((p) => hidden(p.scope)) ?? [],
    hide,
    off: Boolean(listed?.off),
  };
}

/** The booted simulators this conversation's agents drive. */
export function useSimulators(thread: string, every = 4000, enabled = true) {
  const { api } = useSession();
  const { hidden, hide } = useHiddenPages(thread, 'simulator');
  const all = usePoll(
    api && enabled ? `sims:${thread}` : null,
    () => api!.simulators(thread),
    every,
  );
  const devices = all
    ? [
        ...new Map(
          all.filter((d: Simulator) => d.state === 'Booted').map((d) => [d.udid, d]),
        ).values(),
      ]
    : null;
  return { devices, open: devices?.filter((d) => !hidden(d.udid)) ?? [], hide };
}

/** The newest frame of an agent's page, as a data address, and its width / height. */
export function useBrowserFrame(agent: string | null, width: number, height: number, every = 150) {
  const { api } = useSession();
  const visible = useVisibleScreen();
  const [frame, setFrame] = useState<{ uri: string; ratio: number } | null>(null);
  const size = useRef({ width, height });
  size.current = { width, height };
  useEffect(() => {
    setFrame(null);
    if (!visible || !api || !agent) return;
    let alive = true;
    let since: number | null = null;
    (async () => {
      while (alive) {
        try {
          const r = await api.agentFrame(agent, since, size.current.width, size.current.height);
          if (alive && r?.frame?.jpeg) {
            since = r.frame.seq;
            const ratio = r.frame.width && r.frame.height ? r.frame.width / r.frame.height : 0.66;
            setFrame({ uri: `data:image/jpeg;base64,${r.frame.jpeg}`, ratio });
          }
        } catch {
          if (alive) {
            since = null;
            setFrame(null);
          }
          await pause(800);
        }
        await pause(every);
      }
    })();
    return () => {
      alive = false;
      api.agentUnwatch(agent).catch(() => {});
    };
  }, [api, agent, every, visible]);
  return frame;
}

/** Screenshots of a simulator, one as soon as the last arrived, at most every `every` ms. */
export function useSimulatorFrame(device: string | null, every = 300) {
  const { api } = useSession();
  const visible = useVisibleScreen();
  const [image, setImage] = useState<string | null>(null);
  useEffect(() => {
    setImage(null);
    if (!visible || !api || !device) return;
    let alive = true;
    (async () => {
      while (alive) {
        try {
          const r = await api.simulatorFrame(device);
          if (alive) setImage(r?.image || null);
        } catch {
          await pause(1500);
        }
        await pause(every);
      }
    })();
    return () => {
      alive = false;
    };
  }, [api, device, every, visible]);
  return image;
}

/** An address as a person reads it: host and path, a sandbox's long host as localhost:port. */
export function readableUrl(url: string | undefined): string {
  if (!url) return '';
  try {
    const u = new URL(url);
    if (!/^https?:$/.test(u.protocol)) return '';
    const sandbox = /^(\d+)-[0-9a-f]{8,}\.localhost$/.exec(u.hostname);
    const host = sandbox ? `localhost:${sandbox[1]}` : u.host;
    return `${host}${u.pathname === '/' ? '' : u.pathname}`;
  } catch {
    return '';
  }
}

export const pageName = (p: AgentPage) => p.title || readableUrl(p.url) || p.label || p.scope;
