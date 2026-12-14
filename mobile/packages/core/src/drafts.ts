/**
 * Unsent text per composer, as it is kept across launches: the newest `DRAFTS_MAX` of them, each
 * within `DRAFT_MAX_CHARS`. A key is `<desktop>/<conversation>` or
 * `<desktop>/<conversation>/<member>`, so a desktop's drafts can go with it.
 */
export interface Draft {
  key: string;
  text: string;
  at: number;
}

export const DRAFTS_MAX = 50;
export const DRAFT_MAX_CHARS = 20_000;
const VERSION = 1;

export const draftKey = (
  machine: string | null | undefined,
  thread: string,
  member?: string | null,
): string | undefined =>
  machine ? [machine, thread, ...(member ? [member.toLowerCase()] : [])].join('/') : undefined;

/** The drafts with `key` set to `text` (empty: forgotten), newest first, the oldest dropped. */
export function putDraft(
  drafts: readonly Draft[],
  key: string,
  text: string,
  now: number,
): Draft[] {
  const rest = drafts.filter((d) => d.key !== key);
  if (!text) return rest;
  return [{ key, text: text.slice(0, DRAFT_MAX_CHARS), at: now }, ...rest].slice(0, DRAFTS_MAX);
}

/** Without what was being written to one desktop. */
export const dropDraftsOf = (drafts: readonly Draft[], machine: string): Draft[] =>
  drafts.filter((d) => !d.key.startsWith(`${machine}/`));

export const packDrafts = (drafts: readonly Draft[]): string =>
  JSON.stringify({ v: VERSION, drafts: drafts.slice(0, DRAFTS_MAX) });

/** A stored record, or nothing for one that is missing, damaged or from another version. */
export function unpackDrafts(raw: string | null | undefined): Draft[] {
  if (!raw) return [];
  try {
    const value = JSON.parse(raw);
    if (value?.v !== VERSION || !Array.isArray(value.drafts)) return [];
    return value.drafts
      .filter(
        (d: Draft) =>
          d && typeof d.key === 'string' && typeof d.text === 'string' && typeof d.at === 'number',
      )
      .slice(0, DRAFTS_MAX);
  } catch {
    return [];
  }
}
