import { describe, expect, it } from 'vitest';
import { namedMedia } from '../src';

describe('the media a message names', () => {
  it('reads paths in code and in words, and a bare name beside the folders written out', () => {
    expect(
      namedMedia(
        '新しい PV は `teaser v2.mp4`、場所は `/work/build/pv/a.mp4` と docs/shot.png です。',
      ),
    ).toEqual([
      { path: 'teaser v2.mp4', near: ['/work/build/pv', 'docs'] },
      { path: '/work/build/pv/a.mp4', near: [] },
      { path: 'docs/shot.png', near: [] },
    ]);
  });
  it('leaves links, addresses, fences and other files alone', () => {
    expect(
      namedMedia(
        '[x](a.png) `https://e.com/b.png` https://e.com/c/d.png src/main.rs\n```\nopen /e/f.mp4\n```',
      ),
    ).toEqual([]);
  });
});
