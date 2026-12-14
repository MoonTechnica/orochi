import { Platform } from 'react-native';
import { File, Paths } from 'expo-file-system';
import {
  CONVERSATION_INDEX,
  cacheSlot,
  conversationSlot,
  dropConversationsOf,
  keepConversation,
  unpackConversationIndex,
  type KeptConversation,
} from '@orochi/core';

// What a desktop last said is not a secret the keychain should hold (and is too large for it):
// it lives in the app's cache directory, which the system may clear, and in localStorage on the
// web build. What the person was writing is kept in the documents directory instead, which the
// system does not clear. A read or write that fails is a miss, never an error.
type Where = 'cache' | 'document';
const fileOf = (slot: string, where: Where) =>
  new File(
    where === 'cache' ? Paths.cache : Paths.document,
    `${slot.replace(/[^\w.-]+/g, '_')}.json`,
  );

export async function readKept(slot: string, where: Where = 'cache'): Promise<string | null> {
  try {
    if (Platform.OS === 'web') return globalThis.localStorage?.getItem(slot) ?? null;
    const file = fileOf(slot, where);
    return file.exists ? await file.text() : null;
  } catch {
    return null;
  }
}

export async function writeKept(
  slot: string,
  text: string | null,
  where: Where = 'cache',
): Promise<void> {
  try {
    if (Platform.OS === 'web') {
      if (text === null) globalThis.localStorage?.removeItem(slot);
      else globalThis.localStorage?.setItem(slot, text);
      return;
    }
    const file = fileOf(slot, where);
    if (text === null) {
      if (file.exists) file.delete();
      return;
    }
    if (!file.exists) file.create({ overwrite: true });
    await file.write(text);
  } catch {
    /* the next launch starts without it */
  }
}

export const readLastKnown = (machineKey: string) => readKept(cacheSlot(machineKey));
export const writeLastKnown = (machineKey: string, text: string | null) =>
  writeKept(cacheSlot(machineKey), text);

// One writer at a time: the index is read, changed and written back.
let turn: Promise<unknown> = Promise.resolve();
const inTurn = <T>(work: () => Promise<T>): Promise<T> => {
  const next = turn.then(work, work);
  turn = next.catch(() => {});
  return next;
};
const readIndex = async () => unpackConversationIndex(await readKept(CONVERSATION_INDEX));
const settle = async (index: KeptConversation[], dropped: KeptConversation[]) => {
  await writeKept(CONVERSATION_INDEX, index.length ? JSON.stringify(index) : null);
  for (const gone of dropped) await writeKept(conversationSlot(gone.machine, gone.thread), null);
};

export const readConversation = (machineKey: string, thread: string) =>
  readKept(conversationSlot(machineKey, thread));

/** Keeps a conversation as it was just read, and lets go of the least recently opened. */
export const writeConversation = (machineKey: string, thread: string, text: string) =>
  inTurn(async () => {
    await writeKept(conversationSlot(machineKey, thread), text);
    const kept = keepConversation(await readIndex(), machineKey, thread, Date.now());
    await settle(kept.index, kept.dropped);
  });

/** Nothing a desktop's conversations said stays once it is gone. */
export const forgetConversations = (machineKey: string) =>
  inTurn(async () => {
    const left = dropConversationsOf(await readIndex(), machineKey);
    await settle(left.index, left.dropped);
  });
