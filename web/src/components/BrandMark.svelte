<script lang="ts">
  interface Props {
    size?: number;
  }
  let { size = 36 }: Props = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 40 40"
  fill="none"
  xmlns="http://www.w3.org/2000/svg"
  aria-hidden="true"
  class="brand-mark"
>
  <rect width="40" height="40" rx="11" fill="var(--im-accent-fill)" />
  <path
    d="M11.5 16.5C11.5 13.7386 13.7386 11.5 16.5 11.5H23.5C26.2614 11.5 28.5 13.7386 28.5 16.5V21C28.5 23.7614 26.2614 26 23.5 26H18.2L13.5 29.5V25.55C12.26 24.64 11.5 23.17 11.5 21.5V16.5Z"
    fill="var(--im-accent-on-fill)"
    fill-opacity="0.94"
  />
  <circle cx="17" cy="18.75" r="1.65" fill="var(--im-accent-fill)" />
  <circle cx="20" cy="18.75" r="1.65" fill="var(--im-accent-fill)" opacity="0.65" />
  <circle cx="23" cy="18.75" r="1.65" fill="var(--im-accent-fill)" opacity="0.4" />
</svg>

<style>
  .brand-mark {
    display: block;
    flex-shrink: 0;
  }
</style>
