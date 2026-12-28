import React, { useEffect, useMemo, useRef, useState } from 'react';
import { PanResponder, Platform, Pressable, StyleSheet, View } from 'react-native';
import { Image } from 'expo-image';
import { useRouter } from 'expo-router';
import {
  pageName,
  useBrowserFrame,
  useClosePage,
  usePages,
  useSimulatorFrame,
  useSimulators,
} from '../lib/live';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';
import { Text } from './Text';
import { shadow, paper } from './theme';

const clamp = (n: number) => Math.min(1, Math.max(0, n));

// The overlay's parent is the timeline only. The keyboard, composer and header
// can resize it without displacing a message or covering a control.
export function LiveScreens({
  thread,
  away,
  sims,
}: {
  sims: ReturnType<typeof useSimulators>;
  thread: string;
  away: boolean;
}) {
  const { pages } = usePages(thread, 3000);
  const devices = sims.open;
  const [selection, setSelection] = useState('');
  const screens = [
    ...(pages ?? []).map((page) => ({ key: 'page:' + page.scope, page, device: null })),
    ...(devices ?? []).map((device) => ({ key: 'sim:' + device.udid, page: null, device })),
  ];
  const index = Math.max(
    0,
    screens.findIndex((s) => s.key === selection),
  );
  const current = screens[index];
  const { colors, t } = usePrefs();
  const router = useRouter();
  const closePage = useClosePage(thread);
  const [mini, setMini] = useState(false);
  const [area, setArea] = useState({ width: 0, height: 0 });
  const compact = area.height < 176 || area.width < 230;
  const small = mini || compact;
  const w = small ? 46 : 158;
  const h = small ? 46 : 122;
  const dx = Math.max(0, area.width - w - 24);
  const dy = Math.max(0, area.height - h - 24);
  const [position, setPosition] = useState({ x: 1, y: 0 });
  const origin = useRef(position);
  const at = useRef(position);
  at.current = position;
  const overlay = useRef<React.ElementRef<typeof View>>(null);
  const drag = useMemo(() => {
    const start = () => {
      origin.current = at.current;
    };
    const move = (x: number, y: number) =>
      setPosition({
        x: clamp(origin.current.x + x / (dx || 1)),
        y: clamp(origin.current.y + y / (dy || 1)),
      });
    const end = () => setPosition((p) => ({ ...p, x: Math.round(p.x) }));
    const native = PanResponder.create({
      onMoveShouldSetPanResponderCapture: (_, g) => Math.hypot(g.dx, g.dy) > 6,
      onPanResponderGrant: start,
      onPanResponderMove: (_, g) => move(g.dx, g.dy),
      onPanResponderRelease: end,
      onPanResponderTerminate: end,
    });
    return { start, move, end, native };
  }, [dx, dy]);
  const page = current?.page;
  const device = current?.device;
  // Only stream the visible screen. A folded preview uses no frame requests.
  const frame = useBrowserFrame(small ? null : (page?.scope ?? null), 390, 640, 1500);
  const shot = useSimulatorFrame(small ? null : (device?.udid ?? null), 3000);
  const uri = page ? frame?.uri : shot;
  const visible = !!current && (small || !!uri) && area.width >= w + 24 && area.height >= h + 24;
  // When several screens are open, skip a screen that has no frames yet.
  const next = screens.length > 1 ? screens[(index + 1) % screens.length]?.key : null;
  useEffect(() => {
    if (!next || uri || small) return;
    const timer = setTimeout(() => setSelection(next), 4000);
    return () => clearTimeout(timer);
  }, [next, uri, small]);
  // RN Web's responder loses the mouse as soon as it leaves the preview.
  useEffect(() => {
    if (Platform.OS !== 'web' || !visible) return;
    const node = overlay.current as unknown as HTMLElement;
    if (!node) return;
    node.style.touchAction = 'none';
    let first: PointerEvent | null = null;
    let moved = false;
    const down = (e: PointerEvent) => {
      first = e;
      moved = false;
      drag.start();
    };
    const move = (e: PointerEvent) => {
      if (!first || first.pointerId !== e.pointerId) return;
      const x = e.clientX - first.clientX,
        y = e.clientY - first.clientY;
      if (!moved && Math.hypot(x, y) < 6) return;
      if (!moved) node.setPointerCapture(e.pointerId);
      moved = true;
      drag.move(x, y);
    };
    const end = () => {
      if (first && moved) drag.end();
      first = null;
    };
    const click = (e: MouseEvent) => {
      if (moved && e.detail) {
        e.preventDefault();
        e.stopPropagation();
      }
      moved = false;
    };
    node.addEventListener('pointerdown', down, true);
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
    node.addEventListener('click', click, true);
    return () => {
      node.removeEventListener('pointerdown', down, true);
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      node.removeEventListener('click', click, true);
    };
  }, [visible, drag]);
  if (!current) return null;
  const title = page ? pageName(page) : (current.device?.name ?? '');

  const icon = page ? 'globe-outline' : 'phone-portrait-outline';
  return (
    <View
      pointerEvents="box-none"
      style={[StyleSheet.absoluteFill, { bottom: away ? 54 : 0 }]}
      onLayout={({
        nativeEvent: {
          layout: { width, height },
        },
      }) => setArea({ width, height })}
    >
      {visible ? (
        <View
          ref={overlay}
          {...(Platform.OS === 'web' ? {} : drag.native.panHandlers)}
          testID="floating-preview"
          style={{
            position: 'absolute',
            top: 12 + dy * position.y,
            left: 12 + dx * position.x,
            width: w,
            height: h,
            backgroundColor: colors.card,
            borderRadius: small ? 23 : 16,
            shadowColor: shadow,
            shadowOpacity: 0.35,
            shadowRadius: 10,
            shadowOffset: { width: 0, height: 4 },
            elevation: 8,
          }}
        >
          <View
            style={{
              flex: 1,
              borderWidth: 1,
              borderColor: colors.line,
              borderRadius: small ? 23 : 16,
              overflow: 'hidden',
            }}
          >
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={mini && !compact ? t('Restore preview') : title}
              testID={
                small
                  ? 'restore-preview'
                  : page
                    ? 'live-page-' + page.scope
                    : 'live-sim-' + device?.udid
              }
              onPress={() => {
                if (mini && !compact) return setMini(false);
                if (page)
                  router.push({
                    pathname: '/viewer/browser',
                    params: { thread, agent: page.scope },
                  });
                else if (device)
                  router.push({
                    pathname: '/viewer/simulator',
                    params: { thread, device: device.udid },
                  });
              }}
              style={{ flex: 1, alignItems: 'center', justifyContent: 'center' }}
            >
              {!small && uri ? (
                <Image
                  source={{ uri }}
                  style={StyleSheet.absoluteFill}
                  contentFit={page ? 'cover' : 'contain'}
                  contentPosition="top"
                />
              ) : (
                <Icon name={icon} size={22} color={colors.text} />
              )}
            </Pressable>
            {!small ? (
              <View
                style={{
                  height: 36,
                  flexDirection: 'row',
                  alignItems: 'center',
                  paddingLeft: 9,
                  gap: 4,
                }}
              >
                <Text
                  numberOfLines={1}
                  style={{ flex: 1, color: colors.text, fontSize: 12, fontWeight: '600' }}
                >
                  {title}
                </Text>
                {screens.length > 1 ? (
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={t('Next preview')}
                    onPress={() => setSelection(screens[(index + 1) % screens.length]!.key)}
                    style={styles.control}
                  >
                    <Text style={{ fontSize: 11, color: colors.sub }}>
                      {index + 1}/{screens.length}
                    </Text>
                  </Pressable>
                ) : null}
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={t('Minimize preview')}
                  onPress={() => setMini(true)}
                  style={styles.control}
                >
                  <Icon name="remove" color={colors.text} size={19} />
                </Pressable>
              </View>
            ) : null}
            {!small && (page || device) ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={t('Close {name}').replace('{name}', title)}
                onPress={() =>
                  page ? void closePage(page.scope) : device && sims.hide(device.udid, true)
                }
                hitSlop={5}
                style={[
                  styles.control,
                  {
                    position: 'absolute',
                    right: 4,
                    top: 4,
                    borderRadius: 18,
                    backgroundColor: shadow,
                  },
                ]}
              >
                <Icon name="close" color={paper} size={18} />
              </Pressable>
            ) : null}
          </View>
        </View>
      ) : null}
    </View>
  );
}
const styles = StyleSheet.create({
  control: { width: 36, height: 36, alignItems: 'center', justifyContent: 'center' },
});
