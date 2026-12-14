import type { TreeEntry } from '@orochi/protocol';

/** Directories first, then names, case-insensitively; deleted-but-known entries stay listed. */
export const sortTree = (entries: TreeEntry[]): TreeEntry[] =>
  [...entries].sort(
    (a, b) =>
      Number(b.kind === 'dir') - Number(a.kind === 'dir') ||
      a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
  );

export const crumbs = (dir: string): { name: string; path: string }[] => {
  const parts = dir.split('/').filter(Boolean);
  return parts.map((name, i) => ({ name, path: parts.slice(0, i + 1).join('/') }));
};

export const parentDir = (path: string) => path.split('/').slice(0, -1).join('/');

const IMAGE = /\.(png|jpe?g|gif|webp|bmp|svg|heic)$/i;
const VIDEO = /\.(mp4|m4v|mov|webm)$/i;
const AUDIO = /\.(mp3|m4a|wav|ogg|aac|flac)$/i;
export const fileKind = (path: string): 'image' | 'video' | 'audio' | 'text' =>
  IMAGE.test(path) ? 'image' : VIDEO.test(path) ? 'video' : AUDIO.test(path) ? 'audio' : 'text';

export const sizeLabel = (bytes: number | null | undefined) => {
  if (bytes == null) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
};

export interface DiffLine {
  kind: 'add' | 'del' | 'ctx' | 'hunk' | 'meta';
  text: string;
  /** Line number in the new file; what a review comment refers to. */
  line: number | null;
  /** Line number in the old file. */
  old: number | null;
}

/** A unified diff as lines with their old-file and new-file line numbers. */
export function parseDiff(text: string): DiffLine[] {
  const out: DiffLine[] = [];
  let next = 0;
  let was = 0;
  let inHunk = false;
  for (const raw of text.replace(/\n$/, '').split('\n')) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(raw);
    if (hunk) {
      was = Number(hunk[1]);
      next = Number(hunk[2]);
      inHunk = true;
      out.push({ kind: 'hunk', text: raw, line: null, old: null });
    } else if (!inHunk || /^(diff --git|index |--- |\+\+\+ )/.test(raw)) {
      if (/^diff --git/.test(raw)) inHunk = false;
      out.push({ kind: 'meta', text: raw, line: null, old: null });
    } else if (raw.startsWith('+')) out.push({ kind: 'add', text: raw, line: next++, old: null });
    else if (raw.startsWith('-')) out.push({ kind: 'del', text: raw, line: null, old: was++ });
    else if (raw.startsWith('\\')) out.push({ kind: 'meta', text: raw, line: null, old: null });
    else out.push({ kind: 'ctx', text: raw, line: next++, old: was++ });
  }
  return out;
}
