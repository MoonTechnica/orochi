import React from 'react';
import { View } from 'react-native';
import type { Api } from '@orochi/protocol';
import { useAttention } from '../../src/state/attention';
import { useOpenThread } from '../../src/state/open';
import { usePrefs } from '../../src/state/prefs';
import { useWorkspaceReadings } from '../../src/state/workspaceReadings';
import { BoardAcross } from '../../src/ui/BoardAcross';
import { Empty, Header } from '../../src/ui/Screen';

const readBoards = async (remote: Api) => {
  const boards = await remote.boards();
  if (!Array.isArray(boards)) throw new Error('Invalid boards response');
  return boards;
};

/** What is open in every conversation of every paired desktop, on one board. */
export default function AllWork() {
  const { t, colors } = usePrefs();
  const { snapshots, refreshAll } = useAttention();
  const { readings, refresh } = useWorkspaceReadings(readBoards);
  const open = useOpenThread();
  const several = snapshots.length > 1;
  const sources = snapshots.flatMap((workspace) => {
    const reading = readings[workspace.key];
    return reading?.state === 'loaded'
      ? [
          {
            machine: workspace.key,
            name: several ? workspace.name : undefined,
            boards: reading.data,
          },
        ]
      : [];
  });
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Work')} subtitle={t('All workspaces')} back={false} />
      {snapshots.length ? (
        <BoardAcross
          opens="all"
          sources={sources}
          loading={snapshots.some((workspace) => !readings[workspace.key])}
          missing={snapshots
            .filter((workspace) => readings[workspace.key]?.state === 'unavailable')
            .map((workspace) => workspace.name)}
          refresh={() => Promise.all([refreshAll(), refresh()])}
          onOpen={(x) => void open(x.machine, x.thread)}
        />
      ) : (
        <Empty text={t('Pair a desktop to begin')} />
      )}
    </View>
  );
}
