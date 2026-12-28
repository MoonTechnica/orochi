import { expect, test } from 'vitest';
import type { Board, Ticket } from '@orochi/protocol';
import {
  askWords,
  acrossLanes,
  acrossProgress,
  boardLanes,
  openingLane,
  boardMoved,
  boardProgress,
  canAsk,
  isOwnTask,
  ticketMarks,
  ticketOwner,
  ticketHolder,
} from '../src/board';

const t = (key: string) => key;
const ticket = (id: string, status: string, more: Partial<Ticket> = {}): Ticket => ({
  id,
  title: id,
  status,
  by: 'lead',
  at: 0,
  live: false,
  asked: false,
  ...more,
});
const board = (tickets: Ticket[]): Board => ({
  tickets,
  next_step: '',
  decisions: [],
  open_questions: [],
});

test("a phone keeps the window's order of lanes and opens on what is under way, else on what is stuck", () => {
  const lanes = boardLanes(
    board([ticket('a', 'done'), ticket('b', 'todo'), ticket('c', 'doing'), ticket('d', 'blocked')]),
  );
  expect(lanes.map((lane) => [lane.status, lane.tickets.map((x) => x.id)])).toEqual([
    ['todo', ['b']],
    ['doing', ['c']],
    ['blocked', ['d']],
    ['done', ['a']],
  ]);
  expect(openingLane(lanes)).toBe(1);
  expect(openingLane(boardLanes(board([ticket('a', 'done'), ticket('d', 'blocked')])))).toBe(2);
  expect(openingLane(boardLanes(board([ticket('a', 'done')])))).toBe(3);
  expect(openingLane(boardLanes(board([])))).toBe(0);
});

test('a status the phone does not know is still shown, as to do', () => {
  const lanes = boardLanes(board([ticket('a', 'review')]));
  expect(lanes.find((lane) => lane.status === 'todo')?.tickets.map((x) => x.id)).toEqual(['a']);
  expect(boardLanes(undefined).every((lane) => lane.tickets.length === 0)).toBe(true);
});

test('progress is the finished tickets among all of them', () => {
  expect(boardProgress(board([ticket('a', 'done'), ticket('b', 'doing')]))).toEqual({
    done: 1,
    total: 2,
    share: 0.5,
  });
  expect(boardProgress(null).share).toBe(0);
});

test('only a task of the person’s own is theirs to move, and is asked for until it was', () => {
  const own = ticket('t', 'todo', { by: 'you', task: 3 });
  expect(isOwnTask(own)).toBe(true);
  expect(canAsk(own)).toBe(true);
  expect(canAsk({ ...own, status: 'doing', asked: true })).toBe(false);
  expect(isOwnTask(ticket('s', 'todo', { owner: 'api' }))).toBe(false);
});

test('a ticket says what the window says under its title', () => {
  const marks = (x: Ticket) => ticketMarks(x, t).map((m) => m.text);
  expect(marks(ticket('t', 'todo', { by: 'you', task: 3 }))).toEqual(['#3', 'not asked yet']);
  expect(marks(ticket('m', 'doing', { by: 'member', progress: [2, 5], needs: 'asking' }))).toEqual([
    '2/5',
    'waiting for you',
  ]);
  expect(marks(ticket('s', 'doing', { behind: 'ended' }))).toEqual(['owner finished, not updated']);
  expect(marks(ticket('s', 'doing', { behind: 'idle' }))).toEqual(['nobody is on it']);
  expect(marks(ticket('r', 'doing', { by: 'request' }))).toEqual(['request']);
});

test('a ticket’s owner is the name the person gave it beside its role', () => {
  const members = [{ name: 'api', display_name: 'Mika' }] as never;
  expect(ticketOwner(ticket('m', 'doing', { owner: 'api' }), members, t)).toBe('Mika · api');
  expect(ticketOwner(ticket('m', 'doing', { owner: 'ui' }), members, t)).toBe('ui');
  expect(ticketOwner(ticket('t', 'todo', { by: 'you' }), members, t)).toBe('Unassigned');
  expect(ticketOwner(ticket('s', 'todo'), members, t)).toBe('lead');
  expect(ticketOwner(ticket('w:1', 'todo'), members, t)).toBe('Unassigned');
  expect(ticketOwner(ticket('t1', 'doing', { by: 'you', owner: 'api' }), members, t)).toBe(
    'Mika · api',
  );
});

test('a task is handed over in the person’s own words', () => {
  expect(askWords({ task: 3, title: 'Fix the login' }, t)).toBe(
    'Please take task #3 on the board: Fix the login',
  );
});

test('only a ticket that came, went or changed lane is worth a motion', () => {
  const before = board([ticket('a', 'todo'), ticket('b', 'doing')]);
  expect(
    boardMoved(before, board([ticket('a', 'todo'), ticket('b', 'doing', { doing: 'x' })])),
  ).toBe(false);
  expect(boardMoved(before, board([ticket('a', 'doing'), ticket('b', 'doing')]))).toBe(true);
  expect(boardMoved(before, board([ticket('a', 'todo')]))).toBe(true);
  expect(boardMoved(null, before)).toBe(true);
});

test('a board of many conversations lists what is open under each conversation, what waits on the person first', () => {
  const of = (thread: string, title: string, tickets: ReturnType<typeof ticket>[]) => ({
    thread,
    title,
    project: 'repo',
    status: 'working',
    updated_at: 0,
    done: 2,
    total: 2 + tickets.length,
    tickets,
  });
  const sources = [
    {
      machine: 'a',
      name: 'Studio',
      boards: [of('t1', 'Fix login', [ticket('x', 'doing'), ticket('y', 'todo')])],
    },
    {
      machine: 'b',
      name: 'Air',
      boards: [of('t1', '', [{ ...ticket('x', 'doing'), needs: 'asking' }])],
    },
  ];
  const lanes = acrossLanes(sources, 'New conversation');
  expect(lanes.map((lane) => lane.status)).toEqual(['todo', 'doing', 'blocked']);
  const doing = lanes[1]!.tickets;
  expect(doing.map((x) => [x.key, x.where, x.machine])).toEqual([
    ['b:t1:x', 'Air · New conversation', 'b'],
    ['a:t1:x', 'Studio · Fix login', 'a'],
  ]);
  expect(acrossProgress(sources)).toMatchObject({ done: 4, total: 7, conversations: 2 });
});

test('the portrait follows the assignee and never the author of an unassigned task', () => {
  expect(ticketHolder(ticket('a', 'doing'))).toBe('lead');
  expect(ticketHolder(ticket('b', 'todo', { by: 'you' }))).toBeNull();
  expect(ticketHolder(ticket('c', 'todo', { queued: true }))).toBeNull();
  const assigned = ticket('d', 'doing', {
    by: 'you',
    owner: 'parser',
    assignee: {
      display_name: 'Mika',
      role: 'parser',
      agent: 'codex',
      provider: 'openai',
      model: null,
    },
  });
  expect(ticketHolder(assigned)).toBe('parser');
  expect(ticketOwner(assigned, undefined, t)).toBe('Mika · parser');
});
