import React, { useState } from 'react';
import { Alert, Pressable, View } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { LANES, ticketOwner, type LaneStatus } from '@orochi/core';
import type { Member, Ticket } from '@orochi/protocol';
import { usePrefs } from '../state/prefs';
import { Sheet, type SheetAction } from './Sheet';
import { IssueStatus } from './BoardIssues';
import { TicketCard } from './BoardParts';
import { Text } from './Text';
import { space } from './theme';

export type Selection = { key: string; quick: boolean };
const label = (status: string) => LANES.find(([key]) => key === status)?.[1] ?? status;

function useCopy() {
  const { t } = usePrefs();
  return async (value: string) => {
    try {
      if (await Clipboard.setStringAsync(value)) return;
    } catch {}
    Alert.alert(t('Could not copy'));
  };
}

export function TicketSheet({
  thread,
  x,
  members,
  where,
  quick,
  actions,
  onDetails,
  onClose,
}: {
  thread: string;
  x: Ticket;
  members?: Member[];
  where?: string;
  quick: boolean;
  actions: SheetAction[];
  onDetails: () => void;
  onClose: () => void;
}) {
  const { colors, t } = usePrefs();
  const copy = useCopy();
  return (
    <Sheet
      visible
      title={quick ? x.title : t('Ticket details')}
      onClose={onClose}
      actions={[
        ...(quick ? [{ id: 'details', label: t('Ticket details'), onPress: onDetails }] : []),
        { id: 'copy', label: t('Copy title'), onPress: () => copy(x.title) },
        ...actions,
      ]}
    >
      {!quick ? (
        <View testID="ticket-detail" style={{ gap: space.md, paddingBottom: space.lg }}>
          <Text style={{ color: colors.text, fontWeight: '700', fontSize: 16 }}>
            {[t(label(x.status)), x.live ? t('Working now') : ''].filter(Boolean).join(' · ')}
          </Text>
          <TicketCard x={x} members={members} where={where} />
          {x.issue ? (
            <IssueStatus onClose={onClose} key={x.issue.url} thread={thread} url={x.issue.url} />
          ) : null}
          {x.at > 0 ? (
            <Text style={{ color: colors.sub, fontSize: 13 }}>
              {new Date(x.at).toLocaleString()}
            </Text>
          ) : null}
          {x.checklist?.length ? (
            <View style={{ gap: space.sm }}>
              <Text style={{ color: colors.text, fontWeight: '700' }}>
                {t('Assignee checklist')}
              </Text>
              {x.checklist.map(([status, title], i) => (
                <View key={i} style={{ flexDirection: 'row', gap: space.md }}>
                  <Text
                    style={{
                      color: status === 'blocked' ? colors.text : colors.sub,
                      fontSize: 13,
                      minWidth: 64,
                    }}
                  >
                    {t(label(status))}
                  </Text>
                  <Text
                    selectable
                    style={{
                      flex: 1,
                      color: colors.text,
                      fontWeight: status === 'doing' ? '700' : '400',
                    }}
                  >
                    {title}
                  </Text>
                </View>
              ))}
            </View>
          ) : null}
        </View>
      ) : null}
    </Sheet>
  );
}

// A long press on a lane limits copying to that lane. Keep the full list, including folded tasks.
export function useBoardTools(rows: { x: Ticket; where?: string }[], members?: Member[]) {
  const { colors, t } = usePrefs();
  const copy = useCopy();
  const [menu, setMenu] = useState<LaneStatus | 'all' | null>(null);
  const [filter, setFilter] = useState<string | null>(null);
  const owner = (x: Ticket) => ticketOwner(x, members, t);
  const owners = [...new Set(rows.map(({ x }) => owner(x)))];
  const active = filter && owners.includes(filter) ? filter : null;
  const matches = (x: Ticket) => !active || owner(x) === active;
  const selected = rows.filter(({ x }) => matches(x) && (menu === 'all' || x.status === menu));
  const button = (
    <Pressable
      accessibilityRole="button"
      testID="board-menu"
      onPress={() => setMenu('all')}
      style={{ minHeight: 44, justifyContent: 'center', alignSelf: 'flex-start' }}
    >
      <Text style={{ fontSize: 14, color: colors.text, fontWeight: '600' }}>
        {active ? t('Assignee') + ' · ' + active : t('Board options')} ⋯
      </Text>
    </Pressable>
  );
  const sheet = (
    <Sheet
      visible={!!menu}
      title={menu && menu !== 'all' ? t(label(menu)) : t('Board options')}
      onClose={() => setMenu(null)}
      actions={[
        ...(selected.length
          ? [
              {
                id: 'copy',
                label: t(menu === 'all' ? 'Copy board' : 'Copy column'),
                onPress: () =>
                  copy(
                    selected
                      .map(({ x, where }) =>
                        [where, t(label(x.status)), x.title, owner(x)].filter(Boolean).join(' · '),
                      )
                      .join('\n'),
                  ),
              },
            ]
          : []),
        { id: 'all', label: t('All assignees'), selected: !active, onPress: () => setFilter(null) },
        ...owners.map((name) => ({
          id: 'owner-' + name,
          label: name,
          selected: active === name,
          onPress: () => setFilter(name),
        })),
      ]}
    />
  );
  return { button, sheet, matches, onLaneMenu: setMenu, active };
}
