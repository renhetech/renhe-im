pub mod auth;
pub mod config;
pub mod db;
mod db_im;
pub mod error;
pub mod hub;
pub mod media;
pub mod messaging;
pub mod push;
pub mod rate_limit;
pub mod realtime;
pub mod routes;
pub mod state;
pub mod static_files;
pub mod storage;

use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::Router;
use renhe_core::{now_ms, now_sec, SYNC_RETENTION_DAYS, SYNC_RETENTION_EVENTS};

pub use config::{ConfigError, RateLimitConfig, RunMode, ServerConfig};
pub use routes::build_router;
pub use state::AppState;

use auth::AuthService;
use db::SqliteRepo;
use hub::WsHub;
use push::NoopOrNtfyPush;
use rate_limit::RateLimiter;
use storage::LocalDiskStorage;

pub fn init_app_state(config: ServerConfig) -> Result<AppState> {
    std::fs::create_dir_all(&config.data_dir)?;
    let repo = SqliteRepo::open(&config.db_path())?;
    let storage = LocalDiskStorage::new(config.media_dir())?;
    let push = NoopOrNtfyPush::new(config.ntfy_url.clone());
    let auth = AuthService::new(config.jwt_secret.clone());
    let rate_limiter = RateLimiter::new(config.rate_limits.clone());
    let active_ws = Arc::new(AtomicUsize::new(0));
    let hub = WsHub::new(active_ws.clone());

    Ok(AppState {
        config: Arc::new(config),
        repo: Arc::new(repo),
        storage: Arc::new(storage),
        push: Arc::new(push),
        auth,
        rate_limiter,
        hub,
        started_at: Instant::now(),
        active_ws,
    })
}

pub fn build_app(config: ServerConfig) -> Result<(Router, AppState)> {
    let state = init_app_state(config)?;
    let router = build_router(state.clone());
    Ok((router, state))
}

/// Default interval between background retention sweeps (1 hour).
pub const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(3600);

/// Run one retention maintenance sweep (`sync_events` age/count pruning + expired `ws_tickets`).
pub async fn run_maintenance_once(state: &AppState) -> (usize, usize) {
    let pruned_events = match state
        .repo
        .prune_sync_events(now_ms(), SYNC_RETENTION_DAYS, SYNC_RETENTION_EVENTS)
        .await
    {
        Ok(n) => {
            if n > 0 {
                tracing::info!(pruned_events = n, "pruned expired sync_events");
            }
            n
        }
        Err(err) => {
            tracing::warn!(error = %err, "scheduled sync_events prune failed");
            0
        }
    };

    let purged_tickets = match state.repo.purge_expired_ws_tickets(now_sec() - 60).await {
        Ok(n) => {
            if n > 0 {
                tracing::info!(purged_tickets = n, "purged expired ws_tickets");
            }
            n
        }
        Err(err) => {
            tracing::warn!(error = %err, "scheduled ws_tickets purge failed");
            0
        }
    };

    (pruned_events, purged_tickets)
}

/// Spawn periodic maintenance tasks (`sync_events` retention pruning + `ws_tickets` purge).
pub fn spawn_maintenance_tasks(state: AppState) -> tokio::task::JoinHandle<()> {
    spawn_maintenance_tasks_with_interval(state, MAINTENANCE_INTERVAL)
}

/// Spawn periodic maintenance tasks with a configurable interval (used by tests).
pub fn spawn_maintenance_tasks_with_interval(
    state: AppState,
    interval_duration: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval_duration);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let _ = run_maintenance_once(&state).await;
        }
    })
}
