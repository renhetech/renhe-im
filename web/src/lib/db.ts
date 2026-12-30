/**
 * Local-first IndexedDB database shell keyed per user_id.
 * Object stores: conversations, messages, meta, drafts, outbox.
 * Closing and deleting a user's database on logout/account switch guarantees
 * zero cross-account state leakage.
 */

import type { PublicUser } from './session.ts';
import type { MemberRole } from './types.ts';

export const DB_PREFIX = 'renhe-im:';
export const DB_VERSION = 1;
export const STORE_NAMES = ['conversations', 'messages', 'meta', 'drafts', 'outbox'] as const;
export type StoreName = (typeof STORE_NAMES)[number];

export interface ConversationRecord {
  id: string;
  kind: 'direct' | 'group';
  title: string;
  avatar_sha256: string | null;
  owner_id?: string | null;
  role?: MemberRole;
  peer?: PublicUser | null;
  peer_remark?: string | null;
  pinned: boolean;
  muted: boolean;
  unread_count: number;
  last_seq: number;
  last_read_seq: number;
  last_msg_preview: string;
  last_msg_at: number;
  updated_at: number;
}

export interface MessageRecord {
  id: string;
  conv_id: string;
  conv_seq: number;
  sender_id: string;
  client_msg_id: string;
  msg_type: string;
  content: string;
  media_sha256: string | null;
  media_meta_json: string | null;
  reply_to_id: string | null;
  reply_snapshot_json: string | null;
  recalled_at: number | null;
  recalled_by: string | null;
  created_at: number;
}

export interface MetaRecord {
  key: string;
  value: unknown;
}

export interface DraftRecord {
  conv_id: string;
  text: string;
  reply_to_id: string | null;
  updated_at: number;
}

export interface OutboxRecord {
  client_msg_id: string;
  conv_id: string;
  msg_type: string;
  content: string;
  media_sha256: string | null;
  media_meta_json: string | null;
  reply_to_id: string | null;
  status: 'pending' | 'sending' | 'failed';
  attempts: number;
  created_at: number;
}

export interface UserLocalDB {
  readonly userId: string;
  readonly dbName: string;
  readonly isMemoryFallback: boolean;
  put<T>(store: StoreName, value: T): Promise<void>;
  putMany<T>(store: StoreName, values: T[]): Promise<void>;
  get<T>(store: StoreName, key: IDBValidKey): Promise<T | undefined>;
  delete(store: StoreName, key: IDBValidKey): Promise<void>;
  getAll<T>(store: StoreName): Promise<T[]>;
  getMessagesByConv(convId: string): Promise<MessageRecord[]>;
  clear(store: StoreName): Promise<void>;
  setMeta(key: string, value: unknown): Promise<void>;
  getMeta<T = unknown>(key: string): Promise<T | undefined>;
  close(): void;
}

const openHandles = new Map<string, IDBDatabase>();
const memoryDbs = new Map<string, Map<StoreName, Map<string, unknown>>>();

export function userDbName(userId: string): string {
  return `${DB_PREFIX}${userId}`;
}

function keyPathFor(store: StoreName): string {
  switch (store) {
    case 'meta': return 'key';
    case 'drafts': return 'conv_id';
    case 'outbox': return 'client_msg_id';
    case 'conversations':
    case 'messages':
      return 'id';
  }
}

function createMemoryDb(userId: string): UserLocalDB {
  const name = userDbName(userId);
  let stores = memoryDbs.get(name);
  if (!stores) {
    stores = new Map();
    for (const s of STORE_NAMES) {
      stores.set(s, new Map());
    }
    memoryDbs.set(name, stores);
  }
  const activeStores = stores;

  return {
    userId,
    dbName: name,
    isMemoryFallback: true,
    async put<T>(store: StoreName, value: T): Promise<void> {
      const kp = keyPathFor(store);
      const rawKey = (value as Record<string, unknown>)[kp];
      if (rawKey === undefined) {
        throw new Error(`missing key path "${kp}" on record for store "${store}"`);
      }
      activeStores.get(store)!.set(String(rawKey), structuredClone(value));
    },
    async putMany<T>(store: StoreName, values: T[]): Promise<void> {
      const kp = keyPathFor(store);
      const target = activeStores.get(store)!;
      for (const value of values) {
        const rawKey = (value as Record<string, unknown>)[kp];
        if (rawKey === undefined) {
          throw new Error(`missing key path "${kp}" on record for store "${store}"`);
        }
        target.set(String(rawKey), structuredClone(value));
      }
    },
    async get<T>(store: StoreName, key: IDBValidKey): Promise<T | undefined> {
      const v = activeStores.get(store)!.get(String(key));
      return v === undefined ? undefined : (structuredClone(v) as T);
    },
    async delete(store: StoreName, key: IDBValidKey): Promise<void> {
      activeStores.get(store)!.delete(String(key));
    },
    async getAll<T>(store: StoreName): Promise<T[]> {
      return Array.from(activeStores.get(store)!.values()).map((v) => structuredClone(v) as T);
    },
    async getMessagesByConv(convId: string): Promise<MessageRecord[]> {
      return Array.from(activeStores.get('messages')!.values())
        .map((v) => structuredClone(v) as MessageRecord)
        .filter((m) => m.conv_id === convId)
        .sort((a, b) => a.conv_seq - b.conv_seq);
    },
    async clear(store: StoreName): Promise<void> {
      activeStores.get(store)!.clear();
    },
    async setMeta(key: string, value: unknown): Promise<void> {
      activeStores.get('meta')!.set(key, { key, value: structuredClone(value) });
    },
    async getMeta<T = unknown>(key: string): Promise<T | undefined> {
      const rec = activeStores.get('meta')!.get(key) as MetaRecord | undefined;
      return rec ? (structuredClone(rec.value) as T) : undefined;
    },
    close(): void {
      // Nothing to close for in-memory fallback.
    },
  };
}

function requestToPromise<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error('IndexedDB request failed'));
  });
}

function txDone(tx: IDBTransaction): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error('IndexedDB transaction failed'));
    tx.onabort = () => reject(tx.error ?? new Error('IndexedDB transaction aborted'));
  });
}

export async function openUserDatabase(userId: string): Promise<UserLocalDB> {
  const name = userDbName(userId);
  if (typeof indexedDB === 'undefined') {
    return createMemoryDb(userId);
  }

  let db = openHandles.get(name);
  if (!db) {
    db = await new Promise<IDBDatabase>((resolve, reject) => {
      const req = indexedDB.open(name, DB_VERSION);
      req.onupgradeneeded = () => {
        const database = req.result;
        if (!database.objectStoreNames.contains('conversations')) {
          const convStore = database.createObjectStore('conversations', { keyPath: 'id' });
          convStore.createIndex('by_updated', 'updated_at', { unique: false });
        }
        if (!database.objectStoreNames.contains('messages')) {
          const msgStore = database.createObjectStore('messages', { keyPath: 'id' });
          msgStore.createIndex('by_conv_seq', ['conv_id', 'conv_seq'], { unique: false });
          msgStore.createIndex('by_client_msg_id', 'client_msg_id', { unique: false });
        }
        if (!database.objectStoreNames.contains('meta')) {
          database.createObjectStore('meta', { keyPath: 'key' });
        }
        if (!database.objectStoreNames.contains('drafts')) {
          database.createObjectStore('drafts', { keyPath: 'conv_id' });
        }
        if (!database.objectStoreNames.contains('outbox')) {
          const outboxStore = database.createObjectStore('outbox', { keyPath: 'client_msg_id' });
          outboxStore.createIndex('by_created', 'created_at', { unique: false });
        }
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error ?? new Error(`failed to open IndexedDB ${name}`));
    });
    db.onversionchange = () => {
      db?.close();
      openHandles.delete(name);
    };
    openHandles.set(name, db);
  }

  const handle = db;
  const api: UserLocalDB = {
    userId,
    dbName: name,
    isMemoryFallback: false,
    async put<T>(store: StoreName, value: T): Promise<void> {
      const tx = handle.transaction(store, 'readwrite');
      tx.objectStore(store).put(value);
      await txDone(tx);
    },
    async putMany<T>(store: StoreName, values: T[]): Promise<void> {
      if (values.length === 0) return;
      const tx = handle.transaction(store, 'readwrite');
      const obj = tx.objectStore(store);
      for (const value of values) {
        obj.put(value);
      }
      await txDone(tx);
    },
    async get<T>(store: StoreName, key: IDBValidKey): Promise<T | undefined> {
      const tx = handle.transaction(store, 'readonly');
      return requestToPromise<T | undefined>(tx.objectStore(store).get(key));
    },
    async delete(store: StoreName, key: IDBValidKey): Promise<void> {
      const tx = handle.transaction(store, 'readwrite');
      tx.objectStore(store).delete(key);
      await txDone(tx);
    },
    async getAll<T>(store: StoreName): Promise<T[]> {
      const tx = handle.transaction(store, 'readonly');
      return requestToPromise<T[]>(tx.objectStore(store).getAll());
    },
    async getMessagesByConv(convId: string): Promise<MessageRecord[]> {
      const tx = handle.transaction('messages', 'readonly');
      const store = tx.objectStore('messages');
      const idx = store.index('by_conv_seq');
      const range = IDBKeyRange.bound([convId, 0], [convId, Number.MAX_SAFE_INTEGER]);
      return requestToPromise<MessageRecord[]>(idx.getAll(range));
    },
    async clear(store: StoreName): Promise<void> {
      const tx = handle.transaction(store, 'readwrite');
      tx.objectStore(store).clear();
      await txDone(tx);
    },
    async setMeta(key: string, value: unknown): Promise<void> {
      await api.put<MetaRecord>('meta', { key, value });
    },
    async getMeta<T = unknown>(key: string): Promise<T | undefined> {
      const rec = await api.get<MetaRecord>('meta', key);
      return rec?.value as T | undefined;
    },
    close(): void {
      if (openHandles.get(name) === handle) {
        handle.close();
        openHandles.delete(name);
      }
    },
  };
  return api;
}

export async function deleteUserDatabase(userId: string): Promise<void> {
  const name = userDbName(userId);
  const existing = openHandles.get(name);
  if (existing) {
    existing.close();
    openHandles.delete(name);
  }
  memoryDbs.delete(name);

  if (typeof indexedDB === 'undefined') {
    return;
  }

  await new Promise<void>((resolve) => {
    const req = indexedDB.deleteDatabase(name);
    req.onsuccess = () => resolve();
    req.onerror = () => resolve();
    req.onblocked = () => resolve();
  });
}

export async function purgeAllOtherUserDatabases(activeUserId: string | null): Promise<void> {
  const keepName = activeUserId ? userDbName(activeUserId) : null;
  for (const [name, handle] of openHandles.entries()) {
    if (name !== keepName) {
      handle.close();
      openHandles.delete(name);
    }
  }
  for (const name of Array.from(memoryDbs.keys())) {
    if (name !== keepName) {
      memoryDbs.delete(name);
    }
  }

  if (typeof indexedDB === 'undefined' || typeof indexedDB.databases !== 'function') {
    return;
  }
  try {
    const dbs = await indexedDB.databases();
    const targets = dbs
      .map((d) => d.name)
      .filter((n): n is string => Boolean(n && n.startsWith(DB_PREFIX) && n !== keepName));
    await Promise.all(
      targets.map(
        (name) =>
          new Promise<void>((resolve) => {
            const req = indexedDB.deleteDatabase(name);
            req.onsuccess = () => resolve();
            req.onerror = () => resolve();
            req.onblocked = () => resolve();
          }),
      ),
    );
  } catch {
    // Ignore browsers blocking database enumeration.
  }
}
