import { useClosePage } from '../lib/live';
import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Image,
  PanResponder,
  Platform,
  Pressable,
  View,
  type LayoutChangeEvent,
} from 'react-native';
import { Text, TextInput } from './Text';
import { useVisibleScreen } from '../state/visible';
import { retainSnapshot, hasPage, BROWSER_TAB, addressOf, pagePoint } from '@orochi/core';
import type { AgentFrame, OwnTabTool } from '@orochi/protocol';
import { readableUrl } from '../lib/live';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { Icon, type IconName } from './Icon';
import { BrowserTabs, useBrowserTabs } from './BrowserTabs';
import { AvoidKeyboard, KeepKeyboard, SafeEdges } from './keyboard';
import { Empty, Header, HeaderButton } from './Screen';
import { paper } from './theme';
import { TabsButton } from './Tabs';
import { closeTab, openTab, useTabScope } from '../state/tabs';

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** The keys a phone's keyboard cannot send into a page, as the window sends them. */
const KEYS: { key: string; vk: number; icon: IconName; label: string }[] = [
  { key: 'Backspace', vk: 8, icon: 'backspace-outline', label: 'Delete' },
  { key: 'Tab', vk: 9, icon: 'arrow-forward-outline', label: 'Tab' },
  { key: 'Enter', vk: 13, icon: 'return-down-back-outline', label: 'Enter' },
];

/**
 * A browser on the desktop, used from the phone: an address bar, back, forward and reload, a tap
 * that clicks, a drag that scrolls, and typing. Without `agent` it is the person's own tab for
 * this conversation (not one of the window's), kept on the desktop when the screen is left; the
 * cross closes it. With one it is the page that agent has open, which both of them use.
 */
export function WebPage({
  thread,
  agent = null,
  tab = BROWSER_TAB,
  asked,
}: {
  thread: string;
  agent?: string | null;
  tab?: string;
  asked?: string;
}) {
  const { t, colors } = usePrefs();
  const { api } = useSession();
  const [box, setBox] = useState<{ width: number; height: number } | null>(null);
  const [state, setState] = useState<AgentFrame | null>(null);
  const [frame, setFrame] = useState<{ uri: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [address, setAddress] = useState(asked ?? '');
  const [editing, setEditing] = useState(false);
  const [typed, setTyped] = useState('');
  const [answer, setAnswer] = useState('');
  // The page's size in CSS pixels, as asked of the desktop: what a touch is placed within.
  const page = useRef<{ width: number; height: number } | null>(null);
  const since = useRef<number | null>(null);
  const asks = useRef({ width: 390, height: 700 });
  if (box) asks.current = { width: Math.round(box.width), height: Math.round(box.height) };

  const call = useCallback(
    async (tool: OwnTabTool | 'view_handoff_done', args: Record<string, unknown> = {}) => {
      if (!api) return null;
      try {
        const r: AgentFrame & { left?: boolean } = agent
          ? await api.agentAct(thread, agent, tool, args)
          : await api.browser(thread, tool as OwnTabTool, args, undefined, tab);
        setError(null);
        return r;
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        return null;
      }
    },
    [api, thread, agent, tab],
  );

  // Input is sent one event at a time, in order: a press must not overtake its release.
  const tail = useRef<Promise<unknown>>(Promise.resolve());
  const input = useCallback(
    (args: Record<string, unknown>) => {
      tail.current = tail.current.then(() => call('view_input', args));
    },
    [call],
  );
  const key = useCallback(
    (name: string, vk: number) => {
      input({ type: 'key', kind: 'rawKeyDown', key: name, code: name, vk, modifiers: 0, text: '' });
      input({ type: 'key', kind: 'keyUp', key: name, code: name, vk, modifiers: 0 });
    },
    [input],
  );

  // The page takes the size of the pane it is drawn in, then the address asked for, if any.
  const closing = useRef(false);
  const unused = useRef(false);
  // A new address field never visited is disposable. An unavailable desktop
  // or an in-flight navigation is not evidence that a saved page is empty.
  useEffect(
    () => () => {
      if (!agent && !closing.current && unused.current) {
        void api?.browser(thread, 'view_close', {}, undefined, tab).catch(() => {});
      }
    },
    [api, agent, thread, tab],
  );
  const opened = useRef(false);
  useEffect(() => {
    if (!box || !api) return;
    let alive = true;
    (async () => {
      const width = Math.round(box.width);
      const height = Math.round(box.height);
      if (agent) {
        // An agent's page is given its size with each frame asked for.
        page.current = { width, height };
        since.current = null;
        opened.current = true;
        return;
      }
      const r = await call('view_resize', { width, height, ratio: 2 });
      if (!alive) return;
      if (r?.off) {
        setState({ off: true });
        return;
      }
      page.current = { width, height };
      since.current = null;
      if (!opened.current) {
        opened.current = true;
        const first = asked ? addressOf(asked) : null;
        if (first) await call('view_open', { url: first });
      }
    })();
    return () => {
      alive = false;
    };
  }, [box, api, call, asked, agent]);

  const visible = useVisibleScreen();
  // Frames, one after the other, while the screen is open; leaving stops the picture, not the page.
  useEffect(() => {
    if (!visible || !api || !box) return;
    let alive = true;
    (async () => {
      while (alive) {
        if (closing.current) {
          await pause(100);
          continue;
        }
        const size = page.current;
        if (!size) {
          await pause(200);
          continue;
        }
        try {
          const r: AgentFrame = agent
            ? await api.agentFrame(
                agent,
                since.current,
                asks.current.width,
                asks.current.height,
                true,
              )
            : await api.browser(
                thread,
                'view_frame',
                {
                  since: since.current,
                  width: size.width * 2,
                  height: size.height * 2,
                },
                undefined,
                tab,
              );
          if (!alive) break;
          if (closing.current) continue;
          if (r.url !== undefined && !r.loading) unused.current = !hasPage(r.url);
          setError(null);
          if (r.off) {
            setState({ off: true });
            break;
          }
          // A desktop that does not say the page's size draws it one pixel to one.
          const drawn = r.page ?? r.frame;
          if (agent && drawn?.width && drawn.height) {
            page.current = { width: drawn.width, height: drawn.height };
          }
          if (r.frame?.jpeg) {
            since.current = r.frame.seq;
            setFrame({ uri: `data:image/jpeg;base64,${r.frame.jpeg}` });
          }
          // Keep JPEG data only in the image, not in the toolbar's state.
          const { frame: _, ...controls } = r;
          setState((old) => retainSnapshot(old, controls));
        } catch (e) {
          if (alive) setError(e instanceof Error ? e.message : String(e));
          await pause(1500);
        }
        await pause(80);
      }
    })();
    return () => {
      alive = false;
      if ((closing.current || unused.current) && !agent) return;
      (agent
        ? api.agentUnwatch(agent)
        : api.browser(thread, 'view_unwatch', {}, undefined, tab)
      ).catch(() => {});
    };
  }, [api, box, thread, agent, tab, visible]);

  useEffect(() => {
    if (!editing && state?.url) setAddress(state.url === 'about:blank' ? '' : state.url);
  }, [state?.url, editing]);

  const go = () => {
    const url = addressOf(address);
    setEditing(false);
    if (!url) return;
    unused.current = false;
    setAddress(url);
    call(opened.current ? 'view_navigate' : 'view_open', { url });
    opened.current = true;
  };

  // A tap clicks where it lands; a drag scrolls the page under the finger, as a phone's does.
  const touch = useRef({ x: 0, y: 0, dx: 0, dy: 0, sent: 0, at: 0 });
  const boxRef = useRef(box);
  boxRef.current = box;
  const responder = useMemo(
    () =>
      PanResponder.create({
        onStartShouldSetPanResponder: () => true,
        onMoveShouldSetPanResponder: () => true,
        onPanResponderGrant: (event) => {
          const { locationX, locationY } = event.nativeEvent;
          touch.current = { x: locationX, y: locationY, dx: 0, dy: 0, sent: 0, at: 0 };
        },
        onPanResponderMove: (_event, g) => {
          const now = Date.now();
          const at = touch.current;
          at.dx = g.dx;
          at.dy = g.dy;
          if (now - at.at < 50 || !boxRef.current || !page.current) return;
          const point = pagePoint(at.x, at.y, boxRef.current, page.current);
          const delta = at.sent - g.dy;
          if (!point || Math.abs(delta) < 2) return;
          at.at = now;
          at.sent = g.dy;
          input({
            type: 'mouse',
            kind: 'mouseWheel',
            ...point,
            button: 'none',
            buttons: 0,
            modifiers: 0,
            deltaX: 0,
            deltaY: delta,
          });
        },
        onPanResponderRelease: () => {
          const at = touch.current;
          if (Math.hypot(at.dx, at.dy) > 8 || !boxRef.current || !page.current) return;
          const point = pagePoint(at.x, at.y, boxRef.current, page.current);
          if (!point) return;
          const base = { type: 'mouse', ...point, button: 'left', modifiers: 0 };
          input({ ...base, kind: 'mouseMoved', button: 'none', buttons: 0 });
          input({ ...base, kind: 'mousePressed', clickCount: 1, buttons: 1 });
          input({ ...base, kind: 'mouseReleased', clickCount: 1, buttons: 0 });
        },
      }),
    [input],
  );

  const send = () => {
    if (!typed) return;
    input({ type: 'text', text: typed });
    setTyped('');
  };

  // The page is a tab of the conversation for as long as it is open on the desktop.
  const scope = useTabScope(thread);
  const off = Boolean(state?.off);
  const title = state?.title ?? '';
  const where = state?.url === 'about:blank' ? '' : readableUrl(state?.url);
  useEffect(() => {
    if (!scope || agent || closing.current) return;
    if (off || (state?.url !== undefined && !hasPage(state.url))) closeTab(scope, tab);
    else if (hasPage(state?.url))
      openTab(scope, { id: tab, kind: 'browser', title, detail: where });
  }, [scope, off, title, where, agent, tab, state?.url]);

  const closePage = useClosePage(thread);
  const strip = useBrowserTabs(thread, tab, agent, async () => {
    closing.current = true;
    const ok = agent ? await closePage(agent) : off || Boolean(await call('view_close')) || !where;
    closing.current = ok;
    if (ok && scope && !agent) closeTab(scope, tab);
    return ok;
  });

  const bar = (icon: IconName, label: string, onPress: () => void, disabled = false) => (
    <Pressable
      hitSlop={4}
      onPress={onPress}
      disabled={disabled}
      accessibilityRole="button"
      accessibilityLabel={label}
      style={{
        width: 36,
        height: 36,
        alignItems: 'center',
        justifyContent: 'center',
        opacity: disabled ? 0.35 : 1,
      }}
    >
      <Icon name={icon} size={20} color={colors.text} />
    </Pressable>
  );

  const dialog = state?.dialog ?? null;
  const field = {
    flex: 1,
    height: 36,
    paddingHorizontal: 10,
    borderRadius: 10,
    backgroundColor: colors.raised,
    color: colors.text,
  } as const;

  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={state?.title || t('Browser')}
        subtitle={where}
        right={
          <>
            <HeaderButton
              icon="close"
              label={t('Close the tab')}
              onPress={() => void strip.close(strip.current)}
            />
            <TabsButton thread={thread} current={agent ? `page:${agent}` : tab} />
          </>
        }
      />
      {state?.off ? (
        <Empty text={t('The browser is off in the desktop settings.')} />
      ) : (
        <AvoidKeyboard style={{ flex: 1 }}>
          <SafeEdges style={{ backgroundColor: colors.card }}>
            <BrowserTabs {...strip} />
            <KeepKeyboard
              style={{
                flexDirection: 'row',
                alignItems: 'center',
                gap: 2,
                paddingHorizontal: 6,
                paddingVertical: 6,
                borderBottomWidth: 1,
                borderBottomColor: colors.line,
                backgroundColor: colors.card,
              }}
            >
              {bar('chevron-back', t('Back'), () => call('view_back'), state ? !state.back : true)}
              {bar(
                'chevron-forward',
                t('Forward'),
                () => call('view_forward'),
                state ? !state.forward : true,
              )}
              <TextInput
                value={address}
                onChangeText={setAddress}
                onFocus={() => setEditing(true)}
                onBlur={() => setEditing(false)}
                onSubmitEditing={go}
                selectTextOnFocus
                autoCapitalize="none"
                autoCorrect={false}
                keyboardType="web-search"
                returnKeyType="go"
                placeholder={t('Search or type a web address')}
                placeholderTextColor={colors.sub}
                accessibilityLabel={t('Address')}
                style={field}
              />
              {state?.loading ? (
                <View style={{ width: 36, alignItems: 'center' }}>
                  <ActivityIndicator size="small" color={colors.sub} />
                </View>
              ) : (
                bar('refresh', t('Reload'), () => call('view_reload'))
              )}
            </KeepKeyboard>
            {error ? (
              <Text style={{ color: colors.dangerInk, padding: 10 }} numberOfLines={3}>
                {!agent && /unknown command/i.test(error)
                  ? t('Update Orochi on the desktop to open multiple browser tabs.')
                  : error}
              </Text>
            ) : null}
            {state?.handoff ? (
              <KeepKeyboard
                style={{
                  flexDirection: 'row',
                  alignItems: 'center',
                  gap: 12,
                  padding: 12,
                  backgroundColor: colors.card,
                  borderBottomWidth: 1,
                  borderBottomColor: colors.line,
                }}
              >
                <Text style={{ flex: 1, color: colors.text }}>{state.handoff}</Text>
                <Pressable
                  accessibilityRole="button"
                  hitSlop={12}
                  onPress={async () => {
                    const r = await call('view_handoff_done');
                    if (r?.left) {
                      setError(t('Kept. The agent has already ended its turn: tell it to go on.'));
                    }
                  }}
                >
                  <Text style={{ color: colors.primary, fontWeight: '700' }}>{t('Done')}</Text>
                </Pressable>
              </KeepKeyboard>
            ) : null}
            {dialog ? (
              <KeepKeyboard
                style={{
                  padding: 12,
                  gap: 8,
                  backgroundColor: colors.card,
                  borderBottomWidth: 1,
                  borderBottomColor: colors.line,
                }}
              >
                <Text style={{ color: colors.text }}>{dialog.message}</Text>
                {dialog.type === 'prompt' ? (
                  <TextInput value={answer} onChangeText={setAnswer} style={field} />
                ) : null}
                <View style={{ flexDirection: 'row', gap: 16, justifyContent: 'flex-end' }}>
                  {dialog.type !== 'alert' ? (
                    <Pressable
                      accessibilityRole="button"
                      hitSlop={12}
                      onPress={() => call('view_dialog', { accept: false, text: '' })}
                    >
                      <Text style={{ color: colors.sub, fontWeight: '600' }}>{t('Cancel')}</Text>
                    </Pressable>
                  ) : null}
                  <Pressable
                    accessibilityRole="button"
                    hitSlop={12}
                    onPress={() => {
                      call('view_dialog', { accept: true, text: answer });
                      setAnswer('');
                    }}
                  >
                    <Text style={{ color: colors.primary, fontWeight: '700' }}>{t('OK')}</Text>
                  </Pressable>
                </View>
              </KeepKeyboard>
            ) : null}
            <View
              style={{ flex: 1, backgroundColor: paper }}
              onLayout={(event: LayoutChangeEvent) => {
                const { width, height } = event.nativeEvent.layout;
                setBox((was) =>
                  was && Math.abs(was.width - width) < 1 && Math.abs(was.height - height) < 1
                    ? was
                    : { width, height },
                );
              }}
              {...responder.panHandlers}
            >
              {frame ? (
                <Image
                  source={{ uri: frame.uri }}
                  resizeMode="contain"
                  fadeDuration={0}
                  style={{ width: '100%', height: '100%' }}
                  accessibilityLabel={state?.title || t('Browser')}
                />
              ) : (
                <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center' }}>
                  <ActivityIndicator color={colors.sub} />
                </View>
              )}
              {state?.acting ? (
                <View
                  pointerEvents="none"
                  accessibilityRole="alert"
                  style={{
                    position: 'absolute',
                    bottom: 12,
                    alignSelf: 'center',
                    paddingVertical: 8,
                    paddingHorizontal: 16,
                    borderRadius: 999,
                    borderWidth: 1,
                    borderColor: colors.line,
                    backgroundColor: colors.card,
                  }}
                >
                  <Text style={{ color: colors.text }}>{t('The AI is using this page')}</Text>
                </View>
              ) : null}
            </View>
            <KeepKeyboard
              style={{
                flexDirection: 'row',
                alignItems: 'center',
                gap: 2,
                padding: 6,
                borderTopWidth: 1,
                borderTopColor: colors.line,
                backgroundColor: colors.card,
              }}
            >
              <TextInput
                value={typed}
                onChangeText={setTyped}
                onSubmitEditing={send}
                blurOnSubmit={false}
                returnKeyType="send"
                autoCapitalize="none"
                placeholder={t('Type into the page')}
                placeholderTextColor={colors.sub}
                accessibilityLabel={t('Type into the page')}
                style={field}
              />
              {KEYS.map((k) => (
                <React.Fragment key={k.key}>
                  {bar(k.icon, t(k.label), () => key(k.key, k.vk))}
                </React.Fragment>
              ))}
            </KeepKeyboard>
          </SafeEdges>
        </AvoidKeyboard>
      )}
    </View>
  );
}
