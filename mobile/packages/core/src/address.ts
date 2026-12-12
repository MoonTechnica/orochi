/**
 * What a browser's address bar means by what was typed, as the window's bar reads it: a web
 * address as typed, one that only lacks its scheme, or words to search for.
 */
export function addressOf(typed: string): string | null {
  const value = String(typed || '').trim();
  if (!value) return null;
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) return value;
  if (/^(localhost|127\.|\[::1\]|\d+\.\d+\.\d+\.\d+)/i.test(value)) return `http://${value}`;
  if (/^[^\s/]+\.[a-z]{2,}([/:?#].*)?$/i.test(value)) return `https://${value}`;
  return `https://www.google.com/search?q=${encodeURIComponent(value)}`;
}

/** Where a touch at (`x`, `y`) in a box of `box` lands on a page of `page` drawn whole inside it,
 *  keeping its shape and centred (`contain`); null outside the page. */
export function pagePoint(
  x: number,
  y: number,
  box: { width: number; height: number },
  page: { width: number; height: number },
): { x: number; y: number } | null {
  if (!box.width || !box.height || !page.width || !page.height) return null;
  const scale = Math.min(box.width / page.width, box.height / page.height);
  const left = (box.width - page.width * scale) / 2;
  const top = (box.height - page.height * scale) / 2;
  const px = (x - left) / scale;
  const py = (y - top) / scale;
  if (px < 0 || py < 0 || px > page.width || py > page.height) return null;
  return { x: px, y: py };
}
