import React from 'react';
import { View } from 'react-native';
import { Tabs, useRouter } from 'expo-router';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../../../src/state/prefs';
import { useSession } from '../../../src/state/session';
import { useData } from '../../../src/state/data';
import { isBrain } from '../../../src/ui/BrainPortrait';
import { ConnectionBanner, WorkspaceScreens } from '../../../src/ui/Feedback';
import { MachineSwitcher, RepairPanel } from '../../../src/ui/Machines';
import { HeaderButton } from '../../../src/ui/Screen';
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
      </View>
      {active?.needsRepair ? null : <ConnectionBanner />}
      {active?.needsRepair ? (
        <RepairPanel />
      ) : (
        // The line above is this layout's own: a header inside a tab does not repeat it.
        <WorkspaceScreens.Provider value={false}>
          <Tabs tabBar={(props) => <TabBar {...props} />} screenOptions={{ headerShown: false }}>
            <Tabs.Screen name="conversations" options={{ title: t('Chats') }} />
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
