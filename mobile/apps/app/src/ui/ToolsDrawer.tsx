import React from 'react';
import { View } from 'react-native';
import { Text } from './Text';
import { pageName, readableUrl, usePages, useSimulators } from '../lib/live';
import { usePrefs } from '../state/prefs';
import { Drawer, DrawerItem, DrawerSection } from './Drawer';
import { Icon, type IconName } from './Icon';

export interface Tool {
  label: string;
  icon: IconName;
  detail?: string;
  badge?: string;
  onPress: () => void;
}

/**
 * The conversation's tools, from the right edge: what is not one of its tabs, and what its agents
 * have running now (a page, a simulator) with where it is. `more` is a screen's own extra section.
 */
export function ToolsDrawer({
  visible,
  onClose,
  thread,
  look,
  running,
  more,
}: {
  visible: boolean;
  onClose: () => void;
  thread: string;
  look: Tool[];
  running: {
    browser: () => void;
    web: () => void;
    simulator: () => void;
    terminal: () => void;
  };
  more?: { title: string; tools: Tool[] };
}) {
  const { t, colors } = usePrefs();
  return (
    <Drawer visible={visible} onClose={onClose} label={t('Tools')}>
      <View style={{ padding: 18, paddingBottom: 10 }}>
        <Text style={{ color: colors.text, fontSize: 18, fontWeight: '800' }}>{t('Tools')}</Text>
      </View>
      <Running thread={thread} running={running} onClose={onClose} />
      {look.length ? <Section title={t('Look at')} tools={look} onClose={onClose} /> : null}
      {more?.tools.length ? (
        <Section title={more.title} tools={more.tools} onClose={onClose} />
      ) : null}
    </Drawer>
  );
}

function Section({ title, tools, onClose }: { title: string; tools: Tool[]; onClose: () => void }) {
  const { colors } = usePrefs();
  return (
    <DrawerSection title={title}>
      {tools.map((tool) => (
        <DrawerItem
          key={tool.label}
          label={tool.label}
          detail={tool.detail}
          detailLines={2}
          badge={tool.badge}
          leading={<Icon name={tool.icon} size={20} color={colors.sub} />}
          onPress={() => {
            onClose();
            tool.onPress();
          }}
        />
      ))}
    </DrawerSection>
  );
}

/** Mounted only while the drawer is open, so it asks the desktop what is running only then. */
function Running({
  thread,
  running,
  onClose,
}: {
  thread: string;
  running: {
    browser: () => void;
    web: () => void;
    simulator: () => void;
    terminal: () => void;
  };
  onClose: () => void;
}) {
  const { t } = usePrefs();
  const { pages } = usePages(thread, 3000);
  const simulators = useSimulators(thread, 5000);
  const page = pages?.[0];
  const device = simulators?.[0];
  return (
    <Section
      title={t('Running now')}
      onClose={onClose}
      tools={[
        {
          label: t('Browser'),
          icon: 'globe-outline',
          detail: page ? readableUrl(page.url) || pageName(page) : undefined,
          onPress: running.browser,
        },
        { label: t('My browser'), icon: 'compass-outline', onPress: running.web },
        {
          label: t('Simulator'),
          icon: 'phone-portrait-outline',
          detail: device ? device.name : undefined,
          onPress: running.simulator,
        },
        { label: t('Terminal'), icon: 'terminal-outline', onPress: running.terminal },
      ]}
    />
  );
}
