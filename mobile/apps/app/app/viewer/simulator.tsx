import React, { useEffect, useState } from 'react';
import { Pressable, ScrollView, useWindowDimensions, View } from 'react-native';
import { Text } from '../../src/ui/Text';
import { useLocalSearchParams } from 'expo-router';
import { useSimulatorFrame, useSimulators } from '../../src/lib/live';
import { usePrefs } from '../../src/state/prefs';
import { SafeEdges } from '../../src/ui/keyboard';
import { Empty, Header } from '../../src/ui/Screen';
import { ZoomableImage } from '../../src/ui/Zoomable';
import { TabsButton } from '../../src/ui/Tabs';

/** One simulator, on its own: the window's Simulator tab, to look at. Pinch to zoom. */
export default function SimulatorViewer() {
  const { thread, device } = useLocalSearchParams<{ thread: string; device?: string }>();
  const { t, colors } = usePrefs();
  const { width, height } = useWindowDimensions();
  const devices = useSimulators(thread);
  const [chosen, setChosen] = useState<string | null>(device ?? null);
  // Another device chosen from the tabs arrives as this screen's own address changing.
  useEffect(() => {
    if (device) setChosen(device);
  }, [device]);
  useEffect(() => {
    if (devices && !devices.some((d) => d.udid === chosen)) setChosen(devices[0]?.udid ?? null);
  }, [devices, chosen]);
  const image = useSimulatorFrame(chosen);
  const here = devices?.find((d) => d.udid === chosen);
  const body = !devices ? (
    <Empty text={t('Loading…')} />
  ) : !devices.length ? (
    <Empty
      text={t('No agent in this conversation is driving a simulator or an Android emulator now.')}
    />
  ) : (
    <View style={{ flex: 1 }}>
      {devices.length > 1 ? (
        <ScrollView horizontal showsHorizontalScrollIndicator={false} style={{ flexGrow: 0 }}>
          <View style={{ flexDirection: 'row', gap: 6, paddingHorizontal: 12, paddingBottom: 8 }}>
            {devices.map((d) => (
              <Pressable
                accessibilityRole="button"
                hitSlop={{ top: 10, bottom: 10 }}
                key={d.udid}
                onPress={() => setChosen(d.udid)}
                style={{
                  paddingVertical: 4,
                  paddingHorizontal: 10,
                  borderRadius: 8,
                  borderWidth: 1,
                  borderColor: d.udid === chosen ? colors.text : colors.line,
                }}
              >
                <Text style={{ color: colors.text }}>{d.name}</Text>
              </Pressable>
            ))}
          </View>
        </ScrollView>
      ) : null}
      <View style={{ flex: 1 }}>
        {image ? <ZoomableImage url={image} width={width} height={height - 180} /> : null}
      </View>
    </View>
  );
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={here?.name ?? t('Simulator')}
        right={<TabsButton thread={thread} current={`simulator:${chosen ?? ''}`} />}
        subtitle={
          here?.platform === 'android'
            ? `${t('Android emulator')} · ${here.runtime ?? ''}`
            : here?.runtime
        }
      />
      <SafeEdges>{body}</SafeEdges>
    </View>
  );
}
