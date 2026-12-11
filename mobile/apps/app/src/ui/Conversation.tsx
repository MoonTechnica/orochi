import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  FlatList,
  Image,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  Text,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from 'react-native';
import { useRouter } from 'expo-router';
import {
  STATE_LABELS,
  buildTimeline,
  galleryOf,
  mentionCandidates,
  projectCheckStatus,
  summarizeThreads,
  toMs,
  unreadThreads,
  whenOf,
  withDays,
  withNewLine,
  type Entry,
  type Voice,
} from '@orochi/core';
import type { ResidentRow, RoutineRow } from '@orochi/protocol';
import * as Clipboard from 'expo-clipboard';
import { useOpenThread } from '../state/open';
import { useData } from '../state/data';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { useThreadData, type ThreadData } from '../state/thread';
import { BRAIN, BrainPortrait, brainSpeakerPortrait, isBrain } from './BrainPortrait';
import { LiveScreens } from './LiveScreens';
import { Composer } from './Composer';
import { bytesOf } from '../lib/attach';
import {
  AskCard,
  AsideView,
  ChecksView,
  DayRow,
  EntryMedia,
  FootView,
  LiveView,
  NewLine,
  PostView,
  ReportsLine,
  RouteChip,
  WorkView,
} from './Entries';
import { Empty, Header, HeaderButton } from './Screen';
import { EdgeOpen } from './Drawer';
import { PeopleProvider } from './people/People';
import { Sheet } from './Sheet';
import { ThreadFooter } from './Threads';
import { useNow } from '../state/now';
import { useThreadSeen } from '../state/threadSeen';
import { ThreadMenu } from './ThreadMenu';
import { ProposalCard } from './assistant/Bubbles';

/**
 * One conversation, as the phone draws it: the channel, its members and their threads. An
 * assistant is the same screen — its team is the conversation's own — with what only it has: a
 * pause switch, and the routines an agent proposed for the person to allow. It has no gallery,
 * changes, files, git or work, which are for code.
 */
export function ConversationView({
  id,
  reply,
  switchable,
}: {
  id: string;
  reply?: string;
  switchable?: { residents: ResidentRow[]; onSwitch: (thread: string) => void };
}) {
  const data = useThreadData(id);
  return (
    <PeopleProvider thread={data.thread?.thread} members={data.members}>
      <ConversationBody id={id} reply={reply} data={data} switchable={switchable} />
    </PeopleProvider>
  );
}

function ConversationBody({
  id,
  reply,
  data,
  switchable,
}: {
  id: string;
  reply?: string;
  data: ThreadData;
  switchable?: { residents: ResidentRow[]; onSwitch: (thread: string) => void };
}) {
  const { api, active, titleOf } = useSession();
  const { prompts, refresh } = useData();
  const { colors, t, lang } = usePrefs();
  const router = useRouter();
  const openThread = useOpenThread();
  const [menu, setMenu] = useState(false);
  const [pressed, setPressed] = useState<Voice | null>(null);
  const { thread, said, members } = data;
  const now = useNow();
  const { seen } = useThreadSeen(id);
  const [me, setMe] = useState<ResidentRow | null>(null);
  const [routines, setRoutines] = useState<RoutineRow[]>([]);
  const check = routines.find((r) => r.id.startsWith('brain-check-'));
  const proposals = routines.filter((r) => r.proposed);
  const assistant = Boolean(switchable || me);
  const brain = isBrain(
    me?.name ?? switchable?.residents.find((resident) => resident.thread_id === id)?.name,
  );
  const loadResident = useCallback(async () => {
    if (!api) return;
    const [all, rows] = await Promise.all([
      api.residents().catch(() => null),
      api.routines().catch(() => null),
    ]);
    setMe(all?.find((r) => r.thread_id === id) ?? null);
    if (rows) setRoutines(rows.filter((r) => r.thread_id === id));
  }, [api, id]);
  // A proposal arrives with the reply that made it, so it is read again as the conversation
  // moves, and now and then for a run that ended elsewhere.
  useEffect(() => {
    loadResident();
  }, [loadResident, data.thread?.items.length, data.thread?.thread.status]);
  useEffect(() => {
    const timer = setInterval(loadResident, 15000);
    return () => clearInterval(timer);
  }, [loadResident]);

  // Where the person last left it, read once as it opens: the "New" line stays put while it is
  // open, as Slack's does, though opening it moves the mark on.
  const [since, setSince] = useState<number | null | undefined>(undefined);
  useEffect(() => {
    if (since === undefined && thread) setSince(thread.thread.seen_at ?? null);
  }, [thread, since]);
  // Posts are not items, so the unread count does not see them; the mark is moved for them too.
  const lastSaid = said.reduce((m, l) => Math.max(m, toMs(l.at) ?? 0), 0);
  useEffect(() => {
    // Opening a conversation reads it: the unread count and mentions clear.
    if (
      api &&
      thread &&
      (thread.thread.unread > 0 ||
        thread.thread.mentions ||
        lastSaid > (thread.thread.seen_at ?? Infinity))
    ) {
      api
        .seen(id)
        .then(() => api.seeMentions(id))
        .then(refresh)
        .catch(() => {});
    }
  }, [api, id, thread?.thread.unread, thread?.thread.mentions, lastSaid]); // eslint-disable-line react-hooks/exhaustive-deps

  const entries = useMemo(
    () =>
      thread ? withNewLine(withDays(buildTimeline({ thread, said, members, prompts })), since) : [],
    [thread, said, members, prompts, since],
  );
  // The list is drawn upside down, so the newest end, offset 0, is the bottom of the screen.
  const rows = useMemo(() => [...entries].reverse(), [entries]);

  // As Slack opens a channel: at the "New" line when something came since, else at the bottom
  // (where an inverted list starts by itself). Once per opening.
  const list = useRef<FlatList<Entry>>(null);
  const opened = useRef(false);
  const tries = useRef(0);
  useEffect(() => {
    if (opened.current || since === undefined || !thread) return;
    opened.current = true;
    const index = rows.findIndex((e) => e.type === 'new');
    if (index <= 0) return;
    // Not cancelled when the thread reloads: opening it marks it read, which reloads it at once.
    setTimeout(() => list.current?.scrollToIndex({ index, viewPosition: 1, animated: false }), 60);
  }, [since, thread, rows]);

  // Away from the bottom, a way back to it, which says so when something came meanwhile.
  const [away, setAway] = useState(false);
  const [grew, setGrew] = useState(false);
  const count = useRef(rows.length);
  useEffect(() => {
    if (rows.length > count.current && away) setGrew(true);
    count.current = rows.length;
  }, [rows.length, away]);
  const onScroll = useCallback((e: NativeSyntheticEvent<NativeScrollEvent>) => {
    const far = e.nativeEvent.contentOffset.y > 80;
    setAway(far);
    if (!far) setGrew(false);
  }, []);
  const toLatest = () => {
    setAway(false);
    setGrew(false);
    list.current?.scrollToOffset({ offset: 0, animated: true });
  };
  const summaries = useMemo(
    () => (thread ? summarizeThreads({ thread, said, members }, lang) : []),
    [thread, said, members, lang],
  );
  const unread = unreadThreads(summaries, seen) > 0;
  const known = useMemo(
    () =>
      new Set([
        'lead',
        ...members.flatMap((m) =>
          [m.name, m.display_name || m.name].map((name) => name.toLowerCase()),
        ),
      ]),
    [members],
  );
  const ctx = useMemo(
    () => ({
      thread: id,
      cwd: thread?.thread.cwd,
      known,
      rename: me ? { lead: me.name } : undefined,
    }),
    [id, thread?.thread.cwd, known, me],
  );
  const gallery = useMemo(
    () => (thread ? galleryOf(thread.items, { thread: id, cwd: thread.thread.cwd }) : []),
    [thread, id],
  );
  const working = thread?.thread.status === 'working';

  const member = (name: string) =>
    router.push({ pathname: '/thread/[id]/member/[name]', params: { id, name } });
  const openMedia = (mid: string) =>
    router.push({ pathname: '/viewer/media', params: { thread: id, id: mid } });
  const answer = useCallback(
    async (prompt: string, option: string | null) => {
      await api?.answer(prompt, option, id);
      await api?.seeMentions(id);
      await data.reload();
      await refresh();
    },
    [api, id, data, refresh],
  );

  const render = ({ item }: { item: Entry }) => {
    switch (item.type) {
      case 'post':
        return (
          <PostView
            voice={item.voice}
            run={item.run}
            ctx={ctx}
            brain={brain}
            onLongPress={setPressed}
            onOpenThread={member}
          />
        );
      case 'day':
        return <DayRow at={item.at} />;
      case 'bar': {
        const s = summaries.find((x) => x.name.toLowerCase() === item.bar.name.toLowerCase());
        return s ? (
          <ThreadFooter
            s={s}
            seenAt={seen[s.name.toLowerCase()]}
            now={now}
            onPress={() => member(s.name)}
          />
        ) : null;
      }
      case 'brain-check-report':
        return (
          <View style={{ marginVertical: 8, gap: 8 }}>
            <View style={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
              <Image
                source={brainSpeakerPortrait}
                style={{ width: 32, height: 32 }}
                accessible={false}
              />
              <Text style={{ color: colors.text, fontWeight: '700' }}>{BRAIN}</Text>
            </View>
            <View
              style={{
                marginLeft: 40,
                borderRadius: 12,
                padding: 12,
                gap: 12,
                borderWidth: 1,
                borderColor: colors.line,
              }}
            >
              {item.updates.map((update, index) => (
                <View key={`${update.thread}/${index}`}>
                  <Pressable
                    accessibilityRole="link"
                    onPress={() => void openThread(active?.key, update.thread)}
                    style={{ justifyContent: 'center', minHeight: 44 }}
                  >
                    <Text style={{ color: colors.primary, fontWeight: '700' }}>
                      {[update.project, update.title].filter(Boolean).join(' · ') ||
                        t('Open conversation')}
                    </Text>
                  </Pressable>
                  <Text selectable style={{ color: colors.text, lineHeight: 21 }}>
                    {update.summary}
                  </Text>
                </View>
              ))}
            </View>
          </View>
        );
      case 'project':
        return (
          <View
            style={{
              padding: 12,
              marginVertical: 6,
              gap: 5,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: colors.line,
            }}
          >
            <Text style={{ color: colors.text, fontWeight: '700' }}>
              {item.action ? t(item.name) : item.name}
            </Text>
            <Text style={{ color: colors.sub, fontSize: 13 }}>{t(item.status)}</Text>
            <Text selectable style={{ color: colors.sub, fontSize: 12 }}>
              {item.path}
            </Text>
            {item.repository ? (
              <Text selectable style={{ color: colors.sub, fontSize: 12 }}>
                {item.repository}
              </Text>
            ) : null}
            {item.error ? (
              <Text selectable style={{ color: colors.text }}>
                {item.error}
              </Text>
            ) : null}
            {item.thread ? (
              <Pressable
                accessibilityRole="button"
                onPress={() => {
                  if (item.thread) void openThread(active?.key, item.thread);
                }}
                style={{ minHeight: 44, alignSelf: 'flex-start', justifyContent: 'center' }}
              >
                <Text style={{ color: colors.primary, fontWeight: '700' }}>
                  {t(item.action ? 'Open conversation' : 'Open development conversation')}
                </Text>
              </Pressable>
            ) : item.project ? (
              <Pressable
                accessibilityRole="button"
                onPress={() =>
                  router.navigate({ pathname: '/conversations', params: { project: item.project } })
                }
                style={{ minHeight: 44, alignSelf: 'flex-start', justifyContent: 'center' }}
              >
                <Text style={{ color: colors.primary, fontWeight: '700' }}>
                  {t('Open project')}
                </Text>
              </Pressable>
            ) : null}
          </View>
        );
      case 'route':
        return <RouteChip text={item.text} resumed={item.resumed} />;
      case 'work':
        return <WorkView items={item.items} tools={item.tools} thoughts={item.thoughts} />;
      case 'aside':
        return <AsideView notes={item.notes} label={item.label} />;
      case 'checks':
        return <ChecksView entry={item} />;
      case 'media':
        return <EntryMedia entry={item} thread={id} onOpen={openMedia} />;
      case 'reports':
        return <ReportsLine entry={item} onMember={member} />;
      case 'foot':
        return (
          <FootView
            entry={item}
            onFiles={() => router.push({ pathname: '/thread/[id]/changes', params: { id } })}
          />
        );
      case 'live':
        return <LiveView entry={item} />;
      case 'ask':
        return <AskCard prompt={item.prompt} onAnswer={answer} />;
      case 'new':
        return <NewLine />;
    }
  };

  return (
    <KeyboardAvoidingView
      style={{ flex: 1, backgroundColor: colors.bg }}
      behavior={Platform.OS === 'ios' ? 'padding' : undefined}
      keyboardVerticalOffset={0}
    >
      <Header
        safeArea={!switchable}
        back={!switchable}
        title={brain ? BRAIN : (me?.name ?? (thread?.thread.title || t('New conversation')))}
        portrait={brain ? <BrainPortrait size={42} /> : undefined}
        subtitle={
          assistant
            ? working
              ? t('Working…')
              : me?.paused
                ? t('paused')
                : undefined
            : thread
              ? [
                  active ? titleOf(active) : null,
                  thread.thread.project,
                  t(STATE_LABELS[thread.thread.status]),
                ]
                  .filter(Boolean)
                  .join(' · ')
              : undefined
        }
        right={
          <HeaderButton
            icon="ellipsis-horizontal"
            label={t('More')}
            testID="conversation-menu"
            onPress={() => setMenu(true)}
          />
        }
      />
      {!thread && !data.loading ? <Empty text={data.error ?? t('Nothing here.')} /> : null}
      <View style={{ flex: 1 }}>
        <FlatList
          ref={list}
          style={{ flex: 1 }}
          inverted
          data={rows}
          // Reading further up is not moved by what arrives at the bottom; at the bottom it is
          // followed, as a chat does.
          maintainVisibleContentPosition={{ minIndexForVisible: 0, autoscrollToTopThreshold: 40 }}
          onScroll={onScroll}
          scrollEventThrottle={64}
          onScrollToIndexFailed={(info) => {
            // The rows above the line are not drawn yet: go near it, then once they are, to it.
            if (tries.current++ > 5) return;
            list.current?.scrollToOffset({
              offset: info.averageItemLength * info.index,
              animated: false,
            });
            setTimeout(
              () =>
                list.current?.scrollToIndex({
                  index: info.index,
                  viewPosition: 1,
                  animated: false,
                }),
              120,
            );
          }}
          keyExtractor={(e) => e.key}
          renderItem={render}
          keyboardShouldPersistTaps="handled"
          // A long conversation keeps about seven screens of rows (and faces) mounted, not twenty-one.
          initialNumToRender={14}
          windowSize={7}
          maxToRenderPerBatch={8}
          contentContainerStyle={{ paddingVertical: 8 }}
          ListHeaderComponent={
            proposals.length ? (
              <View>
                {proposals.map((r) => (
                  <ProposalCard
                    key={r.id}
                    routine={r}
                    onAnswer={async (allow) => {
                      await api?.routineAction(r.id, allow ? 'approve' : 'decline');
                      await loadResident();
                      await data.reload();
                    }}
                  />
                ))}
              </View>
            ) : undefined
          }
        />
        {away ? (
          <Pressable
            onPress={toLatest}
            accessibilityRole="button"
            accessibilityLabel={t(grew ? 'New messages' : 'Jump to recent')}
            testID="to-latest"
            style={{
              position: 'absolute',
              alignSelf: 'center',
              bottom: 10,
              minHeight: 36,
              paddingHorizontal: 16,
              borderRadius: 18,
              justifyContent: 'center',
              backgroundColor: colors.primary,
            }}
          >
            <Text style={{ color: colors.onPrimary, fontWeight: '700', fontSize: 13 }}>
              ↓ {t(grew ? 'New messages' : 'Jump to recent')}
            </Text>
          </Pressable>
        ) : null}
      </View>
      <LiveScreens thread={id} />
      <Composer
        safeArea={!switchable}
        placeholder={t(brain ? 'Message Orochi Brain…' : 'Message…')}
        focus={Boolean(reply)}
        initial={reply && reply !== '-' ? `@${reply} ` : undefined}
        working={working}
        candidates={(q) => mentionCandidates(q, members, thread)}
        onInterrupt={() => api?.interrupt(id)}
        attach
        onSend={async (text, files) => {
          // Each file goes to the desktop first; the message then names what it kept.
          const kept: string[] = [];
          for (const file of files)
            kept.push(await api!.keepUpload(id, file.name, await bytesOf(file)));
          // Writing reads everything above it: the line goes, and the view goes to the bottom.
          setSince(null);
          toLatest();
          await api!.send(id, text, kept);
          await Promise.all([api!.ensureHost(id).catch(() => {}), data.reload()]);
        }}
      />
      <EdgeOpen onOpen={() => setMenu(true)} />
      <Sheet
        visible={pressed !== null}
        title={pressed?.who}
        onClose={() => setPressed(null)}
        actions={
          pressed
            ? [
                {
                  label: t('Copy text'),
                  onPress: () => {
                    Clipboard.setStringAsync(pressed.text).catch(() => {});
                  },
                },
                ...(pressed.thread && summaries.some((x) => x.name === pressed.thread)
                  ? [{ label: t('Reply in thread'), onPress: () => member(pressed.thread!) }]
                  : []),
              ]
            : []
        }
      />
      <ThreadMenu
        thread={thread?.thread ?? null}
        visible={menu}
        onClose={() => setMenu(false)}
        onChanged={data.reload}
        drawer={{
          statusLabel: thread ? t(STATE_LABELS[thread.thread.status]) : '',
          nav: [
            {
              label: `${t('Threads')} (${summaries.length})`,
              badge: unread ? '•' : undefined,
              onPress: () => router.push({ pathname: '/thread/[id]/threads', params: { id } }),
            },
            {
              label: t('Browser'),
              onPress: () => router.push({ pathname: '/viewer/browser', params: { thread: id } }),
            },
            {
              label: t('Simulator'),
              onPress: () => router.push({ pathname: '/viewer/simulator', params: { thread: id } }),
            },
            {
              label: t('Terminal'),
              onPress: () => router.push({ pathname: '/viewer/terminal', params: { thread: id } }),
            },
            ...(assistant
              ? [
                  ...(check
                    ? [
                        {
                          label: t(check.paused ? 'Resume project check' : 'Pause project check'),
                          detail: [
                            t('Every 30 minutes'),
                            check.last_at ? `${t('Last check')} ${whenOf(check.last_at)}` : null,
                            t(projectCheckStatus(check)),
                          ]
                            .filter(Boolean)
                            .join(' · '),
                          onPress: async () => {
                            await api?.routineAction(check.id, check.paused ? 'resume' : 'pause');
                            await loadResident();
                          },
                        },
                      ]
                    : []),
                  {
                    label: me?.paused ? t('Resume') : t('Pause everything it has scheduled'),
                    onPress: async () => {
                      if (!me) return;
                      await api?.residentAction(me.name, me.paused ? 'resume' : 'pause');
                      await loadResident();
                    },
                  },
                  ...(switchable?.residents ?? [])
                    .filter((r) => r.thread_id !== id)
                    .map((r) => ({
                      label: t('Talk to {name}').replace(
                        '{name}',
                        isBrain(r.name) ? BRAIN : r.name,
                      ),
                      onPress: () => switchable?.onSwitch(r.thread_id),
                    })),
                ]
              : [
                  {
                    label: t('Files'),
                    onPress: () => router.push({ pathname: '/thread/[id]/files', params: { id } }),
                  },
                  {
                    label: t('Changes'),
                    onPress: () =>
                      router.push({ pathname: '/thread/[id]/changes', params: { id } }),
                  },
                  {
                    label: 'Git',
                    onPress: () => router.push({ pathname: '/thread/[id]/git', params: { id } }),
                  },
                  {
                    label: t('Work'),
                    onPress: () => router.push({ pathname: '/thread/[id]/work', params: { id } }),
                  },
                  {
                    label: t('Gallery'),
                    badge: gallery.length ? String(gallery.length) : undefined,
                    onPress: () =>
                      router.push({ pathname: '/thread/[id]/gallery', params: { id } }),
                  },
                ]),
          ],
        }}
      />
    </KeyboardAvoidingView>
  );
}
