import { describe, expect, it } from 'vitest';
import { addressOf, pagePoint } from '../src/address';

describe('the address bar', () => {
  it('reads what was typed as the window reads it', () => {
    expect(addressOf('  ')).toBeNull();
    expect(addressOf('https://example.com/a')).toBe('https://example.com/a');
    expect(addressOf('localhost:5173')).toBe('http://localhost:5173');
    expect(addressOf('192.168.1.2/x')).toBe('http://192.168.1.2/x');
    expect(addressOf('example.com/docs')).toBe('https://example.com/docs');
    expect(addressOf('rust async')).toBe('https://www.google.com/search?q=rust%20async');
  });
});

describe('a touch on the page', () => {
  it('lands where the page is drawn, its shape kept', () => {
    const box = { width: 400, height: 800 };
    expect(pagePoint(200, 400, box, { width: 400, height: 800 })).toEqual({ x: 200, y: 400 });
    // A page twice as wide is drawn at half scale, centred vertically.
    expect(pagePoint(100, 400, box, { width: 800, height: 800 })).toEqual({ x: 200, y: 400 });
    expect(pagePoint(100, 10, box, { width: 800, height: 800 })).toBeNull();
  });
});
