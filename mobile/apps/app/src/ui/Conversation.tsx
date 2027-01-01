import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Alert,
  FlatList,
  Image,
  Platform,
  Pressable,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from 'react-native';
import { Text, TextInput } from './Text';
import { useVisibleScreen } from '../state/visible';
import { useRouter } from 'expo-router';
import {
  STATE_LABELS,
  buildTimeline,
  keepRows,
  draftKey,
  explainError,
  galleryOf,
  retainSnapshot,
  inCharge,
  LEVELS,
  levelOf,
  mentionCandidates,
  projectCheckStatus,
  quotaWait,
  summarizeThreads,
  toMs,
  waitStates,
  whenOf,
  withDays,
  withNewLine,
  type Entry,
  type Voice,
  type AppLink,
  seatLabel,
} from '@orochi/core';
import type { ResidentRow, RoutineRow, WorkNotice } from '@orochi/protocol';
import * as Clipboard from 'expo-clipboard';
import { useFollow } from '../state/open';
import { Icon } from './Icon';
import { sheer } from './theme';
import { useData } from '../state/data';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { useThreadData, type ThreadData } from '../state/thread';
import { BRAIN, BrainPortrait, brainSpeakerPortrait, isBrain } from './BrainPortrait';
import { useSimulators } from '../lib/live';
import { LiveScreens } from './LiveScreens';
import { Composer } from './Composer';
import { bytesOf } from '../lib/attach';
import {
  AskCard,
  AsideView,
  TroubleView,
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
import { ErrorState, ReadOnlyNote } from './Feedback';
import { Empty, Header, useWide } from './Screen';
import { SkeletonTimeline } from './Skeleton';
import { EdgeOpen } from './Drawer';
import { PeopleProvider } from './people/People';
import { SurfaceView } from './Surface';
import { Sheet } from './Sheet';
import { ThreadFooter } from './Threads';
import { useNow } from '../state/now';
import { useThreadSeen } from '../state/threadSeen';
import { TabsBadge, TabsDrawer } from './Tabs';
import { useTabScope, useTabs } from '../state/tabs';
import { ProposalCard } from './assistant/Bubbles';
import { AvoidKeyboard } from './keyboard';

/**
 * One conversation, as the phone draws it: the channel, its members and their threads. An
 * assistant is the same screen — its team is the conversation's own — with what only it has: a
 * pause switch, and the routines an agent proposed for the person to allow. It has no gallery,
 * changes, files, git or work, which are for code.
 */
type WorkTarget = Pick<WorkNotice, 'id' | 'target' | 'kind'>;

export function ConversationView({
  id,
  reply,
  work,
  switchable,
}: {
  id: string;
  reply?: string;
  work?: WorkTarget;
  switchable?: { residents: ResidentRow[]; onSwitch: (thread: string) => void };
}) {
  const data = useThreadData(id);
  return (
    <PeopleProvider thread={data.thread?.thread} members={data.members}>
      <ConversationBody id={id} reply={reply} work={work} data={data} switchable={switchable} />
    </PeopleProvider>
  );
}

function ConversationBody({
  id,
  reply,
  work,
  data,
  switchable,
}: {
  id: string;
  reply?: string;
  work?: WorkTarget;
  data: ThreadData;
  switchable?: { residents: ResidentRow[]; onSwitch: (thread: string) => void };
}) {
  const { api, client, active, titleOf } = useSession();
  const { prompts: openPrompts, projects, residents, seats, refresh, connection } = useData();
  // A conversation drawn from the phone's own record is the past: a request read then may be
  // answered or gone, so none is drawn, and nothing is sent until its desktop answers again.
  const cached = data.cachedAt !== null;
  const prompts = useMemo(() => (cached ? [] : openPrompts), [cached, openPrompts]);
  const readOnly = data.access === 'offline';
  const pending = data.access === 'pending';
  // The list's own row names the conversation while its messages are still on their way.
  const listed = useMemo(
    () => projects.flatMap((p) => p.threads).find((th) => th.id === id)?.title,
    [projects, id],
  );
  const focused = useVisibleScreen();
  const wide = useWide();
  const { colors, t, lang } = usePrefs();
  const router = useRouter();
  const follow = useFollow();
  const [menu, setMenu] = useState(false);
  const [levels, setLevels] = useState(false);
  // The policy for all projects, while the person writes it; null when the sheet is closed.
  const [policy, setPolicy] = useState<string | null>(null);
  // What was just chosen, until the thread read back says so.
  const [chosenLevel, setChosenLevel] = useState<string | null>(null);
  const sims = useSimulators(id, 5000, focused && !cached);
  const openTabs = useTabs(useTabScope(id));
  const [pressed, setPressed] = useState<Voice | null>(null);
  const { thread, said, members } = data;
  const unreadNotifications = thread?.thread.unread_notifications ?? 0;
  const now = useNow();
  const { seen } = useThreadSeen(id);
  const me = residents.find((r) => r.thread_id === id) ?? null;
  const [routines, setRoutines] = useState<RoutineRow[]>([]);
  const check = routines.find((r) => r.id.startsWith('brain-check-'));
  const proposals = routines.filter((r) => r.proposed);
  const assistant = Boolean(switchable || me);
  const brain = isBrain(
    me?.name ?? switchable?.residents.find((resident) => resident.thread_id === id)?.name,
  );
  const loadResident = useCallback(async () => {
    if (!api) return;
    const rows = await api.routines().catch(() => null);
    if (rows)
      setRoutines((old) =>
        retainSnapshot(
          old,
          rows.filter((r) => r.thread_id === id),
        ),
      );
  }, [api, id]);
  // A proposal arrives with the reply that made it, so it is read again as the conversation
  // moves, and now and then for a run that ended elsewhere.
  useEffect(() => {
    if (focused && !cached && data.thread) void loadResident();
  }, [loadResident, focused, cached, data.thread?.thread.status, !!data.thread]);
  useEffect(() => {
    if (!focused || cached) return;
    const timer = setInterval(loadResident, 15000);
    return () => clearInterval(timer);
  }, [loadResident, focused, cached]);

  // Where the person last left it, read once as it opens: the "New" line stays put while it is
  // open, as Slack's does, though opening it moves the mark on.
  const [since, setSince] = useState<number | null | undefined>(undefined);
  useEffect(() => {
    if (since === undefined && thread) setSince(thread.thread.seen_at ?? null);
  }, [thread, since]);
  // Posts are not items, so the unread count does not see them; the mark is moved for them too.
  const lastSaid = useMemo(() => said.reduce((m, l) => Math.max(m, toMs(l.at) ?? 0), 0), [said]);
  useEffect(() => {
    // Opening a conversation reads it: the unread count and mentions clear.
    if (
      api &&
      thread &&
      !cached &&
      (thread.thread.unread > 0 ||
        (focused && unreadNotifications > 0) ||
        thread.thread.mentions ||
        lastSaid > (thread.thread.seen_at ?? Infinity))
    ) {
      api
        .seen(id, focused)
        .then(() => api.seeMentions(id))
        .then(refresh)
        .catch(() => {});
    }
  }, [
    api,
    id,
    thread?.thread.unread,
    thread?.thread.mentions,
    lastSaid,
    focused,
    unreadNotifications,
    cached,
  ]); // eslint-disable-line react-hooks/exhaustive-deps

  const drawn = useRef<Entry[]>([]);
  // Dismissing the unread marker on send must not rebuild a long conversation.
  const timeline = useMemo(() => {
    const next = thread ? withDays(buildTimeline({ thread, said, members, prompts })) : [];
    return (drawn.current = keepRows(drawn.current, next));
    // Seen markers, unread counts and sidebar titles are not timeline rows.
  }, [
    thread?.thread.id,
    thread?.thread.status,
    thread?.running_turn,
    thread?.items,
    thread?.seats,
    thread?.files,
    said,
    members,
    prompts,
  ]);
  const entries = useMemo(() => withNewLine(timeline, since), [timeline, since]);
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

  const openedWork = useRef<number | null>(null);
  useEffect(() => {
    if (
      !work ||
      !thread ||
      !Number.isSafeInteger(work.id) ||
      work.id < 1 ||
      openedWork.current === work.id
    )
      return;
    const index = rows.findIndex((entry) => {
      switch (work.kind) {
        case 'action':
          return entry.type === 'ask' && entry.prompt.id === work.target;
        case 'brain':
          return (
            (entry.type === 'brain-check-report' || (entry.type === 'post' && !entry.voice.mine)) &&
            entry.turn === work.target
          );
        case 'completed':
          return entry.type === 'post' && entry.turn === work.target && !entry.voice.mine;
      }
    });
    if (index < 0 && data.loading) return;
    openedWork.current = work.id;
    void client?.seeWorkNotice(work.id).catch(() => {});
    if (index < 0) return;
    tries.current = 0;
    setTimeout(
      () => list.current?.scrollToIndex({ index, viewPosition: 0.5, animated: false }),
      100,
    );
  }, [work, thread, rows, data.loading, client]);

  // Away from the bottom, a way back to it, which says so when something came meanwhile.
  const [away, setAway] = useState(false);
  const [dock, setDock] = useState(0);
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
    [
      thread?.thread.id,
      thread?.thread.status,
      thread?.thread.agents,
      thread?.running_turn,
      thread?.items,
      thread?.seats,
      said,
      members,
      lang,
    ],
  );
  // By the names themselves: the members are read anew at every change, their names seldom are.
  const names = [
    'lead',
    (thread?.thread.names?.lead ?? 'lead').toLowerCase(),
    ...members.flatMap((m) => [m.name, m.display_name || m.name].map((name) => name.toLowerCase())),
  ].join('\n');
  const known = useMemo(() => new Set(names.split('\n')), [names]);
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
    () => (menu && thread ? galleryOf(thread.items, { thread: id, cwd: thread.thread.cwd }) : []),
    [menu, thread?.items, thread?.thread.cwd, id],
  );
  const working = thread?.thread.status === 'working';
  // Use the desktop's turn identity only. Older timeline items may belong to another request.
  const requestTurn = thread?.running_turn;
  const canStopRequest =
    !cached &&
    !data.error &&
    connection === 'open' &&
    thread?.thread.id === id &&
    !!requestTurn &&
    seats.some(
      (seat) =>
        seat.thread_id === id &&
        seat.turn === requestTurn &&
        !seat.lead &&
        !thread.seats.some((s) => s.seat_id === seat.seat_id && inCharge(s)),
    );
  const [stoppingRequest, setStoppingRequest] = useState(false);
  const stopMember = async (seatId: string) => {
    if (!api || cached || data.error || connection !== 'open') return;
    try {
      await api.stopSeat(id, seatId);
    } catch {
      Alert.alert(t('Could not stop it.'));
    } finally {
      await Promise.allSettled([data.reload(), refresh()]);
    }
  };
  const stopRequest = async (turn: string) => {
    if (!api || stoppingRequest) return;
    setStoppingRequest(true);
    try {
      const stopped = await api.stopRequest(id, turn);
      if (stopped === false) {
        Alert.alert(t('This request is no longer running or has already been stopped.'));
      } else if (stopped !== true) {
        Alert.alert(t('Could not stop everyone on this request.'));
      }
    } catch {
      Alert.alert(t('Could not stop everyone on this request.'));
    } finally {
      await Promise.allSettled([data.reload(), refresh()]);
      setStoppingRequest(false);
    }
  };
  const wait = cached ? null : quotaWait(thread?.thread, id);
  const [cancelling, setCancelling] = useState(false);
  const cancelWait = async () => {
    if (!api || !wait?.since || cancelling || connection !== 'open') return;
    setCancelling(true);
    try {
      const cancelled = await api.cancelWait(id, wait.since);
      if (!cancelled) Alert.alert(t('This wait has already ended.'));
    } catch (error) {
      const message = explainError(error);
      Alert.alert(t(message.title), message.hint ? t(message.hint) : undefined);
    } finally {
      setCancelling(false);
      // A lost response may still mean the desktop accepted the cancellation.
      await Promise.allSettled([data.reload(), refresh()]);
    }
  };
  const runningTurn = !thread
    ? null
    : thread.running_turn !== undefined
      ? thread.running_turn
      : working
        ? thread.items.at(-1)?.turn
        : null;

  const openReply = useCallback(
    (voice: Voice) => {
      if (voice.root)
        router.push({
          pathname: '/thread/[id]/member/[name]',
          params: { id, name: voice.mine ? 'lead' : voice.who, root: voice.root },
        });
    },
    [router, id],
  );
  const member = useCallback(
    (name: string) => router.push({ pathname: '/thread/[id]/member/[name]', params: { id, name } }),
    [router, id],
  );
  // Kept between drawings, as everything a post is given is: a new one draws every post again.
  const openMedia = useCallback(
    (mid: string) => router.push({ pathname: '/viewer/media', params: { thread: id, id: mid } }),
    [router, id],
  );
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
            onReply={openReply}
            onOpenThread={member}
            onOpenMedia={openMedia}
          />
        );
      case 'day':
        return <DayRow at={item.at} />;
      case 'bar': {
        const s = summaries.find((x) => x.name.toLowerCase() === item.bar.name.toLowerCase());
        const worker = members.find((m) => m.name.toLowerCase() === item.bar.name.toLowerCase());
        const label = (key: string) => {
          const given =
            members.find((m) => m.name.toLowerCase() === key.toLowerCase())?.display_name ||
            thread?.thread.names?.[key.toLowerCase()];
          return [given, key === 'lead' ? t('lead') : key].filter(Boolean).join(' · ');
        };
        const seat = thread?.seats.find((row) => row.seat_id === worker?.seat_id);
        const assigned = worker?.live && seat?.background && !seat.origin?.startsWith('user-');
        const canStop =
          assigned &&
          !cached &&
          !data.error &&
          connection === 'open' &&
          seats.some((live) => live.thread_id === id && live.seat_id === worker.seat_id);
        return s ? (
          <View>
            <ThreadFooter
              s={s}
              member={label(s.name)}
              owner={assigned ? label(worker.manager || 'lead') : undefined}
              task={assigned ? worker.title : null}
              progress={assigned ? seat.peer_status || worker.doing?.split('\n')[0] : undefined}
              seenAt={seen[s.name.toLowerCase()]}
              now={now}
              onPress={() => member(s.name)}
            />
            {canStop ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={t('Stop') + ' · ' + label(s.name)}
                onPress={() => stopMember(worker.seat_id)}
                style={{
                  alignSelf: 'flex-end',
                  minHeight: 44,
                  paddingHorizontal: 16,
                  justifyContent: 'center',
                }}
              >
                <Text style={{ color: colors.sub }}>{t('Stop')}</Text>
              </Pressable>
            ) : null}
          </View>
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
                    onPress={() => follow({ kind: 'thread', id: update.thread })}
                    style={{ justifyContent: 'center', minHeight: 44 }}
                  >
                    <Text style={{ color: colors.primary, fontWeight: '700' }}>
                      {[update.project, update.title].filter(Boolean).join(' · ') ||
                        t('Open conversation')}
                    </Text>
                  </Pressable>
                  <Text selectable style={{ color: colors.text, lineHeight: 21 }}>
                    {update.kind === 'suggestion' ? `${t('Suggestion')}: ` : ''}
                    {update.summary}
                  </Text>
                </View>
              ))}
            </View>
          </View>
        );
      case 'project': {
        // A card with somewhere to go is a link, whole: the conversation the work went to, or
        // the project where there is no conversation yet.
        const to: AppLink | null = item.thread
          ? { kind: 'thread', id: item.thread }
          : item.project
            ? { kind: 'project', id: item.project }
            : null;
        const body = (
          <>
            <View style={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
              <Text style={{ flex: 1, color: colors.text, fontWeight: '700' }}>
                {item.action ? t(item.name) : item.name}
              </Text>
              {to ? <Icon name="chevron-forward" size={18} color={colors.primary} /> : null}
            </View>
            <Text style={{ color: colors.sub, fontSize: 13 }}>{t(item.status)}</Text>
            <Text selectable={!to} style={{ color: colors.sub, fontSize: 12 }}>
              {item.path}
            </Text>
            {item.repository ? (
              <Text selectable={!to} style={{ color: colors.sub, fontSize: 12 }}>
                {item.repository}
              </Text>
            ) : null}
            {(item.waits ?? []).map((wait) => (
              <Text key={wait.project + wait.title} style={{ color: colors.sub, fontSize: 12 }}>
                {t('Waits for')} {[wait.project, wait.title].filter(Boolean).join(' · ')} —{' '}
                {t(waitStates[wait.state] ?? '')}
              </Text>
            ))}
            {item.error ? (
              <Text selectable={!to} style={{ color: colors.text }}>
                {item.error}
              </Text>
            ) : null}
            {to ? (
              <Text style={{ color: colors.primary, fontWeight: '700', marginTop: 4 }}>
                {t(
                  to.kind === 'project'
                    ? 'Open project'
                    : item.action
                      ? 'Open conversation'
                      : 'Open development conversation',
                )}
              </Text>
            ) : null}
          </>
        );
        const frame = {
          padding: 12,
          marginVertical: 6,
          gap: 5,
          borderRadius: 10,
          borderWidth: 1,
          borderColor: to ? colors.primary : colors.line,
        };
        return to ? (
          <Pressable
            accessibilityRole="link"
            onPress={() => follow(to)}
            style={({ pressed }) => [frame, pressed ? { opacity: 0.6 } : null]}
          >
            {body}
          </Pressable>
        ) : (
          <View style={frame}>{body}</View>
        );
      }
      case 'route':
        return <RouteChip text={item.text} resumed={item.resumed} />;
      case 'work':
        return (
          <WorkView
            items={item.items}
            ctx={ctx}
            live={!!runningTurn && item.items[0]?.turn === runningTurn}
          />
        );
      case 'aside':
        return <AsideView notes={item.notes} label={item.label} />;
      case 'trouble':
        return <TroubleView text={item.text} />;
      case 'checks':
        return <ChecksView entry={item} />;
      case 'media':
        return <EntryMedia entry={item} thread={id} onOpen={openMedia} />;
      case 'surface':
        return (
          <SurfaceView
            surface={item.surface}
            thread={id}
            live={item.live}
            ctx={ctx}
            onReply={async (text) => {
              setSince(null);
              toLatest();
              await api!.send(id, text, []);
              await Promise.all([api!.ensureHost(id).catch(() => {}), data.reload()]);
            }}
          />
        );
      case 'reports':
        return <ReportsLine entry={item} onMember={member} />;
      case 'foot':
        return (
          <FootView
            entry={item}
            onFiles={() => router.navigate({ pathname: '/thread/[id]/changes', params: { id } })}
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
    <AvoidKeyboard style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        safeArea={!switchable}
        back={!switchable}
        title={
          brain ? BRAIN : (me?.name ?? (thread?.thread.title || listed || t('New conversation')))
        }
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
                  readOnly
                    ? t('Last known')
                    : pending
                      ? null
                      : t(STATE_LABELS[thread.thread.status]),
                ]
                  .filter(Boolean)
                  .join(' · ')
              : undefined
        }
        onTitlePress={
          assistant
            ? undefined
            : () => router.push({ pathname: '/thread/[id]/details', params: { id } })
        }
        titleHint={t('Conversation details')}
        right={
          <TabsBadge
            count={openTabs.length + sims.open.length}
            testID="conversation-menu"
            onPress={() => setMenu(true)}
          />
        }
      />
      {work?.kind === 'action' &&
      thread &&
      !data.loading &&
      !prompts.some((prompt) => prompt.id === work.target) ? (
        <Empty text={t('This request is no longer pending.')} />
      ) : null}
      <View style={{ flex: 1 }}>
        {thread ? null : (
          <View style={{ position: 'absolute', top: 0, left: 0, right: 0 }}>
            {data.loading ? (
              <SkeletonTimeline />
            ) : data.error ? (
              <ErrorState error={data.error} onRetry={data.reload} />
            ) : (
              <Empty text={t('Nothing here.')} />
            )}
          </View>
        )}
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
          // Inverted: the top padding is what shows at the bottom, under the floating field.
          contentContainerStyle={{ paddingBottom: 8, paddingTop: 8 + dock, ...wide }}
          // Inverted: the end is the top, where the turns before are read.
          onEndReached={data.earlier && !cached ? () => void data.loadEarlier() : undefined}
          onEndReachedThreshold={0.6}
          ListFooterComponent={
            data.earlier && !cached ? (
              <Pressable
                onPress={() => void data.loadEarlier()}
                accessibilityRole="button"
                testID="show-earlier"
                style={{ alignSelf: 'center', paddingVertical: 12, paddingHorizontal: 16 }}
              >
                <Text style={{ color: colors.sub, fontSize: 13 }}>
                  {t('Show earlier messages')}
                </Text>
              </Pressable>
            ) : undefined
          }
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
        {focused && !cached ? <LiveScreens sims={sims} key={id} thread={id} away={away} /> : null}
        {away ? (
          <Pressable
            onPress={toLatest}
            accessibilityRole="button"
            accessibilityLabel={t(grew ? 'New messages' : 'Jump to recent')}
            hitSlop={{ top: 4, bottom: 4 }}
            testID="to-latest"
            style={{
              position: 'absolute',
              alignSelf: 'center',
              bottom: 10 + dock,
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
        {/* The field floats over the timeline, which goes on beneath it. */}
        <View
          pointerEvents="box-none"
          onLayout={(e) => setDock(Math.round(e.nativeEvent.layout.height))}
          style={{ position: 'absolute', left: 0, right: 0, bottom: 0 }}
        >
          {readOnly ? (
            <View style={wide}>
              <ReadOnlyNote
                at={data.cachedAt!}
                onRetry={() => Promise.all([data.reload(), refresh()])}
              />
            </View>
          ) : null}
          {wait ? (
            <View
              style={[
                wide,
                { flexDirection: 'row', alignItems: 'center', paddingHorizontal: 14, gap: 12 },
              ]}
              testID="quota-wait"
            >
              <Icon name="time-outline" size={18} color={colors.sub} />
              <Text style={{ flex: 1, color: colors.text, fontSize: 13 }}>
                {t('Waiting for a limit to lift')}
                {wait.reset
                  ? ' · ' +
                    new Date(wait.reset).toLocaleString(lang, {
                      month: 'numeric',
                      day: 'numeric',
                      hour: 'numeric',
                      minute: '2-digit',
                    })
                  : ''}
              </Text>
              {wait.since && api && connection === 'open' ? (
                <Pressable
                  onPress={cancelWait}
                  disabled={cancelling}
                  accessibilityRole="button"
                  accessibilityLabel={t('Cancel wait')}
                  accessibilityState={{ busy: cancelling, disabled: cancelling }}
                  testID="cancel-wait"
                  style={{ minHeight: 44, justifyContent: 'center', opacity: cancelling ? 0.5 : 1 }}
                >
                  <Text style={{ fontWeight: '600', color: colors.primary }}>
                    {t('Cancel wait')}
                  </Text>
                </Pressable>
              ) : null}
            </View>
          ) : null}
          {readOnly ? null : (
            <View
              style={[
                wide,
                {
                  flexDirection: 'row',
                  flexWrap: 'wrap',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  columnGap: 12,
                  paddingHorizontal: 12,
                  paddingTop: 4,
                },
              ]}
            >
              <Pressable
                onPress={() => setLevels(true)}
                accessibilityRole="button"
                accessibilityLabel={`${t('How far should Orochi take each request?')} ${
                  levelOf(chosenLevel ?? thread?.level).name[lang]
                }`}
                disabled={pending}
                testID="composer-level"
                hitSlop={6}
                style={{
                  paddingHorizontal: 10,
                  paddingVertical: 4,
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: colors.line,
                  backgroundColor: sheer(colors.card),
                }}
              >
                <Text
                  style={{
                    fontSize: 12,
                    fontWeight: '600',
                    color:
                      levelOf(chosenLevel ?? thread?.level).key === 'standard'
                        ? colors.sub
                        : colors.primary,
                  }}
                >
                  {levelOf(chosenLevel ?? thread?.level).name[lang]} ▾
                </Text>
              </Pressable>
              {canStopRequest && requestTurn && api ? (
                <Pressable
                  key={JSON.stringify([active?.key, id, requestTurn])}
                  onPress={() => stopRequest(requestTurn)}
                  disabled={stoppingRequest}
                  accessibilityRole="button"
                  accessibilityLabel={t('Stop everyone on this request')}
                  accessibilityState={{ busy: stoppingRequest, disabled: stoppingRequest }}
                  testID="stop-request"
                  style={{
                    minHeight: 44,
                    justifyContent: 'center',
                    opacity: stoppingRequest ? 0.5 : 1,
                  }}
                >
                  <Text style={{ color: colors.danger, fontSize: 13, fontWeight: '600' }}>
                    {t('Stop everyone on this request')}
                  </Text>
                </Pressable>
              ) : null}
            </View>
          )}
          <Sheet
            visible={levels}
            title={t('How far should Orochi take each request?')}
            onClose={() => setLevels(false)}
            actions={LEVELS.map((level) => ({
              label: level.name[lang],
              detail: t(level.describe),
              selected: level.key === levelOf(chosenLevel ?? thread?.level).key,
              onPress: () => {
                setLevels(false);
                setChosenLevel(level.key);
                api
                  ?.setLevel(id, level.key)
                  .then(() => data.reload())
                  .catch(() => setChosenLevel(null));
              },
            }))}
          />
          {readOnly ? null : (
            <Composer
              // One draft per conversation: what was being written is there on coming back.
              key={`${active?.key}/${id}`}
              draftKey={draftKey(active?.key, id)}
              pending={pending}
              safeArea={false}
              floating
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
                await api!.send(id, text, kept);
                // The desktop accepted it. Synchronization can finish independently.
                setSince(null);
                toLatest();
                void api!.ensureHost(id).catch(() => {});
                void data.reload();
              }}
            />
          )}
        </View>
      </View>
      <EdgeOpen onOpen={() => setMenu(true)} />
      <Sheet
        visible={policy !== null}
        title={t('Policy for all projects')}
        onClose={() => setPolicy(null)}
        actions={[
          {
            label: t('Save'),
            onPress: async () => {
              if (!me || policy === null) return;
              const saved = await api?.saveResidentPolicy(me.name, policy).catch(() => null);
              if (!saved) Alert.alert(t('Could not save the policy.'));
              else if (saved.left_out.length)
                Alert.alert(
                  t('Left out, because no agent may be told this'),
                  saved.left_out.join('\n'),
                );
            },
          },
        ]}
      >
        <TextInput
          value={policy ?? ''}
          onChangeText={setPolicy}
          multiline
          accessibilityLabel={t('Policy for all projects')}
          placeholder={t('One rule a line. Empty clears it.')}
          placeholderTextColor={colors.sub}
          style={{
            color: colors.text,
            backgroundColor: colors.raised,
            borderRadius: 12,
            padding: 12,
            minHeight: 160,
            maxHeight: 320,
            marginBottom: 12,
            textAlignVertical: 'top',
          }}
        />
      </Sheet>
      <Sheet
        visible={pressed !== null}
        title={
          pressed
            ? pressed.mine
              ? t('you')
              : me && pressed.who === 'lead'
                ? me.name
                : seatLabel(thread?.thread, pressed.who, t)
            : undefined
        }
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
                ...(pressed.root
                  ? [{ label: t('Reply in thread'), onPress: () => openReply(pressed) }]
                  : pressed.thread && summaries.some((x) => x.name === pressed.thread)
                    ? [{ label: t('Reply in thread'), onPress: () => member(pressed.thread!) }]
                    : []),
              ]
            : []
        }
      />
      <TabsDrawer
        visible={menu}
        onClose={() => setMenu(false)}
        thread={id}
        current="chat"
        look={
          assistant
            ? []
            : [
                {
                  label: 'Git',
                  icon: 'git-branch-outline',
                  onPress: () => router.push({ pathname: '/thread/[id]/git', params: { id } }),
                },
                {
                  label: t('Gallery'),
                  icon: 'images-outline',
                  badge: gallery.length ? String(gallery.length) : undefined,
                  onPress: () => router.push({ pathname: '/thread/[id]/gallery', params: { id } }),
                },
              ]
        }
        more={
          assistant
            ? {
                title: me?.name && !isBrain(me.name) ? me.name : BRAIN,
                tools: [
                  ...(check
                    ? [
                        {
                          label: t(check.paused ? 'Resume project check' : 'Pause project check'),
                          icon: 'time-outline' as const,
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
                  ...(me && isBrain(me.name)
                    ? [
                        {
                          label: t('Policy for all projects'),
                          icon: 'document-text-outline' as const,
                          detail: t(
                            'What every agent in every project is told holds for all your work',
                          ),
                          onPress: async () => {
                            const read = await api?.residentPolicy().catch(() => null);
                            if (read) setPolicy(read.policy);
                            else Alert.alert(t('Could not read the policy.'));
                          },
                        },
                      ]
                    : []),
                  {
                    label: me?.paused ? t('Resume') : t('Pause everything it has scheduled'),
                    icon: me?.paused ? ('play-outline' as const) : ('pause-outline' as const),
                    onPress: async () => {
                      if (!me) return;
                      await api?.residentAction(me.name, me.paused ? 'resume' : 'pause');
                      await refresh();
                      await loadResident();
                    },
                  },
                  ...(switchable?.residents ?? [])
                    .filter((r) => r.thread_id !== id)
                    .map((r) => ({
                      icon: 'chatbubble-outline' as const,
                      label: t('Talk to {name}').replace(
                        '{name}',
                        isBrain(r.name) ? BRAIN : r.name,
                      ),
                      onPress: () => switchable?.onSwitch(r.thread_id),
                    })),
                ],
              }
            : undefined
        }
      />
    </AvoidKeyboard>
  );
}
