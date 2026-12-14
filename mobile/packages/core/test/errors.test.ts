import { describe, expect, it } from 'vitest';
import { explainError, hasTranslation } from '../src';

describe('a failed read, said plainly', () => {
  it('knows a desktop that cannot be reached, however the platform words it', () => {
    for (const message of [
      'Network request failed',
      'Failed to fetch',
      'Load failed',
      'The request timed out',
      'Aborted',
      '',
    ])
      expect(explainError(new Error(message)).title).toBe('Can’t reach this desktop.');
    expect(explainError('TypeError: Failed to fetch').hint).toMatch(/Tailscale/);
  });
  it('knows a revoked phone and an older desktop', () => {
    expect(explainError({ status: 401, message: 'unauthorized' }).title).toBe(
      'This phone needs pairing again.',
    );
    const old = explainError({ status: 404, message: 'unknown command tree_patch' });
    expect(old.title).toBe('This desktop can’t do that yet.');
    expect(old.detail).toBe('unknown command tree_patch');
  });
  it('keeps what was said for anything else, bounded', () => {
    const other = explainError({ status: 500, message: `Error: ${'x'.repeat(900)}` });
    expect(other.title).toBe('Something went wrong.');
    expect(other.detail).toHaveLength(300);
    expect(explainError({ status: 500, message: 'no such thread' }).detail).toBe('no such thread');
  });
  it('has every sentence in Japanese', () => {
    for (const error of [new Error(''), { status: 401 }, { status: 404 }, { status: 500 }]) {
      const said = explainError(error);
      expect(hasTranslation(said.title)).toBe(true);
      if (said.hint) expect(hasTranslation(said.hint)).toBe(true);
    }
  });
});
