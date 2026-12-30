<script lang="ts">
  import Icon from './Icon.svelte';
  import type { ThemePreference } from '../lib/theme.ts';

  interface Props {
    value: ThemePreference;
    onchange: (pref: ThemePreference) => void;
    compact?: boolean;
  }

  let { value, onchange, compact = false }: Props = $props();

  const OPTIONS: Array<{ id: ThemePreference; label: string; icon: 'sun' | 'moon' | 'monitor' }> = [
    { id: 'light', label: '浅色', icon: 'sun' },
    { id: 'dark', label: '深色', icon: 'moon' },
    { id: 'system', label: '跟随系统', icon: 'monitor' },
  ];

  function cycleTheme() {
    const idx = OPTIONS.findIndex((o) => o.id === value);
    const next = OPTIONS[(idx + 1) % OPTIONS.length]!;
    onchange(next.id);
  }

  const currentOpt = $derived(OPTIONS.find((o) => o.id === value) ?? OPTIONS[2]!);
</script>

{#if compact}
  <button
    type="button"
    class="compact-btn"
    title={`主题：${currentOpt.label}（点击切换）`}
    aria-label={`切换主题，当前为${currentOpt.label}`}
    onclick={cycleTheme}
  >
    <Icon name={currentOpt.icon} size={18} />
  </button>
{:else}
  <div class="segmented" role="radiogroup" aria-label="外观主题">
    {#each OPTIONS as opt (opt.id)}
      <button
        type="button"
        role="radio"
        aria-checked={value === opt.id}
        class={['seg-btn', value === opt.id && 'active']}
        onclick={() => onchange(opt.id)}
      >
        <Icon name={opt.icon} size={15} />
        <span>{opt.label}</span>
      </button>
    {/each}
  </div>
{/if}

<style>
  .compact-btn {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-secondary);
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .compact-btn:hover {
    background: var(--im-bg-hover);
    color: var(--im-text-primary);
  }

  .compact-btn:active {
    transform: scale(0.95);
  }

  .segmented {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 4px;
    padding: 4px;
    border-radius: 12px;
    background: var(--im-bg-canvas);
    border: var(--im-hairline) solid var(--im-border-hairline);
  }

  .seg-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 36px;
    padding: 0 10px;
    border-radius: 9px;
    font-size: 13px;
    font-weight: 500;
    color: var(--im-text-secondary);
    transition: background-color var(--im-dur-fast) var(--im-ease-out),
      color var(--im-dur-fast) var(--im-ease-out),
      transform var(--im-dur-fast) var(--im-ease-out);
  }

  .seg-btn:hover {
    color: var(--im-text-primary);
  }

  .seg-btn.active {
    background: var(--im-bg-surface);
    color: var(--im-accent-text);
    box-shadow: 0 1px 2px rgba(15, 23, 42, 0.08);
  }

  .seg-btn:active {
    transform: scale(0.98);
  }
</style>
