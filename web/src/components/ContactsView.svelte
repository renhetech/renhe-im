<script lang="ts">
  import Avatar from './Avatar.svelte';
  import EmptyTabPane from './EmptyTabPane.svelte';
  import Icon from './Icon.svelte';
  import type { ApiClient } from '../lib/api.ts';
  import type { PublicUser } from '../lib/session.ts';
  import type { ImStore } from '../lib/store.svelte.ts';
  import { friendDisplayName, groupFriendsByLetter } from '../lib/sync.ts';
  import type { FriendEntry } from '../lib/types.ts';

  interface Props {
    api: ApiClient;
    store: ImStore;
    onOpenChat: (convId: string) => void;
    onNewGroup: () => void;
  }

  let { api, store, onOpenChat, onNewGroup }: Props = $props();

  let searchQuery = $state('');
  let searching = $state(false);
  let searchResults = $state<PublicUser[]>([]);
  let feedback = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let activeFriend = $state<FriendEntry | null>(null);
  let remarkDraft = $state('');
  let savingRemark = $state(false);
  let scrollEl: HTMLDivElement | undefined = $state();

  const sections = $derived(groupFriendsByLetter(store.friends.accepted));
  const letters = $derived(sections.map((s) => s.letter));

  function showToast(kind: 'ok' | 'err', text: string) {
    feedback = { kind, text };
    setTimeout(() => {
      if (feedback?.text === text) feedback = null;
    }, 2600);
  }

  async function runUserSearch(e?: SubmitEvent) {
    e?.preventDefault();
    const q = searchQuery.trim();
    if (!q) {
      searchResults = [];
      return;
    }
    searching = true;
    try {
      const res = await api.searchUsers(q, 20);
      searchResults = res.users;
    } catch (err) {
      showToast('err', store.getErrorMessage(err, '搜索用户失败'));
    } finally {
      searching = false;
    }
  }

  function isAlreadyFriend(userId: string): boolean {
    return store.friends.accepted.some((f) => f.peer.id === userId);
  }

  function isPendingOut(userId: string): boolean {
    return store.friends.pending_out.some((f) => f.peer.id === userId);
  }

  async function sendRequest(user: PublicUser) {
    try {
      await api.requestFriend({ user_id: user.id });
      await store.refreshFriends();
      showToast('ok', `已向 ${user.display_name} 发送好友请求`);
    } catch (err) {
      showToast('err', store.getErrorMessage(err, '发送好友请求失败'));
    }
  }

  async function acceptRequest(entry: FriendEntry) {
    try {
      await api.acceptFriend(entry.peer.id);
      await store.refreshFriends();
      showToast('ok', `已添加 ${entry.peer.display_name} 为好友`);
    } catch (err) {
      showToast('err', store.getErrorMessage(err, '接受好友请求失败'));
    }
  }

  async function declineOrRemove(peerId: string, msg: string) {
    try {
      await api.removeFriend(peerId);
      if (activeFriend?.peer.id === peerId) activeFriend = null;
      await store.refreshFriends();
      showToast('ok', msg);
    } catch (err) {
      showToast('err', store.getErrorMessage(err, '操作失败'));
    }
  }

  function openFriendSheet(entry: FriendEntry) {
    activeFriend = entry;
    remarkDraft = entry.remark ?? '';
  }

  async function saveRemark() {
    if (!activeFriend) return;
    savingRemark = true;
    try {
      const clean = remarkDraft.trim();
      const res = await api.updateFriendRemark(activeFriend.peer.id, clean || null);
      activeFriend = res.friend;
      await Promise.all([store.refreshFriends(), store.refreshConversations()]);
      showToast('ok', '备注已更新');
    } catch (err) {
      showToast('err', store.getErrorMessage(err, '保存备注失败'));
    } finally {
      savingRemark = false;
    }
  }

  async function startDirectChat(peerId: string) {
    try {
      const conv = await store.openDirectChat(peerId);
      activeFriend = null;
      onOpenChat(conv.id);
    } catch (err) {
      showToast('err', store.getErrorMessage(err, '打开会话失败'));
    }
  }

  function jumpToLetter(letter: string) {
    const el = scrollEl?.querySelector(`[data-letter="${letter}"]`);
    el?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
</script>

<div class="contacts-pane">
  <!-- Search & Add Friend -->
  <form class="search-row" onsubmit={runUserSearch}>
    <div class="search-box">
      <Icon name="search" size={15} />
      <input
        type="search"
        bind:value={searchQuery}
        placeholder="搜索账号 handle 或昵称添加好友"
        aria-label="搜索账号"
      />
      {#if searchQuery}
        <button
          type="button"
          class="clear-btn"
          aria-label="清空"
          onclick={() => {
            searchQuery = '';
            searchResults = [];
          }}
        >
          <Icon name="x" size={14} />
        </button>
      {/if}
    </div>
    <button type="submit" class="search-btn" disabled={searching}>
      {searching ? '…' : '查找'}
    </button>
  </form>

  {#if feedback}
    <div class={['toast-bar', feedback.kind]} role="status">{feedback.text}</div>
  {/if}

  <div class="contacts-body">
    <div class="scroll-area" bind:this={scrollEl}>
      <!-- User search results -->
      {#if searchResults.length > 0}
        <div class="section-cap">查找结果</div>
        {#each searchResults as u (u.id)}
          <div class="std-row">
            <Avatar name={u.display_name} seed={u.id} size={40} src={store.avatarUrl(u.avatar_sha256)} />
            <div class="row-meta">
              <div class="row-name">{u.display_name}</div>
              <div class="row-sub">@{u.handle}</div>
            </div>
            {#if isAlreadyFriend(u.id)}
              <button type="button" class="pill-btn accent" onclick={() => startDirectChat(u.id)}>发消息</button>
            {:else if isPendingOut(u.id)}
              <span class="pill-muted">已申请</span>
            {:else}
              <button type="button" class="pill-btn accent" onclick={() => sendRequest(u)}>
                <Icon name="userPlus" size={14} />
                <span>添加</span>
              </button>
            {/if}
          </div>
        {/each}
      {/if}

      <!-- Quick Action: Create Group -->
      <button type="button" class="std-row action-row" onclick={onNewGroup}>
        <span class="action-icon accent">
          <Icon name="users" size={19} />
        </span>
        <div class="row-meta">
          <div class="row-name">新建群聊</div>
        </div>
      </button>

      <!-- Pending Incoming Requests -->
      {#if store.friends.pending_in.length > 0}
        <div class="section-cap">新的好友请求 ({store.friends.pending_in.length})</div>
        {#each store.friends.pending_in as entry (entry.peer.id)}
          <div class="std-row">
            <Avatar name={entry.peer.display_name} seed={entry.peer.id} size={40} src={store.avatarUrl(entry.peer.avatar_sha256)} />
            <div class="row-meta">
              <div class="row-name">{entry.peer.display_name}</div>
              <div class="row-sub">@{entry.peer.handle}</div>
            </div>
            <div class="btn-pair">
              <button type="button" class="pill-btn accent" onclick={() => acceptRequest(entry)}>接受</button>
              <button
                type="button"
                class="pill-btn ghost"
                onclick={() => declineOrRemove(entry.peer.id, '已拒绝请求')}
              >
                拒绝
              </button>
            </div>
          </div>
        {/each}
      {/if}

      <!-- Pending Outgoing Requests -->
      {#if store.friends.pending_out.length > 0}
        <div class="section-cap">等待对方通过</div>
        {#each store.friends.pending_out as entry (entry.peer.id)}
          <div class="std-row">
            <Avatar name={entry.peer.display_name} seed={entry.peer.id} size={40} src={store.avatarUrl(entry.peer.avatar_sha256)} />
            <div class="row-meta">
              <div class="row-name">{entry.peer.display_name}</div>
              <div class="row-sub">@{entry.peer.handle}</div>
            </div>
            <span class="pill-muted">待验证</span>
          </div>
        {/each}
      {/if}

      <!-- Accepted Friends A-Z -->
      {#if sections.length === 0}
        <EmptyTabPane
          icon="contacts"
          title="暂无好友"
          description="在上方输入对方 handle 查找并发送好友请求。"
          compact
        />
      {:else}
        {#each sections as section (section.letter)}
          <div class="section-cap" data-letter={section.letter}>{section.letter}</div>
          {#each section.entries as entry (entry.peer.id)}
            {@const online = store.presenceByUser[entry.peer.id]?.online ?? false}
            <button type="button" class="std-row clickable" onclick={() => openFriendSheet(entry)}>
              <div class="avatar-wrap">
                <Avatar name={friendDisplayName(entry)} seed={entry.peer.id} size={40} src={store.avatarUrl(entry.peer.avatar_sha256)} />
                {#if online}
                  <span class="online-dot"></span>
                {/if}
              </div>
              <div class="row-meta">
                <div class="row-name">{friendDisplayName(entry)}</div>
                <div class="row-sub">
                  @{entry.peer.handle}{entry.remark ? ` · ${entry.peer.display_name}` : ''}
                </div>
              </div>
            </button>
          {/each}
        {/each}
      {/if}
    </div>

    <!-- A-Z Index Rail -->
    {#if letters.length > 1}
      <nav class="az-rail" aria-label="字母索引">
        {#each letters as letter (letter)}
          <button type="button" onclick={() => jumpToLetter(letter)}>{letter}</button>
        {/each}
      </nav>
    {/if}
  </div>

  <!-- Friend Detail / Action Modal -->
  {#if activeFriend}
    <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
    <div class="sheet-backdrop" onclick={() => (activeFriend = null)}>
      <div class="sheet-card" role="dialog" aria-modal="true" tabindex="-1" onclick={(e) => e.stopPropagation()}>
        <div class="sheet-profile">
          <Avatar name={friendDisplayName(activeFriend)} seed={activeFriend.peer.id} size={56} src={store.avatarUrl(activeFriend.peer.avatar_sha256)} />
          <div class="sheet-meta">
            <h3>{friendDisplayName(activeFriend)}</h3>
            <p>@{activeFriend.peer.handle} · {activeFriend.peer.display_name}</p>
          </div>
          <button type="button" class="icon-close" aria-label="关闭" onclick={() => (activeFriend = null)}>
            <Icon name="x" size={18} />
          </button>
        </div>

        <div class="remark-box">
          <label for="friend-remark">备注名</label>
          <div class="remark-row">
            <input
              id="friend-remark"
              type="text"
              bind:value={remarkDraft}
              placeholder="设置仅自己可见的备注"
              maxlength="64"
            />
            <button type="button" class="pill-btn accent" disabled={savingRemark} onclick={saveRemark}>
              {savingRemark ? '保存中' : '保存'}
            </button>
          </div>
        </div>

        <div class="sheet-actions">
          <button type="button" class="primary-action" onclick={() => startDirectChat(activeFriend!.peer.id)}>
            <Icon name="messages" size={16} />
            <span>发消息</span>
          </button>
          <button
            type="button"
            class="danger-action"
            onclick={() => declineOrRemove(activeFriend!.peer.id, '已删除好友')}
          >
            <Icon name="trash" size={16} />
            <span>删除好友</span>
          </button>
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .contacts-pane {
    height: 100%;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  .search-row {
    padding: 8px 12px;
    display: flex;
    align-items: center;
    gap: 8px;
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
    flex-shrink: 0;
  }

  .search-box {
    flex: 1;
    min-width: 0;
    height: 34px;
    padding: 0 10px;
    border-radius: 10px;
    background: var(--im-bg-input);
    color: var(--im-text-tertiary);
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .search-box input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--im-text-primary);
    font-size: 13px;
    outline: none;
  }

  .clear-btn {
    color: var(--im-text-tertiary);
    display: inline-flex;
  }

  .search-btn {
    height: 34px;
    padding: 0 12px;
    border-radius: 10px;
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
    font-size: 13px;
    font-weight: 600;
    flex-shrink: 0;
  }

  .toast-bar {
    padding: 6px 14px;
    font-size: 12px;
    font-weight: 500;
    flex-shrink: 0;
  }

  .toast-bar.ok {
    background: var(--im-success-soft);
    color: var(--im-success);
  }

  .toast-bar.err {
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }

  .contacts-body {
    flex: 1;
    min-height: 0;
    position: relative;
    display: flex;
  }

  .scroll-area {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }

  .section-cap {
    height: var(--im-section-header-h);
    padding: 0 var(--im-page-px);
    display: flex;
    align-items: center;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--im-text-tertiary);
    background: var(--im-bg-surface-subtle);
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
    position: sticky;
    top: 0;
    z-index: 2;
  }

  .std-row {
    width: 100%;
    height: var(--im-std-row-h);
    padding: 0 var(--im-page-px);
    display: flex;
    align-items: center;
    gap: 12px;
    text-align: left;
    background: var(--im-bg-surface);
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
  }

  .std-row.clickable:hover,
  .action-row:hover {
    background: var(--im-bg-hover);
  }

  .action-icon {
    width: 40px;
    height: 40px;
    border-radius: 10px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .action-icon.accent {
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
  }

  .avatar-wrap {
    position: relative;
    width: 40px;
    height: 40px;
    flex-shrink: 0;
  }

  .online-dot {
    position: absolute;
    bottom: -1px;
    right: -1px;
    width: 10px;
    height: 10px;
    border-radius: 999px;
    background: var(--im-success);
    border: 2px solid var(--im-bg-surface);
  }

  .row-meta {
    flex: 1;
    min-width: 0;
  }

  .row-name {
    font-size: 14.5px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row-sub {
    font-size: 12px;
    color: var(--im-text-tertiary);
    font-family: var(--im-font-mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .btn-pair {
    display: inline-flex;
    gap: 6px;
    flex-shrink: 0;
  }

  .pill-btn {
    height: 30px;
    padding: 0 11px;
    border-radius: 8px;
    font-size: 12.5px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .pill-btn.accent {
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
  }

  .pill-btn.ghost {
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
  }

  .pill-muted {
    font-size: 12px;
    color: var(--im-text-tertiary);
    flex-shrink: 0;
  }

  .az-rail {
    position: absolute;
    right: 2px;
    top: 50%;
    transform: translateY(-50%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 1px;
    z-index: 4;
  }

  .az-rail button {
    width: 18px;
    height: 16px;
    font-size: 10px;
    font-weight: 700;
    color: var(--im-text-tertiary);
    border-radius: 4px;
  }

  .az-rail button:hover {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .sheet-backdrop {
    position: fixed;
    inset: 0;
    z-index: 70;
    background: rgba(10, 14, 20, 0.48);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
  }

  .sheet-card {
    width: 100%;
    max-width: 380px;
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    border-radius: 16px;
    padding: 18px;
    box-shadow: var(--im-shadow-card);
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .sheet-profile {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .sheet-meta {
    flex: 1;
    min-width: 0;
  }

  .sheet-meta h3 {
    margin: 0;
    font-size: 17px;
    font-weight: 700;
    color: var(--im-text-primary);
  }

  .sheet-meta p {
    margin: 2px 0 0;
    font-size: 12px;
    color: var(--im-text-secondary);
    font-family: var(--im-font-mono);
  }

  .icon-close {
    width: 32px;
    height: 32px;
    border-radius: 9px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-secondary);
  }

  .remark-box label {
    display: block;
    font-size: 12px;
    font-weight: 600;
    color: var(--im-text-secondary);
    margin-bottom: 6px;
  }

  .remark-row {
    display: flex;
    gap: 8px;
  }

  .remark-row input {
    flex: 1;
    min-width: 0;
    height: 34px;
    padding: 0 10px;
    border-radius: 9px;
    background: var(--im-bg-input);
    border: var(--im-hairline) solid var(--im-border-input);
    font-size: 13px;
  }

  .sheet-actions {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }

  .primary-action,
  .danger-action {
    height: 40px;
    border-radius: 11px;
    font-size: 13.5px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }

  .primary-action {
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
  }

  .danger-action {
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }
</style>
