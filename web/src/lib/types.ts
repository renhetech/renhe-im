/**
 * Shared domain types for renhe-im web client.
 * Mirrors crates/renhe-core/src/domain.rs JSON projections.
 */

import type { PublicUser } from './session.ts';

export type ConversationKind = 'direct' | 'group';
export type MemberRole = 'owner' | 'admin' | 'member';
export type FriendshipStatus = 'pending_out' | 'pending_in' | 'accepted' | 'blocked';
export type MessageType = 'text' | 'emoji' | 'image' | 'file' | 'voice' | 'system';

export interface FriendEntry {
  peer: PublicUser;
  status: FriendshipStatus;
  remark: string | null;
  created_at: number;
  updated_at: number;
}

export interface FriendsOverview {
  accepted: FriendEntry[];
  pending_in: FriendEntry[];
  pending_out: FriendEntry[];
}

export interface ConversationSummary {
  id: string;
  kind: ConversationKind;
  title: string | null;
  avatar_sha256: string | null;
  owner_id: string | null;
  last_seq: number;
  last_msg_id: string | null;
  last_msg_preview: string | null;
  last_msg_at: number | null;
  last_read_seq: number;
  unread_count: number;
  muted: boolean;
  pinned: boolean;
  pinned_at: number | null;
  role: MemberRole;
  peer: PublicUser | null;
  peer_remark: string | null;
  created_at: number;
  updated_at: number;
}

export interface ConversationListPage {
  conversations: ConversationSummary[];
  next_cursor: string | null;
  user_sync_seq: number;
}

export interface ConvMemberInfo {
  user: PublicUser;
  role: MemberRole;
  last_read_seq: number;
  muted: boolean;
  pinned: boolean;
  pinned_at: number | null;
  joined_at: number;
}

export interface ConversationDetail {
  conversation: ConversationSummary;
  members: ConvMemberInfo[];
}

export interface QuoteSnapshot {
  sender_name: string;
  preview: string;
  msg_type: MessageType;
}

export interface MediaMeta {
  width?: number;
  height?: number;
  duration_ms?: number;
  file_name?: string;
  mime?: string;
  size?: number;
  is_inline_safe?: boolean;
}

export interface Message {
  id: string;
  conv_id: string;
  conv_seq: number;
  sender_id: string;
  client_msg_id: string;
  msg_type: MessageType;
  content: string;
  media_sha256: string | null;
  media_meta_json: string | null;
  reply_to_id: string | null;
  reply_snapshot: QuoteSnapshot | null;
  cipher_suite: number;
  recalled_at: number | null;
  recalled_by: string | null;
  created_at: number;
}

/**
 * UI message item supporting optimistic outbound delivery states alongside authoritative server rows.
 */
export type DeliveryStatus = 'sent' | 'pending' | 'sending' | 'failed';

export interface ChatMessageItem extends Message {
  local_status?: DeliveryStatus;
  local_error?: string;
}

export interface SyncEvent {
  user_sync_seq: number;
  event_type: string;
  conv_id: string | null;
  payload_json: string;
  created_at: number;
}

export interface SyncDiffResult {
  events: SyncEvent[];
  latest_seq: number;
  has_more: boolean;
  reset_required: boolean;
}

export interface SearchMessageHit {
  message: Message;
  sender_display_name: string;
  conv_kind: ConversationKind;
  conv_title: string | null;
}

export interface MediaUploadResp {
  sha256: string;
  size_bytes: number;
  mime: string;
  original_ext: string | null;
  is_inline_safe: boolean;
  width?: number;
  height?: number;
  duration_ms?: number;
  download_url: string;
  deduplicated: boolean;
}

export interface SignMediaResp {
  sha256: string;
  url: string;
  token: string;
  expires_in: number;
  expires_at: number;
}

export type ConnectionStatus = 'connecting' | 'online' | 'reconnecting' | 'offline';
