import React, { useEffect, useRef, useState } from 'react';
import { Pressable, ScrollView, Text, useWindowDimensions, View } from 'react-native';
import { Image } from 'expo-image';
import type { AgentPage, Simulator } from '@orochi/protocol';
import { usePrefs } from '../../src/state/prefs';
import { useSession } from '../../src/state/session';
import { Empty, Header } from '../../src/ui/Screen';

type Tab = 'browser' | 'simulator';

/** An address as a person reads it: host and path, a sandbox's long host as localhost:port. */
function readableUrl(url: string): string {
  try {
    const u = new URL(url);
    if (!/^https?:$/.test(u.protocol)) return '';
    const sandbox = /^(\d+)-[0-9a-f]{8,}\.localhost$/.exec(u.hostname);
    const host = sandbox ? `localhost:${sandbox[1]}` : u.host;
    const path = u.pathname === '/' ? '' : u.pathname;
    return `${host}${path}`;
  } catch {
    return '';
  }
}

/**
 * What agents drive on the desktop, seen from the phone: the page an agent's browser is on and
 * this Mac's booted simulators. The window's Agents' browser and Simulator tabs, looking only.
 */
export default function AgentsViewer() {
  const { t, colors } = usePrefs();
  const [tab, setTab] = useState<Tab>('browser');
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t("Agents' screens")} />
      <View style={{ flexDirection: 'row', gap: 8, paddingHorizontal: 16, paddingBottom: 8 }}>
        {(['browser', 'simulator'] as Tab[]).map((name) => (
          <Pressable
            key={name}
            testID={`agents-tab-${name}`}
            onPress={() => setTab(name)}
            style={{
              paddingVertical: 6,
              paddingHorizontal: 14,
              borderRadius: 999,
              backgroundColor: tab === name ? colors.text : colors.card,
            }}
          >
            <Text style={{ color: tab === name ? colors.bg : colors.text, fontWeight: '600' }}>
              {t(name === 'browser' ? 'Browser' : 'Simulator')}
            </Text>
          </Pressable>
        ))}
      </View>
      {tab === 'browser' ? <Browser /> : <Simulators />}
    </View>
  );
}

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function Chips<T extends string>({
  items,
  chosen,
  onChoose,
}: {
  items: { key: T; label: string }[];
  chosen: T | null;
  onChoose: (key: T) => void;
}) {
  const { colors } = usePrefs();
  if (items.length < 2) return null;
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false} style={{ flexGrow: 0 }}>
      <View style={{ flexDirection: 'row', gap: 6, paddingHorizontal: 16, paddingBottom: 8 }}>
        {items.map((item) => (
          <Pressable
            key={item.key}
            onPress={() => onChoose(item.key)}
            style={{
              paddingVertical: 4,
              paddingHorizontal: 10,
              borderRadius: 8,
              borderWidth: 1,
              borderColor: item.key === chosen ? colors.text : colors.line,
            }}
          >
            <Text numberOfLines={1} style={{ color: colors.text, maxWidth: 220 }}>
              {item.label}
            </Text>
          </Pressable>
        ))}
      </View>
    </ScrollView>
  );
}

function Frame({ uri, ratio }: { uri: string | null; ratio: number }) {
  const { width } = useWindowDimensions();
  const { colors } = usePrefs();
  return (
    <View style={{ paddingHorizontal: 16 }}>
      <View
        style={{
          width: width - 32,
          height: Math.min((width - 32) / ratio, 1400),
          borderRadius: 10,
          overflow: 'hidden',
          backgroundColor: colors.card,
        }}
      >
        {uri ? (
          <Image
            source={{ uri }}
            style={{ width: '100%', height: '100%' }}
            contentFit="contain"
            transition={0}
          />
        ) : null}
      </View>
    </View>
  );
}

function Browser() {
  const { api } = useSession();
  const { t, colors } = usePrefs();
  const { width } = useWindowDimensions();
  const [pages, setPages] = useState<AgentPage[] | null>(null);
  const [off, setOff] = useState(false);
  const [chosen, setChosen] = useState<string | null>(null);
  const [frame, setFrame] = useState<{ uri: string; ratio: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const chosenRef = useRef<string | null>(null);
  chosenRef.current = chosen;

  // The list, every second and a half, as the window's tab reads it.
  useEffect(() => {
    let alive = true;
    (async () => {
      while (alive) {
        try {
          const listed = await api?.agentPages();
          if (!alive) break;
          setOff(Boolean(listed?.off));
          const agents = listed?.agents ?? [];
          setPages(agents);
          if (!agents.some((a) => a.scope === chosenRef.current)) {
            setChosen(agents[0]?.scope ?? null);
            setFrame(null);
          }
          setError(null);
        } catch (e) {
          if (alive) setError(String((e as Error)?.message ?? e));
        }
        await pause(1500);
      }
    })();
    return () => {
      alive = false;
    };
  }, [api]);

  // Frames of the chosen page: the broker answers when a newer one is drawn.
  useEffect(() => {
    if (!chosen || !api) return;
    let alive = true;
    let since: number | null = null;
    (async () => {
      while (alive) {
        try {
          const r = await api.agentFrame(
            chosen,
            since,
            Math.round(width * 2),
            Math.round(width * 3),
          );
          if (!alive) break;
          if (r?.frame?.jpeg) {
            since = r.frame.seq;
            const ratio = r.frame.width && r.frame.height ? r.frame.width / r.frame.height : 0.66;
            setFrame({ uri: `data:image/jpeg;base64,${r.frame.jpeg}`, ratio });
          }
        } catch {
          await pause(800);
        }
        await pause(150);
      }
    })();
    return () => {
      alive = false;
      api.agentUnwatch(chosen).catch(() => {});
    };
  }, [api, chosen, width]);

  if (off) return <Empty text={t('The browser is off in the desktop settings.')} />;
  if (error && !pages) return <Empty text={error} />;
  if (!pages) return <Empty text={t('Loading…')} />;
  if (!pages.length) return <Empty text={t('No agent has a page open now.')} />;
  const here = pages.find((p) => p.scope === chosen);
  const name = (p: AgentPage) => p.title || readableUrl(p.url ?? '') || p.label || p.scope;
  return (
    <ScrollView>
      <Chips
        items={pages.map((p) => ({ key: p.scope, label: name(p) }))}
        chosen={chosen}
        onChoose={(key) => {
          setFrame(null);
          setChosen(key);
        }}
      />
      {here ? (
        <View style={{ paddingHorizontal: 16, paddingBottom: 8, gap: 2 }}>
          <Text numberOfLines={1} style={{ color: colors.text, fontWeight: '700' }}>
            {name(here)}
          </Text>
          <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12 }}>
            {readableUrl(here.url ?? '')}
          </Text>
        </View>
      ) : null}
      <Frame uri={frame?.uri ?? null} ratio={frame?.ratio ?? 0.66} />
    </ScrollView>
  );
}

function Simulators() {
  const { api } = useSession();
  const { t, colors } = usePrefs();
  const [devices, setDevices] = useState<Simulator[] | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [image, setImage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    (async () => {
      while (alive) {
        try {
          const all = (await api?.simulators()) ?? [];
          if (!alive) break;
          const booted = all.filter((d) => d.state === 'Booted');
          setDevices(booted);
          setChosen((now) =>
            booted.some((d) => d.udid === now) ? now : (booted[0]?.udid ?? null),
          );
          setError(null);
        } catch (e) {
          if (alive) setError(String((e as Error)?.message ?? e));
        }
        await pause(5000);
      }
    })();
    return () => {
      alive = false;
    };
  }, [api]);

  // A screenshot as soon as the last one arrived: about one a second on a Mac.
  useEffect(() => {
    if (!chosen || !api) return;
    let alive = true;
    setImage(null);
    (async () => {
      while (alive) {
        try {
          const r = await api.simulatorFrame(chosen);
          if (alive && r?.image) setImage(r.image);
        } catch {
          await pause(1500);
        }
        await pause(300);
      }
    })();
    return () => {
      alive = false;
    };
  }, [api, chosen]);

  if (error && !devices) return <Empty text={error} />;
  if (!devices) return <Empty text={t('Loading…')} />;
  if (!devices.length) return <Empty text={t('No simulator is running on the desktop.')} />;
  const here = devices.find((d) => d.udid === chosen);
  return (
    <ScrollView>
      <Chips
        items={devices.map((d) => ({ key: d.udid, label: d.name }))}
        chosen={chosen}
        onChoose={setChosen}
      />
      {here ? (
        <Text style={{ color: colors.sub, fontSize: 12, paddingHorizontal: 16, paddingBottom: 8 }}>
          {here.name} · {here.runtime}
        </Text>
      ) : null}
      <Frame uri={image} ratio={0.46} />
    </ScrollView>
  );
}
