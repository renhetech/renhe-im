# Single-Binary Rust + SQLite WAL Stack

Status: accepted

`renhe-im` v1 uses a single Rust binary (`Axum` + `Tokio` + `mimalloc`) with bundled `SQLite` (`WAL` mode + dedicated single-writer `mpsc` queue + `FTS5`) and local NVMe media storage, wrapped behind three minimal traits (`Repo`, `StorageBackend`, `PushProvider`). This achieves MIT license compatibility, zero external DB/MQ operational overhead, and a ≤ 50 MB idle RSS budget on a single Debian VPS.

## Considered Options
- **Matrix (Synapse/Dendrite) or Tinode / ejabberd**: rejected due to AGPL/GPL copyleft licenses incompatible with MIT, or heavy federated DAG complexity.
- **OpenIM / Zulip / Rocket.Chat**: rejected due to multi-service memory footprint (4–16 GB RAM recommended).
- **Go monolith + SQLite**: viable fast alternative, but sacrifices shared Rust domain/protocol types with the future Tauri v2 client and GC predictability.
- **PostgreSQL 16/17 from day one**: deferred behind the `Repo` trait until concurrent write contention or multi-node scaling actually justifies ~100+ MB baseline DB RAM.

## Consequences
- All SQLite writes must funnel through one bounded async writer task using short transactions to prevent `SQLITE_BUSY` and WAL bloat.
- Database files must live on local disk (never NFS/EFS); periodic backup uses `sqlite3 .backup` or Litestream.
- Dependencies must stay strictly within MIT/Apache-2.0/BSD/ISC/MPL-2.0/Public Domain (enforced by `deny.toml`).
