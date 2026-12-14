import React, { useCallback, useEffect, useState } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { Text } from '../../../src/ui/Text';
import { useLocalSearchParams } from 'expo-router';
import type { ResidentRow } from '@orochi/protocol';
import { useData } from '../../../src/state/data';
import { usePrefs } from '../../../src/state/prefs';
import { useSession } from '../../../src/state/session';
import { BRAIN, BrainPortrait, isBrain } from '../../../src/ui/BrainPortrait';
import { ConversationView } from '../../../src/ui/Conversation';
import { Empty, Header } from '../../../src/ui/Screen';
import { radius } from '../../../src/ui/theme';

/** Which resident each desktop last showed, while the app runs. */
const chosen = new Map<string, string>();

/**
 * The assistant: a resident's conversation, which is the phone's own conversation screen — its
 * channel, its members and their threads (`ui/Conversation.tsx`). What it proposes waits there
 * as a card, and a push about it opens here. This file only finds the resident, and makes the
 * first one.
 */
export default function Assistant() {
  const {
    thread: asked,
    notice,
    target,
  } = useLocalSearchParams<{
    thread?: string;
    notice?: string;
    target?: string;
  }>();
  const { api, active } = useSession();
  const { refresh } = useData();
  const { t, colors } = usePrefs();
  const [residents, setResidents] = useState<ResidentRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const machine = active?.key ?? '';

  const load = useCallback(async () => {
    if (!api) return;
    try {
      setResidents((await api.residents()) ?? []);
      setError(null);
    } catch (e) {
      setError(String((e as Error)?.message ?? e));
      setResidents((r) => r ?? []);
    }
  }, [api]);
  useEffect(() => {
    setResidents(null);
    load();
  }, [load]);

  useEffect(() => {
    if (asked) chosen.set(machine, asked);
  }, [asked, machine]);

  const id =
    asked ||
    (residents?.some((r) => r.thread_id === chosen.get(machine)) ? chosen.get(machine) : null) ||
    residents?.find((r) => isBrain(r.name))?.thread_id ||
    residents?.[0]?.thread_id ||
    null;

  if (!api || residents === null) {
    return (
      <View style={{ flex: 1, backgroundColor: colors.bg }}>
        <Header title={BRAIN} back={false} safeArea={false} />
        {!api ? <Empty text={t('Pair a desktop to talk to Orochi Brain.')} /> : null}
      </View>
    );
  }
  if (!id)
    return (
      <Start
        error={error}
        onMade={async (thread) => {
          chosen.set(machine, thread);
          await Promise.all([load(), refresh()]);
        }}
      />
    );
  return (
    <ConversationView
      key={id}
      id={id}
      work={notice && target ? { id: Number(notice), target, kind: 'brain' } : undefined}
      switchable={{
        residents,
        onSwitch: (thread) => {
          chosen.set(machine, thread);
          load();
        },
      }}
    />
  );
}

/**
 * No resident yet on this desktop: it is turned on, and that is all. What it does is decided by
 * the work, through the team it brings in, so nothing is asked up front, not even a name.
 * Turned on, its conversation opens and its lead greets the person.
 */
function Start({
  error,
  onMade,
}: {
  error: string | null;
  onMade: (thread: string) => Promise<void>;
}) {
  const { api } = useSession();
  const { colors, lang, t } = usePrefs();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(error);
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={BRAIN} back={false} safeArea={false} />
      <ScrollView
        contentContainerStyle={{ padding: 20, gap: 12 }}
        keyboardShouldPersistTaps="handled"
      >
        <View style={{ alignSelf: 'center', marginVertical: 12 }}>
          <BrainPortrait size={128} />
        </View>
        <Text style={{ color: colors.sub, fontSize: 15, lineHeight: 22 }}>
          {t('Ask Orochi Brain to check progress, direct a team, or start work in any project.')}
        </Text>
        {message ? (
          <Text accessibilityRole="alert" style={{ color: colors.dangerInk }}>
            {message}
          </Text>
        ) : null}
        <Pressable
          testID="assistant-make"
          accessibilityRole="button"
          disabled={busy}
          onPress={async () => {
            setBusy(true);
            try {
              const made = await api!.residentAdd('assistant', '', lang);
              await api!.ensureHost(made.thread);
              await onMade(made.thread);
            } catch (e) {
              setMessage(String((e as Error)?.message ?? e));
            } finally {
              setBusy(false);
            }
          }}
          style={{
            minHeight: 52,
            borderRadius: radius.pill,
            backgroundColor: colors.primary,
            alignItems: 'center',
            justifyContent: 'center',
            opacity: busy ? 0.5 : 1,
          }}
        >
          <Text style={{ color: colors.onPrimary, fontWeight: '700', fontSize: 16 }}>
            {t('Activate Orochi Brain')}
          </Text>
        </Pressable>
      </ScrollView>
    </View>
  );
}
