import { describe, expect, it } from 'vitest';
import type { ConversationUpdate } from '@orochi/protocol';
import { applyUpdate, keepRows, toolRows, withEarlier } from '../src';

const item = (seq: number, text = `t${seq}`) => ({ seq, text, kind: 'agent_message' }) as any;
const said = (seq: number) => ({ seq, kind: 'message', text: `s${seq}` }) as any;
const whole = (over: Partial<ConversationUpdate> = {}): ConversationUpdate => ({
  version: 'v1',
  base: null,
  thread: { id: 'c', status: 'working' } as any,
  running_turn: 't1',
  level: null,
  items: [item(1), item(2), item(4)],
  gone: [],
  said_kept: 0,
  said: [said(1), said(2)],
  seats: [{ seat_id: 'a' } as any],
  files: [],
  members: [{ name: 'eve' } as any],
  ...over,
});

describe('a conversation kept up with by what changed', () => {
  it('is held from its newest turns, with the turns before put in front when read', () => {
    const first = applyUpdate(null, whole({ items: [item(7), item(8)], from: 3, earlier: true }))!;
    expect([first.from, first.earlier]).toEqual([3, true]);
    const more = withEarlier(first, {
      items: [item(4), item(5), item(7)],
      from: 2,
      from_seq: 4,
      earlier: true,
    });
    expect(more.thread.items.map((i) => i.seq)).toEqual([4, 5, 7, 8]);
    expect(more.thread.items[2]).toBe(first.thread.items[0]);
    expect([more.from, more.earlier, more.version]).toEqual([2, true, 'v1']);
    // What changes afterwards is put into all that is held, and the part still begins there.
    const next = applyUpdate(
      more,
      whole({ version: 'v2', base: 'v1', items: [item(9)], from: 3, earlier: true }),
    )!;
    expect(next.thread.items.map((i) => i.seq)).toEqual([4, 5, 7, 8, 9]);
    expect([next.from, next.fromSeq, next.earlier]).toEqual([2, 4, true]);
    const all = withEarlier(next, { items: [item(1)] });
    expect([all.from, all.fromSeq, all.earlier]).toEqual([null, null, false]);
    expect(all.thread.items[0]!.seq).toBe(1);
  });

  it('takes a whole answer, and puts changes into it in order', () => {
    const first = applyUpdate(null, whole())!;
    const next = applyUpdate(
      first,
      whole({
        version: 'v2',
        base: 'v1',
        thread: { id: 'c', status: 'idle' } as any,
        running_turn: null,
        items: [item(5), item(2, 'done')],
        gone: [4],
        said_kept: 2,
        said: [said(3)],
        seats: null,
        files: null,
        members: null,
      }),
    )!;
    expect(next.version).toBe('v2');
    expect(next.thread.items.map((i) => [i.seq, i.text])).toEqual([
      [1, 't1'],
      [2, 'done'],
      [5, 't5'],
    ]);
    expect(next.thread.items[0]).toBe(first.thread.items[0]);
    expect(next.thread.thread.status).toBe('idle');
    expect(next.said.map((s) => s.seq)).toEqual([1, 2, 3]);
    expect(next.thread.seats).toBe(first.thread.seats);
    expect(next.members).toBe(first.members);
  });

  it('skips identical snapshots but notices header-only changes with the same version', () => {
    const held = applyUpdate(null, whole())!;
    const empty = whole({
      base: 'v1',
      items: [],
      said_kept: 2,
      said: [],
      seats: null,
      files: null,
      members: null,
    });
    expect(applyUpdate(held, empty)!.thread).toBe(held.thread);
    for (const change of [
      { running_turn: 't2' },
      { level: 'full' },
      { thread: { ...empty.thread, unread: 1 } },
    ]) {
      expect(applyUpdate(held, { ...empty, ...change })!.thread).not.toBe(held.thread);
    }
    const appended = applyUpdate(held, { ...empty, items: [item(4, 'new'), item(5)] })!;
    expect(appended.thread.items.map((i) => i.text)).toEqual(['t1', 't2', 'new', 't5']);
    expect(held.thread.items.at(-1)?.text).toBe('t4');
  });

  it('keeps the very same lists when only the row changed', () => {
    const first = applyUpdate(null, whole())!;
    const next = applyUpdate(
      first,
      whole({ base: 'v1', items: [], said_kept: 2, said: [], members: null }),
    )!;
    expect(next.thread.items).toBe(first.thread.items);
    expect(next.said).toBe(first.said);
  });

  it('refuses an answer built on something it does not hold, and replaces on a whole one', () => {
    const first = applyUpdate(null, whole())!;
    expect(applyUpdate(null, whole({ base: 'v1' }))).toBeNull();
    expect(applyUpdate(first, whole({ base: 'v0' }))).toBeNull();
    expect(applyUpdate(first, whole({ items: [item(9)], said: [] }))).toMatchObject({
      thread: { items: [{ seq: 9 }] },
      said: [],
    });
  });

  it('keeps a row that says the same thing, so it is not drawn again', () => {
    const before = [
      { key: 'a', voice: { text: 'x', mentions: [] } },
      { key: 'b', voice: { text: 'y', mentions: [] } },
    ];
    const next = keepRows(before, [
      { key: 'a', voice: { text: 'x', mentions: [] } },
      { key: 'b', voice: { text: 'y!', mentions: [] } },
    ]);
    expect(next[0]).toBe(before[0]);
    expect(next[1]).not.toBe(before[1]);
    expect(next[1]!.voice.text).toBe('y!');
  });

  it('says which rows were given cut, so the rest is asked for when one is opened', () => {
    const call = { ...item(1), kind: 'tool_call', data: { title: 'Bash' } };
    expect(toolRows([{ ...call, clipped: true }, call]).map((r) => r.clipped)).toEqual([
      true,
      false,
    ]);
  });
});
