import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { KeyboardAvoidingView, Platform, Pressable, ScrollView, View } from 'react-native';
import { Text } from '../../src/ui/Text';
import { useLocalSearchParams } from 'expo-router';
import { WebView as NativeWebView, type WebViewMessageEvent } from 'react-native-webview';

// The class's typings do not line up with this React's; the props are the documented ones.
const WebView = NativeWebView as unknown as React.ComponentType<Record<string, unknown>>;
type WebHandle = { injectJavaScript: (js: string) => void };
import { bytesToBase64, terminalPage } from '../../src/lib/terminalPage';
import { usePrefs } from '../../src/state/prefs';
import { useSession } from '../../src/state/session';
import { Header } from '../../src/ui/Screen';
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

type Phase =
  | { kind: 'connecting' }
  | { kind: 'open' }
  | { kind: 'ended'; code: number | null }
  | { kind: 'failed' };

/**
 * A shell on the desktop, in this conversation's folder, as the window's terminal tab is.
 * Leaving the screen ends it, as closing the tab does.
 */
export default function TerminalViewer() {
  const { thread } = useLocalSearchParams<{ thread: string }>();
  const { t, colors } = usePrefs();
  const insets = useSafeAreaInsets();
  const keyboard = useKeyboardShown();
  const { client } = useSession();
  const web = useRef<WebHandle>(null);
  const socket = useRef<WebSocket | null>(null);
  const size = useRef({ cols: 80, rows: 24 });
  const pending = useRef<string[]>([]);
  const flushing = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: 'connecting' });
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
  const send = useCallback((data: string) => {
    const s = socket.current;
    if (s && s.readyState === 1) s.send(JSON.stringify({ type: 'input', data }));
  }, []);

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

  const connect = useCallback(() => {
    if (!client || !thread) return;
    const { cols, rows } = size.current;
    const s = new WebSocket(client.terminalUrl(thread, cols, rows));
    s.binaryType = 'arraybuffer';
    let opened = false;
    s.onopen = () => {
      opened = true;
      setPhase({ kind: 'open' });
      run('window.focusTerm()');
    };
    s.onmessage = (event) => {
      if (typeof event.data === 'string') {
        try {
          const said = JSON.parse(event.data);
          if (said.type === 'exit') setPhase({ kind: 'ended', code: said.code ?? null });
        } catch {
          /* not ours */
        }
      } else {
        feed(bytesToBase64(event.data as ArrayBuffer));
      }
    };
    s.onclose = () => {
      socket.current = null;
      setPhase((p) =>
        p.kind === 'ended' ? p : opened ? { kind: 'ended', code: null } : { kind: 'failed' },
      );
    };
    socket.current = s;
  }, [client, thread, feed, run]);

  useEffect(
    () => () => {
      socket.current?.close();
      socket.current = null;
      if (flushing.current) clearTimeout(flushing.current);
    },
    [],
  );

  const onMessage = (event: WebViewMessageEvent) => {
    let said: { type: string; data?: string; cols?: number; rows?: number; on?: boolean };
    try {
      said = JSON.parse(event.nativeEvent.data);
    } catch {
      return;
    }
    if (said.type === 'ready') {
      size.current = { cols: said.cols ?? 80, rows: said.rows ?? 24 };
      connect();
    } else if (said.type === 'size' && said.cols && said.rows) {
      size.current = { cols: said.cols, rows: said.rows };
      const s = socket.current;
      if (s && s.readyState === 1) s.send(JSON.stringify({ type: 'resize', ...size.current }));
    } else if (said.type === 'input' && said.data) {
      send(said.data);
    } else if (said.type === 'ctrl') {
      setCtrl(Boolean(said.on));
    }
  };

  const again = () => {
    socket.current?.close();
    socket.current = null;
    setCtrl(false);
    setPhase({ kind: 'connecting' });
    setAttempt((n) => n + 1);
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
        title={t('Terminal')}
        subtitle={t('A shell on the desktop, in this conversation’s folder')}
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
