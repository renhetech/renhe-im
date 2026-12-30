<script lang="ts">
  import Icon from './Icon.svelte';
  import MessageBubble from './MessageBubble.svelte';
  import type { ImStore } from '../lib/store.svelte.ts';
  import { estimateMessageHeight, messageStableKey } from '../lib/sync.ts';
  import type { ChatMessageItem, MemberRole } from '../lib/types.ts';

  interface Props {
    convId: string;
    messages: ChatMessageItem[];
    hasMore: boolean;
    loadingMore: boolean;
    myUserId: string;
    myRole: MemberRole;
    isGroup: boolean;
    peerLastReadSeq: number;
    highlightMsgId: string | null;
    store: ImStore;
    onLoadOlder: () => Promise<number>;
    onReply: (msg: ChatMessageItem) => void;
    onRecall: (msg: ChatMessageItem) => void;
    onRetry: (msg: ChatMessageItem) => void;
    onOpenImage: (url: string, name: string) => void;
    onDiagnostics?: (stats: { fps: number; domRows: number; total: number }) => void;
    enableDiagnostics?: boolean;
  }

  let {
    convId,
    messages,
    hasMore,
    loadingMore,
    myUserId,
    myRole,
    isGroup,
    peerLastReadSeq,
    highlightMsgId,
    store,
    onLoadOlder,
    onReply,
    onRecall,
    onRetry,
    onOpenImage,
    onDiagnostics,
    enableDiagnostics = false,
  }: Props = $props();

  const OVERSCAN = 10;
  const STICK_THRESHOLD_PX = 104;

  let containerEl: HTMLDivElement | undefined = $state();
  let viewportHeight = $state(600);
  let scrollTop = $state(0);
  let heightRevision = $state(0);
  let stickToBottom = $state(true);
  let newMsgPillCount = $state(0);
  let activeHighlightId = $state<string | null>(null);

  const measuredHeights = new Map<string, number>();
  let prevConvId: string | null = null;
  let prevFirstKey: string | null = null;
  let prevLastKey: string | null = null;
  let prevLen = 0;
  let loadingOlderGuard = false;

  // Build prefix-sum array: offsets[i] is top Y of message i; offsets[N] is total height.
  const layout = $derived.by(() => {
    void heightRevision;
    const n = messages.length;
    const offsets = new Float64Array(n + 1);
    let y = 0;
    for (let i = 0; i < n; i += 1) {
      const m = messages[i]!;
      offsets[i] = y;
      const key = messageStableKey(m);
      const h = measuredHeights.get(key) ?? estimateMessageHeight(m);
      y += h;
    }
    offsets[n] = y;
    return { offsets, totalHeight: y };
  });

  function findIndexAtOffset(offsets: Float64Array, targetY: number, count: number): number {
    let lo = 0;
    let hi = count;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if ((offsets[mid + 1] ?? 0) <= targetY) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    return Math.min(lo, Math.max(0, count - 1));
  }

  const visibleRange = $derived.by(() => {
    const n = messages.length;
    if (n === 0) return { start: 0, end: 0 };
    const startIdx = findIndexAtOffset(layout.offsets, scrollTop, n);
    const endIdx = findIndexAtOffset(layout.offsets, scrollTop + viewportHeight, n);
    return {
      start: Math.max(0, startIdx - OVERSCAN),
      end: Math.min(n, endIdx + OVERSCAN + 1),
    };
  });

  const visibleItems = $derived.by(() => {
    const slice: Array<{ msg: ChatMessageItem; key: string; top: number; index: number }> = [];
    for (let i = visibleRange.start; i < visibleRange.end; i += 1) {
      const msg = messages[i]!;
      slice.push({
        msg,
        key: messageStableKey(msg),
        top: layout.offsets[i] ?? 0,
        index: i,
      });
    }
    return slice;
  });

  // ResizeObserver for real variable-height measurements with zero layout thrash.
  let resizeObserver: ResizeObserver | null = null;
  let pendingHeightChanges = new Map<string, number>();
  let rafMeasureId = 0;

  function scheduleHeightFlush() {
    if (rafMeasureId) return;
    rafMeasureId = requestAnimationFrame(() => {
      rafMeasureId = 0;
      if (pendingHeightChanges.size === 0) return;

      let anchorDelta = 0;
      const topY = containerEl?.scrollTop ?? 0;
      let changed = false;

      for (const [key, nextH] of pendingHeightChanges.entries()) {
        const prevH = measuredHeights.get(key);
        if (prevH === undefined || Math.abs(prevH - nextH) > 0.5) {
          const idx = messages.findIndex((m) => messageStableKey(m) === key);
          if (idx >= 0) {
            const oldH = prevH ?? estimateMessageHeight(messages[idx]!);
            const itemTop = layout.offsets[idx] ?? 0;
            if (!stickToBottom && itemTop + oldH <= topY + 2) {
              anchorDelta += nextH - oldH;
            }
          }
          measuredHeights.set(key, nextH);
          changed = true;
        }
      }
      pendingHeightChanges.clear();

      if (changed) {
        heightRevision += 1;
        if (containerEl) {
          if (stickToBottom) {
            requestAnimationFrame(() => {
              if (containerEl && stickToBottom) {
                containerEl.scrollTop = containerEl.scrollHeight;
                scrollTop = containerEl.scrollTop;
              }
            });
          } else if (anchorDelta !== 0) {
            containerEl.scrollTop = Math.max(0, containerEl.scrollTop + anchorDelta);
            scrollTop = containerEl.scrollTop;
          }
        }
      }
    });
  }

  function observeRow(node: HTMLElement, key: string) {
    let currentKey = key;
    if (!resizeObserver && typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver((entries) => {
        for (const entry of entries) {
          const el = entry.target as HTMLElement;
          const k = el.dataset.vkey;
          if (!k) continue;
          const h = el.getBoundingClientRect().height;
          if (h > 0) {
            pendingHeightChanges.set(k, h);
          }
        }
        scheduleHeightFlush();
      });
    }
    node.dataset.vkey = currentKey;
    resizeObserver?.observe(node);
    return {
      update(nextKey: string) {
        currentKey = nextKey;
        node.dataset.vkey = nextKey;
      },
      destroy() {
        resizeObserver?.unobserve(node);
      },
    };
  }

  // Track container viewport height.
  $effect(() => {
    const el = containerEl;
    if (!el) return;
    viewportHeight = el.clientHeight || 600;
    const ro = new ResizeObserver(() => {
      viewportHeight = el.clientHeight || 600;
      if (stickToBottom) {
        el.scrollTop = el.scrollHeight;
        scrollTop = el.scrollTop;
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  // Cleanup ResizeObserver on destroy.
  $effect(() => {
    return () => {
      resizeObserver?.disconnect();
      resizeObserver = null;
      if (rafMeasureId) cancelAnimationFrame(rafMeasureId);
    };
  });

  // Handle conversation switch, initial scroll-to-bottom, prepend anchor & new-message pill.
  $effect(() => {
    const n = messages.length;
    const firstKey = n > 0 ? messageStableKey(messages[0]!) : null;
    const lastKey = n > 0 ? messageStableKey(messages[n - 1]!) : null;

    if (convId !== prevConvId) {
      prevConvId = convId;
      measuredHeights.clear();
      pendingHeightChanges.clear();
      newMsgPillCount = 0;
      stickToBottom = !highlightMsgId;
      prevFirstKey = firstKey;
      prevLastKey = lastKey;
      prevLen = n;
      heightRevision += 1;

      if (highlightMsgId) {
        requestAnimationFrame(() => jumpToMessage(highlightMsgId));
      } else {
        requestAnimationFrame(() => scrollToBottom(false));
      }
      return;
    }

    if (n !== prevLen || firstKey !== prevFirstKey || lastKey !== prevLastKey) {
      const prepended = n > prevLen && firstKey !== prevFirstKey && lastKey === prevLastKey;
      const appended = n > prevLen && lastKey !== prevLastKey;

      if (prepended && containerEl) {
        const addedCount = n - prevLen;
        let addedHeight = 0;
        for (let i = 0; i < addedCount; i += 1) {
          const m = messages[i]!;
          addedHeight += measuredHeights.get(messageStableKey(m)) ?? estimateMessageHeight(m);
        }
        requestAnimationFrame(() => {
          if (containerEl) {
            containerEl.scrollTop += addedHeight;
            scrollTop = containerEl.scrollTop;
          }
        });
      } else if (appended) {
        const lastMsg = messages[n - 1]!;
        if (stickToBottom || lastMsg.sender_id === myUserId) {
          requestAnimationFrame(() => scrollToBottom(false));
        } else {
          newMsgPillCount += Math.max(1, n - prevLen);
        }
      }

      prevFirstKey = firstKey;
      prevLastKey = lastKey;
      prevLen = n;
    }
  });

  // React to external highlightMsgId changes (search jump).
  $effect(() => {
    const target = highlightMsgId;
    if (target) {
      requestAnimationFrame(() => jumpToMessage(target));
    }
  });

  // Lightweight FPS diagnostics ticker (only when viewing the 10k diagnostics thread).
  $effect(() => {
    if (!enableDiagnostics || !onDiagnostics) return;
    let frames = 0;
    let lastReport = performance.now();
    let rafId = 0;
    const tick = (now: number) => {
      frames += 1;
      const elapsed = now - lastReport;
      if (elapsed >= 500) {
        const fps = Math.round((frames * 1000) / elapsed);
        onDiagnostics({ fps, domRows: visibleItems.length, total: messages.length });
        frames = 0;
        lastReport = now;
      }
      rafId = requestAnimationFrame(tick);
    };
    rafId = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(rafId);
  });

  function handleScroll() {
    if (!containerEl) return;
    const el = containerEl;
    scrollTop = el.scrollTop;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    stickToBottom = distFromBottom <= STICK_THRESHOLD_PX;
    if (stickToBottom && newMsgPillCount > 0) {
      newMsgPillCount = 0;
    }
    if (el.scrollTop < 220 && hasMore && !loadingMore && !loadingOlderGuard) {
      loadingOlderGuard = true;
      void onLoadOlder().finally(() => {
        loadingOlderGuard = false;
      });
    }
  }

  export function scrollToBottom(smooth = true) {
    if (!containerEl) return;
    stickToBottom = true;
    newMsgPillCount = 0;
    containerEl.scrollTo({
      top: containerEl.scrollHeight,
      behavior: smooth ? 'smooth' : 'instant',
    });
    scrollTop = containerEl.scrollTop;
  }

  export function jumpToMessage(msgId: string) {
    const idx = messages.findIndex((m) => m.id === msgId);
    if (idx < 0 || !containerEl) return;
    stickToBottom = false;
    const top = layout.offsets[idx] ?? 0;
    const h = measuredHeights.get(messageStableKey(messages[idx]!)) ?? estimateMessageHeight(messages[idx]!);
    containerEl.scrollTop = Math.max(0, top - viewportHeight / 2 + h / 2);
    scrollTop = containerEl.scrollTop;
    activeHighlightId = msgId;
    setTimeout(() => {
      if (activeHighlightId === msgId) activeHighlightId = null;
    }, 1800);
  }
</script>

<div class="vlist-root">
  <div
    class="vlist-scroll"
    bind:this={containerEl}
    onscroll={handleScroll}
    role="log"
    aria-label="聊天消息列表"
    data-total-messages={messages.length}
    data-rendered-rows={visibleItems.length}
  >
    {#if loadingMore}
      <div class="history-cap">正在加载更早消息…</div>
    {:else if hasMore && messages.length > 0}
      <div class="history-cap">
        <button type="button" onclick={() => onLoadOlder()}>向上滚动或点击加载更多历史消息</button>
      </div>
    {:else if messages.length === 0}
      <div class="empty-chat">还没有消息，发送第一条问候吧。</div>
    {/if}

    <div class="vlist-spacer" style="height: {layout.totalHeight}px;">
      {#each visibleItems as item (item.key)}
        <div
          class="vlist-row"
          style="transform: translate3d(0, {item.top}px, 0);"
          use:observeRow={item.key}
        >
          <MessageBubble
            msg={item.msg}
            isSelf={item.msg.sender_id === myUserId}
            {isGroup}
            {myUserId}
            {myRole}
            {peerLastReadSeq}
            senderName={store.lookupMemberName(convId, item.msg.sender_id)}
            highlighted={activeHighlightId === item.msg.id}
            {store}
            {onReply}
            {onRecall}
            {onRetry}
            {onOpenImage}
            onJumpQuote={jumpToMessage}
          />
        </div>
      {/each}
    </div>
  </div>

  {#if newMsgPillCount > 0}
    <button
      type="button"
      class="new-msg-pill tabular-nums"
      onclick={() => scrollToBottom(true)}
    >
      <Icon name="chevronDown" size={14} />
      <span>{newMsgPillCount} 条新消息</span>
    </button>
  {:else if !stickToBottom && messages.length > 12}
    <button
      type="button"
      class="jump-bottom-btn"
      aria-label="回到底部"
      onclick={() => scrollToBottom(true)}
    >
      <Icon name="chevronDown" size={18} />
    </button>
  {/if}
</div>

<style>
  .vlist-root {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .vlist-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    -webkit-overflow-scrolling: touch;
    overscroll-behavior: contain;
    padding: 8px 0 12px;
  }

  .history-cap {
    text-align: center;
    padding: 8px 12px 12px;
    font-size: 12px;
    color: var(--im-text-tertiary);
  }

  .history-cap button {
    color: var(--im-accent-text);
    font-size: 12px;
    padding: 4px 10px;
    border-radius: 999px;
  }

  .empty-chat {
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-tertiary);
    font-size: 13.5px;
  }

  .vlist-spacer {
    position: relative;
    width: 100%;
  }

  .vlist-row {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    will-change: transform;
  }

  .vlist-row:has(:global(.action-menu)) {
    z-index: 30;
  }

  .new-msg-pill {
    position: absolute;
    right: 16px;
    bottom: 14px;
    z-index: 10;
    height: 32px;
    padding: 0 12px;
    border-radius: var(--im-radius-pill);
    background: var(--im-accent-fill);
    color: var(--im-accent-on-fill);
    font-size: 12.5px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    box-shadow: var(--im-shadow-card);
    animation: popUp var(--im-dur-fast) var(--im-ease-out);
  }

  .jump-bottom-btn {
    position: absolute;
    right: 58px;
    bottom: 14px;
    z-index: 10;
    width: 34px;
    height: 34px;
    border-radius: 999px;
    background: var(--im-bg-surface);
    color: var(--im-text-secondary);
    border: var(--im-hairline) solid var(--im-border-chrome);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    box-shadow: var(--im-shadow-card);
  }

  @keyframes popUp {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
    to {
      opacity: 1;
      transform: translateY(0);
    }
  }
</style>
