import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Alert,
  FlatList,
  Platform,
  Pressable,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from 'react-native';
import { Text } from '../../../../../src/ui/Text';
import { useLocalSearchParams, useRouter } from 'expo-router';
import * as Clipboard from 'expo-clipboard';
import {
  buildMemberThread,
  latestReplyAt,
  mentionCandidates,
  newReplyCount,
  needsLabel,
  plural,
  threadView,
  messageLines,
  withNewThreadLine,
  type ThreadLine,
  type Voice,
  seatLabel,
} from '@orochi/core';
import { useNow } from '../../../../../src/state/now';
import { usePrefs } from '../../../../../src/state/prefs';
import { useSession } from '../../../../../src/state/session';
import { useThreadData, type ThreadData } from '../../../../../src/state/thread';
import { useThreadSeen } from '../../../../../src/state/threadSeen';
import { Composer } from '../../../../../src/ui/Composer';
import { DayRow, DividerView, NewLine, PostView, WorkView } from '../../../../../src/ui/Entries';
import { LiveFace } from '../../../../../src/ui/people/LiveFace';
import { PeopleProvider, usePeople } from '../../../../../src/ui/people/People';
import { Empty, Header, HeaderButton, useWide } from '../../../../../src/ui/Screen';
import { useRefresh } from '../../../../../src/ui/useOverviewRefresh';
import { ErrorState, ReadOnlyNote } from '../../../../../src/ui/Feedback';
import { SkeletonTimeline } from '../../../../../src/ui/Skeleton';
import { useData } from '../../../../../src/state/data';
import { draftKey } from '@orochi/core';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { Sheet, TextPrompt } from '../../../../../src/ui/Sheet';
import { AvoidKeyboard } from '../../../../../src/ui/keyboard';

export default function MemberThread() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const data = useThreadData(id);
  return (
    <PeopleProvider thread={data.thread?.thread} members={data.members}>
      <MemberBody data={data} />
    </PeopleProvider>
  );
}

function MemberBody({ data }: { data: ThreadData }) {
  const { id, name, root } = useLocalSearchParams<{ id: string; name: string; root?: string }>();
  const seenKey = root ?? name;
  const router = useRouter();
  const openReply = root
    ? undefined
    : (voice: Voice) => {
        if (voice.root)
          router.push({
            pathname: '/thread/[id]/member/[name]',
            params: { id, name: voice.mine ? name : voice.who, root: voice.root },
          });
      };
  const { api, active } = useSession();
  const { colors, t, lang } = usePrefs();
  const { refresh } = useData();
  const insets = useSafeAreaInsets();
  const refreshControl = useRefresh(data.reload);
  const wide = useWide();
  const readOnly = data.access === 'offline';
  const now = useNow();
  const [also, setAlso] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [pressed, setPressed] = useState<Voice | null>(null);
  const { thread, said, members } = data;
  const people = usePeople();
  const member = people.member(name);
  const { seen, ready, mark } = useThreadSeen(id);
  const built = useMemo(
    () =>
      thread
        ? root
          ? { lines: messageLines({ thread, said, members }, root), head: null }
          : buildMemberThread({ thread, said, members, name })
        : null,
    [thread, said, members, name, root],
  );
  const view = useMemo(() => (built ? threadView(built.lines) : null), [built]);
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
    () => ({ thread: id, cwd: thread?.thread.cwd, known }),
    [id, thread?.thread.cwd, known],
  );

  // Where the reader is: at the bottom, or scrolled up with replies that arrived since.
  const list = useRef<FlatList<ThreadLine>>(null);
  // `stick`: the reader was at the bottom when the last scroll ended, so new content is followed.
  const stick = useRef(true);
  const geo = useRef({ y: 0, view: 0, content: 0 });
  const done = useRef(false);
  const initialSeen = useRef<number | null | undefined>(undefined);
  const [laidOut, setLaidOut] = useState(false);
  const [anchor, setAnchor] = useState<number | null>(null);
  const [away, setAway] = useState(false);
  const latest = built ? latestReplyAt(built.lines) : null;
  // Slack's "New" line above the first reply since the thread was last read, fixed as it opens.
  const [lastRead, setLastRead] = useState<number | null | undefined>(undefined);
  const replies = useMemo(() => withNewThreadLine(view?.replies ?? [], lastRead), [view, lastRead]);

  // The web build never reports a content size; a short wait stands in for it.
  useEffect(() => {
    if (!view) return;
    const timer = setTimeout(() => setLaidOut(true), 120);
    return () => clearTimeout(timer);
  }, [!!view]); // eslint-disable-line react-hooks/exhaustive-deps

  // Opening: the first reply not seen yet (or the bottom), then everything counts as seen.
  useEffect(() => {
    if (!ready || !view || initialSeen.current !== undefined) return;
    initialSeen.current = seen[seenKey.toLowerCase()] ?? null;
    setLastRead(initialSeen.current);
  }, [ready, view, seen, seenKey]);
  useEffect(() => {
    if (done.current || !laidOut || !ready || !view || lastRead === undefined) return;
    done.current = true;
    const line = replies.findIndex((l) => l.type === 'new');
    const at = line < 0 ? null : line;
    if (at !== null && at > 1) {
      list.current?.scrollToIndex({ index: at, viewPosition: 0.1, animated: false });
      stick.current = false;
    } else if (at !== null) {
      list.current?.scrollToOffset({ offset: 0, animated: false });
      stick.current = false;
    } else {
      list.current?.scrollToEnd({ animated: false });
    }
    setAnchor(latest);
    mark(seenKey, latest);
    setAway(geo.current.content > 0 ? !atEnd() : !stick.current);
  }, [laidOut, ready, view, replies, latest, mark, seenKey, lastRead]);

  // New replies: follow them at the bottom, otherwise offer to jump.
  useEffect(() => {
    if (!done.current || latest === null) return;
    if (stick.current) {
      setAnchor(latest);
      mark(seenKey, latest);
    }
  }, [latest, mark, seenKey]);
  const pending = built && away ? newReplyCount(built.lines, anchor) : 0;

  const atEnd = () => geo.current.y + geo.current.view >= geo.current.content - 48;
  const onScroll = useCallback(
    (e: NativeSyntheticEvent<NativeScrollEvent>) => {
      const { contentOffset, contentSize, layoutMeasurement } = e.nativeEvent;
      geo.current = {
        y: contentOffset.y,
        view: layoutMeasurement.height,
        content: contentSize.height,
      };
      const end = atEnd();
      stick.current = end;
      setAway(!end);
      if (end && latest !== null) {
        setAnchor(latest);
        mark(seenKey, latest);
      }
    },
    [latest, mark, seenKey],
  );
  const onContent = (_w: number, h: number) => {
    geo.current.content = h;
    setLaidOut(true);
    if (done.current && stick.current) list.current?.scrollToEnd({ animated: false });
    else if (done.current) setAway(!atEnd());
  };

  const render = ({ item }: { item: ThreadLine }) => {
    switch (item.type) {
      case 'post':
        return (
          <PostView
            voice={item.voice}
            run={item.run}
            ctx={ctx}
            report={item.report}
            inThread
            onReply={openReply}
            onLongPress={setPressed}
          />
        );
      case 'work':
        return <WorkView items={item.items} ctx={ctx} live={!!member?.live} quiet />;
      case 'divider':
        return <DividerView at={item.at} where={item.where} />;
      case 'day':
        return <DayRow at={item.at} />;
      case 'new':
        return <NewLine />;
      case 'parent':
        return null;
    }
  };

  const count = view?.count ?? 0;
  const head = (
    <View>
      {view?.parent ? (
        <PostView
          voice={view.parent}
          run={false}
          ctx={ctx}
          inThread
          onReply={openReply}
          onLongPress={setPressed}
        />
      ) : null}
      <View
        style={{
          flexDirection: 'row',
          alignItems: 'center',
          gap: 10,
          marginTop: 12,
          marginBottom: 6,
          paddingHorizontal: 12,
        }}
      >
        <Text testID="thread-count" style={{ color: colors.sub, fontSize: 13, fontWeight: '700' }}>
          {count === 0 ? t('No replies yet') : plural(count, 'reply', 'replies', lang)}
        </Text>
        <View style={{ flex: 1, height: 1, backgroundColor: colors.line }} />
      </View>
    </View>
  );
  const foot = <LiveLine name={name} />;

  const needs = built?.head?.needs;
  return (
    <AvoidKeyboard style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={root ? t('Reply in thread') : people.label(name)}
        subtitle={root ? people.label(name) : thread?.thread.title || t('New conversation')}
        right={
          member && !root ? (
            <HeaderButton
              icon="create-outline"
              label={t('Rename member')}
              onPress={() => setRenaming(true)}
            />
          ) : undefined
        }
      />
      <TextPrompt
        visible={renaming}
        title={t('Member name for @mentions')}
        initial={member?.display_name ?? member?.name}
        confirm={t('Save')}
        onClose={() => setRenaming(false)}
        onSubmit={async (value) => {
          if (!api || !member) return;
          try {
            await api.renameMember(id, member.name, value);
            await data.reload();
          } catch (error) {
            const message = t(error instanceof Error ? error.message : String(error));
            if (Platform.OS === 'web') globalThis.alert(message);
            else Alert.alert(t('Rename member'), message);
          }
        }}
      />
      {needs ? (
        <View style={{ backgroundColor: colors.code, padding: 8, paddingHorizontal: 12 }}>
          <Text style={{ color: colors.text, fontWeight: '700', fontSize: 13 }}>
            {needsLabel(needs, lang)}
          </Text>
        </View>
      ) : null}
      {!thread && data.loading ? <SkeletonTimeline posts={3} /> : null}
      {!thread && !data.loading && data.error ? (
        <ErrorState error={data.error} onRetry={data.reload} />
      ) : null}
      {built && built.lines.length === 0 ? (
        <Empty
          icon="chatbubble-ellipses-outline"
          text={t('Nothing has been said in this thread yet.')}
        />
      ) : null}
      <View style={{ flex: 1 }}>
        <FlatList
          ref={list}
          data={replies}
          keyExtractor={(l) => l.key}
          renderItem={render}
          ListHeaderComponent={head}
          ListFooterComponent={foot}
          contentContainerStyle={{ paddingBottom: 12, ...wide }}
          keyboardShouldPersistTaps="handled"
          refreshControl={thread ? refreshControl : undefined}
          initialNumToRender={Math.max(30, replies.length)}
          onContentSizeChange={onContent}
          onLayout={(e) => {
            geo.current.view = e.nativeEvent.layout.height;
          }}
          onScroll={onScroll}
          scrollEventThrottle={64}
          onScrollToIndexFailed={(info) =>
            list.current?.scrollToOffset({
              offset: info.averageItemLength * info.index,
              animated: false,
            })
          }
        />
        {pending > 0 && away ? (
          <Pressable
            onPress={() => {
              stick.current = true;
              setAway(false);
              setAnchor(latest);
              mark(seenKey, latest);
              list.current?.scrollToEnd({ animated: true });
            }}
            accessibilityRole="button"
            accessibilityLabel={`${t('New replies')}: ${pending}`}
            hitSlop={{ top: 4, bottom: 4 }}
            testID="new-replies"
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
              ↓ {t('New replies')} · {pending}
            </Text>
          </Pressable>
        ) : null}
      </View>
      {readOnly ? (
        <ReadOnlyNote
          at={data.cachedAt!}
          safeArea={insets.bottom}
          onRetry={() => Promise.all([data.reload(), refresh()])}
        />
      ) : null}
      {readOnly || !thread || (root && !view?.parent) ? null : (
        <Composer
          pending={data.access === 'pending'}
          placeholder={t('Reply…')}
          draftKey={draftKey(active?.key, id, seenKey)}
          candidates={(q) => mentionCandidates(q, members, thread)}
          also={
            root
              ? undefined
              : { label: t('Also send to the channel'), value: also, onChange: setAlso }
          }
          onSend={async (text) => {
            if (root) await api!.reply(id, root, text);
            else await api!.say(id, text, null, name, [], also);
            setAlso(false);
            setLastRead(null);
            stick.current = true;
            void api!.ensureHost(id).catch(() => {});
            void api!
              .seeMentions(id)
              .catch(() => {})
              .then(() => data.reload());
          }}
        />
      )}
      <Sheet
        visible={pressed !== null}
        title={
          pressed
            ? pressed.mine
              ? t('you')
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
              ]
            : []
        }
      />
    </AvoidKeyboard>
  );
}

/** The member's live work, quietly: its face and what it is doing, only while it works. */
function LiveLine({ name }: { name: string }) {
  const { colors, t } = usePrefs();
  const people = usePeople();
  const m = people.member(name);
  if (!m?.live) return null;
  const doing = (m.doing || '').split('\n')[0];
  return (
    <View
      testID="thread-live"
      style={{ flexDirection: 'row', alignItems: 'center', gap: 8, padding: 12, opacity: 0.75 }}
    >
      <LiveFace who={people.who(name)} state={people.state(name)} size={20} />
      <Text style={{ color: colors.sub, fontSize: 12, flexShrink: 1 }} numberOfLines={1}>
        {people.label(name)} {t('working')}
        {doing ? ` — ${doing}` : '…'}
      </Text>
    </View>
  );
}
