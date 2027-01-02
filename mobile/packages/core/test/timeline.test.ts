import { describe, expect, it } from 'vitest';
import type { ItemRow, SeatRow } from '@orochi/protocol';
import {
  appLink,
  buildMemberThread,
  messageLines,
  buildTimeline,
  activeMembers,
  memberState,
  bucketize,
  listSections,
  queuedTurns,
  galleryOf,
  sentInPost,
} from '../src';
import { fixture } from './fixtures';

const channel = fixture('channel');
const input = () => ({
  thread: channel.thread,
  said: channel.room,
  members: channel.members,
  prompts: [],
});

describe('timeline from the channel fixture', () => {
  const entries = buildTimeline(input());
  const posts = entries.filter((e) => e.type === 'post');

  it('keeps the person, the lead and channel posts, and folds member work away', () => {
    const whos = posts.map((p) => (p.type === 'post' ? p.voice.who : ''));
    expect(whos[0]).toBe('you');
    expect(whos).toContain('lead');
    // A member's own tool calls (lane > 0, member set) never reach the body.
    expect(entries.filter((e) => e.type === 'work')).toHaveLength(0);
  });

  it('draws one assignment post per member with a bar under it', () => {
    const bars = entries.filter((e) => e.type === 'bar');
    expect(bars.map((b) => (b.type === 'bar' ? b.bar.name : ''))).toEqual([
      'implementer',
      'reviewer',
    ]);
    const impl = bars[0]!;
    if (impl.type !== 'bar') throw new Error();
    expect(impl.bar.replies).toBe(3);
    expect(impl.bar.needs).toBe('trial');
    expect(impl.bar.state.label).toBe('trial clean');
    const rev = bars[1]!;
    if (rev.type !== 'bar') throw new Error();
    expect(rev.bar.state.tone).toBe('live');
    expect(rev.bar.state.label).toContain('Read test_greet.py');
  });

  it('puts a bar straight after its handoff post, not after thread replies', () => {
    const idx = entries.findIndex((e) => e.type === 'bar' && e.bar.name === 'implementer');
    const before = entries[idx - 1]!;
    expect(before.type).toBe('post');
    if (before.type === 'post') expect(before.voice.text).toContain('@implementer tests');
  });

  it('shows a reply sent also to the channel, and not the thread-only replies', () => {
    const texts = posts.map((p) => (p.type === 'post' ? p.voice.text : ''));
    expect(texts.some((t) => t.startsWith('Done: two tests'))).toBe(true);
    expect(texts.some((t) => t.includes('Tests only, greet.py'))).toBe(false);
  });

  it('flags @you posts and the user note, which continues the member thread', () => {
    const you = posts.find((p) => p.type === 'post' && p.voice.mentionsYou);
    expect(you).toBeTruthy();
    const note = posts.find((p) => p.type === 'post' && p.voice.mine);
    expect(note).toBeTruthy();
    // The second handoff to the same member continues its thread: still two bars.
    expect(entries.filter((e) => e.type === 'bar')).toHaveLength(2);
  });

  it('keeps a live member in a single accessible thread before the assignment arrives', () => {
    const data = structuredClone(input());
    const worker = data.members.find((m: { name: string }) => m.name === 'implementer');
    worker.live = true;
    worker.seat_id = 'live-work';
    data.thread.seats.push({
      seat_id: worker.seat_id,
      role: worker.name,
      member: worker.name,
      background: true,
      origin: 'lead',
      state: 'working',
    });
    const progress = {
      ...data.thread.items[0],
      kind: 'agent_message',
      seat_id: worker.seat_id,
      member: worker.name,
      text: 'Compiling now',
      at: Date.now(),
      seq: 9987,
    };
    data.thread.items.push(progress);
    const current = { ...data, said: [] };
    const timeline = buildTimeline(current);
    expect(timeline.filter((e) => e.type === 'bar' && e.bar.name === worker.name)).toHaveLength(1);
    const detail = buildMemberThread({ ...current, name: worker.name });
    expect(
      detail.lines.find((l) => l.type === 'post' && l.voice.text === progress.text),
    ).toMatchObject({ report: false });
  });

  it('draws a completion turn as one reports line naming the members', () => {
    const line = entries.find((e) => e.type === 'reports');
    expect(line && line.type === 'reports' && line.names).toEqual(['implementer']);
  });

  it('shows the member’s direct reply and attributes any lead relay to the lead', () => {
    const data = input();
    const thread = {
      ...data.thread,
      seats: [{ ...data.thread.seats[0], turn: 'previous', ordinal: 100, origin: 'user-channel' }],
      items: [
        {
          ...data.thread.items[0],
          seq: 9001,
          kind: 'agent_message',
          turn: 'previous',
          lane: 100,
          member: 'reviewer',
          role: 'reviewer',
          text: 'Here is my answer.',
          failed: false,
        },
        {
          ...data.thread.items[0],
          seq: 9002,
          kind: 'agent_message',
          turn: 'handover',
          lane: 0,
          member: null,
          role: 'reviewer',
          turn_origin: 'background',
          text: 'I asked for a reply.',
          failed: false,
        },
      ],
    };
    const posts = buildTimeline({ ...data, said: [], thread }).filter((e) => e.type === 'post');
    expect(posts.map((post) => [post.voice.who, post.voice.text])).toEqual([
      ['reviewer', 'Here is my answer.'],
      ['lead', 'I asked for a reply.'],
    ]);
  });

  it("hides Orochi's own wake and the status word a lead ends on", () => {
    const data = input();
    const item = data.thread.items[0];
    const row = (seq: number, kind: string, text: string, origin: string | null) => ({
      ...item,
      seq,
      kind,
      text,
      turn: origin ?? 'asked',
      turn_origin: origin,
      lane: 0,
      member: null,
      failed: false,
    });
    const thread = {
      ...data.thread,
      items: [
        row(1, 'user_message', 'how many keys?', null),
        row(2, 'agent_message', 'Two keys.\n\nSTATUS: blocked', null),
        row(3, 'user_message', 'Orochi (persistent level): not finished yet', 'persist'),
      ],
    };
    const posts = buildTimeline({ ...data, said: [], thread }).filter((e) => e.type === 'post');
    expect(posts.map((post) => [post.voice.who, post.voice.text])).toEqual([
      ['you', 'how many keys?'],
      ['lead', 'Two keys.'],
    ]);
  });

  it('shows the answer Orochi Brain gives a team as JSON as what it said and asks', () => {
    const data = input();
    const item = data.thread.items[0];
    const row = (seq: number, kind: string, text: string) => ({
      ...item,
      seq,
      kind,
      text,
      at: 1_000_000 + seq,
      turn: 'asked',
      turn_origin: null,
      lane: 0,
      member: null,
      failed: false,
    });
    const answer = JSON.stringify({
      action: 'continue',
      say: 'Go on with two keys.',
      ask: 'Confirm the third later.',
      minutes: null,
    });
    const thread = {
      ...data.thread,
      items: [
        row(1, 'user_message', 'how many keys?'),
        row(2, 'agent_message', answer),
        row(3, 'agent_message', 'The file holds {"action":"continue"} as written.'),
      ],
    };
    const posts = buildTimeline({ ...data, said: [], thread }).filter((e) => e.type === 'post');
    expect(posts.map((post) => post.voice.text)).toEqual([
      'how many keys?',
      'Go on with two keys.\n\nConfirm the third later.',
      'The file holds {"action":"continue"} as written.',
    ]);
  });

  it("draws what the person said into a turn Brain or Orochi began as the person's", () => {
    const data = input();
    const item = data.thread.items[0];
    for (const origin of ['brain_answer', 'persist']) {
      const row = (seq: number, text: string, steered: boolean) => ({
        ...item,
        seq,
        kind: 'user_message',
        text,
        turn: origin,
        turn_origin: origin,
        lane: 0,
        member: null,
        failed: false,
        data: steered ? { steered: true } : null,
      });
      const thread = {
        ...data.thread,
        items: [row(1, 'Go on with Bluesky.', false), row(2, 'I want all of them done.', true)],
      };
      const posts = buildTimeline({ ...data, said: [], thread }).filter((e) => e.type === 'post');
      const said = posts.find((post) => post.voice.text === 'I want all of them done.');
      expect(said?.voice.who, origin).toBe('you');
      expect(said?.voice.mine).toBe(true);
    }
  });

  it('shows the live line while working and open prompts for this thread', () => {
    const live = entries.find((e) => e.type === 'live');
    expect(live).toBeTruthy();
    const prompt = {
      id: 'p1',
      thread_id: channel.thread.thread.id,
      thread_title: '',
      project: '',
      kind: 'permission',
      agent: null,
      model: null,
      role: 'lead',
      title: 'Run?',
      detail: 'cargo test',
      options: [['allow', 'Allow']],
      created_at: 1,
      read_only: false,
      lead: true,
      workspace: null,
    };
    const withAsk = buildTimeline({
      ...input(),
      prompts: [prompt as any, { ...prompt, id: 'p2', thread_id: 'other' } as any],
    });
    expect(withAsk.filter((e) => e.type === 'ask')).toHaveLength(1);
  });

  it('says Orochi is about to carry the work on where nothing runs and a turn is to follow', () => {
    const data = input();
    const ended = {
      ...data.thread,
      running_turn: null,
      thread: { ...data.thread.thread, status: 'queued' as const, carrying: true },
      seats: data.thread.seats.map((seat: SeatRow) => ({ ...seat, state: 'failed' })),
    };
    const live = buildTimeline({ ...data, thread: ended }).find((e) => e.type === 'live');
    expect(live).toMatchObject({ carrying: true, starting: true, seats: [] });
    const idle = {
      ...ended,
      thread: { ...ended.thread, status: 'failed' as const, carrying: false },
    };
    expect(buildTimeline({ ...data, thread: idle }).some((e) => e.type === 'live')).toBe(false);
  });

  it('shows startup while the current turn has no active seat', () => {
    const data = input();
    const thread = {
      ...data.thread,
      running_turn: 'new-turn',
      seats: data.thread.seats.map((seat: SeatRow) => ({ ...seat, role: 'design', state: 'done' })),
    };
    const live = () => buildTimeline({ ...data, thread }).find((e) => e.type === 'live');
    expect(live()).toMatchObject({ starting: true, seats: [] });
    thread.seats.push({
      ...thread.seats[0]!,
      turn: 'new-turn',
      role: 'reviewer',
      state: 'working',
    });
    expect(live()).toMatchObject({ starting: false, seats: [{ role: 'lead', duty: 'reviewing' }] });
  });
});

describe('files the person sent', () => {
  it('come with the message, one pasted before its hash was recorded by its path', () => {
    const data = input();
    const old = 'f'.repeat(64);
    const item = {
      seq: 1,
      turn: 't1',
      kind: 'user_message',
      text: 'look',
      at: 1,
      lane: null,
      member: null,
      data: {
        attachments: [
          {
            name: 'shot.png',
            path: '/x/shot.png',
            image: true,
            sha: 'e'.repeat(64),
            kind: 'image',
          },
          { name: `${old}.png`, path: `/d/uploads/${old}.png`, image: true },
          { name: 'notes.txt', path: '/x/notes.txt', bytes: 9, image: false },
        ],
      },
    } as any;
    const post = buildTimeline({
      ...data,
      said: [],
      thread: { ...data.thread, items: [item], seats: [] },
    }).find((e) => e.type === 'post') as any;
    expect(post.voice.files.map((f: any) => [f.name, f.kind, f.sha?.[0] ?? null])).toEqual([
      ['shot.png', 'image', 'e'],
      ['', 'image', 'f'],
      ['notes.txt', null, null],
    ]);
    expect(galleryOf([item], { thread: 't', cwd: null }).map((g) => g.id[2])).toEqual(['e', 'f']);
    expect(sentInPost('see\n[image: /a.png]\n[file: /b.pdf]')).toMatchObject({
      text: 'see',
      files: [{ name: 'a.png' }, { name: 'b.pdf' }],
    });
  });
});

describe('a new conversation getting ready', () => {
  const row = (seq: number, kind: string, text: string, at: number, more = {}) =>
    ({ seq, turn: 't1', kind, text, at, lane: null, member: null, data: null, ...more }) as any;
  const read = (items: any[], status = 'working') => {
    const data = input();
    const thread = { ...data.thread, thread: { ...data.thread.thread, status }, items, seats: [] };
    return buildTimeline({
      ...data,
      said: [],
      thread: { ...thread, running_turn: status === 'working' ? 't1' : null } as any,
    }).find((e) => e.type === 'live') as any;
  };
  const start = [
    row(1, 'user_message', 'hi', 1000),
    row(2, 'stage', 'reading', 2000),
    row(3, 'stage', 'sandbox', 5000),
    row(4, 'stage', 'agents', 20000),
  ];
  const states = (live: any) => live.steps.map((s: any) => `${s.key}:${s.state}`);

  it('lists what is done, under way and to come, each ending where the next began', () => {
    expect(states(read(start.slice(0, 1), 'queued'))).toEqual([
      'open:running',
      'reading:pending',
      'agents:pending',
      'start:pending',
    ]);
    // Held for memory: listed only where it happens.
    expect(states(read([...start.slice(0, 2), row(3, 'stage', 'memory', 5000)]))).toEqual([
      'open:done',
      'reading:done',
      'memory:running',
      'agents:pending',
      'start:pending',
    ]);
    const live = read(start);
    expect(live.first).toBe(true);
    expect(states(live)).toEqual([
      'open:done',
      'reading:done',
      'sandbox:done',
      'agents:running',
      'start:pending',
    ]);
    expect(live.steps[2]).toMatchObject({ from: 5000, to: 20000 });
    const routed = read([
      ...start,
      row(5, 'route', '', 30000, { lane: 0, data: { agent: 'claude' } }),
    ]);
    expect(routed.steps.at(-1)).toMatchObject({ key: 'start', state: 'running', detail: 'claude' });
  });

  it('is over once the lead has said anything or could not be started', () => {
    expect(read([...start, row(5, 'agent_message', 'hello', 31000, { lane: 0 })]).first).toBe(
      false,
    );
    expect(
      read([start[0], row(2, 'note', 'no', 2000, { status: 'failed' })], 'queued'),
    ).toBeUndefined();
  });
});

describe('messages sent while a turn runs', () => {
  const item = (seq: number, turn: string, kind: string, text: string) =>
    ({
      seq,
      turn,
      turn_ordinal: seq,
      lane: kind === 'user_message' ? null : 0,
      role: kind === 'user_message' ? null : 'lead',
      agent: kind === 'user_message' ? null : 'claude',
      model: null,
      kind,
      status: null,
      text,
      data: null,
      truncated: false,
      patches: 0,
      at: seq * 1000,
      failed: false,
      turn_origin: null,
      provider: null,
    }) as any;
  const base = input().thread;
  const thread = (running: string | null | undefined, items: any[]) => ({
    ...base,
    thread: { ...base.thread, status: running ? 'working' : 'idle' },
    running_turn: running,
    seats: [],
    files: [],
    items,
  });
  const items = [
    item(1, 'a', 'user_message', 'first'),
    item(2, 'a', 'agent_message', 'done'),
    item(3, 'b', 'user_message', 'second'),
    item(4, 'b', 'agent_message', 'on it'),
    item(5, 'c', 'user_message', 'and also this'),
    item(6, 'd', 'user_message', 'and that'),
  ];
  const build = (running: string | null | undefined) =>
    buildTimeline({ thread: thread(running, items) as any, said: [], members: [] });

  it('marks what waits behind the running turn, and nothing else', () => {
    expect([...queuedTurns(thread('b', items) as any)]).toEqual(['c', 'd']);
    const posts = build('b').filter((e) => e.type === 'post');
    expect(posts.map((p) => (p.type === 'post' ? [p.voice.text, !!p.voice.queued] : []))).toEqual([
      ['first', false],
      ['done', false],
      ['second', false],
      ['on it', false],
      ['and also this', true],
      ['and that', true],
    ]);
  });
  it('puts them under the working line', () => {
    const types = build('b').map((e) => (e.type === 'post' && e.voice.queued ? 'queued' : e.type));
    expect(types.slice(-3)).toEqual(['live', 'queued', 'queued']);
  });
  it('marks nothing when no turn runs or the desktop does not say which', () => {
    expect(queuedTurns(thread(null, items) as any).size).toBe(0);
    expect(queuedTurns(thread(undefined, items) as any).size).toBe(0);
    expect(build(null).some((e) => e.type === 'post' && e.voice.queued)).toBe(false);
  });
  it('does not take the running turn itself, just begun, for a waiting one', () => {
    expect(queuedTurns(thread('c', items.slice(0, 5)) as any).size).toBe(0);
  });
});

describe('member thread', () => {
  it('lays out the assignment, replies and the seats work with a continuation divider', () => {
    const { head, lines } = buildMemberThread({ ...input(), name: 'implementer' });
    expect(head.name).toBe('implementer');
    expect(lines[0]!.type).toBe('parent');
    expect(lines.some((l) => l.type === 'work')).toBe(true);
    expect(lines.some((l) => l.type === 'divider')).toBe(true);
    const reports = lines.filter((l) => l.type === 'post' && l.report);
    expect(reports.length).toBeGreaterThan(0);
  });
});

describe('status and lists', () => {
  it('reads members needing the person as active', () => {
    expect(activeMembers(channel.members).map((m: any) => m.name)).toEqual([
      'reviewer',
      'implementer',
    ]);
    expect(memberState(undefined).label).toBe('done');
  });

  it('buckets sidebar threads by what they need and lists pinned first', () => {
    const projects = fixture('sidebar').projects ?? fixture('sidebar');
    const threads = projects.flatMap((p: any) => p.threads);
    const buckets = bucketize(threads);
    expect(buckets.map((b) => b.name)).toEqual(['Needs you', 'Working', 'Team working', 'Done']);
    const pinned = structuredClone(projects);
    pinned[0].threads[1].pinned = true;
    const sections = listSections(pinned);
    expect(sections[0]!.kind).toBe('pinned');
    expect(listSections(projects, 'scheduler')[0]!.threads).toHaveLength(1);
    expect(listSections(projects, 'zzz')).toHaveLength(0);
  });
});

describe('turn footers with overlapping turns', () => {
  const item = (seq: number, turn: string, kind: string, at: number, text = '') =>
    ({
      seq,
      turn,
      kind,
      at,
      text,
      data: null,
      lane: 0,
      member: null,
      failed: false,
      role: null,
      agent: 'claude',
      provider: 'anthropic',
      model: 'opus',
    }) as any;
  it('puts each footer under its own turn even when the next turn started first', () => {
    const base = channel.thread;
    const items = [
      item(1, 'A', 'user_message', 1000, 'first'),
      item(2, 'B', 'user_message', 2000, 'second'),
      item(3, 'A', 'agent_message', 3000, 'answer to first'),
      item(4, 'B', 'agent_message', 5000, 'answer to second'),
    ];
    const entries = buildTimeline({
      thread: {
        ...base,
        items,
        files: [],
        seats: [],
        thread: { ...base.thread, status: 'idle' },
      },
      said: [],
      members: [],
    });
    const shape = entries.map((e) => (e.type === 'post' ? e.voice.text : e.type));
    expect(shape).toEqual([
      'first',
      'answer to first',
      'foot',
      'second',
      'answer to second',
      'foot',
    ]);
    const foots = entries.filter((e) => e.type === 'foot');
    expect(foots.map((f) => (f.type === 'foot' ? f.ms : 0))).toEqual([2000, 3000]);
  });
});

describe('a turn that failed before anything could answer', () => {
  it('says why in the open, apart from the routing notes', () => {
    const base = structuredClone(input());
    const like = base.thread.items[0]!;
    const note = (seq: number, text: string, status: string | null) => ({
      ...like,
      seq,
      turn: 'failed-turn',
      lane: null,
      role: null,
      kind: 'note',
      status,
      text,
      data: null,
      failed: false,
      member: null,
    });
    const why = 'the sandbox VM sbx-host does not exist; `orochi sandbox up` creates it';
    base.thread.items = [
      { ...note(1, 'draw something', null), kind: 'user_message' },
      note(2, 'classified as creative / normal', null),
      note(3, why, 'failed'),
    ];
    const entries = buildTimeline({ ...base, said: [], members: [] });
    expect(entries.filter((e) => e.type === 'trouble')).toEqual([
      { type: 'trouble', key: 'x3', text: why },
    ]);
    const folded = entries.flatMap((e) => (e.type === 'aside' ? e.notes.map((n) => n.text) : []));
    expect(folded).toEqual(['classified as creative / normal']);
  });
});

describe('a link to a place in the app', () => {
  it('names a conversation or a project, and nothing else', () => {
    expect(appLink('orochi://thread/9fa60c37-33d3-443e-b790-16a528ab4a5e')).toEqual({
      kind: 'thread',
      id: '9fa60c37-33d3-443e-b790-16a528ab4a5e',
    });
    expect(appLink('orochi://project/p_1')).toEqual({ kind: 'project', id: 'p_1' });
    expect(appLink('orochi://settings/x')).toBeNull();
    expect(appLink('orochi://thread/a/../b')).toBeNull();
    expect(appLink('https://example.com/thread/1')).toBeNull();
  });

  it('is on the card of work Brain handed over as soon as the conversation exists', () => {
    const base = structuredClone(input());
    const like = base.thread.items[0]!;
    base.thread.items = [
      {
        ...like,
        seq: 1,
        kind: 'brain_action',
        status: 'running',
        text: '',
        lane: null,
        member: null,
        failed: false,
        data: { title: 'Assign work', detail: 'app', thread: 'th-1', project: 'pr-1' },
      },
    ];
    const card = buildTimeline({ ...base, said: [], members: [] }).find(
      (e) => e.type === 'project',
    );
    expect(card).toMatchObject({ thread: 'th-1', project: 'pr-1' });
  });
});

describe('what the lead says to a member as it works', () => {
  const base = channel.thread.items
    .filter((i: ItemRow) => i.kind === 'agent_message' && !i.member && !((i.lane ?? 0) > 0))
    .at(-1)!;
  const seq = Math.max(...channel.thread.items.map((i: ItemRow) => i.seq));
  const said = (n: number, text: string) => ({
    ...base,
    seq: seq + n,
    at: base.at + n * 1000,
    text,
  });
  const thread = {
    ...channel.thread,
    running_turn: null,
    items: [
      ...channel.thread.items,
      said(1, 'Counting next.\n\n@implementer Fair point.\n\nThen the README.'),
      said(2, 'Plain progress'),
      said(3, '@reviewer last words'),
    ],
  };
  const data = { ...input(), thread };
  const texts = (rows: { type: string }[]) =>
    rows.map((r) => ('voice' in r ? (r as { voice: { text: string } }).voice.text : ''));

  it("is a reply in that member's thread, counted on its bar", () => {
    const entries = buildTimeline(data);
    expect(texts(entries).join()).not.toContain('Fair point');
    expect(texts(entries)).toContain('Counting next.\n\nThen the README.');
    expect(texts(entries)).toContain('Plain progress');
    const bar = entries.find((e) => e.type === 'bar' && e.bar.name === 'implementer');
    expect(bar?.type === 'bar' && bar.bar.replies).toBe(4);
    const own = buildMemberThread({ ...data, name: 'implementer' }).lines;
    expect(texts(own)).toContain('@implementer Fair point.');
    expect(new Set(own.map((l) => l.key)).size).toBe(own.length);
  });

  it('stays in the channel too when it is how a finished turn ends', () => {
    expect(texts(buildTimeline(data))).toContain('@reviewer last words');
    const running = { ...data, thread: { ...thread, running_turn: base.turn } };
    expect(texts(buildTimeline(running))).not.toContain('@reviewer last words');
  });
});

it('separates replies to two different messages by the same user', () => {
  const data = structuredClone(input());
  const first = data.thread.items.find((i: ItemRow) => i.kind === 'user_message')!;
  const root = 'i:' + first.seq;
  data.thread.items.push(
    { ...first, seq: 99871, text: 'reply A', reply_root: root },
    { ...first, seq: 99872, text: 'reply B', reply_root: 'i:99870' },
  );
  const posts = buildTimeline(data).filter((e) => e.type === 'post');
  expect(posts.some((e) => e.voice.text === 'reply A')).toBe(false);
  expect(posts.find((e) => e.voice.root === root)?.voice.replyCount).toBe(1);
  const lines = messageLines(data, root);
  expect(lines.map((l) => 'voice' in l && l.voice.text)).toEqual([first.text, 'reply A']);
});
