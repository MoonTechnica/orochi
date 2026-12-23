/**
 * A turn's lead seat is named for that turn's work (`design`, `implement`, `fixer`…). The lead is
 * one person and keeps one name, as in the desktop's window; the work is said beside it.
 */
import type { Thread } from '@orochi/protocol';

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
export function withoutStatus(words: string): string {
  return words.replace(
    /(^|\n)\s*[`*_]*STATUS:[`*_]*\s*(done|completed?|finished|blocked)[`*_.]*\s*$/i,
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
