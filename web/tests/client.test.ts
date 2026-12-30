import { describe, it } from 'node:test';
import assert from 'node:assert/strict';

import { ApiError, createApiClient } from '../src/lib/api.ts';
import { deleteUserDatabase, openUserDatabase, purgeAllOtherUserDatabases } from '../src/lib/db.ts';
import { clearSessionStorage, loadSession, saveSession, type StoredSession } from '../src/lib/session.ts';
import { resolveTheme } from '../src/lib/theme.ts';
import { normalizeHandle, validateDisplayName, validateHandle, validatePassword } from '../src/lib/validation.ts';

function makeSession(access = 'tok_old', refresh = 'ref_old'): StoredSession {
  return {
    access_token: access,
    refresh_token: refresh,
    expires_at: Math.floor(Date.now() / 1000) + 1200,
    user: {
      id: 'usr_1',
      handle: 'alice',
      display_name: 'Alice',
      avatar_sha256: null,
      created_at: 1000,
      updated_at: 1000,
    },
    device: {
      id: 'dev_1',
      platform: 'web',
      device_name: 'Test Browser',
      last_sync_seq: 0,
      revoked_at: null,
      last_seen_at: 1000,
      created_at: 1000,
      is_current: true,
    },
  };
}

function makeMemoryStorage(): Storage {
  const map = new Map<string, string>();
  return {
    get length() { return map.size; },
    clear() { map.clear(); },
    getItem(k: string) { return map.get(k) ?? null; },
    key(i: number) { return Array.from(map.keys())[i] ?? null; },
    removeItem(k: string) { map.delete(k); },
    setItem(k: string, v: string) { map.set(k, v); },
  };
}

describe('REST client single-flight refresh & error handling', () => {
  it('deduplicates concurrent 401 refreshes and retries with rotated token', async () => {
    let session: StoredSession | null = makeSession('tok_expired', 'ref_1');
    let refreshCalls = 0;
    let authLostCount = 0;

    const fakeFetch: typeof fetch = async (input, init) => {
      const url = String(input);
      if (url.endsWith('/api/auth/refresh')) {
        refreshCalls += 1;
        await new Promise((r) => setTimeout(r, 15));
        return new Response(
          JSON.stringify({
            access_token: 'tok_new',
            refresh_token: 'ref_2',
            expires_in: 1200,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }

      const authHeader = (init?.headers as Record<string, string> | undefined)?.['Authorization'];
      if (authHeader === 'Bearer tok_expired') {
        return new Response(
          JSON.stringify({ error: { code: 'token_expired', message: 'expired' } }),
          { status: 401, headers: { 'Content-Type': 'application/json' } },
        );
      }
      assert.equal(authHeader, 'Bearer tok_new');

      if (url.endsWith('/api/me')) {
        return new Response(JSON.stringify(session!.user), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/api/devices')) {
        return new Response(JSON.stringify({ devices: [session!.device] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('not found', { status: 404 });
    };

    const api = createApiClient({
      baseUrl: 'http://localhost:9999',
      fetchImpl: fakeFetch,
      getSession: () => session,
      onSessionUpdate: (s) => { session = s; },
      onAuthLost: () => { authLostCount += 1; },
    });

    const [me, devices] = await Promise.all([api.getMe(), api.listDevices()]);
    assert.equal(me.handle, 'alice');
    assert.equal(devices.devices.length, 1);
    assert.equal(refreshCalls, 1, 'refresh must be single-flight across concurrent 401s');
    assert.equal(authLostCount, 0);
    assert.equal(session?.access_token, 'tok_new');
    assert.equal(session?.refresh_token, 'ref_2');
  });

  it('invokes onAuthLost when refresh fails with 401 device_revoked', async () => {
    let session: StoredSession | null = makeSession('tok_bad', 'ref_revoked');
    let lostError: ApiError | null = null;

    const fakeFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url.endsWith('/api/auth/refresh')) {
        return new Response(
          JSON.stringify({ error: { code: 'device_revoked', message: 'device session revoked' } }),
          { status: 401, headers: { 'Content-Type': 'application/json' } },
        );
      }
      return new Response(
        JSON.stringify({ error: { code: 'unauthorized', message: 'invalid token' } }),
        { status: 401, headers: { 'Content-Type': 'application/json' } },
      );
    };

    const api = createApiClient({
      fetchImpl: fakeFetch,
      getSession: () => session,
      onSessionUpdate: (s) => { session = s; },
      onAuthLost: (err) => {
        lostError = err;
        session = null;
      },
    });

    await assert.rejects(() => api.getMe(), (err: unknown) => err instanceof ApiError && err.status === 401);
    assert.equal((lostError as ApiError | null)?.code, 'device_revoked');
    assert.equal(session, null);
  });
});

describe('session, validation, theme & local DB isolation', () => {
  it('saves, loads, and clears session cleanly', () => {
    const storage = makeMemoryStorage();
    const s = makeSession();
    saveSession(s, storage);
    assert.deepEqual(loadSession(storage), s);
    clearSessionStorage(storage);
    assert.equal(loadSession(storage), null);
  });

  it('validates account fields matching server rules', () => {
    assert.equal(normalizeHandle('  Alice_01.a '), 'alice_01.a');
    assert.equal(validateHandle('alice_01.a'), null);
    assert.ok(validateHandle('ab'));
    assert.ok(validateHandle('alice-bob'));
    assert.equal(validateDisplayName('人和用户'), null);
    assert.ok(validateDisplayName('   '));
    assert.equal(validatePassword('12345678'), null);
    assert.ok(validatePassword('short'));
  });

  it('resolves theme preferences accurately', () => {
    assert.equal(resolveTheme('light', true), 'light');
    assert.equal(resolveTheme('dark', false), 'dark');
    assert.equal(resolveTheme('system', true), 'dark');
    assert.equal(resolveTheme('system', false), 'light');
  });

  it('isolates per-user local DB stores and wipes cleanly on teardown', async () => {
    const dbA = await openUserDatabase('user_a');
    await dbA.setMeta('local_sync_seq', 42);
    await dbA.put('drafts', { conv_id: 'c1', text: 'secret draft A', reply_to_id: null, updated_at: 1 });

    const dbB = await openUserDatabase('user_b');
    assert.equal(await dbB.getMeta('local_sync_seq'), undefined);
    assert.equal(await dbB.get('drafts', 'c1'), undefined);
    await dbB.setMeta('local_sync_seq', 7);

    await deleteUserDatabase('user_a');
    const dbAAgain = await openUserDatabase('user_a');
    assert.equal(await dbAAgain.getMeta('local_sync_seq'), undefined);
    assert.equal(await dbB.getMeta('local_sync_seq'), 7);

    await purgeAllOtherUserDatabases('user_b');
    assert.equal(await dbB.getMeta('local_sync_seq'), 7);
    await deleteUserDatabase('user_b');
  });
});
