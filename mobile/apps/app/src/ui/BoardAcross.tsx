import React, { useState } from 'react';
import { TicketSheet, useBoardTools, type Selection } from './TicketSheet';
import { ScrollView, View } from 'react-native';
import { acrossLanes, acrossProgress, type BoardSource, type PlacedTicket } from '@orochi/core';
import { usePrefs } from '../state/prefs';
import { BoardLanes, BoardProgress, TicketCard } from './BoardParts';
import { Empty } from './Screen';
import { Text } from './Text';
import { space } from './theme';
import { useRefresh } from './useOverviewRefresh';

/**
 * What is open in every conversation, of one computer or of all of them
 * (`docs/board-design.md`): the lanes of a conversation's board without Done, each ticket under
 * the name of its conversation, with a link to the conversation in its details.
 */
export function BoardAcross({
  sources,
  opens,
  loading,
  missing,
  refresh,
  onOpen,
}: {
  sources: BoardSource[];
  /** What this board is of: it opens on Doing once for each. */
  opens: string;
  loading: boolean;
  /** Computers that did not answer, or are too old to. */
  missing: string[];
  refresh: () => Promise<unknown> | void;
  onOpen: (ticket: PlacedTicket) => void;
}) {
  const { colors, t } = usePrefs();
  const refreshControl = useRefresh(refresh);
  const progress = acrossProgress(sources);
  const lanes = acrossLanes(sources, t('New conversation'));
  const [selection, select] = useState<Selection | null>(null);
  const rows = lanes.flatMap((lane) => lane.tickets);
  const tools = useBoardTools(rows.map((row) => ({ x: row.ticket, where: row.where })));
  const chosen = rows.find((row) => row.key === selection?.key);
  const open = lanes.reduce((sum, lane) => sum + lane.tickets.length, 0);
  return (
    <ScrollView
      testID="board-across"
      refreshControl={refreshControl}
      contentContainerStyle={{ padding: space.lg, gap: space.lg }}
    >
      {open ? (
        <>
          <BoardProgress {...progress}>
            <Text style={{ color: colors.sub, fontSize: 13 }}>
              {t('{n} conversations with work open').replace('{n}', String(progress.conversations))}
            </Text>
          </BoardProgress>
          {tools.button}
          <BoardLanes
            onLaneMenu={tools.onLaneMenu}
            opens={opens + (tools.active ?? '')}
            lanes={lanes.map((lane) => ({
              ...lane,
              tickets: lane.tickets.filter((row) => tools.matches(row.ticket)),
            }))}
            render={(x) => (
              <TicketCard
                key={x.key}
                x={x.ticket}
                where={x.where}
                hint={t('Ticket details')}
                onPress={() => select({ key: x.key, quick: false })}
                onLongPress={() => select({ key: x.key, quick: true })}
              />
            )}
          />
        </>
      ) : loading ? (
        <Text style={{ color: colors.sub, fontSize: 14, textAlign: 'center', padding: space.xl }}>
          {t('Loading…')}
        </Text>
      ) : missing.length ? null : (
        <Empty icon="checkbox-outline" text={t('Nothing is open in any conversation.')} />
      )}
      {missing.length ? (
        <Text style={{ color: colors.sub, fontSize: 12, lineHeight: 17 }}>
          {t('No board from: {names}. The desktop may be offline, or need an update.').replace(
            '{names}',
            missing.join(', '),
          )}
        </Text>
      ) : null}
      {tools.sheet}
      {selection && chosen ? (
        <TicketSheet
          thread={chosen.thread}
          x={chosen.ticket}
          where={chosen.where}
          quick={selection.quick}
          onClose={() => select(null)}
          onDetails={() => select({ ...selection, quick: false })}
          actions={[
            { id: 'open', label: t('Open the conversation'), onPress: () => onOpen(chosen) },
          ]}
        />
      ) : null}
    </ScrollView>
  );
}
