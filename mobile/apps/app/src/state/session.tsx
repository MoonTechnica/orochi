import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { AppState, Platform } from 'react-native';
import { RemoteClient, RemoteError, api, baseUrl, type Api } from '@orochi/protocol';
import {
  LEGACY_KEY,
  META_KEY,
  active as activeOf,
  emptyStore,
  fromStorage,
  markRepair,
  migrateLegacy,
  remove as removeFrom,
  rename as renameIn,
  setActive,
  toStorage,
  tokenKey,
  upsertPaired,
  type Incoming,
  type Machine,
  type MachineStore,
  type Upserted,
} from '@orochi/core';
import { titleIn } from '@orochi/core';
import { forgetConversations, writeLastKnown } from '../lib/cache';
import { forgetDrafts } from './drafts';
import { forgetTabs } from './tabs';
import { getSecret, setSecret } from '../lib/storage';
import {
  AI_SHARING_DETAIL,
  AI_SHARING_TITLE,
  aiSharingKey,
  canPairWithHost,
  confirmPrivacyChoice,
  needsAiSharingPermission,
} from '../lib/privacy';
import { usePrefs } from './prefs';

interface SessionValue {
  ready: boolean;
  machines: Machine[];
  /** The name to show for a machine: two with one name are told apart by their address. */
  titleOf(m: Machine): string;
  /** The machine every screen reads; null while none is paired. */
  active: Machine | null;
  /** Kept for screens that only need the active machine's address and name. */
  paired: Machine | null;
  client: RemoteClient | null;
  api: Api | null;
  apiFor(key: string): Api | null;
  revokeAiSharing(): Promise<void>;
  /** Records a pairing: updates the known machine or adds one (and activates the first). */
  pair(next: Incoming, replaceKey?: string): Promise<Upserted>;
  switchTo(key: string): Promise<void>;
  rename(key: string, label: string): Promise<void>;
  remove(key: string): Promise<void>;
  /** A 401 from `key` (default: the active machine): that machine alone needs pairing again. */
  revoked(key?: string): Promise<void>;
}

const Ctx = createContext<SessionValue | null>(null);
const REMOVALS_KEY = 'orochi.push-removals';
type PushRemoval = Pick<Machine, 'host' | 'port' | 'token'>;
const newKey = () => `m${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

async function loadStore(): Promise<MachineStore> {
  const meta = await getSecret(META_KEY);
  if (meta) {
    let keys: string[] = [];
    try {
      keys = (JSON.parse(meta).machines ?? []).map((m: { key: string }) => m.key);
    } catch {
      /* fromStorage treats a damaged record as empty */
    }
    const tokens: Record<string, string | null> = {};
    for (const k of keys) tokens[tokenKey(k)] = await getSecret(tokenKey(k));
    return fromStorage(meta, (slot) => tokens[slot] ?? null);
  }
  // One machine, as earlier versions kept it: carried over without a re-pair.
  const migrated = migrateLegacy(await getSecret(LEGACY_KEY), Date.now(), newKey);
  if (!migrated) return emptyStore();
  await persist(emptyStore(), migrated);
  await setSecret(LEGACY_KEY, null);
  return migrated;
}

async function persist(before: MachineStore, after: MachineStore) {
  const { meta, tokens } = toStorage(after);
  for (const [slot, token] of Object.entries(tokens)) await setSecret(slot, token);
  for (const gone of before.machines)
    if (!after.machines.some((m) => m.key === gone.key)) await setSecret(tokenKey(gone.key), null);
  await setSecret(META_KEY, meta);
}

export function SessionProvider({ children }: { children: React.ReactNode }) {
  const { t } = usePrefs();
  const [ready, setReady] = useState(false);
  const [store, setStoreState] = useState<MachineStore>(emptyStore());
  const ref = useRef<MachineStore>(store);

  useEffect(() => {
    loadStore().then((saved) => {
      const loaded = {
        ...saved,
        machines: saved.machines.map((m) =>
          canPairWithHost(m.host) ? m : { ...m, needsRepair: true },
        ),
      };
      ref.current = loaded;
      setStoreState(loaded);
      setReady(true);
    });
  }, []);

  const update = useCallback(async (change: (s: MachineStore) => MachineStore) => {
    const before = ref.current;
    const after = change(before);
    if (after === before) return;
    ref.current = after;
    setStoreState(after);
    await persist(before, after);
  }, []);

  const active = activeOf(store);
  const sharingPrompts = useRef(new Map<string, Promise<boolean>>());
  const askToShare = useCallback(
    async (key: string) => {
      const slot = aiSharingKey(key);
      if ((await getSecret(slot)) === 'allowed') return;
      let pending = sharingPrompts.current.get(key);
      if (!pending) {
        pending = confirmPrivacyChoice(
          t(AI_SHARING_TITLE),
          t(AI_SHARING_DETAIL),
          t('Cancel'),
          t('Allow sharing'),
        )
          .then(async (allowed) => {
            if (allowed) await setSecret(slot, 'allowed');
            return allowed;
          })
          .finally(() => sharingPrompts.current.delete(key));
        sharingPrompts.current.set(key, pending);
      }
      if (!(await pending)) throw new Error(t('Sharing was declined. This request was not sent.'));
    },
    [t],
  );
  const makeClient = useCallback(
    (machine: Machine) =>
      new RemoteClient({
        base: baseUrl(machine.host, machine.port),
        token: machine.token,
        beforeRpc: async (command, args) => {
          if (needsAiSharingPermission(command, args)) await askToShare(machine.key);
        },
      }),
    [askToShare],
  );
  // A new client only when the machine's address or token changes, never for a label.
  const client = useMemo(
    () => (active && !active.needsRepair ? makeClient(active) : null),
    [active?.key, active?.host, active?.port, active?.token, active?.needsRepair, makeClient], // eslint-disable-line react-hooks/exhaustive-deps
  );
  const apis = useMemo(() => (client ? api(client) : null), [client]);
  const apiFor = useCallback(
    (key: string) => {
      const machine = ref.current.machines.find((m) => m.key === key && !m.needsRepair);
      return machine ? api(makeClient(machine)) : null;
    },
    [makeClient],
  );
  const revokeAiSharing = useCallback(async () => {
    const key = ref.current.activeKey;
    if (!key) return;
    await sharingPrompts.current.get(key)?.catch(() => {});
    await setSecret(aiSharingKey(key), null, { required: true });
  }, []);

  const pair = useCallback(
    async (next: Incoming, replaceKey?: string) => {
      if (!canPairWithHost(next.host))
        throw new Error(t('Use the secure pairing code from Orochi Desktop.'));
      const result = upsertPaired(ref.current, next, Date.now(), newKey, replaceKey);
      await setSecret(aiSharingKey(result.machine.key), null);
      await update(() => result.store);
      return result;
    },
    [t, update],
  );
  const switchTo = useCallback(
    (key: string) => update((s) => setActive(s, key, Date.now())),
    [update],
  );
  const rename = useCallback(
    (key: string, label: string) => update((s) => renameIn(s, key, label)),
    [update],
  );
  // Keep revoked destinations just long enough to tell an offline host to stop pushing.
  // This queue is separate from the currently paired machines and lives in secure storage.
  const removalSync = useRef(Promise.resolve());
  const syncRemovedPush = useCallback((machine?: PushRemoval) => {
    removalSync.current = removalSync.current
      .catch(() => {})
      .then(async () => {
        const pending: PushRemoval[] = JSON.parse((await getSecret(REMOVALS_KEY)) || '[]');
        if (machine && !pending.some((item) => item.token === machine.token)) {
          pending.push({ host: machine.host, port: machine.port, token: machine.token });
          await setSecret(REMOVALS_KEY, JSON.stringify(pending));
        }
        if (!pending.length) return;
        const remaining = await Promise.all(
          pending.map(async (item) => {
            if (!canPairWithHost(item.host)) return null;
            try {
              await RemoteClient.for(item.host, item.port, item.token, {
                timeoutMs: 5000,
              }).unpair();
              return null;
            } catch (error) {
              return error instanceof RemoteError && [401, 404, 405].includes(error.status)
                ? null
                : item;
            }
          }),
        );
        const retry = remaining.filter(Boolean);
        await setSecret(REMOVALS_KEY, retry.length ? JSON.stringify(retry) : null);
      });
    return removalSync.current;
  }, []);
  useEffect(() => {
    if (!ready) return;
    const sync = () => void syncRemovedPush().catch(() => {});
    sync();
    const app = AppState.addEventListener('change', (state) => {
      if (state === 'active') sync();
    });
    const timer = setInterval(sync, 60000);
    return () => {
      clearInterval(timer);
      app.remove();
    };
  }, [ready, syncRemovedPush]);
  const remove = useCallback(
    async (key: string) => {
      const machine = ref.current.machines.find((item) => item.key === key);
      await update((s) => removeFrom(s, key));
      // Nothing a desktop said stays on the phone once it is gone.
      await writeLastKnown(key, null);
      await forgetConversations(key);
      await forgetTabs(key);
      await setSecret(aiSharingKey(key), null);
      forgetDrafts(key);
      if (machine) void syncRemovedPush(machine).catch(() => {});
    },
    [update, syncRemovedPush],
  );
  const revoked = useCallback(
    (key?: string) => {
      const target = key ?? ref.current.activeKey;
      if (!target) return Promise.resolve();
      // The desktop took this phone's access back: what it had said goes with it.
      void writeLastKnown(target, null);
      void forgetConversations(target);
      void forgetTabs(target);
      forgetDrafts(target);
      return update((s) => markRepair(s, target));
    },
    [update],
  );

  const value = useMemo<SessionValue>(
    () => ({
      ready,
      machines: store.machines,
      titleOf: (m: Machine) => titleIn(store, m),
      active,
      paired: active,
      client,
      api: apis,
      apiFor,
      revokeAiSharing,
      pair,
      switchTo,
      rename,
      remove,
      revoked,
    }),
    [
      ready,
      store,
      active,
      client,
      apis,
      apiFor,
      revokeAiSharing,
      pair,
      switchTo,
      rename,
      remove,
      revoked,
    ],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useSession(): SessionValue {
  const v = useContext(Ctx);
  if (!v) throw new Error('SessionProvider missing');
  return v;
}

const INSTALL_KEY = 'orochi.install';

/** A random id for this install, kept in the secure store: pairing again replaces the old row. */
export async function installId(): Promise<string> {
  const had = await getSecret(INSTALL_KEY);
  if (had) return had;
  const bytes = new Uint8Array(16);
  const c = (globalThis as { crypto?: { getRandomValues?: (a: Uint8Array) => void } }).crypto;
  if (c?.getRandomValues) c.getRandomValues(bytes);
  else for (let i = 0; i < 16; i++) bytes[i] = Math.floor(Math.random() * 256);
  const id = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  await setSecret(INSTALL_KEY, id);
  return id;
}

export const deviceName = () =>
  Platform.OS === 'ios' ? 'iPhone' : Platform.OS === 'android' ? 'Android phone' : 'Browser';
