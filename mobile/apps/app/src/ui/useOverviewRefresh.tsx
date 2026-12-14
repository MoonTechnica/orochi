import React, { useState } from 'react';
import { haptic } from '../lib/haptics';
import { RefreshControl } from 'react-native';
import { usePrefs } from '../state/prefs';

/** Pull to refresh, the same on every list: the spinner while it reads, a tick when it is done. */
export function useOverviewRefresh(refresh: () => Promise<unknown> | void) {
  const { colors } = usePrefs();
  const [refreshing, setRefreshing] = useState(false);
  return (
    <RefreshControl
      refreshing={refreshing}
      tintColor={colors.text}
      onRefresh={async () => {
        setRefreshing(true);
        try {
          await refresh();
        } finally {
          setRefreshing(false);
          haptic.select();
        }
      }}
    />
  );
}

export const useRefresh = useOverviewRefresh;
