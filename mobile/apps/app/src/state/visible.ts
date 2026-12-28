import { useSyncExternalStore } from 'react';
import { AppState } from 'react-native';
import { useIsFocused } from 'expo-router';

function listen(notify: () => void) {
  const sub = AppState.addEventListener('change', notify);
  return () => sub.remove();
}
const foreground = () =>
  AppState.currentState !== 'background' && AppState.currentState !== 'inactive';

/** Navigation keeps tabs mounted. Only the one on screen needs live updates. */
export function useVisibleScreen() {
  const active = useSyncExternalStore(listen, foreground, foreground);
  const focused = useIsFocused();
  return active && focused;
}
