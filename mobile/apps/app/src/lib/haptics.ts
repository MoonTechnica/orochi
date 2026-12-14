import { Platform } from 'react-native';
import * as Haptics from 'expo-haptics';

/**
 * Touch feedback, used sparingly: a tick for a choice, a thud for a commitment, a pattern for an
 * outcome. Nothing on the web, and a device that cannot (or a setting that will not) is silence,
 * never an error.
 */
const run = (play: () => Promise<void>) => {
  if (Platform.OS === 'web') return;
  try {
    play().catch(() => {});
  } catch {
    /* no haptic engine */
  }
};

export const haptic = {
  /** A tab, a toggle, a picked option. */
  select: () => run(() => Haptics.selectionAsync()),
  /** A message sent, a menu opening under a long press. */
  tap: () => run(() => Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light)),
  /** Stopping an agent. */
  thud: () => run(() => Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium)),
  success: () => run(() => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success)),
  warning: () => run(() => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Warning)),
  error: () => run(() => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error)),
  /** An approval answered: allowed is a success, anything else a warning. */
  answered: (option: string | null) =>
    option && !/deny|reject|never|no$/i.test(option) ? haptic.success() : haptic.warning(),
};
