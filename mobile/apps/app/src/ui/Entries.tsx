import React, { memo, useEffect, useMemo, useState } from 'react';
import { haptic } from '../lib/haptics';
import { ActivityIndicator, Pressable, View } from 'react-native';
import { Text } from './Text';
import { useRouter } from 'expo-router';
import {
  foldOutput,
  toolRows,
  workSummary,
  type PlanStep,
  type ToolKind,
  type ToolRow,
  type ToolStatus,
  dayLabel,
  hhmm,
  plural,
  sizeLabel,
  repliedToThread,
  span,
  type Entry,
  type StartStep,
  type ThreadLine,
  type Voice,
  AT,
  isAnonymous,
} from '@orochi/core';
import type { ItemFull, ItemRow, Member, Prompt, SentFile } from '@orochi/protocol';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { BRAIN, brainSpeakerPortrait } from './BrainPortrait';
import { LiveFace } from './people/LiveFace';
import { usePeople } from './people/People';
import { FACE, INDENT, WhoFace } from './people/WhoFace';
import { Icon, type IconName } from './Icon';
import { Markdown, type MdContext } from './Markdown';
import { MediaCard } from './MediaThumb';
import { NamedMedia } from './NamedMedia';
import { mono, toneInk } from './theme';
import { tapClosedKeyboard } from './keyboard';

/** Text-safe colour for a tone (the plain tokens are for fills and marks). */
export const toneColor = toneInk;

export const PostView = memo(function PostView({
  voice,
  run,
  ctx,
  report,
  inThread,
  onLongPress,
  onReply,
  onOpenThread,
  onOpenMedia,
  brain = false,
}: {
  voice: Voice;
  run: boolean;
  ctx: MdContext;
  report?: boolean;
  brain?: boolean;
  /** Drawn inside a member's thread: a broadcast reply says it was also sent to the channel. */
  inThread?: boolean;
  onLongPress?: (voice: Voice) => void;
  /** In the channel: opens the thread a broadcast reply belongs to. */
  onReply?: (voice: Voice) => void;
  onOpenThread?: (member: string) => void;
  /** Opens one of the files sent with it, by its place in the gallery. */
  onOpenMedia?: (id: string) => void;
}) {
  const { colors, t } = usePrefs();
  const people = usePeople();
  const who = people.voice(voice);
  const brainVoice =
    voice.who === BRAIN || (brain && !voice.mine && !voice.thread && Boolean(voice.agent));
  const name = brainVoice ? BRAIN : (ctx.rename?.[voice.who] ?? people.label(voice.who));
  // A tap shows the time on every message (a run of one speaker has it only here).
  const [timed, setTimed] = useState(false);
  const replied = !inThread ? repliedToThread(voice) : null;
  const alsoSent = inThread && voice.broadcast;
  return (
    <Pressable
      accessibilityRole="text"
      onPress={() => {
        if (!tapClosedKeyboard()) setTimed(!timed);
      }}
      onLongPress={
        onLongPress
          ? () => {
              haptic.tap();
              onLongPress(voice);
            }
          : undefined
      }
      delayLongPress={350}
      accessibilityLabel={`${replied ? `${t('Replied to a thread')}, ` : ''}${voice.queued ? `${t('Queued')}, ` : ''}${name}: ${voice.text}`}
      style={{
        flexDirection: 'row',
        gap: 10,
        paddingHorizontal: 12,
        paddingTop: run ? 2 : 10,
        paddingBottom: 2,
        borderLeftWidth: voice.mentionsYou ? 3 : 0,
        borderLeftColor: colors.attention,
        backgroundColor: voice.mentionsYou
          ? colors.code
          : voice.mine && !brain
            ? colors.mine
            : undefined,
      }}
    >
      <View style={{ width: FACE }}>
        {run ? (
          timed && voice.at ? (
            <Text style={{ color: colors.sub, fontSize: 10, paddingTop: 3 }} numberOfLines={1}>
              {hhmm(voice.at)}
            </Text>
          ) : null
        ) : brainVoice && !voice.agent ? null : (
          <WhoFace who={who} portrait={brainVoice ? brainSpeakerPortrait : undefined} />
        )}
      </View>
      <View style={{ flex: 1, minWidth: 0 }}>
        {replied ? (
          <Pressable
            onPress={onOpenThread ? () => onOpenThread(replied) : undefined}
            accessibilityRole="link"
            accessibilityLabel={`${t('Replied to a thread')}: ${replied}`}
            hitSlop={14}
            style={{ flexDirection: 'row', alignItems: 'center', gap: 4, marginBottom: 2 }}
          >
            <Icon name="return-down-forward" size={13} color={colors.sub} />
            <Text style={{ color: colors.sub, fontSize: 12, fontWeight: '600' }}>
              {t('Replied to a thread')}
            </Text>
          </Pressable>
        ) : null}
        {run ? null : (
          <View
            style={{
              flexDirection: 'row',
              alignItems: 'baseline',
              flexWrap: 'wrap',
              gap: 6,
              marginBottom: 2,
            }}
          >
            <Text style={{ color: colors.text, fontWeight: '700', fontSize: 15 }}>{name}</Text>
            {voice.duty ? (
              <Text style={{ color: colors.sub, fontSize: 12 }}>{t(voice.duty)}</Text>
            ) : null}
            {voice.to ? (
              <Text style={{ color: colors.sub, fontSize: 12 }}>
                → {voice.to === 'everyone' ? t('everyone') : voice.to}
              </Text>
            ) : null}
            {voice.model ? (
              <Text style={{ color: colors.sub, fontSize: 12 }}>{voice.model}</Text>
            ) : null}
            {voice.at ? (
              <Text style={{ color: colors.sub, fontSize: 12 }}>{hhmm(voice.at)}</Text>
            ) : null}
          </View>
        )}
        <View
          style={
            brain
              ? {
                  alignSelf: voice.mine ? 'flex-end' : 'stretch',
                  backgroundColor: voice.mine ? colors.mine : colors.card,
                  borderColor: colors.line,
                  borderWidth: 1,
                  paddingHorizontal: 12,
                  paddingVertical: 6,
                  borderRadius: 14,
                  maxWidth: '100%',
                }
              : undefined
          }
        >
          <Markdown text={voice.text} ctx={ctx} />
          {voice.mine ? null : (
            <NamedMedia text={voice.text} thread={ctx.thread} shown={voice.shown} />
          )}
          {voice.files?.length ? (
            <SentFiles files={voice.files} thread={ctx.thread} onOpen={onOpenMedia} />
          ) : null}
        </View>
        {voice.replyCount ? (
          <Pressable
            testID="post-replies"
            onPress={onReply && voice.root ? () => onReply(voice) : undefined}
            accessibilityRole="button"
            hitSlop={10}
            style={{ alignSelf: 'flex-start' }}
          >
            <Text style={{ color: colors.primary, fontSize: 13, fontWeight: '600', marginTop: 5 }}>
              ↳ {voice.replyCount} {t(voice.replyCount === 1 ? 'reply' : 'replies')}
            </Text>
          </Pressable>
        ) : null}
        {voice.queued ? (
          <View
            testID="post-queued"
            style={{ flexDirection: 'row', alignItems: 'center', gap: 5, marginTop: 3 }}
          >
            <Icon name="time-outline" size={13} color={colors.sub} />
            <Text style={{ color: colors.sub, fontSize: 12, fontWeight: '600' }}>
              {t('Queued — sends when the agent finishes')}
            </Text>
          </View>
        ) : null}
        {alsoSent ? (
          <Text style={{ color: colors.sub, fontSize: 12, marginTop: 2 }}>
            {t('Also sent to the channel')}
          </Text>
        ) : null}
        {report ? (
          <Text style={{ color: colors.text, fontSize: 12, fontWeight: '700', marginTop: 2 }}>
            {t('report')}
          </Text>
        ) : null}
      </View>
    </Pressable>
  );
});

/** What the person sent with a message: pictures and recordings drawn, anything else named. */
function SentFiles({
  files,
  thread,
  onOpen,
}: {
  files: SentFile[];
  thread: string | null | undefined;
  onOpen?: (id: string) => void;
}) {
  const { client } = useSession();
  const { colors, t } = usePrefs();
  return (
    <View style={{ gap: 6, marginTop: 6 }}>
      {files.map((f, i) => {
        const name = f.name || t(f.image ? 'Image' : 'File');
        const url = f.sha && thread ? client?.mediaUrl(thread, f.sha) : null;
        return url && f.kind ? (
          <MediaCard
            key={i}
            url={url}
            kind={f.kind}
            name={name}
            kept
            onOpen={() => onOpen?.(`m:${f.sha}`)}
          />
        ) : (
          <View key={i} style={{ flexDirection: 'row', alignItems: 'center', gap: 6 }}>
            <Icon
              name={f.image ? 'image-outline' : 'document-text-outline'}
              size={16}
              color={colors.sub}
            />
            <Text style={{ color: colors.text, flexShrink: 1 }} numberOfLines={1}>
              {name}
            </Text>
            {f.bytes ? <Text style={{ color: colors.sub }}>{sizeLabel(f.bytes)}</Text> : null}
          </View>
        );
      })}
    </View>
  );
}

function Fold({
  title,
  children,
  quiet,
}: {
  title: string;
  children: React.ReactNode;
  quiet?: boolean;
}) {
  const { colors } = usePrefs();
  const [open, setOpen] = useState(false);
  return (
    <View
      style={{ marginLeft: INDENT, marginRight: 12, marginVertical: 2, opacity: quiet ? 0.7 : 1 }}
    >
      <Pressable
        hitSlop={{ top: 6, bottom: 6 }}
        onPress={() => setOpen(!open)}
        style={{ minHeight: 32, flexDirection: 'row', alignItems: 'center', gap: 4 }}
        accessibilityRole="button"
        accessibilityState={{ expanded: open }}
        aria-expanded={open}
      >
        <Icon name={open ? 'chevron-down' : 'chevron-forward'} size={14} color={colors.sub} />
        <Text style={{ color: colors.sub, fontSize: quiet ? 12 : 13 }}>{title}</Text>
      </Pressable>
      {open ? <View style={{ gap: 3, paddingLeft: 8 }}>{children}</View> : null}
    </View>
  );
}

const KIND_ICON: Record<ToolKind, IconName> = {
  read: 'document-text-outline',
  edit: 'create-outline',
  delete: 'trash-outline',
  move: 'swap-horizontal-outline',
  search: 'search-outline',
  execute: 'terminal-outline',
  fetch: 'globe-outline',
  think: 'bulb-outline',
  agent: 'people-outline',
  plan: 'list-outline',
  other: 'construct-outline',
};

const STATUS_WORD = { running: 'Running', done: 'Done', failed: 'Failed' } as const;

/** Where a call stands: a mark and a colour together, and a word for a screen reader. */
function StatusMark({ status }: { status: ToolStatus }) {
  const { colors } = usePrefs();
  if (!status) return null;
  if (status === 'running') return <ActivityIndicator size="small" color={colors.live} />;
  return (
    <Icon
      name={status === 'failed' ? 'close-circle' : 'checkmark-circle-outline'}
      size={16}
      color={status === 'failed' ? colors.dangerInk : colors.sub}
    />
  );
}

/** Output of a command or a thought: its first lines, and the rest behind "Show more". */
function Output({ text, truncated }: { text: string; truncated?: boolean }) {
  const { colors, t, lang } = usePrefs();
  const [all, setAll] = useState(false);
  const shown = foldOutput(text, all);
  const foldable = all ? foldOutput(text, false).more > 0 : shown.more > 0;
  return (
    <View style={{ borderRadius: 6, backgroundColor: colors.code, padding: 8, gap: 4 }}>
      <Text
        selectable
        style={{ color: colors.text, fontFamily: mono, fontSize: 11, lineHeight: 16 }}
      >
        {shown.text}
      </Text>
      {shown.cut || truncated ? (
        <Text style={{ color: colors.sub, fontSize: 11 }}>{t('The rest is not shown here.')}</Text>
      ) : null}
      {foldable ? (
        <Pressable
          onPress={() => setAll(!all)}
          accessibilityRole="button"
          accessibilityState={{ expanded: all }}
          testID="output-more"
          hitSlop={{ top: 10, bottom: 10 }}
          style={{ minHeight: 28, flexDirection: 'row', alignItems: 'center', gap: 4 }}
        >
          <Icon name={all ? 'chevron-up' : 'chevron-down'} size={14} color={colors.text} />
          <Text style={{ color: colors.text, fontSize: 12, fontWeight: '700' }}>
            {all
              ? t('Show less')
              : `${t('Show more')} · ${plural(shown.more, 'more line', 'more lines', lang)}`}
          </Text>
        </Pressable>
      ) : null}
    </View>
  );
}

const STEP_ICON: Record<PlanStep['status'], IconName> = {
  completed: 'checkmark-circle',
  in_progress: 'ellipsis-horizontal-circle',
  pending: 'ellipse-outline',
};
const STEP_WORD = {
  completed: 'Done',
  in_progress: 'In progress',
  pending: 'Not started',
} as const;

function ToolLine({ row: given, ctx }: { row: ToolRow; ctx?: WorkContext }) {
  const { colors, t, lang } = usePrefs();
  const { api } = useSession();
  const router = useRouter();
  const [open, setOpen] = useState(false);
  // A long output comes cut; the rest is asked for when the row is opened. Until it is here, or
  // when it cannot be had, the row says there is more.
  const [full, setFull] = useState<ItemFull | null>(null);
  const thread = ctx?.thread;
  const { clipped, seq, output, status: ended } = given;
  useEffect(() => {
    if (!open || !clipped || !api || !thread) return;
    let live = true;
    api
      .item(thread, seq)
      .then((item) => live && setFull(item))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [open, clipped, api, thread, seq, output, ended]);
  const row: ToolRow = !clipped
    ? given
    : full
      ? {
          ...given,
          output: full.text,
          title: full.title ?? given.title,
          detail: full.detail ?? given.detail,
          truncated: full.truncated,
        }
      : { ...given, truncated: true };
  const title = row.kind === 'plan' || row.kind === 'think' ? t(row.title) : row.title;
  const done = row.steps.filter((step) => step.status === 'completed').length;
  const brief =
    row.kind === 'plan'
      ? `${done}/${row.steps.length}`
      : row.kind === 'think'
        ? row.output.trim().split('\n')[0]!
        : row.detail.split('\n')[0]!;
  const long = row.detail.includes('\n') || row.detail.length > 60;
  const more = row.kind === 'plan' || !!row.output || !!row.path || long;
  const status = row.status ? t(STATUS_WORD[row.status]) : null;
  const body = (
    <>
      <Icon name={KIND_ICON[row.kind]} size={16} color={colors.sub} />
      <Text numberOfLines={1} style={{ color: colors.text, fontSize: 13, flexShrink: 1 }}>
        <Text style={{ fontWeight: '600' }}>{title}</Text>
        {brief ? (
          <Text
            style={{
              color: colors.sub,
              fontFamily: row.kind === 'think' ? undefined : mono,
              fontSize: 12,
            }}
          >
            {'  '}
            {brief}
          </Text>
        ) : null}
      </Text>
      {row.inside ? (
        <Text numberOfLines={1} style={{ color: colors.sub, fontSize: 12 }}>
          {'· '}
          {plural(row.inside, 'call inside', 'calls inside', lang)}
        </Text>
      ) : null}
      <View style={{ flex: 1 }} />
      <StatusMark status={row.status} />
      {more ? (
        <Icon name={open ? 'chevron-up' : 'chevron-down'} size={14} color={colors.sub} />
      ) : null}
    </>
  );
  const line = {
    minHeight: 40,
    flexDirection: 'row' as const,
    alignItems: 'center' as const,
    gap: 8,
    paddingLeft: row.nested ? 26 : 10,
    paddingRight: 10,
  };
  const label = [title, brief, status].filter(Boolean).join(', ');
  return (
    <View testID={`tool-${row.kind}`} style={{ borderTopWidth: 1, borderTopColor: colors.line }}>
      {more ? (
        <Pressable
          onPress={() => setOpen(!open)}
          accessibilityRole="button"
          accessibilityLabel={label}
          accessibilityState={{ expanded: open, busy: row.status === 'running' }}
          aria-expanded={open}
          style={({ pressed }) => [line, pressed ? { backgroundColor: colors.raised } : null]}
        >
          {body}
        </Pressable>
      ) : (
        <View accessible accessibilityLabel={label} style={line}>
          {body}
        </View>
      )}
      {open ? (
        <View
          style={{ paddingLeft: row.nested ? 26 : 10, paddingRight: 10, paddingBottom: 10, gap: 6 }}
        >
          {long ? (
            <Text selectable style={{ color: colors.text, fontFamily: mono, fontSize: 12 }}>
              {row.detail}
            </Text>
          ) : null}
          {row.path && ctx?.thread ? (
            <Pressable
              onPress={() =>
                router.push({
                  pathname: '/viewer/file',
                  params: { thread: ctx.thread!, path: row.path!, line: String(row.line ?? '') },
                })
              }
              accessibilityRole="link"
              accessibilityLabel={`${t('Open file')}: ${row.path}`}
              testID="tool-file"
              style={{ minHeight: 44, flexDirection: 'row', alignItems: 'center', gap: 6 }}
            >
              <Icon name="document-outline" size={15} color={colors.text} />
              <Text
                numberOfLines={1}
                style={{
                  color: colors.text,
                  fontFamily: mono,
                  fontSize: 12,
                  textDecorationLine: 'underline',
                  flexShrink: 1,
                }}
              >
                {row.path}
                {row.line ? `:${row.line}` : ''}
              </Text>
            </Pressable>
          ) : null}
          {row.steps.map((step, i) => (
            <View
              key={i}
              accessible
              accessibilityLabel={`${t(STEP_WORD[step.status])}: ${step.content}`}
              style={{ flexDirection: 'row', gap: 8, alignItems: 'flex-start' }}
            >
              <View style={{ marginTop: 2 }}>
                <Icon
                  name={STEP_ICON[step.status]}
                  size={16}
                  color={step.status === 'pending' ? colors.sub : colors.text}
                />
              </View>
              <Text
                style={{
                  flex: 1,
                  fontSize: 13,
                  lineHeight: 19,
                  color: step.status === 'completed' ? colors.sub : colors.text,
                  fontWeight: step.status === 'in_progress' ? '700' : '400',
                }}
              >
                {step.content}
              </Text>
            </View>
          ))}
          {row.output ? <Output text={row.output} truncated={row.truncated} /> : null}
        </View>
      ) : null}
    </View>
  );
}

export interface WorkContext {
  thread?: string;
  cwd?: string | null;
}

/**
 * A run of an agent's work as one card: what it was in a line, folded, and inside it one row per
 * thought, call and plan with its kind, what it was about and how it ended.
 */
export const WorkView = memo(function WorkView({
  items,
  quiet,
  ctx,
  live,
}: {
  items: ItemRow[];
  quiet?: boolean;
  ctx?: WorkContext;
  /** This run belongs to the turn that is running now. */
  live?: boolean;
}) {
  const { colors, t, lang } = usePrefs();
  const [open, setOpen] = useState(false);
  const rows = useMemo(() => toolRows(items, { cwd: ctx?.cwd, live }), [items, ctx?.cwd, live]);
  const sum = workSummary(rows);
  if (!rows.length) return null;
  const parts: string[] = [];
  if (sum.plan) parts.push(t('Plan'));
  if (sum.thoughts) parts.push(t('Thought'));
  if (sum.tools) parts.push(plural(sum.tools, 'tool call', 'tool calls', lang));
  const last = rows.findLast((row) => row.kind !== 'think' && row.kind !== 'plan');
  const state = [
    sum.running ? t('Running') : null,
    sum.failed ? `${sum.failed} ${t('failed')}` : null,
  ].filter(Boolean);
  return (
    <View
      testID="work-card"
      style={{
        marginLeft: INDENT,
        marginRight: 12,
        marginVertical: 4,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: colors.line,
        backgroundColor: colors.card,
        overflow: 'hidden',
        opacity: quiet ? 0.85 : 1,
      }}
    >
      <Pressable
        onPress={() => setOpen(!open)}
        accessibilityRole="button"
        accessibilityLabel={[...parts, ...state].join(', ')}
        accessibilityState={{ expanded: open, busy: sum.running > 0 }}
        aria-expanded={open}
        testID="work-toggle"
        style={({ pressed }) => ({
          minHeight: 44,
          paddingHorizontal: 10,
          paddingVertical: 6,
          flexDirection: 'row',
          alignItems: 'center',
          gap: 8,
          backgroundColor: pressed ? colors.raised : undefined,
        })}
      >
        <Icon name="construct-outline" size={16} color={colors.sub} />
        <View style={{ flex: 1, minWidth: 0 }}>
          <Text numberOfLines={1} style={{ color: colors.text, fontSize: 13, fontWeight: '600' }}>
            {parts.join(' · ')}
          </Text>
          {!open && last ? (
            <Text numberOfLines={1} style={{ color: colors.sub, fontFamily: mono, fontSize: 11 }}>
              {`${last.title} ${last.detail.split('\n')[0]}`.trim()}
            </Text>
          ) : null}
        </View>
        {sum.failed ? (
          <View style={{ flexDirection: 'row', alignItems: 'center', gap: 3 }}>
            <Icon name="close-circle" size={15} color={colors.dangerInk} />
            <Text style={{ color: colors.dangerInk, fontSize: 12, fontWeight: '700' }}>
              {sum.failed}
            </Text>
          </View>
        ) : null}
        {sum.running ? <ActivityIndicator size="small" color={colors.live} /> : null}
        <Icon name={open ? 'chevron-up' : 'chevron-down'} size={16} color={colors.sub} />
      </Pressable>
      {open ? rows.map((row) => <ToolLine key={row.seq} row={row} ctx={ctx} />) : null}
    </View>
  );
});

export function AsideView({ notes, label }: { notes: ItemRow[]; label: string | null }) {
  const { colors, t, lang } = usePrefs();
  return (
    <Fold title={label ? t(label) : plural(notes.length, 'routing note', 'routing notes', lang)}>
      {notes.map((n) => (
        <Text key={n.seq} selectable style={{ color: colors.sub, fontSize: 12 }}>
          {n.text}
        </Text>
      ))}
    </Fold>
  );
}

/** A turn that failed before anything could answer: its reason, never folded away. */
export function TroubleView({ text }: { text: string }) {
  const { colors } = usePrefs();
  return (
    <View
      accessibilityRole="alert"
      style={{ flexDirection: 'row', gap: 8, paddingHorizontal: 14, paddingVertical: 6 }}
    >
      <Icon name="close-circle" size={16} color={colors.dangerInk} />
      <Text selectable style={{ flex: 1, color: colors.dangerInk, fontSize: 13 }}>
        {text}
      </Text>
    </View>
  );
}

function CheckLine({
  check,
}: {
  check: { name: string; passed: boolean; unavailable?: boolean; tail?: string };
}) {
  const { colors, t } = usePrefs();
  // What a failed check said is why it is being read; a passed one keeps its output folded.
  const [open, setOpen] = useState(!check.passed && !check.unavailable);
  const ink = check.passed ? colors.text : check.unavailable ? colors.sub : colors.dangerInk;
  const label = `${check.name}, ${t(check.passed ? 'passed' : check.unavailable ? 'could not be started' : 'failed')}`;
  const line = {
    minHeight: 36,
    flexDirection: 'row' as const,
    alignItems: 'center' as const,
    gap: 8,
    paddingHorizontal: 10,
  };
  const body = (
    <>
      <Icon
        name={
          check.passed
            ? 'checkmark-circle'
            : check.unavailable
              ? 'remove-circle-outline'
              : 'close-circle'
        }
        size={16}
        color={ink}
      />
      <Text numberOfLines={1} style={{ color: ink, fontSize: 13, flex: 1, fontFamily: mono }}>
        {check.unavailable ? `${check.name} · ${t('could not be started')}` : check.name}
      </Text>
      {check.tail ? (
        <Icon name={open ? 'chevron-up' : 'chevron-down'} size={14} color={colors.sub} />
      ) : null}
    </>
  );
  return (
    <View style={{ borderTopWidth: 1, borderTopColor: colors.line }}>
      {check.tail ? (
        <Pressable
          onPress={() => setOpen(!open)}
          accessibilityRole="button"
          accessibilityLabel={label}
          accessibilityState={{ expanded: open }}
          aria-expanded={open}
          hitSlop={{ top: 4, bottom: 4 }}
          style={line}
        >
          {body}
        </Pressable>
      ) : (
        <View accessible accessibilityLabel={label} style={line}>
          {body}
        </View>
      )}
      {open && check.tail ? (
        <View style={{ paddingHorizontal: 10, paddingBottom: 10 }}>
          <Output text={check.tail} />
        </View>
      ) : null}
    </View>
  );
}

export function ChecksView({ entry }: { entry: Extract<Entry, { type: 'checks' }> }) {
  const { colors, t, lang } = usePrefs();
  const verdict = (
    { success: 'verified', failure: 'failed', cancelled: 'stopped' } as Record<string, string>
  )[entry.outcome ?? ''];
  if (!verdict && !entry.checks.length) return null;
  const bad = entry.outcome === 'failure' || entry.checks.some((c) => !c.passed && !c.unavailable);
  const stopped = entry.outcome === 'cancelled';
  const ink = bad ? colors.dangerInk : colors.text;
  const passed = entry.checks.filter((c) => c.passed).length;
  return (
    <View
      testID="checks-card"
      style={{
        marginLeft: INDENT,
        marginRight: 12,
        marginVertical: 4,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: colors.line,
        backgroundColor: colors.card,
        overflow: 'hidden',
      }}
    >
      <View
        accessible
        accessibilityRole="header"
        style={{
          minHeight: 40,
          flexDirection: 'row',
          alignItems: 'center',
          gap: 8,
          paddingHorizontal: 10,
        }}
      >
        <Icon
          name={bad ? 'close-circle' : stopped ? 'stop-circle-outline' : 'shield-checkmark-outline'}
          size={16}
          color={ink}
        />
        <Text style={{ color: ink, fontWeight: '700', fontSize: 13, flex: 1 }}>
          {verdict ? t(verdict) : t('Checks')}
        </Text>
        {entry.checks.length ? (
          <Text style={{ color: colors.sub, fontSize: 12 }}>
            {passed}/{plural(entry.checks.length, 'check', 'checks', lang)}
          </Text>
        ) : null}
      </View>
      {entry.checks.map((c, i) => (
        <CheckLine key={i} check={c} />
      ))}
    </View>
  );
}

export function RouteChip({ text, resumed }: { text: string; resumed: boolean }) {
  const { colors } = usePrefs();
  return (
    <View style={{ marginLeft: INDENT, marginVertical: 3, flexDirection: 'row' }}>
      <View
        style={{
          borderRadius: 10,
          paddingHorizontal: 8,
          paddingVertical: 2,
          backgroundColor: colors.code,
        }}
      >
        <Text style={{ color: colors.sub, fontSize: 11 }}>
          {text}
          {resumed ? ' · ↻' : ''}
        </Text>
      </View>
    </View>
  );
}

export function ReportsLine({
  entry,
  onMember,
}: {
  entry: Extract<Entry, { type: 'reports' }>;
  onMember: (name: string) => void;
}) {
  const { colors, t } = usePrefs();
  const people = usePeople();
  const head =
    entry.origin === 'merge'
      ? t('from the merge')
      : entry.origin === 'mail'
        ? t('from a message')
        : t('reports from');
  return (
    <View
      style={{
        marginLeft: INDENT,
        marginVertical: 4,
        flexDirection: 'row',
        flexWrap: 'wrap',
        alignItems: 'center',
        gap: 4,
      }}
    >
      {entry.names.length > 0 ? (
        <View style={{ flexDirection: 'row', alignItems: 'center', marginRight: 2 }}>
          {entry.names.slice(0, 4).map((n, i) => (
            <View key={n} style={{ marginLeft: i ? -6 : 0 }}>
              <WhoFace who={people.who(n)} size={18} badge={false} />
            </View>
          ))}
        </View>
      ) : null}
      <Text style={{ color: colors.sub, fontSize: 13 }}>{head}</Text>
      {entry.names.length === 0 && entry.origin === 'background' ? (
        <Text style={{ color: colors.sub, fontSize: 13 }}>{t('the helpers')}</Text>
      ) : null}
      {entry.names.map((n) => (
        <Pressable accessibilityRole="link" key={n} onPress={() => onMember(n)} hitSlop={14}>
          <Text style={{ color: colors.text, fontSize: 13, fontWeight: '600' }}>
            {people.label(n)}
          </Text>
        </Pressable>
      ))}
    </View>
  );
}

export function FootView({
  entry,
  onFiles,
}: {
  entry: Extract<Entry, { type: 'foot' }>;
  onFiles: () => void;
}) {
  const { colors, t, lang } = usePrefs();
  return (
    <View
      style={{
        marginLeft: INDENT,
        marginVertical: 3,
        flexDirection: 'row',
        gap: 10,
        flexWrap: 'wrap',
      }}
    >
      <Text style={{ color: colors.sub, fontSize: 12 }}>
        {t('Worked for')} {span(entry.ms)} · {hhmm(entry.endedAt)}
      </Text>
      {entry.files ? (
        <Pressable accessibilityRole="link" onPress={onFiles} hitSlop={14}>
          <Text style={{ color: colors.text, fontSize: 12 }}>
            {lang === 'ja'
              ? `${entry.files}${t('files changed')}`
              : `${entry.files} ${entry.files === 1 ? 'file changed' : 'files changed'}`}
          </Text>
        </Pressable>
      ) : null}
    </View>
  );
}

/** A new conversation getting ready: what is done, what is under way and what is to come. */
function StartSteps({ steps }: { steps: StartStep[] }) {
  const { colors, t } = usePrefs();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return (
    <View style={{ marginLeft: INDENT, marginRight: 12, marginVertical: 6, gap: 6 }}>
      <View
        style={{
          borderWidth: 1,
          borderColor: colors.line,
          borderRadius: 10,
          paddingHorizontal: 12,
          paddingVertical: 8,
          gap: 8,
        }}
      >
        {steps.map((s) => {
          const ms = s.from === undefined ? 0 : (s.to ?? now) - s.from;
          return (
            <View key={s.key} style={{ flexDirection: 'row', alignItems: 'center', gap: 10 }}>
              <View style={{ width: 18, alignItems: 'center' }}>
                {s.state === 'running' ? (
                  <ActivityIndicator size="small" color={colors.live} />
                ) : (
                  <Icon
                    name={s.state === 'done' ? 'checkmark-circle-outline' : 'ellipse-outline'}
                    size={16}
                    color={colors.sub}
                  />
                )}
              </View>
              <Text
                style={{ flex: 1, color: s.state === 'pending' ? colors.sub : colors.text }}
                numberOfLines={1}
              >
                {t(s.label)}
                {s.detail ? ` · ${s.detail}` : ''}
              </Text>
              {ms >= 1000 ? <Text style={{ color: colors.sub }}>{span(ms)}</Text> : null}
            </View>
          );
        })}
      </View>
      <Text style={{ color: colors.sub }}>{t('You can send more messages while you wait.')}</Text>
    </View>
  );
}

export function LiveView({ entry }: { entry: Extract<Entry, { type: 'live' }> }) {
  const { colors, t } = usePrefs();
  const people = usePeople();
  if (entry.first) return <StartSteps steps={entry.steps} />;
  const step = entry.steps.find((s) => s.state === 'running');
  return (
    <View
      style={{
        marginLeft: INDENT,
        marginVertical: 6,
        flexDirection: 'row',
        alignItems: 'center',
        gap: 8,
      }}
    >
      <ActivityIndicator size="small" color={colors.live} />
      {entry.starting ? (
        <Text style={{ color: colors.sub }}>
          {entry.carrying
            ? t('Orochi is deciding how to carry this on…')
            : step
              ? `${t(step.label)}…`
              : t('Starting the agent…')}
        </Text>
      ) : (
        entry.seats.map((s, i) => (
          <View
            key={i}
            style={{ flexDirection: 'row', alignItems: 'center', gap: 6, flexShrink: 1 }}
          >
            <WhoFace who={people.who(s.member || s.role)} size={20} badge={false} state="working" />
            <Text style={{ color: colors.sub, flexShrink: 1 }} numberOfLines={1}>
              <Text style={{ fontWeight: '700', color: colors.text }}>
                {people.label(s.member || s.role)}
              </Text>
              {!s.member && s.duty ? ` ${t(s.duty)}` : ''} {AT[s.what] ? t(AT[s.what]!) : s.what}
            </Text>
          </View>
        ))
      )}
    </View>
  );
}

export function AskCard({
  prompt,
  onAnswer,
}: {
  prompt: Prompt;
  onAnswer: (id: string, option: string | null) => void;
}) {
  const { colors, t } = usePrefs();
  const people = usePeople();
  const asker = people.who(prompt.lead === false && prompt.role ? prompt.role : 'lead');
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const go = async (option: string | null) => {
    setBusy(true);
    setFailed(false);
    try {
      await onAnswer(prompt.id, option);
      haptic.answered(option);
    } catch {
      // The request is still open: it stays on the screen, and says the answer did not go.
      haptic.error();
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };
  return (
    <View
      style={{
        margin: 12,
        padding: 12,
        borderRadius: 12,
        borderWidth: 2,
        borderColor: colors.attention,
        backgroundColor: colors.card,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: 'row', alignItems: 'center', gap: 10 }}>
        {isAnonymous(asker) ? null : <WhoFace who={asker} size={28} state="asking" />}
        <Text style={{ color: colors.text, fontWeight: '700', fontSize: 15, flex: 1 }}>
          {prompt.title}
          {prompt.lead === false && prompt.role ? (
            <Text style={{ color: colors.sub, fontWeight: '400' }}>
              {' '}
              · {t('from')} {people.label(prompt.role)}
            </Text>
          ) : null}
        </Text>
      </View>
      {prompt.detail ? (
        <Text
          selectable
          style={{
            fontFamily: mono,
            fontSize: 12,
            color: colors.text,
            backgroundColor: colors.code,
            padding: 8,
            borderRadius: 6,
          }}
        >
          {prompt.detail}
        </Text>
      ) : null}
      {prompt.read_only && prompt.role ? (
        <Text style={{ color: colors.sub, fontSize: 12 }}>
          {people.label(prompt.role)} {t('is read only · this command runs in your working tree')}
        </Text>
      ) : null}
      {failed ? (
        <Text accessibilityRole="alert" style={{ color: colors.dangerInk, fontSize: 13 }}>
          {t('Could not send the answer.')}
        </Text>
      ) : null}
      <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: 8 }}>
        {prompt.options.map(([id, name]) => (
          <Pressable
            key={id}
            disabled={busy}
            onPress={() => go(id)}
            accessibilityRole="button"
            accessibilityState={{ disabled: busy, busy }}
            style={{
              minHeight: 44,
              paddingHorizontal: 16,
              borderRadius: 10,
              backgroundColor: colors.primary,
              justifyContent: 'center',
              opacity: busy ? 0.5 : 1,
            }}
          >
            <Text style={{ color: colors.onPrimary, fontWeight: '700' }}>{t(name)}</Text>
          </Pressable>
        ))}
        <Pressable
          disabled={busy}
          onPress={() => go(null)}
          accessibilityRole="button"
          style={{
            minHeight: 44,
            paddingHorizontal: 16,
            borderRadius: 10,
            borderWidth: 1,
            borderColor: colors.line,
            justifyContent: 'center',
          }}
        >
          <Text style={{ color: colors.text, fontWeight: '600' }}>{t('No')}</Text>
        </Pressable>
      </View>
    </View>
  );
}

/** Slack's day divider: a hairline either side of "Today", "Yesterday" or the date. */
export function DayRow({ at }: { at: number }) {
  const { colors, t, lang } = usePrefs();
  const label = dayLabel(at);
  const text =
    label.kind === 'today'
      ? t('Today')
      : label.kind === 'yesterday'
        ? t('Yesterday')
        : new Date(label.at).toLocaleDateString(lang === 'ja' ? 'ja-JP' : 'en-US', {
            weekday: 'short',
            month: 'short',
            day: 'numeric',
          });
  return (
    <View
      accessibilityRole="header"
      style={{
        flexDirection: 'row',
        alignItems: 'center',
        gap: 10,
        marginVertical: 10,
        paddingHorizontal: 12,
      }}
    >
      <View style={{ flex: 1, height: 1, backgroundColor: colors.line }} />
      <Text style={{ color: colors.sub, fontSize: 12, fontWeight: '700' }}>{text}</Text>
      <View style={{ flex: 1, height: 1, backgroundColor: colors.line }} />
    </View>
  );
}

/** Slack's "New" line above the first message since the conversation was last open, in the colour of what waits for you (red here is an error). */
export function NewLine() {
  const { colors, t } = usePrefs();
  return (
    <View
      testID="new-line"
      accessibilityRole="header"
      style={{
        flexDirection: 'row',
        alignItems: 'center',
        gap: 8,
        marginVertical: 10,
        paddingHorizontal: 12,
      }}
    >
      <View style={{ flex: 1, height: 1, backgroundColor: colors.primary }} />
      <Text style={{ color: colors.primary, fontSize: 12, fontWeight: '700' }}>{t('New')}</Text>
    </View>
  );
}

export function DividerView({ at, where }: { at: number; where: string | null }) {
  const { colors, t } = usePrefs();
  return (
    <Text style={{ textAlign: 'center', color: colors.sub, fontSize: 12, marginVertical: 8 }}>
      {t('continued at')} {hhmm(at)}
      {where ? ` · ${where}` : ''}
    </Text>
  );
}

export function EntryMedia({
  entry,
  thread,
  onOpen,
}: {
  entry: Extract<Entry, { type: 'media' }>;
  thread: string;
  onOpen: (id: string) => void;
}) {
  const { client } = useSession();
  const { colors } = usePrefs();
  const url = client?.mediaUrl(thread, entry.media.sha);
  if (!url) return null;
  return (
    <View style={{ marginLeft: INDENT, marginRight: 12, marginVertical: 4 }}>
      {entry.media.caption ? (
        <Text style={{ color: colors.text, fontSize: 14, marginBottom: 4 }}>
          {entry.media.caption}
        </Text>
      ) : null}
      <MediaCard
        url={url}
        kind={entry.media.kind}
        name={entry.media.name}
        kept={entry.media.kept}
        onOpen={() => onOpen(`m:${entry.media.sha}`)}
      />
    </View>
  );
}

export type { ThreadLine, Member };
export { useMemo };
