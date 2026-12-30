<script lang="ts">
  import Avatar from './Avatar.svelte';
  import EmptyTabPane from './EmptyTabPane.svelte';
  import Icon from './Icon.svelte';
  import type { ApiClient } from '../lib/api.ts';
  import type { ImStore } from '../lib/store.svelte.ts';
  import {
    conversationDisplayName,
    formatConversationTime,
    SYNTHETIC_CONV_ID,
  } from '../lib/sync.ts';
  import type { ConversationSummary, SearchMessageHit } from '../lib/types.ts';

  interface Props {
    api: ApiClient;
    store: ImStore;
    onOpenChat: (convId: string, opts?: { highlightMsgId?: string; aroundSeq?: number }) => void;
    onNewGroup: () => void;
  }

  let { api, store, onOpenChat, onNewGroup }: Props = $props();

  let searchQuery = $state('');
  let searching = $state(false);
  let searchHits = $state<SearchMessageHit[]>([]);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;

  let menuConvId = $state<string | null>(null);
  let longPressTimer: ReturnType<typeof setTimeout> | null = null;

  const trimmedQ = $derived(searchQuery.trim());

  const filteredConversations = $derived.by(() => {
    const q = trimmedQ.toLowerCase();
    const list = store.syntheticConv ? [store.syntheticConv, ...store.conversations] : store.conversations;
    if (!q) return list;
    return list.filter((c) => {
      const name = conversationDisplayName(c).toLowerCase();
      const preview = (c.last_msg_preview ?? '').toLowerCase();
      return name.includes(q) || preview.includes(q);
    });
  });

  function handleSearchInput() {
    if (searchTimer) clearTimeout(searchTimer);
    const q = searchQuery.trim();
    if (!q) {
      searchHits = [];
      searching = false;
      return;
    }
    searching = true;
    searchTimer = setTimeout(async () => {
      try {
        const res = await api.searchMessages(q, null, 20);
        if (searchQuery.trim() === q) {
          searchHits = res.hits;
        }
      } catch {
        searchHits = [];
      } finally {
        searching = false;
      }
    }, 220);
  }

  function clearSearch() {
    searchQuery = '';
    searchHits = [];
    searching = false;
  }

  function openMenu(e: MouseEvent, convId: string) {
    if (convId === SYNTHETIC_CONV_ID) return;
    e.preventDefault();
    e.stopPropagation();
    menuConvId = menuConvId === convId ? null : convId;
  }

  function startLongPress(convId: string) {
    if (convId === SYNTHETIC_CONV_ID) return;
    if (longPressTimer) clearTimeout(longPressTimer);
    longPressTimer = setTimeout(() => {
      menuConvId = convId;
    }, 480);
  }

  function cancelLongPress() {
    if (longPressTimer) {
      clearTimeout(longPressTimer);
      longPressTimer = null;
    }
  }

  async function togglePin(c: ConversationSummary) {
    menuConvId = null;
    await store.togglePin(c.id).catch(() => {});
  }

  async function toggleMute(c: ConversationSummary) {
    menuConvId = null;
    await store.toggleMute(c.id).catch(() => {});
  }

  function jumpToHit(hit: SearchMessageHit) {
    clearSearch();
    onOpenChat(hit.message.conv_id, {
      highlightMsgId: hit.message.id,
      aroundSeq: hit.message.conv_seq,
    });
  }

  function isPeerOnline(c: ConversationSummary): boolean {
    if (c.kind !== 'direct' || !c.peer) return false;
    return store.presenceByUser[c.peer.id]?.online ?? false;
  }

  function isSomeoneTyping(c: ConversationSummary): boolean {
    const map = store.typingByConv[c.id];
    if (!map) return false;
    return Object.keys(map).length > 0;
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
<div class="conv-pane" onclick={() => (menuConvId = null)}>
  <!-- Compact Search Bar + New Group -->
  <div class="search-row">
    <div class="search-box">
      <Icon name="search" size={15} />
      <input
        type="search"
        bind:value={searchQuery}
        oninput={handleSearchInput}
        placeholder="搜索会话或消息内容 (FTS5)"
        aria-label="搜索会话或消息"
      />
      {#if searchQuery}
        <button type="button" class="clear-btn" aria-label="清除搜索" onclick={clearSearch}>
          <Icon name="x" size={14} />
        </button>
      {/if}
    </div>
    <button type="button" class="new-group-btn" title="新建群聊" aria-label="新建群聊" onclick={onNewGroup}>
      <Icon name="plus" size={18} />
    </button>
  </div>

  <!-- Connection Status Strip -->
  {#if store.connectionStatus === 'reconnecting' || store.connectionStatus === 'offline'}
    <div class={['status-strip', store.connectionStatus === 'offline' ? 'offline' : 'reconnecting']} role="status">
      <Icon name="wifiOff" size={13} />
      <span>
        {store.connectionStatus === 'offline'
          ? '当前离线，发送的消息将在重连后自动补发'
          : '正在重新连接实时通道…'}
      </span>
      <button type="button" class="retry-link" onclick={() => store.manualReconnect()}>重试</button>
    </div>
  {:else if store.syncBannerNotice}
    <div class="status-strip reconnecting" role="status">
      <Icon name="refresh" size={13} />
      <span>{store.syncBannerNotice}</span>
    </div>
  {/if}

  <div class="scroll-area">
    {#if trimmedQ && (searching || searchHits.length > 0)}
      <div class="section-cap">消息搜索结果</div>
      {#if searching && searchHits.length === 0}
        <div class="search-loading">正在检索…</div>
      {:else}
        {#each searchHits as hit (hit.message.id)}
          <button type="button" class="hit-row" onclick={() => jumpToHit(hit)}>
            <div class="hit-head">
              <span class="hit-conv">{hit.conv_title || hit.sender_display_name}</span>
              <span class="hit-time tabular-nums">{formatConversationTime(hit.message.created_at)}</span>
            </div>
            <div class="hit-snippet">
              <span class="hit-sender">{hit.sender_display_name}:</span>
              {hit.message.content}
            </div>
          </button>
        {/each}
      {/if}
      {#if filteredConversations.length > 0}
        <div class="section-cap">匹配会话</div>
      {/if}
    {/if}

    {#if store.loadingInitial && filteredConversations.length === 0}
      <div class="search-loading">正在同步会话…</div>
    {:else if filteredConversations.length === 0}
      <EmptyTabPane
        icon="messages"
        title={trimmedQ ? '未找到匹配会话' : '暂无会话'}
        description={trimmedQ ? '试试其他关键词搜索消息正文或联系人名称。' : '去「通讯录」添加好友或点击右上角 + 创建群聊。'}
        compact
      />
    {:else}
      {#each filteredConversations as conv (conv.id)}
        {@const active = store.activeConvId === conv.id}
        {@const displayName = conversationDisplayName(conv)}
        {@const online = isPeerOnline(conv)}
        {@const typing = isSomeoneTyping(conv)}
        <div
          class={['conv-row-wrap', conv.pinned && 'pinned', active && 'active']}
          oncontextmenu={(e) => openMenu(e, conv.id)}
          ontouchstart={() => startLongPress(conv.id)}
          ontouchend={cancelLongPress}
          ontouchmove={cancelLongPress}
        >
          <button
            type="button"
            class="conv-row"
            onclick={() => onOpenChat(conv.id)}
          >
            <div class="avatar-slot">
              <Avatar
                name={displayName}
                seed={conv.peer?.id || conv.id}
                size={48}
                src={store.avatarUrl(conv.kind === 'group' ? conv.avatar_sha256 : (conv.peer?.avatar_sha256 ?? conv.avatar_sha256))}
              />
              {#if online}
                <span class="online-dot" aria-label="在线"></span>
              {/if}
              {#if conv.unread_count > 0}
                {#if conv.muted}
                  <span class="unread-dot" aria-label="有新消息（已免打扰）"></span>
                {:else}
                  <span class="unread-badge tabular-nums" aria-label="{conv.unread_count} 条未读">
                    {conv.unread_count > 99 ? '99+' : conv.unread_count}
                  </span>
                {/if}
              {/if}
            </div>

            <div class="conv-content">
              <div class="conv-top-line">
                <span class="conv-name">
                  {#if conv.id === SYNTHETIC_CONV_ID}
                    <span class="diag-tag">压测</span>
                  {/if}
                  {displayName}
                </span>
                <span class="conv-time tabular-nums">
                  {formatConversationTime(conv.last_msg_at ?? conv.updated_at)}
                </span>
              </div>
              <div class="conv-bottom-line">
                <span class={['conv-preview', typing && 'typing']}>
                  {#if typing}
                    正在输入…
                  {:else if store.drafts[conv.id]?.text}
                    <span class="draft-prefix">[草稿]</span>{store.drafts[conv.id]!.text}
                  {:else}
                    {conv.last_msg_preview || (conv.kind === 'group' ? '群聊已创建' : '开始对话吧')}
                  {/if}
                </span>
                <span class="conv-flags">
                  {#if conv.pinned}
                    <Icon name="pin" size={12} />
                  {/if}
                  {#if conv.muted}
                    <Icon name="bellOff" size={13} />
                  {/if}
                </span>
              </div>
            </div>
          </button>

          {#if conv.id !== SYNTHETIC_CONV_ID}
            <button
              type="button"
              class="row-menu-trigger"
              aria-label="会话操作"
              onclick={(e) => openMenu(e, conv.id)}
            >
              <Icon name="more" size={15} />
            </button>
          {/if}

          {#if menuConvId === conv.id}
            <div class="row-popover" role="menu" tabindex="-1" onclick={(e) => e.stopPropagation()}>
              <button type="button" role="menuitem" onclick={() => togglePin(conv)}>
                <Icon name={conv.pinned ? 'pinOff' : 'pin'} size={14} />
                <span>{conv.pinned ? '取消置顶' : '置顶会话'}</span>
              </button>
              <button type="button" role="menuitem" onclick={() => toggleMute(conv)}>
                <Icon name={conv.muted ? 'bell' : 'bellOff'} size={14} />
                <span>{conv.muted ? '取消免打扰' : '消息免打扰'}</span>
              </button>
            </div>
          {/if}
        </div>
      {/each}
    {/if}
  </div>
</div>

<style>
  .conv-pane {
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
    padding: 2px;
  }

  .new-group-btn {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    background: var(--im-bg-input);
    color: var(--im-text-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      color var(--im-dur-fast) var(--im-ease-out);
  }

  .new-group-btn:hover {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .status-strip {
    padding: 6px 12px;
    font-size: 12px;
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .status-strip.reconnecting {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .status-strip.offline {
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }

  .retry-link {
    margin-left: auto;
    font-weight: 600;
    text-decoration: underline;
    flex-shrink: 0;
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
  }

  .search-loading {
    padding: 18px 16px;
    font-size: 13px;
    color: var(--im-text-tertiary);
    text-align: center;
  }

  .hit-row {
    width: 100%;
    padding: 10px var(--im-page-px);
    text-align: left;
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
    transition: background-color var(--im-dur-fast) var(--im-ease-out);
  }

  .hit-row:hover {
    background: var(--im-bg-hover);
  }

  .hit-head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 8px;
  }

  .hit-conv {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .hit-time {
    font-size: 11px;
    color: var(--im-text-tertiary);
    flex-shrink: 0;
  }

  .hit-snippet {
    margin-top: 2px;
    font-size: 12.5px;
    color: var(--im-text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .hit-sender {
    color: var(--im-accent-text);
    font-weight: 500;
    margin-right: 4px;
  }

  .conv-row-wrap {
    position: relative;
    background: var(--im-bg-surface);
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
  }

  .conv-row-wrap.pinned {
    background: var(--im-bg-pinned);
  }

  .conv-row-wrap.active {
    background: var(--im-bg-active);
  }

  .conv-row-wrap:hover .row-menu-trigger {
    opacity: 1;
  }

  .conv-row {
    width: 100%;
    height: var(--im-chat-row-h);
    padding: 0 var(--im-page-px);
    display: flex;
    align-items: center;
    gap: var(--im-avatar-gap);
    text-align: left;
    transition: background-color var(--im-dur-fast) var(--im-ease-out);
  }

  .conv-row:hover {
    background: var(--im-bg-hover);
  }

  .avatar-slot {
    position: relative;
    width: var(--im-avatar-chat);
    height: var(--im-avatar-chat);
    flex-shrink: 0;
  }

  .online-dot {
    position: absolute;
    bottom: -1px;
    right: -1px;
    width: 12px;
    height: 12px;
    border-radius: 999px;
    background: var(--im-success);
    border: 2px solid var(--im-bg-surface);
  }

  .unread-badge {
    position: absolute;
    top: -4px;
    right: -6px;
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: var(--im-radius-pill);
    background: var(--im-unread);
    color: var(--im-unread-on-fill);
    font-size: 11px;
    font-weight: 700;
    line-height: 18px;
    text-align: center;
    box-shadow: 0 0 0 1.5px var(--im-bg-surface);
  }

  .unread-dot {
    position: absolute;
    top: -2px;
    right: -2px;
    width: var(--im-unread-dot);
    height: var(--im-unread-dot);
    border-radius: 999px;
    background: var(--im-unread);
    box-shadow: 0 0 0 1.5px var(--im-bg-surface);
  }

  .conv-content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .conv-top-line,
  .conv-bottom-line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .conv-name {
    font-size: 15px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .diag-tag {
    font-size: 10px;
    font-weight: 700;
    padding: 1px 5px;
    border-radius: 5px;
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .conv-time {
    font-size: 11.5px;
    color: var(--im-text-tertiary);
    flex-shrink: 0;
  }

  .conv-preview {
    font-size: 13px;
    color: var(--im-text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .conv-preview.typing {
    color: var(--im-accent-text);
    font-weight: 500;
  }

  .draft-prefix {
    color: var(--im-danger);
    font-weight: 500;
    margin-right: 4px;
  }

  .conv-flags {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--im-text-tertiary);
    flex-shrink: 0;
  }

  .row-menu-trigger {
    position: absolute;
    right: 6px;
    bottom: 6px;
    width: 24px;
    height: 24px;
    border-radius: 7px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-tertiary);
    background: var(--im-bg-surface);
    opacity: 0;
    transition: opacity var(--im-dur-fast) var(--im-ease-out);
  }

  .row-menu-trigger:hover {
    color: var(--im-text-primary);
    background: var(--im-bg-hover);
  }

  .row-popover {
    position: absolute;
    right: 12px;
    top: 44px;
    z-index: 30;
    min-width: 136px;
    padding: 5px;
    border-radius: 12px;
    background: var(--im-bg-menu-inverse);
    color: var(--im-text-inverse);
    box-shadow: var(--im-shadow-card);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .row-popover button {
    padding: 8px 10px;
    border-radius: 8px;
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--im-text-inverse);
    text-align: left;
  }

  .row-popover button:hover {
    background: rgba(255, 255, 255, 0.12);
  }
</style>
