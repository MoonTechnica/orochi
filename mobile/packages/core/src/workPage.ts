import type { Team, WorkPage, WorkEntry, WorkSection } from '@orochi/protocol';

/** Older desktops ignore section and page, returning their complete team view. */
export function workPage(data: Team | WorkPage, section: WorkSection, requested: number): WorkPage {
  if ('rows' in data) return data;
  const limit = 10;
  const rows: WorkEntry[] =
    section === 'workspaces'
      ? data.workspaces.map((w) => ({ ...w, kind: 'workspace' as const, at: w.created_at ?? 0 }))
      : [
          ...(data.development?.routes ?? []).map((r, index) => ({
            ...r,
            kind: 'seat' as const,
            id: data.development!.turn + '-' + index,
            ordinal: data.development!.ordinal,
            at: 0,
          })),
          ...data.merges.map((m) => ({
            ...m,
            kind: 'trial' as const,
            at: m.created_at ?? 0,
            files: m.files.length,
            overlap: m.overlap.length,
            conflicts: m.conflicts.length,
          })),
        ];
  rows.sort(
    (a, b) =>
      Number(b.kind === 'workspace' && b.state === 'open') -
        Number(a.kind === 'workspace' && a.state === 'open') ||
      b.at - a.at ||
      a.id.localeCompare(b.id),
  );
  const page = Math.max(1, Math.min(requested, Math.ceil(rows.length / limit)));
  return { page, limit, total: rows.length, rows: rows.slice((page - 1) * limit, page * limit) };
}
