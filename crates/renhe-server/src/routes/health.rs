use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::Json;
use serde::Serialize;

use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct HealthResp {
    pub status: &'static str,
    pub version: &'static str,
    pub uptime_sec: u64,
    pub active_ws: usize,
    pub cipher_mode: &'static str,
}

pub async fn get_health(State(state): State<AppState>) -> Json<HealthResp> {
    Json(HealthResp {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        uptime_sec: state.started_at.elapsed().as_secs(),
        active_ws: state.active_ws.load(Ordering::Relaxed),
        cipher_mode: "tls_only",
    })
}
