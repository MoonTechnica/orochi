import React, { createContext, useContext, useEffect, useRef, useState } from 'react';
import { AppState, Platform } from 'react-native';
import type { NotificationClickEvent } from 'react-native-onesignal';
import Constants from 'expo-constants';
import { useRootNavigationState, useRouter } from 'expo-router';
import { pushTap } from '@orochi/core';
import { RemoteClient, RemoteError } from '@orochi/protocol';
import { usePrefs } from './prefs';
import { useNotify } from './notifyPrefs';
import { useOpenAssistant, useOpenWorkNotice } from './open';
import { useSession } from './session';

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const appId = String(Constants.expoConfig?.extra?.oneSignalAppId ?? '').trim();
type Sdk = typeof import('react-native-onesignal').OneSignal;

function nativeSdk(): Sdk | null {
  if (Platform.OS === 'web' || !uuid.test(appId)) return null;
  try {
    return require('react-native-onesignal').OneSignal;
  } catch {
    return null;
  }
}

type PushState = 'unavailable' | 'off' | 'registering' | 'registered' | 'fallback';
const Ctx = createContext<{ state: PushState; hosts: ReadonlySet<string> }>({
  state: 'unavailable',
  hosts: new Set(),
});

export function PushProvider({ children }: { children: React.ReactNode }) {
  const { enabled, loaded, permission } = useNotify();
  const { ready, machines } = useSession();
  const { lang } = usePrefs();
  const nav = useRootNavigationState();
  const router = useRouter();
  const openWorkNotice = useOpenWorkNotice();
  const openAssistant = useOpenAssistant();
  const [sdk] = useState(nativeSdk);
  const [subscription, setSubscription] = useState<string | null>(null);
  const [hosts, setHosts] = useState<ReadonlySet<string>>(new Set());
  const [registered, setRegistered] = useState(false);
  const [tap, setTap] = useState<ReturnType<typeof pushTap>>(null);
  const initialized = useRef(false);
  const handled = useRef(new Set<string>());

  useEffect(() => {
    if (!sdk || !loaded || (!enabled && !initialized.current)) return;
    const onTap = (event: NotificationClickEvent) => {
      const payload = event.notification.additionalData as { v?: unknown } | undefined;
      const parsed = pushTap(payload);
      if (!parsed || (payload?.v !== undefined && (payload.v !== 1 || parsed.thread))) return;
      setTap(parsed);
    };
    const onForeground = (event: { preventDefault(): void }) => event.preventDefault();
    sdk.Notifications.addEventListener('click', onTap);
    sdk.Notifications.addEventListener('foregroundWillDisplay', onForeground);
    if (!initialized.current) {
      sdk.initialize(appId);
      initialized.current = true;
    }
    const push = sdk.User.pushSubscription;
    let live = true;
    const refresh = async () => {
      const [id, token, optedIn] = await Promise.all([
        push.getIdAsync(),
        push.getTokenAsync(),
        push.getOptedInAsync(),
      ]);
      if (live) setSubscription(enabled && id && token && optedIn && uuid.test(id) ? id : null);
    };
    const read = () => void refresh().catch(() => {});
    push.addEventListener('change', read);
    sdk.Notifications.addEventListener('permissionChange', read);
    if (enabled && permission === 'granted') push.optIn();
    else if (!enabled || permission === 'denied') push.optOut();
    read();
    return () => {
      live = false;
      push.removeEventListener('change', read);
      sdk.Notifications.removeEventListener('permissionChange', read);
      sdk.Notifications.removeEventListener('click', onTap);
      sdk.Notifications.removeEventListener('foregroundWillDisplay', onForeground);
    };
  }, [sdk, loaded, enabled, permission]);

  useEffect(() => {
    if (sdk && subscription) sdk.User.setLanguage(lang);
  }, [sdk, subscription, lang]);

  // Update all paired hosts, including hosts without an open event stream. Serialize syncs so an
  // earlier registration request cannot arrive after a user turns notifications off.
  const syncing = useRef(Promise.resolve());
  useEffect(() => {
    if (!sdk || !ready || !loaded) return;
    if (enabled && permission !== 'denied' && !subscription) return;
    const wanted =
      enabled && permission === 'granted' && subscription
        ? { app_id: appId, id: subscription }
        : null;
    let live = true;
    let queued = false;
    const sync = () => {
      if (queued) return;
      queued = true;
      syncing.current = syncing.current
        .then(async () => {
          if (!live) return;
          const results = await Promise.all(
            machines.map(async (machine) => {
              if (!machine.token || machine.needsRepair) return null;
              try {
                const client = RemoteClient.for(machine.host, machine.port, machine.token, {
                  timeoutMs: 5000,
                });
                const result = await client.updatePushSubscription(wanted);
                return wanted && result.ok ? machine.key : null;
              } catch (error) {
                // A temporary connection failure leaves a previously registered host on push.
                if (wanted && error instanceof RemoteError && error.status === 0)
                  return { offline: machine.key };
                return null;
              }
            }),
          );
          if (!live) return;
          setHosts(
            (previous) =>
              new Set(
                results.flatMap((result) =>
                  typeof result === 'string'
                    ? [result]
                    : result && previous.has(result.offline)
                      ? [result.offline]
                      : [],
                ),
              ),
          );
          setRegistered(true);
        })
        .catch(() => {})
        .finally(() => {
          queued = false;
        });
    };
    sync();
    const interval = setInterval(sync, 15000);
    const app = AppState.addEventListener('change', (state) => {
      if (state === 'active') sync();
    });
    return () => {
      live = false;
      clearInterval(interval);
      app.remove();
    };
  }, [sdk, ready, loaded, enabled, permission, subscription, machines]);

  useEffect(() => {
    if (!tap || !ready || !nav?.key) return;
    const machine = machines.find((m) => m.machineId === tap.machine);
    const id = `${tap.machine}:${tap.notice ?? tap.thread}`;
    if (handled.current.has(id)) return;
    handled.current.add(id);
    setTap(null);
    if (!machine || !machine.token || machine.needsRepair) {
      router.push('/notifications');
      return;
    }
    if (tap.thread) {
      void openAssistant(machine.key, tap.thread);
      return;
    }
    if (tap.notice === null) return;
    const remote = RemoteClient.for(machine.host, machine.port, machine.token, { timeoutMs: 5000 });
    void remote
      .workNotice(tap.notice)
      .then((notice) => {
        if (!notice) return router.push('/notifications');
        return openWorkNotice(machine.key, notice);
      })
      .catch(() => router.push({ pathname: '/notifications', params: { host: machine.key } }));
  }, [tap, ready, nav?.key, machines, openWorkNotice, openAssistant, router]);

  const state = !sdk
    ? 'unavailable'
    : !enabled
      ? 'off'
      : hosts.size
        ? 'registered'
        : registered && subscription
          ? 'fallback'
          : 'registering';
  return <Ctx.Provider value={{ state, hosts }}>{children}</Ctx.Provider>;
}

export const usePush = () => useContext(Ctx);
