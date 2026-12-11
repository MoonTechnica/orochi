import { useRef, useState } from 'react';
import { Alert, Platform } from 'react-native';
import {
  ExpoSpeechRecognitionModule,
  useSpeechRecognitionEvent,
} from 'expo-speech-recognition';
import type { Lang } from '@orochi/core';

const LOCALE: Record<Lang, string> = { en: 'en-US', ja: 'ja-JP' };

/**
 * Speech typed into a field, recognised on the phone itself: no audio leaves it, so a
 * language the phone cannot recognise offline is refused rather than sent to a server.
 * What is heard goes after whatever the field held when listening began, and stays editable.
 */
export function useDictation({
  lang,
  value,
  onText,
  t,
}: {
  lang: Lang;
  value: string;
  onText: (text: string) => void;
  t: (key: string) => string;
}) {
  const [listening, setListening] = useState(false);
  // What the field held before, plus every finished phrase; the phrase being heard follows it.
  const base = useRef('');
  const join = (head: string, tail: string) =>
    !head || !tail || /\s$/.test(head) || lang === 'ja' ? head + tail : `${head} ${tail}`;

  useSpeechRecognitionEvent('start', () => setListening(true));
  useSpeechRecognitionEvent('end', () => setListening(false));
  useSpeechRecognitionEvent('result', (event) => {
    const heard = event.results[0]?.transcript ?? '';
    const text = join(base.current, heard);
    if (event.isFinal) base.current = text;
    onText(text);
  });
  useSpeechRecognitionEvent('error', (event) => {
    setListening(false);
    // Stopping, or a pause with nothing said, is not a failure worth a dialog.
    if (event.error === 'aborted' || event.error === 'no-speech') return;
    Alert.alert(t('Voice input stopped'), event.message || event.error);
  });

  const start = async () => {
    if (Platform.OS === 'web') return;
    const permission = await ExpoSpeechRecognitionModule.requestPermissionsAsync();
    if (!permission.granted) {
      Alert.alert(
        t('Orochi cannot hear you'),
        t('Allow the microphone and speech recognition in Settings to speak a message.'),
      );
      return;
    }
    if (!ExpoSpeechRecognitionModule.supportsOnDeviceRecognition()) {
      Alert.alert(t('Voice input is not available on this phone'));
      return;
    }
    base.current = value;
    ExpoSpeechRecognitionModule.start({
      lang: LOCALE[lang],
      interimResults: true,
      continuous: true,
      requiresOnDeviceRecognition: true,
      addsPunctuation: true,
    });
  };
  const stop = () => {
    if (listening) ExpoSpeechRecognitionModule.stop();
  };
  return {
    listening,
    available: Platform.OS !== 'web',
    toggle: () => (listening ? stop() : void start()),
    stop,
  };
}
