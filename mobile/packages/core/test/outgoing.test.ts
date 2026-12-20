import { describe, expect, it } from 'vitest';
import {
  addOutgoing,
  base64Bytes,
  isDesktopLogin,
  isImageName,
  MAX_OUTGOING_BYTES,
  MAX_OUTGOING_FILES,
  outgoingName,
  type Outgoing,
} from '../src/outgoing';

const file = (n: number, extra: Partial<Outgoing> = {}): Outgoing => ({
  uri: `file:///p/${n}.jpg`,
  name: `${n}.jpg`,
  image: true,
  ...extra,
});

describe('files a message carries from the phone', () => {
  it('keeps agent login commands on the phone without intercepting ordinary requests', () => {
    for (const text of ['/login', ' /login grok cursor', '/login --all', '/LOGIN\tcodex']) {
      expect(isDesktopLogin(text)).toBe(true);
    }
    for (const text of ['Explain /login', '/login.ts', '/logins', '/login/page', '']) {
      expect(isDesktopLogin(text)).toBe(false);
    }
  });

  it('names a file by its own name, else by where it is', () => {
    expect(outgoingName('file:///a/IMG_0001.HEIC', null, true)).toBe('IMG_0001.HEIC');
    expect(outgoingName('file:///a/b/%E8%A8%88%E7%94%BB.pdf')).toBe('計画.pdf');
    expect(outgoingName('file:///a/x.png', 'Screenshot.png')).toBe('Screenshot.png');
    expect(outgoingName('ph://', '', true)).toBe('photo.jpg');
  });

  it('tells an image by its type or its name', () => {
    expect(isImageName('a.bin', 'image/jpeg')).toBe(true);
    expect(isImageName('IMG_1.HEIC')).toBe(true);
    expect(isImageName('plan.pdf', 'application/pdf')).toBe(false);
  });

  it('reads the size base64 stands for', () => {
    expect(base64Bytes('QQ==')).toBe(1);
    expect(base64Bytes('QUI=')).toBe(2);
    expect(base64Bytes('QUJD')).toBe(3);
  });

  it('adds each file once, up to the limit, and says what it left out', () => {
    let state = addOutgoing([], [file(1), file(1), file(2)]);
    expect(state.files.map((f) => f.name)).toEqual(['1.jpg', '2.jpg']);
    state = addOutgoing(state.files, [file(2)]);
    expect(state.files).toHaveLength(2);

    const many = Array.from({ length: MAX_OUTGOING_FILES + 2 }, (_, i) => file(i + 10));
    state = addOutgoing(state.files, many);
    expect(state.files).toHaveLength(MAX_OUTGOING_FILES);
    expect(state.tooMany).toBe(true);

    state = addOutgoing([], [file(3, { size: MAX_OUTGOING_BYTES + 1 }), file(4, { size: 10 })]);
    expect(state.files.map((f) => f.name)).toEqual(['4.jpg']);
    expect(state.tooLarge).toEqual(['3.jpg']);
  });
});
