/// <reference types="node" />
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { scaleCap, slopFor } from '../src/ui/theme';

const walk = (dir: string): string[] =>
  readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? walk(p) : /\.tsx?$/.test(p) ? [p] : [];
  });
const files = ['app', 'src'].flatMap((d) => walk(join(__dirname, '..', d)));
const rel = (f: string) => f.split('/apps/app/')[1]!;

describe('text follows the system size, up to a cap', () => {
  it('every screen draws text through the capped wrapper, never React Native’s own', () => {
    const direct = files
      .filter((f) => !f.endsWith('src/ui/Text.tsx') && !f.endsWith('xterm.generated.ts'))
      .filter((f) =>
        [...readFileSync(f, 'utf8').matchAll(/import\s*\{([^}]*)\}\s*from 'react-native';/g)].some(
          (m) => /(^|[\s,])(Text|TextInput)([\s,]|$)/.test(m[1]!),
        ),
      )
      .map(rel);
    expect(direct).toEqual([]);
  });
  it('lets reading text grow more than dense rows, and both grow', () => {
    expect(scaleCap.dense).toBeGreaterThan(1);
    expect(scaleCap.body).toBeGreaterThan(scaleCap.dense);
  });
});

describe('touch targets', () => {
  it('pads a small mark out to 44 points', () => {
    expect(22 + 2 * slopFor(22)).toBeGreaterThanOrEqual(44);
    expect(13 + 2 * slopFor(13)).toBeGreaterThanOrEqual(44);
    expect(slopFor(44)).toBe(0);
    expect(slopFor(60)).toBe(0);
  });
});
