/**
 * PWA Service Worker registration & account-switch cache safety helpers.
 *
 * The Service Worker strictly caches static App Shell assets under `renhe-shell-*`
 * and never intercepts `/api/*` or `/ws`. As defense-in-depth, account teardown
 * removes any unexpected non-shell caches and any stray `/api/` or `/ws` entries.
 */

export const SHELL_CACHE_PREFIX = 'renhe-shell-';

export function registerServiceWorker(enabled = true): void {
  if (!enabled) return;
  if (typeof window === 'undefined' || typeof navigator === 'undefined') return;
  if (!('serviceWorker' in navigator)) return;

  window.addEventListener(
    'load',
    () => {
      navigator.serviceWorker
        .register('/sw.js', { scope: '/' })
        .catch(() => {
          // Non-fatal: app remains fully functional without Service Worker.
        });
    },
    { once: true },
  );
}

/**
 * Defense-in-depth cleanup run on logout / account switch:
 * - Deletes any Cache Storage bucket outside `renhe-shell-*`.
 * - Scrubs any `/api` or `/ws` request entries if one ever appeared inside a shell cache.
 */
export async function purgeNonShellCaches(
  cacheStorage: CacheStorage | undefined = typeof caches !== 'undefined' ? caches : undefined,
): Promise<number> {
  if (!cacheStorage || typeof cacheStorage.keys !== 'function') return 0;

  let removed = 0;
  try {
    const names = await cacheStorage.keys();
    for (const name of names) {
      if (!name.startsWith(SHELL_CACHE_PREFIX)) {
        const deleted = await cacheStorage.delete(name);
        if (deleted) removed += 1;
        continue;
      }
      const cache = await cacheStorage.open(name);
      const requests = await cache.keys();
      for (const req of requests) {
        try {
          const url = new URL(req.url);
          if (
            url.pathname === '/api' ||
            url.pathname.startsWith('/api/') ||
            url.pathname === '/ws' ||
            url.pathname.startsWith('/ws/')
          ) {
            const deleted = await cache.delete(req);
            if (deleted) removed += 1;
          }
        } catch {
          // Ignore malformed request URLs.
        }
      }
    }
  } catch {
    // Ignore restricted Cache Storage environments.
  }
  return removed;
}
