import { createContext, useContext } from 'react';
import { useLocalSearchParams } from 'expo-router';

/**
 * The conversation a tab belongs to. A tab opened from the bar carries no params of its own,
 * so the tabs' layout, which has the `[id]` segment, hands it down.
 */
export const ConversationId = createContext<string | null>(null);

export function useConversationId(): string {
  const given = useContext(ConversationId);
  const { id } = useLocalSearchParams<{ id: string }>();
  return given ?? id;
}
