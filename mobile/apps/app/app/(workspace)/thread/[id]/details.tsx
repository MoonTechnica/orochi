import React, { useState } from 'react';
import { ScrollView, Text, View } from 'react-native';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { memberState, personStateOf, STATE_LABELS, whoNamed } from '@orochi/core';
import { useData } from '../../../../src/state/data';
import { usePrefs } from '../../../../src/state/prefs';
import { useSession } from '../../../../src/state/session';
import { useThreadData } from '../../../../src/state/thread';
import { DrawerItem, DrawerSection } from '../../../../src/ui/Drawer';
import { WhoFace } from '../../../../src/ui/people/WhoFace';
import { Empty, Header } from '../../../../src/ui/Screen';
import { TextPrompt } from '../../../../src/ui/Sheet';

/** A conversation's details, as a chat app's channel details: what it is, who is in it, and what can be done to it. */
export default function ConversationDetails() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const { thread, members, error, loading, reload } = useThreadData(id);
  const { api } = useSession();
  const { refresh } = useData();
  const { colors, t, lang } = usePrefs();
  const router = useRouter();
  const [renaming, setRenaming] = useState(false);
  const row = thread?.thread ?? null;
  const done = async (work: Promise<unknown> | undefined) => {
    try {
      await work;
    } catch {
      /* the next refresh shows what is true */
    }
    await Promise.all([refresh(), reload()]);
  };
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Conversation details')} />
      {!row && !loading ? <Empty text={error ?? t('Nothing here.')} /> : null}
      {row ? (
        <ScrollView contentContainerStyle={{ paddingBottom: 32 }}>
          <View style={{ padding: 18, gap: 4 }}>
            <Text
              testID="details-title"
              style={{ color: colors.text, fontSize: 20, fontWeight: '800' }}
            >
              {row.title || t('New conversation')}
            </Text>
            <Text style={{ color: colors.sub, fontSize: 13 }}>{row.project}</Text>
            {row.branch ? (
              <Text style={{ color: colors.sub, fontSize: 13 }}>⎇ {row.branch}</Text>
            ) : null}
            <Text style={{ color: colors.sub, fontSize: 13 }}>{t(STATE_LABELS[row.status])}</Text>
          </View>
          <DrawerSection title={t('Members')}>
            {members.length === 0 ? (
              <Text
                style={{
                  color: colors.sub,
                  fontSize: 14,
                  paddingHorizontal: 18,
                  paddingVertical: 10,
                }}
              >
                {t('No members yet.')}
              </Text>
            ) : (
              members.map((m) => (
                <DrawerItem
                  key={m.name}
                  label={m.display_name || m.name}
                  detail={memberState(m, lang).label}
                  leading={
                    <WhoFace who={whoNamed(m.name, members, row)} state={personStateOf(m)} badge />
                  }
                  onPress={() =>
                    router.push({
                      pathname: '/thread/[id]/member/[name]',
                      params: { id, name: m.name },
                    })
                  }
                />
              ))
            )}
          </DrawerSection>
          <DrawerSection title={t('Manage')}>
            <DrawerItem
              label={row.pinned ? t('Unpin') : t('Pin')}
              onPress={() => done(api?.pinThread(row.id, !row.pinned))}
            />
            <DrawerItem label={t('Rename')} onPress={() => setRenaming(true)} />
            <DrawerItem
              label={row.archived ? t('Unarchive') : t('Archive')}
              onPress={() => done(api?.archiveThread(row.id, !row.archived))}
            />
          </DrawerSection>
        </ScrollView>
      ) : null}
      <TextPrompt
        visible={renaming}
        title={t('Rename')}
        initial={row?.title ?? ''}
        confirm={t('Save')}
        onClose={() => setRenaming(false)}
        onSubmit={(text) => text && row && done(api?.renameThread(row.id, text))}
      />
    </View>
  );
}
