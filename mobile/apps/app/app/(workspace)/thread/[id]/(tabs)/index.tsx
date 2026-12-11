import React from 'react';
import { useLocalSearchParams } from 'expo-router';
import { useConversationId } from '../../../../../src/state/conversationId';
import { ConversationView } from '../../../../../src/ui/Conversation';
import { HEADER } from '../../../../../src/ui/Screen';

export default function Conversation() {
  const id = useConversationId();
  const { reply } = useLocalSearchParams<{ reply?: string }>();
  return <ConversationView id={id} reply={reply} />;
}
export { HEADER };
