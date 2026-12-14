import { describe, expect, it } from 'vitest';
import {
  HIGHLIGHT_MAX_COLUMNS,
  HIGHLIGHT_MAX_LINES,
  diffRows,
  highlight,
  highlightDiff,
  highlightLines,
  languageLabel,
  languageOf,
  parseDiff,
  type Token,
} from '../src';

const kinds = (tokens: Token[]) => tokens.map((t) => [t.kind, t.text.trim()]);
// Neighbours of one kind are one token, so a word is looked for inside it.
const of = (line: Token[], text: string) =>
  line.find((t) => t.text.split(/\s+/).includes(text))?.kind;
const joined = (lines: Token[][]) => lines.map((l) => l.map((t) => t.text).join('')).join('\n');

describe('language from a fence word or a path', () => {
  it('knows the names, the extensions and a few file names', () => {
    expect(languageOf('ts')).toBe('js');
    expect(languageOf('language-tsx')).toBe('js');
    expect(languageOf('src/ui/App.TSX')).toBe('js');
    expect(languageOf('crates/a/src/lib.rs')).toBe('rust');
    expect(languageOf('Cargo.toml')).toBe('toml');
    expect(languageOf('Dockerfile')).toBe('shell');
    expect(languageOf('c++')).toBe('c');
    expect(languageOf('C#')).toBe('csharp');
    expect(languageOf('python title="x.py"')).toBe('python');
    expect(languageOf('')).toBeNull();
    expect(languageOf(undefined)).toBeNull();
    expect(languageOf('brainfuck')).toBeNull();
  });
  it('labels a block with the language, or the word as written', () => {
    expect(languageLabel('ts')).toBe('TypeScript');
    expect(languageLabel('rs')).toBe('Rust');
    expect(languageLabel('nix')).toBe('nix');
    expect(languageLabel('')).toBe('');
  });
});

describe('tokens', () => {
  it('reads TypeScript: keywords, strings, numbers, types, calls and comments', () => {
    const [a, b] = highlight(
      'const n: number = fetchAll("a//b", 0x1f); // done\nexport class Foo extends Bar {}',
      'ts',
    );
    expect(of(a!, 'const')).toBe('keyword');
    expect(of(a!, 'number')).toBe('type');
    expect(of(a!, 'fetchAll')).toBe('function');
    expect(of(a!, '"a//b"')).toBe('string');
    expect(of(a!, '0x1f')).toBe('number');
    expect(a!.at(-1)).toEqual({ kind: 'comment', text: '// done' });
    expect(of(b!, 'Foo')).toBe('type');
    expect(of(b!, 'extends')).toBe('keyword');
  });
  it('carries a block comment and a template string over lines', () => {
    const lines = highlight('/* a\n b */ let x = `one\ntwo` + 1;', 'js');
    expect(kinds(lines[0]!)).toEqual([['comment', '/* a']]);
    expect(lines[1]![0]).toEqual({ kind: 'comment', text: ' b */ ' });
    expect(of(lines[1]!, 'let')).toBe('keyword');
    expect(lines[1]!.at(-1)!.kind).toBe('string');
    expect(lines[2]![0]).toEqual({ kind: 'string', text: 'two` ' });
    expect(lines[2]!.some((t) => t.kind === 'number')).toBe(true);
  });
  it('reads JSON keys apart from values', () => {
    const [line] = highlight('{"name": "orochi", "n": 2, "ok": true}', 'json');
    expect(of(line!, '"name"')).toBe('property');
    expect(of(line!, '"orochi"')).toBe('string');
    expect(of(line!, '2')).toBe('number');
    expect(of(line!, 'true')).toBe('keyword');
  });
  it('reads Rust: lifetimes are not strings, macros are calls', () => {
    const [line] = highlight(
      "fn get<'a>(x: &'a str) -> Option<char> { println!(\"{}\", 'c') }",
      'rs',
    );
    expect(of(line!, 'fn')).toBe('keyword');
    expect(of(line!, 'str')).toBe('type');
    expect(of(line!, 'println')).toBe('function');
    expect(of(line!, "'c'")).toBe('string');
    expect(line!.filter((t) => t.kind === 'string').map((t) => t.text.trim())).toEqual([
      '"{}"',
      "'c'",
    ]);
  });
  it('reads Python: triple quotes, hash comments, decorators', () => {
    const lines = highlight(
      '@cache\ndef f(x):  # why\n    """doc\n    more"""\n    return x',
      'py',
    );
    expect(lines[0]![0]!.kind).toBe('type');
    expect(of(lines[1]!, 'def')).toBe('keyword');
    expect(of(lines[1]!, 'f')).toBe('function');
    expect(lines[1]!.at(-1)).toEqual({ kind: 'comment', text: '# why' });
    expect(lines[2]!.at(-1)!.kind).toBe('string');
    expect(lines[3]![0]!.kind).toBe('string');
    expect(of(lines[4]!, 'return')).toBe('keyword');
  });
  it('reads Go, Java, Kotlin, Swift, C, C++ and C# keywords', () => {
    expect(of(highlight('func main() { defer f() }', 'go')[0]!, 'defer')).toBe('keyword');
    expect(of(highlight('public final class A {}', 'java')[0]!, 'final')).toBe('keyword');
    expect(of(highlight('suspend fun go(): Unit', 'kt')[0]!, 'fun')).toBe('keyword');
    expect(of(highlight('guard let x = y else { return }', 'swift')[0]!, 'guard')).toBe('keyword');
    expect(highlight('#include <stdio.h>', 'c')[0]![0]).toEqual({
      kind: 'keyword',
      text: '#include ',
    });
    expect(of(highlight('template <typename T> class V {};', 'cpp')[0]!, 'typename')).toBe(
      'keyword',
    );
    expect(of(highlight('foreach (var x in xs) {}', 'cs')[0]!, 'foreach')).toBe('keyword');
  });
  it('reads shell: variables, a hash only after a space is a comment', () => {
    const [line] = highlight('echo "$HOME" ${x#y} $1 # note', 'bash');
    expect(of(line!, 'echo')).toBe('type');
    expect(of(line!, '${x#y}')).toBe('property');
    expect(of(line!, '$1')).toBe('property');
    expect(line!.at(-1)).toEqual({ kind: 'comment', text: '# note' });
  });
  it('reads TOML and YAML keys', () => {
    const toml = highlight('[package]\nname = "orochi" # crate\nedition = 2024', 'toml');
    expect(toml[0]).toEqual([{ kind: 'type', text: '[package]' }]);
    expect(toml[1]![0]).toEqual({ kind: 'property', text: 'name ' });
    expect(of(toml[1]!, '"orochi"')).toBe('string');
    expect(of(toml[2]!, '2024')).toBe('number');
    const yaml = highlight('jobs:\n  - name: build\n    run: true\nurl: http://a/b', 'yml');
    expect(yaml[0]![0]!.kind).toBe('property');
    expect(of(yaml[1]!, 'name')).toBe('property');
    expect(of(yaml[2]!, 'true')).toBe('keyword');
    expect(yaml[3]!.some((t) => t.kind === 'comment')).toBe(false);
  });
  it('reads HTML and XML: tags, attributes, values and comments over lines', () => {
    const lines = highlight('<a href="x" class=\'y\'>text</a>\n<!-- one\n two --><br/>', 'html');
    expect(of(lines[0]!, 'a')).toBe('keyword');
    expect(of(lines[0]!, 'href')).toBe('property');
    expect(of(lines[0]!, '"x"')).toBe('string');
    expect(of(lines[0]!, 'text')).toBe('plain');
    expect(lines[1]).toEqual([{ kind: 'comment', text: '<!-- one' }]);
    expect(lines[2]![0]).toEqual({ kind: 'comment', text: ' two -->' });
    expect(of(lines[2]!, 'br')).toBe('keyword');
  });
  it('reads CSS, SQL, Markdown and a diff', () => {
    const [css] = highlight('a { color: #fff; margin: 4px } /* x */', 'css');
    expect(of(css!, 'color')).toBe('property');
    expect(of(css!, '#fff')).toBe('number');
    expect(of(css!, '4px')).toBe('number');
    expect(css!.at(-1)!.kind).toBe('comment');
    const [sql] = highlight("SELECT id FROM runs WHERE kind = 'x' -- all", 'sql');
    expect(of(sql!, 'SELECT')).toBe('keyword');
    expect(of(sql!, "'x'")).toBe('string');
    expect(sql!.at(-1)!.kind).toBe('comment');
    const md = highlight('# Title\n- item `code`\n```\nlet x\n```\n> said', 'md');
    expect(md[0]![0]!.kind).toBe('keyword');
    expect(of(md[1]!, '`code`')).toBe('string');
    expect(md[3]![0]!.kind).toBe('string');
    expect(md[5]![0]!.kind).toBe('comment');
    const diff = highlight('@@ -1 +1 @@\n-a\n+b\n c', 'diff');
    expect(diff.map((l) => l[0]!.kind)).toEqual(['keyword', 'deleted', 'inserted', 'plain']);
  });
});

describe('bounds', () => {
  it('never loses a character, in any language', () => {
    const sample =
      'fn f<\'a>() { /* x\n"s\\"t" `tick ${a}` \'\'\' """\n<!-- <a b="c\n# h // c -- d */ $x @y 1.5e3 0b1 \\\n\t- key: v\n+add\n-del\n';
    for (const lang of ['ts', 'json', 'rs', 'py', 'go', 'java', 'kt', 'swift', 'c', 'cs'])
      expect(joined(highlight(sample, lang))).toBe(sample);
    for (const lang of ['sh', 'toml', 'yaml', 'html', 'css', 'sql', 'md', 'diff', 'nope', ''])
      expect(joined(highlight(sample, lang))).toBe(sample);
  });
  it('leaves an unknown language, a very long line and the lines past the limit plain', () => {
    expect(highlight('let x = 1', 'nope')).toEqual([[{ kind: 'plain', text: 'let x = 1' }]]);
    expect(highlight('', 'ts')).toEqual([[]]);
    const long = `const a = "${'x'.repeat(HIGHLIGHT_MAX_COLUMNS)}";`;
    expect(highlight(long, 'ts')).toEqual([[{ kind: 'plain', text: long }]]);
    const many = highlightLines(Array(HIGHLIGHT_MAX_LINES + 2).fill('let x = 1'), 'ts');
    expect(many[HIGHLIGHT_MAX_LINES - 1]!.length).toBeGreaterThan(1);
    expect(many[HIGHLIGHT_MAX_LINES]).toEqual([{ kind: 'plain', text: 'let x = 1' }]);
  });
  it('stays linear on hostile input', () => {
    const started = Date.now();
    const line = ('"\\'.repeat(60) + "'`/*<!--".repeat(20)).slice(0, HIGHLIGHT_MAX_COLUMNS);
    const lines = Array(HIGHLIGHT_MAX_LINES).fill(line);
    for (const lang of ['ts', 'py', 'html', 'md', 'yaml', 'css', 'sh'])
      expect(highlightLines(lines, lang)).toHaveLength(lines.length);
    expect(Date.now() - started).toBeLessThan(3000);
  });
});

describe('a diff', () => {
  const text =
    'diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n const a = 1;\n-/* gone\n+const b = "two";\n return a;\n';
  it('numbers both sides', () => {
    const d = parseDiff(text);
    expect(d.slice(4).map((l) => [l.kind, l.old, l.line])).toEqual([
      ['ctx', 1, 1],
      ['del', 2, null],
      ['add', null, 2],
      ['ctx', 3, 3],
    ]);
  });
  it('highlights the code by the file its header names, the two sides apart', () => {
    const d = parseDiff(text);
    const tokens = highlightDiff(d);
    expect(tokens).toHaveLength(d.length);
    expect(of(tokens[4]!, 'const')).toBe('keyword');
    expect(tokens[5]).toEqual([{ kind: 'comment', text: '/* gone' }]);
    // The comment the removed line opened does not swallow the added line.
    expect(of(tokens[6]!, 'const')).toBe('keyword');
    expect(tokens[6]!.some((t) => t.kind === 'string')).toBe(true);
    expect(of(tokens[7]!, 'return')).toBe('keyword');
    expect(tokens[6]!.map((t) => t.text).join('')).toBe('const b = "two";');
  });
  it('takes the language from a path where the diff has no header, and is plain without one', () => {
    const bare = parseDiff('@@ -1 +1 @@\n-let a\n+let b\n');
    expect(of(highlightDiff(bare, 'x.rs')[2]!, 'let')).toBe('keyword');
    expect(highlightDiff(bare)[2]).toEqual([{ kind: 'plain', text: 'let b' }]);
  });
});

describe('the rows of a diff', () => {
  it("names each file once and drops git's own header lines", () => {
    const rows = diffRows(
      'diff --git a/a.ts b/a.ts\nindex 1..2 100644\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-let a\n+let b\ndiff --git a/b.py b/b.py\nnew file mode 100644\n--- /dev/null\n+++ b/b.py\n@@ -0,0 +1 @@\n+def f(): pass\n\\ No newline at end of file\n',
    );
    expect(rows.map((r) => [r.kind, r.text])).toEqual([
      ['file', 'a.ts'],
      ['hunk', '@@ -1 +1 @@'],
      ['del', 'let a'],
      ['add', 'let b'],
      ['file', 'b.py'],
      ['meta', 'new file mode 100644'],
      ['hunk', '@@ -0,0 +1 @@'],
      ['add', 'def f(): pass'],
      ['meta', '\\ No newline at end of file'],
    ]);
    expect(rows[2]!.old).toBe(1);
    expect(rows[3]!.line).toBe(1);
    expect(rows[7]!.tokens[0]).toEqual({ kind: 'keyword', text: 'def ' });
  });
  it('names the file of a patch that has only the two path lines', () => {
    const rows = diffRows('--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b\n');
    expect(rows.map((r) => r.kind)).toEqual(['file', 'hunk', 'del', 'add']);
    expect(rows[0]!.text).toBe('x.rs');
  });
  it('is empty for no diff', () => {
    expect(diffRows('')).toEqual([{ kind: 'meta', text: '', line: null, old: null, tokens: [] }]);
  });
});
