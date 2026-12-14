import React, { createContext, useContext, useEffect, useRef } from 'react';
import { Animated, View, type DimensionValue, type ViewStyle } from 'react-native';
import { useReducedMotion } from 'react-native-reanimated';
import { usePrefs } from '../state/prefs';
import { INDENT } from './people/WhoFace';

const Pulse = createContext<Animated.Value | null>(null);

/**
 * Stands where content is about to be: grey shapes of the rows that are loading, breathing
 * slowly together (still under reduced motion). One label for a screen reader, the shapes
 * themselves hidden from it.
 */
export function SkeletonGroup({
  children,
  style,
  testID = 'skeleton',
}: {
  children: React.ReactNode;
  style?: ViewStyle;
  testID?: string;
}) {
  const { t } = usePrefs();
  const reduced = useReducedMotion();
  const pulse = useRef(new Animated.Value(1)).current;
  useEffect(() => {
    if (reduced) {
      pulse.setValue(1);
      return;
    }
    const loop = Animated.loop(
      Animated.sequence([
        Animated.timing(pulse, { toValue: 0.45, duration: 800, useNativeDriver: true }),
        Animated.timing(pulse, { toValue: 1, duration: 800, useNativeDriver: true }),
      ]),
    );
    loop.start();
    return () => loop.stop();
  }, [reduced, pulse]);
  return (
    <Pulse.Provider value={pulse}>
      <View
        testID={testID}
        accessible
        accessibilityRole="progressbar"
        accessibilityLabel={t('Loading…')}
        style={style}
      >
        <View aria-hidden importantForAccessibility="no-hide-descendants">
          {children}
        </View>
      </View>
    </Pulse.Provider>
  );
}

export function Skeleton({
  width = '100%',
  height = 12,
  radius = 6,
  style,
}: {
  width?: DimensionValue;
  height?: number;
  radius?: number;
  style?: ViewStyle;
}) {
  const { colors } = usePrefs();
  const pulse = useContext(Pulse);
  return (
    <Animated.View
      style={[
        { width, height, borderRadius: radius, backgroundColor: colors.raised },
        pulse ? { opacity: pulse } : null,
        style,
      ]}
    />
  );
}

const WIDTHS: DimensionValue[] = ['72%', '54%', '83%', '61%', '78%', '47%', '66%', '88%'];

/** Rows of a list: a title, a line under it and a mark on the right. */
export function SkeletonRows({ rows = 7, inset = 18 }: { rows?: number; inset?: number }) {
  const { colors } = usePrefs();
  return (
    <SkeletonGroup style={{ paddingHorizontal: inset, paddingTop: 8 }}>
      {Array.from({ length: rows }, (_, i) => (
        <View
          key={i}
          style={{
            minHeight: 66,
            flexDirection: 'row',
            alignItems: 'center',
            gap: 12,
            paddingHorizontal: 12,
            borderTopWidth: i ? 1 : 0,
            borderTopColor: colors.line,
          }}
        >
          <View style={{ flex: 1, gap: 9 }}>
            <Skeleton width={WIDTHS[i % WIDTHS.length]} height={14} />
            <Skeleton width={WIDTHS[(i + 3) % WIDTHS.length]} height={10} />
          </View>
          <Skeleton width={34} height={10} />
        </View>
      ))}
    </SkeletonGroup>
  );
}

/** A conversation: faces, names and a few lines each. */
export function SkeletonTimeline({ posts = 4 }: { posts?: number }) {
  return (
    <SkeletonGroup style={{ paddingHorizontal: 12, paddingTop: 14 }} testID="skeleton-timeline">
      {Array.from({ length: posts }, (_, i) => (
        <View key={i} style={{ flexDirection: 'row', gap: 10, marginBottom: 22 }}>
          <Skeleton width={34} height={34} radius={17} />
          <View style={{ flex: 1, gap: 9, paddingTop: 3, maxWidth: 520 - INDENT }}>
            <Skeleton width={96 + (i % 3) * 22} height={12} />
            <Skeleton width={WIDTHS[(i + 2) % WIDTHS.length]} />
            <Skeleton width={WIDTHS[(i + 5) % WIDTHS.length]} />
            {i % 2 === 0 ? <Skeleton width={WIDTHS[(i + 1) % WIDTHS.length]} /> : null}
          </View>
        </View>
      ))}
    </SkeletonGroup>
  );
}

/** Lines of a file or a diff, behind their gutter. */
export function SkeletonCode({ lines = 14 }: { lines?: number }) {
  return (
    <SkeletonGroup style={{ padding: 12 }} testID="skeleton-code">
      {Array.from({ length: lines }, (_, i) => (
        <View
          key={i}
          style={{ flexDirection: 'row', gap: 12, alignItems: 'center', marginBottom: 10 }}
        >
          <Skeleton width={22} height={9} />
          <Skeleton
            width={i % 5 === 4 ? 0 : WIDTHS[(i * 3) % WIDTHS.length]}
            height={9}
            style={{ marginLeft: (i % 3) * 14 }}
          />
        </View>
      ))}
    </SkeletonGroup>
  );
}

/** Cards of a dashboard (Activity, Work). */
export function SkeletonCards({ cards = 3 }: { cards?: number }) {
  const { colors } = usePrefs();
  return (
    <SkeletonGroup style={{ padding: 16, gap: 12 }} testID="skeleton-cards">
      {Array.from({ length: cards }, (_, i) => (
        <View
          key={i}
          style={{
            borderRadius: 12,
            borderWidth: 1,
            borderColor: colors.line,
            backgroundColor: colors.card,
            padding: 14,
            gap: 10,
            marginBottom: 12,
          }}
        >
          <Skeleton width={WIDTHS[(i + 4) % WIDTHS.length]} height={14} />
          <Skeleton width={WIDTHS[(i + 1) % WIDTHS.length]} height={10} />
          <Skeleton width={WIDTHS[(i + 6) % WIDTHS.length]} height={10} />
        </View>
      ))}
    </SkeletonGroup>
  );
}
