# renhe-im

**renhe-im** is a lightweight, MIT-licensed, self-hosted instant messenger designed for a single Debian VPS. It combines a single-binary Rust + SQLite backend with a high-density, dual-theme Svelte 5 Web/PWA client.

## Highlights

- **Single-binary, zero external services**: `Axum` + `Tokio` + `mimalloc` + bundled `SQLite` (`WAL` single-writer queue + `FTS5`) + local content-addressed media storage. No Redis, PostgreSQL, Kafka, or MongoDB required.
- **Measured low footprint**: **`7.61 MB`** idle RSS and **`0.25–0.28 ms`** P95 E2E send→receive latency on localhost (see [bench/RESULTS.md](./bench/RESULTS.md)).
- **Dual-channel wire protocol**: HTTPS REST (`/api/*`) + binary WebSocket (`/ws`) framed as `[1B version][1B cmd_id][4B req_id BE][protobuf payload]` with a zero-`protoc` schema (`proto/renhe.proto`, `prost::Message`, matching TypeScript codec verified by shared golden vectors).
- **Reliable dual-sequence sync**: Strictly monotonic `conv_seq` and `user_sync_seq`, `client_msg_id` idempotency, offline outbox, gap catch-up (`POST /api/sync/diff`), and sliding-window reset on retention overflow.
- **High-density, WCAG AA dual themes**: Light (cool paper neutral) and Dark (obsidian mineral, never pure `#000`/`#FFF`) with original teal accents (`#0F766E` / `#2DD4BF`), system-follow toggle, zero-jump `visualViewport` input panels, and reverse-anchored virtual scrolling for 10,000+ messages.
- **Security by default**: Argon2id password hashing, short-lived access tokens + per-device revocable refresh tokens (`HMAC-SHA256` hashed), single-use 30-second WS tickets, auth rate limiting, fail-closed secret validation in `prod`, magic-byte media verification, and sandboxed `attachment` delivery for SVG/HTML/arbitrary files.
- **MIT licensed**: Clean permissive dependency tree with zero AGPL/GPL copyleft components (policy enforced via `deny.toml`).

## Architecture & Repository Layout

Three minimal Rust traits isolate future v2 upgrades without over-engineering:

- `Repo` (`SqliteRepo` in v1)
- `StorageBackend` (`LocalDiskStorage` content-addressed `<h0..2>/<h2..4>/<sha256>` in v1)
- `PushProvider` (`NoopOrNtfyPush` optional wakeup adapter in v1)

```text
.
├── proto/                 # Canonical proto/renhe.proto & shared golden binary fixtures
├── crates/
│   ├── renhe-proto/       # prost::Message types & binary frame codec
│   ├── renhe-core/        # Domain types, validation limits, error taxonomy & traits
│   └── renhe-server/      # Axum + Tokio + SQLite WAL/FTS5 + media + static SPA server
├── web/                   # Svelte 5 (Runes) + Vite + TypeScript PWA client
├── bench/                 # Load/latency/RSS benchmark harness (`renhe-bench`) & RESULTS.md
├── docs/                  # PRODUCT.md, DESIGN.md, SECURITY.md & ADRs
├── Dockerfile             # Multi-stage Node 24 + Rust + non-root debian:bookworm-slim
├── docker-compose.yml     # Single-VPS compose stack (localhost bind, read-only rootfs)
├── Caddyfile.example      # TLS 1.3 auto-HTTPS reverse proxy example
├── .env.example           # Fail-closed configuration template (no secrets)
├── deny.toml              # cargo-deny license & source policy
└── LICENSE                # MIT License
```

## Local Development & Verification

### Prerequisites

- Rust `1.82+` (`cargo`) — no `protoc` required
- Node.js `22+` / `24` (`npm`)

### Build & Test Backend + Proto

```bash
cargo test --workspace
cargo build --release --bin renhe-im-server
```

### Check, Test & Build Frontend (`web/`)

```bash
cd web
npm ci
npm run check
npm test
npm run build
```

### Run Combined Single-Port Server Locally

This matches the production container runtime layout (`renhe-im-server` serving `/api/*`, `/ws`, and `web/dist` on a single port):

```bash
RENHE_MODE=dev \
RENHE_BIND=127.0.0.1:8080 \
RENHE_DATA_DIR=./data \
RENHE_STATIC_DIR=./web/dist \
cargo run --release --bin renhe-im-server
```

Open `http://127.0.0.1:8080` in your browser. Verify health with:

```bash
curl -fsS http://127.0.0.1:8080/api/health
```

> **Note**: `RENHE_MODE=dev` generates ephemeral random signing keys on startup (sessions reset on restart). Always use `RENHE_MODE=prod` with persistent 32+ byte secrets for any deployment.

## Benchmark Summary

Full methodology, commands, and verbatim output are recorded in [bench/RESULTS.md](./bench/RESULTS.md) (measured on macOS `aarch64`, Apple M4, release binary `7.9 MB`, `--static-dir web/dist`, `RENHE_MODE=prod`, loopback TCP):

| Metric | Target | 200 WS Run | 500 WS Run |
| --- | --- | --- | --- |
| Idle RSS (after startup + 1s settle) | `<= 50.0 MB` | **`7.61 MB`** | **`7.61 MB`** |
| E2E Send → Recv P95 latency | `< 100.0 ms` | **`0.28 ms`** (`n=500`) | **`0.25 ms`** (`n=1000`) |
| Sustained E2E throughput | — | **`6,400.4 msg/s`** | **`6,423.2 msg/s`** |
| Concurrent WS connections | — | `200 / 200` (`17.2 ms`) | `500 / 500` (`39.6 ms`) |
| `FTS5` search P95 (`limit=30`) | — | `2.33 ms` (`n=50`) | `4.09 ms` (`n=100`) |

Re-run locally:

```bash
cargo build --release --bin renhe-im-server --bin renhe-bench
target/release/renhe-bench --static-dir web/dist
target/release/renhe-bench --static-dir web/dist --connections 500 --latency-messages 1000 --throughput-messages 4000 --fts-queries 100
```

Numbers above reflect unencrypted loopback TCP; behind Caddy TLS 1.3 on a remote VPS, expect additional network RTT and TLS overhead while server-side processing remains sub-millisecond.

## Android Client Notes

The zero-dependency Android WebView shell in `android/` (`MainActivity.java`, `android/build-apk.sh`, `android/smoke-rmx3708.sh`) packages the exact built `web/dist` bundle into a signed APK (`android/dist/renhe-im-debug.apk`) with edge-to-edge safe-area/IME insets, runtime server URL configuration, and strict HTTPS/loopback network security rules. Release builds ignore `server_url` launch Intent extras (`isDebuggable()`-gated).

```bash
JAVA_HOME=/Library/Java/JavaVirtualMachines/temurin-17.jdk/Contents/Home ./android/build-apk.sh
./android/smoke-rmx3708.sh   # requires connected RMX3708 device via adb
```

`web/` also runs directly as an installable mobile PWA over HTTPS.

## Debian VPS Deployment

> **Build note**: `docker` was not installed on the authoring workstation, so container image building and runtime startup are staged to be verified on the target Debian VPS. The combined single-port serving layout (`renhe-im-server --static-dir web/dist`) has been smoke-tested directly.

### Option A: Docker Compose + Caddy (Recommended)

1. Copy `.env.example` to `.env` and populate both required secrets:

   ```bash
   cp .env.example .env
   openssl rand -hex 32   # paste into RENHE_JWT_SECRET
   openssl rand -hex 32   # paste into RENHE_MEDIA_SIGN_KEY
   ```

2. Build and start the container (runs as non-root UID `10001`, read-only rootfs, persistent `/data` volume, bound strictly to `127.0.0.1:8080`):

   ```bash
   docker compose up -d --build
   docker compose ps
   curl -fsS http://127.0.0.1:8080/api/health
   ```

3. Configure TLS 1.3 reverse proxy using [Caddyfile.example](./Caddyfile.example):

   ```bash
   sudo cp Caddyfile.example /etc/caddy/Caddyfile
   # Edit chat.example.com to your real domain
   sudo systemctl reload caddy
   ```

   If you raise `RENHE_MAX_UPLOAD_BYTES`, also raise `request_body { max_size ... }` in your Caddyfile (default `26MB` accommodates `25 MiB` uploads plus `64 KiB` multipart overhead).

### Option B: Bare Release Binary (systemd)

Build `renhe-im-server` and `web/dist` on Debian Bookworm (or copy built artifacts), create a non-root `renhe` user, and run:

```bash
RENHE_MODE=prod \
RENHE_BIND=127.0.0.1:8080 \
RENHE_DATA_DIR=/var/lib/renhe \
RENHE_STATIC_DIR=/srv/renhe/web \
RENHE_JWT_SECRET=<32+-byte-secret> \
RENHE_MEDIA_SIGN_KEY=<32+-byte-secret> \
/usr/local/bin/renhe-im-server
```

## Backup & Restore

Persistent state lives entirely under `/data` (`renhe.db` + `renhe.db-wal` / `renhe.db-shm` + `media/`). Never copy `renhe.db` with plain `cp` while the server is running—use SQLite's online backup API so WAL transactions remain consistent:

```bash
# 1. Inspect the host path of the persistent Docker volume
VOL_PATH=$(docker volume inspect <project>_renhe_data --format '{{ .Mountpoint }}')

# 2. Online-safe SQLite snapshot (run as root or a user with access to VOL_PATH)
sudo sqlite3 "$VOL_PATH/renhe.db" ".backup '/var/backups/renhe-$(date +%F).db'"

# 3. Sync content-addressed media blobs (immutable files, safe to copy live)
sudo rsync -a "$VOL_PATH/media/" /var/backups/renhe-media/
```

To restore onto a fresh host:

1. Stop the server (`docker compose down`).
2. Copy the backed-up database to `<VOL_PATH>/renhe.db` (removing any stale `renhe.db-wal` and `renhe.db-shm` files) and restore `<VOL_PATH>/media/`.
3. Ensure ownership matches the non-root container user: `sudo chown -R 10001:10001 "$VOL_PATH"`.
4. Start the server (`docker compose up -d`) and verify `curl -fsS http://127.0.0.1:8080/api/health`.

## Configuration Reference

| Variable | Default | Description |
| --- | --- | --- |
| `RENHE_MODE` | `prod` | `prod` (fails closed without strong secrets) or `dev` (ephemeral keys). |
| `RENHE_BIND` | `127.0.0.1:8080` | TCP bind address (`docker-compose.yml` overrides to `0.0.0.0:8080` inside the container). |
| `RENHE_DATA_DIR` | `./data` | Directory holding `renhe.db` and `media/` (`docker-compose.yml` sets `/data`). |
| `RENHE_STATIC_DIR` | unset | Optional SPA static dir (also accepts `--static-dir <DIR>`). |
| `RENHE_JWT_SECRET` | **required in prod** | Signing key for access/refresh HMAC tokens (min 32 bytes). |
| `RENHE_MEDIA_SIGN_KEY` | **required in prod** | Signing key for short-lived media URLs (min 32 bytes). |
| `RENHE_MAX_UPLOAD_BYTES` | `26214400` | Max upload size in bytes (25 MiB). |
| `RENHE_RECALL_WINDOW_SEC` | `120` | Sender recall window in seconds (group owner/admin exempt). |
| `RENHE_MEDIA_ACCEL_PREFIX` | unset | Optional Nginx `X-Accel-Redirect` prefix for media offload (not supported by Caddy). |
| `RENHE_NTFY_URL` | unset | Optional `ntfy`-compatible wakeup endpoint (`http://` only; unreachable endpoints degrade to noop). |
| `RENHE_TRUST_PROXY_HEADERS` | `false` | Trust right-most `X-Forwarded-For` / `X-Real-IP` only when running behind a trusted loopback/private reverse proxy (Caddy/Nginx). |
| `RUST_LOG` | `info` | `tracing-subscriber` log level filter. |

## Security & Honest Disclosures

- **Transport encryption only (not E2EE)**: v1 protects data in transit with **TLS 1.3** between client and reverse proxy. Messages are stored server-side to support `FTS5` search and instant multi-device history sync. The `messages.cipher_suite` column (default `0 = TLS_ONLY`) is reserved for optional future E2EE work.
- **Non-GMS Android background delivery**: On mainland China Android devices without GMS, aggressive OS battery management may suspend or terminate background WebSockets. v1 guarantees fast in-app WSS delivery and sub-second `sync/diff` catch-up when returning to the app, plus an optional best-effort `ntfy` HTTP adapter (`RENHE_NTFY_URL`).
- **Safe media delivery**: Only magic-byte-verified raster images and safe audio formats are served `inline`; SVG, HTML, PDFs, and arbitrary attachments are always served with `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff`, and `Content-Security-Policy: sandbox`.
- **Single-use WS tickets**: Browser clients exchange bearer tokens for a 30-second single-use ticket via `POST /api/auth/ws-ticket` before opening `/ws`, keeping long-lived credentials out of proxy URL logs.
- **Out of scope for v1**: Social feed/moments, mini-programs, payments, WebRTC voice/video calling, cross-domain federation, and vendor push SDKs.

## License

MIT License — see [LICENSE](./LICENSE).
