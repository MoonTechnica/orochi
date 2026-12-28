import type { ItemRow } from '@orochi/protocol';
import { describe, expect, it } from 'vitest';
import {
  ago,
  buildMemberThread,
  buildTimeline,
  dayLabel,
  firstUnreadIndex,
  footerLabel,
  footerOf,
  latestReplyAt,
  newReplyCount,
  orderThreads,
  repliedToThread,
  summarizeThreads,
  threadView,
  unreadThreads,
  withDays,
  withNewLine,
  withNewThreadLine,
  type Entry,
} from '../src';
import { fixture } from './fixtures';

const channel = fixture('channel');
const input = () => ({
  thread: channel.thread,
  said: channel.room,
  members: channel.members,
  prompts: [],
});

describe('thread summaries from the channel fixture', () => {
  const all = summarizeThreads(input());
  const impl = all.find((s) => s.name === 'implementer')!;
  const rev = all.find((s) => s.name === 'reviewer')!;

  it('has one thread per member, with its assignment as the parent', () => {
    expect(all.map((s) => s.name).sort()).toEqual(['implementer', 'reviewer']);
    expect(impl.parent?.text).toContain('@implementer tests');
  });

  it('counts replies, names up to three distinct participants, and knows the last reply', () => {
    const lines = buildMemberThread({ ...input(), name: 'implementer' }).lines;
    expect(impl.replies).toBe(lines.filter((l) => l.type === 'post').length);
    expect(impl.replies).toBeGreaterThanOrEqual(3);
    expect(impl.participants.length).toBeLessThanOrEqual(3);
    const keys = impl.participants.map((v) => v.role || v.who);
    expect(new Set(keys).size).toBe(keys.length);
    expect(impl.lastAt).not.toBeNull();
    expect(impl.lastText.length).toBeGreaterThan(0);
  });

  it('says what needs you, and keeps "done" off the footer', () => {
    expect(impl.needs).toBe('trial');
    expect(impl.needsYou).toBe(false);
    expect(footerOf(impl, null).caption).toBe('trial clean');
    expect(rev.live).toBe(true);
    expect(footerOf(rev, null).caption).toContain('Read test_greet.py');
    const settled = {
      ...impl,
      state: { tone: 'muted' as const, label: 'done' },
      settled: true,
      live: false,
    };
    expect(footerOf(settled, null).caption).toBeNull();
  });
});

describe('unread given what was last seen', () => {
  const s = summarizeThreads(input()).find((x) => x.name === 'implementer')!;
  it('is unread when nothing was seen, or something newer than that arrived', () => {
    expect(footerOf(s, undefined).unread).toBe(true);
    expect(footerOf(s, s.lastAt! - 1).unreadCount).toBeGreaterThan(0);
  });
  it('is read once the latest reply is seen', () => {
    const at = latestReplyAt(buildMemberThread({ ...input(), name: 'implementer' }).lines)!;
    expect(footerOf(s, at).unread).toBe(false);
    expect(footerOf(s, at).unreadCount).toBe(0);
  });
  it('never counts your own replies as unread', () => {
    expect(footerOf({ ...s, replyAts: [] }, 0).unread).toBe(false);
  });
});

describe('the threads list order', () => {
  const rows = summarizeThreads(input());
  const impl = rows.find((x) => x.name === 'implementer')!;
  const rev = rows.find((x) => x.name === 'reviewer')!;
  it('puts unread first, then the latest reply', () => {
    const seenAll = { implementer: impl.lastAt!, reviewer: rev.lastAt! };
    expect(orderThreads(rows, seenAll).map((s) => s.name)).toEqual(
      [impl, rev].sort((a, b) => b.lastAt! - a.lastAt!).map((s) => s.name),
    );
    const older = impl.lastAt! < rev.lastAt! ? impl : rev;
    const newer = older === impl ? rev : impl;
    const seen = { [older.name]: 0, [newer.name]: newer.lastAt! };
    expect(orderThreads(rows, seen)[0]!.name).toBe(older.name);
    expect(unreadThreads(rows, seen)).toBe(1);
  });
  it('counts a thread that needs you as hot even when seen', () => {
    const asking = { ...impl, needsYou: true };
    const seen = { implementer: impl.lastAt!, reviewer: rev.lastAt! };
    expect(unreadThreads([asking, rev], seen)).toBe(1);
  });
});

describe('the broadcast caption', () => {
  it('marks the reply that was also sent to the channel, and only that one', () => {
    const entries = buildTimeline(input());
    const posts = entries.filter((e): e is Extract<Entry, { type: 'post' }> => e.type === 'post');
    const sent = posts.filter((p) => repliedToThread(p.voice));
    expect(sent).toHaveLength(1);
    expect(sent[0]!.voice.text).toContain('Done: two tests');
    expect(sent[0]!.voice.thread).toBe('implementer');
    expect(posts.filter((p) => !repliedToThread(p.voice)).length).toBeGreaterThan(0);
  });
  it('is also marked in the thread, as "also sent"', () => {
    const lines = buildMemberThread({ ...input(), name: 'implementer' }).lines;
    expect(lines.filter((l) => l.type === 'post' && l.voice.broadcast)).toHaveLength(1);
  });
});

describe('day dividers', () => {
  const day = (d: number, h = 10) => new Date(2026, 10, d, h, 0, 0).getTime();
  const post = (key: string, at: number, run = false): Entry => ({
    type: 'post',
    key,
    run,
    turn: null,
    voice: {
      who: 'lead',
      to: null,
      role: 'lead',
      agent: null,
      provider: null,
      model: null,
      at,
      text: key,
      mine: false,
      mentions: [],
      mentionsYou: false,
    },
  });
  it('labels Today, Yesterday and a date', () => {
    const now = day(18, 15);
    expect(dayLabel(day(18, 1), now)).toEqual({ kind: 'today' });
    expect(dayLabel(day(17, 23), now)).toEqual({ kind: 'yesterday' });
    expect(dayLabel(day(10), now)).toEqual({ kind: 'date', at: day(10) });
  });
  it('puts a divider before the first post of each day and starts a new run after it', () => {
    const out = withDays([
      post('a', day(16)),
      post('b', day(16, 11), true),
      post('c', day(17), true),
    ]);
    expect(out.map((e) => e.type)).toEqual(['day', 'post', 'post', 'day', 'post']);
    const b = out[2]!;
    expect(b.type === 'post' && b.run).toBe(true);
    const c = out[4]!;
    expect(c.type === 'post' && c.run).toBe(false);
  });
  it('gives rows with no time no divider of their own', () => {
    const out = withDays([
      { type: 'route', key: 'r', text: '', resumed: false },
      post('a', day(16)),
    ]);
    expect(out.map((e) => e.type)).toEqual(['route', 'day', 'post']);
  });
});

describe('the thread screen', () => {
  const lines = buildMemberThread({ ...input(), name: 'implementer' }).lines;
  it('splits the parent from the replies and counts the replies', () => {
    const v = threadView(lines);
    expect(v.parent?.text).toContain('@implementer tests');
    expect(v.count).toBe(lines.filter((l) => l.type === 'post').length);
    expect(v.replies.some((l) => l.type === 'parent')).toBe(false);
    expect(v.replies.some((l) => l.type === 'day')).toBe(true);
  });
  it('finds the first unread reply, or nothing when all are seen', () => {
    const first = firstUnreadIndex(lines, 0)!;
    expect(lines[first]!.type).toBe('post');
    expect(firstUnreadIndex(lines, latestReplyAt(lines))).toBeNull();
  });
  it('detects replies that arrived after the reader was last at the bottom', () => {
    const seen = latestReplyAt(lines)!;
    expect(newReplyCount(lines, seen)).toBe(0);
    const base = (lines.find((l) => l.type === 'post') as any).voice;
    const arrived = [
      ...lines,
      {
        type: 'post' as const,
        key: 'n',
        run: false,
        report: false,
        voice: { ...base, at: seen + 5000, mine: false },
      },
      {
        type: 'post' as const,
        key: 'm',
        run: false,
        report: false,
        voice: { ...base, at: seen + 6000, mine: true },
      },
    ];
    expect(newReplyCount(arrived, seen)).toBe(1);
  });
});

describe('relative time and the accessibility label', () => {
  const now = 1_800_000_000_000;
  it('reads "just now", minutes, hours and days, in English and Japanese', () => {
    expect(ago(now - 10_000, now)).toBe('just now');
    expect(ago(now - 4 * 60_000, now)).toBe('4m ago');
    expect(ago(now - 4 * 60_000, now, 'en', true)).toBe('4 minutes ago');
    expect(ago(now - 61 * 60_000, now, 'en', true)).toBe('1 hour ago');
    expect(ago(now - 3 * 86_400_000, now)).toBe('3d ago');
    expect(ago(now - 4 * 60_000, now, 'ja')).toBe('4分前');
    expect(ago(now / 1000 - 120, now)).toBe('2m ago');
  });
  it('reads a footer for a screen reader', () => {
    const s = summarizeThreads(input()).find((x) => x.name === 'implementer')!;
    const f = footerOf(s, null);
    const text = footerLabel(s, f, s.lastAt! + 4 * 60_000, 'en', (k) => k);
    expect(text).toContain(`${s.replies} repl`);
    expect(text).toContain('last reply 4 minutes ago');
    expect(text).toContain('unread');
  });
});

describe("Slack's New line", () => {
  const entries = withDays(buildTimeline(input()));
  const others = entries.filter(
    (e): e is Extract<Entry, { type: 'post' }> => e.type === 'post' && !e.voice.mine,
  );
  const at = (e: Extract<Entry, { type: 'post' }>) => Number(e.voice.at);

  it('stands before the first message someone else wrote after the last read, and before what came with it', () => {
    const target = others[others.length - 1]!;
    const shown = withNewLine(entries, at(target) - 1);
    const line = shown.findIndex((e) => e.type === 'new');
    expect(line).toBeGreaterThanOrEqual(0);
    expect(shown.filter((e) => e.type === 'new')).toHaveLength(1);
    const next = shown.slice(line + 1).find((e) => e.type === 'post');
    expect(next).toBe(target);
    // Nothing between the line and the message but the route, work and notes that came with it.
    const between = shown.slice(line + 1, shown.indexOf(target));
    expect(between.every((e) => ['route', 'work', 'aside'].includes(e.type))).toBe(true);
  });
  it("never marks the person's own message new", () => {
    const mine = entries.find(
      (e): e is Extract<Entry, { type: 'post' }> => e.type === 'post' && e.voice.mine,
    );
    if (!mine) return;
    const shown = withNewLine(entries, Number(mine.voice.at) - 1);
    const line = shown.findIndex((e) => e.type === 'new');
    const next = shown.slice(line + 1).find((e) => e.type === 'post') as any;
    expect(next?.voice.mine).not.toBe(true);
  });
  it('is not there when nothing came since, or when no read position is known', () => {
    const last = Math.max(...others.map(at));
    expect(withNewLine(entries, last)).toBe(entries);
    expect(withNewLine(entries, null)).toBe(entries);
    expect(withNewLine(entries, undefined)).toBe(entries);
  });
  it("stands before a member thread's first reply after the last read", () => {
    const names = channel.members.map((m: { name: string }) => m.name);
    for (const name of names) {
      const { lines } = buildMemberThread({ ...input(), name });
      const replies = threadView(lines).replies;
      const posts = replies.filter((l) => l.type === 'post' && !(l as any).voice.mine) as any[];
      if (!posts.length) continue;
      const shown = withNewThreadLine(replies, Number(posts[0].voice.at) - 1);
      const line = shown.findIndex((l) => l.type === 'new');
      expect(shown.slice(line + 1).find((l) => l.type === 'post')).toBe(posts[0]);
      expect(withNewThreadLine(replies, null)).toBe(replies);
      return;
    }
    throw new Error('no member thread with replies in the fixture');
  });
});

it('shows the project handoff after the assistant turn ends', () => {
  const base = input();
  const request = base.thread.items.find((item: ItemRow) => item.kind === 'user_message')!;
  const timeline = buildTimeline({
    ...base,
    said: [],
    thread: {
      ...base.thread,
      running_turn: null,
      items: [
        request,
        {
          ...request,
          seq: request.seq + 1,
          at: request.at + 1,
          kind: 'project_launch',
          status: 'started',
          text: '',
          data: {
            launch: { name: 'recipe-organizer' },
            root: '/work/recipe-organizer',
            thread: 'development-thread',
          },
        },
        {
          ...request,
          seq: request.seq + 2,
          at: request.at + 2,
          kind: 'brain_action',
          status: 'completed',
          text: '',
          data: {
            title: 'Start a project team',
            detail: 'recipe-organizer · /work/recipe-organizer\n\nBuild an import workflow.',
            thread: 'assigned-thread',
          },
        },
      ],
    },
  });
  expect(timeline.find((entry) => entry.type === 'project')).toMatchObject({
    name: 'recipe-organizer',
    path: '/work/recipe-organizer',
    status: 'Development session started',
    thread: 'development-thread',
  });
  expect(timeline.find((entry) => entry.type === 'project' && entry.action)).toMatchObject({
    name: 'Start a project team',
    path: 'recipe-organizer · /work/recipe-organizer',
    status: 'Completed',
    thread: 'assigned-thread',
  });
});

it('groups turns and summarizes many members without a full scan per turn or member', () => {
  const f = input();
  const members = Array.from({ length: 24 }, (_, n) => ({
    ...f.members[n % 2],
    name: 'helper-' + n,
  }));
  const items = Array.from({ length: 14 * 60 }, (_, n) => ({
    ...f.thread.items[n % 14],
    seq: n + 1,
    turn: 'turn-' + Math.floor(n / 14),
    at: 1000 + n,
    member: n % 14 > 8 ? members[Math.floor(n / 14) % members.length]!.name : null,
  }));
  // Count reads instead of asserting a machine-specific wall-clock threshold.
  let reads = 0;
  const tracked = new Proxy(items, {
    get(target, key, receiver) {
      if (typeof key === 'string' && /^\d+$/.test(key)) reads++;
      return Reflect.get(target, key, receiver);
    },
  });
  const next = { ...f, thread: { ...f.thread, items: tracked }, members };
  const all = summarizeThreads(next);
  expect(reads).toBeLessThan(items.length * 6);
  expect(all.length).toBeGreaterThanOrEqual(members.length);
  for (const row of all) {
    const { lines } = buildMemberThread({ ...next, name: row.name });
    expect(row.replies).toBe(lines.filter((l) => l.type === 'post').length);
  }
  reads = 0;
  const entries = buildTimeline(next);
  expect(reads).toBeLessThan(items.length * 16);
  const feet = entries.filter((e) => e.type === 'foot');
  expect(feet.length).toBeGreaterThan(1);
  expect(new Set(feet.map((e) => e.key)).size).toBe(feet.length);
});
