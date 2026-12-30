<script lang="ts">
  import Avatar from './Avatar.svelte';
  import BrandMark from './BrandMark.svelte';
  import ChatView from './ChatView.svelte';
  import ContactsView from './ContactsView.svelte';
  import ConversationList from './ConversationList.svelte';
  import CreateGroupModal from './CreateGroupModal.svelte';
  import Icon, { type IconName } from './Icon.svelte';
  import MePanel from './MePanel.svelte';
  import ThemeToggle from './ThemeToggle.svelte';
  import type { ApiClient } from '../lib/api.ts';
  import type { ImStore } from '../lib/store.svelte.ts';
  import type { PublicUser } from '../lib/session.ts';
  import type { ThemePreference } from '../lib/theme.ts';

  type TabId = 'messages' | 'contacts' | 'me';

  interface Props {
    api: ApiClient;
    store: ImStore;
    user: PublicUser;
    currentDeviceId: string;
    themePref: ThemePreference;
    serverUrl?: string;
    onThemeChange: (pref: ThemePreference) => void;
    onServerUrlChange?: (rawUrl: string) => Promise<string | null>;
    onUserUpdated: (user: PublicUser) => void;
    onLogout: (notice?: string | null) => Promise<void>;
  }

  let {
    api,
    store,
    user,
    currentDeviceId,
    themePref,
    serverUrl = '',
    onThemeChange,
    onServerUrlChange,
    onUserUpdated,
    onLogout,
  }: Props = $props();

  let activeTab = $state<TabId>('messages');
  let createGroupOpen = $state(false);
  let mobileInChat = $state(false);

  const TABS: Array<{ id: TabId; label: string; icon: IconName }> = [
    { id: 'messages', label: '消息', icon: 'messages' },
    { id: 'contacts', label: '通讯录', icon: 'contacts' },
    { id: 'me', label: '我', icon: 'me' },
  ];

  const tabTitle = $derived(TABS.find((t) => t.id === activeTab)?.label ?? '消息');
  const activeConv = $derived(store.activeConversation);

  function openChat(convId: string, opts?: { highlightMsgId?: string; aroundSeq?: number }) {
    activeTab = 'messages';
    mobileInChat = true;
    if (store.activeConvId === convId && !opts?.highlightMsgId && opts?.aroundSeq === undefined) {
      return;
    }
    void store.selectConversation(convId, opts);
  }

  function backFromMobileChat() {
    mobileInChat = false;
    store.activeConvId = null;
  }

  function openDiagnostics10k() {
    store.openSynthetic10kThread();
    activeTab = 'messages';
    mobileInChat = true;
  }
</script>

<div class="shell">
  <!-- Desktop Left Navigation Rail (>= 768px) -->
  <aside class="rail" aria-label="主导航">
    <div class="rail-brand">
      <BrandMark size={34} />
    </div>

    <nav class="rail-nav">
      {#each TABS as tab (tab.id)}
        <button
          type="button"
          class={['rail-btn', activeTab === tab.id && 'active']}
          aria-label={tab.label}
          aria-current={activeTab === tab.id ? 'page' : undefined}
          title={tab.label}
          onclick={() => (activeTab = tab.id)}
        >
          <Icon name={tab.icon} size={21} />
          {#if tab.id === 'messages' && store.totalUnread > 0}
            <span class="nav-badge tabular-nums">
              {store.totalUnread > 99 ? '99+' : store.totalUnread}
            </span>
          {:else if tab.id === 'contacts' && store.pendingFriendCount > 0}
            <span class="nav-dot"></span>
          {/if}
        </button>
      {/each}
    </nav>

    <div class="rail-bottom">
      <ThemeToggle value={themePref} onchange={onThemeChange} compact />
      <button
        type="button"
        class="rail-avatar-btn"
        aria-label="打开个人中心"
        onclick={() => (activeTab = 'me')}
      >
        <Avatar name={user.display_name} seed={user.id} size={36} src={store.avatarUrl(user.avatar_sha256)} />
      </button>
    </div>
  </aside>

  <!-- List Pane (320px on desktop; full width on mobile when not inside a chat) -->
  <section class={['list-pane', (activeTab === 'me' || mobileInChat) && 'hide-mobile']}>
    <header class="topbar">
      <h1 class="topbar-title">{tabTitle}</h1>
      <div class="topbar-actions">
        <ThemeToggle value={themePref} onchange={onThemeChange} compact />
      </div>
    </header>

    <div class="pane-body">
      {#if activeTab === 'messages'}
        <ConversationList
          {api}
          {store}
          onOpenChat={openChat}
          onNewGroup={() => (createGroupOpen = true)}
        />
      {:else if activeTab === 'contacts'}
        <ContactsView
          {api}
          {store}
          onOpenChat={(convId) => openChat(convId)}
          onNewGroup={() => (createGroupOpen = true)}
        />
      {:else}
        <div class="me-sidebar-summary">
          <div class="me-mini-card">
            <Avatar name={user.display_name} seed={user.id} size={48} src={store.avatarUrl(user.avatar_sha256)} />
            <div class="me-mini-text">
              <div class="me-mini-name">{user.display_name}</div>
              <div class="me-mini-handle">@{user.handle}</div>
            </div>
          </div>
          <p class="me-mini-note">在右侧管理个人昵称、外观主题、多端设备会话、安全说明与 10k 压测。</p>
        </div>
      {/if}
    </div>
  </section>

  <!-- Main Canvas -->
  <main class={['main-canvas', (activeTab === 'me' || mobileInChat) && 'show-mobile']}>
    {#if activeTab === 'me'}
      <header class="topbar canvas-topbar">
        <h2 class="topbar-title">个人中心与设置</h2>
      </header>
      <div class="canvas-body">
        <MePanel
          {api}
          {store}
          {user}
          {currentDeviceId}
          {themePref}
          {serverUrl}
          {onThemeChange}
          {onServerUrlChange}
          {onUserUpdated}
          {onLogout}
          onOpenDiagnostics10k={openDiagnostics10k}
        />
      </div>
    {:else if activeConv}
      <ChatView
        conv={activeConv}
        {store}
        myUserId={user.id}
        onBack={backFromMobileChat}
      />
    {:else}
      <div class="canvas-empty">
        <BrandMark size={52} />
        <h2>欢迎回来，{user.display_name}</h2>
        <p>选择左侧会话开始实时沟通，或前往「通讯录」添加好友与创建群聊。</p>
      </div>
    {/if}
  </main>

  <!-- Mobile Bottom 3-Tab Bar (< 768px, hidden while inside a chat view) -->
  {#if !mobileInChat}
    <nav class="tabbar" aria-label="底部导航">
      {#each TABS as tab (tab.id)}
        <button
          type="button"
          class={['tab-btn', activeTab === tab.id && 'active']}
          aria-current={activeTab === tab.id ? 'page' : undefined}
          onclick={() => {
            activeTab = tab.id;
            mobileInChat = false;
          }}
        >
          <span class="tab-icon-wrap">
            <Icon name={tab.icon} size={21} strokeWidth={activeTab === tab.id ? 2 : 1.75} />
            {#if tab.id === 'messages' && store.totalUnread > 0}
              <span class="nav-badge tabular-nums">
                {store.totalUnread > 99 ? '99+' : store.totalUnread}
              </span>
            {:else if tab.id === 'contacts' && store.pendingFriendCount > 0}
              <span class="nav-dot"></span>
            {/if}
          </span>
          <span>{tab.label}</span>
        </button>
      {/each}
    </nav>
  {/if}

  {#if createGroupOpen}
    <CreateGroupModal
      {store}
      onClose={() => (createGroupOpen = false)}
      onCreated={(convId) => {
        createGroupOpen = false;
        openChat(convId);
      }}
    />
  {/if}
</div>

<style>
  .shell {
    height: 100%;
    width: 100%;
    display: flex;
    flex-direction: column;
    background: var(--im-bg-canvas);
    overflow: hidden;
  }

  .rail {
    display: none;
  }

  .topbar {
    height: var(--im-topbar-h);
    padding: 0 var(--im-page-px);
    display: flex;
    align-items: center;
    justify-content: space-between;
    background: var(--im-bg-chrome);
    backdrop-filter: var(--im-glass-blur);
    -webkit-backdrop-filter: var(--im-glass-blur);
    border-bottom: var(--im-hairline) solid var(--im-border-chrome);
    flex-shrink: 0;
  }

  .topbar-title {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
    letter-spacing: -0.015em;
    color: var(--im-text-primary);
  }

  .topbar-actions {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .list-pane {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--im-bg-surface);
  }

  .list-pane.hide-mobile {
    display: none;
  }

  .pane-body {
    flex: 1;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }

  .main-canvas {
    display: none;
    flex: 1;
    min-height: 0;
    flex-direction: column;
    background: var(--im-bg-canvas);
  }

  .main-canvas.show-mobile {
    display: flex;
  }

  .canvas-body {
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }

  .canvas-empty {
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: 10px;
    padding: 32px;
  }

  .canvas-empty h2 {
    margin: 6px 0 0;
    font-size: 18px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--im-text-primary);
  }

  .canvas-empty p {
    margin: 0;
    max-width: 300px;
    font-size: 13.5px;
    color: var(--im-text-secondary);
    line-height: 1.55;
  }

  .me-sidebar-summary {
    padding: 14px var(--im-page-px);
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .me-mini-card {
    display: flex;
    align-items: center;
    gap: 12px;
    height: var(--im-chat-row-h);
    padding: 0 12px;
    border-radius: var(--im-radius-card);
    background: var(--im-bg-pinned);
  }

  .me-mini-text {
    min-width: 0;
    flex: 1;
  }

  .me-mini-name {
    font-size: 15px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .me-mini-handle {
    margin-top: 2px;
    font-size: 12px;
    color: var(--im-text-secondary);
    font-family: var(--im-font-mono);
  }

  .me-mini-note {
    margin: 0 2px;
    font-size: 12.5px;
    line-height: 1.5;
    color: var(--im-text-tertiary);
  }

  .nav-badge {
    position: absolute;
    top: -4px;
    right: -8px;
    min-width: 16px;
    height: 16px;
    padding: 0 4px;
    border-radius: 999px;
    background: var(--im-unread);
    color: var(--im-unread-on-fill);
    font-size: 10px;
    font-weight: 700;
    line-height: 16px;
    text-align: center;
  }

  .nav-dot {
    position: absolute;
    top: -1px;
    right: -3px;
    width: 8px;
    height: 8px;
    border-radius: 999px;
    background: var(--im-unread);
  }

  /* Mobile Bottom 3-Tab Bar */
  .tabbar {
    height: calc(var(--im-tabbar-h) + env(safe-area-inset-bottom));
    padding-bottom: env(safe-area-inset-bottom);
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    background: var(--im-bg-chrome);
    backdrop-filter: var(--im-glass-blur);
    -webkit-backdrop-filter: var(--im-glass-blur);
    border-top: var(--im-hairline) solid var(--im-border-chrome);
    flex-shrink: 0;
  }

  .tab-btn {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 3px;
    font-size: 11px;
    font-weight: 500;
    color: var(--im-text-secondary);
    transition: color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .tab-icon-wrap {
    position: relative;
    display: inline-flex;
  }

  .tab-btn.active {
    color: var(--im-accent-text);
    font-weight: 600;
  }

  .tab-btn:active {
    transform: scale(0.95);
  }

  /* Desktop Split-Pane Workbench (>= 768px) */
  @media (min-width: 768px) {
    .shell {
      flex-direction: row;
    }

    .rail {
      width: var(--im-rail-w);
      display: flex;
      flex-direction: column;
      align-items: center;
      padding: 14px 0;
      gap: 18px;
      background: var(--im-bg-surface-subtle);
      border-right: var(--im-hairline) solid var(--im-border-hairline);
      flex-shrink: 0;
    }

    .rail-brand {
      padding-bottom: 4px;
    }

    .rail-nav {
      flex: 1;
      display: flex;
      flex-direction: column;
      gap: 8px;
      width: 100%;
      align-items: center;
    }

    .rail-btn {
      position: relative;
      width: 42px;
      height: 42px;
      border-radius: 12px;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: var(--im-text-secondary);
      transition: background-color var(--im-dur-fast) var(--im-ease-out),
        color var(--im-dur-fast) var(--im-ease-out),
        transform var(--im-dur-fast) var(--im-ease-out);
    }

    .rail-btn:hover {
      background: var(--im-bg-hover);
      color: var(--im-text-primary);
    }

    .rail-btn.active {
      background: var(--im-accent-soft);
      color: var(--im-accent-text);
    }

    .rail-btn:active {
      transform: scale(0.95);
    }

    .rail-btn .nav-badge {
      top: 4px;
      right: 2px;
    }

    .rail-btn .nav-dot {
      top: 8px;
      right: 8px;
    }

    .rail-bottom {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 12px;
    }

    .rail-avatar-btn {
      border-radius: 10px;
      transition: transform var(--im-dur-fast) var(--im-ease-out);
    }

    .rail-avatar-btn:active {
      transform: scale(0.95);
    }

    .list-pane,
    .list-pane.hide-mobile {
      display: flex;
      width: var(--im-list-pane-w);
      flex: 0 0 var(--im-list-pane-w);
      border-right: var(--im-hairline) solid var(--im-border-hairline);
    }

    .topbar-actions {
      display: none;
    }

    .main-canvas,
    .main-canvas.show-mobile {
      display: flex;
      flex: 1;
      min-width: 0;
    }

    .tabbar {
      display: none;
    }
  }
</style>
