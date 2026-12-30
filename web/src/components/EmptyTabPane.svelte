<script lang="ts">
  import Icon, { type IconName } from './Icon.svelte';

  interface Props {
    icon: IconName;
    title: string;
    description: string;
    compact?: boolean;
  }

  let { icon, title, description, compact = false }: Props = $props();
</script>

<div class={['empty-state', compact && 'compact']}>
  <div class="empty-icon">
    <Icon name={icon} size={compact ? 22 : 26} strokeWidth={1.6} />
  </div>
  <h3>{title}</h3>
  <p>{description}</p>
</div>

<style>
  .empty-state {
    height: 100%;
    padding: 36px 24px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: 8px;
  }

  .empty-state.compact {
    padding: 28px 20px;
  }

  .empty-icon {
    width: 52px;
    height: 52px;
    border-radius: 16px;
    background: var(--im-accent-soft);
    color: var(--im-accent-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    margin-bottom: 4px;
  }

  .empty-state.compact .empty-icon {
    width: 44px;
    height: 44px;
    border-radius: 14px;
  }

  h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--im-text-primary);
  }

  p {
    margin: 0;
    max-width: 260px;
    font-size: 13px;
    line-height: 1.5;
    color: var(--im-text-secondary);
  }
</style>
