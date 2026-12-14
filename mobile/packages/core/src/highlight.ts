import { parseDiff, type DiffLine } from './files';

export type TokenKind =
  | 'plain'
  | 'comment'
  | 'string'
  | 'number'
  | 'keyword'
  | 'type'
  | 'function'
  | 'property'
  | 'punct'
  | 'inserted'
  | 'deleted';

export interface Token {
  kind: TokenKind;
  text: string;
}

/** Past these the text is drawn plain: a phone must not stall on a generated file. */
export const HIGHLIGHT_MAX_LINES = 2000;
export const HIGHLIGHT_MAX_COLUMNS = 400;

interface Spec {
  line?: string[];
  block?: [string, string][];
  strings?: string[];
  /** Strings that run over lines (template literals, triple quotes). */
  multi?: [string, string][];
  keywords?: Set<string>;
  types?: Set<string>;
  insensitive?: boolean;
  /** `Capitalised` names are types. */
  capitals?: boolean;
  /** Names may hold a dash (CSS, shell options). */
  dash?: boolean;
  /** A string followed by a colon is a key (JSON). */
  stringKeys?: boolean;
  /** `name:` anywhere is a property (CSS). */
  colonKeys?: boolean;
  /** `key: value` or `key = value` at the start of a line (YAML, TOML). */
  lineKey?: ':' | '=';
  /** `$name` and `${name}` (shell). */
  dollar?: boolean;
  /** `@name` (decorators, at-rules). */
  at?: TokenKind;
  /** `#include` and the like at the start of a line. */
  directives?: boolean;
  /** `'a` is a lifetime, not an unclosed character (Rust). */
  lifetimes?: boolean;
  special?: 'markup' | 'markdown' | 'diff';
}

const words = (text: string) => new Set(text.split(' '));

const C_LIKE = {
  line: ['//'],
  block: [['/*', '*/']] as [string, string][],
  strings: ['"', "'"],
  capitals: true,
};

const SPECS: Record<string, Spec> = {
  js: {
    ...C_LIKE,
    multi: [['`', '`']],
    at: 'type',
    keywords: words(
      'break case catch class const continue debugger default delete do else export extends finally for function if import in instanceof new return super switch this throw try typeof var void while with yield let static async await of as from get set enum implements interface package private protected public type namespace declare readonly abstract keyof infer is satisfies true false null undefined',
    ),
    types: words(
      'string number boolean any unknown never object symbol bigint Array Promise Record Map Set Date Error RegExp JSON Math console',
    ),
  },
  json: { ...C_LIKE, capitals: false, stringKeys: true, keywords: words('true false null') },
  rust: {
    ...C_LIKE,
    strings: ['"', "'"],
    lifetimes: true,
    keywords: words(
      'as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while',
    ),
    types: words(
      'i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 bool char str String Vec Option Result Box Rc Arc Some None Ok Err',
    ),
  },
  python: {
    line: ['#'],
    strings: ['"', "'"],
    multi: [
      ['"""', '"""'],
      ["'''", "'''"],
    ],
    capitals: true,
    at: 'type',
    keywords: words(
      'False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case self',
    ),
    types: words(
      'int str float bool list dict set tuple bytes object print len range type Exception',
    ),
  },
  go: {
    ...C_LIKE,
    multi: [['`', '`']],
    keywords: words(
      'break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var true false nil iota',
    ),
    types: words(
      'string int int8 int16 int32 int64 uint uint8 uint16 uint32 uint64 uintptr float32 float64 bool byte rune error any',
    ),
  },
  java: {
    ...C_LIKE,
    at: 'type',
    keywords: words(
      'abstract assert boolean break byte case catch char class const continue default do double else enum extends final finally float for if implements import instanceof int interface long native new package private protected public return short static super switch synchronized this throw throws transient try void volatile while var record true false null',
    ),
  },
  kotlin: {
    ...C_LIKE,
    multi: [['"""', '"""']],
    at: 'type',
    keywords: words(
      'fun val var when object companion data sealed override open internal is in as by init constructor suspend inline typealias null true false class interface if else for while do return break continue try catch finally throw import package this super private public protected abstract enum',
    ),
  },
  swift: {
    ...C_LIKE,
    multi: [['"""', '"""']],
    at: 'type',
    keywords: words(
      'let var func struct class enum protocol extension import if else guard switch case default for in while repeat return break continue throw throws try catch do defer init deinit self Self nil true false static private public internal fileprivate open final override mutating lazy weak unowned async await actor some any where as is typealias associatedtype',
    ),
  },
  c: {
    ...C_LIKE,
    directives: true,
    keywords: words(
      'auto break case char const continue default do double else enum extern float for goto if inline int long register return short signed sizeof static struct switch typedef union unsigned void volatile while class namespace template typename public private protected virtual override new delete this try catch throw using nullptr true false bool constexpr noexcept operator friend explicit NULL',
    ),
    types: words(
      'size_t ssize_t uint8_t uint16_t uint32_t uint64_t int8_t int16_t int32_t int64_t std string vector',
    ),
  },
  csharp: {
    ...C_LIKE,
    directives: true,
    keywords: words(
      'abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event false finally float for foreach get if in int interface internal is lock long namespace new null object out override partial private protected public readonly ref return sealed set short static string struct switch this throw true try using var virtual void while',
    ),
  },
  shell: {
    line: ['#'],
    strings: ['"', "'"],
    dash: true,
    dollar: true,
    keywords: words(
      'if then else elif fi for in do done while until case esac function return exit local export readonly declare unset shift source alias set',
    ),
    types: words('echo cd printf read test eval exec trap'),
  },
  sql: {
    line: ['--'],
    block: [['/*', '*/']],
    strings: ["'", '"'],
    insensitive: true,
    keywords: words(
      'select from where and or not insert into values update set delete create table alter drop index view join inner left right outer full on as group by order having limit offset union all distinct null is in like between exists primary key foreign references default constraint unique begin commit rollback transaction if else case when then end with returning',
    ),
    types: words(
      'int integer text varchar char boolean bool timestamp date real numeric blob serial bigint',
    ),
  },
  toml: {
    line: ['#'],
    strings: ['"', "'"],
    multi: [
      ['"""', '"""'],
      ["'''", "'''"],
    ],
    lineKey: '=',
    dash: true,
    keywords: words('true false'),
  },
  yaml: {
    line: ['#'],
    strings: ['"', "'"],
    lineKey: ':',
    dash: true,
    keywords: words('true false null yes no'),
  },
  css: {
    block: [['/*', '*/']],
    line: ['//'],
    strings: ['"', "'"],
    dash: true,
    colonKeys: true,
    at: 'keyword',
    keywords: words('important'),
  },
  markup: { special: 'markup' },
  markdown: { special: 'markdown' },
  diff: { special: 'diff' },
};

const ALIASES: Record<string, string> = {
  js: 'js',
  jsx: 'js',
  mjs: 'js',
  cjs: 'js',
  javascript: 'js',
  ts: 'js',
  tsx: 'js',
  mts: 'js',
  cts: 'js',
  typescript: 'js',
  json: 'json',
  jsonc: 'json',
  json5: 'json',
  rs: 'rust',
  rust: 'rust',
  py: 'python',
  python: 'python',
  go: 'go',
  golang: 'go',
  java: 'java',
  kt: 'kotlin',
  kts: 'kotlin',
  kotlin: 'kotlin',
  swift: 'swift',
  c: 'c',
  h: 'c',
  cc: 'c',
  cpp: 'c',
  cxx: 'c',
  hpp: 'c',
  'c++': 'c',
  m: 'c',
  mm: 'c',
  cs: 'csharp',
  csharp: 'csharp',
  'c#': 'csharp',
  sh: 'shell',
  bash: 'shell',
  zsh: 'shell',
  shell: 'shell',
  console: 'shell',
  dockerfile: 'shell',
  makefile: 'shell',
  toml: 'toml',
  lock: 'toml',
  ini: 'toml',
  yaml: 'yaml',
  yml: 'yaml',
  html: 'markup',
  htm: 'markup',
  xml: 'markup',
  svg: 'markup',
  vue: 'markup',
  plist: 'markup',
  css: 'css',
  scss: 'css',
  less: 'css',
  sql: 'sql',
  md: 'markdown',
  markdown: 'markdown',
  mdx: 'markdown',
  diff: 'diff',
  patch: 'diff',
};

const LABELS: Record<string, string> = {
  js: 'JavaScript',
  jsx: 'JSX',
  mjs: 'JavaScript',
  cjs: 'JavaScript',
  javascript: 'JavaScript',
  ts: 'TypeScript',
  tsx: 'TSX',
  typescript: 'TypeScript',
  json: 'JSON',
  jsonc: 'JSON',
  rs: 'Rust',
  rust: 'Rust',
  py: 'Python',
  python: 'Python',
  go: 'Go',
  golang: 'Go',
  java: 'Java',
  kt: 'Kotlin',
  kotlin: 'Kotlin',
  swift: 'Swift',
  c: 'C',
  h: 'C',
  cpp: 'C++',
  'c++': 'C++',
  cs: 'C#',
  csharp: 'C#',
  'c#': 'C#',
  sh: 'Shell',
  bash: 'Bash',
  zsh: 'Zsh',
  shell: 'Shell',
  console: 'Shell',
  toml: 'TOML',
  yaml: 'YAML',
  yml: 'YAML',
  html: 'HTML',
  xml: 'XML',
  svg: 'SVG',
  css: 'CSS',
  scss: 'SCSS',
  sql: 'SQL',
  md: 'Markdown',
  markdown: 'Markdown',
  diff: 'Diff',
  patch: 'Diff',
};

/** The word a fence or a path names its language by: `ts`, `language-ts`, `src/a.ts`, `Dockerfile`. */
function hintWord(hint: string | null | undefined): string {
  let word = String(hint ?? '')
    .trim()
    .split(/\s+/)[0]!
    .toLowerCase();
  if (word.startsWith('language-')) word = word.slice(9);
  if (word.includes('/')) word = word.slice(word.lastIndexOf('/') + 1);
  if (ALIASES[word]) return word;
  const dot = word.lastIndexOf('.');
  return dot >= 0 ? word.slice(dot + 1) : word;
}

/** The lexer a fence word or a file path selects, or null where none is known. */
export function languageOf(hint: string | null | undefined): string | null {
  return ALIASES[hintWord(hint)] ?? null;
}

/** What a code block is labelled with: the language's name, or the fence's own word. */
export function languageLabel(hint: string | null | undefined): string {
  const word = hintWord(hint);
  return LABELS[word] ?? word;
}

type Open = { end: string; kind: TokenKind } | null;
interface State {
  open: Open;
  /** Inside `<tag ...` (markup) or a fenced block (markdown). */
  inside: boolean;
}

const NAME = /[A-Za-z_$][\w$]*/y;
const DASHED = /[A-Za-z_$][\w$-]*/y;
const NUMBER = /0[xX][\da-fA-F_]+|0[bB][01_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?[A-Za-z%]*/y;
const SPACE = /\s+/y;
const HEX_COLOUR = /#[\da-fA-F]{3,8}\b/y;
const VARIABLE = /\$(?:\{[^}]*\}|[\w@#?*!]+)/y;
const TAG_OPEN = /<[/!?]?/y;
const TAG_NAME = /[\w:.-]+/y;
const ATTRIBUTE = /[\w:.@-]+/y;

const stick = (re: RegExp, line: string, at: number): string | null => {
  re.lastIndex = at;
  const m = re.exec(line);
  return m ? m[0] : null;
};

/** Whitespace joins the token before it and equal neighbours join, so a line is few spans. */
function add(out: Token[], kind: TokenKind, text: string) {
  if (!text) return;
  const last = out[out.length - 1];
  if (last && (last.kind === kind || !text.trim())) last.text += text;
  else out.push({ kind, text });
}

/** The end of a string opened at `from - 1`: past the closing delimiter, or the line's end. */
function closeString(line: string, from: number, delimiter: string): number {
  for (let i = from; i < line.length; i++) {
    if (line[i] === '\\') i++;
    else if (line[i] === delimiter) return i + 1;
  }
  return line.length;
}

function keyEnd(line: string, separator: ':' | '='): [number, number] | null {
  let i = 0;
  while (i < line.length && (line[i] === ' ' || line[i] === '\t')) i++;
  if (separator === ':' && line.startsWith('- ', i)) i += 2;
  const start = i;
  while (i < line.length && /[\w.\-/$"' ]/.test(line[i]!)) i++;
  let end = i;
  while (end > start && line[end - 1] === ' ') end--;
  if (end === start || line[i] !== separator) return null;
  if (separator === ':' && i + 1 < line.length && line[i + 1] !== ' ') return null;
  return [start, end];
}

function lexLine(line: string, spec: Spec, state: State, out: Token[]) {
  let i = 0;
  const n = line.length;
  if (state.open) {
    const at = line.indexOf(state.open.end);
    if (at < 0) {
      add(out, state.open.kind, line);
      return;
    }
    i = at + state.open.end.length;
    add(out, state.open.kind, line.slice(0, i));
    state.open = null;
  } else {
    if (spec.lineKey) {
      const key = keyEnd(line, spec.lineKey);
      if (key) {
        add(out, 'plain', line.slice(0, key[0]));
        add(out, 'property', line.slice(key[0], key[1]));
        i = key[1];
      } else if (spec.lineKey === '=' && /^\s*\[/.test(line)) {
        add(out, 'type', line);
        return;
      }
    }
    if (spec.directives) {
      const m = /^\s*#\s*\w+/.exec(line);
      if (m) {
        add(out, 'keyword', m[0]);
        i = m[0].length;
      }
    }
  }
  scan: while (i < n) {
    const ch = line[i]!;
    const space = stick(SPACE, line, i);
    if (space) {
      add(out, 'plain', space);
      i += space.length;
      continue;
    }
    for (const start of spec.line ?? []) {
      if (!line.startsWith(start, i)) continue;
      if (start === '#' && i > 0 && !/\s/.test(line[i - 1]!)) continue;
      // `http://…` outside a string is an address, not a comment.
      if (start === '//' && line[i - 1] === ':') continue;
      add(out, 'comment', line.slice(i));
      return;
    }
    for (const [start, end] of spec.block ?? []) {
      if (!line.startsWith(start, i)) continue;
      const at = line.indexOf(end, i + start.length);
      if (at < 0) {
        add(out, 'comment', line.slice(i));
        state.open = { end, kind: 'comment' };
        return;
      }
      add(out, 'comment', line.slice(i, at + end.length));
      i = at + end.length;
      continue scan;
    }
    for (const [start, end] of spec.multi ?? []) {
      if (!line.startsWith(start, i)) continue;
      const at = line.indexOf(end, i + start.length);
      if (at < 0) {
        add(out, 'string', line.slice(i));
        state.open = { end, kind: 'string' };
        return;
      }
      add(out, 'string', line.slice(i, at + end.length));
      i = at + end.length;
      continue scan;
    }
    if (spec.strings?.includes(ch)) {
      if (ch === "'" && spec.lifetimes && line[i + 1] !== '\\' && line[i + 2] !== "'") {
        add(out, 'punct', ch);
        i++;
        continue;
      }
      const end = closeString(line, i + 1, ch);
      let j = end;
      while (j < n && line[j] === ' ') j++;
      add(out, spec.stringKeys && line[j] === ':' ? 'property' : 'string', line.slice(i, end));
      i = end;
      continue;
    }
    if (/\d/.test(ch) || (ch === '.' && /\d/.test(line[i + 1] ?? ''))) {
      const number = ch === '.' ? '.' + (stick(NUMBER, line, i + 1) ?? '') : stick(NUMBER, line, i);
      if (number) {
        add(out, 'number', number);
        i += number.length;
        continue;
      }
    }
    if (ch === '#' && spec.colonKeys) {
      const hex = stick(HEX_COLOUR, line, i);
      if (hex) {
        add(out, 'number', hex);
        i += hex.length;
        continue;
      }
    }
    if (ch === '$' && spec.dollar) {
      const name = stick(VARIABLE, line, i);
      if (name) {
        add(out, 'property', name);
        i += name.length;
        continue;
      }
    }
    if (ch === '@' && spec.at) {
      const name = stick(spec.dash ? DASHED : NAME, line, i + 1);
      if (name) {
        add(out, spec.at, ch + name);
        i += name.length + 1;
        continue;
      }
    }
    const name = stick(spec.dash ? DASHED : NAME, line, i);
    if (name) {
      const end = i + name.length;
      const word = spec.insensitive ? name.toLowerCase() : name;
      let j = end;
      while (j < n && line[j] === ' ') j++;
      const next = line[j];
      let kind: TokenKind = 'plain';
      if (spec.keywords?.has(word)) kind = 'keyword';
      else if (spec.types?.has(word)) kind = 'type';
      else if (spec.colonKeys && line[end] === ':') kind = 'property';
      else if (next === '(' || (spec.lifetimes && line[end] === '!' && line[end + 1] !== '='))
        kind = 'function';
      else if (spec.capitals && /^[A-Z]/.test(name) && /[a-z]/.test(name)) kind = 'type';
      add(out, kind, name);
      i = end;
      continue;
    }
    add(out, 'punct', ch);
    i++;
  }
}

function markupLine(line: string, state: State, out: Token[]) {
  let i = 0;
  const n = line.length;
  if (state.open) {
    const at = line.indexOf(state.open.end);
    if (at < 0) {
      add(out, state.open.kind, line);
      return;
    }
    i = at + state.open.end.length;
    add(out, state.open.kind, line.slice(0, i));
    state.open = null;
  }
  while (i < n) {
    if (!state.inside) {
      const lt = line.indexOf('<', i);
      if (lt < 0) {
        add(out, 'plain', line.slice(i));
        return;
      }
      add(out, 'plain', line.slice(i, lt));
      i = lt;
      if (line.startsWith('<!--', i)) {
        const at = line.indexOf('-->', i + 4);
        if (at < 0) {
          add(out, 'comment', line.slice(i));
          state.open = { end: '-->', kind: 'comment' };
          return;
        }
        add(out, 'comment', line.slice(i, at + 3));
        i = at + 3;
        continue;
      }
      const lead = stick(TAG_OPEN, line, i)!;
      add(out, 'punct', lead);
      i += lead.length;
      const name = stick(TAG_NAME, line, i);
      if (name) {
        add(out, 'keyword', name);
        i += name.length;
      }
      state.inside = true;
      continue;
    }
    const ch = line[i]!;
    const space = stick(SPACE, line, i);
    if (space) {
      add(out, 'plain', space);
      i += space.length;
    } else if (ch === '>') {
      add(out, 'punct', ch);
      i++;
      state.inside = false;
    } else if (ch === '"' || ch === "'") {
      const at = line.indexOf(ch, i + 1);
      if (at < 0) {
        add(out, 'string', line.slice(i));
        state.open = { end: ch, kind: 'string' };
        return;
      }
      add(out, 'string', line.slice(i, at + 1));
      i = at + 1;
    } else {
      const name = stick(ATTRIBUTE, line, i);
      if (name) {
        add(out, 'property', name);
        i += name.length;
      } else {
        add(out, 'punct', ch);
        i++;
      }
    }
  }
}

function markdownLine(line: string, state: State, out: Token[]) {
  const fence = /^\s*(```|~~~)/.test(line);
  if (state.inside || fence) {
    add(out, 'string', line);
    if (fence) state.inside = !state.inside;
    return;
  }
  if (/^\s{0,3}#{1,6}\s/.test(line)) return add(out, 'keyword', line);
  if (/^\s{0,3}>/.test(line)) return add(out, 'comment', line);
  const marker = /^\s*(?:[-*+]|\d{1,9}[.)])\s/.exec(line);
  let i = 0;
  if (marker) {
    add(out, 'punct', marker[0]);
    i = marker[0].length;
  }
  while (i < line.length) {
    const tick = line.indexOf('`', i);
    const close = tick < 0 ? -1 : line.indexOf('`', tick + 1);
    if (close < 0) {
      add(out, 'plain', line.slice(i));
      return;
    }
    add(out, 'plain', line.slice(i, tick));
    add(out, 'string', line.slice(tick, close + 1));
    i = close + 1;
  }
}

function diffLine(line: string, out: Token[]) {
  if (line.startsWith('@@')) add(out, 'keyword', line);
  else if (/^(diff |index |--- |\+\+\+ |\\)/.test(line)) add(out, 'comment', line);
  else if (line.startsWith('+')) add(out, 'inserted', line);
  else if (line.startsWith('-')) add(out, 'deleted', line);
  else add(out, 'plain', line);
}

const plainLine = (line: string): Token[] => (line ? [{ kind: 'plain', text: line }] : []);

function lexer(language: string | null): ((line: string) => Token[]) | null {
  const spec = language ? SPECS[language] : undefined;
  if (!spec) return null;
  const state: State = { open: null, inside: false };
  return (line) => {
    if (line.length > HIGHLIGHT_MAX_COLUMNS) return plainLine(line);
    const out: Token[] = [];
    try {
      if (spec.special === 'markup') markupLine(line, state, out);
      else if (spec.special === 'markdown') markdownLine(line, state, out);
      else if (spec.special === 'diff') diffLine(line, out);
      else lexLine(line, spec, state, out);
    } catch {
      return plainLine(line);
    }
    return out;
  };
}

/**
 * Lines of tokens for code in a language named by a fence word or a file path. One pass over
 * each line; an unknown language, a line over `HIGHLIGHT_MAX_COLUMNS` and every line past
 * `HIGHLIGHT_MAX_LINES` come back as one plain token.
 */
export function highlightLines(lines: string[], hint: string | null | undefined): Token[][] {
  const lex = lexer(languageOf(hint));
  return lines.map((line, index) =>
    lex && index < HIGHLIGHT_MAX_LINES ? lex(line) : plainLine(line),
  );
}

export const highlight = (text: string, hint: string | null | undefined): Token[][] =>
  highlightLines(text.split('\n'), hint);

/**
 * The code of a parsed diff, each line without its `+`/`-`/space column, in the language of the
 * file its `+++` line names. The old and the new side are read apart, so a block comment opened
 * on a removed line does not swallow the lines that replaced it; a hunk starts both afresh.
 */
export function highlightDiff(lines: DiffLine[], path?: string | null): Token[][] {
  let language = languageOf(path);
  let fresh = lexer(language);
  let old = lexer(language);
  let budget = HIGHLIGHT_MAX_LINES;
  return lines.map((line) => {
    if (line.kind === 'meta') {
      const named = /^\+\+\+ (?:b\/)?(.+)$/.exec(line.text);
      if (named && named[1] !== '/dev/null') language = languageOf(named[1]);
      return plainLine(line.text);
    }
    if (line.kind === 'hunk') {
      fresh = lexer(language);
      old = lexer(language);
      return plainLine(line.text);
    }
    const code = line.text.slice(1);
    if (!fresh || !old || budget-- <= 0) return plainLine(code);
    if (line.kind === 'del') return old(code);
    if (line.kind === 'ctx') old(code);
    return fresh(code);
  });
}

export interface DiffRow {
  /** `file` opens a file's part of the diff; its text is the path. */
  kind: DiffLine['kind'] | 'file';
  /** The line without its `+`/`-`/space column (a header's or a note's text as written). */
  text: string;
  line: number | null;
  old: number | null;
  tokens: Token[];
}

/**
 * A unified diff as the rows a phone draws: one row naming each file in place of git's four
 * header lines, hunk headers, and code with both line numbers and its tokens.
 */
export function diffRows(text: string, path?: string | null): DiffRow[] {
  const lines = parseDiff(text);
  const tokens = highlightDiff(lines, path);
  const rows: DiffRow[] = [];
  let named = false;
  lines.forEach((line, i) => {
    if (line.kind === 'meta') {
      const git = /^diff --git a\/(.+) b\/(.+)$/.exec(line.text);
      const plus = /^\+\+\+ (?:b\/)?(.+)$/.exec(line.text);
      const file = git ? git[2]! : plus && !named && plus[1] !== '/dev/null' ? plus[1]! : null;
      if (git) named = true;
      if (file) rows.push({ kind: 'file', text: file, line: null, old: null, tokens: [] });
      else if (!/^(index |--- |\+\+\+ )/.test(line.text))
        rows.push({ ...line, tokens: tokens[i]! });
      return;
    }
    if (line.kind === 'hunk') {
      named = false;
      rows.push({ ...line, tokens: tokens[i]! });
      return;
    }
    rows.push({ ...line, text: line.text.slice(1), tokens: tokens[i]! });
  });
  return rows;
}
