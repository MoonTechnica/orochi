import React from 'react';
import { FlatList, Pressable, View } from 'react-native';
import { Text } from '../../../../../src/ui/Text';
import { useRouter } from 'expo-router';
import { useConversationId } from '../../../../../src/state/conversationId';
import { usePrefs } from '../../../../../src/state/prefs';
import { useThreadData } from '../../../../../src/state/thread';
import { ErrorState } from '../../../../../src/ui/Feedback';
import { Empty, Header, useWide } from '../../../../../src/ui/Screen';
import { SkeletonRows } from '../../../../../src/ui/Skeleton';
import { useRefresh } from '../../../../../src/ui/useOverviewRefresh';

export default function Changes() {
  const id = useConversationId();
  const { colors, syntax, t } = usePrefs();
  const router = useRouter();
  const { thread, loading, error, reload } = useThreadData(id);
  const files = thread?.files ?? [];
  const refreshControl = useRefresh(reload);
  const wide = useWide();
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Changes')} subtitle={thread?.thread.title} />
      {!thread && loading ? <SkeletonRows rows={5} inset={4} /> : null}
      {!thread && !loading && error ? <ErrorState error={error} onRetry={reload} /> : null}
      <FlatList
        data={files}
        refreshControl={thread ? refreshControl : undefined}
        contentContainerStyle={wide}
        ListEmptyComponent={
          thread ? (
            <Empty
              icon="git-compare-outline"
              text={t('No files changed in this conversation yet.')}
            />
          ) : undefined
        }
        keyExtractor={(f, i) => `${f.path}-${i}`}
        renderItem={({ item }) => (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`${item.path}, +${item.added} −${item.removed}`}
            onPress={() =>
              router.push({
                pathname: '/viewer/file',
                params: { thread: id, path: item.path, patch: String(item.latest_patch) },
              })
            }
            style={{
              minHeight: 56,
              paddingHorizontal: 16,
              paddingVertical: 10,
              flexDirection: 'row',
              alignItems: 'center',
              gap: 10,
              borderBottomWidth: 1,
              borderBottomColor: colors.line,
              backgroundColor: colors.card,
            }}
          >
            <Text style={{ color: colors.text, flex: 1 }} numberOfLines={1}>
              {item.path}
            </Text>
            <Text style={{ color: syntax.addInk, fontWeight: '600' }}>+{item.added}</Text>
            <Text style={{ color: syntax.delInk, fontWeight: '600' }}>−{item.removed}</Text>
          </Pressable>
        )}
      />
    </View>
  );
}
