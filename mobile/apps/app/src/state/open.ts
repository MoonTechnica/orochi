import { useCallback } from 'react';
import { useGlobalSearchParams, useRouter, useSegments } from 'expo-router';
import type { AppLink } from '@orochi/core';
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

/**
 * Follows a link in a message to a conversation or a project. What Back then returns to is the
 * place the destination belongs under, not always the place the link was: from Brain or
 * Activity a conversation opens over the list of conversations, since Brain is where it was
 * handed over and not where it lives; from one conversation to another the first stays under
 * the second, because a reference is read and come back from.
 */
export function useFollow() {
  const router = useRouter();
  const segments = useSegments() as string[];
  const { id: here } = useGlobalSearchParams<{ id?: string }>();
  const { active } = useSession();
  const openThread = useOpenThread();
  return useCallback(
    (to: AppLink) => {
      if (to.kind === 'project') {
        router.navigate({ pathname: '/conversations', params: { project: to.id } });
        return;
      }
      const reading = segments.includes('thread');
      if (reading && here === to.id) return;
      if (reading) {
        void openThread(active?.key, to.id);
        return;
      }
      router.navigate('/conversations');
      setTimeout(() => void openThread(active?.key, to.id), 120);
    },
    [router, segments, here, active?.key, openThread],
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
