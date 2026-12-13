import React, { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import { Alert, AppState, Platform } from 'react-native';
import * as Notifications from 'expo-notifications';
import { getSecret, setSecret } from '../lib/storage';
import { usePrefs } from './prefs';
import { useSession } from './session';

interface NotifyValue {
  enabled: boolean;
  loaded: boolean;
  permission: 'granted' | 'denied' | 'unknown';
  setEnabled(on: boolean): Promise<void>;
}

const Ctx = createContext<NotifyValue | null>(null);
const KEY = 'orochi.notify';
const native = Platform.OS !== 'web';

export function NotifyPrefsProvider({ children }: { children: React.ReactNode }) {
  const { ready, machines } = useSession();
  const { t } = usePrefs();
  const [preference, setPreference] = useState<'on' | 'off' | null>();
  const [permission, setPermission] = useState<NotifyValue['permission'] | null>(null);
  const [appState, setAppState] = useState(AppState.currentState);
  const offered = useRef(false);
  const paired = ready && machines.some((machine) => machine.token && !machine.needsRepair);

  useEffect(() => {
    getSecret(KEY)
      .then((value) => setPreference(value === 'on' || value === 'off' ? value : null))
      .catch(() => setPreference('off'));
    if (!native) return;
    const readPermission = () => {
      void Notifications.getPermissionsAsync()
        .then((p) => setPermission(p.granted ? 'granted' : p.canAskAgain ? 'unknown' : 'denied'))
        .catch(() => {});
    };
    readPermission();
    const app = AppState.addEventListener('change', (state) => {
      setAppState(state);
      if (state === 'active') readPermission();
    });
    return () => app.remove();
  }, []);

  const setEnabled = useCallback(async (on: boolean) => {
    if (on && native) {
      if (Platform.OS === 'android') {
        await Notifications.setNotificationChannelAsync('default', {
          name: 'Orochi',
          importance: Notifications.AndroidImportance.DEFAULT,
        });
      }
      let p = await Notifications.getPermissionsAsync();
      if (!p.granted && p.canAskAgain) p = await Notifications.requestPermissionsAsync();
      setPermission(p.granted ? 'granted' : p.canAskAgain ? 'unknown' : 'denied');
      on = p.granted;
    }
    await setSecret(KEY, on ? 'on' : 'off');
    setPreference(on ? 'on' : 'off');
    if (!on && native) await Notifications.setBadgeCountAsync(0).catch(() => {});
  }, []);

  useEffect(() => {
    if (
      !native ||
      !paired ||
      appState !== 'active' ||
      preference !== null ||
      permission === null ||
      permission === 'denied' ||
      offered.current
    )
      return;
    offered.current = true;
    Alert.alert(
      t('Enable notifications?'),
      t('Get notified when a task needs your input, finishes, or Orochi Brain sends an update.'),
      [
        {
          text: t('Not now'),
          style: 'cancel',
          onPress: () => void setEnabled(false).catch(() => {}),
        },
        { text: t('Allow'), onPress: () => void setEnabled(true).catch(() => {}) },
      ],
      { cancelable: false },
    );
  }, [appState, paired, permission, preference, setEnabled, t]);

  return (
    <Ctx.Provider
      value={{
        enabled: preference === 'on',
        loaded: preference !== undefined,
        permission: permission ?? 'unknown',
        setEnabled,
      }}
    >
      {children}
    </Ctx.Provider>
  );
}

export function useNotify(): NotifyValue {
  const value = useContext(Ctx);
  if (!value) throw new Error('NotifyPrefsProvider missing');
  return value;
}
