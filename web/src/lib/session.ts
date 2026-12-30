export type Platform = 'web' | 'android' | 'desktop' | 'cli';

export interface PublicUser {
  id: string;
  handle: string;
  display_name: string;
  avatar_sha256: string | null;
  created_at: number;
  updated_at: number;
}

export interface PublicDevice {
  id: string;
  platform: Platform;
  device_name: string;
  last_sync_seq: number;
  revoked_at: number | null;
  last_seen_at: number;
  created_at: number;
  is_current: boolean;
}

export interface StoredSession {
  access_token: string;
  refresh_token: string;
  expires_at: number; // Unix seconds
  user: PublicUser;
  device: PublicDevice;
}

export const SESSION_STORAGE_KEY = 'renhe-im:session';

export function loadSession(storage: Pick<Storage, 'getItem'> | undefined = defaultStorage()): StoredSession | null {
  if (!storage) return null;
  try {
    const raw = storage.getItem(SESSION_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<StoredSession>;
    if (
      typeof parsed.access_token !== 'string' ||
      typeof parsed.refresh_token !== 'string' ||
      typeof parsed.expires_at !== 'number' ||
      !parsed.user?.id ||
      !parsed.device?.id
    ) {
      return null;
    }
    return parsed as StoredSession;
  } catch {
    return null;
  }
}

export function saveSession(
  session: StoredSession,
  storage: Pick<Storage, 'setItem'> | undefined = defaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(SESSION_STORAGE_KEY, JSON.stringify(session));
  } catch {
    // Ignore storage quota errors.
  }
}

export function clearSessionStorage(
  storage: Pick<Storage, 'removeItem'> | undefined = defaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.removeItem(SESSION_STORAGE_KEY);
  } catch {
    // Ignore storage errors.
  }
}

function defaultStorage(): Storage | undefined {
  try {
    return typeof localStorage !== 'undefined' ? localStorage : undefined;
  } catch {
    return undefined;
  }
}
