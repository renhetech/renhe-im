<script lang="ts">
  interface Props {
    name: string;
    seed?: string;
    size?: number;
    src?: string | null;
  }

  let { name, seed = '', size = 48, src = null }: Props = $props();

  let imgFailed = $state(false);
  $effect(() => {
    void src;
    imgFailed = false;
  });

  const PALETTES = [
    ['#0F766E', '#0B5E58'],
    ['#0E7490', '#155E75'],
    ['#3B6F8A', '#2B5368'],
    ['#476C7A', '#355460'],
    ['#256E6A', '#1B524E'],
    ['#4D647D', '#394D63'],
  ];

  const palette = $derived.by(() => {
    const src = seed || name || 'r';
    let hash = 0;
    for (let i = 0; i < src.length; i += 1) {
      hash = (hash * 31 + src.charCodeAt(i)) >>> 0;
    }
    return PALETTES[hash % PALETTES.length]!;
  });

  const initials = $derived.by(() => {
    const trimmed = name.trim();
    if (!trimmed) return '?';
    const chars = Array.from(trimmed);
    const first = chars[0] ?? '?';
    if (/[\u4e00-\u9fff]/.test(first)) {
      return first;
    }
    const wordParts = trimmed.split(/\s+/).filter((p) => /[\p{L}\p{N}]/u.test(p));
    if (wordParts.length >= 2 && wordParts[0] && wordParts[1]) {
      return `${Array.from(wordParts[0])[0] ?? ''}${Array.from(wordParts[1])[0] ?? ''}`.toUpperCase();
    }
    return chars.slice(0, 2).join('').toUpperCase();
  });

  const radius = $derived(Math.max(8, Math.round(size * 0.25)));
  const fontSize = $derived(Math.round(size * 0.38));
</script>

<div
  class="avatar"
  style="width: {size}px; height: {size}px; border-radius: {radius}px; font-size: {fontSize}px; background: linear-gradient(145deg, {palette[0]}, {palette[1]});"
  aria-label={name}
>
  {#if src && !imgFailed}
    <img
      {src}
      alt={name}
      class="avatar-img"
      loading="lazy"
      decoding="async"
      onerror={() => (imgFailed = true)}
    />
  {:else}
    {initials}
  {/if}
</div>

<style>
  .avatar {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--im-text-inverse);
    font-weight: 600;
    letter-spacing: -0.02em;
    flex-shrink: 0;
    user-select: none;
    overflow: hidden;
    aspect-ratio: 1 / 1;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.16);
  }

  .avatar-img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
</style>
