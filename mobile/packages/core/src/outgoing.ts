/** A file a message will carry, chosen on the phone: it is uploaded to the desktop when sent. */
export interface Outgoing {
  /** Where the file is on the phone. */
  uri: string;
  name: string;
  image: boolean;
  /** Its bytes as base64, where the picker gave them; otherwise they are read when it is sent. */
  base64?: string;
  /** Size in bytes, where known. */
  size?: number;
}

/** What one message may carry; the desktop keeps an upload up to the same size. */
export const MAX_OUTGOING_FILES = 10;
export const MAX_OUTGOING_BYTES = 8 * 1024 * 1024;

/** Native sign-in needs the user's desktop terminal. Keep commands out of the message queue. */
export const isDesktopLogin = (text: string) => /^\/login(?:\s|$)/i.test(text.trimStart());

const IMAGE = /\.(png|jpe?g|gif|webp|bmp|heic|heif)$/i;

/** A name for a picked file: its own, else the last part of where it is. */
export function outgoingName(uri: string, given?: string | null, image = false): string {
  const name = (given || decodeURIComponent(uri.split('?')[0].split('/').pop() || '')).trim();
  return name || (image ? 'photo.jpg' : 'file');
}

export function isImageName(name: string, mime?: string | null): boolean {
  return Boolean(mime?.startsWith('image/')) || IMAGE.test(name);
}

/** The size base64 stands for. */
export function base64Bytes(base64: string): number {
  const padding = base64.endsWith('==') ? 2 : base64.endsWith('=') ? 1 : 0;
  return Math.floor((base64.length * 3) / 4) - padding;
}

/**
 * Adds picked files to what a message carries: one of each, at most `MAX_OUTGOING_FILES`, none
 * larger than the desktop keeps. What could not be added is named, so it can be said why.
 */
export function addOutgoing(
  current: Outgoing[],
  picked: Outgoing[],
): { files: Outgoing[]; tooLarge: string[]; tooMany: boolean } {
  const files = [...current];
  const tooLarge: string[] = [];
  let tooMany = false;
  for (const file of picked) {
    if (files.some((f) => f.uri === file.uri)) continue;
    const size = file.size ?? (file.base64 ? base64Bytes(file.base64) : undefined);
    if (size !== undefined && size > MAX_OUTGOING_BYTES) {
      tooLarge.push(file.name);
      continue;
    }
    if (files.length >= MAX_OUTGOING_FILES) {
      tooMany = true;
      continue;
    }
    files.push(file);
  }
  return { files, tooLarge, tooMany };
}
