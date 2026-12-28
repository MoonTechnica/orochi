import React, { useRef, useEffect } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { useRouter } from 'expo-router';
import { newToolId, adjacentTab } from '@orochi/core';
import { pageName, usePages, useClosePage } from '../lib/live';
import { useTabScope, useTabs, closeTab } from '../state/tabs';
import { useSession } from '../state/session';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';
import { Text } from './Text';

export function useBrowserTabs(
  thread: string,
  tab: string,
  agent: string | null,
  closeCurrent: () => Promise<boolean>,
) {
  const { t } = usePrefs();
  const { api } = useSession();
  const router = useRouter();
  const scope = useTabScope(thread);
  const saved = useTabs(scope);
  const { pages } = usePages(thread);
  const closePage = useClosePage(thread);
  const current = agent ? 'page:' + agent : tab;
  const tabs = saved
    .filter((item) => item.kind === 'browser')
    .map((item) => ({
      id: item.id,
      label: [item.title || item.detail || t('Browser'), item.n].filter(Boolean).join(' · '),
    }));
  // A blank address field exists only while it is on screen.
  if (!agent && !tabs.some((item) => item.id === tab)) tabs.push({ id: tab, label: t('New tab') });
  for (const page of pages ?? []) tabs.push({ id: 'page:' + page.scope, label: pageName(page) });
  const pending = useRef(new Set<string>());
  const show = (id?: string) => {
    if (!id) {
      if (router.canGoBack()) router.back();
      else router.replace({ pathname: '/thread/[id]', params: { id: thread } });
    } else if (id.startsWith('page:')) {
      router.replace({ pathname: '/viewer/browser', params: { thread, agent: id.slice(5) } });
    } else router.replace({ pathname: '/viewer/web', params: { thread, tab: id } });
  };
  const moved = useRef(false);
  const latest = useRef(tabs);
  latest.current = tabs;
  const leave = () => {
    if (moved.current) return;
    moved.current = true;
    show(
      adjacentTab(
        latest.current.map((item) => item.id),
        current,
      ),
    );
  };
  const missing = Boolean(agent && pages && !tabs.some((item) => item.id === current));
  useEffect(() => {
    if (missing && !pending.current.has(current)) leave();
  }, [missing, current]);
  const close = async (id: string) => {
    if (pending.current.has(id)) return;
    pending.current.add(id);
    try {
      if (id === current) {
        if (await closeCurrent()) leave();
      } else if (id.startsWith('page:')) await closePage(id.slice(5));
      else if (scope) {
        closeTab(scope, id);
        await api?.browser(thread, 'view_close', {}, undefined, id).catch(() => {});
      }
    } finally {
      pending.current.delete(id);
    }
  };
  return { tabs, current, close, show };
}

export function BrowserTabs({ tabs, current, show, close }: ReturnType<typeof useBrowserTabs>) {
  return (
    <ToolTabStrip
      tabs={tabs}
      current={current}
      show={show}
      close={close}
      create={() => show(newToolId('web'))}
      icon="globe-outline"
    />
  );
}

export function ToolTabStrip({
  tabs,
  current,
  show,
  close,
  create,
  icon,
}: {
  tabs: { id: string; label: string }[];
  current: string;
  show: (id: string) => void;
  close: (id: string) => void;
  create: () => void;
  icon: 'globe-outline' | 'phone-portrait-outline';
}) {
  const { colors, t } = usePrefs();
  const scroll = useRef<React.ElementRef<typeof ScrollView>>(null);
  return (
    <View
      style={{
        backgroundColor: colors.card,
        borderBottomWidth: 1,
        borderBottomColor: colors.line,
        flexDirection: 'row',
        alignItems: 'center',
      }}
    >
      <ScrollView
        ref={scroll}
        horizontal
        keyboardShouldPersistTaps="always"
        showsHorizontalScrollIndicator={false}
        contentContainerStyle={{ gap: 6, paddingHorizontal: 10, paddingVertical: 6 }}
      >
        {tabs.map(({ id, label }) => {
          const selected = id === current;
          return (
            <View
              key={id}
              onLayout={(e) => {
                if (selected)
                  scroll.current?.scrollTo({
                    x: Math.max(0, e.nativeEvent.layout.x - 12),
                    animated: false,
                  });
              }}
              style={{
                flexDirection: 'row',
                alignItems: 'center',
                borderRadius: 13,
                borderWidth: 1,
                borderColor: selected ? colors.text : colors.line,
                backgroundColor: selected ? colors.raised : 'transparent',
              }}
            >
              <Pressable
                accessibilityRole="tab"
                accessibilityState={{ selected }}
                accessibilityLabel={label}
                onPress={() => {
                  if (!selected) show(id);
                }}
                style={{
                  flexDirection: 'row',
                  alignItems: 'center',
                  gap: 6,
                  minHeight: 40,
                  paddingLeft: 10,
                }}
              >
                <Icon name={icon} size={14} color={selected ? colors.text : colors.sub} />
                <Text
                  numberOfLines={1}
                  style={{
                    maxWidth: 146,
                    fontWeight: selected ? '600' : '400',
                    color: selected ? colors.text : colors.sub,
                  }}
                >
                  {label}
                </Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={t('Close {name}').replace('{name}', label)}
                onPress={() => void close(id)}
                style={{ width: 40, height: 40, alignItems: 'center', justifyContent: 'center' }}
              >
                <Icon name="close" size={17} color={colors.text} />
              </Pressable>
            </View>
          );
        })}
      </ScrollView>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('New tab')}
        onPress={create}
        style={{ width: 44, height: 44, alignItems: 'center', justifyContent: 'center' }}
      >
        <Icon name="add" color={colors.text} />
      </Pressable>
    </View>
  );
}
