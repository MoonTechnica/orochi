import React from 'react';
import { View } from 'react-native';
import type { Api } from '@orochi/protocol';
import { useAttention } from '../../src/state/attention';
import { usePrefs } from '../../src/state/prefs';
import { useWorkspaceReadings } from '../../src/state/workspaceReadings';
import { OverviewCards, WorkspaceHeading } from '../../src/ui/OverviewCards';
import { radius } from '../../src/ui/theme';
import { Usage } from '../../src/ui/Usage';

const readAgents = async (remote: Api) => {
  const agents = await remote.agents();
  if (!Array.isArray(agents)) throw new Error('Invalid agent response');
  return agents;
};

/**
 * How much of each agent's allowance is left, and its credit balance, per desktop. It was a block
 * inside Activity and nobody found it there (the user, 2026-12-15), so it has a tab of its own.
 */
export default function AllUsage() {
  const { t, colors } = usePrefs();
  const { snapshots, refreshAll } = useAttention();
  const { readings, refresh } = useWorkspaceReadings(readAgents);
  return (
    <OverviewCards
      title={t('Usage')}
      snapshots={snapshots}
      refresh={async () => {
        await Promise.all([refreshAll(), refresh()]);
      }}
      renderItem={({ item: workspace }) => {
        const reading = readings[workspace.key];
        return (
          <View
            testID="usage-card"
            style={{
              backgroundColor: colors.card,
              borderRadius: radius.card,
              borderWidth: 1,
              borderColor: colors.line,
              padding: 14,
              gap: 16,
            }}
          >
            <WorkspaceHeading workspace={workspace} />
            <Usage
              agents={reading?.state === 'loaded' ? reading.data : []}
              empty={
                reading?.state === 'loaded'
                  ? t('No quota data')
                  : reading?.state === 'unavailable'
                    ? t('Agent quota unavailable')
                    : t('Loading agent quota…')
              }
            />
          </View>
        );
      }}
    />
  );
}
