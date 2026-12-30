use axum::extract::{Path, State};
use axum::Json;
use renhe_core::{now_ms, AppError, PublicDevice};
use serde::Serialize;

use crate::auth::AuthContext;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct DevicesResp {
    pub devices: Vec<PublicDevice>,
}

#[derive(Debug, Serialize)]
pub struct RevokeResp {
    pub ok: bool,
    pub device_id: String,
}

pub async fn list_devices(
    State(state): State<AppState>,
    auth: AuthContext,
) -> ApiResult<Json<DevicesResp>> {
    let devices = state.repo.list_devices_for_user(&auth.user_id).await?;
    let projected = devices
        .into_iter()
        .map(|d| d.to_public(&auth.device_id))
        .collect();
    Ok(Json(DevicesResp { devices: projected }))
}

pub async fn revoke_device(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(device_id): Path<String>,
) -> ApiResult<Json<RevokeResp>> {
    let revoked = state
        .repo
        .revoke_device(&auth.user_id, &device_id, now_ms())
        .await?;
    if !revoked {
        return Err(ApiError(AppError::not_found("device not found")));
    }
    state
        .hub
        .kick_device(&device_id, "device_revoked", "device session was revoked");
    Ok(Json(RevokeResp {
        ok: true,
        device_id,
    }))
}
