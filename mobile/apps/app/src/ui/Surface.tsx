import React, { useMemo, useState } from 'react';
import { Modal, Pressable, ScrollView, View } from 'react-native';
import { Image } from 'expo-image';
import Svg, { Path } from 'react-native-svg';
import {
  A2UI,
  surfacePress,
  type Surface,
  type SurfaceNode,
  type SurfaceOptions,
  type SurfaceTone,
} from '@orochi/core';
import { haptic } from '../lib/haptics';
import { useFollow } from '../state/open';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { CodeBlock } from './Code';
import { Icon, type IconName } from './Icon';
import { Markdown, type MdContext } from './Markdown';
import { AudioRow, VideoPlayerView } from './Players';
import { Text, TextInput } from './Text';
import { hit, scrim, type Colors } from './theme';

/** A tone as ink. Only a failure is red; the rest are told apart by their words and marks. */
const ink = (colors: Colors, tone?: SurfaceTone) =>
  tone === 'danger' ? colors.dangerInk : tone && tone !== 'neutral' ? colors.text : colors.sub;

/** A2UI's icon names as this app's own. */
const ICONS: Record<string, IconName> = {
  accountCircle: 'person-circle-outline',
  add: 'add',
  arrowBack: 'arrow-back',
  arrowForward: 'arrow-forward',
  attachFile: 'attach',
  calendarToday: 'calendar-outline',
  call: 'call-outline',
  camera: 'camera-outline',
  check: 'checkmark',
  close: 'close',
  delete: 'trash-outline',
  download: 'download-outline',
  edit: 'pencil',
  event: 'calendar-outline',
  error: 'alert-circle-outline',
  fastForward: 'play-forward',
  favorite: 'heart',
  favoriteOff: 'heart-dislike-outline',
  folder: 'folder-outline',
  help: 'help-circle-outline',
  home: 'home-outline',
  info: 'information-circle-outline',
  locationOn: 'location-outline',
  lock: 'lock-closed-outline',
  lockOpen: 'lock-open-outline',
  mail: 'mail-outline',
  menu: 'menu',
  moreVert: 'ellipsis-vertical',
  moreHoriz: 'ellipsis-horizontal',
  notificationsOff: 'notifications-off-outline',
  notifications: 'notifications-outline',
  pause: 'pause',
  payment: 'card-outline',
  person: 'person-outline',
  phone: 'phone-portrait-outline',
  photo: 'image-outline',
  play: 'play',
  print: 'print-outline',
  refresh: 'refresh',
  rewind: 'play-back',
  search: 'search',
  send: 'send',
  settings: 'settings-outline',
  share: 'share-outline',
  shoppingCart: 'cart-outline',
  skipNext: 'play-skip-forward',
  skipPrevious: 'play-skip-back',
  star: 'star',
  starHalf: 'star-half',
  starOff: 'star-outline',
  stop: 'stop',
  upload: 'cloud-upload-outline',
  visibility: 'eye-outline',
  visibilityOff: 'eye-off-outline',
  volumeDown: 'volume-low',
  volumeMute: 'volume-mute',
  volumeOff: 'volume-off',
  volumeUp: 'volume-high',
  warning: 'warning-outline',
};

/** The heading variants Orochi's catalog adds to Text, which agents reach for unasked. */
const HEADING: Record<string, number> = { h1: 20, h2: 18, h3: 16, h4: 15, h5: 14 };

const JUSTIFY = {
  start: 'flex-start',
  center: 'center',
  end: 'flex-end',
  spaceBetween: 'space-between',
  spaceAround: 'space-around',
  spaceEvenly: 'space-evenly',
  stretch: 'flex-start',
} as const;
const ALIGN = {
  start: 'flex-start',
  center: 'center',
  end: 'flex-end',
  stretch: 'stretch',
} as const;

/** An ISO 8601 value as the kind of field takes it, and what to show an empty one as. */
const dateShape = (node: SurfaceNode) =>
  node.enableDate && node.enableTime
    ? { length: 16, hint: 'YYYY-MM-DDTHH:MM' }
    : node.enableTime
      ? { length: 5, hint: 'HH:MM' }
      : { length: 10, hint: 'YYYY-MM-DD' };

/**
 * A surface an agent composed in A2UI v1.0 (`surface.rs` checked it; `a2ui.js` reads it, as it
 * does in the window), drawn with this app's own components. What is entered stays here until
 * an event button sends it as the person's message; once they have said something after it
 * (`live` false) it is a record of what was offered, and only its ways to another screen
 * still work.
 */
export function SurfaceView({
  surface,
  thread,
  live,
  ctx,
  onReply,
}: {
  surface: Surface;
  thread: string;
  live: boolean;
  ctx: MdContext;
  onReply: (text: string) => Promise<void> | void;
}) {
  const { colors, t, lang } = usePrefs();
  const { client } = useSession();
  const follow = useFollow();
  // A model the agent sent anew replaces what was entered into the one before it.
  const source = useMemo(() => JSON.stringify(surface.dataModel), [surface.dataModel]);
  const [entry, setEntry] = useState({ source, data: surface.dataModel as unknown });
  const data = entry.source === source ? entry.data : surface.dataModel;
  const [sent, setSent] = useState(false);
  const [shownTab, setShownTab] = useState<Record<string, number>>({});
  const [modal, setModal] = useState<string | null>(null);
  const [width, setWidth] = useState<Record<string, number>>({});
  const open = live && !sent;
  const options: SurfaceOptions = useMemo(
    () => ({
      locale: lang,
      t: (key: string) => t(key === 'yes' ? 'Yes' : key === 'no' ? 'No' : key),
    }),
    [lang, t],
  );
  const tree = useMemo(() => A2UI.view(surface, data, options), [surface, data, options]);
  const write = (node: SurfaceNode, value: unknown) =>
    setEntry((held) => ({
      source,
      data: A2UI.set(held.source === source ? held.data : surface.dataModel, node.path!, value),
    }));

  const press = (node: SurfaceNode) => {
    haptic.tap();
    const pressed = surfacePress(surface, data, node, options);
    if (pressed.open) follow(pressed.open);
    if (!pressed.message || !open) return;
    setSent(true);
    Promise.resolve(onReply(pressed.message)).catch(() => setSent(false));
  };

  const wrong = (node: SurfaceNode) =>
    open
      ? (node.errors ?? []).map((error, n) => (
          <Text key={n} style={{ color: colors.dangerInk, fontSize: 12 }}>
            {error}
          </Text>
        ))
      : null;
  const label = (node: SurfaceNode) =>
    node.label ? <Text style={{ color: colors.sub, fontSize: 12 }}>{node.label}</Text> : null;
  const box = {
    paddingHorizontal: 10,
    paddingVertical: 8,
    borderRadius: 10,
    borderWidth: 1,
    borderColor: colors.line,
    backgroundColor: colors.bg,
    color: colors.text,
    fontSize: 15,
    opacity: open ? 1 : 0.6,
  } as const;

  const drawAll = (nodes: SurfaceNode[] | undefined) =>
    (nodes ?? []).map((child) => <React.Fragment key={child.key}>{draw(child)}</React.Fragment>);

  const draw = (node: SurfaceNode, inButton?: string): React.ReactNode => {
    const flex = typeof node.weight === 'number' ? { flex: node.weight } : null;
    switch (node.component) {
      case 'Row':
      case 'Column': {
        const row = node.component === 'Row';
        return (
          <View
            style={[
              {
                flexDirection: row ? 'row' : 'column',
                flexWrap: row ? 'wrap' : 'nowrap',
                gap: 10,
                justifyContent: JUSTIFY[node.justify as keyof typeof JUSTIFY] ?? 'flex-start',
                alignItems: ALIGN[node.align as keyof typeof ALIGN] ?? (row ? 'center' : 'stretch'),
              },
              flex,
            ]}
          >
            {(node.children ?? []).map((child) => (
              <React.Fragment key={child.key}>{draw(child, inButton)}</React.Fragment>
            ))}
          </View>
        );
      }
      case 'List':
        return node.direction === 'horizontal' ? (
          <ScrollView horizontal showsHorizontalScrollIndicator={false}>
            <View style={{ flexDirection: 'row', gap: 8 }}>{drawAll(node.children)}</View>
          </ScrollView>
        ) : (
          <View style={[{ gap: 6 }, flex]}>{drawAll(node.children)}</View>
        );
      case 'Card':
        return (
          <View
            style={[
              {
                gap: 8,
                padding: 12,
                borderRadius: 10,
                borderWidth: 1,
                borderColor: colors.line,
                backgroundColor: colors.raised,
              },
              flex,
            ]}
          >
            {drawAll(node.children)}
          </View>
        );
      case 'Tabs': {
        const tabs = node.tabs ?? [];
        const at = Math.min(shownTab[node.key] ?? 0, Math.max(0, tabs.length - 1));
        return (
          <View style={{ gap: 8 }}>
            <ScrollView horizontal showsHorizontalScrollIndicator={false}>
              <View
                accessibilityRole="tablist"
                style={{
                  flexDirection: 'row',
                  borderBottomWidth: 1,
                  borderBottomColor: colors.line,
                }}
              >
                {tabs.map((tab, n) => (
                  <Pressable
                    key={n}
                    accessibilityRole="tab"
                    accessibilityState={{ selected: n === at }}
                    onPress={() => setShownTab((held) => ({ ...held, [node.key]: n }))}
                    style={[
                      hit,
                      {
                        justifyContent: 'center',
                        paddingHorizontal: 12,
                        borderBottomWidth: 2,
                        borderBottomColor: n === at ? colors.primary : 'transparent',
                      },
                    ]}
                  >
                    <Text
                      style={{
                        color: n === at ? colors.text : colors.sub,
                        fontSize: 14,
                        fontWeight: n === at ? '600' : '400',
                      }}
                    >
                      {tab.title}
                    </Text>
                  </Pressable>
                ))}
              </View>
            </ScrollView>
            {tabs[at] ? draw(tabs[at].child) : null}
          </View>
        );
      }
      case 'Modal':
        return (
          <>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={
                node.accessibilityLabel || (node.trigger ? A2UI.words(node.trigger) : '')
              }
              onPress={() => setModal(node.key)}
            >
              {/* The trigger is drawn, not pressed: the press anywhere on it opens. */}
              <View pointerEvents="none">{node.trigger ? draw(node.trigger) : null}</View>
            </Pressable>
            <Modal
              transparent
              animationType="fade"
              visible={modal === node.key}
              onRequestClose={() => setModal(null)}
            >
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={t('Close')}
                onPress={() => setModal(null)}
                style={{ flex: 1, justifyContent: 'center', padding: 20, backgroundColor: scrim }}
              >
                <View
                  onStartShouldSetResponder={() => true}
                  style={{
                    gap: 10,
                    padding: 16,
                    borderRadius: 14,
                    borderWidth: 1,
                    borderColor: colors.line,
                    backgroundColor: colors.card,
                  }}
                >
                  <ScrollView style={{ maxHeight: 480 }}>
                    {node.content ? draw(node.content) : null}
                  </ScrollView>
                  <Pressable
                    accessibilityRole="button"
                    onPress={() => setModal(null)}
                    style={[hit, { alignSelf: 'flex-end', justifyContent: 'center' }]}
                  >
                    <Text style={{ color: colors.text, fontSize: 15, fontWeight: '600' }}>
                      {t('Close')}
                    </Text>
                  </Pressable>
                </View>
              </Pressable>
            </Modal>
          </>
        );
      case 'Divider':
        return node.axis === 'vertical' ? (
          <View style={{ width: 1, alignSelf: 'stretch', backgroundColor: colors.line }} />
        ) : (
          <View style={{ height: 1, backgroundColor: colors.line }} />
        );
      case 'Text':
        if (inButton)
          return (
            <Text style={{ color: inButton, fontSize: 15, fontWeight: '600' }}>{node.text}</Text>
          );
        if (node.variant === 'caption')
          return (
            <Text selectable style={[{ color: colors.sub, fontSize: 12 }, flex]}>
              {node.text}
            </Text>
          );
        if (node.variant && node.variant in HEADING)
          return (
            <Text
              selectable
              accessibilityRole="header"
              style={[
                { color: colors.text, fontSize: HEADING[node.variant], fontWeight: '700' },
                flex,
              ]}
            >
              {node.text}
            </Text>
          );
        return <Markdown text={node.text ?? ''} ctx={ctx} size={15} />;
      case 'Icon': {
        const color = inButton ?? colors.text;
        if (node.svgPath)
          return (
            <Svg width={20} height={20} viewBox="0 0 24 24">
              <Path d={node.svgPath} fill={color} />
            </Svg>
          );
        return <Icon name={ICONS[node.name ?? ''] ?? 'ellipse-outline'} size={20} color={color} />;
      }
      case 'Image':
      case 'Video':
      case 'AudioPlayer': {
        const url = node.media && client ? client.mediaUrl(thread, node.media.sha) : null;
        if (!url)
          return (
            <Text style={{ color: colors.sub, fontSize: 13 }}>
              {node.description || t('no longer kept')}
            </Text>
          );
        if (node.component === 'AudioPlayer')
          return <AudioRow url={url} name={node.description || node.media!.name} />;
        if (node.component === 'Video')
          return (
            <View style={{ height: 200, borderRadius: 10, overflow: 'hidden' }}>
              <VideoPlayerView url={url} active={false} />
            </View>
          );
        const small = node.variant === 'icon' ? 24 : node.variant === 'avatar' ? 40 : null;
        return (
          <Image
            source={{ uri: url }}
            accessibilityLabel={node.description || node.media!.name}
            contentFit={
              node.fit === 'cover' ? 'cover' : node.fit === 'scaleDown' ? 'scale-down' : 'contain'
            }
            style={
              small
                ? { width: small, height: small, borderRadius: node.variant === 'avatar' ? 20 : 4 }
                : {
                    width: '100%',
                    height: node.variant === 'smallFeature' ? 96 : 200,
                    borderRadius: 10,
                  }
            }
          />
        );
      }
      case 'Button': {
        const goes = Boolean((node.action as { functionCall?: unknown } | undefined)?.functionCall);
        const primary = node.variant === 'primary';
        const held = (node.errors ?? []).length > 0;
        const off = (!goes && !open) || held;
        const color = primary ? colors.onPrimary : colors.text;
        return (
          <View style={[{ gap: 4 }, flex]}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={node.accessibilityLabel || node.label}
              accessibilityState={{ disabled: off }}
              disabled={off}
              onPress={() => press(node)}
              style={({ pressed }) => [
                hit,
                {
                  flexDirection: 'row',
                  alignItems: 'center',
                  justifyContent: 'center',
                  gap: 6,
                  paddingHorizontal: 14,
                  borderRadius: 10,
                  borderWidth: node.variant === 'borderless' ? 0 : 1,
                  borderColor: primary ? colors.primary : colors.line,
                  backgroundColor: primary ? colors.primary : 'transparent',
                  opacity: off ? 0.45 : pressed ? 0.6 : 1,
                },
              ]}
            >
              {(node.children ?? []).map((child) => (
                <React.Fragment key={child.key}>{draw(child, color)}</React.Fragment>
              ))}
              {goes ? <Icon name="chevron-forward" size={14} color={color} /> : null}
            </Pressable>
            {held ? wrong(node) : null}
          </View>
        );
      }
      case 'TextField': {
        const long = node.variant === 'longText';
        return (
          <View style={[{ gap: 4 }, flex]}>
            {label(node)}
            <TextInput
              accessibilityLabel={node.accessibilityLabel || node.label}
              editable={open}
              multiline={long}
              secureTextEntry={node.variant === 'obscured'}
              keyboardType={node.variant === 'number' ? 'decimal-pad' : 'default'}
              value={String(node.value ?? '')}
              placeholder={node.placeholder}
              placeholderTextColor={colors.muted}
              onChangeText={(value) => write(node, value)}
              style={[
                box,
                { minHeight: long ? 80 : 44, textAlignVertical: long ? 'top' : 'center' },
              ]}
            />
            {wrong(node)}
          </View>
        );
      }
      case 'CheckBox': {
        const on = node.value === true;
        return (
          <View style={{ gap: 4 }}>
            <Pressable
              accessibilityRole="checkbox"
              accessibilityState={{ checked: on, disabled: !open }}
              disabled={!open}
              onPress={() => write(node, !on)}
              style={[hit, { flexDirection: 'row', gap: 10, alignItems: 'center' }]}
            >
              <Icon
                name={on ? 'checkbox' : 'square-outline'}
                size={22}
                color={open ? colors.text : colors.muted}
              />
              <Text style={{ flex: 1, color: colors.text, fontSize: 15 }}>{node.label}</Text>
            </Pressable>
            {wrong(node)}
          </View>
        );
      }
      case 'ChoicePicker': {
        const chosen = (node.value as string[]) ?? [];
        const many = node.variant === 'multipleSelection';
        const chips = node.displayStyle === 'chips';
        return (
          <View style={[{ gap: 6 }, flex]}>
            {label(node)}
            <View style={chips ? { flexDirection: 'row', flexWrap: 'wrap', gap: 8 } : { gap: 2 }}>
              {(node.options ?? []).map((option) => {
                const on = chosen.includes(option.value);
                const next = many
                  ? on
                    ? chosen.filter((one) => one !== option.value)
                    : [...chosen, option.value]
                  : [option.value];
                return (
                  <Pressable
                    key={option.value}
                    accessibilityRole={many ? 'checkbox' : 'radio'}
                    accessibilityState={{ checked: on, disabled: !open }}
                    disabled={!open}
                    onPress={() => write(node, next)}
                    style={[
                      hit,
                      chips
                        ? {
                            justifyContent: 'center',
                            paddingHorizontal: 14,
                            borderRadius: 999,
                            borderWidth: 1,
                            borderColor: on ? colors.primary : colors.line,
                            backgroundColor: on ? colors.primary : 'transparent',
                          }
                        : { flexDirection: 'row', alignItems: 'center', gap: 10 },
                      { opacity: open ? 1 : 0.6 },
                    ]}
                  >
                    {chips ? null : (
                      <Icon
                        name={
                          many
                            ? on
                              ? 'checkbox'
                              : 'square-outline'
                            : on
                              ? 'radio-button-on'
                              : 'radio-button-off'
                        }
                        size={22}
                        color={open ? colors.text : colors.muted}
                      />
                    )}
                    <Text
                      style={{
                        color: chips && on ? colors.onPrimary : colors.text,
                        fontSize: chips ? 14 : 15,
                      }}
                    >
                      {option.label}
                    </Text>
                  </Pressable>
                );
              })}
            </View>
            {wrong(node)}
          </View>
        );
      }
      case 'Slider': {
        const min = Number(node.min) || 0;
        const max = Number(node.max) || 0;
        const value = Number(node.value) || 0;
        const span = max - min || 1;
        const step = node.steps ? span / node.steps : span / 100;
        const track = width[node.key] ?? 0;
        const to = (x: number) => {
          if (!open || !track) return;
          const raw = min + (Math.min(track, Math.max(0, x)) / track) * span;
          write(node, Math.round(Math.round((raw - min) / step) * step * 1e6) / 1e6 + min);
        };
        const nudge = (by: number) => write(node, Math.min(max, Math.max(min, value + by * step)));
        return (
          <View style={[{ gap: 4 }, flex]}>
            <View style={{ flexDirection: 'row', justifyContent: 'space-between' }}>
              {label(node) ?? <View />}
              <Text style={{ color: colors.sub, fontSize: 12, fontVariant: ['tabular-nums'] }}>
                {String(value)}
              </Text>
            </View>
            <View
              accessible
              accessibilityRole="adjustable"
              accessibilityLabel={node.accessibilityLabel || node.label}
              accessibilityValue={{ min, max, now: value }}
              accessibilityActions={[{ name: 'increment' }, { name: 'decrement' }]}
              onAccessibilityAction={(event) =>
                open && nudge(event.nativeEvent.actionName === 'increment' ? 1 : -1)
              }
              onLayout={(event) => {
                const measured = event.nativeEvent.layout.width;
                setWidth((held) =>
                  held[node.key] === measured ? held : { ...held, [node.key]: measured },
                );
              }}
              onStartShouldSetResponder={() => open}
              onMoveShouldSetResponder={() => open}
              onResponderGrant={(event) => to(event.nativeEvent.locationX)}
              onResponderMove={(event) => to(event.nativeEvent.locationX)}
              style={{ height: 44, justifyContent: 'center', opacity: open ? 1 : 0.6 }}
            >
              <View style={{ height: 6, borderRadius: 3, backgroundColor: colors.line }}>
                <View
                  style={{
                    width: `${((value - min) / span) * 100}%`,
                    height: 6,
                    borderRadius: 3,
                    backgroundColor: colors.primary,
                  }}
                />
              </View>
              <View
                pointerEvents="none"
                style={{
                  position: 'absolute',
                  left: Math.max(0, ((value - min) / span) * track - 11),
                  width: 22,
                  height: 22,
                  borderRadius: 11,
                  borderWidth: 1,
                  borderColor: colors.line,
                  backgroundColor: colors.card,
                }}
              />
            </View>
            {wrong(node)}
          </View>
        );
      }
      case 'DateTimeInput': {
        const shape = dateShape(node);
        const text = String(node.value ?? '');
        return (
          <View style={[{ gap: 4 }, flex]}>
            {label(node)}
            <TextInput
              accessibilityLabel={node.accessibilityLabel || node.label}
              editable={open}
              autoCapitalize="characters"
              autoCorrect={false}
              keyboardType="numbers-and-punctuation"
              maxLength={shape.length}
              value={
                shape.length === 5 && text.includes('T')
                  ? text.slice(11, 16)
                  : text.slice(0, shape.length)
              }
              placeholder={shape.hint}
              placeholderTextColor={colors.muted}
              onChangeText={(value) => write(node, value)}
              style={[box, { minHeight: 44, fontVariant: ['tabular-nums'] }]}
            />
            {wrong(node)}
          </View>
        );
      }
      case 'Code':
        return <CodeBlock text={node.text ?? ''} lang={node.language ?? ''} />;
      case 'Badge':
        return (
          <View
            style={{
              alignSelf: 'flex-start',
              paddingHorizontal: 9,
              paddingVertical: 2,
              borderRadius: 999,
              borderWidth: 1,
              borderColor: node.tone === 'danger' ? colors.danger : colors.line,
            }}
          >
            <Text style={{ color: ink(colors, node.tone), fontSize: 12, fontWeight: '600' }}>
              {node.text}
            </Text>
          </View>
        );
      case 'Stat':
        return (
          <View style={[{ flexGrow: 1, minWidth: 88 }, flex]}>
            <Text
              style={{
                color: node.tone === 'danger' ? colors.dangerInk : colors.text,
                fontSize: 22,
                fontWeight: '700',
                fontVariant: ['tabular-nums'],
              }}
            >
              {String(node.value ?? '')}
            </Text>
            <Text style={{ color: colors.sub, fontSize: 12 }}>{node.label}</Text>
          </View>
        );
      case 'Progress': {
        const percent = Math.round((Number(node.value) || 0) * 100);
        return (
          <View
            accessibilityRole="progressbar"
            accessibilityValue={{ min: 0, max: 100, now: percent }}
            accessibilityLabel={node.label}
            style={[{ gap: 4 }, flex]}
          >
            <View style={{ flexDirection: 'row', justifyContent: 'space-between' }}>
              <Text style={{ color: colors.text, fontSize: 13 }}>{node.label ?? ''}</Text>
              <Text style={{ color: colors.sub, fontSize: 13, fontVariant: ['tabular-nums'] }}>
                {percent}%
              </Text>
            </View>
            <View style={{ height: 6, borderRadius: 3, backgroundColor: colors.line }}>
              <View
                style={{
                  width: `${percent}%`,
                  height: 6,
                  borderRadius: 3,
                  backgroundColor: colors.primary,
                }}
              />
            </View>
          </View>
        );
      }
      case 'Steps':
        return (
          <View style={{ gap: 6 }}>
            {(node.items ?? []).map((step, n) => (
              <View key={n} style={{ flexDirection: 'row', gap: 8, alignItems: 'flex-start' }}>
                <Icon
                  name={
                    step.state === 'done'
                      ? 'checkmark-circle'
                      : step.state === 'failed'
                        ? 'close-circle'
                        : step.state === 'active'
                          ? 'ellipse'
                          : 'ellipse-outline'
                  }
                  size={16}
                  color={
                    step.state === 'failed'
                      ? colors.dangerInk
                      : step.state === 'todo'
                        ? colors.muted
                        : colors.text
                  }
                />
                <Text
                  selectable
                  style={{
                    flex: 1,
                    fontSize: 15,
                    color: step.state === 'todo' ? colors.sub : colors.text,
                    fontWeight: step.state === 'active' ? '600' : '400',
                  }}
                >
                  {step.text}
                </Text>
              </View>
            ))}
          </View>
        );
      case 'Table': {
        const columns = node.columns ?? [];
        // A narrow screen scrolls a wide table sideways rather than crushing its columns.
        return (
          <ScrollView horizontal showsHorizontalScrollIndicator={false}>
            <View>
              {[columns, ...(node.rows ?? [])].map((cells, r) => (
                <View
                  key={r}
                  style={{
                    flexDirection: 'row',
                    borderBottomWidth: 1,
                    borderBottomColor: colors.line,
                  }}
                >
                  {cells.map((cell, c) => (
                    <Text
                      key={c}
                      selectable
                      style={{
                        width: columns.length <= 2 ? 150 : 120,
                        paddingVertical: 6,
                        paddingRight: 10,
                        fontSize: r === 0 ? 12 : 14,
                        color: r === 0 ? colors.sub : colors.text,
                      }}
                    >
                      {cell}
                    </Text>
                  ))}
                </View>
              ))}
            </View>
          </ScrollView>
        );
      }
      // A component a newer desktop checked and this app does not know: its words, plainly.
      default:
        return node.text ? (
          <Text selectable style={{ color: colors.text, fontSize: 15 }}>
            {node.text}
          </Text>
        ) : null;
    }
  };

  if (!tree) return null;
  return (
    <View
      style={{
        marginVertical: 6,
        padding: 14,
        gap: 10,
        borderRadius: 12,
        borderWidth: 1,
        borderColor: colors.line,
        backgroundColor: colors.card,
        opacity: live ? 1 : 0.9,
      }}
    >
      {draw(tree)}
    </View>
  );
}
