import { describe, expect, it } from 'vitest';
import {
  CACHE_MAX_CHARS,
  CONVERSATIONS_KEPT,
  buildTimeline,
  cacheSlot,
  conversationSlot,
  dropConversationsOf,
  keepConversation,
  linkNotice,
  conversationAccess,
  packConversation,
  packLastKnown,
  quotaWait,
  unpackConversation,
  unpackConversationIndex,
  unpackLastKnown,
} from '../src';

const thread = (id: string, updated_at: number) =>
  ({ id, title: `Conversation ${id}`, status: 'idle', updated_at, doing: 'x'.repeat(200) }) as any;
const project = (id: string, threads: number) =>
  ({
    id,
    name: id,
    threads: Array.from({ length: threads }, (_, i) => thread(`${id}-${i}`, i)),
  }) as any;

describe('the last word of a desktop', () => {
  it('comes back as it was written, with when', () => {
    const data = {
      projects: [project('p', 3)],
      residents: [{ name: 'brain', thread_id: 't' } as any],
      mentions: [{ message_id: 1, text: 'hi' } as any],
    };
    const packed = packLastKnown(data, 1234)!;
    expect(unpackLastKnown(packed)).toEqual({ at: 1234, ...data });
  });
  it('is one slot per desktop', () => {
    expect(cacheSlot('m1')).not.toBe(cacheSlot('m2'));
  });
  it('is thinned to the most recent conversations rather than grow without bound', () => {
    const data = { projects: [project('a', 500), project('b', 500)], residents: [], mentions: [] };
    const packed = packLastKnown(data, 1)!;
    expect(packed.length).toBeLessThanOrEqual(CACHE_MAX_CHARS);
    const back = unpackLastKnown(packed)!;
    expect(back.projects.map((p) => p.name)).toEqual(['a', 'b']);
    expect(back.projects[0]!.threads.length).toBeLessThan(500);
    // The newest are the ones kept.
    expect(back.projects[0]!.threads[0]!.id).toBe('a-499');
  });
  it('is not written at all when even the thinnest form is too large', () => {
    expect(
      packLastKnown({ projects: [project('a', 50)], residents: [], mentions: [] }, 1, 500),
    ).toBeNull();
  });
  it('reads nothing from a missing, damaged or foreign record', () => {
    expect(unpackLastKnown(null)).toBeNull();
    expect(unpackLastKnown('')).toBeNull();
    expect(unpackLastKnown('{not json')).toBeNull();
    expect(
      unpackLastKnown('{"v":99,"at":1,"projects":[],"residents":[],"mentions":[]}'),
    ).toBeNull();
    expect(unpackLastKnown('{"v":1,"at":1,"projects":{},"residents":[],"mentions":[]}')).toBeNull();
    expect(
      unpackLastKnown('{"v":1,"at":1,"projects":[{"id":"p"}],"residents":[],"mentions":[]}'),
    ).toBeNull();
  });
});

describe('what a screen says about its desktop', () => {
  const base = { connection: 'open', loaded: true, failed: false, stale: false } as const;
  it('says nothing while it is connected and reading', () => {
    expect(linkNotice(base)).toBeNull();
  });
  it('says the lists are the last known once a read has failed', () => {
    expect(linkNotice({ ...base, connection: 'closed', failed: true })).toBe('offline');
    expect(linkNotice({ ...base, loaded: false, stale: true, failed: true })).toBe('offline');
  });
  it('says it is reconnecting when only the socket is down', () => {
    expect(linkNotice({ ...base, connection: 'connecting' })).toBe('reconnecting');
    expect(linkNotice({ ...base, connection: 'closed' })).toBe('reconnecting');
  });
  it('says it is connecting over a kept list, and nothing over an empty first screen', () => {
    expect(linkNotice({ ...base, connection: 'connecting', loaded: false, stale: true })).toBe(
      'connecting',
    );
    expect(
      linkNotice({ ...base, connection: 'connecting', loaded: false, stale: false }),
    ).toBeNull();
  });
});

describe('a conversation kept for reading offline', () => {
  const item = (seq: number, kind: string, over: object = {}) =>
    ({ seq, turn: 't1', kind, text: `text ${seq}`, at: seq, lane: 0, data: null, ...over }) as any;
  const live = () => ({
    thread: {
      thread: {
        id: 'c1',
        title: 'Fix it',
        status: 'working',
        asking: 1,
        seats: 2,
        doing: 'cargo test',
        running_since: 5,
        background: 1,
      } as any,
      running_turn: 't1',
      items: [item(1, 'user_message'), item(2, 'agent_message', { role: 'lead' })],
      seats: [
        { turn: 't1', ordinal: 0, state: 'working', doing: 'x', peer_status: 'y', role: 'lead' },
        { turn: 't0', ordinal: 0, state: 'done', doing: null, peer_status: null, role: 'lead' },
      ] as any,
      files: [{ turn: 't1', path: 'a.rs' } as any],
    },
    said: [],
    members: [
      { name: 'bob', state: 'asking', live: true, doing: 'reading', needs: 'asking' } as any,
      { name: 'eve', state: 'failed', live: false, doing: null, needs: null } as any,
    ],
  });

  it('scopes cancellation to the displayed wait and never restores it from the cache', () => {
    const data = live();
    const row = Object.assign(data.thread.thread, {
      status: 'held',
      held_since: 1_798_207_000_123,
      held_until: 1_798_208_000,
    });
    const expected = { since: row.held_since, reset: row.held_until * 1000 };
    expect(quotaWait(row, 'c1')).toEqual(expected);
    expect(quotaWait(row, 'c2')).toBeNull();
    expect(quotaWait({ ...row, status: 'working' }, 'c1')).toBeNull();
    for (const since of [undefined, null, -1, 0, 0.5, Infinity, Number.MAX_SAFE_INTEGER + 1]) {
      expect(quotaWait({ ...row, held_since: since }, 'c1')).toEqual({ ...expected, since: null });
    }
    const saved = unpackConversation(packConversation(data, 77))!.thread.thread;
    expect(saved).toMatchObject({ status: 'idle', held_since: null, held_until: null });
    expect(quotaWait(saved, 'c1')).toBeNull();
  });

  it('comes back with what was said and nothing that was only true then', () => {
    const back = unpackConversation(packConversation(live(), 77))!;
    expect(back.at).toBe(77);
    expect(back.thread.items.map((i) => i.text)).toEqual(['text 1', 'text 2']);
    expect(back.thread.running_turn).toBeNull();
    expect(back.thread.thread).toMatchObject({
      status: 'idle',
      asking: 0,
      seats: 0,
      doing: null,
      running_since: null,
    });
    expect(back.thread.seats.map((s) => [s.state, s.doing, s.peer_status])).toEqual([
      ['unknown', null, null],
      ['done', null, null],
    ]);
    expect(back.members.map((m) => [m.state, m.live, m.doing, m.needs])).toEqual([
      ['unknown', false, null, null],
      ['failed', false, null, null],
    ]);
  });
  it('draws no working line and no request, whatever the record claims', () => {
    // A record written by hand (or by a later version) is settled again when it is read.
    const forged = JSON.stringify({ v: 1, at: 1, ...live() });
    const back = unpackConversation(forged)!;
    const kinds = buildTimeline({ ...back, prompts: [] }).map((e) => e.type);
    expect(kinds).not.toContain('live');
    expect(kinds).not.toContain('ask');
    expect(kinds).toContain('post');
  });
  it('keeps a state that is a fact of the past', () => {
    const data = live();
    data.thread.thread.status = 'failed';
    expect(unpackConversation(packConversation(data, 1))!.thread.thread.status).toBe('failed');
  });
  it('drops its oldest items rather than grow without bound, or is not written', () => {
    const data = live();
    data.thread.items = Array.from({ length: 2000 }, (_, i) =>
      item(i, 'agent_message', { text: 'x'.repeat(400), turn: `t${i}` }),
    );
    const packed = packConversation(data, 1, 300_000)!;
    expect(packed.length).toBeLessThanOrEqual(300_000);
    const back = unpackConversation(packed)!;
    expect(back.thread.items.at(-1)!.seq).toBe(1999);
    expect(back.thread.items.length).toBeLessThan(2000);
    // Files of turns that were dropped go with them.
    expect(back.thread.files).toEqual([]);
    expect(packConversation(data, 1, 1000)).toBeNull();
  });
  it('reads a damaged or foreign record as nothing', () => {
    expect(unpackConversation('{')).toBeNull();
    expect(unpackConversation(JSON.stringify({ v: 1, at: 1, thread: {} }))).toBeNull();
    expect(unpackConversation(null)).toBeNull();
  });
  it('keeps the few most recently opened, per desktop and conversation', () => {
    expect(conversationSlot('m1', 'a')).not.toBe(conversationSlot('m2', 'a'));
    let index = unpackConversationIndex(null);
    for (let i = 0; i < CONVERSATIONS_KEPT; i++)
      index = keepConversation(index, 'm1', `c${i}`, i).index;
    const again = keepConversation(index, 'm1', 'c0', 100);
    expect(again.dropped).toEqual([]);
    expect(again.index[0]).toEqual({ machine: 'm1', thread: 'c0', at: 100 });
    const more = keepConversation(again.index, 'm2', 'new', 101);
    expect(more.index).toHaveLength(CONVERSATIONS_KEPT);
    expect(more.dropped.map((k) => k.thread)).toEqual(['c1']);
    const gone = dropConversationsOf(more.index, 'm1');
    expect(gone.index.map((k) => k.machine)).toEqual(['m2']);
    expect(gone.dropped).toHaveLength(CONVERSATIONS_KEPT - 1);
    expect(unpackConversationIndex(JSON.stringify(more.index))).toEqual(more.index);
    expect(unpackConversationIndex('nope')).toEqual([]);
  });
});

describe('opening a chat', () => {
  it('keeps the draft mounted while awaiting fresh messages, even when the cache wins', () => {
    expect(conversationAccess(null, false, false, true)).toBe('pending');
    expect(conversationAccess(100, true, false, true)).toBe('pending');
    expect(conversationAccess(null, true, false, true)).toBe('live');
  });
  it('shows read-only on a failed cached read and clears it after recovery', () => {
    expect(conversationAccess(100, true, true, true)).toBe('offline');
    expect(conversationAccess(100, true, false, false)).toBe('offline');
    expect(conversationAccess(null, true, false, true)).toBe('live');
  });
});
