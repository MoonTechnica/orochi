import React, { memo, useEffect } from 'react';
import { Image, View, type ImageSourcePropType } from 'react-native';
import Svg, { Circle, Path } from 'react-native-svg';
import { Text } from '../Text';
import { faceOf, isAnonymous, lookOfWho, whoKey, type PersonState, type Who } from '@orochi/core';
import { usePrefs } from '../../state/prefs';
import { Character } from '../office/Character';
import { ProviderBadge } from '../office/Avatar';

/** The conversation's face size, and where the text beside it starts (12 margin + face + 10 gap). */
export const FACE = 34;
export const INDENT = 12 + FACE + 10;

interface Props {
  who: Who;
  size?: number;
  portrait?: ImageSourcePropType;
  /** A live state picks the expression; without one it is the neutral smile. */
  state?: PersonState;
  /** The provider's mark at the corner (agents only; off below 28 px unless asked). */
  badge?: boolean;
  /** The name is written beside it: hidden from the accessibility tree. Off = an image named for the person. */
  decorative?: boolean;
}

/** Dev builds count the faces mounted and drawn (`globalThis.__faces`), to measure a long list. */
function useCounted() {
  const g = globalThis as { __faces?: { mounted: number; renders: number } };
  if (__DEV__) {
    g.__faces ??= { mounted: 0, renders: 0 };
    g.__faces.renders++;
  }
  useEffect(() => {
    if (!__DEV__) return;
    g.__faces!.mounted++;
    return () => {
      g.__faces!.mounted--;
    };
  }, [g]);
}

/**
 * A speaker as the Office draws them (same character for the same role and agent), static: no blink,
 * no moving mouth, no animation hooks, so a long conversation can hold hundreds. It is memoized on
 * what it shows (identity, size, state), never on the objects that carry it.
 *
 * The human is no character: a solid figure on a solid disc, the same drawing as the desktop's
 * (`ICONS.you` in desktop/src/app.js), with no provider badge.
 */
function WhoFaceView({ who, size = FACE, portrait, state, badge, decorative = true }: Props) {
  const { colors } = usePrefs();
  useCounted();
  const hide = decorative
    ? ({
        accessibilityElementsHidden: true,
        importantForAccessibility: 'no-hide-descendants',
      } as const)
    : ({ accessible: true, accessibilityRole: 'image', accessibilityLabel: who.name } as const);
  if (isAnonymous(who)) {
    return (
      <View
        {...hide}
        style={{
          width: size,
          height: size,
          borderRadius: size / 2,
          borderWidth: 1,
          borderColor: colors.muted,
          alignItems: 'center',
          justifyContent: 'center',
        }}
      >
        <Text style={{ color: colors.text, fontWeight: '700', fontSize: size * 0.42 }}>
          {(who.name || '?').slice(0, 1).toUpperCase()}
        </Text>
      </View>
    );
  }
  if (who.you) {
    return (
      <View
        {...hide}
        style={{
          width: size,
          height: size,
          borderRadius: size / 2,
          overflow: 'hidden',
          backgroundColor: colors.text,
        }}
      >
        <Svg width={size} height={size} viewBox="0 0 24 24">
          <Circle cx={12} cy={9} r={4.4} fill={colors.bg} />
          <Path d="M3.5 24c0-5.2 3.6-8.4 8.5-8.4s8.5 3.2 8.5 8.4z" fill={colors.bg} />
        </Svg>
      </View>
    );
  }
  const look = lookOfWho(who);
  const face = faceOf(state ?? 'reported', false);
  const marked = badge ?? size >= 28;
  return (
    <View {...hide} style={{ width: size, height: size }}>
      <View
        style={{
          flex: 1,
          borderRadius: size / 2,
          borderWidth: 1.5,
          borderColor: colors.text,
          backgroundColor: colors.bg,
          overflow: 'hidden',
        }}
      >
        {portrait ? (
          <Image source={portrait} style={{ width: '100%', height: '100%' }} resizeMode="contain" />
        ) : (
          <Character look={look} face={face} still />
        )}
      </View>
      {marked && who.agent ? (
        <ProviderBadge provider={who.provider} model={who.model} agent={who.agent} size={size} />
      ) : null}
    </View>
  );
}

const same = (a: Props, b: Props) =>
  whoKey(a.who) === whoKey(b.who) &&
  a.who.provider === b.who.provider &&
  a.who.name === b.who.name &&
  a.size === b.size &&
  a.portrait === b.portrait &&
  a.state === b.state &&
  a.badge === b.badge &&
  a.decorative === b.decorative;

export const WhoFace = memo(WhoFaceView, same);
