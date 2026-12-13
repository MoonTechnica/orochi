import React from 'react';
import { useLocalSearchParams } from 'expo-router';
import { useConversationId } from '../../../../../src/state/conversationId';
import { ConversationView } from '../../../../../src/ui/Conversation';
import { HEADER } from '../../../../../src/ui/Screen';

export default function Conversation() {
  const id = useConversationId();
  const { reply, notice, target, kind } = useLocalSearchParams<{
    reply?: string;
    notice?: string;
    target?: string;
    kind?: string;
  }>();
  const work =
    notice && target && (kind === 'completed' || kind === 'action')
      ? ({ id: Number(notice), target, kind } as const)
      : undefined;
  return <ConversationView id={id} reply={reply} work={work} />;
}
export { HEADER };
