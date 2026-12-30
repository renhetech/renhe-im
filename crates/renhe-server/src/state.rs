use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Instant;

use renhe_core::{PushProvider, Repo, StorageBackend};

use crate::auth::AuthService;
use crate::config::ServerConfig;
use crate::hub::WsHub;
use crate::rate_limit::RateLimiter;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub repo: Arc<dyn Repo>,
    pub storage: Arc<dyn StorageBackend>,
    pub push: Arc<dyn PushProvider>,
    pub auth: AuthService,
    pub rate_limiter: RateLimiter,
    pub hub: WsHub,
    pub started_at: Instant,
    pub active_ws: Arc<AtomicUsize>,
}
