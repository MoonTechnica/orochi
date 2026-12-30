import { Alert, Platform } from 'react-native';
import { isTailnetAddress, isTailnetDnsName } from '@orochi/protocol';

export const AI_SHARING_TITLE = 'Allow sharing with coding agents?';
export const AI_SHARING_DETAIL =
  'Messages and attachments go to your paired desktop. It can send what you submit, including personal data it contains, to the third-party AI providers configured in Orochi Desktop. Review those providers on your desktop. You can withdraw permission in Settings → Privacy.';

const agentCommands = new Set([
  'send',
  'say',
  'reply',
  'keep_upload',
  'comment',
  'task_ask',
  'resident_add',
]);

export function needsAiSharingPermission(command: string, args: Readonly<Record<string, unknown>>) {
  if (command === 'routine_action')
    return ['run', 'resume', 'approve'].includes(String(args.action));
  if (command === 'resident_action') return args.action === 'resume';
  if (command === 'answer')
    return args.option != null && !/^(reject|deny|decline|cancel|no)$/i.test(String(args.option));
  return agentCommands.has(command);
}
export const aiSharingKey = (machineKey: string) => `orochi.ai-sharing.v1.${machineKey}`;

export function canPairWithHost(host: string): boolean {
  if (isTailnetDnsName(host)) return true;
  if (typeof __DEV__ === 'undefined' || !__DEV__) return false;
  if (isTailnetAddress(host)) return true;
  // Development builds also connect to the simulator and local mock server.
  if (['127.0.0.1', '::1', 'localhost'].includes(host)) return true;
  const parts = host.split('.');
  const octets = parts.map(Number);
  if (
    parts.length !== 4 ||
    !octets.every((n, i) => Number.isInteger(n) && n >= 0 && n <= 255 && String(n) === parts[i])
  ) {
    return false;
  }
  const [first, second] = octets;
  return (
    first === 10 ||
    (first === 192 && second === 168) ||
    (first === 172 && second >= 16 && second <= 31)
  );
}

export function confirmPrivacyChoice(
  title: string,
  detail: string,
  cancel: string,
  allow: string,
): Promise<boolean> {
  if (Platform.OS === 'web') return Promise.resolve(globalThis.confirm(`${title}\n\n${detail}`));
  return new Promise((resolve) => {
    Alert.alert(
      title,
      detail,
      [
        { text: cancel, style: 'cancel', onPress: () => resolve(false) },
        { text: allow, onPress: () => resolve(true) },
      ],
      { cancelable: true, onDismiss: () => resolve(false) },
    );
  });
}
