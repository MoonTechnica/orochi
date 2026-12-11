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
import { Sheet } from './Sheet';
import { getDraft, setDraft } from '../state/drafts';
import { usePrefs } from '../state/prefs';
import { usePeople } from './people/People';
import { WhoFace } from './people/WhoFace';
import { Icon } from './Icon';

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
  const { colors, t } = usePrefs();
  const people = usePeople();
  const insets = useSafeAreaInsets();
  const [value, setValue] = useState(() => getDraft(draftKey));
  const [caret, setCaret] = useState(() => getDraft(draftKey).length);
  useEffect(() => setDraft(draftKey, value), [draftKey, value]);
  const [busy, setBusy] = useState(false);
  const [files, setFiles] = useState<Outgoing[]>([]);
  const [choosing, setChoosing] = useState(false);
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

  return (
    <View
      style={{
        borderTopWidth: 1,
        borderTopColor: colors.line,
        backgroundColor: colors.card,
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
      {files.length > 0 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={{ gap: 8, paddingHorizontal: 8, paddingTop: 8 }}
          testID="composer-files"
        >
          {files.map((file) => (
            <View
              key={file.uri}
              style={{
                flexDirection: 'row',
                alignItems: 'center',
                gap: 6,
                maxWidth: 200,
                padding: 4,
                paddingRight: 2,
                borderRadius: 10,
                borderWidth: 1,
                borderColor: colors.line,
                backgroundColor: colors.bg,
              }}
            >
              {file.image ? (
                <Image
                  source={{ uri: file.uri }}
                  style={{ width: 40, height: 40, borderRadius: 6 }}
                />
              ) : (
                <View
                  style={{ width: 40, height: 40, alignItems: 'center', justifyContent: 'center' }}
                >
                  <Icon name="document-outline" size={22} color={colors.sub} />
                </View>
              )}
              <Text style={{ color: colors.text, fontSize: 12, flexShrink: 1 }} numberOfLines={1}>
                {file.name}
              </Text>
              <Pressable
                onPress={() => setFiles((current) => current.filter((f) => f.uri !== file.uri))}
                accessibilityRole="button"
                accessibilityLabel={`${t('Remove')} ${file.name}`}
                hitSlop={8}
                style={{ width: 28, height: 28, alignItems: 'center', justifyContent: 'center' }}
              >
                <Icon name="close" size={16} color={colors.sub} />
              </Pressable>
            </View>
          ))}
        </ScrollView>
      ) : null}
      <View
        style={{
          flexDirection: 'row',
          alignItems: 'flex-end',
          gap: 8,
          padding: 8,
          paddingBottom: also ? 0 : 8,
        }}
      >
        {attach ? (
          <Pressable
            onPress={() => setChoosing(true)}
            disabled={busy || files.length >= MAX_OUTGOING_FILES}
            accessibilityRole="button"
            accessibilityLabel={t('Attach')}
            testID="composer-attach"
            style={{
              width: 44,
              height: 44,
              borderRadius: 12,
              alignItems: 'center',
              justifyContent: 'center',
            }}
          >
            <Icon name="add-circle-outline" size={28} color={colors.sub} />
          </Pressable>
        ) : null}
        <TextInput
          ref={input}
          value={value}
          onChangeText={(text) => {
            setValue(text);
            setCaret(text.length);
          }}
          onSelectionChange={(e) => setCaret(e.nativeEvent.selection.start)}
          placeholder={placeholder}
          placeholderTextColor={colors.sub}
          testID="composer-input"
          multiline
          style={{
            flex: 1,
            minHeight: 44,
            maxHeight: 140,
            borderRadius: 12,
            borderWidth: 1,
            borderColor: colors.line,
            paddingHorizontal: 12,
            paddingTop: 10,
            paddingBottom: 10,
            color: colors.text,
            fontSize: 16,
            backgroundColor: colors.bg,
          }}
        />
        {working && onInterrupt ? (
          <Pressable
            onPress={onInterrupt}
            accessibilityRole="button"
            accessibilityLabel={t('Stop')}
            style={{
              width: 44,
              height: 44,
              borderRadius: 12,
              alignItems: 'center',
              justifyContent: 'center',
              backgroundColor: colors.danger,
            }}
          >
            <Icon name="stop" size={20} color={colors.onDanger} />
          </Pressable>
        ) : null}
        <Pressable
          onPress={send}
          disabled={!ready || busy}
          accessibilityRole="button"
          accessibilityLabel={working ? t('Queue') : t('Send')}
          style={{
            width: 44,
            height: 44,
            borderRadius: 12,
            alignItems: 'center',
            justifyContent: 'center',
            backgroundColor: ready ? colors.primary : colors.raised,
          }}
        >
          <Icon
            name={working ? 'time' : 'arrow-up'}
            size={22}
            color={ready ? colors.onPrimary : colors.sub}
          />
        </Pressable>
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
    </View>
  );
}
