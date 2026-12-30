/**
 * Client-side validation helpers mirroring crates/renhe-core/src/validation.rs.
 */

export const MIN_HANDLE_LEN = 3;
export const MAX_HANDLE_LEN = 32;
export const MIN_DISPLAY_NAME_CHARS = 1;
export const MAX_DISPLAY_NAME_CHARS = 64;
export const MIN_PASSWORD_CHARS = 8;
export const MAX_PASSWORD_CHARS = 128;
export const MAX_DEVICE_NAME_CHARS = 64;

const HANDLE_RE = /^[a-z0-9_.]+$/;

export function normalizeHandle(raw: string): string {
  return raw.trim().toLowerCase();
}

export function validateHandle(raw: string): string | null {
  const h = normalizeHandle(raw);
  if (h.length < MIN_HANDLE_LEN || h.length > MAX_HANDLE_LEN) {
    return `账号 ID 需为 ${MIN_HANDLE_LEN}-${MAX_HANDLE_LEN} 位字符`;
  }
  if (!HANDLE_RE.test(h)) {
    return '账号 ID 仅支持小写字母、数字、下划线和点号';
  }
  return null;
}

export function validateDisplayName(raw: string): string | null {
  const trimmed = raw.trim();
  const len = Array.from(trimmed).length;
  if (len < MIN_DISPLAY_NAME_CHARS || len > MAX_DISPLAY_NAME_CHARS) {
    return `昵称需为 ${MIN_DISPLAY_NAME_CHARS}-${MAX_DISPLAY_NAME_CHARS} 个字符`;
  }
  return null;
}

export function validatePassword(raw: string): string | null {
  const len = Array.from(raw).length;
  if (len < MIN_PASSWORD_CHARS || len > MAX_PASSWORD_CHARS) {
    return `密码长度需为 ${MIN_PASSWORD_CHARS}-${MAX_PASSWORD_CHARS} 个字符`;
  }
  return null;
}

export function detectBrowserDeviceName(): string {
  if (typeof navigator === 'undefined') {
    return 'Web 浏览器';
  }
  const ua = navigator.userAgent;
  let browser = 'Web 浏览器';
  if (ua.includes('Edg/')) browser = 'Edge';
  else if (ua.includes('Chrome/')) browser = 'Chrome';
  else if (ua.includes('Firefox/')) browser = 'Firefox';
  else if (ua.includes('Safari/')) browser = 'Safari';

  let os = '';
  if (ua.includes('Android')) os = 'Android';
  else if (ua.includes('iPhone') || ua.includes('iPad')) os = 'iOS';
  else if (ua.includes('Mac OS X')) os = 'macOS';
  else if (ua.includes('Windows')) os = 'Windows';
  else if (ua.includes('Linux')) os = 'Linux';

  const label = os ? `${browser} (${os})` : browser;
  return label.slice(0, MAX_DEVICE_NAME_CHARS);
}
