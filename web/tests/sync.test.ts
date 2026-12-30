import { describe, it } from 'node:test';
import assert from 'node:assert/strict';

import {
  applyRecallToMessages,
  canRecallMessage,
  conversationDisplayName,
  estimateMessageHeight,
  formatBytes,
  formatDuration,
  generateSyntheticThread,
  getCachedAvatarUrl,
  groupFriendsByLetter,
  hasSyncGap,
  hydrateConversationsFromRecords,
  isPureEmojiShort,
  mergeMessages,
  protoToMessage,
  resolveSendAckSyncAction,
  resolveSyncEventSideEffects,
  sortConversations,
  SYNTHETIC_CONV_ID,
} from '../src/lib/sync.ts';
import { buildWsUrl, computeBackoffDelay } from '../src/lib/ws.ts';
import { createApiClient } from '../src/lib/api.ts';
import type { ChatMessageItem, ConversationSummary, FriendEntry } from '../src/lib/types.ts';
import type { StoredSession } from '../src/lib/session.ts';

function makeConv(overrides: Partial<ConversationSummary> & { id: string }): ConversationSummary {
  return {
    kind: 'direct',
    title: null,
    avatar_sha256: null,
    owner_id: null,
    last_seq: 0,
    last_msg_id: null,
    last_msg_preview: null,
    last_msg_at: null,
    last_read_seq: 0,
    unread_count: 0,
    muted: false,
    pinned: false,
    pinned_at: null,
    role: 'member',
    peer: null,
    peer_remark: null,
    created_at: 1000,
    updated_at: 1000,
    ...overrides,
  };
}

function makeMsg(overrides: Partial<ChatMessageItem> & { id: string; client_msg_id: string }): ChatMessageItem {
  return {
    conv_id: 'c1',
    conv_seq: 1,
    sender_id: 'u1',
    msg_type: 'text',
    content: 'hi',
    media_sha256: null,
    media_meta_json: null,
    reply_to_id: null,
    reply_snapshot: null,
    cipher_suite: 0,
    recalled_at: null,
    recalled_by: null,
    created_at: 1000,
    ...overrides,
  };
}

describe('sync gap detection & message merging', () => {
  it('detects sequence gaps accurately', () => {
    assert.equal(hasSyncGap(0, 0), false);
    assert.equal(hasSyncGap(0, 1), false);
    assert.equal(hasSyncGap(5, 6), false);
    assert.equal(hasSyncGap(5, 5), false);
    assert.equal(hasSyncGap(5, 7), true);
    assert.equal(hasSyncGap(0, 3), true);
  });

  it('triggers sync_diff on SEND_ACK when user_sync_seq jumps over unseen events', () => {
    assert.equal(resolveSendAckSyncAction(5, 0), 'none');
    assert.equal(resolveSendAckSyncAction(5, 5), 'none');
    assert.equal(resolveSendAckSyncAction(5, 6), 'advance');
    assert.equal(resolveSendAckSyncAction(5, 7), 'sync_diff');
    assert.equal(resolveSendAckSyncAction(0, 1), 'advance');
    assert.equal(resolveSendAckSyncAction(0, 2), 'sync_diff');
  });

  it('resolves profile_update, friendship_update, conv_update and member_update side effects consistently', () => {
    const newSha = 'c'.repeat(64);
    assert.deepEqual(
      resolveSyncEventSideEffects(
        'profile_update',
        JSON.stringify({ user_id: 'u_peer', avatar_sha256: newSha }),
        { activeConvId: 'c_1', myUserId: 'u_me' },
      ),
      {
        refreshConversations: true,
        refreshFriends: true,
        refreshActiveConvDetail: true,
        refreshSelfProfile: false,
        invalidateAvatarFailure: newSha,
      },
    );

    assert.deepEqual(
      resolveSyncEventSideEffects(
        'profile_update',
        JSON.stringify({ user_id: 'u_me', avatar_sha256: null }),
        { activeConvId: SYNTHETIC_CONV_ID, myUserId: 'u_me' },
      ),
      {
        refreshConversations: true,
        refreshFriends: true,
        refreshActiveConvDetail: false,
        refreshSelfProfile: true,
        invalidateAvatarFailure: null,
      },
    );

    // Malformed payload conservatively refreshes self profile too.
    assert.deepEqual(
      resolveSyncEventSideEffects('profile_update', '{bad json', {
        activeConvId: 'c_1',
        myUserId: 'u_me',
      }),
      {
        refreshConversations: true,
        refreshFriends: true,
        refreshActiveConvDetail: true,
        refreshSelfProfile: true,
        invalidateAvatarFailure: null,
      },
    );

    // ACL grant events clear negative avatar cache globally so newly authorized avatars load right away.
    assert.deepEqual(
      resolveSyncEventSideEffects('friendship_update', '{}', {
        activeConvId: 'c_1',
        myUserId: 'u_me',
      }),
      {
        refreshConversations: false,
        refreshFriends: true,
        refreshActiveConvDetail: false,
        refreshSelfProfile: false,
        invalidateAvatarFailure: 'all',
      },
    );

    assert.deepEqual(
      resolveSyncEventSideEffects('member_update', '{}', {
        eventConvId: 'c_1',
        activeConvId: 'c_1',
        myUserId: 'u_me',
      }),
      {
        refreshConversations: true,
        refreshFriends: false,
        refreshActiveConvDetail: true,
        refreshSelfProfile: false,
        invalidateAvatarFailure: 'all',
      },
    );

    assert.deepEqual(
      resolveSyncEventSideEffects('conv_update', '{}', {
        eventConvId: 'c_other',
        activeConvId: 'c_1',
        myUserId: 'u_me',
      }),
      {
        refreshConversations: true,
        refreshFriends: false,
        refreshActiveConvDetail: false,
        refreshSelfProfile: false,
        invalidateAvatarFailure: 'all',
      },
    );
  });

  it('returns null instead of stale expired URL during avatar failure cooldown', () => {
    const now = 100_000;
    const sha = 'd'.repeat(64);

    // Valid cached signed URL still returned without refetch.
    assert.deepEqual(
      getCachedAvatarUrl(sha, now, {
        signedExpiresAtMs: now + 60_000,
        reactiveUrl: 'https://im/media/valid',
        signedUrl: 'https://im/media/valid',
      }),
      { url: 'https://im/media/valid', shouldFetch: false },
    );

    // Expired URL inside failure cooldown returns null and suppresses refetch.
    assert.deepEqual(
      getCachedAvatarUrl(sha, now, {
        signedExpiresAtMs: now - 1_000,
        reactiveUrl: 'https://im/media/stale-expired',
        failedUntilMs: now + 30_000,
      }),
      { url: null, shouldFetch: false },
    );

    // After cooldown expires (or is cleared), returns shouldFetch: true.
    assert.deepEqual(
      getCachedAvatarUrl(sha, now, {
        signedExpiresAtMs: now - 1_000,
        reactiveUrl: 'https://im/media/stale-expired',
        failedUntilMs: now - 1,
      }),
      { url: 'https://im/media/stale-expired', shouldFetch: true },
    );

    // Missing sha never fetches.
    assert.deepEqual(getCachedAvatarUrl(null, now, {}), { url: null, shouldFetch: false });
  });

  it('hydrates offline conversations from IndexedDB records without overwriting loaded list', () => {
    const peerAvatar = 'b'.repeat(64);
    const records = [
      {
        id: 'c_norm',
        kind: 'direct' as const,
        title: '',
        avatar_sha256: null,
        owner_id: null,
        role: 'member' as const,
        peer: {
          id: 'u_peer',
          handle: 'linwan',
          display_name: '林晚',
          avatar_sha256: peerAvatar,
          created_at: 1000,
          updated_at: 2000,
        },
        peer_remark: '林总监',
        pinned: false,
        muted: false,
        unread_count: 2,
        last_seq: 10,
        last_read_seq: 8,
        last_msg_preview: 'hi',
        last_msg_at: 5000,
        updated_at: 5000,
      },
      {
        id: 'c_pin',
        kind: 'group' as const,
        title: 'Pinned Room',
        avatar_sha256: 'a'.repeat(64),
        owner_id: 'u_owner',
        role: 'admin' as const,
        peer: null,
        peer_remark: null,
        pinned: true,
        muted: true,
        unread_count: 1,
        last_seq: 20,
        last_read_seq: 19,
        last_msg_preview: 'pin',
        last_msg_at: 1000,
        updated_at: 2000,
      },
    ];
    const hydrated = hydrateConversationsFromRecords(records, []);
    assert.deepEqual(
      hydrated.map((c) => c.id),
      ['c_pin', 'c_norm'],
    );
    assert.equal(hydrated[0]?.avatar_sha256, 'a'.repeat(64));
    assert.equal(hydrated[0]?.muted, true);
    assert.equal(hydrated[0]?.owner_id, 'u_owner');
    assert.equal(hydrated[0]?.role, 'admin');
    assert.equal(hydrated[1]?.title, null);
    assert.equal(hydrated[1]?.peer?.display_name, '林晚');
    assert.equal(hydrated[1]?.peer?.avatar_sha256, peerAvatar);
    assert.equal(hydrated[1]?.peer_remark, '林总监');
    assert.equal(conversationDisplayName(hydrated[1]!), '林总监');

    const existing = [makeConv({ id: 'live_1', title: 'Live' })];
    assert.equal(hydrateConversationsFromRecords(records, existing), existing);
  });

  it('replaces optimistic message with authoritative server record by client_msg_id without duplicates', () => {
    const optimistic = makeMsg({
      id: 'tmp_1',
      client_msg_id: 'cid_1',
      conv_seq: 0,
      content: 'hello world',
      created_at: 5000,
      local_status: 'pending',
    });
    const confirmed = makeMsg({
      id: 'msg_real_1',
      client_msg_id: 'cid_1',
      conv_seq: 12,
      content: 'hello world',
      created_at: 5005,
    });
    const merged = mergeMessages([optimistic], [confirmed]);
    assert.equal(merged.length, 1);
    assert.equal(merged[0]?.id, 'msg_real_1');
    assert.equal(merged[0]?.conv_seq, 12);
    assert.equal(merged[0]?.local_status, 'sent');
  });

  it('never resurrects recalled content from stale cache', () => {
    const recalled = makeMsg({
      id: 'm1',
      client_msg_id: 'c1',
      conv_seq: 3,
      content: '',
      recalled_at: 2000,
      recalled_by: 'u1',
    });
    const stale = makeMsg({
      id: 'm1',
      client_msg_id: 'c1',
      conv_seq: 3,
      content: 'secret text',
      recalled_at: null,
    });
    const merged = mergeMessages([recalled], [stale]);
    assert.equal(merged[0]?.content, '');
    assert.equal(merged[0]?.recalled_at, 2000);
  });

  it('applies recall tombstone cleanly while preserving conv_seq', () => {
    const list = [
      makeMsg({ id: 'm1', client_msg_id: 'c1', conv_seq: 1, content: 'keep' }),
      makeMsg({ id: 'm2', client_msg_id: 'c2', conv_seq: 2, content: 'remove me' }),
    ];
    const updated = applyRecallToMessages(list, 'm2', 'u1', 9999);
    assert.equal(updated[0]?.content, 'keep');
    assert.equal(updated[1]?.content, '');
    assert.equal(updated[1]?.conv_seq, 2);
    assert.equal(updated[1]?.recalled_at, 9999);
  });

  it('converts proto message cleanly', () => {
    const m = protoToMessage({
      id: 'm9',
      conv_id: 'c1',
      conv_seq: 9,
      sender_id: 'u2',
      client_msg_id: 'cid9',
      msg_type: 'text',
      content: 'reply',
      media_sha256: '',
      media_meta_json: '',
      reply_to_id: 'm1',
      reply_snapshot_json: JSON.stringify({ sender_name: 'Alice', preview: 'orig', msg_type: 'text' }),
      cipher_suite: 0,
      recalled_at: 0,
      recalled_by: '',
      created_at: 4200,
    });
    assert.equal(m.media_sha256, null);
    assert.equal(m.recalled_at, null);
    assert.deepEqual(m.reply_snapshot, { sender_name: 'Alice', preview: 'orig', msg_type: 'text' });
  });
});

describe('sorting, permissions, grouping & synthetic 10k generator', () => {
  it('sorts pinned conversations first by pinned_at desc, then by activity desc', () => {
    const list = [
      makeConv({ id: 'a', last_msg_at: 5000 }),
      makeConv({ id: 'b', pinned: true, pinned_at: 100, last_msg_at: 1000 }),
      makeConv({ id: 'c', pinned: true, pinned_at: 300, last_msg_at: 200 }),
      makeConv({ id: 'd', last_msg_at: 9000 }),
    ];
    assert.deepEqual(
      sortConversations(list).map((c) => c.id),
      ['c', 'b', 'd', 'a'],
    );
  });

  it('enforces recall window and admin/owner privileges', () => {
    const msg = makeMsg({ id: 'm1', client_msg_id: 'c1', sender_id: 'u1', created_at: 100_000 });
    assert.equal(canRecallMessage(msg, 'u1', 'member', 100_000 + 60_000), true);
    assert.equal(canRecallMessage(msg, 'u1', 'member', 100_000 + 180_000), false);
    assert.equal(canRecallMessage(msg, 'u2', 'member', 100_000 + 10_000), false);
    assert.equal(canRecallMessage(msg, 'u2', 'admin', 100_000 + 500_000), true);
    assert.equal(canRecallMessage(msg, 'u2', 'owner', 100_000 + 500_000), true);
  });

  it('groups friends alphabetically with # bucket at end', () => {
    const mk = (id: string, name: string, remark: string | null = null): FriendEntry => ({
      peer: { id, handle: id, display_name: name, avatar_sha256: null, created_at: 1, updated_at: 1 },
      status: 'accepted',
      remark,
      created_at: 1,
      updated_at: 1,
    });
    const sections = groupFriendsByLetter([
      mk('1', 'Zoe'),
      mk('2', '林晚'),
      mk('3', 'bob', 'Alpha'),
    ]);
    assert.deepEqual(
      sections.map((s) => s.letter),
      ['A', 'Z', '#'],
    );
    assert.equal(sections[0]?.entries[0]?.peer.id, '3');
  });

  it('generates 10,000 varied diagnostic messages and estimates heights', () => {
    const { conversation, messages } = generateSyntheticThread(10_000, 'me');
    assert.equal(messages.length, 10_000);
    assert.equal(conversation.last_seq, 10_000);
    assert.ok(messages.some((m) => m.msg_type === 'system'));
    assert.ok(messages.some((m) => m.msg_type === 'file'));
    assert.ok(messages.some((m) => m.msg_type === 'voice'));
    assert.ok(messages.some((m) => m.recalled_at !== null));
    assert.ok(messages.some((m) => m.reply_snapshot !== null));
    assert.ok(estimateMessageHeight(messages[0]!) > 30);
    assert.equal(isPureEmojiShort('🔥🚀'), true);
    assert.equal(isPureEmojiShort('hi 🚀'), false);
    assert.equal(formatDuration(12_400), '0:12');
    assert.equal(formatBytes(2048), '2.0 KB');
  });
});

describe('ws URL / backoff & extended API client', () => {
  it('builds ws/wss URLs and bounded exponential backoff', () => {
    assert.equal(buildWsUrl('http://127.0.0.1:8080', 'abc+1'), 'ws://127.0.0.1:8080/ws?ticket=abc%2B1');
    assert.equal(buildWsUrl('https://chat.example.com/', 't1'), 'wss://chat.example.com/ws?ticket=t1');
    assert.ok(computeBackoffDelay(0, 0.5) >= 850 && computeBackoffDelay(0, 0.5) <= 1150);
    assert.ok(computeBackoffDelay(99, 0.5) >= 25_000 && computeBackoffDelay(99, 0.5) <= 35_000);
  });

  it('sends FormData without forcing application/json on uploadMedia', async () => {
    const session: StoredSession = {
      access_token: 'tok',
      refresh_token: 'ref',
      expires_at: Math.floor(Date.now() / 1000) + 1200,
      user: { id: 'u1', handle: 'alice', display_name: 'Alice', avatar_sha256: null, created_at: 1, updated_at: 1 },
      device: { id: 'd1', platform: 'web', device_name: 'Web', last_sync_seq: 0, revoked_at: null, last_seen_at: 1, created_at: 1, is_current: true },
    };
    let capturedContentType: string | undefined;
    let capturedBodyIsFormData = false;

    const api = createApiClient({
      baseUrl: 'http://localhost:8080',
      getSession: () => session,
      onSessionUpdate: () => {},
      onAuthLost: () => {},
      fetchImpl: async (_url, init) => {
        const hdrs = init?.headers as Record<string, string> | undefined;
        capturedContentType = hdrs?.['Content-Type'];
        capturedBodyIsFormData = init?.body instanceof FormData;
        return new Response(
          JSON.stringify({
            sha256: 'a'.repeat(64),
            size_bytes: 5,
            mime: 'image/png',
            original_ext: 'png',
            is_inline_safe: true,
            width: 100,
            height: 80,
            download_url: `/api/media/${'a'.repeat(64)}`,
            deduplicated: false,
          }),
          { status: 201, headers: { 'Content-Type': 'application/json' } },
        );
      },
    });

    const blob = new Blob([new Uint8Array([1, 2, 3, 4, 5])], { type: 'image/png' });
    const res = await api.uploadMedia(blob, { filename: 'shot.png' });
    assert.equal(capturedContentType, undefined);
    assert.equal(capturedBodyIsFormData, true);
    assert.equal(res.is_inline_safe, true);
  });
});
