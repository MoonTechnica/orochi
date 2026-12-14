import React, { useContext, useMemo } from 'react';
import { Pressable, View, useWindowDimensions } from 'react-native';
import { Text } from './Text';
import { useRouter } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../state/prefs';
import { ConnectionBanner, WorkspaceScreens } from './Feedback';
import { Icon, type IconName } from './Icon';

export const HEADER = 52;

/** Reading width: past it a line is too long to read and a row too wide to scan. */
export const CONTENT_MAX = 760;

/**
 * Style for a list's content on a wide screen (a tablet, a phone on its side, a window): the
 * column stays `CONTENT_MAX` wide and centred. Nothing on a phone held upright.
 */
export function useWide(max = CONTENT_MAX) {
  const { width } = useWindowDimensions();
  return useMemo(
    () => (width > max ? ({ width: '100%', maxWidth: max, alignSelf: 'center' } as const) : {}),
    [width, max],
  );
}

/** A header of our own: safe-area aware, with a back button sized for a thumb. */
export function Header({
  title,
  subtitle,
  right,
  portrait,
  back = true,
  safeArea = true,
  onTitlePress,
  titleHint,
}: {
  title: string;
  subtitle?: string;
  right?: React.ReactNode;
  portrait?: React.ReactNode;
  back?: boolean;
  safeArea?: boolean;
  /** The title opens something (a conversation's details). */
  onTitlePress?: () => void;
  titleHint?: string;
}) {
  const { colors, t } = usePrefs();
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const workspace = useContext(WorkspaceScreens);
  return (
    <View
      style={{
        paddingTop: safeArea ? insets.top : 0,
        backgroundColor: colors.card,
        borderBottomWidth: 1,
        borderBottomColor: colors.line,
      }}
    >
      <View
        style={{ height: HEADER, flexDirection: 'row', alignItems: 'center', paddingHorizontal: 4 }}
      >
        {back ? (
          <Pressable
            onPress={() => (router.canGoBack() ? router.back() : router.replace('/'))}
            accessibilityRole="button"
            accessibilityLabel={t('Back')}
            style={{ width: 44, height: 44, alignItems: 'center', justifyContent: 'center' }}
          >
            <Icon name="chevron-back" size={26} color={colors.text} />
          </Pressable>
        ) : (
          <View style={{ width: 12 }} />
        )}
        {portrait ? <View style={{ marginRight: 7 }}>{portrait}</View> : null}
        <TitleArea onPress={onTitlePress} hint={titleHint}>
          <Text
            accessibilityRole="header"
            numberOfLines={1}
            style={{ color: colors.text, fontSize: 18, fontWeight: '700' }}
          >
            {title}
          </Text>
          {subtitle ? (
            <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12 }}>
              {subtitle}
            </Text>
          ) : null}
        </TitleArea>
        {right}
      </View>
      {workspace ? <ConnectionBanner /> : null}
    </View>
  );
}

/** A title that opens something is a button; any other is plain text. */
function TitleArea({
  onPress,
  hint,
  children,
}: {
  onPress?: () => void;
  hint?: string;
  children: React.ReactNode;
}) {
  const style = { flex: 1, alignSelf: 'stretch', justifyContent: 'center' } as const;
  if (!onPress) return <View style={style}>{children}</View>;
  return (
    <Pressable
      style={style}
      onPress={onPress}
      accessibilityRole="button"
      accessibilityHint={hint}
      testID="header-title"
    >
      {children}
    </Pressable>
  );
}

export function HeaderButton({
  icon,
  label,
  onPress,
  badge,
  testID,
}: {
  icon: React.ComponentProps<typeof Icon>['name'];
  label: string;
  onPress: () => void;
  badge?: number;
  testID?: string;
}) {
  const { colors } = usePrefs();
  return (
    <Pressable
      testID={testID}
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={label}
      style={{ width: 44, height: 44, alignItems: 'center', justifyContent: 'center' }}
    >
      <Icon name={icon} size={24} color={colors.text} />
      {badge ? (
        <View
          style={{
            position: 'absolute',
            top: 4,
            right: 2,
            minWidth: 16,
            height: 16,
            borderRadius: 8,
            backgroundColor: colors.attention,
            alignItems: 'center',
            justifyContent: 'center',
            paddingHorizontal: 3,
          }}
        >
          <Text style={{ color: colors.onPrimary, fontSize: 10, fontWeight: '700' }}>{badge}</Text>
        </View>
      ) : null}
    </Pressable>
  );
}

/**
 * A list with nothing in it: one sentence saying so, a mark where the screen would otherwise be
 * blank, and at most one thing to do about it.
 */
export function Empty({
  text,
  icon,
  action,
}: {
  text: string;
  icon?: IconName;
  action?: { label: string; onPress: () => void; testID?: string };
}) {
  const { colors } = usePrefs();
  return (
    <View testID="empty-state" style={{ padding: 32, alignItems: 'center', gap: 10 }}>
      {icon ? (
        <View
          aria-hidden
          style={{
            width: 52,
            height: 52,
            borderRadius: 26,
            alignItems: 'center',
            justifyContent: 'center',
            backgroundColor: colors.raised,
          }}
        >
          <Icon name={icon} size={24} color={colors.sub} />
        </View>
      ) : null}
      <Text style={{ color: colors.sub, textAlign: 'center', fontSize: 14, lineHeight: 20 }}>
        {text}
      </Text>
      {action ? (
        <Pressable
          onPress={action.onPress}
          accessibilityRole="button"
          accessibilityLabel={action.label}
          testID={action.testID}
          style={({ pressed }) => ({
            marginTop: 4,
            minHeight: 44,
            paddingHorizontal: 18,
            borderRadius: 10,
            borderWidth: 1,
            borderColor: colors.line,
            backgroundColor: pressed ? colors.raised : colors.card,
            alignItems: 'center',
            justifyContent: 'center',
          })}
        >
          <Text style={{ color: colors.text, fontSize: 14, fontWeight: '700' }}>
            {action.label}
          </Text>
        </Pressable>
      ) : null}
    </View>
  );
}
