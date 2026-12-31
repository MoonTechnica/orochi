export interface Colors {
  bg: string;
  card: string;
  raised: string;
  text: string;
  sub: string;
  line: string;
  /** The main action, and what waits for you: white on black in dark, black on paper in light. */
  primary: string;
  onPrimary: string;
  /** What waits for you: the same inversion, with a thick border and a pulsing halo. */
  attention: string;
  /** What is alive (a working head, a working ring). */
  live: string;
  /** Error, failure and destructive actions (delete, remove, stop): the only red with meaning. */
  danger: string;
  /** The red as text and icons on the surfaces (danger itself is a fill; red text on black needs lifting). */
  dangerInk: string;
  onDanger: string;
  /** The icon's eye red for a few pixels of brand, never a fill or text. Unused on purpose: a red spot on a screen reads as an error (the logo image keeps its red eyes). */
  brandAccent: string;
  muted: string;
  mine: string;
  code: string;
  mark: string;
  connectionOnline: string;
  connectionPending: string;
}

/**
 * The app's own palette, taken from its icon: a black tile, a white eight-headed serpent and red
 * eyes (the eye pixels of `assets/icon/source/source.png` are about #d81000). Black, white and
 * greys carry everything, **inverted** for the main action and for what waits for you (white fill
 * on black, black fill on paper). Red means exactly one thing: error, failure or a destructive
 * action (`danger`, `dangerInk`), plus `brandAccent`, a few pixels of the same red as the icon's
 * eyes. Not the desktop window's amber (desktop/src/app.css) on purpose.
 */
export const palette: { light: Colors; dark: Colors } = {
  light: {
    bg: '#f4f4f2',
    card: '#fbfbfa',
    raised: '#e9e9e6',
    text: '#121212',
    sub: '#555557',
    line: '#cfcfca',
    primary: '#121212',
    onPrimary: '#ffffff',
    attention: '#121212',
    live: '#121212',
    danger: '#e0160e',
    dangerInk: '#b81209',
    onDanger: '#ffffff',
    brandAccent: '#e0160e',
    muted: '#8a8a8c',
    mine: '#e1e1dd',
    code: '#e9e9e6',
    mark: '#d9d9d4',
    connectionOnline: '#1f623e',
    connectionPending: '#755018',
  },
  dark: {
    bg: '#121212',
    card: '#1a1a1b',
    raised: '#222223',
    text: '#f5f5f5',
    sub: '#9b9b9d',
    line: '#2f2f31',
    primary: '#f5f5f5',
    onPrimary: '#121212',
    attention: '#f5f5f5',
    live: '#f5f5f5',
    danger: '#e0160e',
    dangerInk: '#ff6b61',
    onDanger: '#ffffff',
    brandAccent: '#e0160e',
    muted: '#5f5f62',
    mine: '#262627',
    code: '#222223',
    mark: '#2e2e30',
    connectionOnline: '#79d7a6',
    connectionPending: '#f4c778',
  },
};

/** Code: what a token is drawn in, and the tints of a diff's lines. */
export interface CodeColors {
  comment: string;
  string: string;
  number: string;
  keyword: string;
  type: string;
  function: string;
  property: string;
  punct: string;
  /** An added and a removed line: a tint under the code, and the ink of its `+`/`-` and number. */
  addBg: string;
  addInk: string;
  delBg: string;
  delInk: string;
  hunkBg: string;
  hunkInk: string;
}

/**
 * The one place besides errors where the chrome has colour, and only inside code: a reader of
 * code expects strings, keywords and a diff's two sides to differ at a glance. The hues are low
 * in saturation so a code block stays part of a black-and-white page; a removed line is the
 * diff's red by convention, never `danger`, and carries a `-` so colour is not the only sign.
 * Every ink is AA (4.5:1) on every surface and tint it is drawn on (`theme.test.ts`).
 */
export const codePalette: { light: CodeColors; dark: CodeColors } = {
  light: {
    comment: '#525c55',
    string: '#17633a',
    number: '#8a4200',
    keyword: '#7a2a9c',
    type: '#075f6b',
    function: '#1d4aa8',
    property: '#6b4a00',
    punct: '#555557',
    addBg: '#dcefdf',
    addInk: '#17633a',
    delBg: '#f9dfdc',
    delInk: '#a3170f',
    hunkBg: '#e3e6ee',
    hunkInk: '#3b4a7a',
  },
  dark: {
    comment: '#8f9a92',
    string: '#8fd19e',
    number: '#e8b26a',
    keyword: '#cba6f7',
    type: '#6fd0d8',
    function: '#8ab4f8',
    property: '#e2c58a',
    punct: '#9b9b9d',
    addBg: '#15301f',
    addInk: '#8fd19e',
    delBg: '#3b1917',
    delInk: '#ff8f86',
    hunkBg: '#1f2533',
    hunkInk: '#a9b8e8',
  },
};

/** What dims the screen behind a sheet, a menu or a drawer, in both modes. */
export const scrim = '#0006';
export const shadow = '#000';
/** A web page before it has drawn anything of its own. */
export const paper = '#fff';
/** The media viewer and a video's poster are a dark room whatever the mode. */
export const stage = {
  bg: '#000',
  tile: '#111',
  ink: '#fff',
  soft: '#ddd',
  sub: '#bbb',
  bar: '#000a',
  note: '#000c',
};

export type Tone = 'live' | 'ask' | 'ok' | 'warn' | 'danger' | 'muted';

/** A status tone as a fill or mark. Only a failure is red. */
export const toneFill = (c: Colors, tone: Tone) =>
  ({
    live: c.live,
    ok: c.live,
    ask: c.attention,
    warn: c.attention,
    danger: c.danger,
    muted: c.muted,
  })[tone];

/** The same as text. */
export const toneInk = (c: Colors, tone: Tone) =>
  ({
    live: c.text,
    ok: c.text,
    ask: c.text,
    warn: c.text,
    danger: c.dangerInk,
    muted: c.sub,
  })[tone];

/** Tight corners: a card is barely rounded, a button a rounded rectangle. */
export const radius = { chip: 6, tile: 12, card: 12, pill: 10 };
export const space = { xs: 4, sm: 8, md: 12, lg: 16, xl: 24, gutter: 18 };
export const type = { caption: 12, body: 15, title: 17, headline: 24, display: 34 };

/** Headings are heavy and set close. */
export const tight = { fontWeight: '800' as const, letterSpacing: -0.6 };

export const hit = { minHeight: 44, minWidth: 44 };
/** Extends a mark of `size` to a 44 pt target without moving anything around it. */
export const slopFor = (size: number) => Math.max(0, Math.ceil((44 - size) / 2));
/** How far the system's text size may scale ours: dense rows stay rows, reading text grows more. */
export const scaleCap = { dense: 1.3, body: 1.6 };
export const mono = 'Menlo';

/** A surface that floats over what scrolls beneath it: the same colour, seen through. */
export function sheer(color: string, alpha = 0.72): string {
  const hex = color.replace('#', '');
  const full = hex.length === 3 ? hex.replace(/./g, '$&$&') : hex;
  if (full.length !== 6) return color;
  return `#${full}${Math.round(alpha * 255)
    .toString(16)
    .padStart(2, '0')}`;
}
