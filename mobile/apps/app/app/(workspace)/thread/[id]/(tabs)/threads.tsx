import React, { useMemo } from 'react';
import { FlatList, View } from 'react-native';
import { useRouter } from 'expo-router';
import { useConversationId } from '../../../../../src/state/conversationId';
import { orderThreads, summarizeThreads } from '@orochi/core';
import { useNow } from '../../../../../src/state/now';
import { usePrefs } from '../../../../../src/state/prefs';
import { useThreadData } from '../../../../../src/state/thread';
import { useThreadSeen } from '../../../../../src/state/threadSeen';
import { PeopleProvider } from '../../../../../src/ui/people/People';
import { Empty, Header, useWide } from '../../../../../src/ui/Screen';
import { ErrorState } from '../../../../../src/ui/Feedback';
import { SkeletonRows } from '../../../../../src/ui/Skeleton';
import { useRefresh } from '../../../../../src/ui/useOverviewRefresh';
import { ThreadCard } from '../../../../../src/ui/Threads';

/** Slack's Threads view for one conversation: every member thread, what needs you and what is unread first. */
export default function Threads() {
  const id = useConversationId();
  const data = useThreadData(id);
  const { colors, t, lang } = usePrefs();
  const router = useRouter();
  const now = useNow();
  const { seen } = useThreadSeen(id);
  const { thread, said, members } = data;
  const refreshControl = useRefresh(data.reload);
  const wide = useWide();
  const rows = useMemo(
    () => (thread ? orderThreads(summarizeThreads({ thread, said, members }, lang), seen) : []),
    [thread, said, members, lang, seen],
  );
  return (
    <PeopleProvider thread={thread?.thread} members={members}>
      <View style={{ flex: 1, backgroundColor: colors.bg }}>
        <Header title={t('Threads')} subtitle={thread?.thread.title || t('New conversation')} />
        {!thread && data.loading ? <SkeletonRows rows={4} inset={4} /> : null}
        {!thread && !data.loading && data.error ? (
          <ErrorState error={data.error} onRetry={data.reload} />
        ) : null}
        <FlatList
          data={rows}
          refreshControl={thread ? refreshControl : undefined}
          ListEmptyComponent={
            thread ? (
              <Empty
                icon="chatbubble-ellipses-outline"
                text={t('No threads yet. Each helper the lead starts gets one.')}
              />
            ) : undefined
          }
          keyExtractor={(s) => s.name}
          renderItem={({ item }) => (
            <ThreadCard
              s={item}
              seenAt={seen[item.name.toLowerCase()]}
              now={now}
              onPress={() =>
                router.push({
                  pathname: '/thread/[id]/member/[name]',
                  params: { id, name: item.name },
                })
              }
            />
          )}
          contentContainerStyle={{ paddingVertical: 6, ...wide }}
        />
      </View>
    </PeopleProvider>
  );
}
