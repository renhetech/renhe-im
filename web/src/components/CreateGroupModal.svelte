<script lang="ts">
  import Avatar from './Avatar.svelte';
  import Icon from './Icon.svelte';
  import type { ImStore } from '../lib/store.svelte.ts';
  import { friendDisplayName } from '../lib/sync.ts';

  interface Props {
    store: ImStore;
    onClose: () => void;
    onCreated: (convId: string) => void;
  }

  let { store, onClose, onCreated }: Props = $props();

  let title = $state('');
  let selected = $state<Record<string, boolean>>({});
  let submitting = $state(false);
  let error = $state<string | null>(null);

  const accepted = $derived(store.friends.accepted);
  const selectedIds = $derived(Object.keys(selected).filter((id) => selected[id]));

  function toggle(id: string) {
    selected = { ...selected, [id]: !selected[id] };
  }

  async function handleSubmit(e: SubmitEvent) {
    e.preventDefault();
    const cleanTitle = title.trim();
    if (!cleanTitle) {
      error = '请输入群聊名称';
      return;
    }
    submitting = true;
    error = null;
    try {
      const conv = await store.createGroupChat(cleanTitle, selectedIds);
      onCreated(conv.id);
    } catch (err) {
      error = store.getErrorMessage(err, '创建群聊失败');
    } finally {
      submitting = false;
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
<div class="modal-backdrop" onclick={onClose}>
  <div class="modal-card" role="dialog" aria-modal="true" aria-label="新建群聊" tabindex="-1" onclick={(e) => e.stopPropagation()}>
    <header class="modal-head">
      <h3>新建群聊</h3>
      <button type="button" class="icon-btn" aria-label="关闭" onclick={onClose}>
        <Icon name="x" size={18} />
      </button>
    </header>

    <form class="modal-body" onsubmit={handleSubmit}>
      <label class="field">
        <span class="field-label">群聊名称</span>
        <input
          type="text"
          bind:value={title}
          placeholder="例如：项目同步群"
          maxlength="64"
          disabled={submitting}
          required
        />
      </label>

      <div class="member-pick">
        <div class="field-label">选择成员（已选 {selectedIds.length} 人）</div>
        {#if accepted.length === 0}
          <div class="empty-friends">暂无好友，可先创建空群稍后邀请。</div>
        {:else}
          <div class="friend-checklist">
            {#each accepted as entry (entry.peer.id)}
              <button
                type="button"
                class={['pick-row', selected[entry.peer.id] && 'checked']}
                onclick={() => toggle(entry.peer.id)}
              >
                <Avatar name={friendDisplayName(entry)} seed={entry.peer.id} size={36} src={store.avatarUrl(entry.peer.avatar_sha256)} />
                <div class="pick-meta">
                  <div class="pick-name">{friendDisplayName(entry)}</div>
                  <div class="pick-handle">@{entry.peer.handle}</div>
                </div>
                <span class={['checkbox', selected[entry.peer.id] && 'on']}>
                  {#if selected[entry.peer.id]}
                    <Icon name="check" size={13} strokeWidth={2.5} />
                  {/if}
                </span>
              </button>
            {/each}
          </div>
        {/if}
      </div>

      {#if error}
        <p class="form-err" role="alert">{error}</p>
      {/if}

      <footer class="modal-foot">
        <button type="button" class="btn-secondary" onclick={onClose} disabled={submitting}>取消</button>
        <button type="submit" class="btn-primary" disabled={submitting}>
          {submitting ? '创建中…' : '创建群聊'}
        </button>
      </footer>
    </form>
  </div>
</div>

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 80;
    background: rgba(10, 14, 20, 0.48);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    animation: fadeIn var(--im-dur-fast) var(--im-ease-out);
  }

  .modal-card {
    width: 100%;
    max-width: 420px;
    max-height: 82vh;
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    border-radius: 16px;
    box-shadow: var(--im-shadow-card);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .modal-head {
    height: 48px;
    padding: 0 14px 0 18px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
  }

  .modal-head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
    color: var(--im-text-primary);
  }

  .icon-btn {
    width: 32px;
    height: 32px;
    border-radius: 9px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-secondary);
  }

  .icon-btn:hover {
    background: var(--im-bg-hover);
    color: var(--im-text-primary);
  }

  .modal-body {
    padding: 14px 16px 16px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    overflow-y: auto;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .field-label {
    font-size: 12px;
    font-weight: 600;
    color: var(--im-text-secondary);
  }

  .field input {
    height: 40px;
    padding: 0 12px;
    border-radius: var(--im-radius-input);
    background: var(--im-bg-input);
    border: var(--im-hairline) solid var(--im-border-input);
    font-size: 14px;
  }

  .field input:focus {
    outline: none;
    border-color: var(--im-accent-fill);
    box-shadow: 0 0 0 3px var(--im-focus-ring);
  }

  .member-pick {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .empty-friends {
    padding: 14px;
    border-radius: 12px;
    background: var(--im-bg-surface-subtle);
    color: var(--im-text-tertiary);
    font-size: 12.5px;
    text-align: center;
  }

  .friend-checklist {
    max-height: 240px;
    overflow-y: auto;
    border: var(--im-hairline) solid var(--im-border-hairline);
    border-radius: 12px;
  }

  .pick-row {
    width: 100%;
    padding: 8px 12px;
    display: flex;
    align-items: center;
    gap: 10px;
    text-align: left;
    border-top: var(--im-hairline) solid var(--im-border-hairline);
    transition: background-color var(--im-dur-fast) var(--im-ease-out);
  }

  .pick-row:first-child {
    border-top: none;
  }

  .pick-row:hover {
    background: var(--im-bg-hover);
  }

  .pick-row.checked {
    background: var(--im-accent-soft);
  }

  .pick-meta {
    flex: 1;
    min-width: 0;
  }

  .pick-name {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pick-handle {
    font-size: 11.5px;
    color: var(--im-text-tertiary);
    font-family: var(--im-font-mono);
  }

  .checkbox {
    width: 20px;
    height: 20px;
    border-radius: 6px;
    border: 1.5px solid var(--im-border-input);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    color: var(--im-accent-on-fill);
  }

  .checkbox.on {
    background: var(--im-accent-fill);
    border-color: var(--im-accent-fill);
  }

  .form-err {
    margin: 0;
    font-size: 12.5px;
    color: var(--im-danger);
  }

  .modal-foot {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding-top: 2px;
  }

  .btn-secondary,
  .btn-primary {
    height: 36px;
    padding: 0 16px;
    border-radius: 10px;
    font-size: 13.5px;
    font-weight: 600;
  }

  .btn-secondary {
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
  }

  .btn-primary {
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
  }

  @keyframes fadeIn {
    from { opacity: 0; }
    to { opacity: 1; }
  }
</style>
