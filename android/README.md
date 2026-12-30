# renhe-im Android Shell (`android/`)

A minimal, zero-external-dependency Android WebView shell (`app.renheim.client`, display name **人和通讯**) that packages the exact `web/dist` bundle verbatim with **zero UI duplication**.

## Design & Security Choices

- **Local HTTPS App Origin**: Bundled `web/dist` files are served strictly from `assets/web/` via `WebViewClient.shouldInterceptRequest` on `https://renhe.local/`, keeping `IndexedDB`, `crypto.randomUUID()`, and `MediaRecorder` in a secure context with path-traversal rejection and `X-Content-Type-Options: nosniff`.
- **Edge-to-Edge & Zero-Jump IME**: Enables `setDecorFitsSystemWindows(false)` with `android:windowSoftInputMode="adjustResize"`, forwarding `systemBars`, `displayCutout`, and `ime` insets to the root container so `visualViewport` stays aligned with the 4-slot input bar, Emoji picker, and `+` drawer.
- **Permissions**: Requests `RECORD_AUDIO` strictly on demand for `https://renhe.local` voice recording and handles `onShowFileChooser` for image/file/audio attachments (including multi-select and cancel safety).
- **Configurable Self-Hosted Server URL**:
  - Exposed via `window.RenheAndroid` bridge (`getServerUrl`, `setServerUrl`, `openServerSettings`, `getPlatform`, `getDeviceName`, `setTheme`).
  - Defaults to strict HTTPS (`base-config cleartextTrafficPermitted="false"` in `res/xml/network_security_config.xml`). Plaintext HTTP is permitted only for loopback (`127.0.0.1`, `localhost`, `10.0.2.2`) so USB debugging works via `adb reverse` without weakening production TLS posture.
  - `MIXED_CONTENT_ALWAYS_ALLOW` is enabled **only** when the user explicitly configures an `http://` dev server URL; `https://` URLs always enforce `MIXED_CONTENT_NEVER_ALLOW`.
- **No Third-Party Trademarks / No Hardcoded Secrets**: Uses original `renhe-im` branding and icons generated from `web/public/icons/icon-512.png`. Debug signing keystores are generated locally and excluded via `.gitignore`.
- **Non-GMS Honest Disclosure**: Does not bundle FCM/HMS/ColorOS vendor push SDKs. Background catch-up relies on WSS reconnect + `POST /api/sync/diff` (with optional server-side `ntfy`/UnifiedPush wake-up configured in `renhe-im-server`).

## Reproducible Build

### Option A: Fast Offline SDK Build (Recommended locally)

Requires JDK 17+ (`JAVA_HOME`) and Android SDK (`platforms/android-35`, `build-tools/35.0.0`):

```bash
npm --prefix web run build
./android/build-apk.sh
```

Output: `android/dist/renhe-im-debug.apk` (aligned and v1/v2/v3 signed).

### Option B: Standard Gradle / Android Studio

```bash
cp android/local.properties.example android/local.properties
# Edit sdk.dir in android/local.properties
./android/sync-web.sh
# Open android/ in Android Studio or run `gradle :app:assembleDebug`
```

## RMX3708 (`ea53bc0d`) Smoke Verification

1. Start a local dev server:
   ```bash
   RENHE_MODE=dev RENHE_BIND=127.0.0.1:8080 cargo run -p renhe-im-server
   ```
2. Connect `RMX3708` over USB with USB debugging enabled and run:
   ```bash
   ./android/smoke-rmx3708.sh
   ```
3. Manual smoke checklist on device:
   - Register / sign in (verifies device registers as `android` with `realme RMX3708`)
   - Real-time 1v1 send/receive (paired with browser client)
   - Toggle Airplane mode / background app → send message from peer → reconnect & verify `sync/diff` catch-up
   - Upload/view image, download file attachment, quote reply, recall within 120s
   - Switch light / dark / system themes (verifies status bar & nav bar contrast)
   - Open keyboard ↔ Emoji drawer ↔ `+` drawer repeatedly (verifies zero-jump alignment & safe-area inset spacing)
   - Record/play a voice message (verifies runtime `RECORD_AUDIO` prompt)

## Production Release Notes

For public distribution, sign with your own release keystore outside the repo, keep `cleartextTrafficPermitted="false"`, disable `--debug-mode` (so `WebView.setWebContentsDebuggingEnabled` stays `false`), and always point clients to an HTTPS (`TLS 1.3`) reverse-proxied `renhe-im-server`.
