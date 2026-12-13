import { useEffect, useRef } from 'react';
import { AppState, Platform } from 'react-native';
import * as Notifications from 'expo-notifications';
import {
  badgeCount,
  noticesFor,
  snapshotOf,
  titleIn,
  withMachine,
  type Notice,
  type Snapshot,
} from '@orochi/core';
import { useNotify } from './notifyPrefs';
import { usePush } from './push';
import { useAttention } from './attention';
import { useData } from './data';
import { useOpenThread } from './open';
import { useSession } from './session';
import { usePrefs } from './prefs';

const native = Platform.OS !== 'web';

if (native) {
  Notifications.setNotificationHandler({
    handleNotification: async (notification) => {
      const local = notification.request.content.data?.orochiLocal === true;
      return {
        shouldShowBanner: local,
        shouldShowList: local,
        shouldPlaySound: false,
        shouldSetBadge: local,
      };
    },
  });
}

/** Connected fallback and unread badge for the active machine and its paired neighbours. */
export function LocalNotifications() {
  const { projects, prompts, mentions, loaded } = useData();
  const { t } = usePrefs();
  const { machines, active } = useSession();
  const { others } = useAttention();
  const openThread = useOpenThread();
  const { enabled, permission } = useNotify();
  const { hosts } = usePush();
  const before = useRef<Snapshot | null>(null);
  const fired = useRef(new Set<string>());

  const fire = (n: Notice, machine?: string) => {
    if (machine && hosts.has(machine) && (n.kind === 'prompt' || n.kind === 'finished')) return;
    if (fired.current.has(`${machine}:${n.key}`)) return;
    fired.current.add(`${machine}:${n.key}`);
    Notifications.scheduleNotificationAsync({
      content: {
        title: n.title,
        body:
          n.kind === 'prompt'
            ? `${t('Needs you')}: ${n.body}`
            : n.kind === 'finished'
              ? t(n.body)
              : n.body,
        data: { orochiLocal: true, thread: n.thread, machine },
      },
      trigger: null,
    }).catch(() => {});
  };

  // The other machines: only questions and mentions are known for them (polled).
  const beforeOthers = useRef<Record<string, Snapshot>>({});
  useEffect(() => {
    for (const m of machines) {
      const seen = others[m.key];
      if (!seen || seen.state !== 'online') continue;
      const notices = noticesFor(
        beforeOthers.current[m.key] ?? null,
        [],
        seen.prompts,
        seen.mentions,
      );
      beforeOthers.current[m.key] = snapshotOf([], seen.prompts, seen.mentions);
      if (!enabled || permission !== 'granted' || !native) continue;
      const name = titleIn({ machines, activeKey: active?.key ?? null }, m);
      for (const n of notices) fire(withMachine(n, name, machines.length), m.key);
    }
  }, [others]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!loaded) return;
    const next = snapshotOf(projects, prompts, mentions);
    const notices = noticesFor(before.current, projects, prompts, mentions);
    before.current = next;
    if (!enabled || permission !== 'granted' || !native) return;
    Notifications.setBadgeCountAsync(
      badgeCount(prompts, mentions) +
        Object.values(others).reduce((n, o) => n + badgeCount(o.prompts, o.mentions), 0),
    ).catch(() => {});
    const mine = active ? titleIn({ machines, activeKey: active.key }, active) : '';
    for (const n of notices) fire(withMachine(n, mine, machines.length), active?.key);
  }, [projects, prompts, mentions, loaded, enabled]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!native) return;
    const open = (data: any) => {
      if (data?.orochiLocal === true && typeof data.thread === 'string') {
        void Notifications.clearLastNotificationResponseAsync().catch(() => {});
        void openThread(data.machine, data.thread);
      }
    };
    Notifications.getLastNotificationResponseAsync()
      .then((r) => r && open(r.notification.request.content.data))
      .catch(() => {});
    const sub = Notifications.addNotificationResponseReceivedListener((r) =>
      open(r.notification.request.content.data),
    );
    const app = AppState.addEventListener('change', (s) => {
      if (s === 'active') Notifications.dismissAllNotificationsAsync().catch(() => {});
    });
    return () => {
      sub.remove();
      app.remove();
    };
  }, [openThread]);

  return null;
}
