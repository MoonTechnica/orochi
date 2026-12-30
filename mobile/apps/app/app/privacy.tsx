import React from 'react';
import { Alert, Linking, ScrollView, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../src/state/prefs';
import { useSession } from '../src/state/session';
import { Row, Section, Separator } from '../src/ui/Grouped';
import { Header } from '../src/ui/Screen';
import { Text } from '../src/ui/Text';

const sections = [
  [
    'Paired desktops',
    'Orochi Mobile is published by Moon Technica and has no Orochi account. It stores your pairing credentials, local drafts and a conversation cache on this device. It exchanges data with the desktop you pair over your Tailscale network.',
  ],
  [
    'Messages and AI providers',
    'When you send messages or attachments, they go to your paired desktop. With your permission, the desktop can pass what you submit to the AI providers configured there. Their privacy and retention policies apply. A provider may be hosted by a third party.',
  ],
  [
    'Device permissions',
    'The camera scans pairing codes or takes a photo you choose to attach. The app uses system pickers to access items you select. The microphone is used when you start dictation. You can change these permissions in your device settings.',
  ],
  [
    'Notifications and updates',
    'If you opt in to push notifications, OneSignal and Apple or Google push services process a subscription identifier and notification data. Depending on your desktop settings, notifications can include project names or excerpts. Expo Updates supplies app updates.',
  ],
  [
    'Remove data and access',
    'In Settings → Desktops, remove a desktop to clear its connection, cached conversations, drafts and tabs from this device. If the desktop is offline, the app retries unpairing when it becomes reachable. You can also revoke the phone in Orochi Desktop. Data already sent to a desktop or AI provider is managed there. Disable push in Settings or withdraw AI sharing permission below.',
  ],
  [
    'Privacy contact',
    'For questions or deletion requests concerning the app, use the developer contact in your store listing. For general support, use the public Orochi issue tracker. Avoid posting personal data, credentials or conversation contents in public issues.',
  ],
] as const;

export default function Privacy() {
  const { colors, lang, t } = usePrefs();
  const { active, revokeAiSharing } = useSession();
  const insets = useSafeAreaInsets();
  const revoke = async () => {
    try {
      await revokeAiSharing();
      Alert.alert(
        t('AI sharing permission withdrawn'),
        t('Orochi will ask before sharing again with the selected desktop.'),
      );
    } catch {
      Alert.alert(t('Could not withdraw AI sharing permission'), t('Please try again.'));
    }
  };

  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Privacy policy')} />
      <ScrollView
        contentContainerStyle={{
          width: '100%',
          maxWidth: 640,
          alignSelf: 'center',
          padding: 16,
          paddingBottom: Math.max(24, insets.bottom + 8),
          gap: 20,
        }}
      >
        {sections.map(([heading, copy]) => (
          <View key={heading} style={{ gap: 6 }}>
            <Text
              accessibilityRole="header"
              style={{ color: colors.text, fontSize: 17, fontWeight: '700' }}
            >
              {t(heading)}
            </Text>
            <Text style={{ color: colors.sub, fontSize: 15, lineHeight: 22 }}>{t(copy)}</Text>
          </View>
        ))}
        <Section title={t('Privacy controls')}>
          <Row
            icon="open-outline"
            label={t('Privacy policy')}
            onPress={() =>
              void Linking.openURL(
                lang === 'ja'
                  ? 'https://orochi-iota.vercel.app/privacy-ja.html'
                  : 'https://orochi-iota.vercel.app/privacy.html',
              ).catch(() => {})
            }
          />
          <Separator />
          {active ? (
            <>
              <Row
                icon="shield-outline"
                label={t('Withdraw AI sharing permission')}
                onPress={() => void revoke()}
              />
              <Separator />
            </>
          ) : null}
          <Row
            icon="open-outline"
            label={t('Public support on GitHub')}
            onPress={() =>
              void Linking.openURL('https://github.com/MoonTechnica/orochi/issues').catch(() => {})
            }
          />
        </Section>
      </ScrollView>
    </View>
  );
}
