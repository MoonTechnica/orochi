import React from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { Text } from './Text';
import { Image } from 'expo-image';
import { useRouter } from 'expo-router';
import type { AgentPage, Simulator } from '@orochi/protocol';
import {
  pageName,
  readableUrl,
  useBrowserFrame,
  useClosePage,
  usePages,
  useSimulatorFrame,
  useSimulators,
} from '../lib/live';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';

const CARD_W = 132;
const CARD_H = 92;

/**
 * A card for each page this conversation's agents have open and each simulator they drive, as a
 * picture sent in the conversation is a thumbnail: it shows what is there, and a tap opens it
 * on its own. Nothing is shown while there is nothing.
 */
export function LiveScreens({ thread }: { thread: string }) {
  const closePage = useClosePage(thread);
  const { pages } = usePages(thread, 3000);
  const simulators = useSimulators(thread, 5000);
  if (!pages?.length && !simulators?.length) return null;
  return (
    <ScrollView
      horizontal
      showsHorizontalScrollIndicator={false}
      style={{ flexGrow: 0 }}
      contentContainerStyle={{ gap: 8, paddingHorizontal: 12, paddingVertical: 6 }}
    >
      {(pages ?? []).map((page) => (
        <PageCard
          onClose={() => void closePage(page.scope)}
          key={page.scope}
          thread={thread}
          page={page}
        />
      ))}
      {(simulators ?? []).map((device) => (
        <SimulatorCard key={device.udid} thread={thread} device={device} />
      ))}
    </ScrollView>
  );
}

function Card({
  icon,
  title,
  subtitle,
  uri,
  onPress,
  testID,
  onClose,
}: {
  icon: React.ComponentProps<typeof Icon>['name'];
  title: string;
  subtitle: string;
  uri: string | null;
  onPress: () => void;
  testID: string;
  onClose?: () => void;
}) {
  const { colors, t } = usePrefs();
  return (
    <View>
      <Pressable
        testID={testID}
        onPress={onPress}
        accessibilityRole="button"
        accessibilityLabel={title}
        style={{
          width: CARD_W,
          borderRadius: 10,
          borderWidth: 1,
          borderColor: colors.line,
          backgroundColor: colors.card,
          overflow: 'hidden',
        }}
      >
        <View style={{ width: CARD_W, height: CARD_H, backgroundColor: colors.bg }}>
          {uri ? (
            <Image
              source={{ uri }}
              style={{ width: '100%', height: '100%' }}
              contentFit="cover"
              contentPosition="top"
              transition={0}
            />
          ) : null}
        </View>
        <View style={{ flexDirection: 'row', alignItems: 'center', gap: 4, padding: 6 }}>
          <Icon name={icon} size={12} color={colors.sub} />
          <View style={{ flex: 1 }}>
            <Text numberOfLines={1} style={{ color: colors.text, fontSize: 12, fontWeight: '600' }}>
              {title}
            </Text>
            {subtitle ? (
              <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 10 }}>
                {subtitle}
              </Text>
            ) : null}
          </View>
        </View>
      </Pressable>
      {onClose ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={t('Close {name}').replace('{name}', title)}
          onPress={onClose}
          hitSlop={6}
          style={{
            position: 'absolute',
            right: 4,
            top: 4,
            backgroundColor: colors.card,
            borderRadius: 15,
            padding: 6,
          }}
        >
          <Icon name="close" size={18} color={colors.text} />
        </Pressable>
      ) : null}
    </View>
  );
}

function PageCard({
  thread,
  page,
  onClose,
}: {
  thread: string;
  page: AgentPage;
  onClose: () => void;
}) {
  const router = useRouter();
  const frame = useBrowserFrame(page.scope, 390, 640, 1500);
  return (
    <Card
      testID={`live-page-${page.scope}`}
      onClose={onClose}
      icon="globe-outline"
      title={pageName(page)}
      subtitle={readableUrl(page.url)}
      uri={frame?.uri ?? null}
      onPress={() =>
        router.push({ pathname: '/viewer/browser', params: { thread, agent: page.scope } })
      }
    />
  );
}

function SimulatorCard({ thread, device }: { thread: string; device: Simulator }) {
  const router = useRouter();
  const image = useSimulatorFrame(device.udid, 3000);
  return (
    <Card
      testID={`live-sim-${device.udid}`}
      icon={device.platform === 'android' ? 'logo-android' : 'phone-portrait-outline'}
      title={device.name}
      subtitle={device.runtime ?? ''}
      uri={image}
      onPress={() =>
        router.push({ pathname: '/viewer/simulator', params: { thread, device: device.udid } })
      }
    />
  );
}
