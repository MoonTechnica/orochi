import React, { useEffect, useRef, useState } from 'react';
import { KeyboardAvoidingView, Platform, Pressable, ScrollView, View } from 'react-native';
import { Image } from 'expo-image';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { adjacentTab } from '@orochi/core';
import type { Simulator, SimulatorInput } from '@orochi/protocol';
import { useSimulatorFrame, useSimulators } from '../../src/lib/live';
import { usePrefs } from '../../src/state/prefs';
import { useSession } from '../../src/state/session';
import { SafeEdges } from '../../src/ui/keyboard';
import { Empty, Header, HeaderButton } from '../../src/ui/Screen';
import { ZoomableImage } from '../../src/ui/Zoomable';
import { TabsButton } from '../../src/ui/Tabs';
import { ToolTabStrip } from '../../src/ui/BrowserTabs';
import { Text, TextInput } from '../../src/ui/Text';

export default function SimulatorViewer() {
  const { thread, device } = useLocalSearchParams<{ thread: string; device?: string }>();
  return <Viewer key={JSON.stringify([thread, device])} thread={thread} initial={device} />;
}

function Viewer({ thread, initial }: { thread: string; initial?: string }) {
  const router = useRouter();
  const { t, colors } = usePrefs();
  const { devices, open, hide } = useSimulators(thread);
  const [chosen, choose] = useState(initial);
  const last = useRef<string[]>([]);
  const left = useRef(false);
  const ids = open.map((d) => d.udid);
  const here = open.find((d) => d.udid === chosen);
  // The drawer, this strip and the desktop can each remove the selected device.
  useEffect(() => {
    if (!devices || left.current) return;
    if (chosen && !here) {
      const next = adjacentTab(last.current, chosen);
      if (open.length) choose(open.find((d) => d.udid === next)?.udid ?? open[0]?.udid);
      else {
        left.current = true;
        if (router.canGoBack()) router.back();
        else router.replace({ pathname: '/thread/[id]', params: { id: thread } });
      }
    }
    last.current = ids;
  }, [devices, chosen, here, thread, router]);
  const show = (id: string) => {
    hide(id, false);
    choose(id);
  };
  const tabs = open.map((d) => ({ id: d.udid, label: d.name }));
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={here?.name ?? t('Simulator')}
        subtitle={here?.runtime}
        right={
          <TabsButton
            thread={thread}
            current={chosen ? 'simulator:' + chosen : 'simulator-picker'}
            simulatorCount={open.length}
          />
        }
      />
      <ToolTabStrip
        tabs={tabs}
        current={chosen ?? ''}
        icon="phone-portrait-outline"
        show={show}
        close={(id) => hide(id, true)}
        create={() => choose(undefined)}
      />
      <SafeEdges>
        {!devices ? (
          <Empty text={t('Loading…')} />
        ) : here ? (
          <Device key={here.udid} device={here} thread={thread} />
        ) : !devices.length ? (
          <Empty
            text={t(
              'No agent in this conversation is driving a simulator or an Android emulator now.',
            )}
          />
        ) : (
          <ScrollView>
            {devices.map((d) => (
              <Pressable
                key={d.udid}
                accessibilityRole="button"
                onPress={() => show(d.udid)}
                style={{ padding: 18, borderBottomWidth: 1, borderColor: colors.line }}
              >
                <Text style={{ color: colors.text, fontSize: 17 }}>{d.name}</Text>
                <Text style={{ color: colors.sub }}>
                  {[d.runtime, t(d.interactive ? 'Interactive' : 'view only')]
                    .filter(Boolean)
                    .join(' · ')}
                </Text>
              </Pressable>
            ))}
          </ScrollView>
        )}
      </SafeEdges>
    </View>
  );
}

function Device({ thread, device }: { thread: string; device: Simulator }) {
  const { api } = useSession();
  const { t, colors } = usePrefs();
  const id = device.udid;
  const image = useSimulatorFrame(id);
  const [zoom, setZoom] = useState(false);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [ratio, setRatio] = useState(0);
  const [draft, setDraft] = useState('');
  const [error, setError] = useState('');
  const copy = /[^ -~]/.test(draft);
  const [busy, setBusy] = useState(false);
  const queue = useRef(Promise.resolve());
  const taken = useRef(false);
  const control = device.interactive && !zoom;
  useEffect(
    () => () => {
      if (taken.current)
        void queue.current
          .then(() => api?.simulatorInput(thread, id, { kind: 'release' }))
          .catch(() => {});
      taken.current = false;
    },
    [api, thread, id, control],
  );
  const send = (input: SimulatorInput) => {
    if (!api || !control) return;
    taken.current = true;
    setError('');
    setBusy(true);
    const work = queue.current
      .then(async () => {
        await api.simulatorInput(thread, id, input);
        if (input.kind === 'copy') setError(t('Long press the field and choose Paste.'));
        if (input.kind === 'text' || input.kind === 'copy')
          setDraft((s) => (s === input.text ? '' : s));
      })
      .catch((e) => setError(String(e)))
      .finally(() => {
        if (queue.current === work) setBusy(false);
      });
    queue.current = work;
  };
  const submit = () => {
    if (!draft || busy) return;
    if (copy && device.platform === 'android')
      return setError(t('Use the emulator keyboard for this text.'));
    send({ kind: copy ? 'copy' : 'text', text: draft });
  };
  const start = useRef<{ at: number; x: number; y: number } | null>(null);
  const width = ratio ? Math.min(size.width, size.height * ratio) : size.width;
  const height = ratio ? width / ratio : size.height;
  const clamp = (v: number) => Math.min(1, Math.max(0, v));
  return (
    <KeyboardAvoidingView
      behavior={Platform.OS === 'ios' ? 'padding' : undefined}
      style={{ flex: 1 }}
    >
      <View
        style={{ flex: 1, alignItems: 'center', justifyContent: 'center' }}
        onLayout={(e) => setSize(e.nativeEvent.layout)}
      >
        {!image ? (
          <Empty text={t('Waiting for the screen…')} />
        ) : !control ? (
          <ZoomableImage url={image} {...size} />
        ) : (
          <View
            style={{ width, height }}
            testID="simulator-touch"
            onStartShouldSetResponder={() => !!ratio}
            onResponderGrant={({ nativeEvent: e }) => {
              start.current = { x: e.locationX, y: e.locationY, at: Date.now() };
            }}
            onResponderTerminate={() => {
              start.current = null;
            }}
            onResponderRelease={({ nativeEvent: e }) => {
              const p = start.current;
              start.current = null;
              if (!p || !width || !height) return;
              const from: [number, number] = [clamp(p.x / width), clamp(p.y / height)];
              const tap = Math.hypot(e.locationX - p.x, e.locationY - p.y) < 6;
              const ms = Date.now() - p.at;
              send({
                kind: 'gesture',
                from,
                to: tap ? from : [clamp(e.locationX / width), clamp(e.locationY / height)],
                ms: tap && ms < 400 ? 80 : Math.min(2000, Math.max(80, ms)),
              });
            }}
          >
            <Image
              pointerEvents="none"
              style={{ width, height }}
              source={{ uri: image }}
              contentFit="contain"
              onLoad={({ source }) => {
                if (source.height) setRatio(source.width / source.height);
              }}
            />
          </View>
        )}
      </View>
      {error ? <Text style={{ color: colors.text, padding: 8 }}>{error}</Text> : null}
      {device.interactive ? (
        <View style={{ flexDirection: 'row', alignItems: 'center', padding: 6, gap: 4 }}>
          <HeaderButton
            icon={zoom ? 'hand-left-outline' : 'search-outline'}
            label={t(zoom ? 'Control device' : 'Zoom mode')}
            onPress={() => setZoom(!zoom)}
          />
          {control ? (
            <>
              <HeaderButton
                icon="home-outline"
                label={t('Home')}
                onPress={() => send({ kind: 'home' })}
              />
              <TextInput
                value={draft}
                onChangeText={setDraft}
                placeholder={t('Type on device')}
                placeholderTextColor={colors.sub}
                style={{
                  flex: 1,
                  color: colors.text,
                  backgroundColor: colors.raised,
                  padding: 10,
                  borderRadius: 14,
                }}
                onSubmitEditing={() => {
                  if (!copy) submit();
                }}
              />
              <Pressable
                disabled={busy || !draft}
                accessibilityRole="button"
                onPress={submit}
                style={{ padding: 10 }}
              >
                <Text style={{ color: busy || !draft ? colors.sub : colors.text }}>
                  {t(copy && device.platform !== 'android' ? 'Copy to device' : 'Send')}
                </Text>
              </Pressable>
            </>
          ) : (
            <Text style={{ color: colors.sub }}>{t('Zoom mode')}</Text>
          )}
        </View>
      ) : (
        <Text style={{ color: colors.sub, padding: 12 }}>
          {t('View only. Check the desktop version and simulator setup.')}
        </Text>
      )}
    </KeyboardAvoidingView>
  );
}
