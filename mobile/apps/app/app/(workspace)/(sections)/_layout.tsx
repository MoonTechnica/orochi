import React, { useState } from 'react';
import { View } from 'react-native';
import { Tabs, useRouter, useSegments } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../../../src/state/prefs';
import { useSession } from '../../../src/state/session';
import { useData } from '../../../src/state/data';
import { isBrain } from '../../../src/ui/BrainPortrait';
import { ConnectionBanner, WorkspaceScreens } from '../../../src/ui/Feedback';
import { MachineSwitcher, RepairPanel } from '../../../src/ui/Machines';
import { HeaderButton } from '../../../src/ui/Screen';
import { Sheet } from '../../../src/ui/Sheet';
import { TabBar } from '../../../src/ui/TabBar';

export const unstable_settings = { initialRouteName: 'conversations' };

export default function WorkspaceSections() {
  const { colors, t } = usePrefs();
  const { active } = useSession();
  const { residents } = useData();
  const brainNotices = residents.reduce(
    (count, resident) =>
      count + (isBrain(resident.name) ? (resident.unread_notifications ?? 0) : 0),
    0,
  );
  const insets = useSafeAreaInsets();
  const router = useRouter();
  const onChats = (useSegments() as string[]).includes('conversations');
  const [menu, setMenu] = useState(false);
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <View
        style={{
          paddingTop: insets.top,
          paddingHorizontal: 8,
          flexDirection: 'row',
          alignItems: 'center',
          backgroundColor: colors.card,
          borderBottomWidth: 1,
          borderBottomColor: colors.line,
          minHeight: insets.top + 52,
          gap: 8,
        }}
      >
        <HeaderButton
          testID="workspace-home"
          icon="chevron-back"
          label={t('Home')}
          onPress={() => router.dismissTo('/')}
        />
        <MachineSwitcher />
        <View style={{ flex: 1 }} />
        {onChats ? (
          <HeaderButton
            testID="conversations-menu"
            icon="ellipsis-horizontal"
            label={t('More')}
            onPress={() => setMenu(true)}
          />
        ) : null}
      </View>
      <Sheet
        visible={menu}
        onClose={() => setMenu(false)}
        actions={[
          {
            id: 'archived',
            label: t('Archived'),
            onPress: () => {
              setMenu(false);
              // A fresh value each time, so choosing it again after leaving still counts.
              router.navigate({
                pathname: '/conversations',
                params: { archived: String(Date.now()) },
              });
            },
          },
        ]}
      />
      {active?.needsRepair ? null : <ConnectionBanner />}
      {active?.needsRepair ? (
        <RepairPanel />
      ) : (
        // The line above is this layout's own: a header inside a tab does not repeat it.
        <WorkspaceScreens.Provider value={false}>
          <Tabs tabBar={(props) => <TabBar {...props} />} screenOptions={{ headerShown: false }}>
            <Tabs.Screen name="conversations" options={{ title: t('Chats') }} />
            <Tabs.Screen name="work" options={{ title: t('Work') }} />
            <Tabs.Screen
              name="assistant"
              options={{ title: 'Orochi Brain', tabBarBadge: brainNotices }}
            />
            <Tabs.Screen name="activity" options={{ title: t('Activity') }} />
          </Tabs>
        </WorkspaceScreens.Provider>
      )}
    </View>
  );
}
