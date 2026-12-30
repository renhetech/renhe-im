<script lang="ts">
  import Avatar from './Avatar.svelte';
  import Icon from './Icon.svelte';
  import type { ImStore } from '../lib/store.svelte.ts';
  import {
    canRecallMessage,
    formatBytes,
    formatDuration,
    formatMessageTime,
    isPureEmojiShort,
    parseMediaMeta,
  } from '../lib/sync.ts';
  import type { ChatMessageItem, MemberRole } from '../lib/types.ts';

  interface Props {
    msg: ChatMessageItem;
    isSelf: boolean;
    isGroup: boolean;
    myUserId: string;
    myRole: MemberRole;
    peerLastReadSeq: number;
    senderName: string;
    highlighted: boolean;
    store: ImStore;
    onReply: (msg: ChatMessageItem) => void;
    onRecall: (msg: ChatMessageItem) => void;
    onRetry: (msg: ChatMessageItem) => void;
    onOpenImage: (url: string, name: string) => void;
    onJumpQuote: (msgId: string) => void;
  }

  let {
    msg,
    isSelf,
    isGroup,
    myUserId,
    myRole,
    peerLastReadSeq,
    senderName,
    highlighted,
    store,
    onReply,
    onRecall,
    onRetry,
    onOpenImage,
    onJumpQuote,
  }: Props = $props();

  let menuOpen = $state(false);
  let menuBelow = $state(false);
  let copied = $state(false);
  let longPressTimer: ReturnType<typeof setTimeout> | null = null;

  let mediaUrl = $state<string | null>(null);
  let mediaError = $state(false);

  // Voice player state
  let audioEl: HTMLAudioElement | undefined = $state();
  let playing = $state(false);
  let currentTime = $state(0);
  let audioDuration = $state(0);

  const meta = $derived(parseMediaMeta(msg.media_meta_json));
  const isRecalled = $derived(msg.recalled_at !== null);
  const pureEmoji = $derived(
    (msg.msg_type === 'text' || msg.msg_type === 'emoji') && !msg.reply_snapshot && isPureEmojiShort(msg.content),
  );
  const showReadState = $derived(
    isSelf && !isGroup && !isRecalled && msg.conv_seq > 0 && msg.msg_type !== 'system',
  );
  const isPeerRead = $derived(msg.conv_seq > 0 && peerLastReadSeq >= msg.conv_seq);
  const allowRecall = $derived(canRecallMessage(msg, myUserId, myRole, Date.now()));

  const imageAspectRatio = $derived.by(() => {
    const w = meta.width ?? 4;
    const h = meta.height ?? 3;
    return `${Math.max(1, w)} / ${Math.max(1, h)}`;
  });

  const imageWidth = $derived.by(() => {
    const w = meta.width ?? 220;
    const h = meta.height ?? 165;
    if (w >= h) return Math.min(240, Math.max(140, w));
    return Math.min(200, Math.max(120, Math.round((240 * w) / Math.max(1, h))));
  });

  const recalledText = $derived.by(() => {
    if (msg.recalled_by === myUserId) return '你撤回了一条消息';
    if (isGroup && msg.recalled_by && msg.recalled_by !== msg.sender_id) return '管理员撤回了一条消息';
    return '对方撤回了一条消息';
  });

  // Lazily sign media URLs for image/voice messages.
  $effect(() => {
    const sha = msg.media_sha256;
    if (!sha || isRecalled || (msg.msg_type !== 'image' && msg.msg_type !== 'voice')) {
      return;
    }
    let cancelled = false;
    mediaError = false;
    store
      .getSignedMediaUrl(sha, meta.file_name)
      .then((url) => {
        if (!cancelled) mediaUrl = url;
      })
      .catch(() => {
        if (!cancelled) mediaError = true;
      });
    return () => {
      cancelled = true;
    };
  });

  async function handleCopy() {
    menuOpen = false;
    if (!msg.content) return;
    try {
      await navigator.clipboard.writeText(msg.content);
      copied = true;
      setTimeout(() => (copied = false), 1400);
    } catch {
      // Clipboard may be unavailable in insecure contexts.
    }
  }

  async function handleDownload() {
    if (!msg.media_sha256) return;
    try {
      const url = await store.getSignedMediaUrl(msg.media_sha256, meta.file_name);
      const a = document.createElement('a');
      a.href = url;
      a.download = meta.file_name || msg.media_sha256.slice(0, 12);
      a.rel = 'noopener noreferrer';
      document.body.appendChild(a);
      a.click();
      a.remove();
    } catch {
      mediaError = true;
    }
  }

  async function toggleVoice() {
    if (!audioEl) return;
    if (!mediaUrl && msg.media_sha256) {
      mediaUrl = await store.getSignedMediaUrl(msg.media_sha256, meta.file_name).catch(() => null);
    }
    if (!audioEl.src && mediaUrl) {
      audioEl.src = mediaUrl;
    }
    if (playing) {
      audioEl.pause();
    } else {
      await audioEl.play().catch(() => {});
    }
  }

  function scrubVoice(e: Event) {
    if (!audioEl || !audioDuration) return;
    const input = e.currentTarget as HTMLInputElement;
    audioEl.currentTime = Number(input.value);
  }

  function decideMenuPlacement(target: EventTarget | null) {
    if (!(target instanceof Element)) return;
    const bubble = target.closest('.bubble') ?? target;
    const scroller = target.closest('.vlist-scroll');
    const bRect = bubble.getBoundingClientRect();
    const sTop = scroller ? scroller.getBoundingClientRect().top : 0;
    menuBelow = bRect.top - sTop < 56;
  }

  function openContext(e: MouseEvent) {
    if (isRecalled || msg.msg_type === 'system') return;
    e.preventDefault();
    e.stopPropagation();
    decideMenuPlacement(e.currentTarget);
    menuOpen = !menuOpen;
  }

  function startLongPress(e: TouchEvent) {
    if (isRecalled || msg.msg_type === 'system') return;
    if (longPressTimer) clearTimeout(longPressTimer);
    decideMenuPlacement(e.currentTarget);
    longPressTimer = setTimeout(() => {
      menuOpen = true;
    }, 460);
  }

  function cancelLongPress() {
    if (longPressTimer) {
      clearTimeout(longPressTimer);
      longPressTimer = null;
    }
  }

  const effectiveDurationSec = $derived(
    audioDuration > 0 ? audioDuration : (meta.duration_ms ?? 1000) / 1000,
  );
  const voiceBarWidth = $derived(
    Math.min(220, Math.max(118, 96 + Math.round(effectiveDurationSec * 5))),
  );
</script>

{#if msg.msg_type === 'system'}
  <div class="system-row" data-msg-id={msg.id}>
    <span class="system-pill">{msg.content}</span>
  </div>
{:else if isRecalled}
  <div class="system-row" data-msg-id={msg.id}>
    <span class="system-pill recalled">{recalledText}</span>
  </div>
{:else}
  <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
  <div
    class={['msg-row', isSelf ? 'self' : 'peer', highlighted && 'highlighted']}
    data-msg-id={msg.id}
    onclick={() => (menuOpen = false)}
  >
    {#if !isSelf}
      <div class="avatar-col">
        <Avatar name={senderName} seed={msg.sender_id} size={34} src={store.lookupMemberAvatar(msg.conv_id, msg.sender_id)} />
      </div>
    {/if}

    <div class="bubble-col">
      {#if isGroup && !isSelf}
        <div class="sender-label">{senderName}</div>
      {/if}

      <div class="bubble-line">
        <!-- Self-side delivery status indicators -->
        {#if isSelf}
          <div class="status-col">
            {#if msg.local_status === 'failed'}
              <button
                type="button"
                class="retry-btn"
                title={msg.local_error || '发送失败，点击重试'}
                onclick={() => onRetry(msg)}
              >
                <Icon name="alert" size={14} />
              </button>
            {:else if msg.local_status === 'pending' || msg.local_status === 'sending'}
              <span class="status-clock" title="等待发送">
                <Icon name="clock" size={12} />
              </span>
            {:else if showReadState}
              <span class={['read-flag', isPeerRead && 'read']}>
                {isPeerRead ? '已读' : '未读'}
              </span>
            {/if}
          </div>
        {/if}

        <div
          class={[
            'bubble',
            isSelf ? 'self' : 'peer',
            pureEmoji && 'emoji-only',
            msg.msg_type === 'image' && 'media-flush',
          ]}
          oncontextmenu={openContext}
          ontouchstart={startLongPress}
          ontouchend={cancelLongPress}
          ontouchmove={cancelLongPress}
        >
          {#if msg.reply_snapshot}
            <button
              type="button"
              class="quote-box"
              onclick={(e) => {
                e.stopPropagation();
                if (msg.reply_to_id) onJumpQuote(msg.reply_to_id);
              }}
            >
              <span class="quote-author">{msg.reply_snapshot.sender_name}</span>
              <span class="quote-text">{msg.reply_snapshot.preview}</span>
            </button>
          {/if}

          {#if msg.msg_type === 'image'}
            <button
              type="button"
              class="img-slot"
              style="width: {imageWidth}px; aspect-ratio: {imageAspectRatio};"
              onclick={(e) => {
                e.stopPropagation();
                if (mediaUrl) onOpenImage(mediaUrl, meta.file_name || 'image');
              }}
            >
              {#if mediaUrl}
                <img src={mediaUrl} alt={meta.file_name || '图片消息'} loading="lazy" decoding="async" />
              {:else if mediaError}
                <span class="media-fallback">图片加载失败</span>
              {:else}
                <span class="media-placeholder"></span>
              {/if}
            </button>
          {:else if msg.msg_type === 'file'}
            <button type="button" class="file-card" onclick={handleDownload}>
              <span class="file-icon">
                <Icon name="file" size={20} />
              </span>
              <div class="file-meta">
                <span class="file-name">{meta.file_name || '附件文件'}</span>
                <span class="file-sub tabular-nums">
                  {formatBytes(meta.size)}{meta.mime ? ` · ${meta.mime}` : ''}
                </span>
              </div>
              <span class="file-dl">
                <Icon name="download" size={16} />
              </span>
            </button>
          {:else if msg.msg_type === 'voice'}
            <div class="voice-card" style="width: {voiceBarWidth}px;">
              <button
                type="button"
                class="voice-play"
                aria-label={playing ? '暂停语音' : '播放语音'}
                onclick={(e) => {
                  e.stopPropagation();
                  void toggleVoice();
                }}
              >
                <Icon name={playing ? 'pause' : 'play'} size={14} />
              </button>
              <input
                type="range"
                class="voice-scrubber"
                min="0"
                max={effectiveDurationSec}
                step="0.05"
                value={currentTime}
                aria-label="语音进度"
                oninput={scrubVoice}
                onclick={(e) => e.stopPropagation()}
              />
              <span class="voice-dur tabular-nums">
                {formatDuration(playing ? currentTime * 1000 : meta.duration_ms ?? audioDuration * 1000)}
              </span>
              <audio
                bind:this={audioEl}
                src={mediaUrl ?? undefined}
                preload="metadata"
                onplay={() => (playing = true)}
                onpause={() => (playing = false)}
                onended={() => {
                  playing = false;
                  currentTime = 0;
                }}
                ontimeupdate={() => {
                  if (audioEl) currentTime = audioEl.currentTime;
                }}
                onloadedmetadata={() => {
                  if (audioEl && Number.isFinite(audioEl.duration)) {
                    audioDuration = audioEl.duration;
                  }
                }}
              ></audio>
            </div>
          {:else}
            <div class="text-body">{msg.content}</div>
          {/if}

          <div class="meta-line tabular-nums">
            {#if copied}<span class="copied-tag">已复制</span>{/if}
            <span>{formatMessageTime(msg.created_at)}</span>
          </div>

          <button
            type="button"
            class="action-trigger"
            aria-label="消息操作"
            onclick={openContext}
          >
            <Icon name="more" size={14} />
          </button>

          {#if menuOpen}
            <div class={['action-menu', isSelf ? 'right' : 'left', menuBelow && 'below']} role="menu" tabindex="-1" onclick={(e) => e.stopPropagation()}>
              <button
                type="button"
                role="menuitem"
                onclick={() => {
                  menuOpen = false;
                  onReply(msg);
                }}
              >
                <Icon name="reply" size={13} />
                <span>引用</span>
              </button>
              {#if msg.content}
                <button type="button" role="menuitem" onclick={handleCopy}>
                  <Icon name="copy" size={13} />
                  <span>复制</span>
                </button>
              {/if}
              {#if allowRecall}
                <button
                  type="button"
                  role="menuitem"
                  class="danger"
                  onclick={() => {
                    menuOpen = false;
                    onRecall(msg);
                  }}
                >
                  <Icon name="undo" size={13} />
                  <span>撤回</span>
                </button>
              {/if}
            </div>
          {/if}
        </div>
      </div>
    </div>

    {#if isSelf}
      <div class="avatar-col">
        <Avatar name={senderName} seed={msg.sender_id} size={34} src={store.lookupMemberAvatar(msg.conv_id, msg.sender_id)} />
      </div>
    {/if}
  </div>
{/if}

<style>
  .system-row {
    display: flex;
    justify-content: center;
    padding: 6px 16px;
  }

  .system-pill {
    font-size: 11.5px;
    color: var(--im-text-tertiary);
    background: var(--im-bg-surface-subtle);
    border: var(--im-hairline) solid var(--im-border-hairline);
    padding: 3px 10px;
    border-radius: var(--im-radius-pill);
    max-width: 86%;
    text-align: center;
  }

  .system-pill.recalled {
    font-style: italic;
  }

  .msg-row {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 5px 14px;
    transition: background-color 260ms var(--im-ease-out);
  }

  .msg-row.self {
    justify-content: flex-end;
  }

  .msg-row.highlighted {
    background: var(--im-accent-soft);
  }

  .avatar-col {
    flex-shrink: 0;
    margin-top: 2px;
  }

  .bubble-col {
    display: flex;
    flex-direction: column;
    max-width: min(74%, 460px);
    min-width: 0;
  }

  .msg-row.self .bubble-col {
    align-items: flex-end;
  }

  .sender-label {
    font-size: 11px;
    color: var(--im-text-tertiary);
    margin: 0 0 3px 4px;
  }

  .bubble-line {
    display: flex;
    align-items: flex-end;
    gap: 6px;
    max-width: 100%;
  }

  .status-col {
    display: flex;
    align-items: center;
    flex-shrink: 0;
    padding-bottom: 4px;
  }

  .retry-btn {
    color: var(--im-danger);
    display: inline-flex;
    padding: 2px;
  }

  .status-clock {
    color: var(--im-text-tertiary);
    display: inline-flex;
  }

  .read-flag {
    font-size: 10px;
    color: var(--im-text-tertiary);
    white-space: nowrap;
  }

  .read-flag.read {
    color: var(--im-accent-text);
  }

  .bubble {
    position: relative;
    padding: 8px 12px 6px;
    border-radius: var(--im-radius-bubble);
    color: var(--im-text-primary);
    border: var(--im-hairline) solid var(--im-border-hairline);
    min-width: 52px;
    max-width: 100%;
    word-break: break-word;
  }

  .bubble.peer {
    background: var(--im-bg-bubble-peer);
    border-top-left-radius: var(--im-radius-bubble-tail);
  }

  .bubble.self {
    background: var(--im-bg-bubble-self);
    border-top-right-radius: var(--im-radius-bubble-tail);
  }

  .bubble.emoji-only {
    background: transparent;
    border-color: transparent;
    padding: 2px 4px;
  }

  .bubble.emoji-only .text-body {
    font-size: 34px;
    line-height: 1.2;
  }

  .bubble.media-flush {
    padding: 6px;
  }

  .bubble:hover .action-trigger {
    opacity: 1;
  }

  .quote-box {
    width: 100%;
    margin-bottom: 6px;
    padding: 5px 8px;
    border-radius: 8px;
    background: rgba(15, 23, 42, 0.05);
    border-left: 2.5px solid var(--im-accent-fill);
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 1px;
    text-align: left;
  }

  :global([data-theme="dark"]) .quote-box {
    background: rgba(226, 232, 240, 0.07);
  }

  .quote-author {
    font-size: 11px;
    font-weight: 600;
    color: var(--im-accent-text);
  }

  .quote-text {
    font-size: 12px;
    color: var(--im-text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }

  .text-body {
    font-size: 14.5px;
    line-height: 1.48;
    white-space: pre-wrap;
  }

  .img-slot {
    display: block;
    border-radius: 10px;
    overflow: hidden;
    background: var(--im-bg-surface-subtle);
    position: relative;
  }

  .img-slot img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  .media-placeholder {
    position: absolute;
    inset: 0;
    background: var(--im-bg-surface-subtle);
  }

  .media-fallback {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 12px;
    color: var(--im-text-tertiary);
  }

  .file-card {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 210px;
    max-width: 260px;
    padding: 4px 2px;
    text-align: left;
  }

  .file-icon {
    width: 38px;
    height: 38px;
    border-radius: 10px;
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .file-meta {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .file-name {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--im-text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .file-sub {
    font-size: 11px;
    color: var(--im-text-tertiary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .file-dl {
    color: var(--im-text-tertiary);
    flex-shrink: 0;
  }

  .voice-card {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 2px 0;
  }

  .voice-play {
    width: 28px;
    height: 28px;
    border-radius: 999px;
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .voice-scrubber {
    flex: 1;
    min-width: 40px;
    accent-color: var(--im-accent-fill);
    height: 4px;
    cursor: pointer;
  }

  .voice-dur {
    font-size: 11.5px;
    color: var(--im-text-secondary);
    flex-shrink: 0;
  }

  .meta-line {
    margin-top: 3px;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    font-size: 10px;
    color: var(--im-text-tertiary);
    line-height: 1;
  }

  .copied-tag {
    color: var(--im-accent-text);
    font-weight: 600;
  }

  .action-trigger {
    position: absolute;
    top: 4px;
    width: 22px;
    height: 22px;
    border-radius: 6px;
    background: var(--im-bg-surface);
    border: var(--im-hairline) solid var(--im-border-hairline);
    color: var(--im-text-tertiary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    opacity: 0;
    transition: opacity var(--im-dur-fast) var(--im-ease-out);
  }

  .bubble.self .action-trigger {
    left: -28px;
  }

  .bubble.peer .action-trigger {
    right: -28px;
  }

  .action-menu {
    position: absolute;
    top: -42px;
    z-index: 40;
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 4px;
    border-radius: 10px;
    background: var(--im-bg-menu-inverse);
    color: var(--im-text-inverse);
    box-shadow: var(--im-shadow-card);
    white-space: nowrap;
  }

  .action-menu.below {
    top: auto;
    bottom: -42px;
  }

  .action-menu.right {
    right: 0;
  }

  .action-menu.left {
    left: 0;
  }

  .action-menu button {
    padding: 5px 8px;
    border-radius: 7px;
    font-size: 12px;
    color: var(--im-text-inverse);
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .action-menu button:hover {
    background: rgba(255, 255, 255, 0.14);
  }

  .action-menu button.danger {
    color: #fca5a5;
  }
</style>
