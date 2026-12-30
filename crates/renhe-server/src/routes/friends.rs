use axum::extract::{Path, Query, State};
use axum::Json;
use renhe_core::{
    normalize_handle, now_ms, validate_remark, AppError, FriendEntry, FriendsOverview, PublicUser,
    MAX_USER_SEARCH_LIMIT,
};
use serde::{Deserialize, Serialize};

use crate::auth::AuthContext;
use crate::error::{ApiError, ApiResult, AppJson};
use crate::realtime;
use crate::routes::auth::OkResp;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SearchUsersQuery {
    pub q: String,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct SearchUsersResp {
    pub users: Vec<PublicUser>,
}

#[derive(Debug, Deserialize)]
pub struct FriendRequestBody {
    pub handle: Option<String>,
    pub user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRemarkBody {
    pub remark: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FriendEntryResp {
    pub friend: FriendEntry,
}

pub async fn search_users(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<SearchUsersQuery>,
) -> ApiResult<Json<SearchUsersResp>> {
    let q = query.q.trim();
    if q.is_empty() {
        return Ok(Json(SearchUsersResp { users: Vec::new() }));
    }
    let limit = query
        .limit
        .unwrap_or(MAX_USER_SEARCH_LIMIT)
        .clamp(1, MAX_USER_SEARCH_LIMIT);
    let users = state.repo.search_users(q, &auth.user_id, limit).await?;
    Ok(Json(SearchUsersResp { users }))
}

pub async fn list_friends(
    State(state): State<AppState>,
    auth: AuthContext,
) -> ApiResult<Json<FriendsOverview>> {
    let overview = state.repo.list_friends(&auth.user_id).await?;
    Ok(Json(overview))
}

pub async fn request_friend(
    State(state): State<AppState>,
    auth: AuthContext,
    AppJson(req): AppJson<FriendRequestBody>,
) -> ApiResult<Json<FriendEntryResp>> {
    let peer_id = match (
        req.user_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        req.handle.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(uid), _) => uid.to_string(),
        (None, Some(h)) => {
            let normalized = normalize_handle(h);
            state
                .repo
                .get_user_by_handle(&normalized)
                .await?
                .ok_or_else(|| ApiError(AppError::not_found("target user not found")))?
                .id
        }
        (None, None) => {
            return Err(ApiError(AppError::validation(
                "either handle or user_id is required",
            )));
        }
    };

    let mutation = state
        .repo
        .request_friend(&auth.user_id, &peer_id, now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    let entry = mutation
        .entry
        .ok_or_else(|| ApiError(AppError::internal("missing friendship entry")))?;
    Ok(Json(FriendEntryResp { friend: entry }))
}

pub async fn accept_friend(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(peer_id): Path<String>,
) -> ApiResult<Json<FriendEntryResp>> {
    let mutation = state
        .repo
        .accept_friend(&auth.user_id, peer_id.trim(), now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    let entry = mutation
        .entry
        .ok_or_else(|| ApiError(AppError::internal("missing friendship entry")))?;
    Ok(Json(FriendEntryResp { friend: entry }))
}

pub async fn remove_friend(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(peer_id): Path<String>,
) -> ApiResult<Json<OkResp>> {
    let mutation = state
        .repo
        .remove_friend(&auth.user_id, peer_id.trim(), now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok(Json(OkResp { ok: true }))
}

pub async fn update_remark(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(peer_id): Path<String>,
    AppJson(req): AppJson<UpdateRemarkBody>,
) -> ApiResult<Json<FriendEntryResp>> {
    let remark = validate_remark(req.remark.as_deref())?;
    let (entry, fanout) = state
        .repo
        .update_friend_remark(&auth.user_id, peer_id.trim(), remark, now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &fanout).await;
    Ok(Json(FriendEntryResp { friend: entry }))
}
