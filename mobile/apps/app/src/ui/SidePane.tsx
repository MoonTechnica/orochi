import React, { useMemo } from 'react';
import { Pressable, SectionList, View } from 'react-native';
import { useRouter } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { STATE_LABELS, listSections, needsYou, projectConversations, since } from '@orochi/core';
import { haptic } from '../lib/haptics';
import { useData } from '../state/data';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { HEADER } from './Screen';
import { Text } from './Text';

/** From this width a conversation is drawn beside the list it came from. */
export const TWO_PANE_MIN = 900;
export const SIDE_PANE = 320;

/**
 * The conversations of the desktop, beside the one that is open, on a screen wide enough for
 * both (a tablet, a window). A plain list on purpose: search, filters and the row menu stay on
 * the Conversations tab, which Back still returns to.
 */
export function SidePane({ current }: { current: string | null }) {
  const { colors, t } = usePrefs();
  const { projects, residents, staleSince, loaded } = useData();
  const { active, titleOf } = useSession();
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const sections = useMemo(
    () =>
      listSections(projectConversations(projects, residents))
        .filter((section) => section.threads.length)
        .map((section) => ({
          key: section.id,
          title: section.kind === 'pinned' ? 'Pinned' : section.title,
          pinned: section.kind === 'pinned',
          data: section.threads,
        })),
    [projects, residents],
  );
  // The phone's own record of the list is the past: no state is drawn from it.
  const past = !loaded && staleSince !== null;
  return (
    <View
      testID="side-pane"
      style={{
        width: SIDE_PANE,
        paddingTop: insets.top,
        paddingLeft: insets.left,
        backgroundColor: colors.card,
        borderRightWidth: 1,
        borderRightColor: colors.line,
      }}
    >
      <View style={{ height: HEADER, justifyContent: 'center', paddingHorizontal: 16 }}>
        <Text
          accessibilityRole="header"
          numberOfLines={1}
          style={{ color: colors.text, fontSize: 18, fontWeight: '700' }}
        >
          {t('Conversations')}
        </Text>
        {active ? (
          <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12 }}>
            {titleOf(active)}
          </Text>
        ) : null}
      </View>
      <SectionList
        sections={sections}
        keyExtractor={(thread) => thread.id}
        stickySectionHeadersEnabled={false}
        contentContainerStyle={{ paddingBottom: insets.bottom + 16 }}
        renderSectionHeader={({ section }) => (
          <Text
            accessibilityRole="header"
            numberOfLines={1}
            style={{
              color: colors.sub,
              fontSize: 12,
              fontWeight: '700',
              textTransform: 'uppercase',
              paddingHorizontal: 16,
              paddingTop: 14,
              paddingBottom: 4,
              borderTopWidth: 1,
              borderTopColor: colors.line,
            }}
          >
            {section.pinned ? t('Pinned') : section.title}
          </Text>
        )}
        renderItem={({ item }) => {
          const selected = item.id === current;
          const title = item.title || t('New conversation');
          const waits = !past && needsYou(item);
          const state = past
            ? since(item.updated_at)
            : `${t(waits ? 'Needs you' : STATE_LABELS[item.status])} · ${since(item.updated_at)}`;
          return (
            <Pressable
              testID={`pane-${item.id}`}
              accessibilityRole="button"
              accessibilityLabel={`${title}, ${state}`}
              accessibilityState={{ selected }}
              aria-selected={selected}
              onPress={() => {
                if (selected) return;
                haptic.select();
                router.replace({ pathname: '/thread/[id]', params: { id: item.id } });
              }}
              style={({ pressed }) => ({
                minHeight: 56,
                paddingVertical: 8,
                paddingLeft: 13,
                paddingRight: 16,
                justifyContent: 'center',
                gap: 2,
                borderLeftWidth: 3,
                borderLeftColor: selected ? colors.text : 'transparent',
                backgroundColor: selected || pressed ? colors.raised : 'transparent',
              })}
            >
              <View style={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
                <Text
                  numberOfLines={1}
                  style={{
                    flex: 1,
                    color: colors.text,
                    fontSize: 15,
                    fontWeight: selected || waits ? '700' : '500',
                  }}
                >
                  {title}
                </Text>
                {waits ? (
                  <View
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: 4,
                      backgroundColor: colors.attention,
                    }}
                  />
                ) : null}
              </View>
              <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12 }}>
                {state}
              </Text>
            </Pressable>
          );
        }}
      />
    </View>
  );
}
