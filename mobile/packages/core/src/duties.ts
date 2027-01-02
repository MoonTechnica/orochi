/**
 * A turn's lead seat is named for that turn's work (`design`, `implement`, `fixer`…). The lead is
 * one person and keeps one name, as in the desktop's window; the work is said beside it.
 */
import type { Member, Thread } from '@orochi/protocol';

const DUTIES: Record<string, string> = {
  design: 'designing',
  architect: 'designing',
  implement: 'implementing',
  implementer: 'implementing',
  review: 'reviewing',
  reviewer: 'reviewing',
  fixer: 'fixing',
  refactorer: 'refactoring',
  editor: 'editing',
  tester: 'testing',
  facilitator: 'discussing',
  researcher: 'researching',
};

export function dutyOf(role: string | null | undefined): string | null {
  const key = (role ?? '').toLowerCase();
  return !key || key === 'lead' ? null : (DUTIES[key] ?? role!);
}

export interface Aside {
  to: { whom: string[]; text: string }[];
  rest: string;
}

/**
 * What the lead said to members as it worked, by `seq`: a paragraph beginning with `@name` is a
 * reply in that member's thread (`to`), and what is left of the message is the channel's
 * (`rest`). A turn that has ended on nothing but such a reply keeps it in the channel as well, so
 * its last words are never out of sight. As the desktop's `asidesOf`.
 */
export function asidesOf(
  thread: Pick<Thread, 'thread' | 'running_turn' | 'seats' | 'items'>,
  members: Pick<Member, 'name' | 'display_name'>[],
): Map<number, Aside> {
  const lowered = (s: string) => s.toLowerCase();
  const names = new Map<string, string>();
  for (const s of thread.seats) if (s.member) names.set(lowered(s.member), lowered(s.member));
  for (const m of members)
    for (const n of [m.name, m.display_name]) if (n) names.set(lowered(n), lowered(m.name));
  const running =
    thread.running_turn === undefined
      ? thread.thread.status === 'working'
        ? thread.items.at(-1)?.turn
        : null
      : thread.running_turn;
  const asides = new Map<number, Aside>();
  const last = new Map<string, { seq: number; text: string }>();
  for (const i of thread.items) {
    if (i.kind !== 'agent_message' || i.member || (i.lane ?? 0) > 0 || i.failed || !i.text?.trim())
      continue;
    last.set(i.turn, i);
    const to: Aside['to'] = [];
    const rest: string[] = [];
    let fenced = false;
    for (const part of i.text.split(/\n[ \t]*\n/)) {
      const opening = fenced ? '' : (part.match(/^\s*(?:@[^\s@,:、：]+[\s,:、：]*)+/)?.[0] ?? '');
      const whom = [...opening.matchAll(/@([^\s@,:、：]+)/g)]
        .map((x) => names.get(lowered(x[1]!)))
        .filter((n): n is string => !!n);
      if ((part.match(/^\s*```/gm) ?? []).length % 2) fenced = !fenced;
      if (whom.length) to.push({ whom, text: part.trim() });
      else rest.push(part);
    }
    if (to.length) asides.set(i.seq, { to, rest: withoutStatus(rest.join('\n\n')).trim() });
  }
  for (const [turn, item] of last) {
    const aside = asides.get(item.seq);
    if (aside && !aside.rest && turn !== running) aside.rest = item.text;
  }
  return asides;
}

/**
 * The last words of each finished helper, by `seq`: its report, read in the channel in its own
 * name. One the person spoke to directly has answered already; a look at running work ends with
 * a verdict for the lead.
 */
export function reportsOf(thread: Pick<Thread, 'seats' | 'items'>): Set<number> {
  const seats = new Set(
    thread.seats
      .filter(
        (s) =>
          s.background && s.member && s.state === 'done' && !(s.origin ?? '').startsWith('user-'),
      )
      .map((s) => s.seat_id),
  );
  const last = new Map<string, { seq: number; text: string }>();
  for (const i of thread.items)
    if (
      i.kind === 'agent_message' &&
      i.member &&
      !i.failed &&
      i.text?.trim() &&
      i.seat_id &&
      seats.has(i.seat_id)
    )
      last.set(i.seat_id, i);
  return new Set([...last.values()].filter((i) => !/^\W*CHECK:/m.test(i.text)).map((i) => i.seq));
}

/** A reply without its closing `STATUS: done`, which is for Orochi and not for the person. */
/** What a member wrote down for its role at the end of a reply is Orochi's to keep, not said. */
function withoutLearning(words: string): string {
  const said = words.replace(/<(lesson|skill|followed|team|need)\b[^>]*>[\s\S]*?(<\/\1>|$)/g, '');
  return said === words ? words : said.trimEnd();
}
/** Orochi Brain answers a team that asked it as JSON, which is for Orochi: the person reads */
/** what it said, and what it wants to ask them, as words. */
function answered(words: string): string {
  const whole = words.trim().replace(/^```(?:json)?\s*([\s\S]*?)\s*```$/, '$1');
  if (!whole.startsWith('{') || !whole.endsWith('}')) return words;
  let answer: { action?: unknown; say?: unknown; ask?: unknown } | null;
  try {
    answer = JSON.parse(whole);
  } catch {
    return words;
  }
  if (!answer || !['continue', 'ask', 'wait', 'done'].includes(answer.action as string))
    return words;
  const said = [answer.say, answer.ask]
    .filter((part) => typeof part === 'string' && part.trim() !== '')
    .map((part) => (part as string).trim());
  return said.length ? said.join('\n\n') : words;
}
export function withoutStatus(words: string): string {
  return withoutLearning(answered(words)).replace(
    /(^|\n)\s*[`*_]*STATUS:[`*_]*\s*(done|completed?|finished|blocked|wait(ing)?\b[^\n]*)[`*_.]*\s*$/i,
    '',
  );
}

/** A report short enough for the channel, cut between paragraphs; the whole is in the thread. */
export function brief(words: string, limit = 700): string {
  const whole = words.trim();
  if (whole.length <= limit) return whole;
  const cut = whole.lastIndexOf('\n\n', limit);
  const kept = whole.slice(0, cut > limit / 3 ? cut : limit).trimEnd();
  const open = (kept.match(/^```/gm) ?? []).length % 2;
  return `${kept}${open ? '\n```' : ''}\n\n…`;
}
