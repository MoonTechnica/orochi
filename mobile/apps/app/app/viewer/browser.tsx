import React, { useEffect, useState } from 'react';
import { Pressable, ScrollView, useWindowDimensions, View } from 'react-native';
import { Text } from '../../src/ui/Text';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { pageName, readableUrl, useBrowserFrame, usePages } from '../../src/lib/live';
import { usePrefs } from '../../src/state/prefs';
import { BrowserTabs } from '../../src/ui/BrowserTabs';
import { SafeEdges } from '../../src/ui/keyboard';
import { Empty, Header } from '../../src/ui/Screen';
import { ZoomableImage } from '../../src/ui/Zoomable';
import { TabsButton } from '../../src/ui/Tabs';

/** One agent's page, on its own: the window's browser tab, to look at. Pinch to zoom. */
export default function BrowserViewer() {
  const { thread, agent } = useLocalSearchParams<{ thread: string; agent?: string }>();
  const { t, colors } = usePrefs();
  const router = useRouter();
  const { width, height } = useWindowDimensions();
  const { pages, off } = usePages(thread);
  const [chosen, setChosen] = useState<string | null>(agent ?? null);
  // Another page chosen from the tabs arrives as this screen's own address changing.
  useEffect(() => {
    if (agent) setChosen(agent);
  }, [agent]);
  useEffect(() => {
    if (pages && !pages.some((p) => p.scope === chosen)) setChosen(pages[0]?.scope ?? null);
  }, [pages, chosen]);
  const frame = useBrowserFrame(chosen, Math.round(width * 2), Math.round(height * 2));
  const here = pages?.find((p) => p.scope === chosen);
  const body = off ? (
    <Empty text={t('The browser is off in the desktop settings.')} />
  ) : !pages ? (
    <Empty text={t('Loading…')} />
  ) : !pages.length ? (
    <View style={{ flex: 1 }}>
      <Empty text={t('No agent in this conversation has a page open now.')} />
      <Pressable
        accessibilityRole="button"
        onPress={() => router.replace({ pathname: '/viewer/web', params: { thread } })}
        style={{
          alignSelf: 'center',
          marginBottom: 40,
          minHeight: 44,
          justifyContent: 'center',
          paddingVertical: 10,
          paddingHorizontal: 18,
          borderRadius: 10,
          backgroundColor: colors.primary,
        }}
      >
        <Text style={{ color: colors.onPrimary, fontWeight: '700' }}>{t('Open a browser')}</Text>
      </Pressable>
    </View>
  ) : (
    <View style={{ flex: 1 }}>
      <View style={{ flex: 1 }}>
        {frame ? (
          <ZoomableImage
            url={frame.uri}
            width={width}
            height={Math.min(width / frame.ratio, height - 180)}
          />
        ) : null}
      </View>
    </View>
  );
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={here ? pageName(here) : t('Browser')}
        subtitle={here ? `${t('view only')} · ${readableUrl(here.url) ?? ''}` : undefined}
        right={<TabsButton thread={thread} current={`page:${chosen ?? ''}`} />}
      />
      <BrowserTabs
        thread={thread}
        current={chosen}
        onMine={() => router.replace({ pathname: '/viewer/web', params: { thread } })}
        onAgent={setChosen}
      />
      <SafeEdges>{body}</SafeEdges>
    </View>
  );
}
