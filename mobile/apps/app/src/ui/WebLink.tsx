import React, { useState } from 'react';
import { Alert, Linking } from 'react-native';
import { useRouter } from 'expo-router';
import { newToolId } from '@orochi/core';
import { usePrefs } from '../state/prefs';
import { Sheet } from './Sheet';
import { Text } from './Text';

/** Keep the chooser outside nested Markdown Text. Only send a URL to the
 * paired desktop after the person explicitly chooses Orochi. */
export function useWebLink(thread: string | null, leave?: () => void) {
  const { t, colors } = usePrefs();
  const router = useRouter();
  const [url, ask] = useState('');
  const chooser =
    url && /^https?:\/\//i.test(url) ? (
      <Sheet
        visible
        title={t('Open link')}
        onClose={() => ask('')}
        actions={[
          {
            label: t('System browser'),
            onPress: () => {
              Linking.openURL(url).catch((e) => Alert.alert(String(e)));
            },
          },
          ...(thread
            ? [
                {
                  label: t('Orochi browser'),
                  detail: t('Open a new tab on the connected desktop'),
                  onPress: () => {
                    leave?.();
                    router.push({
                      pathname: '/viewer/web',
                      params: { thread, tab: newToolId('web'), url },
                    });
                  },
                },
              ]
            : []),
        ]}
      >
        <Text selectable style={{ color: colors.sub, marginBottom: 12 }} numberOfLines={4}>
          {url}
        </Text>
      </Sheet>
    ) : null;
  return { ask, chooser };
}
