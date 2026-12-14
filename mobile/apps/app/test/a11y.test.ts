/// <reference types="node" />
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const walk = (dir: string): string[] =>
  readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? walk(p) : /\.tsx$/.test(p) ? [p] : [];
  });

interface Found {
  where: string;
  attrs: string;
  body: string;
}

/** Every `<Pressable …>` of a source file: its opening tag and what is inside it. */
export function pressables(source: string, name: string): Found[] {
  const out: Found[] = [];
  const open = /<Pressable\b/g;
  for (let m = open.exec(source); m; m = open.exec(source)) {
    // The end of the opening tag: the first `>` outside braces and strings.
    let depth = 0;
    let quote: string | null = null;
    let end = -1;
    for (let i = m.index; i < source.length; i++) {
      const c = source[i]!;
      if (quote) {
        if (c === quote && source[i - 1] !== '\\') quote = null;
      } else if (c === '"' || c === "'" || c === '`') quote = c;
      else if (c === '{') depth++;
      else if (c === '}') depth--;
      else if (c === '>' && depth === 0 && source[i - 1] !== '=') {
        end = i;
        break;
      }
    }
    if (end < 0) continue;
    const attrs = source.slice(m.index, end + 1);
    let body = '';
    if (!attrs.endsWith('/>')) {
      let nest = 1;
      const tag = /<Pressable\b|<\/Pressable>/g;
      tag.lastIndex = end;
      for (let t = tag.exec(source); t; t = tag.exec(source)) {
        nest += t[0] === '</Pressable>' ? -1 : 1;
        if (nest === 0) {
          body = source.slice(end + 1, t.index);
          break;
        }
      }
    }
    const line = source.slice(0, m.index).split('\n').length;
    out.push({ where: `${name}:${line}`, attrs, body });
  }
  return out;
}

const all = ['app', 'src'].flatMap((root) =>
  walk(join(__dirname, '..', root)).flatMap((file) =>
    pressables(readFileSync(file, 'utf8'), file.split('/apps/app/')[1]!),
  ),
);
const spread = (found: Found) => /\{\.\.\./.test(found.attrs);

describe('everything that can be pressed says what it is to a screen reader', () => {
  it('finds the pressables (the scan itself works)', () => {
    expect(all.length).toBeGreaterThan(100);
  });
  it('has a role on every one', () => {
    const missing = all
      .filter((p) => !spread(p) && !/\b(accessibilityRole|role)=/.test(p.attrs))
      // A backdrop that only closes what is over it is hidden from the tree instead.
      .filter(
        (p) => !/accessible=\{false\}|aria-hidden|importantForAccessibility="no/.test(p.attrs),
      )
      .map((p) => p.where);
    expect(missing).toEqual([]);
  });
  it('has a name on every one that shows no text of its own', () => {
    const missing = all
      .filter((p) => !spread(p) && !/accessibilityLabel=|aria-label=/.test(p.attrs))
      .filter(
        (p) => !/accessible=\{false\}|aria-hidden|importantForAccessibility="no/.test(p.attrs),
      )
      .filter((p) => !/<Text\b|<Markdown\b|\{(label|title|children|body)\}/.test(p.body))
      .map((p) => p.where);
    expect(missing).toEqual([]);
  });
});
