import React, { useEffect, useRef, useState, type ElementRef, type ReactNode } from 'react';
import { Pressable, ScrollView, useWindowDimensions, View } from 'react-native';
import {
  openingLane,
  since,
  ticketMarks,
  ticketOwner,
  ticketHolder,
  whoOf,
  type LaneStatus,
  type TicketMark,
} from '@orochi/core';
import type { Member, Ticket } from '@orochi/protocol';
import { haptic } from '../lib/haptics';
import { usePrefs } from '../state/prefs';
import { WhoFace } from './people/WhoFace';
import { usePeople } from './people/People';
import { Icon, type IconName } from './Icon';
import { Text } from './Text';
import { radius, space } from './theme';

/** A lane leaves this much of the next one in sight, so it is plain there is more to swipe to. */
const PEEK = 44;
const LANE_GAP = space.md;

const LANE_ICON: Record<LaneStatus, IconName> = {
  todo: 'ellipse-outline',
  doing: 'ellipse',
  blocked: 'alert-circle-outline',
  done: 'checkmark-circle-outline',
};

/** `done / all` with its bar: the head of a board, of one conversation or of many. */
export function BoardProgress({
  done,
  total,
  share,
  children,
}: {
  done: number;
  total: number;
  share: number;
  children?: ReactNode;
}) {
  const { colors, t } = usePrefs();
  return (
    <View style={{ gap: 8 }}>
      <View style={{ flexDirection: 'row', alignItems: 'baseline', gap: 8 }}>
        <Text style={{ color: colors.text, fontSize: 22, fontWeight: '700' }}>
          {done}/{total}
        </Text>
        <Text style={{ color: colors.sub, fontSize: 13 }}>{t('Done')}</Text>
      </View>
      <View
        accessibilityRole="progressbar"
        accessibilityValue={{ min: 0, max: total, now: done }}
        style={{ height: 4, borderRadius: 2, backgroundColor: colors.raised, overflow: 'hidden' }}
      >
        <View
          style={{ width: `${Math.round(share * 100)}%`, height: 4, backgroundColor: colors.text }}
        />
      </View>
      {children}
    </View>
  );
}

function Chip({ mark }: { mark: TicketMark }) {
  const { colors } = usePrefs();
  const { tone } = mark;
  return (
    <View
      style={{
        paddingHorizontal: 7,
        paddingVertical: 2,
        borderRadius: radius.chip,
        borderWidth: 1,
        borderColor: tone === 'quiet' ? colors.line : colors.text,
        backgroundColor: tone === 'ask' ? colors.text : 'transparent',
      }}
    >
      <Text
        style={{
          fontSize: 11,
          fontWeight: tone === 'quiet' ? '500' : '700',
          color: tone === 'ask' ? colors.bg : tone === 'warn' ? colors.text : colors.sub,
        }}
      >
        {mark.text}
      </Text>
    </View>
  );
}

/**
 * One ticket. `where` is the conversation it belongs to, said on a board of many; `onPress`
 * makes it a button, and `hint` says what the press does.
 */
export function TicketCard({
  x,
  members,
  where,
  onPress,
  onLongPress,
  hint,
}: {
  x: Ticket;
  members?: Member[];
  where?: string;
  onPress?: () => void;
  onLongPress?: () => void;
  hint?: string;
}) {
  const { colors, t } = usePrefs();
  const people = usePeople();
  const holder = ticketHolder(x);
  const face = holder
    ? x.assignee
      ? whoOf({ ...x.assignee, name: holder }, 'lead')
      : people.who(holder)
    : null;
  const owner = t('Assignee') + ' · ' + ticketOwner(x, members, t);
  const marks = ticketMarks(x, t);
  const when = x.at && x.status !== 'todo' ? since(x.at) : '';
  const said = [x.title, where, owner, ...marks.map((m) => m.text)].filter(Boolean).join(', ');
  const body = (
    <>
      {where ? (
        <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12, fontWeight: '600' }}>
          {where}
        </Text>
      ) : null}
      <Text
        style={{
          color: x.status === 'done' ? colors.sub : colors.text,
          fontSize: 15,
          lineHeight: 21,
          fontWeight: x.live ? '600' : '400',
        }}
      >
        {x.issue ? x.title.replace(' [' + x.issue.url + ']', '').trim() || x.title : x.title}
      </Text>
      {x.issue ? (
        <View style={{ flexDirection: 'row', alignItems: 'center', gap: space.sm }}>
          <Icon name="logo-github" color={colors.text} size={16} />
          <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 13, flexShrink: 1 }}>
            {x.issue.repository + ' #' + x.issue.number}
          </Text>
        </View>
      ) : null}
      {x.live && x.doing ? (
        <Text
          numberOfLines={onPress ? 2 : undefined}
          style={{ color: colors.sub, fontSize: 13, lineHeight: 18 }}
        >
          {x.doing}
        </Text>
      ) : null}
      {x.queued || x.note === 'waiting for a free member' ? (
        <Text style={{ color: colors.sub, fontSize: 13 }}>{t('waiting for a free member')}</Text>
      ) : null}
      {x.note && x.note !== 'waiting for a free member' && x.by !== 'part' ? (
        <Text
          numberOfLines={onPress ? 3 : undefined}
          style={{ color: colors.sub, fontSize: 13, lineHeight: 18 }}
        >
          {x.note}
        </Text>
      ) : null}
      {owner || marks.length || when ? (
        <View style={{ flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', gap: 6 }}>
          <View style={{ flexDirection: 'row', alignItems: 'center', gap: 6, maxWidth: '100%' }}>
            {face ? <WhoFace who={face} size={onPress ? 24 : 30} /> : null}
            <Text
              numberOfLines={onPress ? 1 : undefined}
              style={{ flexShrink: 1, color: colors.sub, fontSize: 12, fontWeight: '600' }}
            >
              {owner}
            </Text>
          </View>
          {marks.map((m, i) => (
            <Chip key={`${i}-${m.text}`} mark={m} />
          ))}
          {when ? (
            <View
              style={{ flexDirection: 'row', alignItems: 'center', gap: 4, marginLeft: 'auto' }}
            >
              {x.live ? (
                <View
                  style={{ width: 6, height: 6, borderRadius: 3, backgroundColor: colors.live }}
                />
              ) : null}
              <Text style={{ color: colors.sub, fontSize: 12 }}>{when}</Text>
            </View>
          ) : null}
        </View>
      ) : null}
    </>
  );
  const frame = {
    padding: space.md,
    gap: 5,
    borderRadius: radius.card,
    backgroundColor: colors.card,
    borderWidth: 1,
    borderColor: x.live ? colors.text : colors.line,
  } as const;
  if (!onPress)
    return (
      <View testID={`ticket-${x.id}`} accessible accessibilityLabel={said} style={frame}>
        {body}
      </View>
    );
  return (
    <Pressable
      testID={`ticket-${x.id}`}
      accessibilityRole="button"
      accessibilityLabel={said}
      accessibilityHint={hint}
      onLongPress={onLongPress}
      onPress={() => {
        haptic.select();
        onPress();
      }}
      style={({ pressed }) => ({ ...frame, opacity: pressed ? 0.7 : 1 })}
    >
      {body}
    </Pressable>
  );
}

export interface DrawnLane<T> {
  status: LaneStatus;
  label: string;
  tickets: T[];
  /** How many the lane holds, where not all of them are drawn. */
  count?: number;
}

/**
 * The lanes side by side, swiped across one at a time, with the lanes and their counts as tabs
 * above that follow the swipe and jump to a lane when pressed. Opened once for each `opens`
 * (a conversation, a computer) on what is under way; after that it stays where it was put.
 */
export function BoardLanes<T>({
  lanes,
  opens,
  render,
  onLaneMenu,
  foot,
}: {
  lanes: DrawnLane<T>[];
  opens: string;
  render: (ticket: T) => ReactNode;
  onLaneMenu?: (status: LaneStatus) => void;
  /** What closes a lane, under its tickets. */
  foot?: (lane: DrawnLane<T>) => ReactNode;
}) {
  const { colors, t } = usePrefs();
  const { width: screen } = useWindowDimensions();
  const laneWidth = Math.max(240, Math.min(380, screen - space.lg * 2 - PEEK));
  const stride = laneWidth + LANE_GAP;
  const across = useRef<ElementRef<typeof ScrollView>>(null);
  const [at, setAt] = useState(0);
  const opened = useRef<string | null>(null);
  const laid = useRef(false);
  const go = (i: number, animated = true) => {
    setAt(i);
    across.current?.scrollTo({ x: i * stride, animated });
  };
  const open = () => {
    if (!laid.current || opened.current === opens) return;
    if (!lanes.some((lane) => lane.tickets.length)) return;
    opened.current = opens;
    go(openingLane(lanes), false);
  };
  useEffect(open);

  return (
    <View style={{ gap: space.md }}>
      <View
        accessibilityRole="tablist"
        style={{
          flexDirection: 'row',
          borderRadius: radius.pill,
          backgroundColor: colors.raised,
          padding: 3,
        }}
      >
        {lanes.map((lane, i) => (
          <Pressable
            key={lane.status}
            testID={`lane-tab-${lane.status}`}
            accessibilityRole="tab"
            accessibilityLabel={`${t(lane.label)} ${lane.count ?? lane.tickets.length}`}
            accessibilityState={{ selected: i === at }}
            onLongPress={onLaneMenu ? () => onLaneMenu(lane.status) : undefined}
            onPress={() => {
              haptic.select();
              go(i);
            }}
            style={{
              flex: 1,
              minHeight: 38,
              alignItems: 'center',
              justifyContent: 'center',
              flexDirection: 'row',
              gap: 5,
              borderRadius: radius.pill - 2,
              backgroundColor: i === at ? colors.card : 'transparent',
            }}
          >
            <Text
              numberOfLines={1}
              style={{
                color: i === at ? colors.text : colors.sub,
                fontSize: 13,
                fontWeight: i === at ? '700' : '500',
              }}
            >
              {t(lane.label)}
            </Text>
            <Text
              style={{
                color: lane.tickets.length && i === at ? colors.text : colors.sub,
                fontSize: 12,
                fontWeight: '600',
              }}
            >
              {lane.count ?? lane.tickets.length}
            </Text>
          </Pressable>
        ))}
      </View>
      <ScrollView
        ref={across}
        testID="board-lanes"
        horizontal
        showsHorizontalScrollIndicator={false}
        snapToInterval={stride}
        decelerationRate="fast"
        disableIntervalMomentum
        keyboardShouldPersistTaps="handled"
        scrollEventThrottle={32}
        onLayout={() => {
          laid.current = true;
          open();
        }}
        onScroll={(e) => {
          const { contentOffset, contentSize, layoutMeasurement } = e.nativeEvent;
          const last = lanes.length - 1;
          // The last lane cannot always come to the left edge: the end of the row is it.
          const ended = contentOffset.x >= contentSize.width - layoutMeasurement.width - 2;
          const i = ended ? last : Math.round(contentOffset.x / stride);
          if (i !== at) setAt(Math.max(0, Math.min(last, i)));
        }}
        style={{ marginHorizontal: -space.lg }}
        contentContainerStyle={{
          paddingHorizontal: space.lg,
          gap: LANE_GAP,
          alignItems: 'flex-start',
        }}
      >
        {lanes.map((lane) => (
          <View
            key={lane.status}
            testID={`lane-${lane.status}`}
            style={{
              width: laneWidth,
              gap: 8,
              padding: space.sm,
              borderRadius: radius.card + 4,
              backgroundColor: colors.raised,
            }}
          >
            <View
              style={{
                flexDirection: 'row',
                alignItems: 'center',
                gap: 6,
                paddingHorizontal: 4,
                paddingTop: 4,
              }}
            >
              <Icon name={LANE_ICON[lane.status]} size={15} color={colors.sub} />
              <Text
                accessibilityRole="header"
                style={{ color: colors.text, fontSize: 14, fontWeight: '700' }}
              >
                {t(lane.label)}
              </Text>
              <Text style={{ color: colors.sub, fontSize: 13 }}>
                {lane.count ?? lane.tickets.length}
              </Text>
            </View>
            {lane.tickets.map(render)}
            {lane.tickets.length === 0 ? (
              <Text
                style={{
                  color: colors.sub,
                  fontSize: 13,
                  textAlign: 'center',
                  paddingVertical: space.lg,
                }}
              >
                {t('Nothing here.')}
              </Text>
            ) : null}
            {foot?.(lane)}
          </View>
        ))}
      </ScrollView>
    </View>
  );
}
