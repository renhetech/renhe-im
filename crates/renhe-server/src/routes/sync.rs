use axum::extract::{Query, State};
use axum::Json;
use renhe_core::{
    AppError, SearchMessageHit, SyncDiffResult, DEFAULT_SEARCH_LIMIT, DEFAULT_SYNC_DIFF_LIMIT,
    MAX_SEARCH_LIMIT, MAX_SYNC_DIFF_LIMIT,
};
use serde::{Deserialize, Serialize};

use crate::auth::AuthContext;
use crate::error::{ApiError, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SyncDiffReq {
    pub after_seq: i64,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SearchMessagesQuery {
    pub q: String,
    pub conv_id: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct SearchMessagesResp {
    pub hits: Vec<SearchMessageHit>,
}

pub async fn sync_diff(
    State(state): State<AppState>,
    auth: AuthContext,
    AppJson(req): AppJson<SyncDiffReq>,
) -> ApiResult<Json<SyncDiffResult>> {
    let limit = req.limit.unwrap_or(DEFAULT_SYNC_DIFF_LIMIT);
    if limit == 0 || limit > MAX_SYNC_DIFF_LIMIT {
        return Err(ApiError(AppError::validation(format!(
            "limit must be between 1 and {MAX_SYNC_DIFF_LIMIT}"
        ))));
    }
    let result = state.repo.sync_diff(&auth.user_id, req.after_seq, limit).await?;
    Ok(Json(result))
}

pub async fn search_messages(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<SearchMessagesQuery>,
) -> ApiResult<Json<SearchMessagesResp>> {
    let q = query.q.trim();
    if q.is_empty() {
        return Err(ApiError(AppError::validation("q is required")));
    }
    let conv_id = query
        .conv_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let limit = query
        .limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);

    let hits = state
        .repo
        .search_messages(&auth.user_id, q, conv_id, limit)
        .await?;
    Ok(Json(SearchMessagesResp { hits }))
}
