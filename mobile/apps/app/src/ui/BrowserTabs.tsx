import React from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { pageName, usePages } from '../lib/live';
import { useRouter } from 'expo-router';
import { useTabScope, useTabs } from '../state/tabs';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';
import { Text } from './Text';

// Every conversation page appears in the same strip, regardless of who opened it.
export function BrowserTabs({
  thread,
  current,
  tab,
  onMine,
  onAgent,
}: {
  thread: string;
  /** The agent whose page is shown, or null for the person's own. */
  current: string | null;
  tab?: string;
  onMine: () => void;
  onAgent: (scope: string) => void;
}) {
  const { t, colors } = usePrefs();
  const { pages } = usePages(thread, 3000);
  const router = useRouter();
  const mine = useTabs(useTabScope(thread)).filter((t) => t.kind === 'browser');
  if (!pages?.length && current === null && mine.length < 2) return null;
  const chip = (
    key: string,
    label: string,
    icon: 'globe-outline',
    selected: boolean,
    onPress: () => void,
    hint?: string,
  ) => (
    <Pressable
      key={key}
      accessibilityRole="tab"
      accessibilityState={{ selected }}
      accessibilityLabel={hint ? `${label}, ${hint}` : label}
      hitSlop={{ top: 8, bottom: 8 }}
      onPress={onPress}
      style={{
        flexDirection: 'row',
        alignItems: 'center',
        gap: 6,
        minHeight: 32,
        paddingHorizontal: 12,
        borderRadius: 16,
        borderWidth: 1,
        borderColor: selected ? colors.text : colors.line,
        backgroundColor: selected ? colors.raised : 'transparent',
      }}
    >
      <Icon name={icon} size={14} color={selected ? colors.text : colors.sub} />
      <Text
        numberOfLines={1}
        style={{
          color: selected ? colors.text : colors.sub,
          fontWeight: selected ? '600' : '400',
          maxWidth: 180,
        }}
      >
        {label}
      </Text>
    </Pressable>
  );
  return (
    <View
      style={{ backgroundColor: colors.card, borderBottomWidth: 1, borderBottomColor: colors.line }}
    >
      <ScrollView
        horizontal
        keyboardShouldPersistTaps="always"
        showsHorizontalScrollIndicator={false}
        contentContainerStyle={{ gap: 6, paddingHorizontal: 10, paddingVertical: 8 }}
      >
        {mine.length
          ? mine.map((item) =>
              chip(
                item.id,
                [item.title || item.detail || t('Browser'), item.n].filter(Boolean).join(' · '),
                'globe-outline',
                !current && item.id === tab,
                () => {
                  if (current || item.id !== tab)
                    router.replace({ pathname: '/viewer/web', params: { thread, tab: item.id } });
                },
              ),
            )
          : chip('mine', t('New tab'), 'globe-outline', current === null, onMine)}
        {(pages ?? []).map((p) =>
          chip(p.scope, pageName(p), 'globe-outline', p.scope === current, () => onAgent(p.scope)),
        )}
      </ScrollView>
    </View>
  );
}
