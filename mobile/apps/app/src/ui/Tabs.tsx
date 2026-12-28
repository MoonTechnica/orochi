import React, { useState } from 'react';
import { Pressable, View } from 'react-native';
import { useRouter } from 'expo-router';
import { newToolId, nextTerminal, type Tab } from '@orochi/core';
import { pageName, readableUrl, useClosePage, usePages, useSimulators } from '../lib/live';
import { haptic } from '../lib/haptics';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { closeTab, openTab, tabsOf, useTabScope, useTabs } from '../state/tabs';
import { endShell, useShellPhases } from '../state/terminals';
import { Drawer, DrawerItem, DrawerSection } from './Drawer';
import { Icon, type IconName } from './Icon';
import { Text } from './Text';

export interface Tool {
  label: string;
  icon: IconName;
  detail?: string;
  badge?: string;
  onPress: () => void;
}

/** `chat`, a tab's id, or `page:<scope>` / `simulator:<udid>` for an agent's screen. */
export type Current = string;

/**
 * The header's way into a conversation's tabs: a square holding how many are open, as a
 * browser draws it, and a plus while none is.
 */
export function TabsBadge({
  count,
  onPress,
  testID,
}: {
  count: number;
  onPress: () => void;
  testID?: string;
}) {
  const { colors, t } = usePrefs();
  return (
    <Pressable
      testID={testID}
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={t('Tabs')}
      accessibilityValue={{ text: String(count) }}
      style={{ width: 44, height: 44, alignItems: 'center', justifyContent: 'center' }}
    >
      <View
        style={{
          minWidth: 24,
          height: 24,
          paddingHorizontal: 4,
          borderRadius: 7,
          borderWidth: 2,
          borderColor: colors.text,
          alignItems: 'center',
          justifyContent: 'center',
        }}
      >
        {count ? (
          <Text style={{ color: colors.text, fontSize: 12, fontWeight: '800', lineHeight: 16 }}>
            {count > 9 ? '9+' : count}
          </Text>
        ) : (
          <Icon name="add" size={16} color={colors.text} />
        )}
      </View>
    </Pressable>
  );
}

/** The badge with its drawer, for a screen that is itself one of the tabs. */
export function TabsButton({
  thread,
  current,
  simulatorCount,
}: {
  thread: string;
  current: Current;
  simulatorCount?: number;
}) {
  const [open, setOpen] = useState(false);
  const tabs = useTabs(useTabScope(thread));
  const sims = useSimulators(thread, 5000, simulatorCount === undefined);
  return (
    <>
      <TabsBadge
        count={tabs.length + (simulatorCount ?? sims.open.length)}
        onPress={() => setOpen(true)}
        testID="tabs-button"
      />
      <TabsDrawer visible={open} onClose={() => setOpen(false)} thread={thread} current={current} />
    </>
  );
}

/**
 * Everything open in one conversation, from the right edge: the chat, the person's own tabs
 * (shells, browser pages, simulators, the files, pictures and recordings being looked at) each with a
 * cross, and what the agents have on a screen
 * now. New tabs start from the bottom, where the thumb is. It is the same list on every screen
 * of the conversation, so going from a shell to a page does not pass through the chat.
 */
export function TabsDrawer({
  visible,
  onClose,
  thread,
  current,
  look = [],
  more,
}: {
  visible: boolean;
  onClose: () => void;
  thread: string;
  current: Current;
  /** The conversation's other places (Git, the gallery): given by the conversation only. */
  look?: Tool[];
  more?: { title: string; tools: Tool[] };
}) {
  const { t, colors } = usePrefs();
  const { api } = useSession();
  const router = useRouter();
  const scope = useTabScope(thread);
  const tabs = useTabs(scope);
  const phases = useShellPhases();
  const inChat = current === 'chat';

  // From the chat a tab opens over it; from a tab it takes that tab's place, so Back always
  // returns to the conversation however many tabs were visited.
  const go = (pathname: string, params: Record<string, string>) => {
    onClose();
    const to = { pathname, params: { thread, ...params } } as Parameters<typeof router.push>[0];
    if (inChat) router.push(to);
    else router.replace(to);
  };
  const show = (tab: Tab) => {
    if (tab.id === current) return onClose();
    if (tab.kind === 'terminal') go('/viewer/terminal', { tab: tab.id });
    else if (tab.kind === 'browser') go('/viewer/web', { tab: tab.id });
    else if (tab.kind === 'simulator')
      go('/viewer/simulator', { tab: tab.id, ...(tab.device ? { device: tab.device } : {}) });
    else if (tab.kind === 'media') go('/viewer/media', { id: tab.media ?? '' });
    else go('/viewer/file', { path: tab.path ?? tab.title });
  };
  const close = (tab: Tab) => {
    if (!scope) return;
    haptic.tap();
    if (tab.kind === 'terminal') endShell(tab.id);
    if (tab.kind === 'browser')
      api?.browser(thread, 'view_close', {}, undefined, tab.id).catch(() => {});
    closeTab(scope, tab.id);
    // The screen being looked at is gone with its tab.
    if (tab.id === current) {
      onClose();
      if (router.canGoBack()) router.back();
    }
  };
  const label = (tab: Tab) =>
    tab.kind === 'terminal'
      ? `${t('Terminal')} ${tab.n ?? ''}`.trim()
      : tab.kind === 'browser'
        ? [tab.title || t('Browser'), tab.n].filter(Boolean).join(' · ')
        : tab.kind === 'simulator'
          ? [tab.title || t('Simulator'), tab.n].filter(Boolean).join(' · ')
          : tab.title;
  const detail = (tab: Tab) => {
    if (tab.kind !== 'terminal') return tab.detail;
    const phase = phases[tab.id]?.kind;
    // A tab whose screen has not started its shell yet is still on its way to one.
    return t(
      phase === 'open'
        ? 'Running'
        : phase === 'ended' || phase === 'failed'
          ? 'Ended'
          : 'Connecting…',
    );
  };

  const create = [
    {
      key: 'terminal',
      icon: 'terminal-outline' as const,
      label: t('Terminal'),
      onPress: () => {
        if (!scope) return;
        const id = newToolId('term');
        openTab(scope, { id, kind: 'terminal', title: '', n: nextTerminal(tabsOf(scope)) });
        go('/viewer/terminal', { tab: id });
      },
    },
    {
      key: 'browser',
      icon: 'globe-outline' as const,
      label: t('Browser'),
      onPress: () => go('/viewer/web', { tab: newToolId('web') }),
    },
    // Looked at whether or not an agent drives one now: the screen says which there are.
    {
      key: 'simulator',
      icon: 'phone-portrait-outline' as const,
      label: t('Simulator'),
      onPress: () => go('/viewer/simulator', {}),
    },
  ];

  return (
    <Drawer
      visible={visible}
      onClose={onClose}
      label={t('Tabs')}
      footer={
        <View
          style={{
            borderTopWidth: 1,
            borderTopColor: colors.line,
            paddingHorizontal: 12,
            paddingTop: 10,
            paddingBottom: 6,
            gap: 8,
          }}
        >
          <Text
            style={{
              color: colors.sub,
              fontSize: 12,
              fontWeight: '700',
              textTransform: 'uppercase',
              paddingHorizontal: 6,
            }}
          >
            {t('New tab')}
          </Text>
          <View style={{ flexDirection: 'row', gap: 8 }}>
            {create.map((item) => (
              <Pressable
                key={item.key}
                testID={`new-tab-${item.key}`}
                accessibilityRole="button"
                accessibilityLabel={`${t('New tab')}, ${item.label}`}
                onPress={item.onPress}
                style={({ pressed }) => ({
                  flex: 1,
                  minHeight: 60,
                  paddingHorizontal: 4,
                  alignItems: 'center',
                  justifyContent: 'center',
                  gap: 4,
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: colors.line,
                  backgroundColor: pressed ? colors.raised : colors.bg,
                })}
              >
                <Icon name={item.icon} size={20} color={colors.text} />
                <Text
                  numberOfLines={1}
                  adjustsFontSizeToFit
                  minimumFontScale={0.8}
                  style={{ color: colors.text, fontSize: 12 }}
                >
                  {item.label}
                </Text>
              </Pressable>
            ))}
          </View>
        </View>
      }
    >
      <View style={{ padding: 18, paddingBottom: 10 }}>
        <Text
          accessibilityRole="header"
          style={{ color: colors.text, fontSize: 18, fontWeight: '800' }}
        >
          {t('Tabs')}
        </Text>
      </View>
      <DrawerSection title={t('Open tabs')}>
        <TabRow
          icon="chatbubbles-outline"
          label={t('Chat')}
          selected={inChat}
          onPress={() => {
            onClose();
            if (!inChat && router.canGoBack()) router.back();
          }}
        />
        {tabs.map((tab) => (
          <TabRow
            key={tab.id}
            icon={
              tab.kind === 'terminal'
                ? 'terminal-outline'
                : tab.kind === 'browser'
                  ? 'globe-outline'
                  : tab.kind === 'simulator'
                    ? 'phone-portrait-outline'
                    : tab.shows === 'image'
                      ? 'image-outline'
                      : tab.shows === 'video'
                        ? 'videocam-outline'
                        : tab.shows === 'audio'
                          ? 'musical-notes-outline'
                          : 'document-text-outline'
            }
            label={label(tab)}
            detail={detail(tab)}
            selected={tab.id === current}
            onPress={() => show(tab)}
            onClose={() => close(tab)}
          />
        ))}
        {visible ? <Live thread={thread} current={current} go={go} onClose={onClose} /> : null}
      </DrawerSection>
      {look.length ? <Tools title={t('Look at')} tools={look} onClose={onClose} /> : null}
      {more?.tools.length ? (
        <Tools title={more.title} tools={more.tools} onClose={onClose} />
      ) : null}
    </Drawer>
  );
}

function TabRow({
  icon,
  label,
  detail,
  selected,
  onPress,
  onClose,
}: {
  icon: IconName;
  label: string;
  detail?: string;
  selected: boolean;
  onPress: () => void;
  onClose?: () => void;
}) {
  const { colors, t } = usePrefs();
  return (
    <View
      style={{
        marginHorizontal: 8,
        borderRadius: 12,
        flexDirection: 'row',
        alignItems: 'center',
        backgroundColor: selected ? colors.raised : 'transparent',
      }}
    >
      <Pressable
        onPress={onPress}
        accessibilityRole="tab"
        accessibilityState={{ selected }}
        accessibilityLabel={detail ? `${label}, ${detail}` : label}
        style={{
          flex: 1,
          minHeight: 52,
          paddingLeft: 10,
          flexDirection: 'row',
          alignItems: 'center',
          gap: 10,
        }}
      >
        <Icon name={icon} size={20} color={selected ? colors.text : colors.sub} />
        <View style={{ flex: 1 }}>
          <Text
            numberOfLines={1}
            style={{ color: colors.text, fontSize: 16, fontWeight: selected ? '700' : '400' }}
          >
            {label}
          </Text>
          {detail ? (
            <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12 }}>
              {detail}
            </Text>
          ) : null}
        </View>
      </Pressable>
      {onClose ? (
        <Pressable
          onPress={onClose}
          accessibilityRole="button"
          accessibilityLabel={t('Close {name}').replace('{name}', label)}
          style={{ width: 44, height: 52, alignItems: 'center', justifyContent: 'center' }}
        >
          <Icon name="close" size={18} color={colors.sub} />
        </Pressable>
      ) : null}
    </View>
  );
}

function Tools({ title, tools, onClose }: { title: string; tools: Tool[]; onClose: () => void }) {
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

/**
 * Live tabs join saved tabs in the same list. Mounted only while
 * the drawer is open, so the desktop is asked only then, and absent while there is nothing.
 */
function Live({
  thread,
  current,
  go,
  onClose,
}: {
  thread: string;
  current: Current;
  onClose: () => void;
  go: (pathname: string, params: Record<string, string>) => void;
}) {
  const { t } = usePrefs();
  const router = useRouter();
  const closePage = useClosePage(thread);
  const { pages, closed, hide } = usePages(thread, 3000);
  const { open: simulators, hide: hideSimulator } = useSimulators(thread, 5000);
  return (
    <>
      {(pages ?? []).map((page) => (
        <TabRow
          key={page.scope}
          icon="globe-outline"
          label={pageName(page)}
          detail={readableUrl(page.url)}
          selected={current === `page:${page.scope}`}
          onPress={() => go('/viewer/browser', { agent: page.scope })}
          onClose={async () => {
            if (!(await closePage(page.scope))) return;
            if (current === 'page:' + page.scope) {
              onClose();
              if (router.canGoBack()) router.back();
              else router.replace({ pathname: '/thread/[id]', params: { id: thread } });
            }
          }}
        />
      ))}
      {simulators.map((device) => (
        <TabRow
          key={'simulator:' + device.udid}
          icon={device.platform === 'android' ? 'logo-android' : 'phone-portrait-outline'}
          label={device.name}
          detail={[device.runtime, t(device.interactive ? 'Interactive' : 'view only')]
            .filter(Boolean)
            .join(' · ')}
          selected={current === 'simulator:' + device.udid}
          onPress={() =>
            current === 'simulator:' + device.udid
              ? onClose()
              : go('/viewer/simulator', { device: device.udid })
          }
          onClose={() => {
            hideSimulator(device.udid, true);
            if (current === 'simulator:' + device.udid) onClose();
          }}
        />
      ))}
      {closed.length ? (
        <DrawerSection title={t('Closed previews')}>
          {closed.map((page) => (
            <TabRow
              key={page.scope}
              icon="globe-outline"
              label={pageName(page)}
              detail={t('Reopen preview')}
              selected={false}
              onPress={() => {
                hide(page.scope, false);
                go('/viewer/browser', { agent: page.scope });
              }}
            />
          ))}
        </DrawerSection>
      ) : null}
    </>
  );
}
