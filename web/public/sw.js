/*
 * renhe-im Service Worker (static App Shell only)
 *
 * Security invariant:
 * - NEVER intercept, cache, or serve `/api/*` or `/ws` (or `/ws/*`) responses.
 * - NEVER cache any request carrying an `Authorization` header, `Upgrade: websocket`,
 *   or `cache: 'no-store'`.
 * - NEVER cache `/sw.js` itself.
 * - Guarantees zero cross-account leakage of authenticated API JSON or private media.
 */

const SHELL_CACHE_PREFIX = 'renhe-shell-';
const SHELL_CACHE_NAME = `${SHELL_CACHE_PREFIX}v1`;

const PRECACHE_URLS = [
  '/',
  '/index.html',
  '/manifest.webmanifest',
  '/icons/icon.svg',
  '/icons/icon-192.png',
  '/icons/icon-512.png',
];

function shouldBypass(request, origin) {
  if (!request || request.method !== 'GET') return true;

  let url;
  try {
    url = new URL(request.url);
  } catch {
    return true;
  }

  // Only handle same-origin HTTP(S) static assets.
  if (url.origin !== origin) return true;
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return true;

  const path = url.pathname;
  // Strictly bypass API, WebSocket, and the Service Worker script itself.
  if (path === '/api' || path.startsWith('/api/')) return true;
  if (path === '/ws' || path.startsWith('/ws/')) return true;
  if (path === '/sw.js') return true;

  // Defense-in-depth: bypass authenticated, upgrade, or explicit no-store requests.
  if (request.cache === 'no-store') return true;
  if (request.headers && typeof request.headers.get === 'function') {
    if (request.headers.get('authorization')) return true;
    const upgrade = request.headers.get('upgrade');
    if (upgrade && upgrade.toLowerCase() === 'websocket') return true;
  }

  return false;
}

function isCacheableStaticAsset(pathname) {
  return (
    pathname.startsWith('/assets/') ||
    pathname.startsWith('/icons/') ||
    pathname === '/manifest.webmanifest'
  );
}

function isSafeToCacheResponse(response) {
  if (!response || !response.ok || response.status !== 200) return false;
  if (response.type && response.type !== 'basic' && response.type !== 'default') return false;
  const cc = response.headers && typeof response.headers.get === 'function'
    ? response.headers.get('cache-control') || ''
    : '';
  if (/no-store|private/i.test(cc)) return false;
  return true;
}

function storeInShellCache(event, key, response) {
  if (!isSafeToCacheResponse(response)) return;
  const copy = response.clone();
  const writePromise = caches
    .open(SHELL_CACHE_NAME)
    .then((cache) => cache.put(key, copy))
    .catch(() => {});
  if (typeof event.waitUntil === 'function') {
    event.waitUntil(writePromise);
  }
}

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches
      .open(SHELL_CACHE_NAME)
      .then((cache) => cache.addAll(PRECACHE_URLS))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((key) => key !== SHELL_CACHE_NAME)
            .map((key) => caches.delete(key)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener('message', (event) => {
  const data = event.data;
  if (!data || typeof data !== 'object') return;
  if (data.type === 'SKIP_WAITING') {
    self.skipWaiting();
  }
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  const origin = self.location.origin;

  // Hard bypass: let the browser network stack handle directly without touching caches.
  if (shouldBypass(request, origin)) {
    return;
  }

  const url = new URL(request.url);
  const path = url.pathname;

  // Navigation requests (SPA routes): network-first, fallback to cached index.html.
  if (request.mode === 'navigate') {
    event.respondWith(
      fetch(request)
        .then((response) => {
          storeInShellCache(event, '/index.html', response);
          return response;
        })
        .catch(async () => {
          const cached = await caches.match('/index.html');
          if (cached) return cached;
          return Response.error();
        }),
    );
    return;
  }

  // Only cache known static App Shell assets.
  if (!isCacheableStaticAsset(path)) {
    return;
  }

  // Hashed Vite bundles under /assets/: cache-first (immutable).
  if (path.startsWith('/assets/')) {
    event.respondWith(
      caches.match(request).then((cached) => {
        if (cached) return cached;
        return fetch(request).then((response) => {
          storeInShellCache(event, request, response);
          return response;
        });
      }),
    );
    return;
  }

  // Icons & manifest: network-first with cached fallback.
  event.respondWith(
    fetch(request)
      .then((response) => {
        storeInShellCache(event, request, response);
        return response;
      })
      .catch(async () => {
        const cached = await caches.match(request);
        if (cached) return cached;
        return Response.error();
      }),
  );
});
