/**
 * REST client for renhe-im-server with:
 * - automatic Authorization: Bearer attachment
 * - single-flight token refresh on 401
 * - uniform error envelope parsing ({ error: { code, message } })
 */

import type { Platform, PublicDevice, PublicUser, StoredSession } from './session.ts';
import type {
  ConversationDetail,
  ConversationListPage,
  ConversationSummary,
  FriendEntry,
  FriendsOverview,
  MediaUploadResp,
  MemberRole,
  Message,
  MessageType,
  SearchMessageHit,
  SignMediaResp,
  SyncDiffResult,
} from './types.ts';

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

export interface HealthResp {
  status: string;
  version: string;
  uptime_sec: number;
  active_ws: number;
  cipher_mode: string;
}

export interface AuthResp {
  access_token: string;
  expires_in: number;
  refresh_token: string;
  user: PublicUser;
  device: PublicDevice;
}

export interface RefreshResp {
  access_token: string;
  expires_in: number;
  refresh_token: string;
}

export interface WsTicketResp {
  ticket: string;
  expires_in: number;
}

export interface OkResp {
  ok: boolean;
}

export interface DevicesResp {
  devices: PublicDevice[];
}

export interface RevokeResp {
  ok: boolean;
  device_id: string;
}

export interface RegisterReq {
  handle: string;
  display_name: string;
  password: string;
  device_name?: string;
  platform?: Platform;
}

export interface LoginReq {
  handle: string;
  password: string;
  device_name?: string;
  platform?: Platform;
}

export interface PatchMeReq {
  display_name?: string;
  avatar_sha256?: string | null;
}

export interface SearchUsersResp {
  users: PublicUser[];
}

export interface FriendEntryResp {
  friend: FriendEntry;
}

export interface ConversationResp {
  conversation: ConversationSummary;
  system_message?: Message;
}

export interface MemberMutationResp {
  ok: boolean;
  affected_user_ids: string[];
  new_owner_id?: string;
  system_message?: Message;
}

export interface MessagesPageResp {
  messages: Message[];
  has_more: boolean;
}

export interface SendMessageRestReq {
  client_msg_id: string;
  msg_type?: MessageType;
  content?: string;
  media_sha256?: string;
  media_meta_json?: string;
  reply_to_id?: string;
}

export interface SendMessageResp {
  message: Message;
  duplicate: boolean;
  user_sync_seq: number;
}

export interface RecallMessageResp {
  message: Message;
  already_recalled: boolean;
}

export interface ReadCursorResp {
  conv_id: string;
  last_read_seq: number;
  advanced: boolean;
}

export interface SearchMessagesResp {
  hits: SearchMessageHit[];
}

export interface ApiClientOptions {
  baseUrl?: string;
  fetchImpl?: typeof fetch;
  getSession: () => StoredSession | null;
  onSessionUpdate: (session: StoredSession) => void;
  onAuthLost: (reason: ApiError) => void;
}

interface RequestConfig {
  method?: 'GET' | 'POST' | 'PATCH' | 'DELETE';
  body?: unknown;
  auth?: boolean;
  retryOn401?: boolean;
}

function nowSec(): number {
  return Math.floor(Date.now() / 1000);
}

async function parseApiError(res: Response): Promise<ApiError> {
  try {
    const data = (await res.json()) as { error?: { code?: string; message?: string } };
    if (data?.error?.code && data?.error?.message) {
      return new ApiError(res.status, data.error.code, data.error.message);
    }
  } catch {
    // Non-JSON error body falls through to generic error.
  }
  return new ApiError(res.status, `http_${res.status}`, res.statusText || `HTTP ${res.status}`);
}

export function createApiClient(opts: ApiClientOptions) {
  const baseUrl = (opts.baseUrl ?? '').replace(/\/+$/, '');
  const fetchFn = opts.fetchImpl ?? fetch;

  let inflightRefresh: Promise<StoredSession | null> | null = null;

  async function runRefreshSingleFlight(failedAccessToken: string | null): Promise<StoredSession | null> {
    const current = opts.getSession();
    if (!current) return null;

    // If another caller already rotated the token while we were awaiting, reuse it directly.
    if (failedAccessToken && current.access_token !== failedAccessToken) {
      return current;
    }

    if (inflightRefresh) {
      return inflightRefresh;
    }

    inflightRefresh = (async () => {
      const latest = opts.getSession();
      if (!latest) return null;

      try {
        const res = await fetchFn(`${baseUrl}/api/auth/refresh`, {
          method: 'POST',
          cache: 'no-store',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            device_id: latest.device.id,
            refresh_token: latest.refresh_token,
          }),
        });

        if (!res.ok) {
          const err = await parseApiError(res);
          opts.onAuthLost(err);
          return null;
        }

        const data = (await res.json()) as RefreshResp;
        const updated: StoredSession = {
          ...latest,
          access_token: data.access_token,
          refresh_token: data.refresh_token,
          expires_at: nowSec() + data.expires_in,
        };
        opts.onSessionUpdate(updated);
        return updated;
      } catch (err) {
        // Network failures shouldn't immediately wipe session credentials.
        throw err;
      } finally {
        inflightRefresh = null;
      }
    })();

    return inflightRefresh;
  }

  async function request<T>(path: string, cfg: RequestConfig = {}): Promise<T> {
    const method = cfg.method ?? 'GET';
    const useAuth = cfg.auth ?? true;
    const retryOn401 = cfg.retryOn401 ?? true;

    const headers: Record<string, string> = {};
    const isFormData = typeof FormData !== 'undefined' && cfg.body instanceof FormData;
    if (cfg.body !== undefined && !isFormData) {
      headers['Content-Type'] = 'application/json';
    }

    let usedToken: string | null = null;
    if (useAuth) {
      const session = opts.getSession();
      if (!session) {
        throw new ApiError(401, 'not_authenticated', '请先登录');
      }
      usedToken = session.access_token;
      headers['Authorization'] = `Bearer ${usedToken}`;
    }

    const res = await fetchFn(`${baseUrl}${path}`, {
      method,
      cache: 'no-store',
      headers,
      body: isFormData
        ? (cfg.body as FormData)
        : cfg.body !== undefined
          ? JSON.stringify(cfg.body)
          : undefined,
    });

    if (res.status === 401 && useAuth && retryOn401) {
      const refreshed = await runRefreshSingleFlight(usedToken);
      if (refreshed) {
        return request<T>(path, { ...cfg, retryOn401: false });
      }
      throw new ApiError(401, 'session_expired', '登录状态已失效，请重新登录');
    }

    if (!res.ok) {
      throw await parseApiError(res);
    }

    return (await res.json()) as T;
  }

  return {
    health: () => request<HealthResp>('/api/health', { auth: false }),

    register: (req: RegisterReq) =>
      request<AuthResp>('/api/auth/register', {
        method: 'POST',
        body: req,
        auth: false,
      }),

    login: (req: LoginReq) =>
      request<AuthResp>('/api/auth/login', {
        method: 'POST',
        body: req,
        auth: false,
      }),

    refreshNow: () => runRefreshSingleFlight(null),

    logout: () =>
      request<OkResp>('/api/auth/logout', {
        method: 'POST',
        retryOn401: false,
      }),

    getWsTicket: () =>
      request<WsTicketResp>('/api/auth/ws-ticket', {
        method: 'POST',
      }),

    getMe: () => request<PublicUser>('/api/me'),

    patchMe: (req: PatchMeReq) =>
      request<PublicUser>('/api/me', {
        method: 'PATCH',
        body: req,
      }),

    listDevices: () => request<DevicesResp>('/api/devices'),

    revokeDevice: (deviceId: string) =>
      request<RevokeResp>(`/api/devices/${encodeURIComponent(deviceId)}`, {
        method: 'DELETE',
      }),

    // --- Users & Friends ---
    searchUsers: (q: string, limit = 20) =>
      request<SearchUsersResp>(`/api/users/search?q=${encodeURIComponent(q)}&limit=${limit}`),

    listFriends: () => request<FriendsOverview>('/api/friends'),

    requestFriend: (body: { handle?: string; user_id?: string }) =>
      request<FriendEntryResp>('/api/friends/request', {
        method: 'POST',
        body,
      }),

    acceptFriend: (peerId: string) =>
      request<FriendEntryResp>(`/api/friends/${encodeURIComponent(peerId)}/accept`, {
        method: 'POST',
      }),

    removeFriend: (peerId: string) =>
      request<OkResp>(`/api/friends/${encodeURIComponent(peerId)}`, {
        method: 'DELETE',
      }),

    updateFriendRemark: (peerId: string, remark: string | null) =>
      request<FriendEntryResp>(`/api/friends/${encodeURIComponent(peerId)}`, {
        method: 'PATCH',
        body: { remark },
      }),

    // --- Conversations & Members ---
    listConversations: (limit = 50, cursor?: string | null) => {
      const qs = new URLSearchParams({ limit: String(limit) });
      if (cursor) qs.set('cursor', cursor);
      return request<ConversationListPage>(`/api/conversations?${qs.toString()}`);
    },

    createDirect: (peerId: string) =>
      request<ConversationResp>('/api/conversations/direct', {
        method: 'POST',
        body: { peer_id: peerId },
      }),

    createGroup: (title: string, memberIds: string[]) =>
      request<ConversationResp>('/api/conversations/group', {
        method: 'POST',
        body: { title, member_ids: memberIds },
      }),

    getConversation: (convId: string) =>
      request<ConversationDetail>(`/api/conversations/${encodeURIComponent(convId)}`),

    patchConversation: (convId: string, body: { title?: string; avatar_sha256?: string | null }) =>
      request<ConversationResp>(`/api/conversations/${encodeURIComponent(convId)}`, {
        method: 'PATCH',
        body,
      }),

    patchPreferences: (convId: string, body: { muted?: boolean; pinned?: boolean }) =>
      request<ConversationResp>(`/api/conversations/${encodeURIComponent(convId)}/preferences`, {
        method: 'PATCH',
        body,
      }),

    addMembers: (convId: string, userIds: string[]) =>
      request<MemberMutationResp>(`/api/conversations/${encodeURIComponent(convId)}/members`, {
        method: 'POST',
        body: { user_ids: userIds },
      }),

    removeMember: (convId: string, userId: string) =>
      request<MemberMutationResp>(
        `/api/conversations/${encodeURIComponent(convId)}/members/${encodeURIComponent(userId)}`,
        { method: 'DELETE' },
      ),

    updateMemberRole: (convId: string, userId: string, role: MemberRole) =>
      request<MemberMutationResp>(
        `/api/conversations/${encodeURIComponent(convId)}/members/${encodeURIComponent(userId)}`,
        { method: 'PATCH', body: { role } },
      ),

    // --- Messages, Recall, Read ---
    listMessages: (
      convId: string,
      opts: { before_seq?: number; after_seq?: number; limit?: number } = {},
    ) => {
      const qs = new URLSearchParams();
      if (opts.before_seq !== undefined) qs.set('before_seq', String(opts.before_seq));
      if (opts.after_seq !== undefined) qs.set('after_seq', String(opts.after_seq));
      if (opts.limit !== undefined) qs.set('limit', String(opts.limit));
      const suffix = qs.toString() ? `?${qs.toString()}` : '';
      return request<MessagesPageResp>(
        `/api/conversations/${encodeURIComponent(convId)}/messages${suffix}`,
      );
    },

    sendMessageRest: (convId: string, body: SendMessageRestReq) =>
      request<SendMessageResp>(`/api/conversations/${encodeURIComponent(convId)}/messages`, {
        method: 'POST',
        body,
      }),

    recallMessage: (convId: string, msgId: string) =>
      request<RecallMessageResp>(
        `/api/conversations/${encodeURIComponent(convId)}/messages/${encodeURIComponent(msgId)}/recall`,
        { method: 'POST' },
      ),

    markRead: (convId: string, lastReadSeq: number) =>
      request<ReadCursorResp>(`/api/conversations/${encodeURIComponent(convId)}/read`, {
        method: 'POST',
        body: { last_read_seq: lastReadSeq },
      }),

    // --- Sync & Search ---
    syncDiff: (afterSeq: number, limit = 100) =>
      request<SyncDiffResult>('/api/sync/diff', {
        method: 'POST',
        body: { after_seq: afterSeq, limit },
      }),

    searchMessages: (q: string, convId?: string | null, limit = 30) => {
      const qs = new URLSearchParams({ q, limit: String(limit) });
      if (convId) qs.set('conv_id', convId);
      return request<SearchMessagesResp>(`/api/search/messages?${qs.toString()}`);
    },

    // --- Media ---
    uploadMedia: (file: File | Blob, opts: { filename?: string; duration_ms?: number } = {}) => {
      const form = new FormData();
      const fname = opts.filename ?? (file instanceof File ? file.name : 'upload.bin');
      form.append('file', file, fname);
      if (opts.duration_ms !== undefined && opts.duration_ms > 0) {
        form.append('duration_ms', String(Math.round(opts.duration_ms)));
      }
      return request<MediaUploadResp>('/api/media/upload', {
        method: 'POST',
        body: form,
      });
    },

    signMedia: (sha256: string) =>
      request<SignMediaResp>(`/api/media/${encodeURIComponent(sha256)}/sign`, {
        method: 'POST',
      }),

    mediaDownloadUrl: (sha256: string, token: string, name?: string) => {
      const qs = new URLSearchParams({ token });
      if (name) qs.set('name', name);
      return `${baseUrl}/api/media/${encodeURIComponent(sha256)}?${qs.toString()}`;
    },
  };
}

export function authRespToSession(resp: AuthResp): StoredSession {
  return {
    access_token: resp.access_token,
    refresh_token: resp.refresh_token,
    expires_at: nowSec() + resp.expires_in,
    user: resp.user,
    device: resp.device,
  };
}

export type ApiClient = ReturnType<typeof createApiClient>;
