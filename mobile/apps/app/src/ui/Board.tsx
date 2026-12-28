import React, { useEffect, useRef, useState } from 'react';
import { LayoutAnimation, Platform, Pressable, View } from 'react-native';
import {
  DONE_SHOWN,
  askWords,
  boardLanes,
  boardMoved,
  boardProgress,
  canAsk,
  isOwnTask,
} from '@orochi/core';
import type { Board as BoardData, Member, Ticket } from '@orochi/protocol';
import { haptic } from '../lib/haptics';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { BoardLanes, BoardProgress, TicketCard } from './BoardParts';
import { IssueImport } from './BoardIssues';
import { Icon } from './Icon';
import { TicketSheet, useBoardTools, type Selection } from './TicketSheet';
import { TextPrompt, type SheetAction } from './Sheet';
import { Text, TextInput } from './Text';
import { radius, space } from './theme';

/**
 * A conversation's board (`docs/board-design.md`): what everyone is to do and how far it is, as
 * the window's Plan tab shows it. The person adds, asks for, moves and deletes tasks of their
 * own; an agent's ticket offers a link to its thread from the details sheet.
 */
export function Board({
  thread,
  board,
  members,
  working,
  onChanged,
  onMember,
}: {
  thread: string;
  board: BoardData;
  members: Member[] | undefined;
  /** The team is at work: a task added now is theirs at once. */
  working: boolean;
  onChanged: () => void;
  onMember: (name: string) => void;
}) {
  const { colors, t } = usePrefs();
  const { api } = useSession();
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [allDone, setAllDone] = useState(false);
  const [selection, select] = useState<Selection | null>(null);
  const menu = board.tickets.find((x) => x.id === selection?.key);
  const tools = useBoardTools(
    board.tickets.map((x) => ({ x })),
    members,
  );
  const member = members?.find((m) => m.name.toLowerCase() === menu?.owner?.toLowerCase());
  const [editing, setEditing] = useState<Ticket | null>(null);

  // A ticket that changed lane slides to its place; nothing else is worth a motion.
  const drawn = useRef<BoardData | null>(null);
  if (drawn.current !== board) {
    if (drawn.current && Platform.OS !== 'web' && boardMoved(drawn.current, board))
      LayoutAnimation.configureNext(LayoutAnimation.Presets.easeInEaseOut);
    drawn.current = board;
  }
  useEffect(() => setAllDone(false), [thread]);

  const run = async (work: () => Promise<unknown>) => {
    if (!api || busy) return;
    setBusy(true);
    setFailed(null);
    try {
      await work();
    } catch (e) {
      setFailed(e instanceof Error ? e.message : String(e));
    }
    setBusy(false);
    onChanged();
  };
  const add = () => {
    const title = draft.trim();
    if (!title || !api) return;
    setDraft('');
    haptic.select();
    run(async () => {
      const n = await api.taskAdd(thread, title);
      if (working) await api.taskAsk(thread, n, askWords({ task: n, title }, t));
    });
  };
  const ask = (x: Ticket) => run(() => api!.taskAsk(thread, x.task!, askWords(x, t)));

  const lanes = boardLanes({ ...board, tickets: board.tickets.filter(tools.matches) });
  const progress = boardProgress(board);
  const actions = (x: Ticket): SheetAction[] => [
    ...(canAsk(x)
      ? [{ id: 'ask', label: t('Ask the team'), onPress: () => ask(x) } as SheetAction]
      : []),
    ...lanes.map((lane) => ({
      id: `to-${lane.status}`,
      label: t(lane.label),
      selected: lane.status === x.status,
      onPress: () => {
        if (lane.status !== x.status)
          run(() => api!.taskSet(thread, x.task!, { status: lane.status }));
      },
    })),
    { id: 'edit', label: t('Edit'), onPress: () => setEditing(x) },
    {
      id: 'delete',
      label: t('Delete'),
      danger: true,
      onPress: () => run(() => api!.taskDelete(thread, x.task!)),
    },
  ];

  const ticket = (x: Ticket) => {
    return (
      <TicketCard
        key={x.id}
        x={x}
        members={members}
        hint={t('Ticket details')}
        onPress={() => select({ key: x.id, quick: false })}
        onLongPress={() => select({ key: x.id, quick: true })}
      />
    );
  };

  return (
    <View testID="board" style={{ padding: space.lg, gap: space.lg }}>
      {progress.total > 0 ? (
        <BoardProgress {...progress}>
          {board.next_step ? (
            <Text style={{ color: colors.sub, fontSize: 13, lineHeight: 18 }}>
              <Text style={{ fontWeight: '700', color: colors.text }}>{t('Next')} </Text>
              {board.next_step}
            </Text>
          ) : null}
        </BoardProgress>
      ) : null}

      <View style={{ gap: 6 }}>
        <View
          style={{
            flexDirection: 'row',
            alignItems: 'center',
            gap: 8,
            borderWidth: 1,
            borderColor: colors.line,
            borderRadius: radius.card,
            backgroundColor: colors.card,
            paddingLeft: space.md,
          }}
        >
          <TextInput
            testID="board-add"
            value={draft}
            onChangeText={setDraft}
            onSubmitEditing={add}
            placeholder={t('What needs doing?')}
            placeholderTextColor={colors.sub}
            accessibilityLabel={t('Add a task of your own')}
            returnKeyType="done"
            style={{ flex: 1, minHeight: 46, color: colors.text, fontSize: 15 }}
          />
          <Pressable
            testID="board-add-go"
            accessibilityRole="button"
            accessibilityLabel={t('Add')}
            accessibilityState={{ disabled: !draft.trim() || busy }}
            disabled={!draft.trim() || busy}
            onPress={add}
            hitSlop={8}
            style={{ width: 46, height: 46, alignItems: 'center', justifyContent: 'center' }}
          >
            <Icon name="add" size={22} color={draft.trim() ? colors.text : colors.sub} />
          </Pressable>
        </View>
        <Text style={{ color: colors.sub, fontSize: 12 }}>
          {t(
            working
              ? 'The team is at work: a task you add goes to them now.'
              : 'A task you add waits here until you ask the team for it.',
          )}
        </Text>
        {failed ? <Text style={{ color: colors.dangerInk, fontSize: 12 }}>{failed}</Text> : null}
      </View>

      <IssueImport
        key={thread}
        thread={thread}
        tickets={board.tickets}
        onAdd={(title) => run(() => api!.taskAdd(thread, title))}
        onView={(key) => select({ key, quick: false })}
      />
      {progress.total === 0 ? (
        <Text style={{ color: colors.sub, fontSize: 14, lineHeight: 20, textAlign: 'center' }}>
          {t(
            'What the agents plan and take on appears here as tickets, and moves as they work. You can add tasks of your own.',
          )}
        </Text>
      ) : null}

      {progress.total > 0 ? (
        <>
          {tools.button}
          <BoardLanes
            onLaneMenu={tools.onLaneMenu}
            opens={thread + (tools.active ?? '')}
            lanes={lanes.map((lane) =>
              lane.status === 'done' && !allDone && lane.tickets.length > DONE_SHOWN
                ? {
                    ...lane,
                    count: lane.tickets.length,
                    tickets: lane.tickets.slice(0, DONE_SHOWN),
                  }
                : lane,
            )}
            render={ticket}
            foot={(lane) =>
              lane.status === 'done' && (lane.count ?? lane.tickets.length) > DONE_SHOWN ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={allDone ? t('Show fewer') : t('Show all')}
                  onPress={() => setAllDone(!allDone)}
                  hitSlop={8}
                  style={{ minHeight: 36, justifyContent: 'center', paddingHorizontal: 4 }}
                >
                  <Text style={{ color: colors.sub, fontSize: 13, fontWeight: '600' }}>
                    {allDone ? t('Show fewer') : `${t('Show all')} (${lane.count})`}
                  </Text>
                </Pressable>
              ) : null
            }
          />
        </>
      ) : null}

      {(
        [
          ['Open questions', board.open_questions],
          ['Decisions', board.decisions],
        ] as const
      ).map(([label, lines]) =>
        lines.length ? (
          <View key={label} style={{ gap: 6 }}>
            <Text
              accessibilityRole="header"
              style={{ color: colors.text, fontSize: 14, fontWeight: '700' }}
            >
              {t(label)}
            </Text>
            {lines.map((line, i) => (
              <Text key={i} style={{ color: colors.sub, fontSize: 14, lineHeight: 20 }}>
                · {line}
              </Text>
            ))}
          </View>
        ) : null,
      )}

      {tools.sheet}
      {menu && selection ? (
        <TicketSheet
          thread={thread}
          x={menu}
          members={members}
          quick={selection.quick}
          onClose={() => select(null)}
          onDetails={() => select({ ...selection, quick: false })}
          actions={[
            ...(member
              ? [
                  {
                    id: 'thread',
                    label: t('Open its thread'),
                    onPress: () => onMember(member.name),
                  },
                ]
              : []),
            ...(isOwnTask(menu) ? actions(menu) : []),
          ]}
        />
      ) : null}
      <TextPrompt
        visible={editing !== null}
        title={t('Edit')}
        initial={editing?.title}
        confirm={t('Save')}
        onClose={() => setEditing(null)}
        onSubmit={(title) => {
          const x = editing;
          if (x && title && title !== x.title) run(() => api!.taskSet(thread, x.task!, { title }));
        }}
      />
    </View>
  );
}
