# Svelte 5 PWA, Mineral-Neutral Tokens, and Android Shell Strategy

Status: accepted

The client is built as a pure `Svelte 5` + `Vite` + `TypeScript` (`npm`) SPA/PWA adopting the redacted spatial skeleton (`48px` topbar, `54px` bottom 3-tab bar, `72px` chat rows, 4-slot zero-jump input bar) upgraded with original teal accents (`#0F766E`/`#2DD4BF`), cool-paper / obsidian-mineral surfaces, and WCAG AA (≥ 4.5:1) contrast, plus a responsive split-pane desktop workbench (`>= 768px`). Android packaging targets `Tauri v2` primarily and falls back to `Capacitor` (or a minimal Android WebView Gradle wrapper) with zero UI rewrite if `cargo-tauri` CLI or plugin gaps block `RMX3708` verification.

## Considered Options
- **React + TanStack Virtual**: larger ecosystem, but higher runtime memory and VDOM overhead under 10k-message high-refresh scrolling.
- **Flutter**: strongest guaranteed 120fps native canvas, but sacrifices Web/PWA code reuse and increases APK size to 15–25 MB.
- **4-tab bottom bar with empty Discover placeholder**: rejected to avoid dead UI violating MVP scope (no Moments/mini-programs/payments); we ship 3 crisp tabs (`消息 / 通讯录 / 我`).

## Consequences
- A custom reverse-anchored virtual list with `ResizeObserver` height caching and `aspect-ratio` media reservations keeps 10,000+ variable-height messages smooth near 60–120fps.
- Local state persists in `IndexedDB` (conversations, messages, `local_sync_seq`, drafts, offline outbox); the Service Worker caches static App Shell assets only.
- Bottom bar height locks cleanly to `54px` plus safe-area inset, and `visualViewport` measures IME height to align emoji and `+` panels with minimal layout jump.
