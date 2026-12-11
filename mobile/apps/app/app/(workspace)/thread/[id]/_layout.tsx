import React, { useRef } from 'react';
import { Stack, useGlobalSearchParams, useLocalSearchParams } from 'expo-router';
import { usePrefs } from '../../../../src/state/prefs';
import { ConversationId } from '../../../../src/state/conversationId';

export const unstable_settings = { initialRouteName: '(tabs)' };

/** One conversation: its tabs, and what opens over them (a member's thread, Git, the gallery, details). */
export default function ConversationStack() {
  const { colors } = usePrefs();
  // A layout is not handed its segment as a param: it is read from the address too, and kept
  // once known, since a tab opened from the bar does not carry it.
  const local = useLocalSearchParams<{ id?: string }>().id;
  const global = useGlobalSearchParams<{ id?: string }>().id;
  const known = useRef(local ?? global);
  if (local ?? global) known.current = local ?? global;
  return (
    <ConversationId.Provider value={known.current ?? null}>
      <Stack screenOptions={{ headerShown: false, contentStyle: { backgroundColor: colors.bg } }} />
    </ConversationId.Provider>
  );
}
