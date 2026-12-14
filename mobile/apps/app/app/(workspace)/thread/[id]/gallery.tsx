import React, { useMemo, useState } from 'react';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { FlatList, Pressable, View, useWindowDimensions } from 'react-native';
import { Text } from '../../../../src/ui/Text';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { Image } from 'expo-image';
import { galleryOf } from '@orochi/core';
import { sourceUrl } from '../../../../src/lib/media';
import { usePrefs } from '../../../../src/state/prefs';
import { useSession } from '../../../../src/state/session';
import { useThreadData } from '../../../../src/state/thread';
import { Icon } from '../../../../src/ui/Icon';
import { Empty, Header } from '../../../../src/ui/Screen';
import { ErrorState } from '../../../../src/ui/Feedback';
import { Skeleton, SkeletonGroup } from '../../../../src/ui/Skeleton';
import { useRefresh } from '../../../../src/ui/useOverviewRefresh';

export default function Gallery() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const { client } = useSession();
  const { colors, t } = usePrefs();
  const insets = useSafeAreaInsets();
  const router = useRouter();
  // The width it is given, not the window's: beside the list on a wide screen it is narrower.
  const window = useWindowDimensions().width;
  const [measured, setMeasured] = useState(0);
  const width = measured || window;
  const { thread, loading, error, reload } = useThreadData(id);
  const refreshControl = useRefresh(reload);
  const items = useMemo(
    () => (thread ? galleryOf(thread.items, { thread: id, cwd: thread.thread.cwd }) : []),
    [thread, id],
  );
  // Three across on a phone, more on a wide screen: a cell stays about a thumb and a half wide.
  const columns = Math.max(3, Math.floor(width / 170));
  const cell = (width - 2 * (columns - 1)) / columns;
  return (
    <View
      style={{ flex: 1, backgroundColor: colors.bg }}
      onLayout={(e) => setMeasured(e.nativeEvent.layout.width)}
    >
      <Header title={t('Gallery')} subtitle={thread?.thread.title} />
      {!thread && loading ? (
        <SkeletonGroup style={{ flexDirection: 'row', flexWrap: 'wrap', gap: 2 }}>
          <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: 2 }}>
            {Array.from({ length: columns * 3 }, (_, i) => (
              <Skeleton key={i} width={cell} height={cell} radius={0} />
            ))}
          </View>
        </SkeletonGroup>
      ) : null}
      {!thread && !loading && error ? <ErrorState error={error} onRetry={reload} /> : null}
      <FlatList
        data={items}
        key={columns}
        numColumns={columns}
        refreshControl={thread ? refreshControl : undefined}
        ListEmptyComponent={
          thread ? (
            <Empty
              icon="images-outline"
              text={t('No images, video or audio in this conversation yet.')}
            />
          ) : undefined
        }
        keyExtractor={(g) => g.id}
        columnWrapperStyle={{ gap: 2 }}
        contentContainerStyle={{ gap: 2, paddingBottom: insets.bottom + 16 }}
        renderItem={({ item }) => {
          const url = sourceUrl(client, item.source, id);
          return (
            <Pressable
              onPress={() =>
                router.push({ pathname: '/viewer/media', params: { thread: id, id: item.id } })
              }
              accessibilityRole="imagebutton"
              accessibilityLabel={item.name}
              style={{
                width: cell,
                height: cell,
                backgroundColor: colors.code,
                alignItems: 'center',
                justifyContent: 'center',
              }}
            >
              {item.kind === 'image' && url ? (
                <Image
                  source={{ uri: url }}
                  style={{ width: cell, height: cell }}
                  contentFit="cover"
                />
              ) : (
                <>
                  <Icon
                    name={item.kind === 'video' ? 'videocam' : 'musical-notes'}
                    size={32}
                    color={colors.sub}
                  />
                  <Text
                    numberOfLines={1}
                    style={{ color: colors.sub, fontSize: 11, paddingHorizontal: 4 }}
                  >
                    {item.name}
                  </Text>
                </>
              )}
            </Pressable>
          );
        }}
      />
    </View>
  );
}
