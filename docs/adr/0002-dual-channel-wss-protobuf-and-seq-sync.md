# Dual-Channel WSS Binary Framing and Dual-Sequence Sync

Status: accepted

We separate short-lived HTTPS REST calls (auth, contacts, sliding-window conversation list, history, diff catch-up, media upload/download) from a persistent WSS binary channel using `[1B version][1B cmd_id][4B req_id BE][protobuf payload]` with `max_message_size = 64 KiB`. Reliability relies on dual monotonic sequences (`conv_seq` per conversation and `user_sync_seq` per user mailbox) plus `client_msg_id` idempotency, rather than trusting push delivery or timestamps.

## Considered Options
- **JSON-only WebSocket**: simpler to inspect, but 2–4× larger payloads and heavier allocations; kept only for REST endpoints.
- **Timestamp cursor pagination**: rejected because clock skew and same-millisecond bursts silently drop messages.
- **Build-time `protoc` codegen**: rejected for v1 because `protoc` is unavailable in the local build environment; instead `proto/renhe.proto` serves as the canonical spec alongside zero-`protoc` `prost::Message` structs and a matching lightweight TypeScript codec verified by shared golden binary fixtures.

## Consequences
- Clients perform gap detection on `user_sync_seq` and invoke `POST /api/sync/diff` on any gap (or reset via sliding window if beyond the 30-day / 10,000-event retention window).
- Ephemeral signals (`TYPING`, `PRESENCE`) bypass SQLite writes completely.
- Message recalls write soft-delete tombstones so `conv_seq` remains contiguous; quotes carry a short `reply_snapshot`.
