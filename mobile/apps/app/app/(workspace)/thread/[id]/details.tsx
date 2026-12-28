import React, { useState } from 'react';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { ScrollView, View } from 'react-native';
import { Text } from '../../../../src/ui/Text';
import { useLocalSearchParams, useRouter } from 'expo-router';
import {
  labelOf,
  memberState,
  personStateOf,
  STATE_LABELS,
  whoNamed,
  seatLabel,
  staffOf,
} from '@orochi/core';
import { useData } from '../../../../src/state/data';
import { usePrefs } from '../../../../src/state/prefs';
import { useSession } from '../../../../src/state/session';
import { useThreadData } from '../../../../src/state/thread';
import { DisclosureRow } from '../../../../src/ui/Disclosure';
import { DrawerItem, DrawerSection } from '../../../../src/ui/Drawer';
import { WhoFace } from '../../../../src/ui/people/WhoFace';
import { Empty, Header, useWide } from '../../../../src/ui/Screen';
import { ErrorState } from '../../../../src/ui/Feedback';
import { SkeletonCards } from '../../../../src/ui/Skeleton';
import { useRefresh } from '../../../../src/ui/useOverviewRefresh';
import { TextPrompt } from '../../../../src/ui/Sheet';

/** A conversation's details, as a chat app's channel details: what it is, who is in it, and what can be done to it. */
export default function ConversationDetails() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const { thread, members, error, loading, reload, cachedAt, access } = useThreadData(id);
  const { api } = useSession();
  const { refresh } = useData();
  const { colors, t, lang } = usePrefs();
  const insets = useSafeAreaInsets();
  const router = useRouter();
  const [renaming, setRenaming] = useState(false);
  const row = thread?.thread ?? null;
  const lead = row ? staffOf(row).find((m) => m.lead) : undefined;
  // Whoever is working or needs the person, then the rest in one line, as in the window's list.
  const [allMembers, setAllMembers] = useState(false);
  const busy = (m: (typeof members)[number]) => m.live || Boolean(m.needs) || m.state === 'asking';
  const working = members.filter(busy);
  const resting = members.filter((m) => !busy(m));
  const refreshControl = useRefresh(reload);
  const wide = useWide();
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
      {!row && loading ? <SkeletonCards cards={2} /> : null}
      {!row && !loading ? (
        error ? (
          <ErrorState error={error} onRetry={reload} />
        ) : (
          <Empty
            icon="chatbubble-outline"
            text={t('This conversation is no longer on the desktop.')}
          />
        )
      ) : null}
      {row ? (
        <ScrollView
          contentContainerStyle={{ paddingBottom: insets.bottom + 32, ...wide }}
          refreshControl={refreshControl}
        >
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
            <Text style={{ color: colors.sub, fontSize: 13 }}>
              {access === 'offline'
                ? t('Last known')
                : access === 'pending'
                  ? null
                  : t(STATE_LABELS[row.status])}
            </Text>
          </View>
          <DrawerSection title={t('Members')}>
            {lead ? (
              <DrawerItem
                label={seatLabel(row, lead.work ?? 'lead', t, true)}
                detail={[lead.agent, lead.model].filter(Boolean).join(' · ')}
                leading={<WhoFace who={whoNamed('lead', members, row)} badge />}
                onPress={() => router.back()}
              />
            ) : null}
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
              [...working, ...(resting.length < 2 || allMembers ? resting : [])].map((m) => (
                <DrawerItem
                  key={m.name}
                  label={labelOf(row.names, m.name, t, m.org_role)}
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
            {resting.length > 1 ? (
              <DisclosureRow
                testID="members-idle"
                title={
                  allMembers ? t('Show less') : t('{n} idle').replace('{n}', String(resting.length))
                }
                summary={
                  allMembers
                    ? undefined
                    : resting.map((m) => labelOf(row.names, m.name, t, m.org_role)).join(', ')
                }
                expanded={allMembers}
                onPress={() => setAllMembers(!allMembers)}
              />
            ) : null}
          </DrawerSection>
          {access === 'pending' ? null : cachedAt !== null ? (
            <Text style={{ color: colors.sub, fontSize: 13, padding: 18 }}>
              {t('Pin, rename and archive work again once this desktop answers.')}
            </Text>
          ) : (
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
          )}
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
