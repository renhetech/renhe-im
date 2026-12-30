<script lang="ts">
  import Icon from './Icon.svelte';
  import { formatDuration, makeMessagePreview } from '../lib/sync.ts';
  import type { ChatMessageItem } from '../lib/types.ts';

  type DrawerMode = 'none' | 'emoji' | 'plus';

  interface Props {
    convId: string;
    draftText: string;
    replyTo: ChatMessageItem | null;
    replySenderName: string;
    uploading: boolean;
    onDraftChange: (text: string) => void;
    onClearReply: () => void;
    onTyping: (isTyping: boolean) => void;
    onSendText: (text: string) => Promise<void>;
    onSendMedia: (params: {
      file: File | Blob;
      filename: string;
      msgType: 'image' | 'file' | 'voice';
      durationMs?: number;
    }) => Promise<void>;
  }

  let {
    convId,
    draftText,
    replyTo,
    replySenderName,
    uploading,
    onDraftChange,
    onClearReply,
    onTyping,
    onSendText,
    onSendMedia,
  }: Props = $props();

  const IME_STORAGE_KEY = 'renhe-im:h_ime';
  const EMOJIS = [
    '😀', '😄', '😁', '😊', '😍', '🥰', '😂', '🤣', '😅', '😉', '😎', '🤔',
    '🫡', '🤝', '👍', '👎', '👏', '🙏', '🔥', '🚀', '✨', '🎉', '💡', '⚡',
    '❤️', '💚', '💙', '💯', '✅', '❌', '⚠️', '📌', '📎', '🖼️', '🎙️', '☕',
  ];

  function loadStoredImeHeight(): number {
    try {
      const raw = Number(localStorage.getItem(IME_STORAGE_KEY));
      if (Number.isFinite(raw) && raw >= 200 && raw <= 480) return Math.round(raw);
    } catch {
      // Ignore storage failures.
    }
    return 300;
  }

  let text = $state('');
  let drawer = $state<DrawerMode>('none');
  let voiceMode = $state(false);
  let recording = $state(false);
  let recordElapsedMs = $state(0);
  let recordError = $state<string | null>(null);
  let imeHeight = $state(loadStoredImeHeight());

  let textareaEl: HTMLTextAreaElement | undefined = $state();
  let imageInputEl: HTMLInputElement | undefined = $state();
  let fileInputEl: HTMLInputElement | undefined = $state();
  let audioInputEl: HTMLInputElement | undefined = $state();

  let mediaRecorder: MediaRecorder | null = null;
  let recordChunks: Blob[] = [];
  let recordStartedAt = 0;
  let recordTimer: ReturnType<typeof setInterval> | null = null;
  let syncedConvId = '';

  const hasText = $derived(text.trim().length > 0);

  // Sync draft when switching conversations.
  $effect(() => {
    if (convId !== syncedConvId) {
      syncedConvId = convId;
      text = draftText;
      drawer = 'none';
      voiceMode = false;
      requestAnimationFrame(resizeTextarea);
    }
  });

  // Track virtual keyboard height via visualViewport for zero-jump panel switching.
  $effect(() => {
    const vv = typeof window !== 'undefined' ? window.visualViewport : null;
    if (!vv) return;
    const onResize = () => {
      const diff = window.innerHeight - vv.height;
      if (diff >= 180 && diff <= 520) {
        const clamped = Math.min(480, Math.max(200, Math.round(diff)));
        imeHeight = clamped;
        try {
          localStorage.setItem(IME_STORAGE_KEY, String(clamped));
        } catch {
          // Ignore storage error.
        }
        if (document.activeElement === textareaEl) {
          drawer = 'none';
        }
      }
    };
    vv.addEventListener('resize', onResize);
    return () => vv.removeEventListener('resize', onResize);
  });

  function resizeTextarea() {
    if (!textareaEl) return;
    textareaEl.style.height = 'auto';
    const next = Math.min(120, Math.max(38, textareaEl.scrollHeight));
    textareaEl.style.height = `${next}px`;
  }

  function handleInput() {
    resizeTextarea();
    onDraftChange(text);
    onTyping(text.length > 0);
  }

  async function submitText() {
    const clean = text.trim();
    if (!clean) return;
    text = '';
    onDraftChange('');
    onTyping(false);
    requestAnimationFrame(resizeTextarea);
    await onSendText(clean);
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void submitText();
    }
  }

  function toggleDrawer(target: DrawerMode) {
    voiceMode = false;
    if (drawer === target) {
      drawer = 'none';
      textareaEl?.focus();
      return;
    }
    textareaEl?.blur();
    drawer = target;
  }

  function toggleVoiceMode() {
    if (recording) void stopRecording(false);
    drawer = 'none';
    voiceMode = !voiceMode;
    recordError = null;
  }

  function insertEmoji(emoji: string) {
    text += emoji;
    onDraftChange(text);
    onTyping(true);
    requestAnimationFrame(resizeTextarea);
  }

  async function handleFileSelected(e: Event, kind: 'image' | 'file' | 'voice') {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    drawer = 'none';
    await onSendMedia({
      file,
      filename: file.name,
      msgType: kind,
    });
  }

  async function startRecording() {
    recordError = null;
    if (typeof navigator === 'undefined' || !navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === 'undefined') {
      recordError = '当前环境不支持实时录音，已可点击右侧选择音频文件发送。';
      return;
    }
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const mimeType = MediaRecorder.isTypeSupported('audio/webm;codecs=opus')
        ? 'audio/webm;codecs=opus'
        : MediaRecorder.isTypeSupported('audio/webm')
          ? 'audio/webm'
          : '';
      mediaRecorder = mimeType ? new MediaRecorder(stream, { mimeType }) : new MediaRecorder(stream);
      recordChunks = [];
      recordStartedAt = Date.now();
      recordElapsedMs = 0;

      mediaRecorder.ondataavailable = (ev) => {
        if (ev.data.size > 0) recordChunks.push(ev.data);
      };
      mediaRecorder.start();
      recording = true;
      recordTimer = setInterval(() => {
        recordElapsedMs = Date.now() - recordStartedAt;
      }, 100);
    } catch {
      recordError = '未获取麦克风权限，可点击「上传音频」发送语音消息。';
    }
  }

  async function stopRecording(send: boolean) {
    if (recordTimer) {
      clearInterval(recordTimer);
      recordTimer = null;
    }
    const rec = mediaRecorder;
    mediaRecorder = null;
    recording = false;
    const durationMs = Math.max(1000, Date.now() - recordStartedAt);

    if (!rec) return;
    const tracks = rec.stream.getTracks();

    await new Promise<void>((resolve) => {
      rec.onstop = () => resolve();
      if (rec.state !== 'inactive') rec.stop();
      else resolve();
    });
    tracks.forEach((t) => t.stop());

    if (!send || recordChunks.length === 0) {
      recordChunks = [];
      return;
    }

    const blob = new Blob(recordChunks, { type: rec.mimeType || 'audio/webm' });
    recordChunks = [];
    voiceMode = false;
    await onSendMedia({
      file: blob,
      filename: `voice-${Date.now()}.webm`,
      msgType: 'voice',
      durationMs,
    });
  }
</script>

<div class="composer">
  <!-- Inline Quote Preview Bar -->
  {#if replyTo}
    <div class="reply-bar">
      <div class="reply-accent"></div>
      <div class="reply-info">
        <span class="reply-author">回复 {replySenderName}</span>
        <span class="reply-preview">
          {makeMessagePreview(replyTo.msg_type, replyTo.content, replyTo.media_meta_json, replyTo.recalled_at !== null)}
        </span>
      </div>
      <button type="button" class="reply-close" aria-label="取消引用" onclick={onClearReply}>
        <Icon name="x" size={16} />
      </button>
    </div>
  {/if}

  {#if uploading}
    <div class="upload-strip">正在上传媒体文件…</div>
  {/if}

  {#if recordError}
    <div class="record-err">{recordError}</div>
  {/if}

  <!-- Symmetrical 4-Slot Input Bar -->
  <div class="input-bar">
    <!-- Slot 1: Voice -->
    <button
      type="button"
      class={['slot-btn', voiceMode && 'active']}
      aria-label={voiceMode ? '切换键盘输入' : '发送语音'}
      onclick={toggleVoiceMode}
    >
      <Icon name="mic" size={20} />
    </button>

    <!-- Slot 2: Elastic Textarea OR Voice Recorder -->
    <div class="slot-center">
      {#if voiceMode}
        <div class="voice-controls">
          {#if recording}
            <button type="button" class="voice-cancel" onclick={() => stopRecording(false)}>取消</button>
            <button type="button" class="voice-send recording tabular-nums" onclick={() => stopRecording(true)}>
              <Icon name="stop" size={14} />
              <span>完成并发送 {formatDuration(recordElapsedMs)}</span>
            </button>
          {:else}
            <button type="button" class="voice-start" onclick={startRecording}>
              <Icon name="mic" size={15} />
              <span>点击开始录音</span>
            </button>
            <button type="button" class="voice-file-btn" onclick={() => audioInputEl?.click()}>
              上传音频
            </button>
          {/if}
        </div>
      {:else}
        <textarea
          bind:this={textareaEl}
          bind:value={text}
          oninput={handleInput}
          onkeydown={handleKeyDown}
          onfocus={() => (drawer = 'none')}
          placeholder="输入消息…（Enter 发送）"
          rows="1"
          aria-label="输入消息"
          data-testid="chat-input"
        ></textarea>
      {/if}
    </div>

    <!-- Slot 3: Emoji -->
    <button
      type="button"
      class={['slot-btn', drawer === 'emoji' && 'active']}
      aria-label="表情面板"
      aria-expanded={drawer === 'emoji'}
      onclick={() => toggleDrawer('emoji')}
    >
      <Icon name="smile" size={20} />
    </button>

    <!-- Slot 4: Morphing + ↔ Send -->
    <div class="slot-morph">
      {#if hasText && !voiceMode}
        <button
          type="button"
          class="send-btn"
          aria-label="发送消息"
          data-testid="send-btn"
          onclick={submitText}
        >
          <Icon name="send" size={17} />
        </button>
      {:else}
        <button
          type="button"
          class={['slot-btn', drawer === 'plus' && 'active']}
          aria-label="更多功能"
          aria-expanded={drawer === 'plus'}
          data-testid="plus-btn"
          onclick={() => toggleDrawer('plus')}
        >
          <Icon name="plus" size={22} />
        </button>
      {/if}
    </div>
  </div>

  <!-- Zero-Jump Drawer Container (matches measured IME height) -->
  {#if drawer !== 'none'}
    <div
      class="drawer"
      style="height: {imeHeight}px;"
      data-testid="composer-drawer"
      data-drawer-mode={drawer}
    >
      {#if drawer === 'emoji'}
        <div class="emoji-grid">
          {#each EMOJIS as em (em)}
            <button type="button" class="emoji-btn" onclick={() => insertEmoji(em)}>{em}</button>
          {/each}
        </div>
      {:else if drawer === 'plus'}
        <div class="plus-grid">
          <button type="button" class="plus-tile" onclick={() => imageInputEl?.click()}>
            <span class="tile-icon">
              <Icon name="image" size={22} />
            </span>
            <span>图片</span>
          </button>
          <button type="button" class="plus-tile" onclick={() => fileInputEl?.click()}>
            <span class="tile-icon">
              <Icon name="paperclip" size={22} />
            </span>
            <span>文件</span>
          </button>
          <button type="button" class="plus-tile" onclick={() => audioInputEl?.click()}>
            <span class="tile-icon">
              <Icon name="mic" size={22} />
            </span>
            <span>语音文件</span>
          </button>
        </div>
      {/if}
    </div>
  {:else}
    <div class="safe-bottom-pad"></div>
  {/if}

  <!-- Hidden file pickers -->
  <input
    bind:this={imageInputEl}
    type="file"
    accept="image/png,image/jpeg,image/webp,image/gif"
    class="sr-only"
    onchange={(e) => handleFileSelected(e, 'image')}
    data-testid="image-file-input"
  />
  <input
    bind:this={fileInputEl}
    type="file"
    class="sr-only"
    onchange={(e) => handleFileSelected(e, 'file')}
    data-testid="attachment-file-input"
  />
  <input
    bind:this={audioInputEl}
    type="file"
    accept="audio/*"
    class="sr-only"
    onchange={(e) => handleFileSelected(e, 'voice')}
    data-testid="audio-file-input"
  />
</div>

<style>
  .composer {
    flex-shrink: 0;
    background: var(--im-bg-chrome);
    border-top: var(--im-hairline) solid var(--im-border-chrome);
    padding-bottom: env(safe-area-inset-bottom);
    display: flex;
    flex-direction: column;
  }

  .reply-bar {
    padding: 7px 12px;
    display: flex;
    align-items: center;
    gap: 8px;
    border-bottom: var(--im-hairline) solid var(--im-border-hairline);
    background: var(--im-bg-surface-subtle);
  }

  .reply-accent {
    width: 3px;
    align-self: stretch;
    border-radius: 2px;
    background: var(--im-accent-fill);
  }

  .reply-info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .reply-author {
    font-size: 11px;
    font-weight: 600;
    color: var(--im-accent-text);
  }

  .reply-preview {
    font-size: 12px;
    color: var(--im-text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .reply-close {
    width: 26px;
    height: 26px;
    border-radius: 8px;
    color: var(--im-text-tertiary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .upload-strip {
    padding: 5px 14px;
    font-size: 12px;
    color: var(--im-accent-text);
    background: var(--im-accent-soft);
  }

  .record-err {
    padding: 5px 14px;
    font-size: 12px;
    color: var(--im-danger);
    background: var(--im-danger-soft);
  }

  .input-bar {
    min-height: var(--im-input-bar-h);
    padding: 7px 10px;
    display: flex;
    align-items: flex-end;
    gap: 6px;
  }

  .slot-btn {
    width: 38px;
    height: 38px;
    border-radius: 10px;
    color: var(--im-text-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .slot-btn:hover {
    background: var(--im-bg-hover);
    color: var(--im-text-primary);
  }

  .slot-btn.active {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .slot-btn:active {
    transform: scale(0.93);
  }

  .slot-center {
    flex: 1;
    min-width: 0;
    display: flex;
  }

  textarea {
    width: 100%;
    height: 38px;
    max-height: 120px;
    padding: 8px 12px;
    border-radius: var(--im-radius-input);
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-input);
    font-size: 14.5px;
    line-height: 1.4;
    resize: none;
    outline: none;
  }

  textarea:focus {
    border-color: var(--im-accent-fill);
    box-shadow: 0 0 0 2px var(--im-focus-ring);
  }

  .voice-controls {
    width: 100%;
    height: 38px;
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .voice-start,
  .voice-send {
    flex: 1;
    height: 38px;
    border-radius: var(--im-radius-input);
    font-size: 13.5px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }

  .voice-start {
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-input);
    color: var(--im-text-primary);
  }

  .voice-send.recording {
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
  }

  .voice-file-btn,
  .voice-cancel {
    height: 38px;
    padding: 0 11px;
    border-radius: var(--im-radius-input);
    font-size: 12.5px;
    font-weight: 600;
    background: var(--im-bg-canvas);
    color: var(--im-text-secondary);
    flex-shrink: 0;
  }

  .slot-morph {
    width: 38px;
    height: 38px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .send-btn {
    width: 38px;
    height: 38px;
    border-radius: 10px;
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    animation: morphIn var(--im-dur-fast) var(--im-ease-out);
  }

  .send-btn:hover {
    background: var(--im-accent-fill-hover);
  }

  .drawer {
    background: var(--im-bg-surface-subtle);
    border-top: var(--im-hairline) solid var(--im-border-hairline);
    padding: 14px;
    overflow-y: auto;
    padding-bottom: calc(14px + env(safe-area-inset-bottom));
    animation: panelIn var(--im-dur-panel) var(--im-ease-out);
  }

  .emoji-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(44px, 1fr));
    gap: 6px;
  }

  .emoji-btn {
    height: 44px;
    border-radius: 10px;
    font-size: 24px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .emoji-btn:hover {
    background: var(--im-bg-hover);
    transform: scale(1.1);
  }

  .plus-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(64px, 88px));
    gap: 16px;
    padding: 4px 2px;
  }

  .plus-tile {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 7px;
    font-size: 12px;
    color: var(--im-text-secondary);
  }

  .tile-icon {
    width: 56px;
    height: 56px;
    border-radius: var(--im-radius-tile);
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    color: var(--im-text-primary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .plus-tile:hover .tile-icon {
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
  }

  .plus-tile:active .tile-icon {
    transform: scale(0.94);
  }

  .safe-bottom-pad {
    height: env(safe-area-inset-bottom);
  }

  @keyframes morphIn {
    from {
      opacity: 0;
      transform: scale(0.75);
    }
    to {
      opacity: 1;
      transform: scale(1);
    }
  }

  @keyframes panelIn {
    from {
      opacity: 0;
      transform: translateY(10px);
    }
    to {
      opacity: 1;
      transform: translateY(0);
    }
  }
</style>
