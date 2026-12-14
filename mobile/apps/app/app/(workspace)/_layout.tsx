import React from 'react';
import { View, useWindowDimensions } from 'react-native';
import { Redirect, Stack, useGlobalSearchParams, useSegments } from 'expo-router';
import { usePrefs } from '../../src/state/prefs';
import { useSession } from '../../src/state/session';
import { WorkspaceScreens } from '../../src/ui/Feedback';
import { SidePane, TWO_PANE_MIN } from '../../src/ui/SidePane';

export const unstable_settings = { initialRouteName: '(sections)' };

export default function WorkspaceStack() {
  const { active, ready } = useSession();
  const { colors } = usePrefs();
  const { width } = useWindowDimensions();
  const segments = useSegments() as string[];
  const id = useGlobalSearchParams<{ id?: string }>().id;
  if (!ready) return null;
  if (!active) return <Redirect href="/" />;
  // The list stays beside an open conversation where there is room for both. It lives here,
  // above the stack, so moving between conversations does not rebuild it.
  const beside = width >= TWO_PANE_MIN && segments.includes('thread') && !active.needsRepair;
  return (
    <WorkspaceScreens.Provider value={!active.needsRepair}>
      <View style={{ flex: 1, flexDirection: 'row', backgroundColor: colors.bg }}>
        {beside ? <SidePane current={typeof id === 'string' ? id : null} /> : null}
        <View style={{ flex: 1 }}>
          <Stack
            screenOptions={{ headerShown: false, contentStyle: { backgroundColor: colors.bg } }}
          />
        </View>
      </View>
    </WorkspaceScreens.Provider>
  );
}
