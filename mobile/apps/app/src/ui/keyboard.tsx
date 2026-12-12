import type { ReactNode } from 'react';
import {
  Keyboard,
  TextInput,
  View,
  type GestureResponderEvent,
  type ViewProps,
} from 'react-native';

// A touch anywhere outside a text field closes the keyboard, as Messages and Slack do. Nothing
// here becomes the responder, so the touch still goes where it was going (a message's menu, a
// button, a scroll). A field and what belongs to it (its send button, its suggestions) are
// wrapped in `KeepKeyboard`: a touch event bubbles from there first and marks itself.
let kept = false;
// Whether the touch under way is the one that closed the keyboard: a tap whose only use would
// be a toggle (a message's time) does only that, as in Messages.
let closing = false;

export function tapClosedKeyboard(): boolean {
  return closing;
}

function closeUnlessKept(event: GestureResponderEvent) {
  const keep = kept;
  kept = false;
  closing = false;
  if (keep) return;
  const focused = TextInput.State.currentlyFocusedInput();
  if (!focused || (event.target as unknown) === focused) return;
  closing = true;
  Keyboard.dismiss();
}

/** The root of a screen, or of a modal (a modal is a root of its own). */
export function DismissKeyboardOnTap({
  style,
  onTouchStart,
  ...rest
}: ViewProps & { children?: ReactNode }) {
  return (
    <View
      {...rest}
      style={[{ flex: 1 }, style]}
      onTouchStart={(event) => {
        onTouchStart?.(event);
        closeUnlessKept(event);
      }}
    />
  );
}

/** A text field and the controls that belong to it: touching them keeps the keyboard. */
export function KeepKeyboard({ onTouchStart, ...rest }: ViewProps & { children?: ReactNode }) {
  return (
    <View
      {...rest}
      onTouchStart={(event) => {
        kept = true;
        onTouchStart?.(event);
      }}
    />
  );
}
