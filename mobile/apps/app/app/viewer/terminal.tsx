import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { KeyboardAvoidingView, Platform, Pressable, ScrollView, View } from 'react-native';
import { Text } from '../../src/ui/Text';
import { useLocalSearchParams, useRouter } from 'expo-router';
import { nextTerminal } from '@orochi/core';
import { WebView as NativeWebView, type WebViewMessageEvent } from 'react-native-webview';

// The class's typings do not line up with this React's; the props are the documented ones.
const WebView = NativeWebView as unknown as React.ComponentType<Record<string, unknown>>;
type WebHandle = { injectJavaScript: (js: string) => void };
import { terminalPage } from '../../src/lib/terminalPage';
import { usePrefs } from '../../src/state/prefs';
import { useSession } from '../../src/state/session';
import { Header, HeaderButton } from '../../src/ui/Screen';
import { TabsButton } from '../../src/ui/Tabs';
import { closeTab, openTab, tabsOf, useTabScope, useTabs } from '../../src/state/tabs';
import {
  endShell,
  hasShell,
  startShell,
  tellShell,
  unwatchShell,
  useShellPhases,
  watchShell,
  type Phase,
} from '../../src/state/terminals';
import { AvoidKeyboard, useKeyboardShown } from '../../src/ui/keyboard';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

/** The keys a phone's keyboard lacks, as the bytes a terminal reads for them. */
const KEYS: { label: string; send?: string; ctrl?: true; a11y?: string }[] = [
  { label: 'esc', send: '\x1b' },
  { label: 'tab', send: '\t' },
  { label: 'ctrl', ctrl: true },
  { label: '↑', send: '\x1b[A', a11y: 'Arrow up' },
  { label: '↓', send: '\x1b[B', a11y: 'Arrow down' },
  { label: '←', send: '\x1b[D', a11y: 'Arrow left' },
  { label: '→', send: '\x1b[C', a11y: 'Arrow right' },
  { label: '|', send: '|' },
  { label: '~', send: '~' },
  { label: '/', send: '/' },
  { label: '-', send: '-' },
];

const CONNECTING: Phase = { kind: 'connecting' };

/**
 * A shell on the desktop, in this conversation's folder, as the window's terminal tab is.
 * It is a tab: leaving the screen keeps it running and coming back shows what it printed
 * meanwhile; the cross ends it. Opened with no `tab`, it starts a new one.
 */
export default function TerminalViewer() {
  const { thread, tab } = useLocalSearchParams<{ thread: string; tab?: string }>();
  const made = useRef(`term-${Date.now().toString(36)}`);
  const id = tab ?? made.current;
  return <Shell key={id} thread={thread} id={id} />;
}

function Shell({ thread, id }: { thread: string; id: string }) {
  const router = useRouter();
  const scope = useTabScope(thread);
  const mine = useTabs(scope).find((t) => t.id === id);
  useEffect(() => {
    if (scope && !tabsOf(scope).some((t) => t.id === id))
      openTab(scope, { id, kind: 'terminal', title: '', n: nextTerminal(tabsOf(scope)) });
  }, [scope, id]);
  const { t, colors } = usePrefs();
  const insets = useSafeAreaInsets();
  const keyboard = useKeyboardShown();
  const { client } = useSession();
  const web = useRef<WebHandle>(null);
  const size = useRef({ cols: 80, rows: 24 });
  const pending = useRef<string[]>([]);
  const flushing = useRef<ReturnType<typeof setTimeout> | null>(null);
  const phase = useShellPhases()[id] ?? CONNECTING;
  const [ctrl, setCtrl] = useState(false);
  const [font, setFont] = useState(12);
  const [attempt, setAttempt] = useState(0);

  const html = useMemo(
    () =>
      terminalPage(
        { bg: colors.bg, fg: colors.text, cursor: colors.text, selection: colors.raised },
        font,
      ),
    // The font changes in place (setFont); a new page only for a new attempt.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [colors.bg, colors.text, colors.raised, attempt],
  );

  const run = useCallback((js: string) => web.current?.injectJavaScript(`${js};true;`), []);
  const send = useCallback((data: string) => tellShell(id, { type: 'input', data }), [id]);

  // Output comes in bursts; one injection per frame keeps a long listing quick.
  const feed = useCallback(
    (b64: string) => {
      pending.current.push(b64);
      if (flushing.current) return;
      flushing.current = setTimeout(() => {
        flushing.current = null;
        const chunks = pending.current.splice(0);
        run(chunks.map((c) => `window.feed(${JSON.stringify(c)})`).join(';'));
      }, 16);
    },
    [run],
  );

  // The page is ready (again): the shell is started if this tab has none, and whatever it has
  // printed so far is drawn before what comes next.
  const attach = useCallback(() => {
    if (!client || !scope) return;
    const { cols, rows } = size.current;
    if (!hasShell(id)) startShell(id, scope.machine, client.terminalUrl(thread, cols, rows));
    else tellShell(id, { type: 'resize', cols, rows });
    for (const chunk of watchShell(id, feed)) feed(chunk);
  }, [client, thread, id, feed, scope]);

  useEffect(
    () => () => {
      unwatchShell(id, feed);
      if (flushing.current) clearTimeout(flushing.current);
    },
    [id, feed],
  );
  const live = phase.kind === 'open';
  useEffect(() => {
    if (live) run('window.focusTerm()');
  }, [live, run]);

  const onMessage = (event: WebViewMessageEvent) => {
    let said: { type: string; data?: string; cols?: number; rows?: number; on?: boolean };
    try {
      said = JSON.parse(event.nativeEvent.data);
    } catch {
      return;
    }
    if (said.type === 'ready') {
      size.current = { cols: said.cols ?? 80, rows: said.rows ?? 24 };
      attach();
    } else if (said.type === 'size' && said.cols && said.rows) {
      size.current = { cols: said.cols, rows: said.rows };
      tellShell(id, { type: 'resize', ...size.current });
    } else if (said.type === 'input' && said.data) {
      send(said.data);
    } else if (said.type === 'ctrl') {
      setCtrl(Boolean(said.on));
    }
  };

  const again = () => {
    endShell(id);
    setCtrl(false);
    setAttempt((n) => n + 1);
  };

  const close = () => {
    endShell(id);
    if (scope) closeTab(scope, id);
    if (router.canGoBack()) router.back();
  };

  const zoom = (by: number) => {
    const next = Math.max(8, Math.min(20, font + by));
    setFont(next);
    run(`window.setFont(${next})`);
  };

  const status =
    phase.kind === 'connecting'
      ? t('Connecting…')
      : phase.kind === 'failed'
        ? t('The terminal could not be opened.')
        : phase.kind === 'ended'
          ? t('The shell has ended.')
          : null;

  return (
    <AvoidKeyboard style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={`${t('Terminal')} ${mine?.n ?? ''}`.trim()}
        subtitle={t('A shell on the desktop, in this conversation’s folder')}
        right={
          <>
            <HeaderButton icon="close" label={t('Close the tab')} onPress={close} />
            <TabsButton thread={thread} current={id} />
          </>
        }
      />
      <View style={{ flex: 1 }}>
        <WebView
          key={attempt}
          ref={web}
          testID="terminal-view"
          originWhitelist={['about:blank']}
          source={{ html }}
          onMessage={onMessage}
          javaScriptEnabled
          keyboardDisplayRequiresUserAction={false}
          hideKeyboardAccessoryView
          scrollEnabled={false}
          bounces={false}
          setSupportMultipleWindows={false}
          style={{ flex: 1, backgroundColor: colors.bg }}
        />
        {status ? (
          <View
            style={{
              position: 'absolute',
              left: 12,
              right: 12,
              bottom: 12,
              padding: 12,
              gap: 8,
              borderRadius: 12,
              borderWidth: 1,
              borderColor: colors.line,
              backgroundColor: colors.card,
            }}
          >
            <Text style={{ color: colors.text, fontSize: 15, fontWeight: '600' }}>{status}</Text>
            {phase.kind === 'failed' ? (
              <Text style={{ color: colors.sub, fontSize: 13 }}>
                {t(
                  'Check that the desktop app is up to date and that terminals are on in its Settings → Mobile.',
                )}
              </Text>
            ) : null}
            {phase.kind !== 'connecting' ? (
              <Pressable
                testID="terminal-again"
                accessibilityRole="button"
                onPress={again}
                style={({ pressed }) => ({
                  alignSelf: 'flex-start',
                  minHeight: 44,
                  justifyContent: 'center',
                  paddingVertical: 8,
                  paddingHorizontal: 14,
                  borderRadius: 8,
                  backgroundColor: pressed ? colors.raised : colors.primary,
                })}
              >
                <Text style={{ color: colors.onPrimary, fontWeight: '600' }}>
                  {t('Open a new shell')}
                </Text>
              </Pressable>
            ) : null}
          </View>
        ) : null}
      </View>
      <View
        style={{
          borderTopWidth: 1,
          borderTopColor: colors.line,
          backgroundColor: colors.card,
          paddingBottom: keyboard ? 0 : insets.bottom,
        }}
      >
        <ScrollView
          horizontal
          keyboardShouldPersistTaps="always"
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={{ gap: 6, paddingHorizontal: 8, paddingVertical: 6 }}
        >
          {KEYS.map((key) => {
            const active = key.ctrl && ctrl;
            return (
              <Pressable
                hitSlop={{ top: 4, bottom: 4 }}
                key={key.label}
                accessibilityRole="button"
                accessibilityLabel={key.a11y ? t(key.a11y) : key.label}
                accessibilityState={key.ctrl ? { selected: ctrl } : undefined}
                onPress={() => {
                  if (key.ctrl) {
                    const next = !ctrl;
                    setCtrl(next);
                    run(`window.setCtrl(${next})`);
                  } else if (key.send) {
                    send(key.send);
                    run('window.focusTerm()');
                  }
                }}
                style={({ pressed }) => ({
                  minWidth: 44,
                  height: 36,
                  paddingHorizontal: 10,
                  borderRadius: 8,
                  alignItems: 'center',
                  justifyContent: 'center',
                  backgroundColor: active ? colors.primary : pressed ? colors.raised : colors.bg,
                  borderWidth: 1,
                  borderColor: active ? colors.primary : colors.line,
                })}
              >
                <Text
                  style={{
                    color: active ? colors.onPrimary : colors.text,
                    fontSize: 14,
                    fontFamily: Platform.OS === 'ios' ? 'Menlo' : 'monospace',
                  }}
                >
                  {key.label}
                </Text>
              </Pressable>
            );
          })}
          <View style={{ width: 1, backgroundColor: colors.line, marginHorizontal: 2 }} />
          {[
            { label: 'A−', by: -1, a11y: 'Smaller text' },
            { label: 'A+', by: 1, a11y: 'Larger text' },
          ].map((z) => (
            <Pressable
              hitSlop={{ top: 4, bottom: 4 }}
              key={z.label}
              accessibilityRole="button"
              accessibilityLabel={t(z.a11y)}
              onPress={() => zoom(z.by)}
              style={({ pressed }) => ({
                minWidth: 44,
                height: 36,
                borderRadius: 8,
                alignItems: 'center',
                justifyContent: 'center',
                backgroundColor: pressed ? colors.raised : colors.bg,
                borderWidth: 1,
                borderColor: colors.line,
              })}
            >
              <Text style={{ color: colors.text, fontSize: 14 }}>{z.label}</Text>
            </Pressable>
          ))}
        </ScrollView>
      </View>
    </AvoidKeyboard>
  );
}
