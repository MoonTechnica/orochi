import React from 'react';
import { Tabs, useRouter } from 'expo-router';
import { usePrefs } from '../../../../../src/state/prefs';
import { Icon, type IconName } from '../../../../../src/ui/Icon';
import { TabBar } from '../../../../../src/ui/TabBar';
import { useConversationId } from '../../../../../src/state/conversationId';

export const unstable_settings = { initialRouteName: 'index' };

const icon =
  (name: IconName) =>
  ({ color, size }: { color: unknown; size: number }) => (
    <Icon name={name} size={size} color={String(color)} />
  );

/**
 * The places inside one conversation, as a chat app's bottom bar: the chat itself, its member
 * threads, the work, the changes and the files. Back leaves the conversation, never another tab.
 */
export default function ConversationTabs() {
  const { t } = usePrefs();
  const id = useConversationId();
  const router = useRouter();
  const PATHS = {
    index: '/thread/[id]',
    threads: '/thread/[id]/threads',
    work: '/thread/[id]/work',
    changes: '/thread/[id]/changes',
    files: '/thread/[id]/files',
  } as const;
  return (
    <Tabs
      backBehavior="none"
      tabBar={(props) => <TabBar {...props} />}
      screenOptions={{ headerShown: false }}
      // A tab's address carries the conversation, which the bar's own navigation would drop.
      screenListeners={({ route }) => ({
        tabPress: (event) => {
          const pathname = PATHS[route.name as keyof typeof PATHS];
          if (!pathname) return;
          event.preventDefault();
          router.navigate({ pathname, params: { id } });
        },
      })}
      key={id}
    >
      <Tabs.Screen
        name="index"
        options={{ title: t('Chat'), tabBarIcon: icon('chatbubbles-outline') }}
      />
      <Tabs.Screen
        name="threads"
        options={{ title: t('Threads'), tabBarIcon: icon('chatbubble-ellipses-outline') }}
      />
      <Tabs.Screen
        name="work"
        options={{ title: t('Work'), tabBarIcon: icon('checkbox-outline') }}
      />
      <Tabs.Screen
        name="changes"
        options={{ title: t('Changes'), tabBarIcon: icon('git-compare-outline') }}
      />
      <Tabs.Screen
        name="files"
        options={{ title: t('Files'), tabBarIcon: icon('folder-outline') }}
      />
    </Tabs>
  );
}
