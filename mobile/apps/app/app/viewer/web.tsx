import React from 'react';
import { useLocalSearchParams } from 'expo-router';
import { WebPage } from '../../src/ui/WebPage';

/** The person's own browser tab for this conversation. */
export default function WebViewer() {
  const { thread, url } = useLocalSearchParams<{ thread: string; url?: string }>();
  return <WebPage thread={thread} asked={url} />;
}
