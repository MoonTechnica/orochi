import React from 'react';
import { Text as NativeText, TextInput as NativeTextInput } from 'react-native';
import { scaleCap } from './theme';

/**
 * The app's text. The system's text size is followed, up to a cap: past it rows of fixed height,
 * badges and tab labels clip or push their buttons off the screen. Reading text gets the larger
 * cap by default; a dense place passes `scaleCap.dense` itself. Every screen imports these two
 * instead of React Native's (`test/typography.test.ts`).
 */
export function Text(props: React.ComponentProps<typeof NativeText>) {
  return <NativeText maxFontSizeMultiplier={scaleCap.body} {...props} />;
}

export const TextInput = Object.assign(
  (props: React.ComponentProps<typeof NativeTextInput>) => (
    <NativeTextInput maxFontSizeMultiplier={scaleCap.dense} {...props} />
  ),
  { State: NativeTextInput.State },
);
