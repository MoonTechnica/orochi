import React, { useState } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../src/state/prefs';
import { Header, useWide } from '../src/ui/Screen';
import { Text, TextInput } from '../src/ui/Text';
import { radius } from '../src/ui/theme';

type Message = { role: 'agent' | 'user'; text: string };
type Approval = 'pending' | 'approved' | 'declined';

/** An offline sample. Inputs and decisions live only in this screen's state. */
export default function Demo() {
  const { colors, t } = usePrefs();
  const insets = useSafeAreaInsets();
  const wide = useWide();
  const [draft, setDraft] = useState('');
  const [messages, setMessages] = useState<Message[]>([]);
  const [approval, setApproval] = useState<Approval>('pending');
  const [showArtifact, setShowArtifact] = useState(false);
  const card = {
    padding: 16,
    gap: 10,
    backgroundColor: colors.card,
    borderColor: colors.line,
    borderWidth: 1,
    borderRadius: radius.card,
  };
  const button = (label: string, action: () => void, primary = false, disabled = false) => (
    <Pressable
      onPress={action}
      disabled={disabled}
      accessibilityRole="button"
      accessibilityState={{ disabled }}
      style={{
        minHeight: 44,
        paddingHorizontal: 14,
        justifyContent: 'center',
        borderColor: colors.line,
        borderWidth: 1,
        borderRadius: radius.pill,
        backgroundColor: primary ? colors.primary : colors.bg,
        opacity: disabled ? 0.5 : 1,
      }}
    >
      <Text style={{ color: primary ? colors.onPrimary : colors.text, fontWeight: '700' }}>
        {t(label)}
      </Text>
    </Pressable>
  );
  const agent = (text: string): Message => ({ role: 'agent', text: t(text) });
  const decide = (answer: Exclude<Approval, 'pending'>) => {
    setApproval(answer);
    setMessages((previous) => [
      ...previous,
      agent(
        answer === 'approved'
          ? 'The sample test run finished. All 12 tests passed.'
          : 'I left the sample tests waiting. The existing review is available below.',
      ),
    ]);
  };
  const send = () => {
    const text = draft.trim();
    if (!text) return;
    setMessages((previous) => [
      ...previous,
      { role: 'user', text },
      agent(
        'Your message appeared in this sample conversation. In a paired workspace, it goes to your desktop agent.',
      ),
    ]);
    setDraft('');
  };

  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Sample workspace')} subtitle={t('Offline demo')} />
      <ScrollView
        keyboardShouldPersistTaps="handled"
        contentContainerStyle={{ ...wide, padding: 16, paddingBottom: insets.bottom + 24, gap: 16 }}
      >
        <Text style={{ color: colors.sub, lineHeight: 21 }}>
          {t(
            'Explore a sample project on this device. The demo sends no messages or decisions to a server.',
          )}
        </Text>
        <View style={card}>
          <Text
            accessibilityRole="header"
            style={{ color: colors.text, fontWeight: '700', fontSize: 19 }}
          >
            {t('Review the parser update')}
          </Text>
          <Text style={{ color: colors.sub }}>
            {t('The agent finished reviewing the parser and is waiting to run tests.')}
          </Text>
          <Text style={{ color: colors.text, fontWeight: '700' }}>{t('Run tests')}</Text>
          {approval === 'pending' ? (
            <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: 8 }}>
              {button('Allow once', () => decide('approved'), true)}
              {button('Reject', () => decide('declined'))}
            </View>
          ) : (
            <Text accessibilityLiveRegion="polite" style={{ color: colors.sub }}>
              {t(approval === 'approved' ? 'Approved' : 'Rejected')}
            </Text>
          )}
        </View>
        <View style={card}>
          <Text
            accessibilityRole="header"
            style={{ color: colors.text, fontWeight: '700', fontSize: 19 }}
          >
            {t('Conversation')}
          </Text>
          {[agent('I reviewed the parser changes and attached the findings.'), ...messages].map(
            (message, index) => (
              <View key={index} style={{ gap: 3, paddingVertical: 4 }}>
                <Text style={{ color: colors.sub, fontSize: 13 }}>
                  {t(message.role === 'agent' ? 'Sample agent' : 'You')}
                </Text>
                <Text style={{ color: colors.text, lineHeight: 21 }}>{message.text}</Text>
              </View>
            ),
          )}
          <TextInput
            accessibilityLabel={t('Sample message')}
            placeholder={t('Sample message')}
            placeholderTextColor={colors.sub}
            value={draft}
            onChangeText={setDraft}
            maxLength={1000}
            multiline
            style={{
              padding: 12,
              minHeight: 48,
              borderWidth: 1,
              borderColor: colors.line,
              borderRadius: 10,
            }}
          />
          <View style={{ alignSelf: 'flex-end' }}>{button('Send', send, true, !draft.trim())}</View>
        </View>
        <View style={card}>
          <Text
            accessibilityRole="header"
            style={{ color: colors.text, fontWeight: '700', fontSize: 19 }}
          >
            {t('Artifact')}
          </Text>
          {button(showArtifact ? 'Close review notes' : 'Open review notes', () =>
            setShowArtifact((open) => !open),
          )}
          {showArtifact ? (
            <Text style={{ color: colors.text, lineHeight: 22 }}>
              {t(
                'Parser review · Checked empty input, nested fields, and invalid tokens. Added coverage for all three cases.',
              )}
            </Text>
          ) : null}
        </View>
      </ScrollView>
    </View>
  );
}
