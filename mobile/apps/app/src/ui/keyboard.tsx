import React, { useEffect, useRef, useState, type ReactNode } from 'react';
import {
  Keyboard,
  KeyboardAvoidingView,
  Platform,
  View,
  type GestureResponderEvent,
  type ViewProps,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { TextInput } from './Text';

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

// KeyboardAvoidingView takes its overlap with the keyboard from its own frame, which is
// relative to its parent: under a header or a tab bar's screen that frame starts below the top
// of the window, the overlap came out short by that much, and the field stayed under the
// keyboard (Orochi Brain's tab). Where the view starts in the window is the offset it needs.
export function AvoidKeyboard({
  style,
  children,
}: {
  style?: ViewProps['style'];
  children: ReactNode;
}) {
  const frame = useRef<React.ComponentRef<typeof View>>(null);
  const [top, setTop] = useState(0);
  return (
    <View
      ref={frame}
      style={{ flex: 1 }}
      onLayout={() =>
        frame.current?.measureInWindow((_x: number, y: number) => setTop(Math.max(0, y)))
      }
    >
      <KeyboardAvoidingView
        style={style}
        behavior={Platform.OS === 'ios' ? 'padding' : undefined}
        keyboardVerticalOffset={top}
      >
        {children}
      </KeyboardAvoidingView>
    </View>
  );
}

export function useKeyboardShown(): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const ios = Platform.OS === 'ios';
    const show = Keyboard.addListener(ios ? 'keyboardWillShow' : 'keyboardDidShow', () =>
      setShown(true),
    );
    const hide = Keyboard.addListener(ios ? 'keyboardWillHide' : 'keyboardDidHide', () =>
      setShown(false),
    );
    return () => {
      show.remove();
      hide.remove();
    };
  }, []);
  return shown;
}

// What a screen without a tab bar ends in: the home indicator. Every viewer drew its last row
// under it (seen on an iPhone 15 Pro, 2026-12-15). With the keyboard up the bottom edge is the
// keyboard's, so nothing is added there. The sides are the root layout's.
export function SafeEdges({
  style,
  children,
  bottom = true,
}: {
  style?: ViewProps['style'];
  children: ReactNode;
  bottom?: boolean;
}) {
  const insets = useSafeAreaInsets();
  const keyboard = useKeyboardShown();
  return (
    <View style={[{ flex: 1 }, style, { paddingBottom: bottom && !keyboard ? insets.bottom : 0 }]}>
      {children}
    </View>
  );
}
