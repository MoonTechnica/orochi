/** A failed read as a sentence a person can act on; the raw text stays available as `detail`. */
export interface Explained {
  /** An i18n key. */
  title: string;
  /** An i18n key, or null where there is nothing to try but again. */
  hint: string | null;
  /** What the desktop or the network said, shown small; null where the title already says it. */
  detail: string | null;
}

const UNREACHABLE =
  /network request failed|failed to fetch|load failed|networkerror|timed? ?out|abort|could not connect|connection refused|econnrefused|unreachable|offline/i;

export function explainError(error: unknown): Explained {
  const status = (error as { status?: number } | null)?.status;
  const raw = String((error as { message?: string } | null)?.message ?? error ?? '')
    .replace(/^Error:\s*/, '')
    .trim();
  if (status === 401) return { title: 'This phone needs pairing again.', hint: null, detail: null };
  if (!status && (UNREACHABLE.test(raw) || !raw))
    return {
      title: 'Can’t reach this desktop.',
      hint: 'Check that it is on and that this phone is on the same Tailscale network.',
      detail: null,
    };
  if (status === 404 || /unknown command|not allowed/i.test(raw))
    return {
      title: 'This desktop can’t do that yet.',
      hint: 'Updating Orochi on the desktop usually fixes it.',
      detail: raw || null,
    };
  return { title: 'Something went wrong.', hint: null, detail: raw.slice(0, 300) || null };
}
