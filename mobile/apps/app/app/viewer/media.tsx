import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Alert, Platform, Pressable, ScrollView, View, useWindowDimensions } from 'react-native';
import { Text } from '../../src/ui/Text';
import { Image } from 'expo-image';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { galleryOf, mediaTab, mimeOf, viewKindOf } from '@orochi/core';
import { saveMedia, shareMedia, sourceUrl } from '../../src/lib/media';
import { usePrefs } from '../../src/state/prefs';
import { useSession } from '../../src/state/session';
import { useThreadData } from '../../src/state/thread';
import { Icon } from '../../src/ui/Icon';
import { AudioRow, VideoPlayerView } from '../../src/ui/Players';
import { ZoomableImage } from '../../src/ui/Zoomable';
import { stage } from '../../src/ui/theme';
import { closeTab, openTab, tabsOf, useTabScope } from '../../src/state/tabs';

/**
 * One page of the viewer. The conversation is read again at every change while agents work,
 * and the viewer is drawn again with it: a page whose own picture is the same is left alone,
 * so nothing that happens in the chat behind it touches the picture being looked at.
 */
const Page = React.memo(function Page({
  id,
  kind,
  name,
  url,
  small,
  whole,
  inSight,
  failed,
  width,
  height,
  unavailable,
  onZoomChange,
  onTap,
  onFail,
}: {
  id: string;
  kind: string;
  name: string;
  url: string | null;
  small: string | null;
  whole: string | null;
  inSight: boolean;
  failed: boolean;
  width: number;
  height: number;
  unavailable: string;
  onZoomChange: (zoomed: boolean) => void;
  onTap: () => void;
  onFail: (id: string) => void;
}) {
  const image = kind === 'image' && url && small && whole;
  return (
    <View style={{ width, height, alignItems: 'center', justifyContent: 'center' }}>
      {image && failed ? (
        <Text style={{ color: stage.sub }}>
          {name} · {unavailable}
        </Text>
      ) : null}
      {image && !failed && inSight ? (
        <ZoomableImage
          url={whole}
          small={small}
          width={width}
          height={height}
          onZoomChange={onZoomChange}
          onTap={onTap}
          onError={() => onFail(id)}
        />
      ) : null}
      {image && !failed && !inSight ? (
        <Image source={{ uri: small }} style={{ width, height }} contentFit="contain" />
      ) : null}
      {url && kind === 'video' ? <VideoPlayerView url={url} active={inSight} /> : null}
      {url && kind === 'audio' ? <AudioRow url={url} name={name} /> : null}
    </View>
  );
});

/** Full-screen media: swipe through the conversation's media, pinch to zoom, save or share. */
export default function MediaViewer() {
  const { thread: id, id: start } = useLocalSearchParams<{ thread: string; id: string }>();
  const { client } = useSession();
  const { t } = usePrefs();
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { width, height } = useWindowDimensions();
  const { thread } = useThreadData(id);
  const items = useMemo(() => {
    const all = thread ? galleryOf(thread.items, { thread: id, cwd: thread.thread.cwd }) : [];
    if (!start?.startsWith('file:') || all.some((g) => g.id === start)) return all;
    // One a reply named as a path: shown under it, and in nothing the gallery reads.
    const path = start.slice(5);
    const kind = viewKindOf(path);
    if (kind !== 'image' && kind !== 'video' && kind !== 'audio') return all;
    const name = path.split('/').pop() ?? path;
    const source = { type: 'file' as const, path, line: null };
    return [...all, { id: start, kind, name, mime: mimeOf(path), bytes: null, source, at: 0 }];
  }, [thread, id, start]);
  const initial = Math.max(
    0,
    items.findIndex((g) => g.id === start),
  );
  // The picture being looked at, by what it is: the conversation goes on changing under the
  // viewer, and a place in the list is another picture once something arrives before it.
  const [at, setAt] = useState<string | null>(null);
  const [failed, setFailed] = useState<ReadonlySet<string>>(new Set());
  const [zoomed, setZoomed] = useState(false);
  const [chrome, setChrome] = useState(true);
  const [note, setNote] = useState<string | null>(null);
  const list = useRef<React.ComponentRef<typeof ScrollView>>(null);
  const placed = useRef(false);
  const held = at ? items.findIndex((g) => g.id === at) : -1;
  const current = held >= 0 ? held : initial;
  const item = items[current];
  const shownAt = useRef(current);
  useEffect(() => {
    if (shownAt.current === current || !items.length) return;
    shownAt.current = current;
    list.current?.scrollTo({ x: width * current, y: 0, animated: false });
  }, [current, items.length, width]);
  const url = item ? sourceUrl(client, item.source, id) : null;

  // What is being looked at is a tab of the conversation. Swiping on moves that one tab along
  // with it, so a walk through the gallery does not leave a tab for every picture passed.
  const scope = useTabScope(id);
  const passing = useRef<string | null>(null);
  const shown = item ? { id: item.id, name: item.name, kind: item.kind } : null;
  const shownKey = shown ? `${shown.id}\n${shown.name}\n${shown.kind}` : null;
  useEffect(() => {
    if (!scope || !shown) return;
    const tab = mediaTab(shown.id);
    if (passing.current && passing.current !== tab) closeTab(scope, passing.current);
    passing.current = tabsOf(scope).some((t) => t.id === tab) ? null : tab;
    openTab(scope, {
      id: tab,
      kind: 'media',
      title: shown.name,
      media: shown.id,
      shows: shown.kind,
    });
    // `shownKey` is `shown` by value.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scope, shownKey]);

  const tap = useCallback(() => setChrome((c) => !c), []);
  const fail = useCallback((which: string) => setFailed((had) => new Set(had).add(which)), []);

  const say = (message: string) => {
    setNote(message);
    setTimeout(() => setNote(null), 2500);
  };
  const save = async () => {
    if (!url || !item) return;
    try {
      const r = await saveMedia(url, item.name);
      say(
        r === 'saved'
          ? t('Saved to your library')
          : r === 'denied'
            ? t('Photo permission is needed to save.')
            : t('Could not save'),
      );
    } catch {
      say(t('Could not save'));
    }
  };
  const share = async () => {
    if (!url || !item) return;
    try {
      await shareMedia(url, item.name);
    } catch {
      if (Platform.OS !== 'web') Alert.alert(t('Could not save'));
    }
  };

  const button = (
    icon: React.ComponentProps<typeof Icon>['name'],
    label: string,
    onPress: () => void,
  ) => (
    <Pressable
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={label}
      style={{ width: 48, height: 48, alignItems: 'center', justifyContent: 'center' }}
    >
      <Icon name={icon} size={26} color={stage.ink} />
    </Pressable>
  );

  return (
    <View style={{ flex: 1, backgroundColor: stage.bg }}>
      {items.length > 0 ? (
        // A plain scroller with a page a picture, and only the one in sight and its two
        // neighbours drawn: a virtualized list opened in the middle of three hundred pictures
        // drew none of them on a phone (2026-12-27), and all of them at once went blank before.
        <ScrollView
          ref={list}
          horizontal
          pagingEnabled
          scrollEnabled={!zoomed}
          contentOffset={{ x: width * initial, y: 0 }}
          showsHorizontalScrollIndicator={false}
          onContentSizeChange={() => {
            if (placed.current) return;
            placed.current = true;
            list.current?.scrollTo({ x: width * shownAt.current, y: 0, animated: false });
          }}
          onMomentumScrollEnd={(e) => {
            const i = Math.round(e.nativeEvent.contentOffset.x / width);
            shownAt.current = i;
            setAt(items[i]?.id ?? null);
          }}
        >
          {items.map((g, i) => {
            if (Math.abs(i - current) > 1) return <View key={g.id} style={{ width, height }} />;
            const u = sourceUrl(client, g.source, id);
            return (
              <Page
                key={g.id}
                id={g.id}
                kind={g.kind}
                name={g.name}
                url={u}
                small={u ? (client?.tileUrl(u) ?? u) : null}
                whole={u ? (client?.viewUrl(u) ?? u) : null}
                inSight={i === current}
                failed={failed.has(g.id)}
                width={width}
                height={height}
                unavailable={t('Preview unavailable')}
                onZoomChange={setZoomed}
                onTap={tap}
                onFail={fail}
              />
            );
          })}
        </ScrollView>
      ) : null}
      {chrome ? (
        <>
          <View
            style={{
              position: 'absolute',
              top: 0,
              left: 0,
              right: 0,
              paddingTop: insets.top,
              backgroundColor: stage.bar,
              flexDirection: 'row',
              alignItems: 'center',
            }}
          >
            {button('close', t('Close'), () =>
              router.canGoBack() ? router.back() : router.replace('/'),
            )}
            <View style={{ flex: 1 }}>
              <Text numberOfLines={1} style={{ color: stage.ink, fontWeight: '600' }}>
                {item?.name}
              </Text>
              <Text style={{ color: stage.sub, fontSize: 12 }}>
                {items.length ? `${current + 1}/${items.length}` : ''}
                {item?.mime ? ` · ${item.mime}` : ''}
              </Text>
            </View>
            {button('download-outline', t('Save'), save)}
            {button('share-outline', t('Share'), share)}
          </View>
          {note ? (
            <View
              style={{
                position: 'absolute',
                bottom: insets.bottom + 24,
                alignSelf: 'center',
                backgroundColor: stage.note,
                paddingHorizontal: 16,
                paddingVertical: 10,
                borderRadius: 10,
              }}
            >
              <Text style={{ color: stage.ink }}>{note}</Text>
            </View>
          ) : null}
        </>
      ) : null}
    </View>
  );
}
