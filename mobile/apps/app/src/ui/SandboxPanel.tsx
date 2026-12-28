import React, { useCallback, useState } from 'react';
import { AppState, Pressable, View } from 'react-native';
import { useFocusEffect } from 'expo-router';
import type { SandboxStatus } from '@orochi/protocol';
import { useSession } from '../state/session';
import { usePrefs } from '../state/prefs';
import { Text } from './Text';
import { Icon } from './Icon';
import { space, radius } from './theme';

export function SandboxPanel({ thread, revision }: { thread: string; revision: number }) {
  const { api } = useSession();
  const { colors, t } = usePrefs();
  const [expanded, setExpanded] = useState(false);
  const [retry, setRetry] = useState(0);
  const [checking, setChecking] = useState(false);
  const [result, setResult] = useState<{ info: SandboxStatus; at: number; failed: boolean } | null>(
    null,
  );
  useFocusEffect(
    useCallback(() => {
      if (!api) return;
      let left = false;
      let busy = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const read = async () => {
        if (left || busy || AppState.currentState === 'background') return;
        busy = true;
        clearTimeout(timer);
        setChecking(true);
        let delay = 30000;
        try {
          const info = await api.sandboxStatus(thread);
          if (left) return;
          setResult(info ? { info, at: Date.now(), failed: false } : null);
          if (!info) return;
          if (info.busy) delay = 5000;
        } catch {
          // Older desktops have no status command. Never let it block the board.
          if (left) return;
          setResult((old) => (old ? { ...old, failed: true } : null));
        } finally {
          busy = false;
          if (!left) setChecking(false);
        }
        timer = setTimeout(read, delay);
      };
      void read();
      const listener = AppState.addEventListener('change', (state) => {
        if (state === 'active') void read();
      });
      return () => {
        left = true;
        clearTimeout(timer);
        listener.remove();
      };
    }, [api, thread, revision, retry]),
  );
  if (!result) return null;
  const { info, failed, at } = result;
  const status = failed ? 'unreachable' : info.status;
  const rows = [
    [t('Environment'), info.tier === 'vm' ? 'VM' : t('Container')],
    ...(info.mode === 'runner' ? [[t('Agents'), t('On the computer')]] : []),
    [t('Host'), info.client === 'lima' ? 'Lima' : 'Incus'],
    ['Docker', t(info.docker ? 'Enabled' : 'Disabled')],
  ];
  if (!failed && info.vm) rows.push([t('Host VM'), t(info.vm.toLowerCase())]);
  if (status === 'running') {
    if (info.address) rows.push([t('IP address'), info.address]);
    if (info.focused.length)
      rows.push([t('Forwarded ports'), info.focused.map((p) => 'localhost:' + p).join(', ')]);
    if (info.url) rows.push([t('Gateway'), info.url]);
  }
  return (
    <View
      testID="sandbox-status"
      style={{
        backgroundColor: colors.card,
        marginHorizontal: space.lg,
        marginTop: space.md,
        borderRadius: radius.card,
        paddingHorizontal: space.md,
      }}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded }}
        onPress={() => setExpanded(!expanded)}
        style={{ flexDirection: 'row', minHeight: 52, alignItems: 'center', gap: 8 }}
      >
        <Icon name={expanded ? 'chevron-down' : 'chevron-forward'} color={colors.sub} size={16} />
        <View style={{ flex: 1 }}>
          <Text style={{ fontSize: 12, color: colors.sub }}>{t('Sandbox')}</Text>
          <Text numberOfLines={1} style={{ color: colors.text, fontWeight: '600' }}>
            {info.name}
          </Text>
        </View>
        <Text
          style={{
            color:
              status === 'running'
                ? colors.live
                : status === 'missing' || status === 'unreachable'
                  ? colors.dangerInk
                  : colors.sub,
            fontWeight: '600',
          }}
        >
          {t(status)}
          {!failed && info.busy ? ' · ' + t('Updating') : ''}
        </Text>
      </Pressable>
      {expanded ? (
        <View style={{ gap: 8, paddingTop: space.sm }}>
          {rows.map(([key, value]) => (
            <View key={key} style={{ flexDirection: 'row', gap: 10 }}>
              <Text style={{ width: '34%', fontSize: 13, color: colors.sub }}>{key}</Text>
              <Text selectable style={{ flex: 1, fontSize: 13, color: colors.text }}>
                {value}
              </Text>
            </View>
          ))}
          <Text style={{ color: colors.sub, fontSize: 12 }}>
            {t('Addresses are relative to the computer.')}
          </Text>
          <View
            style={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' }}
          >
            <Text style={{ fontSize: 12, color: colors.sub }}>
              {t('Last checked')} · {new Date(at).toLocaleTimeString()}
            </Text>
            <Pressable
              disabled={checking}
              accessibilityRole="button"
              onPress={() => setRetry((n) => n + 1)}
              style={{ minHeight: 44, justifyContent: 'center' }}
            >
              <Text style={{ color: colors.text, fontWeight: '600' }}>
                {t(checking ? 'Updating' : 'Refresh')}
              </Text>
            </Pressable>
          </View>
        </View>
      ) : null}
    </View>
  );
}
