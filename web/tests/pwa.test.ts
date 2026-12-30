import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { purgeNonShellCaches, SHELL_CACHE_PREFIX } from '../src/lib/pwa.ts';

const webRoot = path.resolve(import.meta.dirname, '..');
const publicDir = path.join(webRoot, 'public');

interface MockCacheEntry {
  req: Request;
  res: Response;
}

class MockCache {
  readonly entries = new Map<string, MockCacheEntry>();

  private keyOf(input: RequestInfo | URL): string {
    if (typeof input === 'string') return input;
    if (input instanceof URL) return input.href;
    return input.url;
  }

  async addAll(urls: string[]): Promise<void> {
    for (const url of urls) {
      const abs = url.startsWith('http') ? url : `https://renhe.local${url}`;
      this.entries.set(abs, {
        req: new Request(abs),
        res: new Response(`shell:${url}`, {
          status: 200,
          headers: { 'content-type': 'text/plain' },
        }),
      });
    }
  }

  async put(input: RequestInfo | URL, res: Response): Promise<void> {
    const abs = this.keyOf(input);
    const req = input instanceof Request ? input : new Request(abs);
    this.entries.set(abs, { req, res: res.clone() });
  }

  async match(input: RequestInfo | URL): Promise<Response | undefined> {
    const raw = this.keyOf(input);
    const abs = raw.startsWith('http') ? raw : `https://renhe.local${raw}`;
    return this.entries.get(abs)?.res.clone();
  }

  async keys(): Promise<readonly Request[]> {
    return Array.from(this.entries.values()).map((e) => e.req);
  }

  async delete(input: RequestInfo | URL): Promise<boolean> {
    const raw = this.keyOf(input);
    const abs = raw.startsWith('http') ? raw : `https://renhe.local${raw}`;
    return this.entries.delete(abs);
  }
}

class MockCacheStorage {
  readonly stores = new Map<string, MockCache>();

  async open(name: string): Promise<MockCache> {
    let c = this.stores.get(name);
    if (!c) {
      c = new MockCache();
      this.stores.set(name, c);
    }
    return c;
  }

  async keys(): Promise<string[]> {
    return Array.from(this.stores.keys());
  }

  async delete(name: string): Promise<boolean> {
    return this.stores.delete(name);
  }

  async match(input: RequestInfo | URL): Promise<Response | undefined> {
    for (const cache of this.stores.values()) {
      const hit = await cache.match(input);
      if (hit) return hit;
    }
    return undefined;
  }
}

function loadServiceWorkerHarness(
  origin = 'https://renhe.local',
  fetchHandler: (req: Request) => Promise<Response> = async (req) =>
    new Response(`network:${req.url}`, { status: 200 }),
) {
  const swSource = fs.readFileSync(path.join(publicDir, 'sw.js'), 'utf8');
  const listeners = new Map<string, Array<(event: unknown) => void>>();
  const cacheStorage = new MockCacheStorage();
  let skipWaitingCalled = false;
  let claimCalled = false;

  const selfMock = {
    location: { origin },
    addEventListener(type: string, cb: (event: unknown) => void) {
      const arr = listeners.get(type) ?? [];
      arr.push(cb);
      listeners.set(type, arr);
    },
    skipWaiting() {
      skipWaitingCalled = true;
      return Promise.resolve();
    },
    clients: {
      claim() {
        claimCalled = true;
        return Promise.resolve();
      },
    },
  };

  const sandbox = {
    self: selfMock,
    caches: cacheStorage,
    fetch: fetchHandler,
    URL,
    Request,
    Response,
    Headers,
    Promise,
    console,
  };
  vm.runInNewContext(swSource, sandbox, { filename: 'sw.js' });

  async function dispatchLifecycle(type: 'install' | 'activate') {
    const waits: Promise<unknown>[] = [];
    for (const cb of listeners.get(type) ?? []) {
      cb({ waitUntil: (p: Promise<unknown>) => waits.push(p) });
    }
    await Promise.all(waits);
  }

  function dispatchFetch(req: Request): {
    intercepted: boolean;
    response?: Promise<Response>;
    settled: () => Promise<void>;
  } {
    let response: Promise<Response> | undefined;
    const waits: Promise<unknown>[] = [];
    for (const cb of listeners.get('fetch') ?? []) {
      cb({
        request: req,
        respondWith: (p: Promise<Response>) => {
          response = p;
        },
        waitUntil: (p: Promise<unknown>) => {
          waits.push(p);
        },
      });
    }
    return {
      intercepted: response !== undefined,
      response,
      settled: async () => {
        if (response) await response;
        await Promise.all(waits);
      },
    };
  }

  return {
    cacheStorage,
    dispatchLifecycle,
    dispatchFetch,
    get skipWaitingCalled() {
      return skipWaitingCalled;
    },
    get claimCalled() {
      return claimCalled;
    },
  };
}

describe('PWA manifest & original icons', () => {
  it('ships valid manifest.webmanifest and real PNG/SVG icons', () => {
    const manifestPath = path.join(publicDir, 'manifest.webmanifest');
    const raw = fs.readFileSync(manifestPath, 'utf8');
    const manifest = JSON.parse(raw) as {
      name: string;
      short_name: string;
      start_url: string;
      display: string;
      theme_color: string;
      background_color: string;
      icons: Array<{ src: string; sizes: string; type: string; purpose?: string }>;
    };

    assert.ok(manifest.name.includes('renhe-im'));
    assert.equal(manifest.start_url, '/');
    assert.equal(manifest.display, 'standalone');
    assert.match(manifest.theme_color, /^#[0-9A-Fa-f]{6}$/);
    assert.match(manifest.background_color, /^#[0-9A-Fa-f]{6}$/);
    assert.ok(manifest.icons.length >= 4);

    for (const icon of manifest.icons) {
      const iconPath = path.join(publicDir, icon.src.replace(/^\//, ''));
      assert.ok(fs.existsSync(iconPath), `missing icon ${iconPath}`);
      const buf = fs.readFileSync(iconPath);
      if (icon.type === 'image/png') {
        // Verify PNG magic signature and IHDR dimensions.
        assert.deepEqual(Array.from(buf.subarray(0, 8)), [137, 80, 78, 71, 13, 10, 26, 10]);
        const width = buf.readUInt32BE(16);
        const height = buf.readUInt32BE(20);
        assert.equal(`${width}x${height}`, icon.sizes);
      } else if (icon.type === 'image/svg+xml') {
        const text = buf.toString('utf8');
        assert.ok(text.includes('<svg') && text.includes('</svg>'));
      }
    }

    const appleIcon = path.join(publicDir, 'icons', 'apple-touch-icon.png');
    assert.ok(fs.existsSync(appleIcon));
  });
});

describe('Service Worker App Shell & account isolation', () => {
  it('pre-caches only static App Shell assets and cleans old caches on activate', async () => {
    const harness = loadServiceWorkerHarness();
    await harness.cacheStorage.open('renhe-shell-v0');
    await harness.cacheStorage.open('legacy-api-cache');

    await harness.dispatchLifecycle('install');
    assert.equal(harness.skipWaitingCalled, true);

    await harness.dispatchLifecycle('activate');
    assert.equal(harness.claimCalled, true);

    const names = await harness.cacheStorage.keys();
    assert.deepEqual(names, ['renhe-shell-v1']);

    const shellCache = await harness.cacheStorage.open('renhe-shell-v1');
    const cachedUrls = (await shellCache.keys()).map((r) => new URL(r.url).pathname);
    assert.ok(cachedUrls.includes('/index.html'));
    assert.ok(cachedUrls.includes('/manifest.webmanifest'));
    assert.ok(cachedUrls.every((p) => !p.startsWith('/api') && !p.startsWith('/ws')));
  });

  it('explicitly bypasses /api/*, /ws, /sw.js, mutations, auth headers, and cross-origin requests', async () => {
    const harness = loadServiceWorkerHarness();
    await harness.dispatchLifecycle('install');

    const bypassRequests: Request[] = [
      new Request('https://renhe.local/api/me'),
      new Request('https://renhe.local/api/conversations?limit=50'),
      new Request('https://renhe.local/api/media/deadbeef?token=sig'),
      new Request('https://renhe.local/api/auth/ws-ticket', { method: 'POST' }),
      new Request('https://renhe.local/api'),
      new Request('https://renhe.local/ws'),
      new Request('https://renhe.local/ws?ticket=one-time-123'),
      new Request('https://renhe.local/ws/stream'),
      new Request('https://renhe.local/sw.js'),
      new Request('https://renhe.local/assets/app.js', {
        headers: { Authorization: 'Bearer secret' },
      }),
      new Request('https://renhe.local/assets/app.js', {
        headers: { Upgrade: 'websocket' },
      }),
      new Request('https://renhe.local/assets/app.js', { cache: 'no-store' }),
      new Request('https://other.example.com/assets/app.js'),
    ];

    for (const req of bypassRequests) {
      const result = harness.dispatchFetch(req);
      assert.equal(result.intercepted, false, `SW must bypass ${req.method} ${req.url}`);
    }
  });

  it('caches hashed /assets/* cleanly and falls back to /index.html on offline navigation', async () => {
    let online = true;
    const harness = loadServiceWorkerHarness('https://renhe.local', async (req) => {
      if (!online) {
        throw new TypeError('offline');
      }
      return new Response(`js-bundle:${req.url}`, {
        status: 200,
        headers: { 'content-type': 'application/javascript', 'cache-control': 'public, max-age=31536000, immutable' },
      });
    });
    await harness.dispatchLifecycle('install');

    const assetReq = new Request('https://renhe.local/assets/index-abc123.js');
    const first = harness.dispatchFetch(assetReq);
    assert.equal(first.intercepted, true);
    const firstBody = await (await first.response!).text();
    await first.settled();
    assert.equal(firstBody, 'js-bundle:https://renhe.local/assets/index-abc123.js');

    // Go offline: cached hashed asset still loads, SPA navigation falls back to /index.html.
    online = false;
    const second = harness.dispatchFetch(new Request('https://renhe.local/assets/index-abc123.js'));
    assert.equal(second.intercepted, true);
    assert.equal(await (await second.response!).text(), firstBody);

    const navReq = {
      url: 'https://renhe.local/chat/conv_1',
      method: 'GET',
      mode: 'navigate',
      cache: 'default',
      headers: new Headers(),
    } as unknown as Request;
    const navResult = harness.dispatchFetch(navReq);
    assert.equal(navResult.intercepted, true);
    const navBody = await (await navResult.response!).text();
    assert.equal(navBody, 'shell:/index.html');
  });

  it('exposes zero cached API/media data across account switches', async () => {
    const harness = loadServiceWorkerHarness();
    await harness.dispatchLifecycle('install');

    // Simulate User A API & private media calls passing through SW listener.
    const userAReqs = [
      new Request('https://renhe.local/api/me', { headers: { Authorization: 'Bearer token_A' } }),
      new Request('https://renhe.local/api/conversations', { headers: { Authorization: 'Bearer token_A' } }),
      new Request('https://renhe.local/api/media/abc123?token=sig_A'),
    ];
    for (const req of userAReqs) {
      assert.equal(harness.dispatchFetch(req).intercepted, false);
    }

    // Confirm zero API/media entries exist anywhere in Cache Storage before User B logs in.
    for (const name of await harness.cacheStorage.keys()) {
      const cache = await harness.cacheStorage.open(name);
      const cached = (await cache.keys()).map((r) => new URL(r.url).pathname);
      assert.ok(cached.every((p) => !p.startsWith('/api') && !p.startsWith('/ws')));
    }

    // Defense-in-depth: even if a stray cache or /api entry existed, purgeNonShellCaches removes it.
    const rogue = await harness.cacheStorage.open('unexpected-api-cache');
    await rogue.put(
      new Request('https://renhe.local/api/me'),
      new Response('{"handle":"alice"}', { status: 200 }),
    );
    const shell = await harness.cacheStorage.open(`${SHELL_CACHE_PREFIX}v1`);
    await shell.put(
      new Request('https://renhe.local/api/media/secret'),
      new Response('private-bytes', { status: 200 }),
    );

    const removed = await purgeNonShellCaches(harness.cacheStorage as unknown as CacheStorage);
    assert.equal(removed, 2);
    assert.deepEqual(await harness.cacheStorage.keys(), [`${SHELL_CACHE_PREFIX}v1`]);
    const remainingPaths = (await shell.keys()).map((r) => new URL(r.url).pathname);
    assert.ok(remainingPaths.includes('/index.html'));
    assert.ok(remainingPaths.every((p) => !p.startsWith('/api') && !p.startsWith('/ws')));
  });
});
