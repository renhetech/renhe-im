import assert from 'node:assert/strict';
import test from 'node:test';

import {
  DEFAULT_ANDROID_SERVER_HINT,
  SERVER_URL_STORAGE_KEY,
  detectClientPlatform,
  detectDeviceName,
  getConfiguredServerUrl,
  isAndroidShell,
  isLoopbackHost,
  setConfiguredServerUrl,
  validateServerUrl,
  type RenheAndroidBridge,
} from '../src/lib/serverConfig.ts';

function memoryStorage(initial: Record<string, string> = {}) {
  const map = new Map<string, string>(Object.entries(initial));
  return {
    getItem: (key: string) => map.get(key) ?? null,
    setItem: (key: string, value: string) => {
      map.set(key, value);
    },
    removeItem: (key: string) => {
      map.delete(key);
    },
  };
}

test('validateServerUrl accepts empty string for same-origin default', () => {
  assert.deepEqual(validateServerUrl(''), { normalized: '' });
  assert.deepEqual(validateServerUrl('   '), { normalized: '' });
});

test('validateServerUrl normalizes valid https and http loopback URLs', () => {
  assert.deepEqual(validateServerUrl('https://im.example.com/'), {
    normalized: 'https://im.example.com',
  });
  assert.deepEqual(validateServerUrl('https://im.example.com:8443///'), {
    normalized: 'https://im.example.com:8443',
  });

  const loopback = validateServerUrl('http://127.0.0.1:8080/');
  assert.equal('error' in loopback, false);
  if (!('error' in loopback)) {
    assert.equal(loopback.normalized, 'http://127.0.0.1:8080');
    assert.equal(loopback.warning, undefined);
  }

  const localhost = validateServerUrl('http://localhost:8080');
  assert.equal('error' in localhost, false);
  if (!('error' in localhost)) {
    assert.equal(localhost.normalized, 'http://localhost:8080');
    assert.equal(localhost.warning, undefined);
  }
});

test('validateServerUrl warns on plain http for non-loopback hosts', () => {
  const res = validateServerUrl('http://192.168.1.25:8080/');
  assert.equal('error' in res, false);
  if (!('error' in res)) {
    assert.equal(res.normalized, 'http://192.168.1.25:8080');
    assert.match(res.warning ?? '', /HTTPS/i);
  }
});

test('validateServerUrl rejects invalid schemes, credentials, paths, query, and hash', () => {
  assert.equal('error' in validateServerUrl('javascript:alert(1)'), true);
  assert.equal('error' in validateServerUrl('ws://127.0.0.1:8080'), true);
  assert.equal('error' in validateServerUrl('ftp://example.com'), true);
  assert.equal('error' in validateServerUrl('im.example.com'), true);
  assert.equal('error' in validateServerUrl('https://user:pass@im.example.com'), true);
  assert.equal('error' in validateServerUrl('https://im.example.com/api'), true);
  assert.equal('error' in validateServerUrl('https://im.example.com?x=1'), true);
  assert.equal('error' in validateServerUrl('https://im.example.com#frag'), true);
  assert.equal('error' in validateServerUrl('http://[::1'), true);
});

test('isLoopbackHost recognizes standard loopback hosts', () => {
  assert.equal(isLoopbackHost('localhost'), true);
  assert.equal(isLoopbackHost('127.0.0.1'), true);
  assert.equal(isLoopbackHost('[::1]'), true);
  assert.equal(isLoopbackHost('10.0.2.2'), true);
  assert.equal(isLoopbackHost('192.168.1.10'), false);
  assert.equal(isLoopbackHost('im.example.com'), false);
});

test('Android bridge takes precedence for server URL, platform, and device name', () => {
  let savedOnNative = '';
  const bridge: RenheAndroidBridge = {
    getPlatform: () => 'android',
    getAppVersion: () => '0.1.0',
    getDeviceName: () => 'realme RMX3708',
    getServerUrl: () => 'http://127.0.0.1:8080/',
    setServerUrl: (url: string) => {
      savedOnNative = url;
    },
  };
  const storage = memoryStorage({ [SERVER_URL_STORAGE_KEY]: 'https://old.example.com' });

  assert.equal(isAndroidShell(bridge), true);
  assert.equal(isAndroidShell(null), false);
  assert.equal(detectClientPlatform(bridge), 'android');
  assert.equal(detectClientPlatform(null), 'web');
  assert.equal(detectDeviceName(bridge), 'realme RMX3708');
  assert.equal(getConfiguredServerUrl({ storage, bridge, envBase: '' }), 'http://127.0.0.1:8080');

  setConfiguredServerUrl('https://im.example.com/', { storage, bridge });
  assert.equal(savedOnNative, 'https://im.example.com');
  assert.equal(storage.getItem(SERVER_URL_STORAGE_KEY), 'https://im.example.com');

  setConfiguredServerUrl('', { storage, bridge });
  assert.equal(savedOnNative, '');
  assert.equal(storage.getItem(SERVER_URL_STORAGE_KEY), null);
});

test('getConfiguredServerUrl falls back from bridge to storage to env default', () => {
  const emptyStorage = memoryStorage();
  assert.equal(
    getConfiguredServerUrl({ storage: emptyStorage, bridge: null, envBase: 'https://env.example.com/' }),
    'https://env.example.com',
  );
  const withStorage = memoryStorage({ [SERVER_URL_STORAGE_KEY]: 'https://saved.example.com/' });
  assert.equal(
    getConfiguredServerUrl({ storage: withStorage, bridge: null, envBase: 'https://env.example.com/' }),
    'https://saved.example.com',
  );
  assert.match(DEFAULT_ANDROID_SERVER_HINT, /^http:\/\/127\.0\.0\.1:8080$/);
});
