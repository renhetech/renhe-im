use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use renhe_core::{
    new_id, now_ms, now_sec, validate_device_name, validate_display_name, validate_handle,
    validate_password, AppError, Device, NewUserWithDevice, Platform, PublicDevice, PublicUser,
    User, WsTicket, ACCESS_TOKEN_TTL_SEC, REFRESH_TOKEN_TTL_SEC, WS_TICKET_TTL_SEC,
};
use serde::{Deserialize, Serialize};

use crate::auth::{AuthContext, AuthService};
use crate::error::{ApiError, ApiResult, AppJson};
use crate::routes::ClientIp;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct RegisterReq {
    pub handle: String,
    pub display_name: String,
    pub password: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default = "default_platform")]
    pub platform: Platform,
}

#[derive(Debug, Deserialize)]
pub struct LoginReq {
    pub handle: String,
    pub password: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default = "default_platform")]
    pub platform: Platform,
}

#[derive(Debug, Deserialize)]
pub struct RefreshReq {
    pub device_id: String,
    pub refresh_token: String,
}

#[derive(Debug, Serialize)]
pub struct AuthResp {
    pub access_token: String,
    pub expires_in: i64,
    pub refresh_token: String,
    pub user: PublicUser,
    pub device: PublicDevice,
}

#[derive(Debug, Serialize)]
pub struct RefreshResp {
    pub access_token: String,
    pub expires_in: i64,
    pub refresh_token: String,
}

#[derive(Debug, Serialize)]
pub struct WsTicketResp {
    pub ticket: String,
    pub expires_in: i64,
}

#[derive(Debug, Serialize)]
pub struct OkResp {
    pub ok: bool,
}

fn default_platform() -> Platform {
    Platform::Web
}

pub async fn register(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    AppJson(req): AppJson<RegisterReq>,
) -> ApiResult<(StatusCode, Json<AuthResp>)> {
    if !state.rate_limiter.allow_register(&ip) {
        return Err(ApiError(AppError::too_many_requests(
            "too many registration attempts; please retry later",
        )));
    }

    let handle = validate_handle(&req.handle)?;
    let display_name = validate_display_name(&req.display_name)?;
    validate_password(&req.password)?;
    let device_name = validate_device_name(&req.device_name)?;

    if state.repo.get_user_by_handle(&handle).await?.is_some() {
        return Err(ApiError(AppError::conflict(
            "handle_taken",
            "handle is already registered",
        )));
    }

    let password_hash = state.auth.hash_password(req.password).await?;
    let refresh_token = AuthService::generate_opaque_token();
    let refresh_hash = state.auth.hash_refresh_token(&refresh_token)?;

    let user_id = new_id();
    let device_id = new_id();
    let ts_ms = now_ms();
    let ts_sec = now_sec();

    let user = User {
        id: user_id.clone(),
        handle,
        display_name,
        avatar_sha256: None,
        password_hash,
        next_sync_seq: 0,
        created_at: ts_ms,
        updated_at: ts_ms,
    };

    let device = Device {
        id: device_id.clone(),
        user_id: user_id.clone(),
        platform: req.platform,
        device_name,
        refresh_token_hash: refresh_hash,
        last_sync_seq: 0,
        revoked_at: None,
        last_seen_at: ts_ms,
        created_at: ts_ms,
    };

    let (user, device) = state
        .repo
        .create_user_with_device(NewUserWithDevice { user, device })
        .await?;

    let access_token = state.auth.sign_access_token(&user.id, &device.id, ts_sec)?;
    let public_device = device.to_public(&device.id);

    Ok((
        StatusCode::CREATED,
        Json(AuthResp {
            access_token,
            expires_in: ACCESS_TOKEN_TTL_SEC,
            refresh_token,
            user: user.into(),
            device: public_device,
        }),
    ))
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    AppJson(req): AppJson<LoginReq>,
) -> ApiResult<Json<AuthResp>> {
    let handle = renhe_core::normalize_handle(&req.handle);
    if !state.rate_limiter.allow_login(&ip) {
        return Err(ApiError(AppError::too_many_requests(
            "too many login attempts; please retry later",
        )));
    }

    if handle.is_empty() || req.password.is_empty() {
        return Err(ApiError(AppError::validation(
            "handle and password are required",
        )));
    }
    let device_name = validate_device_name(&req.device_name)?;

    let user = state
        .repo
        .get_user_by_handle(&handle)
        .await?
        .ok_or_else(|| {
            ApiError(AppError::unauthorized(
                "invalid_credentials",
                "invalid handle or password",
            ))
        })?;

    let valid = state
        .auth
        .verify_password(req.password, user.password_hash.clone())
        .await?;
    if !valid {
        return Err(ApiError(AppError::unauthorized(
            "invalid_credentials",
            "invalid handle or password",
        )));
    }

    let refresh_token = AuthService::generate_opaque_token();
    let refresh_hash = state.auth.hash_refresh_token(&refresh_token)?;
    let ts_ms = now_ms();
    let ts_sec = now_sec();
    let device_id = new_id();

    let device = Device {
        id: device_id.clone(),
        user_id: user.id.clone(),
        platform: req.platform,
        device_name,
        refresh_token_hash: refresh_hash,
        last_sync_seq: user.next_sync_seq,
        revoked_at: None,
        last_seen_at: ts_ms,
        created_at: ts_ms,
    };
    let device = state.repo.create_device(device).await?;
    let access_token = state.auth.sign_access_token(&user.id, &device.id, ts_sec)?;
    let public_device = device.to_public(&device.id);

    Ok(Json(AuthResp {
        access_token,
        expires_in: ACCESS_TOKEN_TTL_SEC,
        refresh_token,
        user: user.into(),
        device: public_device,
    }))
}

pub async fn refresh(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    AppJson(req): AppJson<RefreshReq>,
) -> ApiResult<Json<RefreshResp>> {
    if !state.rate_limiter.allow_refresh(&ip) {
        return Err(ApiError(AppError::too_many_requests(
            "too many refresh attempts; please retry later",
        )));
    }

    if req.device_id.trim().is_empty() || req.refresh_token.trim().is_empty() {
        return Err(ApiError(AppError::validation(
            "device_id and refresh_token are required",
        )));
    }

    let device = state
        .repo
        .get_device_by_id(&req.device_id)
        .await?
        .ok_or_else(|| {
            ApiError(AppError::unauthorized(
                "invalid_refresh",
                "invalid device or refresh token",
            ))
        })?;

    if device.revoked_at.is_some() {
        return Err(ApiError(AppError::unauthorized(
            "device_revoked",
            "device session has been revoked",
        )));
    }

    let ts_ms = now_ms();
    let refresh_ttl_ms = REFRESH_TOKEN_TTL_SEC.saturating_mul(1000);
    if device.last_seen_at < ts_ms.saturating_sub(refresh_ttl_ms) {
        return Err(ApiError(AppError::unauthorized(
            "refresh_expired",
            "refresh token has expired; please sign in again",
        )));
    }

    let ok = state
        .auth
        .verify_refresh_token(&req.refresh_token, &device.refresh_token_hash)?;
    if !ok {
        return Err(ApiError(AppError::unauthorized(
            "invalid_refresh",
            "invalid device or refresh token",
        )));
    }

    let new_refresh = AuthService::generate_opaque_token();
    let new_hash = state.auth.hash_refresh_token(&new_refresh)?;
    let ts_sec = now_sec();

    state
        .repo
        .rotate_device_refresh(&device.id, &new_hash, ts_ms)
        .await?;
    let access_token = state
        .auth
        .sign_access_token(&device.user_id, &device.id, ts_sec)?;

    Ok(Json(RefreshResp {
        access_token,
        expires_in: ACCESS_TOKEN_TTL_SEC,
        refresh_token: new_refresh,
    }))
}

pub async fn logout(
    State(state): State<AppState>,
    auth: AuthContext,
) -> ApiResult<Json<OkResp>> {
    state
        .repo
        .revoke_device(&auth.user_id, &auth.device_id, now_ms())
        .await?;
    state
        .hub
        .kick_device(&auth.device_id, "device_revoked", "device logged out");
    Ok(Json(OkResp { ok: true }))
}

pub async fn ws_ticket(
    State(state): State<AppState>,
    auth: AuthContext,
) -> ApiResult<Json<WsTicketResp>> {
    let raw_ticket = AuthService::generate_opaque_token();
    let ticket_hash = AuthService::hash_ws_ticket(&raw_ticket);
    let expires_at = now_sec() + WS_TICKET_TTL_SEC;

    state
        .repo
        .create_ws_ticket(WsTicket {
            ticket_hash,
            user_id: auth.user_id,
            device_id: auth.device_id,
            expires_at,
            used_at: None,
        })
        .await?;

    Ok(Json(WsTicketResp {
        ticket: raw_ticket,
        expires_in: WS_TICKET_TTL_SEC,
    }))
}
