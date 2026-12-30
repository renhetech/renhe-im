<script lang="ts">
  import { untrack } from 'svelte';
  import AppShell from './components/AppShell.svelte';
  import AuthView from './components/AuthView.svelte';
  import { createApiClient, type ApiError } from './lib/api.ts';
  import {
    deleteUserDatabase,
    openUserDatabase,
    purgeAllOtherUserDatabases,
    type UserLocalDB,
  } from './lib/db.ts';
  import {
    clearSessionStorage,
    loadSession,
    saveSession,
    type PublicUser,
    type StoredSession,
  } from './lib/session.ts';
  import { purgeNonShellCaches } from './lib/pwa.ts';
  import { getConfiguredServerUrl, setConfiguredServerUrl } from './lib/serverConfig.ts';
  import { ImStore } from './lib/store.svelte.ts';
  import {
    applyThemePreference,
    loadThemePreference,
    watchSystemTheme,
    type ThemePreference,
  } from './lib/theme.ts';

  const baseUrl = getConfiguredServerUrl();

  let themePref = $state<ThemePreference>(loadThemePreference());
  let session = $state<StoredSession | null>(loadSession());
  let authNotice = $state<string | null>(null);
  let activeDb: UserLocalDB | null = null;
  let imStore = $state<ImStore | null>(null);

  const api = createApiClient({
    baseUrl,
    getSession: () => session,
    onSessionUpdate: (updated) => {
      session = updated;
      saveSession(updated);
    },
    onAuthLost: (err: ApiError) => {
      void teardownSession(
        err.code === 'device_revoked'
          ? '当前设备会话已被撤销，请重新登录。'
          : '登录状态已过期，请重新登录。',
      );
    },
  });

  function handleThemeChange(pref: ThemePreference) {
    themePref = pref;
    applyThemePreference(pref);
  }

  async function handleServerUrlChange(rawUrl: string): Promise<string | null> {
    const res = setConfiguredServerUrl(rawUrl);
    if ('error' in res) return res.error;
    if (res.normalized === baseUrl) return null;
    await teardownSession(null);
    window.location.reload();
    return null;
  }

  let initPromise: Promise<UserLocalDB> | null = null;
  let initPromiseUserId: string | null = null;

  async function initUserDb(userId: string): Promise<UserLocalDB> {
    if (activeDb && activeDb.userId === userId) {
      return activeDb;
    }
    if (initPromise && initPromiseUserId === userId) {
      return initPromise;
    }
    initPromiseUserId = userId;
    const p = (async () => {
      await purgeAllOtherUserDatabases(userId);
      const opened = await openUserDatabase(userId);
      activeDb = opened;
      return opened;
    })();
    initPromise = p;
    try {
      return await p;
    } finally {
      if (initPromise === p) {
        initPromise = null;
        initPromiseUserId = null;
      }
    }
  }

  async function handleAuthenticated(next: StoredSession) {
    if (session?.user.id && session.user.id !== next.user.id) {
      await deleteUserDatabase(session.user.id);
      await purgeNonShellCaches();
    }
    session = next;
    saveSession(next);
    authNotice = null;
    await initUserDb(next.user.id);
  }

  function handleUserUpdated(updated: PublicUser) {
    if (!session) return;
    const next: StoredSession = { ...session, user: updated };
    session = next;
    saveSession(next);
    if (imStore) {
      imStore.myAvatarSha256 = updated.avatar_sha256;
    }
  }

  async function teardownSession(notice: string | null = null) {
    const prevUserId = session?.user.id ?? null;
    if (imStore) {
      imStore.destroy();
      imStore = null;
    }
    if (activeDb) {
      activeDb.close();
      activeDb = null;
    }
    session = null;
    clearSessionStorage();
    if (prevUserId) {
      await deleteUserDatabase(prevUserId);
    }
    await purgeAllOtherUserDatabases(null);
    await purgeNonShellCaches();
    authNotice = notice;
  }

  async function handleLogout(notice: string | null = null) {
    if (session && !notice) {
      try {
        await api.logout();
      } catch {
        // Proceed with local teardown even if server session is already gone.
      }
    }
    await teardownSession(notice);
  }

  // Initialize theme and keep in sync with OS changes when set to 'system'.
  $effect(() => {
    applyThemePreference(themePref);
    return watchSystemTheme(() => {});
  });

  const sessionKey = $derived(session ? `${session.user.id}:${session.device.id}` : null);
  let lastInitKey: string | null = null;

  // Open local DB, boot IM store & validate active session once per user/device session.
  $effect(() => {
    const key = sessionKey;
    untrack(() => {
      if (!key) {
        lastInitKey = null;
        if (imStore) {
          imStore.destroy();
          imStore = null;
        }
        return;
      }
      if (key === lastInitKey) return;
      lastInitKey = key;

      if (imStore) {
        imStore.destroy();
        imStore = null;
      }

      const userId = key.split(':')[0]!;
      const store = new ImStore({
        api,
        baseUrl,
        userId,
        getDb: () => activeDb,
        onUserUpdated: handleUserUpdated,
        onKicked: (reason, message) => {
          void teardownSession(
            reason === 'device_revoked'
              ? message || '当前设备会话已被远程撤销，请重新登录。'
              : '会话状态已重置，请重新登录。',
          );
        },
      });
      imStore = store;
      store.myAvatarSha256 = session?.user.avatar_sha256 ?? null;

      void initUserDb(userId)
        .then(() => store.start())
        .catch((err) => {
          console.error('[renhe-im] store boot failed:', err);
        });

      api
        .getMe()
        .then((freshUser) => {
          if (lastInitKey === key) {
            handleUserUpdated(freshUser);
          }
        })
        .catch(() => {
          // Auth failure is handled cleanly by onAuthLost; network errors keep local session.
        });
    });
  });
</script>

{#if session && imStore}
  <AppShell
    {api}
    store={imStore}
    user={session.user}
    currentDeviceId={session.device.id}
    {themePref}
    serverUrl={baseUrl}
    onThemeChange={handleThemeChange}
    onServerUrlChange={handleServerUrlChange}
    onUserUpdated={handleUserUpdated}
    onLogout={handleLogout}
  />
{:else}
  <AuthView
    {api}
    {themePref}
    serverUrl={baseUrl}
    notice={authNotice}
    onThemeChange={handleThemeChange}
    onServerUrlChange={handleServerUrlChange}
    onAuthenticated={handleAuthenticated}
  />
{/if}
