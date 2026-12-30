/**
 * Pure TypeScript helpers for sync ordering, gap detection, message merging,
 * formatting, permissions, A-Z grouping, and 10,000-message virtual-scroll diagnostics.
 */

import type { ConversationRecord } from './db.ts';
import type { MessageProto } from './proto.ts';
import type {
  ChatMessageItem,
  ConversationSummary,
  FriendEntry,
  MediaMeta,
  MemberRole,
  Message,
  MessageType,
  QuoteSnapshot,
} from './types.ts';

export const DEFAULT_RECALL_WINDOW_SEC = 120;
export const SYNTHETIC_CONV_ID = '__diagnostics_10k__';
export const SYNTHETIC_PEER_ID = '__diagnostics_peer__';

export function hasSyncGap(localSeq: number, incomingSeq: number): boolean {
  if (incomingSeq <= 0) return false;
  return incomingSeq > localSeq + 1;
}

/**
 * Determine whether a `SEND_ACK` `user_sync_seq` indicates skipped events that
 * require `POST /api/sync/diff` instead of blindly advancing `local_sync_seq`.
 */
export function resolveSendAckSyncAction(
  localSyncSeq: number,
  ackUserSyncSeq: number,
): 'none' | 'advance' | 'sync_diff' {
  if (ackUserSyncSeq <= 0 || ackUserSyncSeq <= localSyncSeq) return 'none';
  return hasSyncGap(localSyncSeq, ackUserSyncSeq) ? 'sync_diff' : 'advance';
}

export interface SyncEventSideEffects {
  refreshConversations: boolean;
  refreshFriends: boolean;
  refreshActiveConvDetail: boolean;
  refreshSelfProfile: boolean;
  invalidateAvatarFailure: 'all' | string | null;
}

/**
 * Determine refresh & avatar negative-cache invalidation side effects for
 * non-timeline sync events so live WS (`handleFrame`) and catch-up (`runSyncDiff`)
 * stay strictly consistent.
 */
export function resolveSyncEventSideEffects(
  eventType: string,
  payloadJson: string | null | undefined,
  opts: {
    eventConvId?: string | null;
    activeConvId: string | null;
    myUserId: string;
    syntheticConvId?: string;
  },
): SyncEventSideEffects {
  const syntheticId = opts.syntheticConvId ?? SYNTHETIC_CONV_ID;
  const hasRealActiveConv = Boolean(opts.activeConvId && opts.activeConvId !== syntheticId);

  if (eventType === 'friendship_update') {
    return {
      refreshConversations: false,
      refreshFriends: true,
      refreshActiveConvDetail: false,
      refreshSelfProfile: false,
      invalidateAvatarFailure: 'all',
    };
  }

  if (eventType === 'profile_update') {
    let updatedUserId: string | null = null;
    let updatedAvatarSha: string | null = null;
    if (payloadJson) {
      try {
        const parsed = JSON.parse(payloadJson) as {
          user_id?: unknown;
          avatar_sha256?: unknown;
        };
        updatedUserId = typeof parsed.user_id === 'string' ? parsed.user_id : null;
        updatedAvatarSha =
          typeof parsed.avatar_sha256 === 'string' && parsed.avatar_sha256.length > 0
            ? parsed.avatar_sha256
            : null;
      } catch {
        updatedUserId = null;
        updatedAvatarSha = null;
      }
    }
    return {
      refreshConversations: true,
      refreshFriends: true,
      refreshActiveConvDetail: hasRealActiveConv,
      refreshSelfProfile: !updatedUserId || updatedUserId === opts.myUserId,
      invalidateAvatarFailure: updatedAvatarSha,
    };
  }

  if (eventType === 'conv_update' || eventType === 'member_update') {
    return {
      refreshConversations: true,
      refreshFriends: false,
      refreshActiveConvDetail:
        hasRealActiveConv && (!opts.eventConvId || opts.eventConvId === opts.activeConvId),
      refreshSelfProfile: false,
      invalidateAvatarFailure: 'all',
    };
  }

  return {
    refreshConversations: false,
    refreshFriends: false,
    refreshActiveConvDetail: false,
    refreshSelfProfile: false,
    invalidateAvatarFailure: null,
  };
}

/**
 * Evaluate avatar URL cache state without serving expired URLs during failure cooldown.
 */
export function getCachedAvatarUrl(
  sha256: string | null | undefined,
  nowMs: number,
  opts: {
    signedExpiresAtMs?: number;
    reactiveUrl?: string;
    signedUrl?: string;
    failedUntilMs?: number;
  },
): { url: string | null; shouldFetch: boolean } {
  if (!sha256) return { url: null, shouldFetch: false };
  if (opts.signedExpiresAtMs !== undefined && opts.signedExpiresAtMs - 30_000 > nowMs) {
    return { url: opts.reactiveUrl ?? opts.signedUrl ?? null, shouldFetch: false };
  }
  if (opts.failedUntilMs !== undefined && opts.failedUntilMs > nowMs) {
    return { url: null, shouldFetch: false };
  }
  return { url: opts.reactiveUrl ?? null, shouldFetch: true };
}

export function recordToConversationSummary(r: ConversationRecord): ConversationSummary {
  return {
    id: r.id,
    kind: r.kind,
    title: r.title || null,
    avatar_sha256: r.avatar_sha256,
    owner_id: r.owner_id ?? null,
    last_seq: r.last_seq,
    last_msg_id: null,
    last_msg_preview: r.last_msg_preview || null,
    last_msg_at: r.last_msg_at || null,
    last_read_seq: r.last_read_seq,
    unread_count: r.unread_count,
    muted: r.muted,
    pinned: r.pinned,
    pinned_at: r.pinned ? r.updated_at : null,
    role: r.role ?? 'member',
    peer: r.peer ?? null,
    peer_remark: r.peer_remark ?? null,
    created_at: r.updated_at,
    updated_at: r.updated_at,
  };
}

export function hydrateConversationsFromRecords(
  records: ConversationRecord[],
  existing: ConversationSummary[],
): ConversationSummary[] {
  if (records.length === 0) return existing;
  if (existing.length > 0) return existing;
  return sortConversations(records.map(recordToConversationSummary));
}

export function generateClientMsgId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  const rand = Math.random().toString(16).slice(2, 10);
  return `c_${Date.now().toString(36)}_${rand}`;
}

export function parseMediaMeta(raw: string | null | undefined): MediaMeta {
  if (!raw) return {};
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (parsed && typeof parsed === 'object') {
      return parsed as MediaMeta;
    }
  } catch {
    // Ignore malformed metadata JSON gracefully.
  }
  return {};
}

export function parseQuoteSnapshot(raw: string | null | undefined): QuoteSnapshot | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<QuoteSnapshot>;
    if (parsed && typeof parsed.sender_name === 'string' && typeof parsed.preview === 'string') {
      return {
        sender_name: parsed.sender_name,
        preview: parsed.preview,
        msg_type: (parsed.msg_type ?? 'text') as MessageType,
      };
    }
  } catch {
    // Ignore malformed quote JSON gracefully.
  }
  return null;
}

export function protoToMessage(p: MessageProto): Message {
  return {
    id: p.id,
    conv_id: p.conv_id,
    conv_seq: p.conv_seq,
    sender_id: p.sender_id,
    client_msg_id: p.client_msg_id,
    msg_type: (p.msg_type || 'text') as MessageType,
    content: p.content,
    media_sha256: p.media_sha256 || null,
    media_meta_json: p.media_meta_json || null,
    reply_to_id: p.reply_to_id || null,
    reply_snapshot: parseQuoteSnapshot(p.reply_snapshot_json),
    cipher_suite: p.cipher_suite ?? 0,
    recalled_at: p.recalled_at > 0 ? p.recalled_at : null,
    recalled_by: p.recalled_by || null,
    created_at: p.created_at,
  };
}

export function messageStableKey(msg: Pick<ChatMessageItem, 'id' | 'client_msg_id'>): string {
  return msg.client_msg_id || msg.id;
}

/**
 * Merge authoritative and optimistic messages cleanly:
 * - Deduplicates by both `id` and `client_msg_id`
 * - Prefers authoritative (`conv_seq > 0`) records over optimistic placeholders
 * - Preserves recall tombstones (never resurrects recalled content from stale cache)
 * - Orders confirmed messages by `conv_seq ASC`, keeping pending optimistic messages at the tail
 */
export function mergeMessages(
  existing: ChatMessageItem[],
  incoming: ChatMessageItem[],
): ChatMessageItem[] {
  const byClientId = new Map<string, ChatMessageItem>();
  const byId = new Map<string, ChatMessageItem>();

  const upsert = (next: ChatMessageItem) => {
    const prev =
      (next.id ? byId.get(next.id) : undefined) ??
      (next.client_msg_id ? byClientId.get(next.client_msg_id) : undefined);

    let chosen: ChatMessageItem;
    if (!prev) {
      chosen = next;
    } else {
      const prevConfirmed = prev.conv_seq > 0;
      const nextConfirmed = next.conv_seq > 0;
      if (nextConfirmed && !prevConfirmed) {
        chosen = { ...next, local_status: 'sent', local_error: undefined };
      } else if (!nextConfirmed && prevConfirmed) {
        chosen = prev;
      } else if (prev.recalled_at && !next.recalled_at) {
        chosen = { ...next, content: '', recalled_at: prev.recalled_at, recalled_by: prev.recalled_by };
      } else if (next.recalled_at && !prev.recalled_at) {
        chosen = next;
      } else {
        chosen = nextConfirmed ? { ...prev, ...next, local_status: next.local_status ?? 'sent' } : { ...prev, ...next };
      }
      if (prev.id && prev.id !== chosen.id) {
        byId.delete(prev.id);
      }
      if (prev.client_msg_id && prev.client_msg_id !== chosen.client_msg_id) {
        byClientId.delete(prev.client_msg_id);
      }
    }

    if (chosen.id) byId.set(chosen.id, chosen);
    if (chosen.client_msg_id) byClientId.set(chosen.client_msg_id, chosen);
  };

  for (const m of existing) upsert(m);
  for (const m of incoming) upsert(m);

  const unique = new Set<ChatMessageItem>();
  for (const m of byId.values()) unique.add(m);
  for (const m of byClientId.values()) unique.add(m);

  return Array.from(unique).sort((a, b) => {
    const aConf = a.conv_seq > 0;
    const bConf = b.conv_seq > 0;
    if (aConf && bConf) {
      if (a.conv_seq !== b.conv_seq) return a.conv_seq - b.conv_seq;
      return a.created_at - b.created_at;
    }
    if (aConf) return -1;
    if (bConf) return 1;
    if (a.created_at !== b.created_at) return a.created_at - b.created_at;
    return a.client_msg_id.localeCompare(b.client_msg_id);
  });
}

export function applyRecallToMessages(
  list: ChatMessageItem[],
  msgId: string,
  recalledBy: string,
  recalledAt: number,
): ChatMessageItem[] {
  let changed = false;
  const next = list.map((m) => {
    if (m.id !== msgId) return m;
    changed = true;
    return {
      ...m,
      content: '',
      media_sha256: null,
      media_meta_json: null,
      recalled_at: recalledAt,
      recalled_by: recalledBy,
    };
  });
  return changed ? next : list;
}

export function sortConversations(list: ConversationSummary[]): ConversationSummary[] {
  return [...list].sort((a, b) => {
    if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
    if (a.pinned && b.pinned) {
      const pa = a.pinned_at ?? 0;
      const pb = b.pinned_at ?? 0;
      if (pa !== pb) return pb - pa;
    }
    const ta = a.last_msg_at ?? a.updated_at;
    const tb = b.last_msg_at ?? b.updated_at;
    if (ta !== tb) return tb - ta;
    return a.id.localeCompare(b.id);
  });
}

export function conversationDisplayName(c: ConversationSummary): string {
  if (c.kind === 'group') {
    return c.title?.trim() || '未命名群聊';
  }
  return c.peer_remark?.trim() || c.peer?.display_name || c.title?.trim() || '会话';
}

export function makeMessagePreview(
  msgType: MessageType,
  content: string,
  mediaMetaJson: string | null | undefined,
  recalled: boolean,
): string {
  if (recalled) return '[已撤回]';
  switch (msgType) {
    case 'image':
      return '[图片]';
    case 'voice': {
      const meta = parseMediaMeta(mediaMetaJson);
      const sec = meta.duration_ms ? Math.max(1, Math.round(meta.duration_ms / 1000)) : 0;
      return sec > 0 ? `[语音 ${sec}"]` : '[语音]';
    }
    case 'file': {
      const meta = parseMediaMeta(mediaMetaJson);
      return meta.file_name ? `[文件] ${meta.file_name}` : '[文件]';
    }
    case 'system':
      return content;
    case 'emoji':
    case 'text':
    default:
      return content.replace(/\s+/g, ' ').trim().slice(0, 60);
  }
}

export function canRecallMessage(
  msg: ChatMessageItem,
  myUserId: string,
  myRole: MemberRole,
  nowMs: number,
  windowSec = DEFAULT_RECALL_WINDOW_SEC,
): boolean {
  if (msg.conv_seq <= 0) return false;
  if (msg.msg_type === 'system') return false;
  if (msg.recalled_at !== null) return false;
  if (myRole === 'owner' || myRole === 'admin') return true;
  if (msg.sender_id !== myUserId) return false;
  return nowMs - msg.created_at <= windowSec * 1000;
}

export function formatConversationTime(ms: number | null | undefined, nowMs = Date.now()): string {
  if (!ms) return '';
  const d = new Date(ms);
  const now = new Date(nowMs);
  const pad = (n: number) => String(n).padStart(2, '0');
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  const yesterday = new Date(nowMs - 86_400_000);
  if (
    d.getFullYear() === yesterday.getFullYear() &&
    d.getMonth() === yesterday.getMonth() &&
    d.getDate() === yesterday.getDate()
  ) {
    return '昨天';
  }
  if (d.getFullYear() === now.getFullYear()) {
    return `${d.getMonth() + 1}/${d.getDate()}`;
  }
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

export function formatMessageTime(ms: number): string {
  if (!ms) return '';
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatDuration(ms: number | undefined): string {
  if (!ms || ms <= 0) return '0:01';
  const totalSec = Math.max(1, Math.round(ms / 1000));
  const m = Math.floor(totalSec / 60);
  const s = totalSec % 60;
  return `${m}:${String(s).padStart(2, '0')}`;
}

export function formatBytes(bytes: number | undefined): string {
  if (!bytes || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function isPureEmojiShort(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed || trimmed.length > 16) return false;
  const stripped = trimmed.replace(/[\p{Extended_Pictographic}\uFE0F\u200D\s]/gu, '');
  return stripped.length === 0;
}

export function friendDisplayName(entry: FriendEntry): string {
  return entry.remark?.trim() || entry.peer.display_name;
}

export function friendIndexLetter(entry: FriendEntry): string {
  const label = friendDisplayName(entry).trim();
  if (!label) return '#';
  const ch = label[0]!.toUpperCase();
  if (ch >= 'A' && ch <= 'Z') return ch;
  return '#';
}

export interface FriendSection {
  letter: string;
  entries: FriendEntry[];
}

export function groupFriendsByLetter(entries: FriendEntry[]): FriendSection[] {
  const buckets = new Map<string, FriendEntry[]>();
  for (const entry of entries) {
    const letter = friendIndexLetter(entry);
    let arr = buckets.get(letter);
    if (!arr) {
      arr = [];
      buckets.set(letter, arr);
    }
    arr.push(entry);
  }
  const letters = Array.from(buckets.keys()).sort((a, b) => {
    if (a === '#') return 1;
    if (b === '#') return -1;
    return a.localeCompare(b);
  });
  return letters.map((letter) => ({
    letter,
    entries: buckets.get(letter)!.sort((a, b) =>
      friendDisplayName(a).localeCompare(friendDisplayName(b), 'zh-Hans-CN'),
    ),
  }));
}

/**
 * Deterministic height estimator used before ResizeObserver measures a rendered bubble.
 * Keeps initial scroll offsets accurate across 10,000+ variable-height rows (CLS = 0).
 */
export function estimateMessageHeight(msg: ChatMessageItem): number {
  if (msg.msg_type === 'system' || msg.recalled_at !== null) {
    return 36;
  }
  if (msg.msg_type === 'image') {
    const meta = parseMediaMeta(msg.media_meta_json);
    const w = meta.width ?? 4;
    const h = meta.height ?? 3;
    const renderW = Math.min(240, Math.max(120, w));
    const renderH = Math.min(300, Math.max(96, Math.round((renderW * h) / Math.max(1, w))));
    return renderH + (msg.reply_snapshot ? 46 : 0) + 28;
  }
  if (msg.msg_type === 'file') {
    return 86 + (msg.reply_snapshot ? 46 : 0);
  }
  if (msg.msg_type === 'voice') {
    return 62 + (msg.reply_snapshot ? 46 : 0);
  }
  const lines = msg.content.split('\n');
  let visualLines = 0;
  for (const line of lines) {
    visualLines += Math.max(1, Math.ceil(line.length / 24));
  }
  const bodyH = Math.max(22, visualLines * 21);
  return bodyH + 34 + (msg.reply_snapshot ? 46 : 0);
}

/**
 * Generate a realistic synthetic conversation thread (default 10,000 messages)
 * for repeatable virtual-scroll FPS and layout-shift diagnostics.
 */
export function generateSyntheticThread(
  count: number,
  myUserId: string,
  peerUserId = SYNTHETIC_PEER_ID,
  convId = SYNTHETIC_CONV_ID,
): { conversation: ConversationSummary; messages: ChatMessageItem[] } {
  const baseTs = Date.now() - count * 15_000;
  const samples = [
    '收到，这边刚把 Rust 写队列压测完，RSS 稳定在 24MB 左右。',
    '好 👍',
    '今天把虚拟滚动的锚点补偿和 ResizeObserver 缓存重新对齐了一遍，滚动一万条基本贴满 60fps。',
    '这段引用文案用来测试不同气泡高度混排时的滚动偏移与布局稳定性：\n第一行：确认 SQLite WAL 单写队列吞吐\n第二行：检查 Protobuf 帧头与 WS 心跳保活\n第三行：核对深色曜石墨黑对比度。',
    '太棒了，待会我们在 RMX3708 真机上也测一下键盘切换。',
    '🎉✨🚀',
    '已核验 SVG 和 HTML 附件强制 attachment + nosniff + sandbox 响应头。',
  ];

  const messages: ChatMessageItem[] = new Array(count);
  for (let i = 0; i < count; i += 1) {
    const seq = i + 1;
    const isSelf = i % 2 === 0;
    const senderId = isSelf ? myUserId : peerUserId;
    const createdAt = baseTs + seq * 15_000;
    const id = `syn_${seq}`;
    const clientMsgId = `syn_c_${seq}`;

    let msgType: MessageType = 'text';
    let content = samples[i % samples.length]!;
    let mediaMetaJson: string | null = null;
    let replyToId: string | null = null;
    let replySnapshot: QuoteSnapshot | null = null;
    let recalledAt: number | null = null;
    let recalledBy: string | null = null;

    if (seq % 137 === 0) {
      msgType = 'system';
      content = `压测锚点 #${seq} · 已验证双序列号无断档`;
    } else if (seq % 97 === 0) {
      content = '';
      recalledAt = createdAt + 8_000;
      recalledBy = senderId;
    } else if (seq % 31 === 0) {
      msgType = 'voice';
      content = '';
      mediaMetaJson = JSON.stringify({ duration_ms: 4000 + (seq % 18) * 1000 });
    } else if (seq % 23 === 0) {
      msgType = 'file';
      content = '';
      mediaMetaJson = JSON.stringify({
        file_name: `bench-report-${seq}.json`,
        size: 14_200 + (seq % 200) * 1024,
        mime: 'application/json',
      });
    } else if (seq % 19 === 0) {
      msgType = 'text';
      replyToId = `syn_${Math.max(1, seq - 1)}`;
      replySnapshot = {
        sender_name: isSelf ? '压测对端' : '我',
        preview: samples[(i - 1 + samples.length) % samples.length]!.slice(0, 48),
        msg_type: 'text',
      };
    } else if (seq % 11 === 0) {
      msgType = 'emoji';
      content = i % 3 === 0 ? '🔥🚀' : '👌✨';
    } else if (seq % 7 === 0) {
      content = `[#${seq}] ${content}`;
    }

    messages[i] = {
      id,
      conv_id: convId,
      conv_seq: seq,
      sender_id: senderId,
      client_msg_id: clientMsgId,
      msg_type: msgType,
      content,
      media_sha256: null,
      media_meta_json: mediaMetaJson,
      reply_to_id: replyToId,
      reply_snapshot: replySnapshot,
      cipher_suite: 0,
      recalled_at: recalledAt,
      recalled_by: recalledBy,
      created_at: createdAt,
      local_status: 'sent',
    };
  }

  const last = messages[count - 1];
  const conversation: ConversationSummary = {
    id: convId,
    kind: 'direct',
    title: '10,000 条虚拟滚动诊断',
    avatar_sha256: null,
    owner_id: null,
    last_seq: count,
    last_msg_id: last?.id ?? null,
    last_msg_preview: last ? makeMessagePreview(last.msg_type, last.content, last.media_meta_json, last.recalled_at !== null) : '',
    last_msg_at: last?.created_at ?? Date.now(),
    last_read_seq: count,
    unread_count: 0,
    muted: false,
    pinned: true,
    pinned_at: Date.now(),
    role: 'member',
    peer: {
      id: peerUserId,
      handle: 'diagnostics_bot',
      display_name: '虚拟滚动压测对端',
      avatar_sha256: null,
      created_at: baseTs,
      updated_at: baseTs,
    },
    peer_remark: null,
    created_at: baseTs,
    updated_at: last?.created_at ?? Date.now(),
  };

  return { conversation, messages };
}
