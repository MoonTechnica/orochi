/**
 * What the person calls an agent. Orochi gives each one a short name when it joins; the key it is
 * known by (`server`, or `lead`) is its role and is always said beside the name, as in the window.
 */
import type { ThreadRow } from '@orochi/protocol';
import { dutyOf } from './duties';

const lowered = (v: unknown) => String(v ?? '').toLowerCase();

type T = (key: string) => string;
type Names = Record<string, string> | null | undefined;

export const givenName = (names: Names, key: string | null | undefined): string | null =>
  names?.[lowered(key)] || null;

/** The role in words: the key, and the role it was hired in where that says something else. */
export function roleLabel(key: string, org: string | null | undefined, t: T): string {
  return org && lowered(org) !== lowered(key) ? `${t(key)} (${t(org)})` : t(key);
}

export function labelOf(names: Names, key: string, t: T, org?: string | null): string {
  return [givenName(names, key), roleLabel(key, org, t)].filter(Boolean).join(' · ');
}

/**
 * The same from a row that knows only a seat's role, outside the conversation itself: a turn's
 * lead seat is named for its work, and is the lead doing it.
 */
export function seatLabel(
  row: Pick<ThreadRow, 'names' | 'agents'> | null | undefined,
  role: string,
  t: T,
  lead?: boolean,
): string {
  const rows = (row?.agents ?? []).filter((a) => lowered(a.role) === lowered(role));
  const leads = lead ?? (lowered(role) === 'lead' || rows.some((a) => a.lead && !a.beside));
  if (!leads) return labelOf(row?.names, role, t, rows.find((a) => a.org_role)?.org_role);
  const duty = dutyOf(role);
  return [labelOf(row?.names, 'lead', t), duty && t(duty)].filter(Boolean).join(' · ');
}
