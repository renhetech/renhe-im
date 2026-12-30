# syntax=docker/dockerfile:1

# ---- Stage 1: Build Svelte 5 Web/PWA bundle ----
FROM node:24-bookworm-slim AS web-builder
WORKDIR /src/web

COPY web/package.json web/package-lock.json ./
RUN npm ci

COPY web/ ./
COPY proto/ /src/proto/
RUN npm run build

# ---- Stage 2: Build renhe-im-server release binary ----
FROM rust:1-bookworm AS rust-builder
WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY proto/ ./proto/
COPY crates/ ./crates/
COPY bench/ ./bench/

RUN cargo build --release --locked --bin renhe-im-server \
    && strip target/release/renhe-im-server

# ---- Stage 3: Minimal non-root Debian runtime ----
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 renhe \
    && useradd --system --uid 10001 --gid renhe --home-dir /srv/renhe --shell /usr/sbin/nologin renhe \
    && mkdir -p /data /srv/renhe/web \
    && chown -R renhe:renhe /data /srv/renhe

COPY --from=rust-builder /src/target/release/renhe-im-server /usr/local/bin/renhe-im-server
COPY --from=web-builder --chown=renhe:renhe /src/web/dist /srv/renhe/web

ENV RENHE_MODE=prod \
    RENHE_BIND=0.0.0.0:8080 \
    RENHE_DATA_DIR=/data \
    RENHE_STATIC_DIR=/srv/renhe/web \
    RUST_LOG=info

VOLUME ["/data"]
EXPOSE 8080

WORKDIR /srv/renhe
USER renhe:renhe

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["curl", "-fsS", "http://127.0.0.1:8080/api/health"]

ENTRYPOINT ["/usr/local/bin/renhe-im-server"]
