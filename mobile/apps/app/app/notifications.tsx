import React, { useCallback, useState } from 'react';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { Pressable, ScrollView, View } from 'react-native';
import { Text } from '../src/ui/Text';
import { useFocusEffect, useLocalSearchParams } from 'expo-router';
import { RemoteClient, type WorkNotice } from '@orochi/protocol';
import type { Machine } from '@orochi/core';
import { useOpenWorkNotice } from '../src/state/open';
import { usePrefs } from '../src/state/prefs';
import { useSession } from '../src/state/session';
import { Header } from '../src/ui/Screen';

const labels = {
  action: 'Action required',
  completed: 'Work completed',
  brain: 'Message from Orochi Brain',
} as const;

export default function Notifications() {
  const { machines, titleOf } = useSession();
  const { t, colors } = usePrefs();
  const insets = useSafeAreaInsets();
  const open = useOpenWorkNotice();
  const { host } = useLocalSearchParams<{ host?: string }>();
  const [rows, setRows] = useState<{ machine: Machine; notices: WorkNotice[] | null }[] | null>(
    null,
  );

  useFocusEffect(
    useCallback(() => {
      let live = true;
      const selected = host ? machines.filter((machine) => machine.key === host) : machines;
      void Promise.all(
        selected.map(async (machine) => ({
          machine,
          notices: machine.needsRepair
            ? null
            : await RemoteClient.for(machine.host, machine.port, machine.token, { timeoutMs: 5000 })
                .workNotices()
                .catch(() => null),
        })),
      ).then((result) => {
        if (live) setRows(result);
      });
      return () => {
        live = false;
      };
    }, [host, machines]),
  );

  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Recent notifications')} />
      <ScrollView
        contentContainerStyle={{ padding: 16, gap: 20, paddingBottom: insets.bottom + 24 }}
      >
        {!rows ? <Text style={{ color: colors.sub }}>{t('Loading…')}</Text> : null}
        {rows?.length === 0 ? (
          <Text style={{ color: colors.sub }}>{t('No notifications yet.')}</Text>
        ) : null}
        {rows?.map(({ machine, notices }) => (
          <View key={machine.key} style={{ gap: 8 }}>
            <Text style={{ color: colors.text, fontWeight: '700' }}>{titleOf(machine)}</Text>
            {!notices?.length ? (
              <Text style={{ color: colors.sub }}>
                {t(
                  notices
                    ? 'No notifications yet.'
                    : 'Could not load notifications from this desktop.',
                )}
              </Text>
            ) : (
              notices.map((notice) => (
                <Pressable
                  accessibilityRole="button"
                  key={notice.id}
                  style={{ minHeight: 44, justifyContent: 'center' }}
                  onPress={() => void open(machine.key, notice)}
                >
                  <Text
                    style={{
                      color: colors.text,
                      fontWeight: notice.read_at === null ? '700' : '400',
                    }}
                  >
                    {t(labels[notice.kind])} · {notice.title}
                  </Text>
                  <Text style={{ color: colors.sub }}>
                    {new Date(notice.created_at).toLocaleString()}
                  </Text>
                </Pressable>
              ))
            )}
          </View>
        ))}
      </ScrollView>
    </View>
  );
}
