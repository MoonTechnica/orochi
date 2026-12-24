import type { ItemRow, MediaData, SentFile } from '@orochi/protocol';
import { mediaLinks, type MediaSource, type MediaType } from './markdown';

export interface GalleryItem {
  id: string;
  kind: MediaType;
  name: string;
  mime: string | null;
  bytes: number | null;
  source: MediaSource;
  at: number;
}

const mimeOf = (name: string): string | null => {
  const ext = name.split(/[?#]/)[0]!.split('.').pop()?.toLowerCase();
  const table: Record<string, string> = {
    png: 'image/png',
    jpg: 'image/jpeg',
    jpeg: 'image/jpeg',
    gif: 'image/gif',
    webp: 'image/webp',
    svg: 'image/svg+xml',
    bmp: 'image/bmp',
    avif: 'image/avif',
    heic: 'image/heic',
    mp4: 'video/mp4',
    m4v: 'video/x-m4v',
    webm: 'video/webm',
    mov: 'video/quicktime',
    mp3: 'audio/mpeg',
    m4a: 'audio/mp4',
    wav: 'audio/wav',
    ogg: 'audio/ogg',
    flac: 'audio/flac',
    aac: 'audio/aac',
  };
  return ext ? (table[ext] ?? null) : null;
};
export { mimeOf };

const nameOf = (s: MediaSource) =>
  (s.type === 'file' ? s.path : s.type === 'url' ? s.url.split(/[?#]/)[0]! : s.sha)
    .split('/')
    .pop() ?? '';

export const sourceId = (s: MediaSource) =>
  s.type === 'file' ? `file:${s.path}` : s.type === 'orochi-media' ? `m:${s.sha}` : `url:${s.url}`;

const sentFile = (file: SentFile): SentFile => {
  const name = file.name || (file.path ?? '').split(/[\\/]/).pop() || '';
  const pasted = /[\\/]uploads[\\/]([0-9a-f]{64})\.\w+$/.exec(file.path ?? '')?.[1];
  const view = viewKindOf(name);
  const kind =
    file.kind ??
    (file.image ? 'image' : view === 'image' || view === 'video' || view === 'audio' ? view : null);
  return {
    ...file,
    // A pasted file has no name of its own, only its hash.
    name: /^[0-9a-f]{64}\./.test(name) ? '' : name,
    kind,
    sha: file.sha ?? (kind && pasted ? pasted : null),
  };
};

/** The files the person sent with a message. One pasted before its hash was written down is
 * found by its path. The window's copy is `sentFiles` in `desktop/src/app.js`. */
export const sentFiles = (item: ItemRow): SentFile[] =>
  ((item.data?.attachments as SentFile[] | undefined) ?? []).map(sentFile);

/** A post to a member carries its files as lines of its text: those, and the words without them. */
export function sentInPost(text: string): { text: string; files: SentFile[] } {
  const files: SentFile[] = [];
  const words = text.replace(
    /\n\[(image|file): ([^\n]+)\](?=\n\[(?:image|file): |$)/g,
    (_, what: string, path: string) => {
      files.push(sentFile({ name: '', path, image: what === 'image' }));
      return '';
    },
  );
  return { text: words, files };
}

/** Every piece of media in a conversation in order: stored media items and message links. */
export function galleryOf(
  items: ItemRow[],
  ctx: { thread: string; cwd: string | null | undefined },
  extraText: { text: string; at: number }[] = [],
): GalleryItem[] {
  const seen = new Set<string>();
  const out: GalleryItem[] = [];
  const add = (g: GalleryItem) => {
    if (seen.has(g.id)) return;
    seen.add(g.id);
    out.push(g);
  };
  const texts = [
    ...items
      .filter((i) => i.kind === 'agent_message' || i.kind === 'user_message')
      .map((i) => ({ text: i.text, at: i.at })),
    ...extraText,
  ];
  const stored = items.filter((i) => i.kind === 'media' && i.data?.sha && i.data.kept !== false);
  const events: { at: number; run: () => void }[] = [
    ...stored.map((i) => ({
      at: i.at,
      run: () => {
        const d = i.data as MediaData;
        add({
          id: `m:${d.sha}`,
          kind: d.kind,
          name: d.name,
          mime: d.mime,
          bytes: d.bytes,
          source: { type: 'orochi-media', thread: ctx.thread, sha: d.sha },
          at: i.at,
        });
      },
    })),
    ...items
      .filter((i) => i.kind === 'user_message')
      .flatMap((i) => sentFiles(i).map((f) => ({ i, f })))
      .filter(({ f }) => f.sha && f.kind)
      .map(({ i, f }) => ({
        at: i.at,
        run: () =>
          add({
            id: `m:${f.sha}`,
            kind: f.kind!,
            name: f.name,
            mime: f.mime ?? mimeOf(f.path ?? ''),
            bytes: f.bytes ?? null,
            source: { type: 'orochi-media', thread: ctx.thread, sha: f.sha! },
            at: i.at,
          }),
      })),
    ...texts.map((tx) => ({
      at: tx.at,
      run: () => {
        for (const r of mediaLinks(tx.text, ctx)) {
          if (!r.media || !r.source) continue;
          add({
            id: sourceId(r.source),
            kind: r.media,
            name: nameOf(r.source) || r.label,
            mime: mimeOf(r.target),
            bytes: null,
            source: r.source,
            at: tx.at,
          });
        }
      },
    })),
  ].sort((a, b) => a.at - b.at);
  events.forEach((e) => e.run());
  return out;
}

export type FileView = 'text' | 'diff' | 'image' | 'video' | 'audio' | 'binary';

export function viewKindOf(path: string): FileView {
  if (/\.(png|jpe?g|gif|webp|svg|bmp|avif|heic)$/i.test(path)) return 'image';
  if (/\.(mp4|m4v|webm|mov)$/i.test(path)) return 'video';
  if (/\.(mp3|m4a|wav|ogg|flac|aac)$/i.test(path)) return 'audio';
  if (/\.(patch|diff)$/i.test(path)) return 'diff';
  if (/\.(docx?|xlsx?|pptx?|zip|gz|tar|bin|exe|dylib|so|o|a)$/i.test(path)) return 'binary';
  return 'text';
}

/** A path as a message wrote it, and the folders it may be a bare name in. */
export interface WrittenPath {
  path: string;
  near: string[];
}

const WRITTEN = /(?<![\w/:.~@#%=-])(?:(?:~|\.\.?)?\/(?!\/)|[\w.@+-]+\/)[\w.@+/-]*\w/g;

/** The pictures and recordings a message names as paths, in code or in plain words, to be looked
 * for on the desktop and shown under it. One it links to is drawn at the link, and an example in
 * a fence is no file. The window's copy is `foldersIn`/`offerPath` in `desktop/src/app.js`. */
export function namedMedia(text: string): WrittenPath[] {
  const words = text
    .replace(/(```|~~~)[\s\S]*?(\1|$)/g, ' ')
    .replace(/!?\[[^\]]*\]\((<[^>]+>|[^)]*)\)/g, ' ');
  const spans = [...words.matchAll(/`([^`\n]+)`/g)].map((m) => m[1]!.trim());
  const plain = [...words.replace(/`[^`\n]+`/g, ' ').matchAll(WRITTEN)].map((m) => m[0]);
  const all = [...spans, ...plain].filter((p) => !/^[a-z][a-z0-9+.-]*:/i.test(p));
  const near = [
    ...new Set(
      all.filter((p) => p.includes('/')).map((p) => p.slice(0, p.lastIndexOf('/')) || '/'),
    ),
  ].slice(0, 8);
  const media = all.filter((p) =>
    ['image', 'video', 'audio'].includes(viewKindOf(p.replace(/:\d+(?::\d+)?$/, ''))),
  );
  return [...new Set(media)]
    .slice(0, 12)
    .map((path) => ({ path, near: path.includes('/') ? [] : near }));
}
