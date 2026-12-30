# `renhe-bench` — Performance Benchmark Harness

Reproducible benchmark tool reusing `renhe-proto` directly to measure the real `renhe-im-server` release binary across:

- **Idle RSS** (target `<= 50 MB`)
- **Concurrent WebSocket capacity & RSS under load** + `PING`/`PONG` RTT
- **End-to-end `SEND_MSG` → `SYNC_EVENT` latency** (`P50` / `P95` / `P99`, target `P95 < 100 ms` on localhost/LAN)
- **Sustained E2E throughput** (`msg/s`, fully persisted + delivered to peer)
- **SQLite `FTS5` search latency** (`GET /api/search/messages`)

## Reproduce

```bash
# Build release server and benchmark harness
cargo build --release --bin renhe-im-server --bin renhe-bench

# Run default suite (200 concurrent WS, 500 latency probes, 2000 throughput msgs, 50 FTS5 queries)
./target/release/renhe-bench

# Higher concurrency example
./target/release/renhe-bench --connections 500 --latency-messages 1000 --throughput-messages 4000

# Structured JSON output
./target/release/renhe-bench --json
```

See [RESULTS.md](./RESULTS.md) for the recorded baseline measurements.
