import React, { useMemo } from 'react';
import { FlatList, Pressable, ScrollView, View } from 'react-native';
import { diffRows, type DiffRow } from '@orochi/core';
import { usePrefs } from '../state/prefs';
import { Tokens } from './Code';
import { Icon } from './Icon';
import { Text } from './Text';
import { mono, scaleCap } from './theme';

const NUMBER = 36;
const SIGN = 18;
const LINE = 20;

/**
 * A unified diff: a row naming each file, hunk headers, and code in colour with its old and new
 * line numbers. An added line is tinted green and a removed one red, each with its `+` or `-`
 * beside the numbers, so the tint is never the only sign. A tap on an added or unchanged line
 * names it (for review comments); `marked` are the lines already commented on.
 */
export function DiffView({
  text,
  path,
  onLine,
  marked,
}: {
  text: string;
  /** The file a diff without a header is of (its language). */
  path?: string;
  onLine?: (line: number, text: string) => void;
  marked?: Set<number>;
}) {
  const { colors, syntax, t } = usePrefs();
  const rows = useMemo(() => diffRows(text, path), [text, path]);
  const number = {
    width: NUMBER,
    textAlign: 'right' as const,
    paddingRight: 6,
    fontFamily: mono,
    fontSize: 11,
    lineHeight: LINE,
  };
  const render = ({ item }: { item: DiffRow }) => {
    if (item.kind === 'file')
      return (
        <View
          accessibilityRole="header"
          style={{
            flexDirection: 'row',
            alignItems: 'center',
            gap: 8,
            minHeight: 38,
            paddingHorizontal: 12,
            backgroundColor: colors.card,
            borderTopWidth: 1,
            borderBottomWidth: 1,
            borderColor: colors.line,
          }}
        >
          <Icon name="document-text-outline" size={15} color={colors.sub} />
          <Text
            maxFontSizeMultiplier={scaleCap.dense}
            style={{ color: colors.text, fontFamily: mono, fontSize: 12, fontWeight: '700' }}
          >
            {item.text}
          </Text>
        </View>
      );
    if (item.kind === 'hunk')
      return (
        <View style={{ backgroundColor: syntax.hunkBg, paddingVertical: 3 }}>
          <Text
            maxFontSizeMultiplier={scaleCap.dense}
            style={{
              color: syntax.hunkInk,
              fontFamily: mono,
              fontSize: 11,
              lineHeight: LINE,
              paddingLeft: 12,
              paddingRight: 16,
            }}
          >
            {item.text}
          </Text>
        </View>
      );
    if (item.kind === 'meta')
      return item.text ? (
        <Text
          maxFontSizeMultiplier={scaleCap.dense}
          style={{
            color: colors.sub,
            fontFamily: mono,
            fontSize: 11,
            fontStyle: 'italic',
            lineHeight: LINE,
            paddingLeft: 12,
            paddingRight: 16,
          }}
        >
          {item.text}
        </Text>
      ) : null;
    const added = item.kind === 'add';
    const removed = item.kind === 'del';
    const tappable = !!onLine && item.line !== null;
    const isMarked = item.line !== null && !!marked?.has(item.line);
    const ink = added ? syntax.addInk : removed ? syntax.delInk : colors.sub;
    return (
      <Pressable
        disabled={!tappable}
        onPress={() => onLine!(item.line!, item.text)}
        accessibilityRole={tappable ? 'button' : undefined}
        accessibilityLabel={`${
          added ? t('added') : removed ? t('removed') : t('line')
        } ${item.line ?? item.old ?? ''}: ${item.text}`}
        testID={`diff-${item.kind}`}
        style={({ pressed }) => ({
          flexDirection: 'row',
          backgroundColor: isMarked
            ? colors.mark
            : added
              ? syntax.addBg
              : removed
                ? syntax.delBg
                : pressed
                  ? colors.raised
                  : undefined,
          borderLeftWidth: 3,
          borderLeftColor: isMarked ? colors.attention : 'transparent',
        })}
      >
        <Text maxFontSizeMultiplier={scaleCap.dense} style={{ ...number, color: ink }}>
          {item.old ?? ''}
        </Text>
        <Text maxFontSizeMultiplier={scaleCap.dense} style={{ ...number, color: ink }}>
          {item.line ?? ''}
        </Text>
        <Text
          maxFontSizeMultiplier={scaleCap.dense}
          style={{
            width: SIGN,
            textAlign: 'center',
            color: ink,
            fontFamily: mono,
            fontSize: 12,
            fontWeight: '700',
            lineHeight: LINE,
          }}
        >
          {added ? '+' : removed ? '−' : ' '}
        </Text>
        <Text
          maxFontSizeMultiplier={scaleCap.dense}
          style={{
            fontFamily: mono,
            fontSize: 12,
            lineHeight: LINE,
            color: colors.text,
            paddingRight: 16,
          }}
        >
          {item.tokens.length ? <Tokens tokens={item.tokens} /> : ' '}
        </Text>
      </Pressable>
    );
  };
  return (
    <ScrollView horizontal contentContainerStyle={{ flexGrow: 1 }}>
      <FlatList
        testID="diff"
        data={rows}
        keyExtractor={(_, i) => String(i)}
        initialNumToRender={60}
        windowSize={9}
        renderItem={render}
      />
    </ScrollView>
  );
}
