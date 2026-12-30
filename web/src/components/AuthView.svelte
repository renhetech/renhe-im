<script lang="ts">
  import BrandMark from './BrandMark.svelte';
  import Icon from './Icon.svelte';
  import ThemeToggle from './ThemeToggle.svelte';
  import { ApiError, authRespToSession, type ApiClient } from '../lib/api.ts';
  import type { StoredSession } from '../lib/session.ts';
  import type { ThemePreference } from '../lib/theme.ts';
  import {
    DEFAULT_ANDROID_SERVER_HINT,
    detectClientPlatform,
    detectDeviceName,
    isAndroidShell,
    validateServerUrl,
  } from '../lib/serverConfig.ts';
  import {
    normalizeHandle,
    validateDisplayName,
    validateHandle,
    validatePassword,
  } from '../lib/validation.ts';

  interface Props {
    api: ApiClient;
    themePref: ThemePreference;
    serverUrl?: string;
    notice?: string | null;
    onThemeChange: (pref: ThemePreference) => void;
    onServerUrlChange?: (rawUrl: string) => Promise<string | null>;
    onAuthenticated: (session: StoredSession) => Promise<void> | void;
  }

  let {
    api,
    themePref,
    serverUrl = '',
    notice = null,
    onThemeChange,
    onServerUrlChange,
    onAuthenticated,
  }: Props = $props();

  const runningInAndroid = isAndroidShell();
  let mode = $state<'login' | 'register'>('login');
  let handle = $state('');
  let displayName = $state('');
  let password = $state('');
  let deviceName = $state(detectDeviceName());
  let showServerEditor = $state(runningInAndroid);
  let draftServerUrl = $state('');
  let serverError = $state<string | null>(null);
  let serverWarning = $state<string | null>(null);
  let savingServer = $state(false);
  let submitting = $state(false);
  let errorMsg = $state<string | null>(null);

  $effect(() => {
    draftServerUrl = serverUrl;
    const check = validateServerUrl(serverUrl);
    serverWarning = !('error' in check) ? (check.warning ?? null) : null;
  });

  async function applyServerUrl() {
    if (!onServerUrlChange) return;
    serverError = null;
    serverWarning = null;
    const check = validateServerUrl(draftServerUrl);
    if ('error' in check) {
      serverError = check.error;
      return;
    }
    if (runningInAndroid && !check.normalized) {
      serverError = 'Android 客户端需填写服务器地址（例如 http://127.0.0.1:8080 或 https://im.example.com）';
      return;
    }
    serverWarning = check.warning ?? null;
    savingServer = true;
    try {
      const err = await onServerUrlChange(check.normalized);
      if (err) serverError = err;
    } finally {
      savingServer = false;
    }
  }

  function switchMode(next: 'login' | 'register') {
    mode = next;
    errorMsg = null;
  }

  function mapServerError(err: unknown): string {
    if (err instanceof ApiError) {
      switch (err.code) {
        case 'invalid_credentials':
          return '账号或密码不正确，请核对后重试。';
        case 'handle_taken':
          return '该账号 ID 已被注册，请换一个试试。';
        case 'rate_limited':
        case 'too_many_requests':
          return '操作过于频繁，请稍后再试。';
        default:
          return err.message;
      }
    }
    if (err instanceof Error) {
      return `连接服务器失败：${err.message}`;
    }
    return '请求失败，请稍后重试。';
  }

  async function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    errorMsg = null;

    const cleanHandle = normalizeHandle(handle);
    const hErr = validateHandle(cleanHandle);
    if (hErr) {
      errorMsg = hErr;
      return;
    }

    if (mode === 'register') {
      const nErr = validateDisplayName(displayName);
      if (nErr) {
        errorMsg = nErr;
        return;
      }
      const pErr = validatePassword(password);
      if (pErr) {
        errorMsg = pErr;
        return;
      }
    } else if (!password) {
      errorMsg = '请输入登录密码';
      return;
    }

    if (runningInAndroid && !serverUrl) {
      errorMsg = '请先设置并保存自托管服务器地址。';
      return;
    }

    submitting = true;
    try {
      const clientPlatform = detectClientPlatform();
      const resolvedDeviceName = deviceName.trim() || detectDeviceName();
      const resp =
        mode === 'register'
          ? await api.register({
              handle: cleanHandle,
              display_name: displayName.trim(),
              password,
              device_name: resolvedDeviceName,
              platform: clientPlatform,
            })
          : await api.login({
              handle: cleanHandle,
              password,
              device_name: resolvedDeviceName,
              platform: clientPlatform,
            });

      await onAuthenticated(authRespToSession(resp));
    } catch (err) {
      errorMsg = mapServerError(err);
    } finally {
      submitting = false;
    }
  }
</script>

<div class="auth-page">
  <div class="top-corner">
    <ThemeToggle value={themePref} onchange={onThemeChange} compact />
  </div>

  <main class="auth-shell">
    <header class="brand-header">
      <BrandMark size={46} />
      <div class="brand-copy">
        <h1>人和通讯</h1>
        <p>轻快、克制、可靠的私有即时通讯</p>
      </div>
    </header>

    <section class="auth-card" aria-label={mode === 'login' ? '账号登录' : '注册账号'}>
      <div class="mode-tabs" role="tablist" aria-label="登录或注册">
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'login'}
          class={['mode-tab', mode === 'login' && 'active']}
          onclick={() => switchMode('login')}
        >
          登录
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'register'}
          class={['mode-tab', mode === 'register' && 'active']}
          onclick={() => switchMode('register')}
        >
          注册新账号
        </button>
      </div>

      {#if notice}
        <div class="banner banner-info" role="status">
          <Icon name="shield" size={16} />
          <span>{notice}</span>
        </div>
      {/if}

      {#if errorMsg}
        <div class="banner banner-error" role="alert">
          <Icon name="alert" size={16} />
          <span>{errorMsg}</span>
        </div>
      {/if}

      <form class="form" onsubmit={handleSubmit} novalidate>
        <label class="field">
          <span class="field-label">账号 ID</span>
          <input
            type="text"
            name="handle"
            autocomplete="username"
            autocapitalize="none"
            spellcheck="false"
            placeholder="例如：lin_wei"
            bind:value={handle}
            disabled={submitting}
            required
          />
          {#if mode === 'register'}
            <span class="field-hint">3–32 位小写字母、数字、下划线或点号</span>
          {/if}
        </label>

        {#if mode === 'register'}
          <label class="field">
            <span class="field-label">昵称</span>
            <input
              type="text"
              name="display_name"
              autocomplete="name"
              placeholder="对方看到的显示名称"
              bind:value={displayName}
              disabled={submitting}
              required
            />
          </label>
        {/if}

        <label class="field">
          <span class="field-label">密码</span>
          <input
            type="password"
            name="password"
            autocomplete={mode === 'login' ? 'current-password' : 'new-password'}
            placeholder={mode === 'register' ? '至少 8 位字符' : '输入密码'}
            bind:value={password}
            disabled={submitting}
            required
          />
        </label>

        <label class="field">
          <span class="field-label">设备名称</span>
          <input
            type="text"
            name="device_name"
            placeholder="用于多端会话管理"
            bind:value={deviceName}
            disabled={submitting}
          />
        </label>

        <button type="submit" class="submit-btn" disabled={submitting}>
          {#if submitting}
            <span class="spinner" aria-hidden="true"></span>
            <span>{mode === 'login' ? '正在登录…' : '正在创建账号…'}</span>
          {:else}
            <span>{mode === 'login' ? '登录' : '创建账号并进入'}</span>
          {/if}
        </button>
      </form>

      {#if onServerUrlChange}
        <div class="server-box">
          {#if !runningInAndroid}
            <button
              type="button"
              class="server-toggle"
              onclick={() => (showServerEditor = !showServerEditor)}
            >
              {showServerEditor ? '收起服务器配置' : '连接自定义服务器'}
              {#if serverUrl}
                <span class="server-badge">{serverUrl}</span>
              {/if}
            </button>
          {/if}

          {#if showServerEditor}
            <div class="server-editor">
              <label class="field">
                <span class="field-label">服务器地址</span>
                <div class="server-row">
                  <input
                    type="url"
                    name="server_url"
                    autocapitalize="none"
                    spellcheck="false"
                    placeholder={`如 https://im.example.com 或 ${DEFAULT_ANDROID_SERVER_HINT}`}
                    bind:value={draftServerUrl}
                    disabled={savingServer}
                  />
                  <button
                    type="button"
                    class="server-save-btn"
                    onclick={applyServerUrl}
                    disabled={savingServer}
                  >
                    {savingServer ? '应用…' : '应用'}
                  </button>
                </div>
              </label>
              {#if serverError}
                <p class="server-note error">{serverError}</p>
              {:else if serverWarning}
                <p class="server-note warn">{serverWarning}</p>
              {:else if runningInAndroid}
                <p class="server-note">
                  生产环境请使用 HTTPS；本机 USB 调试可执行 adb reverse tcp:8080 tcp:8080 后填写 {DEFAULT_ANDROID_SERVER_HINT}。
                </p>
              {/if}
            </div>
          {/if}
        </div>
      {/if}
    </section>

    <footer class="auth-footer">
      <Icon name="shield" size={14} />
      <span>v1 采用 TLS 传输加密（非端到端加密）· 单机轻量化架构</span>
    </footer>
  </main>
</div>

<style>
  .auth-page {
    position: relative;
    min-height: 100%;
    height: 100%;
    overflow-y: auto;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 28px 16px;
    background:
      radial-gradient(circle at 18% 12%, var(--im-accent-soft) 0%, transparent 42%),
      radial-gradient(circle at 86% 84%, rgba(56, 118, 138, 0.08) 0%, transparent 40%),
      var(--im-bg-canvas);
  }

  .top-corner {
    position: fixed;
    top: max(14px, env(safe-area-inset-top));
    right: 16px;
    z-index: 10;
  }

  .auth-shell {
    width: 100%;
    max-width: 404px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    animation: rise var(--im-dur-panel) var(--im-ease-out);
  }

  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(8px);
    }
    to {
      opacity: 1;
      transform: translateY(0);
    }
  }

  .brand-header {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 0 2px;
  }

  .brand-copy h1 {
    margin: 0;
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--im-text-primary);
  }

  .brand-copy p {
    margin: 2px 0 0;
    font-size: 13px;
    color: var(--im-text-secondary);
  }

  .auth-card {
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    border-radius: 18px;
    padding: 20px;
    box-shadow: var(--im-shadow-card);
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .mode-tabs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 4px;
    padding: 4px;
    background: var(--im-bg-canvas);
    border-radius: 12px;
    border: var(--im-hairline) solid var(--im-border-hairline);
  }

  .mode-tab {
    height: 36px;
    border-radius: 9px;
    font-size: 13.5px;
    font-weight: 600;
    color: var(--im-text-secondary);
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      color var(--im-dur-fast) var(--im-ease-out);
  }

  .mode-tab:hover {
    color: var(--im-text-primary);
  }

  .mode-tab.active {
    background: var(--im-bg-surface);
    color: var(--im-accent-text);
    box-shadow: 0 1px 2px rgba(15, 23, 42, 0.08);
  }

  .banner {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-radius: 10px;
    font-size: 13px;
    line-height: 1.4;
  }

  .banner-error {
    background: var(--im-danger-soft);
    color: var(--im-danger);
  }

  .banner-info {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .field-label {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--im-text-secondary);
  }

  .field input {
    height: 44px;
    padding: 0 13px;
    border-radius: var(--im-radius-input);
    background: var(--im-bg-input);
    border: 1px solid var(--im-border-input);
    color: var(--im-text-primary);
    font-size: 14px;
    transition: border-color var(--im-dur-fast) var(--im-ease-out),
      box-shadow var(--im-dur-fast) var(--im-ease-out);
  }

  .field input::placeholder {
    color: var(--im-text-tertiary);
  }

  .field input:focus {
    outline: none;
    border-color: var(--im-accent-fill);
    box-shadow: 0 0 0 3px var(--im-focus-ring);
  }

  .field-hint {
    font-size: 12px;
    color: var(--im-text-tertiary);
  }

  .submit-btn {
    margin-top: 4px;
    height: 44px;
    border-radius: var(--im-radius-input);
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    font-size: 14.5px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out),
      opacity var(--im-dur-fast) var(--im-ease-out);
  }

  .submit-btn:hover:not(:disabled) {
    background: var(--im-accent-fill-hover);
  }

  .submit-btn:active:not(:disabled) {
    transform: scale(0.985);
  }

  .spinner {
    width: 15px;
    height: 15px;
    border-radius: 50%;
    border: 2px solid currentColor;
    border-right-color: transparent;
    animation: spin 0.7s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  .auth-footer {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    font-size: 12px;
    color: var(--im-text-tertiary);
    text-align: center;
  }

  .server-box {
    border-top: var(--im-hairline) solid var(--im-border-hairline);
    padding-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .server-toggle {
    align-self: flex-start;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--im-text-secondary);
  }

  .server-toggle:hover {
    color: var(--im-accent-text);
  }

  .server-badge {
    font-family: var(--im-font-mono);
    font-size: 11px;
    padding: 1px 6px;
    border-radius: 6px;
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
  }

  .server-editor {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .server-row {
    display: flex;
    gap: 8px;
  }

  .server-row input {
    flex: 1;
    min-width: 0;
    height: 38px;
    font-size: 13px;
    font-family: var(--im-font-mono);
  }

  .server-save-btn {
    flex-shrink: 0;
    height: 38px;
    padding: 0 14px;
    border-radius: var(--im-radius-input);
    background: var(--im-bg-canvas);
    border: 1px solid var(--im-border-input);
    color: var(--im-text-primary);
    font-size: 13px;
    font-weight: 600;
  }

  .server-save-btn:hover:not(:disabled) {
    border-color: var(--im-accent-fill);
    color: var(--im-accent-text);
  }

  .server-note {
    margin: 0;
    font-size: 11.5px;
    line-height: 1.45;
    color: var(--im-text-tertiary);
  }

  .server-note.warn {
    color: var(--im-warn);
  }

  .server-note.error {
    color: var(--im-danger);
  }
</style>
