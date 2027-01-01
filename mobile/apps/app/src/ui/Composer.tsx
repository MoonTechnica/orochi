import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  AppState,
  Image,
  Platform,
  Pressable,
  ScrollView,
  View,
} from 'react-native';
import { Text, TextInput } from './Text';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  addOutgoing,
  applyMention,
  explainError,
  isDesktopLogin,
  mentionQuery,
  MAX_OUTGOING_FILES,
  type Candidate,
  type Outgoing,
} from '@orochi/core';
import {
  clipboardHasPicture,
  pastePicture,
  pickFiles,
  pickPhotos,
  takePhoto,
  watchClipboard,
} from '../lib/attach';
import { useDictation } from '../lib/dictation';
import { haptic } from '../lib/haptics';
import { Sheet } from './Sheet';
import { draftsLoaded, getDraft, setDraft } from '../state/drafts';
import { usePrefs } from '../state/prefs';
import { usePeople } from './people/People';
import { WhoFace } from './people/WhoFace';
import { Icon } from './Icon';
import { shadow, sheer } from './theme';
import { KeepKeyboard } from './keyboard';
import { useWide } from './Screen';

export function Composer({
  placeholder,
  safeArea = true,
  working,
  candidates,
  onSend,
  onInterrupt,
  also,
  focus,
  initial,
  draftKey,
  pending = false,
  attach = false,
  floating = false,
}: {
  placeholder: string;
  safeArea?: boolean;
  /** Drawn over the timeline: its card is seen through and lifted. */
  floating?: boolean;
  working?: boolean;
  candidates: (query: string) => Candidate[];
  onSend: (text: string, files: Outgoing[]) => Promise<void> | void;
  onInterrupt?: () => void;
  also?: { label: string; value: boolean; onChange: (v: boolean) => void };
  /** Focus the input once it is mounted (a reply to a mention) and start it with `initial`. */
  focus?: boolean;
  initial?: string;
  /** Keeps the unsent text under this key while the app runs (one composer per thread). */
  draftKey?: string;
  /** Offer photos and files to send with the message. */
  attach?: boolean;
  /** Keep the draft editable while waiting for the first live snapshot. */
  pending?: boolean;
}) {
  const { colors, t, lang } = usePrefs();
  const people = usePeople();
  const insets = useSafeAreaInsets();
  const wide = useWide();
  const [value, setValue] = useState(() => getDraft(draftKey));
  const [caret, setCaret] = useState(() => getDraft(draftKey).length);
  // What was kept from the last launch may arrive after the field is on screen: it fills a
  // field nobody has typed in yet, and never replaces what was typed.
  const typed = useRef(false);
  useEffect(() => {
    let live = true;
    void draftsLoaded.then(() => {
      const kept = getDraft(draftKey);
      if (!live || typed.current || !kept) return;
      setValue((now) => now || kept);
      setCaret((now) => now || kept.length);
    });
    return () => {
      live = false;
    };
  }, [draftKey]);
  useEffect(() => {
    if (typed.current || value) setDraft(draftKey, value);
  }, [draftKey, value]);
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  // A message that did not go stays in the field, with why and a way to send it again.
  const [failed, setFailed] = useState<unknown>(null);
  // What was just sent went behind a running turn: said for a moment, then the timeline has it.
  const [queued, setQueued] = useState(false);
  useEffect(() => {
    if (!queued) return;
    const timer = setTimeout(() => setQueued(false), 6000);
    return () => clearTimeout(timer);
  }, [queued]);
  useEffect(() => {
    if (!working) setQueued(false);
  }, [working]);
  const [files, setFiles] = useState<Outgoing[]>([]);
  const [choosing, setChoosing] = useState(false);
  const [focused, setFocused] = useState(false);
  const dictation = useDictation({
    lang,
    value,
    t,
    onText: (text) => {
      setValue(text);
      setCaret(text.length);
    },
  });
  const add = (picked: Outgoing[] | 'denied') => {
    if (picked === 'denied') {
      Alert.alert(t('Orochi cannot reach your photos'), t('Allow it in Settings to send them.'));
      return;
    }
    setFiles((current) => {
      const next = addOutgoing(current, picked);
      if (next.tooLarge.length) {
        Alert.alert(t('Too large to send'), `${next.tooLarge.join(', ')} (8 MB)`);
      } else if (next.tooMany) {
        Alert.alert(t('A message carries up to 10 files.'));
      }
      return next.files;
    });
  };
  const choose = (from: () => Promise<Outgoing[] | 'denied'>) => {
    setChoosing(false);
    // The sheet must be gone before iOS presents the picker over it.
    setTimeout(() => {
      from().then(add, (e) => Alert.alert(t('Could not attach'), String(e?.message ?? e)));
    }, 400);
  };
  // A copied picture is offered while the person writes: the field's own Paste takes words only.
  const [copied, setCopied] = useState(false);
  const pasted = useRef(false);
  useEffect(() => {
    if (!attach) return;
    let live = true;
    const look = (fresh: boolean) => {
      if (fresh) pasted.current = false;
      clipboardHasPicture().then((has) => live && setCopied(has && !pasted.current));
    };
    if (focused) look(false);
    const unwatch = watchClipboard(() => look(true));
    const back = AppState.addEventListener('change', (now) => now === 'active' && look(true));
    return () => {
      live = false;
      unwatch();
      back.remove();
    };
  }, [attach, focused]);
  const paste = () => {
    pasted.current = true;
    setCopied(false);
    pastePicture().then(add, (e) => Alert.alert(t('Could not attach'), String(e?.message ?? e)));
  };
  const login = isDesktopLogin(value);
  const ready = !pending && !login && Boolean(value.trim() || files.length);
  const input = useRef<React.ElementRef<typeof TextInput>>(null);
  useEffect(() => {
    if (!focus) return;
    if (initial) {
      setValue(initial);
      setCaret(initial.length);
    }
    // After the screen's own transition: focusing earlier is lost on iOS.
    const timer = setTimeout(() => input.current?.focus(), 350);
    return () => clearTimeout(timer);
  }, [focus, initial]);
  const q = useMemo(
    () => mentionQuery(value, Platform.OS === 'web' || caret === 0 ? value.length : caret),
    [value, caret],
  );
  const hits = useMemo(() => (q ? candidates(q.query).slice(0, 8) : []), [q, candidates]);

  const send = async () => {
    if (!ready || busy || sending.current) return;
    sending.current = true;
    setBusy(true);
    setFailed(null);
    const behind = !!working;
    try {
      haptic.tap();
      dictation.stop();
      await onSend(value.trim(), files);
      typed.current = true;
      // A draft edited while the network was busy belongs to the next send.
      setValue((current) => (current === value ? '' : current));
      setFiles((current) => current.filter((file) => !files.includes(file)));
      setQueued(behind);
    } catch (e) {
      haptic.error();
      setFailed(e ?? new Error(''));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  };

  // Like the composers people already know: a pill until there is something to write, then a
  // card with what is attached above the text and the actions below it.
  const open = focused || value.length > 0 || files.length > 0 || dictation.listening;
  const round = (size: number) => ({
    width: size,
    height: size,
    borderRadius: size / 2,
    alignItems: 'center' as const,
    justifyContent: 'center' as const,
  });
  const plus = attach ? (
    <Pressable
      onPress={() => setChoosing(true)}
      disabled={pending || busy || files.length >= MAX_OUTGOING_FILES}
      accessibilityRole="button"
      accessibilityLabel={t('Attach')}
      testID="composer-attach"
      hitSlop={4}
      style={{ ...round(40), backgroundColor: colors.raised }}
    >
      <Icon name="add" size={24} color={colors.text} />
    </Pressable>
  ) : null;
  const stop =
    working && onInterrupt ? (
      <Pressable
        onPress={() => {
          haptic.thud();
          onInterrupt();
        }}
        accessibilityRole="button"
        accessibilityLabel={t('Stop')}
        testID="composer-stop"
        hitSlop={4}
        style={{ ...round(40), backgroundColor: colors.danger }}
      >
        <Icon name="stop" size={18} color={colors.onDanger} />
      </Pressable>
    ) : null;
  const mic = dictation.available ? (
    <Pressable
      onPress={dictation.toggle}
      disabled={busy}
      accessibilityRole="button"
      accessibilityLabel={dictation.listening ? t('Stop voice input') : t('Voice input')}
      accessibilityState={{ selected: dictation.listening }}
      testID="composer-mic"
      hitSlop={4}
      style={{
        ...round(40),
        backgroundColor: dictation.listening ? colors.danger : 'transparent',
      }}
    >
      <Icon
        name={dictation.listening ? 'mic' : 'mic-outline'}
        size={22}
        color={dictation.listening ? colors.onDanger : colors.sub}
      />
    </Pressable>
  ) : null;
  const sendButton = (
    <Pressable
      onPress={send}
      disabled={!ready || busy}
      accessibilityRole="button"
      accessibilityLabel={working ? t('Queue') : t('Send')}
      accessibilityState={{ disabled: !ready || busy, busy }}
      testID="composer-send"
      hitSlop={4}
      style={{ ...round(40), backgroundColor: ready ? colors.primary : colors.raised }}
    >
      {/* Native press feedback starts on touch down. Only a completed tap sends. */}
      {({ pressed }) => (
        <View pointerEvents="none">
          {busy || (pressed && ready) ? (
            <ActivityIndicator
              testID="composer-progress"
              size="small"
              color={ready ? colors.onPrimary : colors.sub}
            />
          ) : (
            <Icon
              name={working ? 'time' : 'arrow-up'}
              size={22}
              color={ready ? colors.onPrimary : colors.sub}
            />
          )}
        </View>
      )}
    </Pressable>
  );

  return (
    <KeepKeyboard
      style={{
        paddingBottom: safeArea ? Math.max(insets.bottom, 8) : 8,
        ...wide,
      }}
    >
      {hits.length > 0 ? (
        <View accessibilityLabel={t('Mentions')}>
          {hits.map((c) => (
            <Pressable
              accessibilityRole="button"
              key={c.name}
              onPress={() => {
                if (!q) return;
                const next = applyMention(value, q, c.name);
                setValue(next.value);
                setCaret(next.caret);
                input.current?.focus();
              }}
              style={{
                minHeight: 48,
                flexDirection: 'row',
                alignItems: 'center',
                gap: 10,
                paddingHorizontal: 14,
              }}
            >
              {c.channel ? (
                <Icon name="people" size={26} color={colors.sub} />
              ) : (
                <WhoFace
                  who={people.who(c.member ?? c.name)}
                  size={30}
                  state={c.live ? 'working' : undefined}
                />
              )}
              <View style={{ flex: 1, minWidth: 0 }}>
                <Text style={{ color: colors.text, fontWeight: '700' }} numberOfLines={1}>
                  @{c.name}
                </Text>
                {!c.channel ? (
                  <Text style={{ color: colors.sub, fontSize: 12 }} numberOfLines={1}>
                    {[c.role, c.agent, c.model].filter(Boolean).join(' · ')}
                  </Text>
                ) : null}
              </View>
              <Text
                style={{ color: c.live ? colors.text : colors.sub, fontSize: 12 }}
                numberOfLines={1}
              >
                {c.state}
              </Text>
            </Pressable>
          ))}
        </View>
      ) : null}
      {login ? (
        <Text
          accessibilityRole="alert"
          testID="composer-desktop-login"
          style={{ marginHorizontal: 14, marginTop: 6, color: colors.text, fontSize: 14 }}
        >
          {t('Use /login in Orochi on your desktop. This message and its files were not sent.')}
        </Text>
      ) : failed ? (
        <View
          testID="composer-failed"
          accessibilityRole="alert"
          style={{
            marginHorizontal: 12,
            marginTop: 6,
            paddingLeft: 12,
            paddingRight: 6,
            paddingVertical: 6,
            borderRadius: 14,
            borderWidth: 1,
            borderColor: colors.dangerInk,
            backgroundColor: colors.card,
            flexDirection: 'row',
            alignItems: 'center',
            gap: 10,
          }}
        >
          <Icon name="alert-circle" size={20} color={colors.dangerInk} />
          <View style={{ flex: 1, minWidth: 0 }}>
            <Text style={{ color: colors.text, fontSize: 14, fontWeight: '700' }}>
              {t('Not sent')}
            </Text>
            <Text style={{ color: colors.sub, fontSize: 12, lineHeight: 16 }} numberOfLines={3}>
              {[t(explainError(failed).title), explainError(failed).detail]
                .filter(Boolean)
                .join(' ')}{' '}
              {t('Your message is still here.')}
            </Text>
          </View>
          <Pressable
            onPress={send}
            disabled={busy || !ready}
            accessibilityRole="button"
            accessibilityLabel={t('Retry')}
            testID="composer-retry"
            style={({ pressed }) => ({
              minHeight: 44,
              paddingHorizontal: 14,
              borderRadius: 10,
              alignItems: 'center',
              justifyContent: 'center',
              backgroundColor: colors.primary,
              opacity: pressed || busy || !ready ? 0.6 : 1,
            })}
          >
            <Text style={{ color: colors.onPrimary, fontSize: 14, fontWeight: '700' }}>
              {t('Retry')}
            </Text>
          </Pressable>
        </View>
      ) : working && (queued || ready) ? (
        <View
          testID={queued ? 'composer-queued' : 'composer-will-queue'}
          accessibilityLiveRegion="polite"
          style={{
            marginHorizontal: 16,
            marginTop: 6,
            flexDirection: 'row',
            alignItems: 'center',
            gap: 6,
          }}
        >
          <Icon name={queued ? 'time' : 'time-outline'} size={14} color={colors.sub} />
          <Text style={{ color: colors.sub, fontSize: 12, flexShrink: 1 }} numberOfLines={2}>
            {queued
              ? t('Queued — sends when the agent finishes')
              : t('The agent is working. This will wait in the queue.')}
          </Text>
        </View>
      ) : null}
      <View
        testID="composer-card"
        style={{
          marginHorizontal: 12,
          marginTop: 6,
          borderRadius: open ? 26 : 999,
          borderWidth: 1,
          borderColor: colors.line,
          backgroundColor: floating ? sheer(colors.card) : colors.card,
          ...(floating
            ? {
                shadowColor: shadow,
                shadowOpacity: 0.18,
                shadowRadius: 12,
                shadowOffset: { width: 0, height: 4 },
                elevation: 6,
              }
            : null),
          padding: open ? 10 : 4,
          paddingLeft: open ? 10 : 4,
          flexDirection: open ? 'column' : 'row',
          alignItems: open ? 'stretch' : 'center',
          gap: open ? 6 : 4,
        }}
      >
        {attach && copied && open && files.length < MAX_OUTGOING_FILES ? (
          <Pressable
            onPress={paste}
            accessibilityRole="button"
            accessibilityLabel={t('Paste picture')}
            testID="composer-paste"
            hitSlop={6}
            style={{
              alignSelf: 'flex-start',
              flexDirection: 'row',
              alignItems: 'center',
              gap: 6,
              paddingVertical: 6,
              paddingHorizontal: 10,
              borderRadius: 14,
              backgroundColor: colors.raised,
            }}
          >
            <Icon name="image-outline" size={16} color={colors.sub} />
            <Text style={{ color: colors.text, fontSize: 13 }}>{t('Paste picture')}</Text>
          </Pressable>
        ) : null}
        {files.length > 0 ? (
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={{ gap: 10, paddingTop: 6, paddingRight: 6 }}
            testID="composer-files"
          >
            {files.map((file) => (
              <View key={file.uri} style={{ width: 64 }}>
                <View
                  style={{
                    width: 64,
                    height: 64,
                    borderRadius: 14,
                    overflow: 'hidden',
                    backgroundColor: colors.raised,
                    alignItems: 'center',
                    justifyContent: 'center',
                  }}
                >
                  {file.image ? (
                    <Image source={{ uri: file.uri }} style={{ width: 64, height: 64 }} />
                  ) : (
                    <>
                      <Icon name="document-outline" size={22} color={colors.sub} />
                      <Text
                        style={{ color: colors.sub, fontSize: 10, marginTop: 2, maxWidth: 56 }}
                        numberOfLines={1}
                      >
                        {file.name}
                      </Text>
                    </>
                  )}
                </View>
                <Pressable
                  onPress={() => setFiles((current) => current.filter((f) => f.uri !== file.uri))}
                  accessibilityRole="button"
                  accessibilityLabel={`${t('Remove')} ${file.name}`}
                  hitSlop={11}
                  style={{
                    position: 'absolute',
                    top: -6,
                    right: -6,
                    width: 22,
                    height: 22,
                    borderRadius: 11,
                    alignItems: 'center',
                    justifyContent: 'center',
                    backgroundColor: colors.card,
                    borderWidth: 1,
                    borderColor: colors.line,
                  }}
                >
                  <Icon name="close" size={13} color={colors.text} />
                </Pressable>
              </View>
            ))}
          </ScrollView>
        ) : null}
        {!open ? plus : null}
        <TextInput
          ref={input}
          value={value}
          onChangeText={(text) => {
            typed.current = true;
            setValue(text);
            setCaret(text.length);
            if (text.trim()) setQueued(false);
          }}
          onSelectionChange={(e) => setCaret(e.nativeEvent.selection.start)}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
          placeholder={placeholder}
          placeholderTextColor={colors.sub}
          testID="composer-input"
          multiline
          style={{
            flex: open ? undefined : 1,
            minHeight: open ? 40 : 40,
            maxHeight: 160,
            paddingHorizontal: open ? 6 : 8,
            paddingTop: 10,
            paddingBottom: 10,
            color: colors.text,
            fontSize: 16,
          }}
        />
        {open ? (
          <View style={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
            {plus}
            <View style={{ flex: 1 }} />
            {stop}
            {mic}
            {sendButton}
          </View>
        ) : (
          <>
            {mic}
            {stop}
          </>
        )}
      </View>
      {also ? (
        <Pressable
          onPress={() => {
            haptic.select();
            also.onChange(!also.value);
          }}
          accessibilityRole="checkbox"
          accessibilityState={{ checked: also.value }}
          accessibilityLabel={also.label}
          testID="also-channel"
          style={{
            minHeight: 44,
            flexDirection: 'row',
            alignItems: 'center',
            paddingHorizontal: 12,
            gap: 8,
          }}
        >
          <Icon
            name={also.value ? 'checkbox' : 'square-outline'}
            size={22}
            color={also.value ? colors.text : colors.sub}
          />
          <Text style={{ color: colors.text, fontSize: 14 }}>{also.label}</Text>
        </Pressable>
      ) : null}
      {attach ? (
        <Sheet
          visible={choosing}
          title={t('Attach')}
          onClose={() => setChoosing(false)}
          actions={[
            {
              label: t('Photo library'),
              onPress: () => choose(() => pickPhotos(MAX_OUTGOING_FILES - files.length)),
            },
            { label: t('Take photo'), onPress: () => choose(takePhoto) },
            ...(copied ? [{ label: t('Paste picture'), onPress: () => choose(pastePicture) }] : []),
            { label: t('Files'), onPress: () => choose(pickFiles) },
          ]}
        />
      ) : null}
    </KeepKeyboard>
  );
}
