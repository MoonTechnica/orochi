import { AppState } from 'react-native';
import { dropDraftsOf, packDrafts, putDraft, unpackDrafts, type Draft } from '@orochi/core';
import { readKept, writeKept } from '../lib/cache';

/**
 * Unsent text per composer. It is there on coming back to a conversation and after the app was
 * closed: one bounded record on the phone (`packages/core/src/drafts.ts`), never sent anywhere,
 * emptied for a conversation when its message goes and for a desktop when it is removed.
 */
const SLOT = 'orochi.drafts';
let drafts: Draft[] = [];
// Written while the record was still being read: these win over what it held.
const touched = new Set<string>();
let timer: ReturnType<typeof setTimeout> | null = null;

const write = () => {
  if (timer) clearTimeout(timer);
  timer = null;
  void writeKept(SLOT, drafts.length ? packDrafts(drafts) : null, 'document');
};
const soon = () => {
  if (timer) clearTimeout(timer);
  timer = setTimeout(write, 600);
};

/** Resolves once what was kept from the last launch has been read. */
export const draftsLoaded: Promise<void> = readKept(SLOT, 'document').then((raw) => {
  const kept = unpackDrafts(raw).filter((draft) => !touched.has(draft.key));
  drafts = [...drafts, ...kept];
});

// A draft typed a moment before the app is put away is written before it can be lost.
AppState.addEventListener('change', (state) => {
  if (state !== 'active' && timer) write();
});

export const getDraft = (key: string | undefined): string =>
  key ? (drafts.find((draft) => draft.key === key)?.text ?? '') : '';

export function setDraft(key: string | undefined, text: string) {
  if (!key || getDraft(key) === text) return;
  touched.add(key);
  drafts = putDraft(drafts, key, text, Date.now());
  soon();
}

/** What was being written to a desktop goes with it. */
export function forgetDrafts(machineKey: string) {
  void draftsLoaded.then(() => {
    drafts = dropDraftsOf(drafts, machineKey);
    write();
  });
}
