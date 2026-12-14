import React, { useRef, useState } from 'react';
import type { Member, ThreadRow } from '@orochi/protocol';
import { useData } from '../state/data';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { Drawer, DrawerItem, DrawerSection } from './Drawer';
import { Sheet, TextPrompt, type SheetAction } from './Sheet';
import { View } from 'react-native';
import { Text } from './Text';

/**
 * Rename, pin and archive one conversation. Orochi chooses the agent and model; the phone
 * offers no way to pin them. `extra` are screen-specific entries
 * (Files, Git, Work) put first.
 */
export function ThreadMenu({
  thread: current,
  visible,
  onClose,
  extra = [],
  onChanged,
  drawer,
}: {
  thread: Pick<
    ThreadRow,
    'id' | 'title' | 'pinned' | 'archived' | 'project' | 'branch' | 'status'
  > | null;
  /** Shown as a right-hand drawer (a conversation's own panel) instead of a bottom sheet. */
  drawer?: {
    statusLabel: string;
    nav: (SheetAction & { badge?: string; detail?: string })[];
  };
  visible: boolean;
  onClose: () => void;
  extra?: SheetAction[];
  onChanged?: () => void;
}) {
  const { api } = useSession();
  const { refresh } = useData();
  const { t, colors } = usePrefs();
  const [renaming, setRenaming] = useState(false);
  // The parent drops its selection when the sheet closes; the follow-up prompts still need it.
  const kept = useRef(current);
  if (current) kept.current = current;
  const thread = current ?? kept.current;
  if (!thread) return null;
  const done = async (work: Promise<unknown> | undefined) => {
    try {
      await work;
    } catch {
      /* the next refresh shows what is true */
    }
    await refresh();
    onChanged?.();
  };
  const actions: SheetAction[] = [
    ...extra,
    { label: t('Rename'), onPress: () => setRenaming(true) },
    {
      label: thread.pinned ? t('Unpin') : t('Pin'),
      onPress: () => done(api?.pinThread(thread.id, !thread.pinned)),
    },
    {
      label: thread.archived ? t('Unarchive') : t('Archive'),
      onPress: () => done(api?.archiveThread(thread.id, !thread.archived)),
    },
  ];
  const manage = actions.slice(extra.length);
  const sheetOrDrawer = drawer ? (
    <Drawer visible={visible} onClose={onClose} label={thread.title}>
      <View style={{ padding: 18, gap: 4 }}>
        <Text numberOfLines={3} style={{ color: colors.text, fontSize: 18, fontWeight: '800' }}>
          {thread.title || t('New conversation')}
        </Text>
        <Text style={{ color: colors.sub, fontSize: 13 }}>{thread.project}</Text>
        {thread.branch ? (
          <Text style={{ color: colors.sub, fontSize: 13 }}>⎇ {thread.branch}</Text>
        ) : null}
        <Text style={{ color: colors.sub, fontSize: 13 }}>{drawer.statusLabel}</Text>
      </View>
      <DrawerSection title={t('Open')}>
        {drawer.nav.map((a) => (
          <DrawerItem
            key={a.label}
            label={a.label}
            badge={a.badge}
            detail={a.detail}
            detailLines={2}
            onPress={() => {
              onClose();
              a.onPress();
            }}
          />
        ))}
      </DrawerSection>
      <DrawerSection title={t('Manage')}>
        {manage.map((a, i) => (
          <DrawerItem
            key={`${i}-${a.label}`}
            label={a.label}
            danger={a.danger}
            onPress={() => {
              onClose();
              a.onPress();
            }}
          />
        ))}
      </DrawerSection>
    </Drawer>
  ) : (
    <Sheet visible={visible} title={thread.title} actions={actions} onClose={onClose} />
  );
  return (
    <>
      {sheetOrDrawer}
      <TextPrompt
        visible={renaming}
        title={t('Rename')}
        initial={thread.title}
        confirm={t('Save')}
        onClose={() => setRenaming(false)}
        onSubmit={(text) => text && done(api?.renameThread(thread.id, text))}
      />
    </>
  );
}
