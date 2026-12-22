import type { LiveSeat, LiveTask, ProjectRow } from '@orochi/protocol';

export interface SeatNode {
  seat: LiveSeat;
  tasks: LiveTask[];
}
export interface ThreadNode {
  thread_id: string;
  title: string;
  project: string;
  seats: SeatNode[];
}

/** Live seats and the sub-agents under them, grouped by conversation (the activity tree). */
export function activityTree(
  seats: LiveSeat[],
  tasks: LiveTask[],
  projects: ProjectRow[],
): ThreadNode[] {
  const info = new Map<string, { title: string; project: string }>();
  for (const p of projects)
    for (const th of p.threads) info.set(th.id, { title: th.title, project: p.name });
  const nodes = new Map<string, ThreadNode>();
  for (const seat of seats) {
    let node = nodes.get(seat.thread_id);
    if (!node) {
      const meta = info.get(seat.thread_id);
      node = {
        thread_id: seat.thread_id,
        title: meta?.title || seat.title || seat.thread_id,
        project: meta?.project ?? seat.project_id,
        seats: [],
      };
      nodes.set(seat.thread_id, node);
    }
    node.seats.push({ seat, tasks: tasks.filter((t) => t.seat_id === seat.seat_id) });
  }
  for (const n of nodes.values()) n.seats.sort((a, b) => a.seat.ordinal - b.seat.ordinal);
  return [...nodes.values()].sort(
    (a, b) =>
      Number(b.seats.some((s) => s.seat.state === 'asking')) -
      Number(a.seats.some((s) => s.seat.state === 'asking')),
  );
}

export const taskTitle = (title: string | null) => (title ?? '').replace(/^Task:\s*/, '');

/** Show a read-only report as done, never as an independently verified change. */
export function developmentRow(
  route: import('@orochi/protocol').DevelopmentRoute,
  t: (s: string) => string,
  who: string = route.role,
) {
  const parts = (values: (string | null)[]) => values.filter(Boolean).join(' · ');
  const result = () => {
    if (route.prior) return parts([t('Handed over'), route.error_kind]);
    if (route.workspace === 'patch') return t('Saved patch');
    if (route.workspace === 'merged' || route.workspace === 'applied') return t('Merged changes');
    if (route.workspace === 'open' && route.state === 'done') return t('Workspace open');
    if (route.outcome === 'failure') return parts([t('failed'), route.error_kind]);
    if (route.outcome === 'success') return t('verified');
    if (route.state === 'cancelled') return t('stopped');
    if (route.state === 'checking') return t('Checking work');
    if (route.outcome === 'partial_success' && !route.read_only) return t('Checks unavailable');
    return t(route.state);
  };
  return {
    label: parts([
      who,
      route.lead ? t('Lead seat') : route.read_only ? t('Read only') : null,
      result(),
    ]),
    detail: parts([
      route.manager ?? null,
      route.org_role ?? null,
      route.agent,
      route.model,
      route.reasoning,
    ]),
    proof: parts([
      `${t('Sent messages')} ${route.messages}`,
      route.checks ? `${t('Checks passed')} ${route.passed}/${route.checks}` : null,
    ]),
  };
}

export function developmentSummary(
  routes: import('@orochi/protocol').DevelopmentRoute[],
  t: (s: string) => string,
) {
  const seats = routes.filter((r) => !r.prior);
  const writers = seats.filter((r) => r.background && !r.read_only);
  const merged = writers.filter((r) => r.workspace === 'merged' || r.workspace === 'applied');
  return [
    `${t('Team seats')} ${seats.length}`,
    ...(writers.length ? [`${t('Merged changes')} ${merged.length}/${writers.length}`] : []),
  ].join(' · ');
}
