import { useCallback } from 'react';
import { useRouter } from 'expo-router';
import type { WorkNotice } from '@orochi/protocol';
import { useSession } from './session';

/** Opens a conversation of a given machine, switching to that machine first when needed. */
export function useOpenThread() {
  const router = useRouter();
  const { active, switchTo } = useSession();
  return useCallback(
    async (
      machineKey: string | null | undefined,
      thread: string,
      reply?: string,
      notice?: WorkNotice,
    ) => {
      // `reply` opens the conversation with the composer focused and the person addressed.
      const params = {
        id: thread,
        ...(reply ? { reply } : {}),
        ...(notice ? { notice: String(notice.id), target: notice.target, kind: notice.kind } : {}),
      };
      if (machineKey && machineKey !== active?.key) {
        await switchTo(machineKey);
        router.replace('/');
        setTimeout(
          () => router.push({ pathname: '/thread/[id]', params }, { withAnchor: true }),
          120,
        );
      } else router.push({ pathname: '/thread/[id]', params }, { withAnchor: true });
    },
    [active?.key, switchTo, router],
  );
}

/** Opens a conversation as the assistant screen shows it, switching machine first when needed. */
export function useOpenAssistant() {
  const router = useRouter();
  const { active, switchTo } = useSession();
  return useCallback(
    async (machineKey: string | null | undefined, thread: string, notice?: WorkNotice) => {
      const target = {
        pathname: '/assistant' as const,
        params: {
          thread,
          notice: notice ? String(notice.id) : '',
          target: notice?.target ?? '',
        },
      };
      if (machineKey && machineKey !== active?.key) {
        await switchTo(machineKey);
        router.replace('/');
        setTimeout(() => router.navigate(target, { withAnchor: true }), 120);
      } else router.navigate(target, { withAnchor: true });
    },
    [active?.key, switchTo, router],
  );
}

export function useOpenWorkNotice() {
  const openAssistant = useOpenAssistant();
  const openThread = useOpenThread();
  return useCallback(
    (machineKey: string, notice: WorkNotice) =>
      notice.kind === 'brain'
        ? openAssistant(machineKey, notice.thread, notice)
        : openThread(machineKey, notice.thread, undefined, notice),
    [openAssistant, openThread],
  );
}
