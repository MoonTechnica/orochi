import React from 'react';
import { useLocalSearchParams } from 'expo-router';
import { WebPage } from '../../src/ui/WebPage';

export default function BrowserViewer() {
  const { thread, agent } = useLocalSearchParams<{ thread: string; agent: string }>();
  return <WebPage key={agent} thread={thread} agent={agent} />;
}
