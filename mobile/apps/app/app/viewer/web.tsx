import React, { useState } from 'react';
import { newToolId } from '@orochi/core';
import { useLocalSearchParams } from 'expo-router';
import { WebPage } from '../../src/ui/WebPage';

/** The person's own browser tab for this conversation. */
export default function WebViewer() {
  const { thread, url, tab } = useLocalSearchParams<{
    thread: string;
    url?: string;
    tab?: string;
  }>();
  const [made] = useState(() => newToolId('web'));
  const id = tab || made;
  return <WebPage key={id} tab={id} thread={thread} asked={url} />;
}
