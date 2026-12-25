import React, { useEffect, useState } from 'react';
import { Pressable, View } from 'react-native';
import { Text } from '../../src/ui/Text';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { usePages } from '../../src/lib/live';
import { usePrefs } from '../../src/state/prefs';
import { BrowserTabs } from '../../src/ui/BrowserTabs';
import { SafeEdges } from '../../src/ui/keyboard';
import { Empty, Header } from '../../src/ui/Screen';
import { WebPage } from '../../src/ui/WebPage';
import { TabsButton } from '../../src/ui/Tabs';

/** One agent's page, on its own: which the person and the agent both use. */
export default function BrowserViewer() {
  const { thread, agent } = useLocalSearchParams<{ thread: string; agent?: string }>();
  const { t, colors } = usePrefs();
  const router = useRouter();
  const { pages, off } = usePages(thread);
  const [chosen, setChosen] = useState<string | null>(agent ?? null);
  // Another page chosen from the tabs arrives as this screen's own address changing.
  useEffect(() => {
    if (agent) setChosen(agent);
  }, [agent]);
  useEffect(() => {
    if (pages && !pages.some((p) => p.scope === chosen)) setChosen(pages[0]?.scope ?? null);
  }, [pages, chosen]);
  if (chosen && pages?.some((p) => p.scope === chosen)) {
    return <WebPage key={chosen} thread={thread} agent={chosen} />;
  }
  const body = off ? (
    <Empty text={t('The browser is off in the desktop settings.')} />
  ) : !pages ? (
    <Empty text={t('Loading…')} />
  ) : (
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
  );
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={t('Browser')}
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
