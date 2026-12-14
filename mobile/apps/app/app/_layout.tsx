import React, { useEffect } from 'react';
import { LogBox, View } from 'react-native';
import { Stack, useGlobalSearchParams, useRouter, useSegments } from 'expo-router';
import { StatusBar } from 'expo-status-bar';
import * as SplashScreen from 'expo-splash-screen';
import { SafeAreaProvider, useSafeAreaInsets } from 'react-native-safe-area-context';
import { PrefsProvider, usePrefs } from '../src/state/prefs';
import { SessionProvider, useSession } from '../src/state/session';
import { AttentionProvider } from '../src/state/attention';
import { DataProvider } from '../src/state/data';
import { LocalNotifications } from '../src/state/notify';
import { NotifyPrefsProvider } from '../src/state/notifyPrefs';
import { PushProvider } from '../src/state/push';
import { DismissKeyboardOnTap } from '../src/ui/keyboard';

// A native-driven Animated value that has no listener yet; React Native warns and it is harmless.
LogBox.ignoreLogs(['Sending `onAnimatedValueUpdate` with no listeners registered.']);

export const unstable_settings = { initialRouteName: '(overview)' };

SplashScreen.preventAutoHideAsync().catch(() => {});

function Gate({ children }: { children: React.ReactNode }) {
  const { ready, paired, machines } = useSession();
  const segments = useSegments();
  const router = useRouter();
  const params = useGlobalSearchParams<{ code?: string; add?: string; repair?: string }>();
  const linking = !!params.code || !!params.add || !!params.repair;
  useEffect(() => {
    if (!ready) return;
    const onPair = segments[0] === 'pair';
    // With no desktop paired Home is the guide; a pairing link opened while paired is kept.
    if (paired && onPair && !linking && machines.length > 0) router.replace('/');
  }, [ready, paired, segments, router, linking]);
  return <>{children}</>;
}

function Shell() {
  const { colors, dark } = usePrefs();
  const insets = useSafeAreaInsets();
  // The sides are kept clear once, here, for every screen: in landscape the notch and the
  // rounded corners are at the left and right, and a screen that forgot them drew under them.
  // The top and the bottom belong to each screen's own header, tab bar or last row.
  return (
    <DismissKeyboardOnTap
      style={{
        backgroundColor: colors.bg,
        paddingLeft: insets.left,
        paddingRight: insets.right,
      }}
    >
      <StatusBar style={dark ? 'light' : 'dark'} />
      <Stack screenOptions={{ headerShown: false, contentStyle: { backgroundColor: colors.bg } }}>
        <Stack.Screen
          name="viewer/media"
          options={{ presentation: 'fullScreenModal', animation: 'fade' }}
        />
      </Stack>
    </DismissKeyboardOnTap>
  );
}

/** Everything below is rebuilt when the active machine changes: nothing it cached carries over. */
function Scoped({ children }: { children: React.ReactNode }) {
  const { active } = useSession();
  return (
    <DataProvider key={active?.key ?? 'none'}>
      <AttentionProvider>{children}</AttentionProvider>
    </DataProvider>
  );
}

export default function Root() {
  useEffect(() => {
    SplashScreen.hideAsync().catch(() => {});
  }, []);
  return (
    <SafeAreaProvider>
      <PrefsProvider>
        <SessionProvider>
          <NotifyPrefsProvider>
            <PushProvider>
              <Scoped>
                <LocalNotifications />
                <Gate>
                  <Shell />
                </Gate>
              </Scoped>
            </PushProvider>
          </NotifyPrefsProvider>
        </SessionProvider>
      </PrefsProvider>
    </SafeAreaProvider>
  );
}
