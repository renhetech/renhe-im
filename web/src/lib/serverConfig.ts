/**
 * Runtime server URL configuration & Android WebView shell bridge helpers.
 *
 * - On Web/PWA, defaults to same-origin (`""`) or `VITE_API_BASE`.
 * - Inside the Android WebView shell (`window.RenheAndroid`), reads/writes the
 *   user-configured self-hosted server URL natively so a single APK works with
 *   any LAN/HTTPS `renhe-im-server` instance without rebuilding.
 */

import type { Platform } from './session.ts';
import { detectBrowserDeviceName, MAX_DEVICE_NAME_CHARS } from './validation.ts';

export const SERVER_URL_STORAGE_KEY = 'renhe-im:server-url';
export const DEFAULT_ANDROID_SERVER_HINT = 'http://127.0.0.1:8080';

export interface RenheAndroidBridge {
  getPlatform(): string;
  getAppVersion(): string;
  getDeviceName(): string;
  getServerUrl(): string;
  setServerUrl(url: string): boolean | void;
  openServerSettings?(): void;
  setTheme?(resolvedTheme: 'light' | 'dark'): void;
}

declare global {
  interface Window {
    RenheAndroid?: RenheAndroidBridge;
  }
}

export type ServerUrlValidation =
  | { normalized: string; warning?: string }
  | { error: string };

export function getAndroidBridge(): RenheAndroidBridge | null {
  try {
    if (typeof window !== 'undefined' && window.RenheAndroid) {
      return window.RenheAndroid;
    }
  } catch {
    // Ignore restricted window environments.
  }
  return null;
}

export function isAndroidShell(bridge: RenheAndroidBridge | null = getAndroidBridge()): boolean {
  return Boolean(bridge && typeof bridge.getPlatform === 'function' && bridge.getPlatform() === 'android');
}

export function detectClientPlatform(bridge: RenheAndroidBridge | null = getAndroidBridge()): Platform {
  return isAndroidShell(bridge) ? 'android' : 'web';
}

export function detectDeviceName(bridge: RenheAndroidBridge | null = getAndroidBridge()): string {
  if (isAndroidShell(bridge) && bridge && typeof bridge.getDeviceName === 'function') {
    const native = bridge.getDeviceName().trim();
    if (native) return native.slice(0, MAX_DEVICE_NAME_CHARS);
  }
  return detectBrowserDeviceName();
}

export function isLoopbackHost(hostname: string): boolean {
  const h = hostname.trim().toLowerCase();
  return h === 'localhost' || h === '127.0.0.1' || h === '[::1]' || h === '::1' || h === '10.0.2.2';
}

export function validateServerUrl(raw: string): ServerUrlValidation {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { normalized: '' };
  }
  if (/\s/.test(trimmed)) {
    return { error: '服务器地址不能包含空格' };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { error: '请输入完整地址，例如 https://im.example.com 或 http://127.0.0.1:8080' };
  }

  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return { error: '仅支持 http:// 或 https:// 协议' };
  }
  if (!parsed.hostname) {
    return { error: '服务器地址缺少主机名' };
  }
  if (parsed.username || parsed.password) {
    return { error: '请勿在服务器地址中嵌入账号密码' };
  }
  if (parsed.search || parsed.hash) {
    return { error: '服务器地址不能包含查询参数或锚点' };
  }
  if (parsed.pathname && parsed.pathname !== '/' && !/^\/+$/.test(parsed.pathname)) {
    return { error: '请填写根地址（不要包含 /api 或子路径）' };
  }

  const normalized = `${parsed.protocol}//${parsed.host}`;
  if (parsed.protocol === 'http:' && !isLoopbackHost(parsed.hostname)) {
    return {
      normalized,
      warning: '当前使用明文 HTTP；生产公网部署请务必启用 HTTPS（TLS 1.3）。',
    };
  }

  return { normalized };
}

function defaultStorage(): Storage | undefined {
  try {
    return typeof localStorage !== 'undefined' ? localStorage : undefined;
  } catch {
    return undefined;
  }
}

export function getConfiguredServerUrl(opts?: {
  storage?: Pick<Storage, 'getItem'>;
  bridge?: RenheAndroidBridge | null;
  envBase?: string;
}): string {
  const bridge = opts?.bridge === undefined ? getAndroidBridge() : opts.bridge;
  if (isAndroidShell(bridge) && bridge && typeof bridge.getServerUrl === 'function') {
    const nativeUrl = bridge.getServerUrl().trim();
    if (nativeUrl) {
      const check = validateServerUrl(nativeUrl);
      if (!('error' in check)) return check.normalized;
    }
  }

  const storage = opts?.storage ?? defaultStorage();
  if (storage) {
    try {
      const saved = storage.getItem(SERVER_URL_STORAGE_KEY);
      if (saved && saved.trim()) {
        const check = validateServerUrl(saved);
        if (!('error' in check)) return check.normalized;
      }
    } catch {
      // Ignore storage read errors.
    }
  }

  const metaEnv =
    typeof import.meta !== 'undefined'
      ? (import.meta as { env?: Record<string, string | undefined> }).env
      : undefined;
  const envBase = opts?.envBase ?? (metaEnv?.VITE_API_BASE ? String(metaEnv.VITE_API_BASE) : '');
  return envBase.trim().replace(/\/+$/, '');
}

export function setConfiguredServerUrl(
  rawUrl: string,
  opts?: {
    storage?: Pick<Storage, 'setItem' | 'removeItem'>;
    bridge?: RenheAndroidBridge | null;
  },
): ServerUrlValidation {
  const result = validateServerUrl(rawUrl);
  if ('error' in result) return result;

  const storage = opts?.storage ?? defaultStorage();
  if (storage) {
    try {
      if (result.normalized) {
        storage.setItem(SERVER_URL_STORAGE_KEY, result.normalized);
      } else {
        storage.removeItem(SERVER_URL_STORAGE_KEY);
      }
    } catch {
      // Ignore storage errors.
    }
  }

  const bridge = opts?.bridge === undefined ? getAndroidBridge() : opts.bridge;
  if (isAndroidShell(bridge) && bridge && typeof bridge.setServerUrl === 'function') {
    try {
      bridge.setServerUrl(result.normalized);
    } catch {
      // Ignore native bridge error; storage value remains saved.
    }
  }

  return result;
}
