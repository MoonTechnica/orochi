import React from 'react';
import { haptic } from '../src/lib/haptics';
import { Linking, ScrollView, Switch, View } from 'react-native';
import { useRouter } from 'expo-router';
import Constants from 'expo-constants';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../src/state/prefs';
import { useNotify } from '../src/state/notifyPrefs';
import { usePush } from '../src/state/push';
import { ICON_INSET, Row, Section, Select, Separator } from '../src/ui/Grouped';
import { Icon } from '../src/ui/Icon';
import { MachineList } from '../src/ui/Machines';
import { Header } from '../src/ui/Screen';

/** Everything on one page, every value visible: nothing here is long enough to fold away. */
export default function Settings() {
  const { colors, t, lang, setLang, appearance, setAppearance } = usePrefs();
  const insets = useSafeAreaInsets();
  const notify = useNotify();
  const push = usePush();
  const router = useRouter();
  const version = String(Constants.expoConfig?.version ?? '0.1.0');
  const blocked = notify.permission === 'denied';
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Settings')} />
      <ScrollView
        keyboardShouldPersistTaps="handled"
        contentContainerStyle={{
          paddingHorizontal: 16,
          paddingTop: 24,
          paddingBottom: Math.max(24, insets.bottom + 8),
          width: '100%',
          maxWidth: 640,
          alignSelf: 'center',
        }}
      >
        <Section
          title={t('Desktops')}
          testID="settings-desktops"
          footer={t('Tap a desktop to switch to it.')}
        >
          <MachineList grouped />
          <Separator inset={ICON_INSET} />
          <Row
            icon="flask-outline"
            label={t('Try a sample workspace')}
            onPress={() => router.push('/demo')}
          />
        </Section>

        <Section
          title={t('Notifications')}
          footer={
            blocked
              ? t('Notifications are blocked in system settings.')
              : push.state === 'registered'
                ? t('Push is enabled for paired desktops that support it.')
                : push.state === 'registering'
                  ? t('Registering for push notifications…')
                  : t('Push is unavailable. Local notifications work while connected.')
          }
        >
          <Row
            icon="notifications-outline"
            label={t('Notifications')}
            right={
              <Switch
                testID="notifications-switch"
                accessibilityLabel={t('Notifications')}
                disabled={!notify.loaded || (!notify.enabled && blocked)}
                value={notify.enabled}
                onValueChange={(on) => {
                  haptic.select();
                  void notify.setEnabled(on).catch(() => {});
                }}
              />
            }
          />
          {blocked ? (
            <>
              <Separator inset={ICON_INSET} />
              <Row
                icon="open-outline"
                label={t('Open Settings')}
                onPress={() => void Linking.openSettings().catch(() => {})}
              />
            </>
          ) : null}
          <Separator inset={ICON_INSET} />
          <Row
            icon="time-outline"
            label={t('Recent notifications')}
            onPress={() => router.push('/notifications')}
            right={
              <View aria-hidden>
                <Icon name="chevron-forward" size={16} color={colors.sub} />
              </View>
            }
          />
        </Section>

        <Section title={t('Appearance')}>
          <Select
            icon="contrast-outline"
            label={t('Theme')}
            value={appearance}
            onChange={setAppearance}
            testID="settings-appearance"
            choices={[
              { value: 'system', label: t('System') },
              { value: 'light', label: t('Light') },
              { value: 'dark', label: t('Dark') },
            ]}
          />
        </Section>

        <Section title={t('Language')}>
          <Select
            icon="language-outline"
            label={t('Language')}
            value={lang}
            onChange={setLang}
            testID="settings-language"
            choices={[
              { value: 'en', label: 'English' },
              { value: 'ja', label: '日本語' },
            ]}
          />
        </Section>

        <Section title={t('Privacy')}>
          <Row
            icon="shield-checkmark-outline"
            label={t('Privacy policy')}
            onPress={() => router.push('/privacy')}
          />
        </Section>

        <Section title={t('About')}>
          <Row icon="information-circle-outline" label={t('Version')} value={version} />
        </Section>
      </ScrollView>
    </View>
  );
}
