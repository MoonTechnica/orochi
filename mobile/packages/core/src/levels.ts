/**
 * How far Orochi takes each request in a conversation (`types::Level`), in the shape of Codex's
 * own reasoning picker: the console's `/level`, the window's picker beside the composer. Its
 * names stay English in every language, as Codex's own picker keeps them (but for `Auto`), and out of the
 * dictionary, where "Light" is a theme.
 */
export const LEVELS = [
  {
    key: 'light',
    name: { en: 'Light', ja: 'Light' },
    describe: 'One agent, one pass: quick answers and small changes',
  },
  {
    key: 'standard',
    name: { en: 'Auto', ja: 'Auto' },
    describe: 'What the request calls for, to its end if large',
  },
  {
    key: 'thorough',
    name: { en: 'Thorough', ja: 'Thorough' },
    describe: 'Always plan, do and review, with a reviewer alongside',
  },
  {
    key: 'persistent',
    name: { en: 'Persistent', ja: 'Persistent' },
    describe: 'Keep the team working until everything asked is done',
  },
] as const;

export type Level = (typeof LEVELS)[number];

/** The level a thread is at; no choice is the default, standard. */
export const levelOf = (key?: string | null): Level =>
  LEVELS.find((level) => level.key === key) ?? LEVELS[1];
