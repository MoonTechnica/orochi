/**
 * The board of a conversation as a phone draws it (`docs/board-design.md`): the window's four
 * lanes in the window's order, side by side and swiped across. It opens on what is under way,
 * else on what is stuck, since a phone is looked at to learn that.
 */
import type { Board, Member, ThreadBoard, Ticket } from '@orochi/protocol';

type T = (key: string) => string;

export const LANES = [
  ['todo', 'To do'],
  ['doing', 'Doing'],
  ['blocked', 'Blocked'],
  ['done', 'Done'],
] as const;
export type LaneStatus = (typeof LANES)[number][0];

/** Finished tickets shown before the rest are asked for, as in the window. */
export const DONE_SHOWN = 4;

export interface Lane {
  status: LaneStatus;
  label: string;
  tickets: Ticket[];
}

const laneOf = (x: Ticket): LaneStatus =>
  LANES.some(([status]) => status === x.status) ? (x.status as LaneStatus) : 'todo';

/** Every lane, empty ones too, each ticket in the order the desktop gave it. */
export function boardLanes(board: Board | null | undefined): Lane[] {
  const tickets = board?.tickets ?? [];
  return LANES.map(([status, label]) => ({
    status,
    label,
    tickets: tickets.filter((x) => laneOf(x) === status),
  }));
}

/** The lane a board opens on: the first of doing, blocked, to do and done that holds anything. */
export function openingLane(
  lanes: readonly { status: LaneStatus; tickets: readonly unknown[] }[],
): number {
  for (const status of ['doing', 'blocked', 'todo', 'done'] as const) {
    const at = lanes.findIndex((lane) => lane.status === status && lane.tickets.length > 0);
    if (at >= 0) return at;
  }
  return 0;
}

export function boardProgress(board: Board | null | undefined) {
  const tickets = board?.tickets ?? [];
  const done = tickets.filter((x) => laneOf(x) === 'done').length;
  return { done, total: tickets.length, share: tickets.length ? done / tickets.length : 0 };
}

/** A task of the person's own: the only kind they move, edit or delete. */
export const isOwnTask = (x: Ticket) => x.by === 'you' && x.task !== undefined;

/** Whether asking the team for it still says something. */
export const canAsk = (x: Ticket) => isOwnTask(x) && (x.status === 'todo' || !x.asked);

/** Who holds a ticket, as the person calls them. */
export function ticketHolder(x: Ticket): string | null {
  if (x.owner) return x.owner;
  return x.by === 'you' || x.by === 'part' || x.id.startsWith('w:') || x.queued ? null : 'lead';
}

export function ticketOwner(x: Ticket, members: readonly Member[] | undefined, t: T): string {
  if (!x.owner) return t(ticketHolder(x) ? 'lead' : 'Unassigned');
  const member = members?.find((m) => m.name.toLowerCase() === x.owner?.toLowerCase());
  const label = member?.display_name ?? x.assignee?.display_name;
  return label ? `${label} · ${x.owner}` : x.owner;
}

export interface TicketMark {
  text: string;
  /** `ask` waits on the person, `warn` is where the ticket fell behind. */
  tone: 'ask' | 'warn' | 'quiet';
}

/** The short labels under a ticket's title, in the window's words and order. */
export function ticketMarks(x: Ticket, t: T): TicketMark[] {
  const marks: TicketMark[] = [];
  if (x.task !== undefined) marks.push({ text: `#${x.task}`, tone: 'quiet' });
  if (x.progress) marks.push({ text: `${x.progress[0]}/${x.progress[1]}`, tone: 'quiet' });
  if (x.needs === 'asking' || x.needs === 'mention')
    marks.push({ text: t('waiting for you'), tone: 'ask' });
  if (x.by === 'you' && !x.asked && x.status === 'todo')
    marks.push({ text: t('not asked yet'), tone: 'quiet' });
  if (x.by === 'request') marks.push({ text: t('request'), tone: 'quiet' });
  if (x.behind)
    marks.push({
      text: t(x.behind === 'ended' ? 'owner finished, not updated' : 'nobody is on it'),
      tone: 'warn',
    });
  return marks;
}

/** The message a task is handed over with: the person's own, in their language. */
export const askWords = (x: Pick<Ticket, 'task' | 'title'>, t: T) =>
  t('Please take task #{n} on the board: {title}')
    .replace('{n}', String(x.task))
    .replace('{title}', x.title);

/** Whether any ticket came, went or changed lane between two readings: what is worth a motion. */
export function boardMoved(before: Board | null | undefined, after: Board | null | undefined) {
  const places = (b: Board | null | undefined) =>
    new Map((b?.tickets ?? []).map((x) => [x.id, laneOf(x)]));
  const was = places(before);
  const is = places(after);
  if (was.size !== is.size) return true;
  for (const [id, lane] of is) if (was.get(id) !== lane) return true;
  return false;
}

/** A ticket on a board of many conversations: where it is from, beside what it is. */
export interface PlacedTicket {
  /** The same for the same ticket at every reading, across conversations and computers. */
  key: string;
  ticket: Ticket;
  thread: string;
  /** The conversation's name, and with `computer` the computer's before it. */
  where: string;
  /** The computer it is on, where the board is of several. */
  machine?: string;
}

export interface BoardSource {
  /** The computer's key and name, where the board is of several. */
  machine?: string;
  name?: string;
  boards: readonly ThreadBoard[];
}

const urgency = (x: Ticket) => (x.needs ? 0 : x.live ? 1 : x.behind ? 2 : 3);

/**
 * What is open in every conversation, by lane: no Done lane, since what is finished is counted
 * and not listed. In a lane, what waits on the person comes first, then what is being worked on,
 * then what moved last.
 */
export function acrossLanes(sources: readonly BoardSource[], untitled: string) {
  const placed: PlacedTicket[] = sources.flatMap((source) =>
    source.boards.flatMap((board) =>
      board.tickets.map((ticket) => ({
        key: `${source.machine ?? ''}:${board.thread}:${ticket.id}`,
        ticket,
        thread: board.thread,
        where: [source.name, board.title || untitled].filter(Boolean).join(' · '),
        machine: source.machine,
      })),
    ),
  );
  return LANES.filter(([status]) => status !== 'done').map(([status, label]) => ({
    status,
    label,
    tickets: placed
      .filter((x) => laneOf(x.ticket) === status)
      .sort(
        (a, b) => urgency(a.ticket) - urgency(b.ticket) || (b.ticket.at || 0) - (a.ticket.at || 0),
      ),
  }));
}

/** Done and all, over every conversation that still has something open. */
export function acrossProgress(sources: readonly BoardSource[]) {
  const boards = sources.flatMap((source) => source.boards);
  const done = boards.reduce((sum, board) => sum + board.done, 0);
  const total = boards.reduce((sum, board) => sum + board.total, 0);
  return { done, total, share: total ? done / total : 0, conversations: boards.length };
}
