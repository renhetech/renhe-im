/**
 * Reactive Svelte 5 IM store coordinating:
 * - IndexedDB local-first cache (conversations, messages, drafts, outbox, local_sync_seq)
 * - WSS binary client + exponential-backoff reconnect
 * - Dual-sequence gap detection + POST /api/sync/diff (including reset_required)
 * - Offline outbox with idempotent client_msg_id retries
 * - Friends, Conversations, Group management, Read receipts, Recall, Typing, Presence
 * - Signed media URL cache & 10,000-message diagnostics mode
 */

import { ApiError, type ApiClient } from './api.ts';
import type { ConversationRecord, DraftRecord, MessageRecord, OutboxRecord, UserLocalDB } from './db.ts';
import type { Frame } from './proto.ts';
import type { PublicUser } from './session.ts';
import {
  applyRecallToMessages,
  generateClientMsgId,
  generateSyntheticThread,
  getCachedAvatarUrl,
  hasSyncGap,
  hydrateConversationsFromRecords,
  makeMessagePreview,
  mergeMessages,
  protoToMessage,
  resolveSendAckSyncAction,
  resolveSyncEventSideEffects,
  sortConversations,
  SYNTHETIC_CONV_ID,
} from './sync.ts';
import type {
  ChatMessageItem,
  ConnectionStatus,
  ConversationDetail,
  ConversationSummary,
  FriendsOverview,
  MediaMeta,
  MemberRole,
  Message,
  MessageType,
} from './types.ts';
import { RenheWsClient } from './ws.ts';

function msgToRecord(m: ChatMessageItem): MessageRecord {
  return {
    id: m.id,
    conv_id: m.conv_id,
    conv_seq: m.conv_seq,
    sender_id: m.sender_id,
    client_msg_id: m.client_msg_id,
    msg_type: m.msg_type,
    content: m.content,
    media_sha256: m.media_sha256,
    media_meta_json: m.media_meta_json,
    reply_to_id: m.reply_to_id,
    reply_snapshot_json: m.reply_snapshot ? JSON.stringify(m.reply_snapshot) : null,
    recalled_at: m.recalled_at,
    recalled_by: m.recalled_by,
    created_at: m.created_at,
  };
}

function recordToMsg(r: MessageRecord): ChatMessageItem {
  let replySnapshot = null;
  if (r.reply_snapshot_json) {
    try {
      replySnapshot = JSON.parse(r.reply_snapshot_json);
    } catch {
      replySnapshot = null;
    }
  }
  return {
    id: r.id,
    conv_id: r.conv_id,
    conv_seq: r.conv_seq,
    sender_id: r.sender_id,
    client_msg_id: r.client_msg_id,
    msg_type: (r.msg_type || 'text') as MessageType,
    content: r.content,
    media_sha256: r.media_sha256,
    media_meta_json: r.media_meta_json,
    reply_to_id: r.reply_to_id,
    reply_snapshot: replySnapshot,
    cipher_suite: 0,
    recalled_at: r.recalled_at,
    recalled_by: r.recalled_by,
    created_at: r.created_at,
    local_status: 'sent',
  };
}

function convToRecord(c: ConversationSummary): ConversationRecord {
  return {
    id: c.id,
    kind: c.kind,
    title: c.title ?? '',
    avatar_sha256: c.avatar_sha256,
    owner_id: c.owner_id,
    role: c.role,
    peer: c.peer,
    peer_remark: c.peer_remark,
    pinned: c.pinned,
    muted: c.muted,
    unread_count: c.unread_count,
    last_seq: c.last_seq,
    last_read_seq: c.last_read_seq,
    last_msg_preview: c.last_msg_preview ?? '',
    last_msg_at: c.last_msg_at ?? c.updated_at,
    updated_at: c.updated_at,
  };
}

const AVATAR_FAILURE_COOLDOWN_MS = 60_000;

interface CachedSignedUrl {
  url: string;
  expiresAtMs: number;
}

export interface ImStoreOptions {
  api: ApiClient;
  baseUrl: string;
  userId: string;
  getDb: () => UserLocalDB | null;
  onUserUpdated?: (user: PublicUser) => void;
  onKicked: (reason: string, message: string) => void;
}

export class ImStore {
  private readonly api: ApiClient;
  private readonly baseUrl: string;
  readonly userId: string;
  private readonly getDb: () => UserLocalDB | null;
  private readonly onUserUpdated?: (user: PublicUser) => void;
  private readonly onKicked: (reason: string, message: string) => void;

  private ws: RenheWsClient | null = null;
  private destroyed = false;
  private syncRunning = false;
  private syncQueued = false;
  private flushingOutbox = false;
  private lastTypingSentAt = 0;
  private signedUrlCache = new Map<string, CachedSignedUrl>();
  private avatarFetchInflight = new Set<string>();
  private avatarFailureUntil = new Map<string, number>();
  private typingTimers = new Map<string, ReturnType<typeof setTimeout>>();

  // --- Reactive State ---
  connectionStatus = $state<ConnectionStatus>('connecting');
  myAvatarSha256 = $state<string | null>(null);
  avatarUrls = $state<Record<string, string>>({});
  conversations = $state<ConversationSummary[]>([]);
  activeConvId = $state<string | null>(null);
  messagesByConv = $state<Record<string, ChatMessageItem[]>>({});
  hasMoreByConv = $state<Record<string, boolean>>({});
  loadingMoreByConv = $state<Record<string, boolean>>({});
  detailByConv = $state<Record<string, ConversationDetail>>({});
  drafts = $state<Record<string, DraftRecord>>({});
  friends = $state<FriendsOverview>({ accepted: [], pending_in: [], pending_out: [] });
  typingByConv = $state<Record<string, Record<string, boolean>>>({});
  presenceByUser = $state<Record<string, { online: boolean; last_seen_at: number }>>({});
  localSyncSeq = $state<number>(0);
  syncBannerNotice = $state<string | null>(null);
  loadingInitial = $state<boolean>(true);
  highlightMsgId = $state<string | null>(null);
  syntheticConv = $state<ConversationSummary | null>(null);

  // Derived getters
  get totalUnread(): number {
    let sum = 0;
    for (const c of this.conversations) {
      if (!c.muted && c.unread_count > 0) {
        sum += c.unread_count;
      }
    }
    return sum;
  }

  get pendingFriendCount(): number {
    return this.friends.pending_in.length;
  }

  get activeConversation(): ConversationSummary | null {
    if (!this.activeConvId) return null;
    if (this.activeConvId === SYNTHETIC_CONV_ID && this.syntheticConv) {
      return this.syntheticConv;
    }
    return this.conversations.find((c) => c.id === this.activeConvId) ?? null;
  }

  get activeMessages(): ChatMessageItem[] {
    if (!this.activeConvId) return [];
    return this.messagesByConv[this.activeConvId] ?? [];
  }

  get activeDetail(): ConversationDetail | null {
    if (!this.activeConvId || this.activeConvId === SYNTHETIC_CONV_ID) return null;
    return this.detailByConv[this.activeConvId] ?? null;
  }

  constructor(opts: ImStoreOptions) {
    this.api = opts.api;
    this.baseUrl = opts.baseUrl;
    this.userId = opts.userId;
    this.getDb = opts.getDb;
    this.onUserUpdated = opts.onUserUpdated;
    this.onKicked = opts.onKicked;
  }

  async start(): Promise<void> {
    if (this.destroyed) return;
    await this.hydrateFromLocalDb();

    // Fetch authoritative sliding-window conversations & friends first.
    await Promise.allSettled([this.refreshConversations(), this.refreshFriends()]);
    this.loadingInitial = false;

    // Catch up any missed sync events before live traffic.
    if (this.localSyncSeq > 0) {
      await this.runSyncDiff();
    }

    if (this.destroyed) return;
    this.ws = new RenheWsClient({
      baseUrl: this.baseUrl,
      getTicket: async () => (await this.api.getWsTicket()).ticket,
      onStatus: (status) => {
        if (!this.destroyed) this.connectionStatus = status;
      },
      onFrame: (frame) => {
        if (!this.destroyed) void this.handleFrame(frame);
      },
      onKick: (reason, message) => {
        if (this.destroyed) return;
        if (reason === 'sync_reset') {
          this.syncBannerNotice = '同步游标已超出保留窗口，正在刷新会话列表…';
          void this.performFullReset();
          return;
        }
        this.onKicked(reason, message);
      },
      onConnected: () => {
        if (this.destroyed) return;
        void this.onWsConnected();
      },
    });
    this.ws.start();
  }

  destroy(): void {
    this.destroyed = true;
    this.ws?.close();
    this.ws = null;
    for (const timer of this.typingTimers.values()) clearTimeout(timer);
    this.typingTimers.clear();
  }

  private async onWsConnected(): Promise<void> {
    if (this.localSyncSeq > 0) {
      await this.runSyncDiff();
    } else {
      await this.refreshConversations();
    }
    await this.flushOutbox();
  }

  private async hydrateFromLocalDb(): Promise<void> {
    const db = this.getDb();
    if (!db) return;
    try {
      const savedSeq = await db.getMeta<number>('local_sync_seq');
      if (typeof savedSeq === 'number' && savedSeq > 0) {
        this.localSyncSeq = savedSeq;
      }

      const [savedConvs, savedDrafts, savedOutbox] = await Promise.all([
        db.getAll<ConversationRecord>('conversations'),
        db.getAll<DraftRecord>('drafts'),
        db.getAll<OutboxRecord>('outbox'),
      ]);

      this.conversations = hydrateConversationsFromRecords(savedConvs, this.conversations);

      const nextDrafts: Record<string, DraftRecord> = {};
      for (const d of savedDrafts) {
        nextDrafts[d.conv_id] = d;
      }
      this.drafts = nextDrafts;

      // Re-surface pending offline outbox items as optimistic bubbles.
      if (savedOutbox.length > 0) {
        const grouped: Record<string, ChatMessageItem[]> = {};
        for (const item of savedOutbox) {
          const optimistic: ChatMessageItem = {
            id: `tmp_${item.client_msg_id}`,
            conv_id: item.conv_id,
            conv_seq: 0,
            sender_id: this.userId,
            client_msg_id: item.client_msg_id,
            msg_type: (item.msg_type || 'text') as MessageType,
            content: item.content,
            media_sha256: item.media_sha256,
            media_meta_json: item.media_meta_json,
            reply_to_id: item.reply_to_id,
            reply_snapshot: null,
            cipher_suite: 0,
            recalled_at: null,
            recalled_by: null,
            created_at: item.created_at,
            local_status: item.status === 'failed' ? 'failed' : 'pending',
          };
          (grouped[item.conv_id] ??= []).push(optimistic);
        }
        const nextMap = { ...this.messagesByConv };
        for (const [cid, list] of Object.entries(grouped)) {
          nextMap[cid] = mergeMessages(nextMap[cid] ?? [], list);
        }
        this.messagesByConv = nextMap;
      }
    } catch {
      // Ignore corrupt local cache silently; server remains source of truth.
    }
  }

  private async persistLocalSyncSeq(seq: number): Promise<void> {
    if (seq <= this.localSyncSeq) return;
    this.localSyncSeq = seq;
    const db = this.getDb();
    if (db) {
      await db.setMeta('local_sync_seq', seq).catch(() => {});
    }
  }

  async refreshConversations(): Promise<void> {
    try {
      const page = await this.api.listConversations(100);
      this.conversations = sortConversations(page.conversations);
      if (page.user_sync_seq > this.localSyncSeq && this.localSyncSeq === 0) {
        await this.persistLocalSyncSeq(page.user_sync_seq);
      } else if (hasSyncGap(this.localSyncSeq, page.user_sync_seq)) {
        void this.runSyncDiff();
      }
      const db = this.getDb();
      if (db) {
        await db.putMany('conversations', page.conversations.map(convToRecord)).catch(() => {});
      }
    } catch {
      // Network error keeps existing cached list visible.
    }
  }

  async refreshFriends(): Promise<void> {
    try {
      this.friends = await this.api.listFriends();
    } catch {
      // Ignore transient failure.
    }
  }

  async performFullReset(): Promise<void> {
    const db = this.getDb();
    if (db) {
      await Promise.all([db.clear('conversations'), db.clear('messages')]).catch(() => {});
    }
    this.localSyncSeq = 0;
    const page = await this.api.listConversations(100).catch(() => null);
    if (page) {
      this.conversations = sortConversations(page.conversations);
      this.localSyncSeq = page.user_sync_seq;
      if (db) {
        await db.setMeta('local_sync_seq', page.user_sync_seq).catch(() => {});
        await db.putMany('conversations', page.conversations.map(convToRecord)).catch(() => {});
      }
    }
    if (this.activeConvId && this.activeConvId !== SYNTHETIC_CONV_ID) {
      await this.loadLatestMessages(this.activeConvId, true);
    }
    this.syncBannerNotice = null;
  }

  async runSyncDiff(): Promise<void> {
    if (this.syncRunning) {
      this.syncQueued = true;
      return;
    }
    this.syncRunning = true;
    try {
      let hasMore = true;
      let safetyLoops = 0;
      while (hasMore && safetyLoops < 20 && !this.destroyed) {
        safetyLoops += 1;
        const diff = await this.api.syncDiff(this.localSyncSeq, 100);
        if (diff.reset_required) {
          await this.performFullReset();
          return;
        }
        let needsConvRefresh = false;
        let needsFriendRefresh = false;
        let needsActiveConvDetail = false;
        let needsSelfProfile = false;
        let clearAllAvatarFailures = false;
        const avatarFailureShasToClear = new Set<string>();

        for (const ev of diff.events) {
          if (ev.event_type === 'message_new') {
            try {
              const msg = JSON.parse(ev.payload_json) as Message;
              this.applyIncomingMessage(msg, false);
            } catch {
              needsConvRefresh = true;
            }
          } else if (ev.event_type === 'message_recall') {
            try {
              const data = JSON.parse(ev.payload_json) as {
                conv_id: string;
                msg_id: string;
                recalled_by: string;
                recalled_at: number;
              };
              this.applyRecall(data.conv_id, data.msg_id, data.recalled_by, data.recalled_at);
            } catch {
              needsConvRefresh = true;
            }
          } else if (ev.event_type === 'read_receipt') {
            try {
              const data = JSON.parse(ev.payload_json) as {
                conv_id: string;
                user_id: string;
                last_read_seq: number;
              };
              this.applyReadReceipt(data.conv_id, data.user_id, data.last_read_seq);
            } catch {
              needsConvRefresh = true;
            }
          } else {
            const fx = resolveSyncEventSideEffects(ev.event_type, ev.payload_json, {
              eventConvId: ev.conv_id,
              activeConvId: this.activeConvId,
              myUserId: this.userId,
            });
            if (fx.invalidateAvatarFailure === 'all') {
              clearAllAvatarFailures = true;
            } else if (fx.invalidateAvatarFailure) {
              avatarFailureShasToClear.add(fx.invalidateAvatarFailure);
            }
            if (fx.refreshConversations) needsConvRefresh = true;
            if (fx.refreshFriends) needsFriendRefresh = true;
            if (fx.refreshActiveConvDetail) needsActiveConvDetail = true;
            if (fx.refreshSelfProfile) needsSelfProfile = true;
            if (
              !fx.refreshConversations &&
              !fx.refreshFriends &&
              !fx.refreshActiveConvDetail &&
              !fx.refreshSelfProfile
            ) {
              needsConvRefresh = true;
            }
          }
          if (ev.user_sync_seq > this.localSyncSeq) {
            await this.persistLocalSyncSeq(ev.user_sync_seq);
          }
        }

        if (clearAllAvatarFailures) {
          this.avatarFailureUntil.clear();
        } else {
          for (const sha of avatarFailureShasToClear) {
            this.avatarFailureUntil.delete(sha);
          }
        }
        if (diff.latest_seq > this.localSyncSeq && diff.events.length === 0) {
          await this.persistLocalSyncSeq(diff.latest_seq);
        }
        if (needsConvRefresh) await this.refreshConversations();
        if (needsFriendRefresh) await this.refreshFriends();
        if (needsActiveConvDetail && this.activeConvId && this.activeConvId !== SYNTHETIC_CONV_ID) {
          await this.refreshConversationDetail(this.activeConvId);
        }
        if (needsSelfProfile) await this.refreshSelfProfile();
        hasMore = diff.has_more;
      }
    } catch {
      // Next reconnect will re-attempt sync/diff.
    } finally {
      this.syncRunning = false;
      if (this.syncQueued && !this.destroyed) {
        this.syncQueued = false;
        void this.runSyncDiff();
      }
    }
  }

  private async handleFrame(frame: Frame): Promise<void> {
    switch (frame.payload.kind) {
      case 'sync_event': {
        const ev = frame.payload.data;
        if (hasSyncGap(this.localSyncSeq, ev.user_sync_seq)) {
          void this.runSyncDiff();
          return;
        }
        if (ev.event_type === 'message_new' && ev.msg) {
          this.applyIncomingMessage(protoToMessage(ev.msg), true);
        } else if (ev.event_type === 'message_recall') {
          try {
            const p = JSON.parse(ev.payload_json) as {
              conv_id: string;
              msg_id: string;
              recalled_by: string;
              recalled_at: number;
            };
            this.applyRecall(p.conv_id || ev.conv_id, p.msg_id, p.recalled_by, p.recalled_at);
          } catch {
            void this.refreshConversations();
          }
        } else if (ev.event_type === 'read_receipt') {
          try {
            const p = JSON.parse(ev.payload_json) as {
              conv_id: string;
              user_id: string;
              last_read_seq: number;
            };
            this.applyReadReceipt(p.conv_id || ev.conv_id, p.user_id, p.last_read_seq);
          } catch {
            void this.refreshConversations();
          }
        } else {
          const fx = resolveSyncEventSideEffects(ev.event_type, ev.payload_json, {
            eventConvId: ev.conv_id,
            activeConvId: this.activeConvId,
            myUserId: this.userId,
          });
          if (fx.invalidateAvatarFailure === 'all') {
            this.avatarFailureUntil.clear();
          } else if (fx.invalidateAvatarFailure) {
            this.avatarFailureUntil.delete(fx.invalidateAvatarFailure);
          }
          if (fx.refreshConversations) void this.refreshConversations();
          if (fx.refreshFriends) void this.refreshFriends();
          if (fx.refreshActiveConvDetail && this.activeConvId && this.activeConvId !== SYNTHETIC_CONV_ID) {
            void this.refreshConversationDetail(this.activeConvId);
          }
          if (fx.refreshSelfProfile) void this.refreshSelfProfile();
        }
        await this.persistLocalSyncSeq(ev.user_sync_seq);
        break;
      }

      case 'recall_notify': {
        const r = frame.payload.data;
        this.applyRecall(r.conv_id, r.msg_id, r.recalled_by, r.recalled_at);
        break;
      }

      case 'read_receipt': {
        const rr = frame.payload.data;
        this.applyReadReceipt(rr.conv_id, rr.user_id, rr.last_read_seq);
        break;
      }

      case 'typing': {
        const t = frame.payload.data;
        if (t.user_id === this.userId) return;
        const timerKey = `${t.conv_id}:${t.user_id}`;
        const existingTimer = this.typingTimers.get(timerKey);
        if (existingTimer) clearTimeout(existingTimer);

        const nextConv = { ...(this.typingByConv[t.conv_id] ?? {}) };
        if (t.is_typing) {
          nextConv[t.user_id] = true;
          this.typingTimers.set(
            timerKey,
            setTimeout(() => {
              const cur = { ...(this.typingByConv[t.conv_id] ?? {}) };
              delete cur[t.user_id];
              this.typingByConv = { ...this.typingByConv, [t.conv_id]: cur };
              this.typingTimers.delete(timerKey);
            }, 4000),
          );
        } else {
          delete nextConv[t.user_id];
        }
        this.typingByConv = { ...this.typingByConv, [t.conv_id]: nextConv };
        break;
      }

      case 'presence': {
        const p = frame.payload.data;
        this.presenceByUser = {
          ...this.presenceByUser,
          [p.user_id]: { online: p.online, last_seen_at: p.last_seen_at },
        };
        break;
      }

      default:
        break;
    }
  }

  private applyIncomingMessage(msg: Message, autoMarkReadIfActive: boolean): void {
    const convId = msg.conv_id;
    const item: ChatMessageItem = { ...msg, local_status: 'sent' };
    const existing = this.messagesByConv[convId] ?? [];
    const merged = mergeMessages(existing, [item]);
    this.messagesByConv = { ...this.messagesByConv, [convId]: merged };

    // Remove matching outbox entry if it belonged to us.
    if (msg.sender_id === this.userId && msg.client_msg_id) {
      this.getDb()?.delete('outbox', msg.client_msg_id).catch(() => {});
    }
    this.getDb()?.put('messages', msgToRecord(item)).catch(() => {});

    // Clear typing badge for sender.
    if (this.typingByConv[convId]?.[msg.sender_id]) {
      const nextT = { ...this.typingByConv[convId] };
      delete nextT[msg.sender_id];
      this.typingByConv = { ...this.typingByConv, [convId]: nextT };
    }

    // Update conversation summary preview & unread count.
    const idx = this.conversations.findIndex((c) => c.id === convId);
    if (idx >= 0) {
      const cur = this.conversations[idx]!;
      const isViewing = this.activeConvId === convId && autoMarkReadIfActive;
      const isNewer = msg.conv_seq >= cur.last_seq;
      const preview = isNewer
        ? makeMessagePreview(msg.msg_type, msg.content, msg.media_meta_json, msg.recalled_at !== null)
        : cur.last_msg_preview;
      const nextSeq = Math.max(cur.last_seq, msg.conv_seq);
      const nextRead =
        isViewing || msg.sender_id === this.userId ? Math.max(cur.last_read_seq, msg.conv_seq) : cur.last_read_seq;
      const updated: ConversationSummary = {
        ...cur,
        last_seq: nextSeq,
        last_msg_id: isNewer ? msg.id : cur.last_msg_id,
        last_msg_preview: preview,
        last_msg_at: isNewer ? msg.created_at : cur.last_msg_at,
        last_read_seq: nextRead,
        unread_count: Math.max(0, nextSeq - nextRead),
        updated_at: Math.max(cur.updated_at, msg.created_at),
      };
      const copy = [...this.conversations];
      copy[idx] = updated;
      this.conversations = sortConversations(copy);
      if (isViewing && msg.sender_id !== this.userId) {
        void this.markRead(convId, msg.conv_seq);
      }
    } else {
      void this.refreshConversations();
    }
  }

  private applyRecall(convId: string, msgId: string, recalledBy: string, recalledAt: number): void {
    const existing = this.messagesByConv[convId];
    if (existing) {
      const next = applyRecallToMessages(existing, msgId, recalledBy, recalledAt);
      if (next !== existing) {
        this.messagesByConv = { ...this.messagesByConv, [convId]: next };
        const rec = next.find((m) => m.id === msgId);
        if (rec) this.getDb()?.put('messages', msgToRecord(rec)).catch(() => {});
      }
    }
    const idx = this.conversations.findIndex((c) => c.id === convId);
    if (idx >= 0 && this.conversations[idx]!.last_msg_id === msgId) {
      const copy = [...this.conversations];
      copy[idx] = { ...copy[idx]!, last_msg_preview: '[已撤回]' };
      this.conversations = copy;
    }
  }

  private applyReadReceipt(convId: string, userId: string, lastReadSeq: number): void {
    if (userId === this.userId) {
      const idx = this.conversations.findIndex((c) => c.id === convId);
      if (idx >= 0) {
        const cur = this.conversations[idx]!;
        const nextRead = Math.max(cur.last_read_seq, lastReadSeq);
        const copy = [...this.conversations];
        copy[idx] = {
          ...cur,
          last_read_seq: nextRead,
          unread_count: Math.max(0, cur.last_seq - nextRead),
        };
        this.conversations = copy;
      }
    }
    const detail = this.detailByConv[convId];
    if (detail) {
      const updatedMembers = detail.members.map((m) =>
        m.user.id === userId ? { ...m, last_read_seq: Math.max(m.last_read_seq, lastReadSeq) } : m,
      );
      this.detailByConv = {
        ...this.detailByConv,
        [convId]: { ...detail, members: updatedMembers },
      };
    }
  }

  // --- Selection & History ---

  async selectConversation(convId: string | null, opts: { highlightMsgId?: string; aroundSeq?: number } = {}): Promise<void> {
    this.activeConvId = convId;
    this.highlightMsgId = opts.highlightMsgId ?? null;
    if (!convId || convId === SYNTHETIC_CONV_ID) return;

    const conv = this.conversations.find((c) => c.id === convId);
    if (conv && conv.last_seq > conv.last_read_seq) {
      void this.markRead(convId, conv.last_seq);
    }

    // Load cached rows instantaneously from IndexedDB first.
    const db = this.getDb();
    if (db && !(this.messagesByConv[convId]?.length)) {
      const cached = await db.getMessagesByConv(convId).catch(() => []);
      if (cached.length > 0 && this.activeConvId === convId) {
        this.messagesByConv = {
          ...this.messagesByConv,
          [convId]: mergeMessages(this.messagesByConv[convId] ?? [], cached.map(recordToMsg)),
        };
      }
    }

    if (opts.aroundSeq !== undefined) {
      await this.loadMessagesAround(convId, opts.aroundSeq);
    } else {
      await this.loadLatestMessages(convId, false);
    }
    void this.refreshConversationDetail(convId);
  }

  async loadLatestMessages(convId: string, replace = false): Promise<void> {
    try {
      const page = await this.api.listMessages(convId, { limit: 50 });
      const incoming = page.messages.map((m) => ({ ...m, local_status: 'sent' as const }));
      const base = replace ? [] : (this.messagesByConv[convId] ?? []);
      this.messagesByConv = {
        ...this.messagesByConv,
        [convId]: mergeMessages(base, incoming),
      };
      this.hasMoreByConv = { ...this.hasMoreByConv, [convId]: page.has_more };
      const db = this.getDb();
      if (db && incoming.length > 0) {
        await db.putMany('messages', incoming.map(msgToRecord)).catch(() => {});
      }
    } catch {
      // Offline keeps local cache visible.
    }
  }

  async loadMessagesAround(convId: string, targetSeq: number): Promise<void> {
    try {
      const [before, after] = await Promise.all([
        this.api.listMessages(convId, { before_seq: targetSeq + 1, limit: 30 }),
        this.api.listMessages(convId, { after_seq: targetSeq, limit: 30 }),
      ]);
      const combined = [...before.messages, ...after.messages].map((m) => ({
        ...m,
        local_status: 'sent' as const,
      }));
      this.messagesByConv = {
        ...this.messagesByConv,
        [convId]: mergeMessages(this.messagesByConv[convId] ?? [], combined),
      };
      this.hasMoreByConv = { ...this.hasMoreByConv, [convId]: before.has_more };
    } catch {
      await this.loadLatestMessages(convId, false);
    }
  }

  async loadOlderMessages(convId: string): Promise<number> {
    if (convId === SYNTHETIC_CONV_ID) return 0;
    if (this.loadingMoreByConv[convId] || !this.hasMoreByConv[convId]) return 0;

    const current = this.messagesByConv[convId] ?? [];
    const confirmedSeqs = current.filter((m) => m.conv_seq > 0).map((m) => m.conv_seq);
    const earliest = confirmedSeqs.length > 0 ? Math.min(...confirmedSeqs) : 0;
    if (earliest <= 1) {
      this.hasMoreByConv = { ...this.hasMoreByConv, [convId]: false };
      return 0;
    }

    this.loadingMoreByConv = { ...this.loadingMoreByConv, [convId]: true };
    try {
      const page = await this.api.listMessages(convId, { before_seq: earliest, limit: 50 });
      const incoming = page.messages.map((m) => ({ ...m, local_status: 'sent' as const }));
      const beforeCount = (this.messagesByConv[convId] ?? []).length;
      const merged = mergeMessages(this.messagesByConv[convId] ?? [], incoming);
      this.messagesByConv = { ...this.messagesByConv, [convId]: merged };
      this.hasMoreByConv = { ...this.hasMoreByConv, [convId]: page.has_more };
      const db = this.getDb();
      if (db && incoming.length > 0) {
        await db.putMany('messages', incoming.map(msgToRecord)).catch(() => {});
      }
      return Math.max(0, merged.length - beforeCount);
    } catch {
      return 0;
    } finally {
      this.loadingMoreByConv = { ...this.loadingMoreByConv, [convId]: false };
    }
  }

  async refreshConversationDetail(convId: string): Promise<void> {
    if (convId === SYNTHETIC_CONV_ID) return;
    try {
      const detail = await this.api.getConversation(convId);
      this.detailByConv = { ...this.detailByConv, [convId]: detail };
      const idx = this.conversations.findIndex((c) => c.id === convId);
      if (idx >= 0) {
        const copy = [...this.conversations];
        copy[idx] = detail.conversation;
        this.conversations = sortConversations(copy);
      }
    } catch {
      // Ignore transient failure.
    }
  }

  async markRead(convId: string, lastReadSeq: number): Promise<void> {
    if (convId === SYNTHETIC_CONV_ID || lastReadSeq <= 0) return;
    // Optimistically clear local unread badge immediately.
    const idx = this.conversations.findIndex((c) => c.id === convId);
    if (idx >= 0) {
      const cur = this.conversations[idx]!;
      if (lastReadSeq > cur.last_read_seq) {
        const copy = [...this.conversations];
        copy[idx] = {
          ...cur,
          last_read_seq: lastReadSeq,
          unread_count: Math.max(0, cur.last_seq - lastReadSeq),
        };
        this.conversations = copy;
      }
    }
    const sent = this.ws?.sendReadReceipt(convId, lastReadSeq) ?? false;
    if (!sent) {
      await this.api.markRead(convId, lastReadSeq).catch(() => {});
    }
  }

  // --- Drafts ---

  saveDraft(convId: string, text: string, replyToId: string | null): void {
    if (!convId || convId === SYNTHETIC_CONV_ID) return;
    const rec: DraftRecord = { conv_id: convId, text, reply_to_id: replyToId, updated_at: Date.now() };
    this.drafts = { ...this.drafts, [convId]: rec };
    const db = this.getDb();
    if (db) {
      if (!text && !replyToId) {
        void db.delete('drafts', convId).catch(() => {});
      } else {
        void db.put('drafts', rec).catch(() => {});
      }
    }
  }

  // --- Sending & Outbox ---

  async sendMessage(params: {
    convId: string;
    msgType: MessageType;
    content: string;
    mediaSha256?: string | null;
    mediaMeta?: MediaMeta | null;
    replyTo?: ChatMessageItem | null;
    existingClientMsgId?: string;
  }): Promise<void> {
    const clientMsgId = params.existingClientMsgId ?? generateClientMsgId();
    const mediaMetaJson = params.mediaMeta ? JSON.stringify(params.mediaMeta) : null;
    const now = Date.now();

    // Synthetic diagnostics thread appends locally without hitting backend.
    if (params.convId === SYNTHETIC_CONV_ID) {
      const cur = this.messagesByConv[SYNTHETIC_CONV_ID] ?? [];
      const nextSeq = (cur[cur.length - 1]?.conv_seq ?? 0) + 1;
      const syntheticMsg: ChatMessageItem = {
        id: `syn_${nextSeq}`,
        conv_id: SYNTHETIC_CONV_ID,
        conv_seq: nextSeq,
        sender_id: this.userId,
        client_msg_id: clientMsgId,
        msg_type: params.msgType,
        content: params.content,
        media_sha256: null,
        media_meta_json: mediaMetaJson,
        reply_to_id: params.replyTo?.id ?? null,
        reply_snapshot: params.replyTo
          ? {
              sender_name: params.replyTo.sender_id === this.userId ? '我' : '对端',
              preview: makeMessagePreview(
                params.replyTo.msg_type,
                params.replyTo.content,
                params.replyTo.media_meta_json,
                params.replyTo.recalled_at !== null,
              ),
              msg_type: params.replyTo.msg_type,
            }
          : null,
        cipher_suite: 0,
        recalled_at: null,
        recalled_by: null,
        created_at: now,
        local_status: 'sent',
      };
      this.messagesByConv = {
        ...this.messagesByConv,
        [SYNTHETIC_CONV_ID]: [...cur, syntheticMsg],
      };
      return;
    }

    const outboxRec: OutboxRecord = {
      client_msg_id: clientMsgId,
      conv_id: params.convId,
      msg_type: params.msgType,
      content: params.content,
      media_sha256: params.mediaSha256 ?? null,
      media_meta_json: mediaMetaJson,
      reply_to_id: params.replyTo?.id ?? null,
      status: 'pending',
      attempts: 1,
      created_at: now,
    };
    await this.getDb()?.put('outbox', outboxRec).catch(() => {});

    const optimistic: ChatMessageItem = {
      id: `tmp_${clientMsgId}`,
      conv_id: params.convId,
      conv_seq: 0,
      sender_id: this.userId,
      client_msg_id: clientMsgId,
      msg_type: params.msgType,
      content: params.content,
      media_sha256: params.mediaSha256 ?? null,
      media_meta_json: mediaMetaJson,
      reply_to_id: params.replyTo?.id ?? null,
      reply_snapshot: params.replyTo
        ? {
            sender_name: this.lookupMemberName(params.convId, params.replyTo.sender_id),
            preview: makeMessagePreview(
              params.replyTo.msg_type,
              params.replyTo.content,
              params.replyTo.media_meta_json,
              params.replyTo.recalled_at !== null,
            ),
            msg_type: params.replyTo.msg_type,
          }
        : null,
      cipher_suite: 0,
      recalled_at: null,
      recalled_by: null,
      created_at: now,
      local_status: this.ws?.isOpen ? 'sending' : 'pending',
    };

    this.messagesByConv = {
      ...this.messagesByConv,
      [params.convId]: mergeMessages(this.messagesByConv[params.convId] ?? [], [optimistic]),
    };

    await this.dispatchOutboxRecord(outboxRec, optimistic);
  }

  private async dispatchOutboxRecord(rec: OutboxRecord, snapshot?: ChatMessageItem): Promise<boolean> {
    if (this.ws?.isOpen) {
      try {
        const ack = await this.ws.sendMsg({
          conv_id: rec.conv_id,
          client_msg_id: rec.client_msg_id,
          msg_type: rec.msg_type,
          content: rec.content,
          media_sha256: rec.media_sha256 ?? '',
          media_meta_json: rec.media_meta_json ?? '',
          reply_to_id: rec.reply_to_id ?? '',
        });

        if (ack.error_code) {
          this.markLocalFailure(rec.conv_id, rec.client_msg_id, ack.error_message || ack.error_code);
          await this.getDb()?.put('outbox', { ...rec, status: 'failed' }).catch(() => {});
          return false;
        }

        const confirmed: Message = {
          id: ack.msg_id,
          conv_id: ack.conv_id,
          conv_seq: ack.conv_seq,
          sender_id: this.userId,
          client_msg_id: ack.client_msg_id,
          msg_type: (rec.msg_type || 'text') as MessageType,
          content: rec.content,
          media_sha256: rec.media_sha256,
          media_meta_json: rec.media_meta_json,
          reply_to_id: rec.reply_to_id,
          reply_snapshot: snapshot?.reply_snapshot ?? null,
          cipher_suite: 0,
          recalled_at: null,
          recalled_by: null,
          created_at: ack.created_at || rec.created_at,
        };
        this.applyIncomingMessage(confirmed, false);
        await this.getDb()?.delete('outbox', rec.client_msg_id).catch(() => {});
        const syncAction = resolveSendAckSyncAction(this.localSyncSeq, ack.user_sync_seq);
        if (syncAction === 'sync_diff') {
          await this.runSyncDiff();
        } else if (syncAction === 'advance') {
          await this.persistLocalSyncSeq(ack.user_sync_seq);
        }
        return true;
      } catch {
        // Leave in outbox as pending so next reconnect retries with same client_msg_id.
        this.markLocalStatus(rec.conv_id, rec.client_msg_id, 'pending');
        return false;
      }
    }

    // Keep offline outbox items as `pending` until WS reconnects.
    this.markLocalStatus(rec.conv_id, rec.client_msg_id, 'pending');
    return false;
  }

  private markLocalStatus(convId: string, clientMsgId: string, status: 'pending' | 'sending' | 'failed'): void {
    const list = this.messagesByConv[convId];
    if (!list) return;
    this.messagesByConv = {
      ...this.messagesByConv,
      [convId]: list.map((m) => (m.client_msg_id === clientMsgId ? { ...m, local_status: status } : m)),
    };
  }

  private markLocalFailure(convId: string, clientMsgId: string, error: string): void {
    const list = this.messagesByConv[convId];
    if (!list) return;
    this.messagesByConv = {
      ...this.messagesByConv,
      [convId]: list.map((m) =>
        m.client_msg_id === clientMsgId ? { ...m, local_status: 'failed', local_error: error } : m,
      ),
    };
  }

  async retryOutboxItem(convId: string, clientMsgId: string): Promise<void> {
    const db = this.getDb();
    const rec = db ? await db.get<OutboxRecord>('outbox', clientMsgId) : undefined;
    if (!rec) {
      const msg = (this.messagesByConv[convId] ?? []).find((m) => m.client_msg_id === clientMsgId);
      if (!msg) return;
      const fallback: OutboxRecord = {
        client_msg_id: msg.client_msg_id,
        conv_id: msg.conv_id,
        msg_type: msg.msg_type,
        content: msg.content,
        media_sha256: msg.media_sha256,
        media_meta_json: msg.media_meta_json,
        reply_to_id: msg.reply_to_id,
        status: 'pending',
        attempts: 1,
        created_at: msg.created_at,
      };
      await this.dispatchOutboxRecord(fallback, msg);
      return;
    }
    this.markLocalStatus(convId, clientMsgId, 'sending');
    const existingMsg = (this.messagesByConv[convId] ?? []).find((m) => m.client_msg_id === clientMsgId);
    await this.dispatchOutboxRecord({ ...rec, attempts: rec.attempts + 1 }, existingMsg);
  }

  async flushOutbox(): Promise<void> {
    if (this.flushingOutbox || !this.ws?.isOpen) return;
    const db = this.getDb();
    if (!db) return;
    this.flushingOutbox = true;
    try {
      const items = await db.getAll<OutboxRecord>('outbox');
      items.sort((a, b) => a.created_at - b.created_at);
      for (const rec of items) {
        if (rec.status === 'failed') continue;
        if (!this.ws?.isOpen || this.destroyed) break;
        const existingMsg = (this.messagesByConv[rec.conv_id] ?? []).find(
          (m) => m.client_msg_id === rec.client_msg_id,
        );
        await this.dispatchOutboxRecord(rec, existingMsg);
      }
    } finally {
      this.flushingOutbox = false;
    }
  }

  async uploadAndSendMedia(params: {
    convId: string;
    file: File | Blob;
    filename: string;
    msgType: 'image' | 'file' | 'voice';
    durationMs?: number;
    replyTo?: ChatMessageItem | null;
  }): Promise<void> {
    const uploaded = await this.api.uploadMedia(params.file, {
      filename: params.filename,
      duration_ms: params.durationMs,
    });
    const meta: MediaMeta = {
      width: uploaded.width,
      height: uploaded.height,
      duration_ms: uploaded.duration_ms ?? params.durationMs,
      file_name: params.filename,
      mime: uploaded.mime,
      size: uploaded.size_bytes,
      is_inline_safe: uploaded.is_inline_safe,
    };
    await this.sendMessage({
      convId: params.convId,
      msgType: params.msgType,
      content: '',
      mediaSha256: uploaded.sha256,
      mediaMeta: meta,
      replyTo: params.replyTo,
    });
  }

  async recallMessage(convId: string, msgId: string): Promise<void> {
    if (convId === SYNTHETIC_CONV_ID) {
      this.applyRecall(convId, msgId, this.userId, Date.now());
      return;
    }
    const resp = await this.api.recallMessage(convId, msgId);
    this.applyRecall(convId, resp.message.id, resp.message.recalled_by ?? this.userId, resp.message.recalled_at ?? Date.now());
  }

  sendTyping(convId: string, isTyping: boolean): void {
    if (!convId || convId === SYNTHETIC_CONV_ID || !this.ws?.isOpen) return;
    const now = Date.now();
    if (isTyping && now - this.lastTypingSentAt < 2000) return;
    this.lastTypingSentAt = now;
    this.ws.sendTyping(convId, isTyping);
  }

  // --- Signed Media URL Cache ---

  async getSignedMediaUrl(sha256: string, name?: string): Promise<string> {
    const now = Date.now();
    const cached = this.signedUrlCache.get(sha256);
    if (cached && cached.expiresAtMs - 30_000 > now) {
      if (name) {
        const sep = cached.url.includes('?') ? '&' : '?';
        return `${cached.url}${sep}name=${encodeURIComponent(name)}`;
      }
      return cached.url;
    }
    const signed = await this.api.signMedia(sha256);
    const fullUrl = this.api.mediaDownloadUrl(sha256, signed.token);
    this.avatarFailureUntil.delete(sha256);
    this.signedUrlCache.set(sha256, {
      url: fullUrl,
      expiresAtMs: signed.expires_at * 1000,
    });
    return this.api.mediaDownloadUrl(sha256, signed.token, name);
  }

  private async refreshSelfProfile(): Promise<void> {
    try {
      const fresh = await this.api.getMe();
      if (this.destroyed) return;
      this.myAvatarSha256 = fresh.avatar_sha256;
      if (fresh.avatar_sha256) {
        this.avatarFailureUntil.delete(fresh.avatar_sha256);
      }
      this.onUserUpdated?.(fresh);
    } catch {
      // Keep local profile state on transient failure; auth loss is handled by ApiClient.
    }
  }

  /**
   * Return a reactive signed image URL for an avatar SHA-256 (or null while loading / unset).
   * Deduplicates concurrent signing requests, cools down after failures to avoid retry storms,
   * and refreshes automatically before expiry.
   */
  avatarUrl(sha256: string | null | undefined): string | null {
    if (!sha256) return null;
    const cached = this.signedUrlCache.get(sha256);
    const state = getCachedAvatarUrl(sha256, Date.now(), {
      signedExpiresAtMs: cached?.expiresAtMs,
      reactiveUrl: this.avatarUrls[sha256],
      signedUrl: cached?.url,
      failedUntilMs: this.avatarFailureUntil.get(sha256),
    });
    if (state.shouldFetch && !this.avatarFetchInflight.has(sha256)) {
      this.avatarFetchInflight.add(sha256);
      void this.getSignedMediaUrl(sha256)
        .then((url) => {
          this.avatarFailureUntil.delete(sha256);
          if (!this.destroyed) {
            this.avatarUrls = { ...this.avatarUrls, [sha256]: url };
          }
        })
        .catch(() => {
          // Negative-cache cooldown avoids 403/404/offline retry storms on re-render.
          if (!this.destroyed) {
            this.avatarFailureUntil.set(sha256, Date.now() + AVATAR_FAILURE_COOLDOWN_MS);
            if (sha256 in this.avatarUrls) {
              const next = { ...this.avatarUrls };
              delete next[sha256];
              this.avatarUrls = next;
            }
          }
        })
        .finally(() => {
          this.avatarFetchInflight.delete(sha256);
        });
    }
    return state.url;
  }

  lookupMemberAvatar(convId: string, userId: string): string | null {
    if (userId === this.userId) return this.avatarUrl(this.myAvatarSha256);
    if (convId === SYNTHETIC_CONV_ID) return null;
    const detail = this.detailByConv[convId];
    if (detail) {
      const m = detail.members.find((x) => x.user.id === userId);
      if (m) return this.avatarUrl(m.user.avatar_sha256);
    }
    const conv = this.conversations.find((c) => c.id === convId);
    if (conv?.peer?.id === userId) {
      return this.avatarUrl(conv.peer.avatar_sha256);
    }
    return null;
  }

  // --- Preferences & Group Management ---

  async togglePin(convId: string): Promise<void> {
    const cur = this.conversations.find((c) => c.id === convId);
    if (!cur) return;
    const resp = await this.api.patchPreferences(convId, { pinned: !cur.pinned });
    this.upsertConversation(resp.conversation);
  }

  async toggleMute(convId: string): Promise<void> {
    const cur = this.conversations.find((c) => c.id === convId);
    if (!cur) return;
    const resp = await this.api.patchPreferences(convId, { muted: !cur.muted });
    this.upsertConversation(resp.conversation);
  }

  upsertConversation(conv: ConversationSummary): void {
    const idx = this.conversations.findIndex((c) => c.id === conv.id);
    const copy = [...this.conversations];
    if (idx >= 0) copy[idx] = conv;
    else copy.push(conv);
    this.conversations = sortConversations(copy);
  }

  async openDirectChat(peerId: string): Promise<ConversationSummary> {
    const resp = await this.api.createDirect(peerId);
    this.upsertConversation(resp.conversation);
    await this.selectConversation(resp.conversation.id);
    return resp.conversation;
  }

  async createGroupChat(title: string, memberIds: string[]): Promise<ConversationSummary> {
    const resp = await this.api.createGroup(title, memberIds);
    this.upsertConversation(resp.conversation);
    if (resp.system_message) {
      this.applyIncomingMessage(resp.system_message, false);
    }
    await this.selectConversation(resp.conversation.id);
    return resp.conversation;
  }

  async renameGroup(convId: string, title: string): Promise<void> {
    const resp = await this.api.patchConversation(convId, { title });
    this.upsertConversation(resp.conversation);
    if (resp.system_message) this.applyIncomingMessage(resp.system_message, false);
    await this.refreshConversationDetail(convId);
  }

  async inviteMembers(convId: string, userIds: string[]): Promise<void> {
    const resp = await this.api.addMembers(convId, userIds);
    if (resp.system_message) this.applyIncomingMessage(resp.system_message, false);
    await this.refreshConversationDetail(convId);
  }

  async removeMember(convId: string, userId: string): Promise<void> {
    const resp = await this.api.removeMember(convId, userId);
    if (userId === this.userId) {
      this.conversations = this.conversations.filter((c) => c.id !== convId);
      if (this.activeConvId === convId) this.activeConvId = null;
      return;
    }
    if (resp.system_message) this.applyIncomingMessage(resp.system_message, false);
    await this.refreshConversationDetail(convId);
  }

  async setMemberRole(convId: string, userId: string, role: MemberRole): Promise<void> {
    const resp = await this.api.updateMemberRole(convId, userId, role);
    if (resp.system_message) this.applyIncomingMessage(resp.system_message, false);
    await this.refreshConversationDetail(convId);
  }

  // --- Diagnostics 10,000-Message Thread ---

  openSynthetic10kThread(): void {
    const { conversation, messages } = generateSyntheticThread(10_000, this.userId);
    this.syntheticConv = conversation;
    this.messagesByConv = { ...this.messagesByConv, [SYNTHETIC_CONV_ID]: messages };
    this.hasMoreByConv = { ...this.hasMoreByConv, [SYNTHETIC_CONV_ID]: false };
    this.activeConvId = SYNTHETIC_CONV_ID;
    this.highlightMsgId = null;
  }

  closeSynthetic10kThread(): void {
    if (this.activeConvId === SYNTHETIC_CONV_ID) {
      this.activeConvId = null;
    }
    this.syntheticConv = null;
    const copy = { ...this.messagesByConv };
    delete copy[SYNTHETIC_CONV_ID];
    this.messagesByConv = copy;
  }

  lookupMemberName(convId: string, userId: string): string {
    if (userId === this.userId) return '我';
    if (convId === SYNTHETIC_CONV_ID) {
      return this.syntheticConv?.peer?.display_name ?? '压测对端';
    }
    const detail = this.detailByConv[convId];
    if (detail) {
      const m = detail.members.find((x) => x.user.id === userId);
      if (m) return m.user.display_name;
    }
    const conv = this.conversations.find((c) => c.id === convId);
    if (conv?.peer?.id === userId) {
      return conv.peer_remark?.trim() || conv.peer.display_name;
    }
    return '成员';
  }

  manualReconnect(): void {
    this.ws?.reconnectNow();
  }

  getErrorMessage(err: unknown, fallback = '操作失败'): string {
    return err instanceof ApiError ? err.message : fallback;
  }
}
