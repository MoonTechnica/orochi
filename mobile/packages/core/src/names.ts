/**
 * What the person calls an agent. Orochi gives each one a short name when it joins; the key it is
 * known by (`server`, or `lead`) is its role and is always said beside the name, as in the window.
 */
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
