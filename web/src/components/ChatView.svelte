<script lang="ts">
  import Avatar from './Avatar.svelte';
  import ChatInputBar from './ChatInputBar.svelte';
  import Icon from './Icon.svelte';
  import VirtualMessageList from './VirtualMessageList.svelte';
  import type { ImStore } from '../lib/store.svelte.ts';
  import { conversationDisplayName, friendDisplayName, SYNTHETIC_CONV_ID } from '../lib/sync.ts';
  import type { ChatMessageItem, ConversationSummary, MemberRole } from '../lib/types.ts';

  interface Props {
    conv: ConversationSummary;
    store: ImStore;
    myUserId: string;
    onBack: () => void;
  }

  let { conv, store, myUserId, onBack }: Props = $props();

  let replyTo = $state<ChatMessageItem | null>(null);
  let uploading = $state(false);
  let actionError = $state<string | null>(null);
  let lightbox = $state<{ url: string; name: string } | null>(null);
  let drawerOpen = $state(false);
  let groupTitleDraft = $state('');
  let inviteSelection = $state<Record<string, boolean>>({});
  let diagStats = $state<{ fps: number; domRows: number; total: number } | null>(null);

  const isSynthetic = $derived(conv.id === SYNTHETIC_CONV_ID);
  const displayName = $derived(conversationDisplayName(conv));
  const messages = $derived(store.messagesByConv[conv.id] ?? []);
  const hasMore = $derived(store.hasMoreByConv[conv.id] ?? false);
  const loadingMore = $derived(store.loadingMoreByConv[conv.id] ?? false);
  const detail = $derived(isSynthetic ? null : (store.detailByConv[conv.id] ?? null));
  const myRole = $derived<MemberRole>(detail?.conversation.role ?? conv.role);
  const isOwnerOrAdmin = $derived(myRole === 'owner' || myRole === 'admin');
  const isOwner = $derived(myRole === 'owner');
  const draftText = $derived(store.drafts[conv.id]?.text ?? '');

  const peerOnline = $derived.by(() => {
    if (conv.kind !== 'direct' || !conv.peer) return false;
    return store.presenceByUser[conv.peer.id]?.online ?? false;
  });

  const peerLastReadSeq = $derived.by(() => {
    if (conv.kind !== 'direct' || !detail || !conv.peer) return 0;
    return detail.members.find((m) => m.user.id === conv.peer!.id)?.last_read_seq ?? 0;
  });

  const typingText = $derived.by(() => {
    const map = store.typingByConv[conv.id];
    if (!map) return '';
    const ids = Object.keys(map).filter((id) => id !== myUserId);
    if (ids.length === 0) return '';
    if (conv.kind === 'direct') return '对方正在输入…';
    return `${store.lookupMemberName(conv.id, ids[0]!)} 正在输入…`;
  });

  const invitableFriends = $derived.by(() => {
    const memberSet = new Set((detail?.members ?? []).map((m) => m.user.id));
    return store.friends.accepted.filter((f) => !memberSet.has(f.peer.id));
  });

  const selectedInviteIds = $derived(
    Object.keys(inviteSelection).filter((id) => inviteSelection[id]),
  );

  let prevConvId = '';
  $effect(() => {
    if (conv.id !== prevConvId) {
      prevConvId = conv.id;
      replyTo = null;
      drawerOpen = false;
      actionError = null;
      diagStats = null;
    }
  });

  function showError(msg: string) {
    actionError = msg;
    setTimeout(() => {
      if (actionError === msg) actionError = null;
    }, 3200);
  }

  async function handleSendText(text: string) {
    const r = replyTo;
    replyTo = null;
    await store.sendMessage({
      convId: conv.id,
      msgType: 'text',
      content: text,
      replyTo: r,
    });
  }

  async function handleSendMedia(params: {
    file: File | Blob;
    filename: string;
    msgType: 'image' | 'file' | 'voice';
    durationMs?: number;
  }) {
    uploading = true;
    const r = replyTo;
    replyTo = null;
    try {
      await store.uploadAndSendMedia({
        convId: conv.id,
        file: params.file,
        filename: params.filename,
        msgType: params.msgType,
        durationMs: params.durationMs,
        replyTo: r,
      });
    } catch (err) {
      showError(store.getErrorMessage(err, '上传或发送失败'));
    } finally {
      uploading = false;
    }
  }

  async function handleRecall(msg: ChatMessageItem) {
    try {
      await store.recallMessage(conv.id, msg.id);
    } catch (err) {
      showError(store.getErrorMessage(err, '撤回失败（可能已超过时限）'));
    }
  }

  async function handleRetry(msg: ChatMessageItem) {
    await store.retryOutboxItem(conv.id, msg.client_msg_id);
  }

  function openGroupDrawer() {
    groupTitleDraft = conv.title ?? '';
    inviteSelection = {};
    drawerOpen = true;
    void store.refreshConversationDetail(conv.id);
  }

  async function saveGroupTitle() {
    const clean = groupTitleDraft.trim();
    if (!clean) return;
    try {
      await store.renameGroup(conv.id, clean);
    } catch (err) {
      showError(store.getErrorMessage(err, '修改群名失败'));
    }
  }

  async function handleInvite() {
    if (selectedInviteIds.length === 0) return;
    try {
      await store.inviteMembers(conv.id, selectedInviteIds);
      inviteSelection = {};
    } catch (err) {
      showError(store.getErrorMessage(err, '邀请成员失败'));
    }
  }

  async function handleKick(userId: string) {
    try {
      await store.removeMember(conv.id, userId);
    } catch (err) {
      showError(store.getErrorMessage(err, '移除成员失败'));
    }
  }

  async function handleToggleRole(userId: string, current: MemberRole) {
    const next: MemberRole = current === 'admin' ? 'member' : 'admin';
    try {
      await store.setMemberRole(conv.id, userId, next);
    } catch (err) {
      showError(store.getErrorMessage(err, '调整角色失败'));
    }
  }

  async function handleLeaveGroup() {
    try {
      await store.removeMember(conv.id, myUserId);
      drawerOpen = false;
      onBack();
    } catch (err) {
      showError(store.getErrorMessage(err, '退出群聊失败'));
    }
  }
</script>

<div class="chat-view">
  <!-- 48px Chat Topbar -->
  <header class="chat-topbar">
    <button type="button" class="back-btn" aria-label="返回会话列表" onclick={onBack}>
      <Icon name="chevronLeft" size={22} />
    </button>

    <div class="chat-head-meta">
      <div class="chat-title-line">
        <h2>{displayName}</h2>
        {#if conv.kind === 'group' && detail}
          <span class="member-count tabular-nums">({detail.members.length})</span>
        {/if}
      </div>
      <div class="chat-subtitle">
        {#if isSynthetic}
          {#if diagStats}
            <span class="diag-pill tabular-nums" data-testid="diag-stats">
              {diagStats.fps} FPS · DOM {diagStats.domRows}/{diagStats.total}
            </span>
          {:else}
            <span>虚拟滚动压测模式 · 10,000 条</span>
          {/if}
        {:else if typingText}
          <span class="typing-txt">{typingText}</span>
        {:else if conv.kind === 'direct'}
          <span class={['presence-txt', peerOnline && 'online']}>
            <span class="presence-dot"></span>
            {peerOnline ? '在线' : '离线'}
          </span>
        {:else}
          <span>群聊 · TLS 传输加密</span>
        {/if}
      </div>
    </div>

    <div class="chat-top-actions">
      {#if isSynthetic}
        <button
          type="button"
          class="top-pill-btn"
          onclick={() => {
            store.closeSynthetic10kThread();
            onBack();
          }}
        >
          关闭压测
        </button>
      {:else if conv.kind === 'group'}
        <button
          type="button"
          class="top-icon-btn"
          aria-label="群成员与设置"
          onclick={openGroupDrawer}
        >
          <Icon name="users" size={19} />
        </button>
      {:else}
        <button
          type="button"
          class={['top-icon-btn', conv.pinned && 'on']}
          title={conv.pinned ? '取消置顶' : '置顶'}
          aria-label={conv.pinned ? '取消置顶' : '置顶'}
          onclick={() => store.togglePin(conv.id)}
        >
          <Icon name={conv.pinned ? 'pinOff' : 'pin'} size={17} />
        </button>
        <button
          type="button"
          class={['top-icon-btn', conv.muted && 'on']}
          title={conv.muted ? '取消免打扰' : '免打扰'}
          aria-label={conv.muted ? '取消免打扰' : '免打扰'}
          onclick={() => store.toggleMute(conv.id)}
        >
          <Icon name={conv.muted ? 'bellOff' : 'bell'} size={17} />
        </button>
      {/if}
    </div>
  </header>

  <!-- Subtle Connection Banner -->
  {#if !isSynthetic && (store.connectionStatus === 'reconnecting' || store.connectionStatus === 'offline')}
    <div class={['conn-banner', store.connectionStatus]} role="status">
      <Icon name="wifiOff" size={13} />
      <span>
        {store.connectionStatus === 'offline'
          ? '网络已断开，新消息将暂存本地发件箱并在重连后自动补发'
          : '正在重连实时通道…'}
      </span>
      <button type="button" onclick={() => store.manualReconnect()}>立即重连</button>
    </div>
  {/if}

  {#if actionError}
    <div class="err-banner" role="alert">
      <Icon name="alert" size={14} />
      <span>{actionError}</span>
    </div>
  {/if}

  <!-- Virtualized Reverse-Anchored Message List -->
  <VirtualMessageList
    convId={conv.id}
    {messages}
    {hasMore}
    {loadingMore}
    {myUserId}
    {myRole}
    isGroup={conv.kind === 'group'}
    {peerLastReadSeq}
    highlightMsgId={store.highlightMsgId}
    {store}
    enableDiagnostics={isSynthetic}
    onDiagnostics={(stats) => (diagStats = stats)}
    onLoadOlder={() => store.loadOlderMessages(conv.id)}
    onReply={(m) => (replyTo = m)}
    onRecall={handleRecall}
    onRetry={handleRetry}
    onOpenImage={(url, name) => (lightbox = { url, name })}
  />

  <!-- Symmetrical 4-Slot Input Bar -->
  <ChatInputBar
    convId={conv.id}
    {draftText}
    {replyTo}
    replySenderName={replyTo ? store.lookupMemberName(conv.id, replyTo.sender_id) : ''}
    {uploading}
    onDraftChange={(t) => store.saveDraft(conv.id, t, replyTo?.id ?? null)}
    onClearReply={() => (replyTo = null)}
    onTyping={(flag) => store.sendTyping(conv.id, flag)}
    onSendText={handleSendText}
    onSendMedia={handleSendMedia}
  />

  <!-- Image Lightbox -->
  {#if lightbox}
    <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
    <div class="lightbox" onclick={() => (lightbox = null)}>
      <img src={lightbox.url} alt={lightbox.name} />
      <button type="button" class="lightbox-close" aria-label="关闭预览" onclick={() => (lightbox = null)}>
        <Icon name="x" size={22} />
      </button>
    </div>
  {/if}

  <!-- Group Management Drawer -->
  {#if drawerOpen && conv.kind === 'group'}
    <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
    <div class="drawer-backdrop" onclick={() => (drawerOpen = false)}>
      <aside class="group-drawer" aria-label="群聊管理" onclick={(e) => e.stopPropagation()}>
        <header class="drawer-head">
          <h3>群聊设置</h3>
          <button type="button" class="top-icon-btn" aria-label="关闭" onclick={() => (drawerOpen = false)}>
            <Icon name="x" size={18} />
          </button>
        </header>

        <div class="drawer-body">
          <!-- Group Name & Preferences -->
          <div class="drawer-section">
            <div class="d-label">群名称</div>
            <div class="rename-row">
              <input
                type="text"
                bind:value={groupTitleDraft}
                disabled={!isOwnerOrAdmin}
                maxlength="64"
              />
              {#if isOwnerOrAdmin}
                <button type="button" class="small-accent-btn" onclick={saveGroupTitle}>保存</button>
              {/if}
            </div>
            <div class="pref-row">
              <button type="button" class="pref-btn" onclick={() => store.togglePin(conv.id)}>
                <Icon name={conv.pinned ? 'pinOff' : 'pin'} size={15} />
                <span>{conv.pinned ? '取消置顶' : '置顶群聊'}</span>
              </button>
              <button type="button" class="pref-btn" onclick={() => store.toggleMute(conv.id)}>
                <Icon name={conv.muted ? 'bell' : 'bellOff'} size={15} />
                <span>{conv.muted ? '恢复提醒' : '免打扰'}</span>
              </button>
            </div>
          </div>

          <!-- Members List -->
          <div class="drawer-section">
            <div class="d-label">群成员 ({detail?.members.length ?? 0})</div>
            <div class="member-list">
              {#each detail?.members ?? [] as m (m.user.id)}
                <div class="member-row">
                  <Avatar name={m.user.display_name} seed={m.user.id} size={34} src={store.avatarUrl(m.user.avatar_sha256)} />
                  <div class="member-meta">
                    <div class="member-name">
                      {m.user.display_name}
                      {#if m.role === 'owner'}
                        <span class="role-badge owner">群主</span>
                      {:else if m.role === 'admin'}
                        <span class="role-badge admin">管理员</span>
                      {/if}
                    </div>
                    <div class="member-handle">@{m.user.handle}</div>
                  </div>
                  {#if m.user.id !== myUserId}
                    <div class="member-actions">
                      {#if isOwner}
                        <button
                          type="button"
                          class="mini-btn"
                          onclick={() => handleToggleRole(m.user.id, m.role)}
                        >
                          {m.role === 'admin' ? '取消管理' : '设为管理'}
                        </button>
                      {/if}
                      {#if isOwnerOrAdmin && m.role !== 'owner' && (isOwner || m.role === 'member')}
                        <button
                          type="button"
                          class="mini-btn danger"
                          onclick={() => handleKick(m.user.id)}
                        >
                          移除
                        </button>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/each}
            </div>
          </div>

          <!-- Invite Friends -->
          {#if isOwnerOrAdmin && invitableFriends.length > 0}
            <div class="drawer-section">
              <div class="d-label">邀请好友入群</div>
              <div class="invite-list">
                {#each invitableFriends as f (f.peer.id)}
                  <button
                    type="button"
                    class={['invite-row', inviteSelection[f.peer.id] && 'on']}
                    onclick={() =>
                      (inviteSelection = {
                        ...inviteSelection,
                        [f.peer.id]: !inviteSelection[f.peer.id],
                      })}
                  >
                    <Avatar name={friendDisplayName(f)} seed={f.peer.id} size={28} src={store.avatarUrl(f.peer.avatar_sha256)} />
                    <span>{friendDisplayName(f)}</span>
                    {#if inviteSelection[f.peer.id]}
                      <Icon name="check" size={14} />
                    {/if}
                  </button>
                {/each}
              </div>
              {#if selectedInviteIds.length > 0}
                <button type="button" class="invite-submit" onclick={handleInvite}>
                  邀请选中的 {selectedInviteIds.length} 人
                </button>
              {/if}
            </div>
          {/if}

          <button type="button" class="leave-btn" onclick={handleLeaveGroup}>退出群聊</button>
        </div>
      </aside>
    </div>
  {/if}
</div>

<style>
  .chat-view {
    height: 100%;
    width: 100%;
    display: flex;
    flex-direction: column;
    background: var(--im-bg-canvas);
    min-height: 0;
    position: relative;
  }

  .chat-topbar {
    height: var(--im-topbar-h);
    padding: 0 10px 0 12px;
    display: flex;
    align-items: center;
    gap: 8px;
    background: var(--im-bg-chrome);
    backdrop-filter: var(--im-glass-blur);
    -webkit-backdrop-filter: var(--im-glass-blur);
    border-bottom: var(--im-hairline) solid var(--im-border-chrome);
    flex-shrink: 0;
  }

  .back-btn {
    width: 34px;
    height: 34px;
    border-radius: 9px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-primary);
    flex-shrink: 0;
  }

  @media (min-width: 768px) {
    .back-btn {
      display: none;
    }
    .chat-topbar {
      padding-left: 16px;
    }
  }

  .chat-head-meta {
    flex: 1;
    min-width: 0;
  }

  .chat-title-line {
    display: flex;
    align-items: baseline;
    gap: 5px;
  }

  .chat-title-line h2 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 700;
    letter-spacing: -0.01em;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .member-count {
    font-size: 12px;
    color: var(--im-text-tertiary);
  }

  .chat-subtitle {
    font-size: 11px;
    color: var(--im-text-tertiary);
    display: flex;
    align-items: center;
    gap: 4px;
    line-height: 1.2;
  }

  .typing-txt {
    color: var(--im-accent-text);
    font-weight: 600;
  }

  .presence-txt {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .presence-dot {
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: var(--im-text-tertiary);
  }

  .presence-txt.online .presence-dot {
    background: var(--im-success);
  }

  .diag-pill {
    color: var(--im-accent-text);
    font-weight: 600;
    font-family: var(--im-font-mono);
  }

  .chat-top-actions {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .top-icon-btn {
    width: 34px;
    height: 34px;
    border-radius: 9px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-secondary);
  }

  .top-icon-btn:hover {
    background: var(--im-bg-hover);
    color: var(--im-text-primary);
  }

  .top-icon-btn.on {
    color: var(--im-accent-text);
    background: var(--im-accent-soft);
  }

  .top-pill-btn {
    height: 28px;
    padding: 0 10px;
    border-radius: 8px;
    font-size: 12px;
    font-weight: 600;
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }

  .conn-banner,
  .err-banner {
    padding: 6px 14px;
    font-size: 12px;
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .conn-banner.reconnecting {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .conn-banner.offline,
  .err-banner {
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }

  .conn-banner button {
    margin-left: auto;
    font-weight: 600;
    text-decoration: underline;
  }

  .lightbox {
    position: fixed;
    inset: 0;
    z-index: 100;
    background: rgba(8, 12, 16, 0.88);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }

  .lightbox img {
    max-width: 100%;
    max-height: 100%;
    border-radius: 10px;
    object-fit: contain;
  }

  .lightbox-close {
    position: absolute;
    top: 16px;
    right: 16px;
    width: 40px;
    height: 40px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.14);
    color: var(--im-text-inverse);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .drawer-backdrop {
    position: fixed;
    inset: 0;
    z-index: 75;
    background: rgba(10, 14, 20, 0.44);
    display: flex;
    justify-content: flex-end;
  }

  .group-drawer {
    width: min(340px, 88vw);
    height: 100%;
    background: var(--im-bg-surface);
    border-left: var(--im-hairline) solid var(--im-border-hairline);
    display: flex;
    flex-direction: column;
    box-shadow: var(--im-shadow-card);
  }

  .drawer-head {
    height: var(--im-topbar-h);
    padding: 0 12px 0 16px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
  }

  .drawer-head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
  }

  .drawer-body {
    flex: 1;
    overflow-y: auto;
    padding: 14px 16px 28px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .drawer-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .d-label {
    font-size: 12px;
    font-weight: 600;
    color: var(--im-text-secondary);
  }

  .rename-row {
    display: flex;
    gap: 6px;
  }

  .rename-row input {
    flex: 1;
    min-width: 0;
    height: 36px;
    padding: 0 10px;
    border-radius: 9px;
    background: var(--im-bg-input);
    border: var(--im-hairline) solid var(--im-border-input);
    font-size: 13.5px;
  }

  .small-accent-btn {
    height: 36px;
    padding: 0 12px;
    border-radius: 9px;
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    font-size: 13px;
    font-weight: 600;
  }

  .pref-row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }

  .pref-btn {
    height: 34px;
    border-radius: 9px;
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
    font-size: 12.5px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
  }

  .member-list {
    display: flex;
    flex-direction: column;
    border: var(--im-hairline) solid var(--im-border-hairline);
    border-radius: 12px;
    overflow: hidden;
  }

  .member-row {
    padding: 8px 10px;
    display: flex;
    align-items: center;
    gap: 9px;
    border-top: var(--im-hairline) solid var(--im-border-hairline);
  }

  .member-row:first-child {
    border-top: none;
  }

  .member-meta {
    flex: 1;
    min-width: 0;
  }

  .member-name {
    font-size: 13.5px;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 5px;
  }

  .member-handle {
    font-size: 11px;
    color: var(--im-text-tertiary);
    font-family: var(--im-font-mono);
  }

  .role-badge {
    font-size: 10px;
    font-weight: 600;
    padding: 1px 5px;
    border-radius: 5px;
  }

  .role-badge.owner,
  .role-badge.admin {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .member-actions {
    display: inline-flex;
    gap: 4px;
  }

  .mini-btn {
    padding: 3px 7px;
    border-radius: 6px;
    font-size: 11px;
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
  }

  .mini-btn.danger {
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }

  .invite-list {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .invite-row {
    padding: 5px 9px 5px 5px;
    border-radius: 999px;
    border: var(--im-hairline) solid var(--im-border-input);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
  }

  .invite-row.on {
    background: var(--im-accent-soft);
    border-color: var(--im-accent-fill);
    color: var(--im-accent-text);
  }

  .invite-submit {
    height: 34px;
    border-radius: 9px;
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    font-size: 13px;
    font-weight: 600;
  }

  .leave-btn {
    height: 40px;
    border-radius: 11px;
    background: var(--im-danger-soft);
    color: var(--im-danger);
    font-size: 13.5px;
    font-weight: 600;
  }
</style>
