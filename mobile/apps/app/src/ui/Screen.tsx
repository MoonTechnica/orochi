import React from 'react';
import { Pressable, Text, View } from 'react-native';
import { useRouter } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';

export const HEADER = 52;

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

export function Empty({ text }: { text: string }) {
  const { colors } = usePrefs();
  return (
    <View style={{ padding: 32, alignItems: 'center' }}>
      <Text style={{ color: colors.sub }}>{text}</Text>
    </View>
  );
}
