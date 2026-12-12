import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Alert, Image, Platform, Pressable, ScrollView, Text, TextInput, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  addOutgoing,
  applyMention,
  mentionQuery,
  MAX_OUTGOING_FILES,
  type Candidate,
  type Outgoing,
} from '@orochi/core';
import { pickFiles, pickPhotos, takePhoto } from '../lib/attach';
import { useDictation } from '../lib/dictation';
import { Sheet } from './Sheet';
import { getDraft, setDraft } from '../state/drafts';
import { usePrefs } from '../state/prefs';
import { usePeople } from './people/People';
import { WhoFace } from './people/WhoFace';
import { Icon } from './Icon';
import { KeepKeyboard } from './keyboard';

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
  attach = false,
}: {
  placeholder: string;
  safeArea?: boolean;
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
}) {
  const { colors, t, lang } = usePrefs();
  const people = usePeople();
  const insets = useSafeAreaInsets();
  const [value, setValue] = useState(() => getDraft(draftKey));
  const [caret, setCaret] = useState(() => getDraft(draftKey).length);
  useEffect(() => setDraft(draftKey, value), [draftKey, value]);
  const [busy, setBusy] = useState(false);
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
  const ready = Boolean(value.trim() || files.length);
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
    const text = value.trim();
    if ((!text && !files.length) || busy) return;
    dictation.stop();
    setBusy(true);
    try {
      await onSend(text, files);
      setValue('');
      setCaret(0);
      setFiles([]);
    } catch (e) {
      Alert.alert(t('Could not send'), String((e as Error)?.message ?? e));
    } finally {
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
      disabled={busy || files.length >= MAX_OUTGOING_FILES}
      accessibilityRole="button"
      accessibilityLabel={t('Attach')}
      testID="composer-attach"
      style={{ ...round(40), backgroundColor: colors.raised }}
    >
      <Icon name="add" size={24} color={colors.text} />
    </Pressable>
  ) : null;
  const stop =
    working && onInterrupt ? (
      <Pressable
        onPress={onInterrupt}
        accessibilityRole="button"
        accessibilityLabel={t('Stop')}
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
      style={{ ...round(40), backgroundColor: ready ? colors.primary : colors.raised }}
    >
      <Icon
        name={working ? 'time' : 'arrow-up'}
        size={22}
        color={ready ? colors.onPrimary : colors.sub}
      />
    </Pressable>
  );

  return (
    <KeepKeyboard
      style={{
        paddingBottom: safeArea ? Math.max(insets.bottom, 8) : 8,
      }}
    >
      {hits.length > 0 ? (
        <View accessibilityLabel={t('Mentions')}>
          {hits.map((c) => (
            <Pressable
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
      <View
        testID="composer-card"
        style={{
          marginHorizontal: 12,
          marginTop: 6,
          borderRadius: open ? 26 : 999,
          borderWidth: 1,
          borderColor: colors.line,
          backgroundColor: colors.card,
          padding: open ? 10 : 4,
          paddingLeft: open ? 10 : 4,
          flexDirection: open ? 'column' : 'row',
          alignItems: open ? 'stretch' : 'center',
          gap: open ? 6 : 4,
        }}
      >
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
                  hitSlop={10}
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
            setValue(text);
            setCaret(text.length);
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
          onPress={() => also.onChange(!also.value)}
          accessibilityRole="checkbox"
          accessibilityState={{ checked: also.value }}
          accessibilityLabel={also.label}
          testID="also-channel"
          style={{
            minHeight: 40,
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
            { label: t('Files'), onPress: () => choose(pickFiles) },
          ]}
        />
      ) : null}
    </KeepKeyboard>
  );
}
