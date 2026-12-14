import React, { useEffect, useMemo, useState } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { highlight, languageLabel, type Token, type TokenKind } from '@orochi/core';
import { haptic } from '../lib/haptics';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';
import { Text } from './Text';
import { mono, scaleCap, type CodeColors, type Colors } from './theme';

/** The ink of a token: plain code is the page's own text colour. */
export function tokenInk(kind: TokenKind, syntax: CodeColors, colors: Colors): string {
  switch (kind) {
    case 'plain':
      return colors.text;
    case 'inserted':
      return syntax.addInk;
    case 'deleted':
      return syntax.delInk;
    default:
      return syntax[kind];
  }
}

/** One line of tokens as spans, for use inside a `Text`. */
export function Tokens({ tokens }: { tokens: Token[] }) {
  const { colors, syntax } = usePrefs();
  return (
    <>
      {tokens.map((token, i) =>
        token.kind === 'plain' ? (
          token.text
        ) : (
          <Text
            key={i}
            style={{
              color: tokenInk(token.kind, syntax, colors),
              fontStyle: token.kind === 'comment' ? 'italic' : 'normal',
            }}
          >
            {token.text}
          </Text>
        ),
      )}
    </>
  );
}

/** A long block opens folded to this many lines: a reply stays a reply, not a file. */
const FOLD = 24;

/** A fenced block in a message: what language it is, a copy button, and the code in colour. */
export function CodeBlock({
  text,
  lang,
  size = 13,
}: {
  text: string;
  lang: string;
  size?: number;
}) {
  const { colors, t } = usePrefs();
  const lines = useMemo(() => highlight(text, lang), [text, lang]);
  const [open, setOpen] = useState(false);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1600);
    return () => clearTimeout(timer);
  }, [copied]);
  const label = languageLabel(lang);
  const folded = !open && lines.length > FOLD + 4;
  const shown = folded ? lines.slice(0, FOLD) : lines;
  const copy = () => {
    Clipboard.setStringAsync(text).then(
      () => {
        haptic.select();
        setCopied(true);
      },
      () => {},
    );
  };
  return (
    <View
      testID="code-block"
      style={{
        borderRadius: 10,
        borderWidth: 1,
        borderColor: colors.line,
        backgroundColor: colors.code,
        overflow: 'hidden',
      }}
    >
      <View
        style={{
          flexDirection: 'row',
          alignItems: 'center',
          minHeight: 34,
          paddingLeft: 12,
          borderBottomWidth: 1,
          borderBottomColor: colors.line,
        }}
      >
        <Text
          numberOfLines={1}
          maxFontSizeMultiplier={scaleCap.dense}
          style={{ flex: 1, color: colors.sub, fontSize: 12, fontWeight: '600' }}
        >
          {label || t('Code')}
        </Text>
        <Pressable
          onPress={copy}
          accessibilityRole="button"
          accessibilityLabel={copied ? t('Copied') : t('Copy code')}
          testID="code-copy"
          hitSlop={{ top: 5, bottom: 5, left: 8 }}
          style={({ pressed }) => ({
            minHeight: 34,
            minWidth: 44,
            paddingHorizontal: 12,
            flexDirection: 'row',
            alignItems: 'center',
            gap: 5,
            opacity: pressed ? 0.6 : 1,
          })}
        >
          <Icon
            name={copied ? 'checkmark' : 'copy-outline'}
            size={14}
            color={copied ? colors.text : colors.sub}
          />
          <Text
            maxFontSizeMultiplier={scaleCap.dense}
            style={{ color: copied ? colors.text : colors.sub, fontSize: 12, fontWeight: '600' }}
          >
            {copied ? t('Copied') : t('Copy')}
          </Text>
        </Pressable>
      </View>
      <ScrollView horizontal showsHorizontalScrollIndicator={false}>
        <Text
          selectable
          maxFontSizeMultiplier={scaleCap.dense}
          style={{
            fontFamily: mono,
            fontSize: size,
            lineHeight: Math.round(size * 1.5),
            color: colors.text,
            padding: 12,
          }}
        >
          {shown.map((line, i) => (
            <React.Fragment key={i}>
              {i > 0 ? '\n' : null}
              <Tokens tokens={line} />
            </React.Fragment>
          ))}
        </Text>
      </ScrollView>
      {lines.length > FOLD + 4 ? (
        <Pressable
          onPress={() => setOpen(!open)}
          accessibilityRole="button"
          testID="code-fold"
          style={({ pressed }) => ({
            minHeight: 44,
            alignItems: 'center',
            justifyContent: 'center',
            borderTopWidth: 1,
            borderTopColor: colors.line,
            backgroundColor: pressed ? colors.raised : 'transparent',
          })}
        >
          <Text style={{ color: colors.text, fontSize: 13, fontWeight: '600' }}>
            {open ? t('Show less') : t('Show all {n} lines').replace('{n}', String(lines.length))}
          </Text>
        </Pressable>
      ) : null}
    </View>
  );
}
