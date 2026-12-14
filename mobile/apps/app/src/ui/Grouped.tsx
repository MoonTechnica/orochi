import React, { useRef, useState } from 'react';
import { haptic } from '../lib/haptics';
import { Modal, Pressable, useWindowDimensions, View } from 'react-native';
import { Text } from './Text';
import { usePrefs } from '../state/prefs';
import { Icon, type IconName } from './Icon';
import { radius, shadow } from './theme';

/** Inset from the card's edge to a row's content, and to a separator after a leading icon. */
export const INSET = 14;
const TILE = 30;
export const ICON_INSET = INSET + TILE + 12;

/** A titled group of rows on one card, with an optional note under it (the iOS settings shape). */
export function Section({
  title,
  footer,
  children,
  testID,
}: {
  title?: string;
  footer?: React.ReactNode;
  children: React.ReactNode;
  testID?: string;
}) {
  const { colors } = usePrefs();
  return (
    <View testID={testID} style={{ marginBottom: 28 }}>
      {title ? (
        <Text
          accessibilityRole="header"
          style={{
            color: colors.sub,
            fontSize: 13,
            fontWeight: '600',
            letterSpacing: 0.4,
            textTransform: 'uppercase',
            marginLeft: INSET,
            marginBottom: 8,
          }}
        >
          {title}
        </Text>
      ) : null}
      <View
        style={{
          backgroundColor: colors.card,
          borderRadius: radius.card,
          borderWidth: 1,
          borderColor: colors.line,
          overflow: 'hidden',
        }}
      >
        {children}
      </View>
      {footer ? (
        typeof footer === 'string' ? (
          <Text
            style={{
              color: colors.sub,
              fontSize: 13,
              lineHeight: 18,
              marginHorizontal: INSET,
              marginTop: 8,
            }}
          >
            {footer}
          </Text>
        ) : (
          <View style={{ marginHorizontal: INSET, marginTop: 8 }}>{footer}</View>
        )
      ) : null}
    </View>
  );
}

/** A hairline between two rows, starting where the text does. */
export function Separator({ inset = INSET }: { inset?: number }) {
  const { colors } = usePrefs();
  return <View style={{ height: 1, marginLeft: inset, backgroundColor: colors.line }} />;
}

/** An icon on a small filled tile, the leading mark of a row. */
export function IconTile({ name, inverted }: { name: IconName; inverted?: boolean }) {
  const { colors } = usePrefs();
  return (
    <View
      aria-hidden
      style={{
        width: TILE,
        height: TILE,
        borderRadius: 8,
        alignItems: 'center',
        justifyContent: 'center',
        backgroundColor: inverted ? colors.primary : colors.raised,
      }}
    >
      <Icon name={name} size={17} color={inverted ? colors.onPrimary : colors.text} />
    </View>
  );
}

/**
 * One row: a leading icon, a label, and on the right a value, a control or a mark. It is a
 * button only when it has `onPress`.
 */
export function Row({
  icon,
  label,
  detail,
  value,
  right,
  onPress,
  selected,
  testID,
  accessibilityLabel,
}: {
  icon?: IconName;
  label: string;
  detail?: string;
  value?: string;
  right?: React.ReactNode;
  onPress?: () => void;
  selected?: boolean;
  testID?: string;
  accessibilityLabel?: string;
}) {
  const { colors } = usePrefs();
  const content = (pressed: boolean) => (
    <View
      style={{
        minHeight: 52,
        flexDirection: 'row',
        alignItems: 'center',
        gap: 12,
        paddingHorizontal: INSET,
        paddingVertical: 10,
        backgroundColor: pressed ? colors.raised : 'transparent',
      }}
    >
      {icon ? <IconTile name={icon} /> : null}
      <View style={{ flex: 1, gap: 2 }}>
        <Text
          style={{
            color: colors.text,
            fontSize: 16,
            fontWeight: selected ? '600' : '400',
          }}
        >
          {label}
        </Text>
        {detail ? (
          <Text style={{ color: colors.sub, fontSize: 13, lineHeight: 18 }}>{detail}</Text>
        ) : null}
      </View>
      {value ? (
        <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 16, flexShrink: 1 }}>
          {value}
        </Text>
      ) : null}
      {right}
      {selected ? (
        <View aria-hidden>
          <Icon name="checkmark" size={20} color={colors.text} />
        </View>
      ) : null}
    </View>
  );
  if (!onPress) {
    return (
      <View testID={testID} accessibilityLabel={accessibilityLabel}>
        {content(false)}
      </View>
    );
  }
  return (
    <Pressable
      testID={testID}
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel ?? label}
      accessibilityState={selected === undefined ? undefined : { selected }}
    >
      {({ pressed }) => content(pressed)}
    </Pressable>
  );
}

export interface Choice<T extends string> {
  value: T;
  label: string;
}

const MENU_WIDTH = 220;
const OPTION = 48;

/**
 * A row whose value is one of a few choices, picked from a menu that drops down from the row
 * (below it, or above where the screen has no room).
 */
export function Select<T extends string>({
  icon,
  label,
  value,
  choices,
  onChange,
  testID,
}: {
  icon?: IconName;
  label: string;
  value: T;
  choices: Choice<T>[];
  onChange: (value: T) => void;
  testID?: string;
}) {
  const { colors, t } = usePrefs();
  const window = useWindowDimensions();
  const anchor = useRef<React.ComponentRef<typeof View>>(null);
  const [menu, setMenu] = useState<{ top: number; right: number } | null>(null);
  const current = choices.find((c) => c.value === value);

  const open = () =>
    anchor.current?.measureInWindow((x: number, y: number, width: number, height: number) => {
      const tall = choices.length * OPTION + 12;
      const below = y + height + 4;
      const top = below + tall > window.height - 16 ? Math.max(16, y - tall - 4) : below;
      setMenu({ top, right: Math.max(16, window.width - (x + width) + 8) });
    });

  return (
    <View ref={anchor} collapsable={false}>
      <Pressable
        testID={testID}
        onPress={open}
        accessibilityRole="button"
        accessibilityLabel={`${label}, ${current?.label ?? ''}`}
        accessibilityState={{ expanded: !!menu }}
      >
        {({ pressed }) => (
          <View
            style={{
              minHeight: 52,
              flexDirection: 'row',
              alignItems: 'center',
              gap: 12,
              paddingHorizontal: INSET,
              paddingVertical: 10,
              backgroundColor: pressed || menu ? colors.raised : 'transparent',
            }}
          >
            {icon ? <IconTile name={icon} /> : null}
            <Text style={{ flex: 1, color: colors.text, fontSize: 16 }}>{label}</Text>
            <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 16, flexShrink: 1 }}>
              {current?.label}
            </Text>
            <View aria-hidden>
              <Icon name="chevron-expand" size={16} color={colors.sub} />
            </View>
          </View>
        )}
      </Pressable>
      <Modal visible={!!menu} transparent animationType="fade" onRequestClose={() => setMenu(null)}>
        <Pressable
          style={{ flex: 1 }}
          onPress={() => setMenu(null)}
          accessibilityRole="button"
          accessibilityLabel={t('Close menu')}
        />
        {menu ? (
          <View
            accessibilityViewIsModal
            accessibilityRole="menu"
            style={{
              position: 'absolute',
              top: menu.top,
              right: menu.right,
              width: MENU_WIDTH,
              paddingVertical: 6,
              borderRadius: radius.card,
              borderWidth: 1,
              borderColor: colors.line,
              backgroundColor: colors.card,
              shadowColor: shadow,
              shadowOpacity: 0.18,
              shadowRadius: 18,
              shadowOffset: { width: 0, height: 8 },
              elevation: 8,
            }}
          >
            {choices.map((c) => {
              const selected = c.value === value;
              return (
                <Pressable
                  key={c.value}
                  accessibilityRole="menuitem"
                  accessibilityState={{ selected }}
                  accessibilityLabel={c.label}
                  onPress={() => {
                    setMenu(null);
                    if (selected) return;
                    haptic.select();
                    onChange(c.value);
                  }}
                  style={({ pressed }) => ({
                    minHeight: OPTION,
                    flexDirection: 'row',
                    alignItems: 'center',
                    gap: 10,
                    paddingHorizontal: INSET,
                    backgroundColor: pressed ? colors.raised : 'transparent',
                  })}
                >
                  <View aria-hidden style={{ width: 20 }}>
                    {selected ? <Icon name="checkmark" size={18} color={colors.text} /> : null}
                  </View>
                  <Text
                    style={{
                      color: colors.text,
                      fontSize: 16,
                      fontWeight: selected ? '600' : '400',
                    }}
                  >
                    {c.label}
                  </Text>
                </Pressable>
              );
            })}
          </View>
        ) : null}
      </Modal>
    </View>
  );
}
