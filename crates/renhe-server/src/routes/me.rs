use axum::extract::State;
use axum::Json;
use renhe_core::{now_ms, validate_display_name, validate_sha256_hex, AppError, PublicUser};
use serde::Deserialize;

use crate::auth::AuthContext;
use crate::error::{ApiError, ApiResult, AppJson};
use crate::realtime;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct PatchMeReq {
    pub display_name: Option<String>,
    /// Provide `null` to clear avatar, omit to leave unchanged, or pass 64-char lowercase SHA-256 hex.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub avatar_sha256: Option<Option<String>>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

pub async fn get_me(
    State(state): State<AppState>,
    auth: AuthContext,
) -> ApiResult<Json<PublicUser>> {
    let user = state
        .repo
        .get_user_by_id(&auth.user_id)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found("user not found")))?;
    Ok(Json(user.into()))
}

pub async fn patch_me(
    State(state): State<AppState>,
    auth: AuthContext,
    AppJson(req): AppJson<PatchMeReq>,
) -> ApiResult<Json<PublicUser>> {
    let display_name = match req.display_name {
        Some(raw) => Some(validate_display_name(&raw)?),
        None => None,
    };

    let avatar_sha256 = match req.avatar_sha256 {
        Some(Some(raw)) if raw.trim().is_empty() => Some(None),
        Some(Some(raw)) => Some(Some(validate_sha256_hex(&raw)?)),
        Some(None) => Some(None),
        None => None,
    };

    if display_name.is_none() && avatar_sha256.is_none() {
        return Err(ApiError(AppError::validation(
            "at least one field (display_name or avatar_sha256) must be provided",
        )));
    }

    let (updated, fanout) = state
        .repo
        .update_user_profile(&auth.user_id, display_name, avatar_sha256, now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &fanout).await;
    Ok(Json(updated.into()))
}
