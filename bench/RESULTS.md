# Performance Benchmark Results (`renhe-im-server` Release)

- **Date**: `2026-12-30`
- **Commit base**: `d59ac6f` (+ Ticket `07` changes)
- **Harness**: `bench/` (`target/release/renhe-bench`, reuses `renhe-proto`)
- **Server binary**: `target/release/renhe-im-server` (`7.9 MB`, `release` profile, `mimalloc`, bundled SQLite `WAL` + `FTS5`, `--static-dir web/dist`, `RENHE_MODE=prod`)

## Environment

- **OS**: macOS `26.6.2` (`BuildVersion: 25G83`, `darwin` / `aarch64`)
- **CPU**: `Apple M4` (10 cores)
- **Memory**: `16 GB`
- **Toolchain**: `rustc 1.100.1` / `cargo 1.100.1`
- **Open-file limit (`ulimit -n`)**: `1048575`
- **Transport**: Loopback TCP (`127.0.0.1`) HTTP/1.1 + binary WebSocket frames (`[1B ver][1B cmd][4B req_id][protobuf]`)

## Target Checks Summary

| Metric | Target | Measured (200 WS Run) | Measured (500 WS Run) | Status |
| --- | --- | --- | --- | --- |
| Idle RSS (after startup + 1s settle) | `<= 50.0 MB` | **`7.61 MB`** | **`7.61 MB`** | **PASS** |
| E2E Send → Recv P95 latency (localhost) | `< 100.0 ms` | **`0.28 ms`** (`n=500`) | **`0.25 ms`** (`n=1000`) | **PASS** |
| Sustained E2E throughput (persisted + delivered) | — | **`6,400.4 msg/s`** | **`6,423.2 msg/s`** | — |
| Concurrent WS capacity (real `/api/auth/ws-ticket`) | — | `200 / 200` (`17.2 ms`) | `500 / 500` (`39.6 ms`) | — |
| Loaded RSS (active WS + 4 Argon2id registrations) | — | `49.38 MB` | `87.36 MB` | — |
| `FTS5` search P95 (`GET /api/search/messages?q=benchmark&limit=30`) | — | `2.33 ms` (`n=50`) | `4.09 ms` (`n=100`) | — |

## Verbatim Output

### Commands

```bash
SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk cargo build --release --bin renhe-im-server --bin renhe-bench
target/release/renhe-bench --static-dir web/dist
target/release/renhe-bench --static-dir web/dist --connections 500 --latency-messages 1000 --throughput-messages 4000 --fts-queries 100
```

### Run 1 (default: 200 WS, 500 latency probes, 2,000 throughput msgs, 50 FTS5 queries)

```text
=== renhe-im Performance Benchmark ===
OS / Arch        : macos / aarch64
Server URL       : http://127.0.0.1:57813
Idle RSS         : 7.61 MB  [target <= 50.0 MB: PASS]
Concurrency      : 200 / 200 active WS (opened in 17.2 ms)
Loaded RSS       : 49.38 MB
WS PING/PONG RTT : n=200 min=0.66ms p50=1.83ms p95=2.77ms p99=2.95ms max=3.15ms mean=1.94ms
SEND -> ACK      : n=500 min=0.12ms p50=0.17ms p95=0.28ms p99=1.45ms max=2.78ms mean=0.21ms
E2E Send -> Recv : n=500 min=0.12ms p50=0.17ms p95=0.28ms p99=1.45ms max=2.78ms mean=0.21ms  [target P95 < 100.0 ms: PASS]
Throughput (E2E) : 2000 msgs in 312.5 ms => 6400.4 msg/s
Post-Load RSS    : 51.98 MB
FTS5 Search      : n=50 (hits=30) min=1.87ms p50=1.98ms p95=2.33ms p99=2.46ms max=2.46ms mean=2.01ms
```

### Run 2 (500 WS, 1,000 latency probes, 4,000 throughput msgs, 100 FTS5 queries)

```text
=== renhe-im Performance Benchmark ===
OS / Arch        : macos / aarch64
Server URL       : http://127.0.0.1:58295
Idle RSS         : 7.61 MB  [target <= 50.0 MB: PASS]
Concurrency      : 500 / 500 active WS (opened in 39.6 ms)
Loaded RSS       : 87.36 MB
WS PING/PONG RTT : n=500 min=0.18ms p50=5.15ms p95=7.52ms p99=7.75ms max=7.78ms mean=4.82ms
SEND -> ACK      : n=1000 min=0.11ms p50=0.15ms p95=0.26ms p99=1.40ms max=2.10ms mean=0.19ms
E2E Send -> Recv : n=1000 min=0.11ms p50=0.16ms p95=0.25ms p99=1.41ms max=2.11ms mean=0.19ms  [target P95 < 100.0 ms: PASS]
Throughput (E2E) : 4000 msgs in 622.7 ms => 6423.2 msg/s
Post-Load RSS    : 90.23 MB
FTS5 Search      : n=100 (hits=30) min=3.69ms p50=3.83ms p95=4.09ms p99=4.34ms max=4.36ms mean=3.86ms
```

## Notes & Observations

- **Idle RSS (`7.61 MB`)** is ~6.6× below the `50 MB` target.
- **E2E latency P95 (`0.25–0.28 ms`)** is ~350–400× below the `100 ms` localhost/LAN target. Every measured message was fully serialized through SQLite WAL + `FTS5` + `sync_events` and pushed live over WebSocket to the peer before stopping the timer.
- **Per-connection memory growth**: RSS rose from `49.38 MB` (200 WS) to `87.36 MB` (500 WS), i.e., ~`126 KiB` per additional live WebSocket connection on top of initial `argon2id` transient arena & `mimalloc` retention. Future VPS high-concurrency tuning (e.g., 5k–10k idle connections) can shrink `tungstenite`/Axum read/write buffer sizes if needed.
- **Startup bug caught & fixed during benchmark**: `ServerConfig::from_env()` originally used `std::env::vars()`, which panicked on unrelated non-UTF-8 shell environment variables (e.g., `_` when invoking from a Unicode directory path on macOS). Switched to `std::env::vars_os()` filtering strictly for `RENHE_*` keys.
- **VPS note**: Local numbers reflect unencrypted loopback TCP on Apple M4. On a remote Debian VPS behind Caddy TLS 1.3, expect additional network RTT and TLS record overhead, while server-side processing latency remains sub-millisecond.
