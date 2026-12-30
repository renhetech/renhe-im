<script lang="ts">
  import Avatar from './Avatar.svelte';
  import Icon, { type IconName } from './Icon.svelte';
  import ThemeToggle from './ThemeToggle.svelte';
  import { ApiError, type ApiClient, type HealthResp } from '../lib/api.ts';
  import { isAndroidShell, getAndroidBridge } from '../lib/serverConfig.ts';
  import type { Platform, PublicDevice, PublicUser } from '../lib/session.ts';
  import type { ImStore } from '../lib/store.svelte.ts';
  import type { ThemePreference } from '../lib/theme.ts';
  import { validateDisplayName } from '../lib/validation.ts';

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
    onOpenDiagnostics10k?: () => void;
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
    onOpenDiagnostics10k,
  }: Props = $props();

  const runningInAndroid = isAndroidShell();
  const androidVersion = runningInAndroid ? (getAndroidBridge()?.getAppVersion?.() ?? '0.1.0') : '';

  let editingName = $state(false);
  let draftName = $state('');
  let savingName = $state(false);
  let nameError = $state<string | null>(null);
  let nameSaved = $state(false);

  let avatarInputEl: HTMLInputElement | undefined = $state();
  let uploadingAvatar = $state(false);
  let avatarError = $state<string | null>(null);
  let avatarSaved = $state(false);

  let devices = $state<PublicDevice[]>([]);
  let loadingDevices = $state(false);
  let devicesError = $state<string | null>(null);
  let confirmingDeviceId = $state<string | null>(null);
  let revokingDeviceId = $state<string | null>(null);

  let health = $state<HealthResp | null>(null);
  let loggingOut = $state(false);

  function platformIcon(p: Platform): IconName {
    switch (p) {
      case 'android':
        return 'phone';
      case 'cli':
        return 'terminal';
      case 'desktop':
      case 'web':
      default:
        return 'laptop';
    }
  }

  function platformLabel(p: Platform): string {
    switch (p) {
      case 'android':
        return 'Android';
      case 'desktop':
        return '桌面端';
      case 'cli':
        return '命令行';
      case 'web':
      default:
        return '网页端';
    }
  }

  function formatTime(ms: number): string {
    if (!ms) return '—';
    const d = new Date(ms);
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }

  async function refreshDevices() {
    loadingDevices = true;
    devicesError = null;
    try {
      const resp = await api.listDevices();
      devices = resp.devices;
    } catch (err) {
      devicesError = err instanceof ApiError ? err.message : '加载设备列表失败';
    } finally {
      loadingDevices = false;
    }
  }

  async function fetchHealth() {
    try {
      health = await api.health();
    } catch {
      health = null;
    }
  }

  $effect(() => {
    void user.id;
    void refreshDevices();
    void fetchHealth();
  });

  function startEditName() {
    draftName = user.display_name;
    nameError = null;
    nameSaved = false;
    editingName = true;
  }

  function cancelEditName() {
    editingName = false;
    nameError = null;
  }

  async function submitName(event: SubmitEvent) {
    event.preventDefault();
    nameError = null;
    const err = validateDisplayName(draftName);
    if (err) {
      nameError = err;
      return;
    }
    const clean = draftName.trim();
    if (clean === user.display_name) {
      editingName = false;
      return;
    }
    savingName = true;
    try {
      const updated = await api.patchMe({ display_name: clean });
      onUserUpdated(updated);
      editingName = false;
      nameSaved = true;
      setTimeout(() => {
        nameSaved = false;
      }, 2200);
    } catch (e) {
      nameError = e instanceof ApiError ? e.message : '保存昵称失败';
    } finally {
      savingName = false;
    }
  }

  async function handleRevoke(device: PublicDevice) {
    revokingDeviceId = device.id;
    devicesError = null;
    try {
      await api.revokeDevice(device.id);
      confirmingDeviceId = null;
      if (device.id === currentDeviceId || device.is_current) {
        await onLogout('当前设备会话已被撤销，请重新登录。');
        return;
      }
      await refreshDevices();
    } catch (err) {
      devicesError = err instanceof ApiError ? err.message : '撤销设备失败';
    } finally {
      revokingDeviceId = null;
    }
  }

  async function handleLogoutClick() {
    loggingOut = true;
    try {
      await onLogout(null);
    } finally {
      loggingOut = false;
    }
  }

  function triggerAvatarPick() {
    avatarError = null;
    avatarInputEl?.click();
  }

  async function handleAvatarSelected(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    avatarError = null;
    avatarSaved = false;
    if (!file.type.startsWith('image/') || file.type === 'image/svg+xml') {
      avatarError = '请选择 PNG、JPEG、WebP 或 GIF 位图图片';
      return;
    }
    uploadingAvatar = true;
    try {
      const uploaded = await api.uploadMedia(file, { filename: file.name || 'avatar.png' });
      if (!uploaded.is_inline_safe || !uploaded.mime.startsWith('image/')) {
        avatarError = '服务端检测到该文件并非安全位图，无法设为头像';
        return;
      }
      const updated = await api.patchMe({ avatar_sha256: uploaded.sha256 });
      onUserUpdated(updated);
      avatarSaved = true;
      setTimeout(() => {
        avatarSaved = false;
      }, 2200);
    } catch (err) {
      avatarError = err instanceof ApiError ? err.message : '上传头像失败';
    } finally {
      uploadingAvatar = false;
    }
  }

  async function handleClearAvatar() {
    if (!user.avatar_sha256) return;
    avatarError = null;
    uploadingAvatar = true;
    try {
      const updated = await api.patchMe({ avatar_sha256: null });
      onUserUpdated(updated);
    } catch (err) {
      avatarError = err instanceof ApiError ? err.message : '移除头像失败';
    } finally {
      uploadingAvatar = false;
    }
  }
</script>

<div class="me-scroll">
  <div class="me-inner">
    <!-- Profile Card -->
    <section class="card profile-card" aria-label="个人资料">
      <div class="profile-row">
        <div class="avatar-editor">
          <Avatar
            name={user.display_name}
            seed={user.id}
            size={64}
            src={store.avatarUrl(user.avatar_sha256)}
          />
          <input
            bind:this={avatarInputEl}
            type="file"
            accept="image/png,image/jpeg,image/webp,image/gif"
            class="sr-file-input"
            onchange={handleAvatarSelected}
          />
        </div>
        <div class="profile-meta">
          {#if editingName}
            <form class="name-edit-form" onsubmit={submitName}>
              <input
                type="text"
                bind:value={draftName}
                aria-label="新昵称"
                maxlength="64"
                disabled={savingName}
                required
              />
              <button
                type="submit"
                class="icon-action primary"
                title="保存"
                aria-label="保存昵称"
                disabled={savingName}
              >
                <Icon name="check" size={16} />
              </button>
              <button
                type="button"
                class="icon-action"
                title="取消"
                aria-label="取消修改"
                onclick={cancelEditName}
                disabled={savingName}
              >
                <Icon name="x" size={16} />
              </button>
            </form>
            {#if nameError}
              <p class="inline-err" role="alert">{nameError}</p>
            {/if}
          {:else}
            <div class="name-line">
              <h2>{user.display_name}</h2>
              <button
                type="button"
                class="inline-edit-btn"
                onclick={startEditName}
                aria-label="编辑昵称"
              >
                <Icon name="edit" size={14} />
                <span>编辑</span>
              </button>
              {#if nameSaved}
                <span class="saved-pill" role="status">已保存</span>
              {/if}
            </div>
            <p class="handle-text">@{user.handle}</p>
            <div class="avatar-actions">
              <button
                type="button"
                class="inline-edit-btn"
                disabled={uploadingAvatar}
                onclick={triggerAvatarPick}
              >
                <Icon name="image" size={14} />
                <span>{uploadingAvatar ? '上传中…' : '更换头像'}</span>
              </button>
              {#if user.avatar_sha256}
                <button
                  type="button"
                  class="avatar-clear-btn"
                  disabled={uploadingAvatar}
                  onclick={handleClearAvatar}
                >
                  移除
                </button>
              {/if}
              {#if avatarSaved}
                <span class="saved-pill" role="status">头像已更新</span>
              {/if}
            </div>
            {#if avatarError}
              <p class="inline-err" role="alert">{avatarError}</p>
            {/if}
          {/if}
        </div>
      </div>
    </section>

    <!-- Appearance Card -->
    <section class="section">
      <div class="section-head">外观主题</div>
      <div class="card padded">
        <ThemeToggle value={themePref} onchange={onThemeChange} />
        <p class="hint">
          浅色采用冷雾纸白中性底，深色采用曜石墨黑防眩光底，正文与辅助信息均满足 WCAG AA 对比度。
        </p>
      </div>
    </section>

    <!-- Active Devices Card -->
    <section class="section">
      <div class="section-head-row">
        <span class="section-head">登录设备</span>
        <button
          type="button"
          class="refresh-btn"
          onclick={refreshDevices}
          disabled={loadingDevices}
          aria-label="刷新设备列表"
        >
          <Icon name="refresh" size={14} />
          <span>{loadingDevices ? '刷新中' : '刷新'}</span>
        </button>
      </div>

      <div class="card list-card">
        {#if devicesError}
          <div class="row-feedback error" role="alert">
            <Icon name="alert" size={15} />
            <span>{devicesError}</span>
          </div>
        {/if}

        {#if loadingDevices && devices.length === 0}
          <div class="row-feedback">正在加载设备列表…</div>
        {:else if devices.length === 0}
          <div class="row-feedback">暂无设备记录</div>
        {:else}
          {#each devices as device (device.id)}
            <div class={['device-row', device.revoked_at !== null && 'revoked']}>
              <div class="device-icon">
                <Icon name={platformIcon(device.platform)} size={18} />
              </div>
              <div class="device-info">
                <div class="device-title-row">
                  <span class="device-name">{device.device_name}</span>
                  {#if device.is_current || device.id === currentDeviceId}
                    <span class="badge current">当前设备</span>
                  {/if}
                  {#if device.revoked_at !== null}
                    <span class="badge revoked-badge">已撤销</span>
                  {/if}
                </div>
                <div class="device-sub tabular-nums">
                  {platformLabel(device.platform)} · 最近活跃 {formatTime(device.last_seen_at)}
                </div>
              </div>

              {#if device.revoked_at === null}
                {#if confirmingDeviceId === device.id}
                  <div class="confirm-group">
                    <button
                      type="button"
                      class="btn-danger-solid"
                      disabled={revokingDeviceId === device.id}
                      onclick={() => handleRevoke(device)}
                    >
                      {revokingDeviceId === device.id ? '处理中' : '确认'}
                    </button>
                    <button
                      type="button"
                      class="btn-ghost"
                      disabled={revokingDeviceId === device.id}
                      onclick={() => (confirmingDeviceId = null)}
                    >
                      取消
                    </button>
                  </div>
                {:else}
                  <button
                    type="button"
                    class="revoke-btn"
                    onclick={() => (confirmingDeviceId = device.id)}
                  >
                    撤销
                  </button>
                {/if}
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </section>

    <!-- Security & Sync Transparency -->
    <section class="section">
      <div class="section-head">安全与同步说明</div>
      <div class="card padded info-grid">
        <div class="info-item">
          <span class="info-label">加密模式</span>
          <span class="info-value">
            {health?.cipher_mode === 'tls_only' || !health ? 'TLS 1.3 传输加密（v1 非 E2EE）' : health.cipher_mode}
          </span>
        </div>
        <div class="info-item">
          <span class="info-label">后台推送</span>
          <span class="info-value">无 GMS 依赖 · 依赖 WSS 长连接与重连 sync/diff 补洞</span>
        </div>
        <div class="info-item">
          <span class="info-label">可选推送</span>
          <span class="info-value">支持自托管 ntfy / UnifiedPush 唤醒（不传正文）</span>
        </div>
        {#if health}
          <div class="info-item">
            <span class="info-label">服务端状态</span>
            <span class="info-value tabular-nums">
              v{health.version} · 正常 · 在线连接 {health.active_ws}
            </span>
          </div>
        {/if}
        {#if runningInAndroid || serverUrl}
          <div class="info-item">
            <span class="info-label">当前服务器</span>
            <span class="info-value" style="font-family: var(--im-font-mono); word-break: break-all;">
              {serverUrl || '同源默认'}
            </span>
          </div>
        {/if}
        {#if runningInAndroid}
          <div class="info-item">
            <span class="info-label">Android 壳版本</span>
            <span class="info-value tabular-nums">
              v{androidVersion}
              {#if onServerUrlChange && getAndroidBridge()?.openServerSettings}
                · <button type="button" style="color: var(--im-accent-text); font-weight: 600;" onclick={() => getAndroidBridge()?.openServerSettings?.()}>切换服务器</button>
              {/if}
            </span>
          </div>
        {/if}
      </div>
    </section>

    <!-- Dev Diagnostics: 10,000-message Virtual Scroll -->
    {#if onOpenDiagnostics10k}
      <section class="section">
        <div class="section-head">开发诊断 · 性能基准</div>
        <div class="card padded diag-card">
          <div class="diag-info">
            <div class="diag-title">10,000 条消息虚拟滚动压测</div>
            <div class="diag-sub">生成混排文字 / 引用 / 语音 / 文件 / 撤回记录的本地合成会话，实时观测 FPS 与 DOM 行数。</div>
          </div>
          <button
            type="button"
            class="diag-btn"
            data-testid="open-10k-diag"
            onclick={onOpenDiagnostics10k}
          >
            <Icon name="zap" size={15} />
            <span>打开压测会话</span>
          </button>
        </div>
      </section>
    {/if}

    <!-- Logout Action -->
    <section class="section">
      <button
        type="button"
        class="logout-btn"
        onclick={handleLogoutClick}
        disabled={loggingOut}
      >
        <Icon name="logout" size={17} />
        <span>{loggingOut ? '正在退出并清理本地缓存…' : '退出登录并清除本机缓存'}</span>
      </button>
    </section>
  </div>
</div>

<style>
  .me-scroll {
    height: 100%;
    overflow-y: auto;
    padding: 16px var(--im-page-px) 32px;
  }

  .me-inner {
    max-width: 640px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .card {
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    border-radius: var(--im-radius-card);
  }

  .card.padded {
    padding: 14px;
  }

  .profile-card {
    padding: 16px;
  }

  .profile-row {
    display: flex;
    align-items: center;
    gap: 14px;
  }

  .profile-meta {
    flex: 1;
    min-width: 0;
  }

  .name-line {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .name-line h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 700;
    letter-spacing: -0.015em;
    color: var(--im-text-primary);
    overflow-wrap: anywhere;
  }

  .handle-text {
    margin: 3px 0 0;
    font-size: 13px;
    color: var(--im-text-secondary);
    font-family: var(--im-font-mono);
  }

  .inline-edit-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px;
    border-radius: 8px;
    font-size: 12px;
    font-weight: 500;
    color: var(--im-accent-text);
    background: var(--im-accent-soft);
    transition: opacity var(--im-dur-fast) var(--im-ease-out);
  }

  .inline-edit-btn:hover {
    opacity: 0.85;
  }

  .saved-pill {
    font-size: 12px;
    font-weight: 500;
    color: var(--im-success);
    background: var(--im-success-soft);
    padding: 2px 8px;
    border-radius: var(--im-radius-pill);
  }

  .name-edit-form {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .name-edit-form input {
    flex: 1;
    min-width: 0;
    height: 36px;
    padding: 0 10px;
    border-radius: 9px;
    background: var(--im-bg-input);
    border: 1px solid var(--im-accent-fill);
    font-size: 14px;
  }

  .name-edit-form input:focus {
    outline: none;
    box-shadow: 0 0 0 3px var(--im-focus-ring);
  }

  .icon-action {
    width: 34px;
    height: 34px;
    border-radius: 9px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
    border: var(--im-hairline) solid var(--im-border-hairline);
  }

  .icon-action.primary {
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    border-color: transparent;
  }

  .inline-err {
    margin: 6px 0 0;
    font-size: 12px;
    color: var(--im-danger);
  }

  .section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .section-head-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .section-head {
    padding-left: 4px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--im-text-secondary);
  }

  .refresh-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    border-radius: 8px;
    font-size: 12px;
    color: var(--im-accent-text);
  }

  .refresh-btn:hover:not(:disabled) {
    background: var(--im-accent-soft);
  }

  .hint {
    margin: 10px 2px 0;
    font-size: 12px;
    color: var(--im-text-tertiary);
    line-height: 1.5;
  }

  .list-card {
    overflow: hidden;
  }

  .row-feedback {
    padding: 14px 16px;
    font-size: 13px;
    color: var(--im-text-secondary);
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .row-feedback.error {
    color: var(--im-danger);
    background: var(--im-danger-soft);
  }

  .device-row {
    min-height: var(--im-std-row-h);
    padding: 10px 14px;
    display: flex;
    align-items: center;
    gap: 12px;
    border-top: var(--im-hairline) solid var(--im-border-hairline);
  }

  .device-row:first-child {
    border-top: none;
  }

  .device-row.revoked {
    opacity: 0.62;
  }

  .device-icon {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .device-info {
    flex: 1;
    min-width: 0;
  }

  .device-title-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .device-name {
    font-size: 14px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .device-sub {
    margin-top: 2px;
    font-size: 12px;
    color: var(--im-text-tertiary);
  }

  .badge {
    font-size: 11px;
    font-weight: 600;
    padding: 1px 7px;
    border-radius: var(--im-radius-pill);
  }

  .badge.current {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .badge.revoked-badge {
    background: var(--im-bg-canvas);
    color: var(--im-text-tertiary);
  }

  .revoke-btn {
    padding: 5px 10px;
    border-radius: 8px;
    font-size: 12.5px;
    font-weight: 500;
    color: var(--im-danger);
    transition: background-color var(--im-dur-fast) var(--im-ease-out);
  }

  .revoke-btn:hover {
    background: var(--im-danger-soft);
  }

  .confirm-group {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .btn-danger-solid {
    padding: 5px 10px;
    border-radius: 8px;
    font-size: 12px;
    font-weight: 600;
    background: var(--im-danger);
    color: var(--im-text-inverse);
  }

  :global([data-theme="dark"]) .btn-danger-solid {
    color: var(--im-accent-on-fill);
  }

  .btn-ghost {
    padding: 5px 8px;
    border-radius: 8px;
    font-size: 12px;
    color: var(--im-text-secondary);
    background: var(--im-bg-canvas);
  }

  .info-grid {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .info-item {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    font-size: 13px;
  }

  .info-label {
    color: var(--im-text-secondary);
    flex-shrink: 0;
  }

  .info-value {
    color: var(--im-text-primary);
    text-align: right;
  }

  .logout-btn {
    width: 100%;
    height: 46px;
    border-radius: var(--im-radius-card);
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    color: var(--im-danger);
    font-size: 14px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .logout-btn:hover:not(:disabled) {
    background: var(--im-danger-soft);
  }

  .logout-btn:active:not(:disabled) {
    transform: scale(0.99);
  }

  .diag-card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    flex-wrap: wrap;
  }

  .diag-info {
    flex: 1;
    min-width: 190px;
  }

  .diag-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--im-text-primary);
  }

  .diag-sub {
    margin-top: 3px;
    font-size: 12px;
    color: var(--im-text-tertiary);
    line-height: 1.45;
  }

  .diag-btn {
    height: 36px;
    padding: 0 13px;
    border-radius: 10px;
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
    font-size: 13px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .diag-btn:hover {
    background: var(--im-bg-active);
  }

  .avatar-editor {
    position: relative;
    flex-shrink: 0;
  }

  .sr-file-input {
    display: none;
  }

  .avatar-actions {
    margin-top: 8px;
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .avatar-clear-btn {
    padding: 4px 8px;
    border-radius: 8px;
    font-size: 12px;
    font-weight: 500;
    color: var(--im-text-secondary);
    background: var(--im-bg-canvas);
    border: var(--im-hairline) solid var(--im-border-hairline);
  }

  .avatar-clear-btn:hover:not(:disabled) {
    color: var(--im-danger);
    background: var(--im-danger-soft);
  }
</style>
