use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use renhe_core::{
    now_ms, validate_conv_title, validate_sha256_hex, AppError, ConversationDetail,
    ConversationListPage, ConversationSummary, MemberRole, Message, MessageType,
    DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT,
};
use serde::{Deserialize, Serialize};

use crate::auth::AuthContext;
use crate::error::{ApiError, ApiResult, AppJson};
use crate::messaging::{self, SendMessageCommand};
use crate::realtime;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ListConversationsQuery {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDirectReq {
    pub peer_id: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateGroupReq {
    pub title: String,
    #[serde(default)]
    pub member_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct PatchConversationReq {
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub avatar_sha256: Option<Option<String>>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

#[derive(Debug, Deserialize)]
pub struct PatchPreferencesReq {
    pub muted: Option<bool>,
    pub pinned: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct AddMembersReq {
    pub user_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateMemberRoleReq {
    pub role: MemberRole,
}

#[derive(Debug, Deserialize)]
pub struct ListMessagesQuery {
    pub before_seq: Option<i64>,
    pub after_seq: Option<i64>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SendMessageReq {
    pub client_msg_id: String,
    #[serde(default = "default_msg_type")]
    pub msg_type: MessageType,
    #[serde(default)]
    pub content: String,
    pub media_sha256: Option<String>,
    pub media_meta_json: Option<String>,
    pub reply_to_id: Option<String>,
}

fn default_msg_type() -> MessageType {
    MessageType::Text
}

#[derive(Debug, Deserialize)]
pub struct MarkReadReq {
    pub last_read_seq: i64,
}

#[derive(Debug, Serialize)]
pub struct ConversationResp {
    pub conversation: ConversationSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_message: Option<Message>,
}

#[derive(Debug, Serialize)]
pub struct MemberMutationResp {
    pub ok: bool,
    pub affected_user_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_owner_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_message: Option<Message>,
}

#[derive(Debug, Serialize)]
pub struct MessagesPageResp {
    pub messages: Vec<Message>,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
pub struct SendMessageResp {
    pub message: Message,
    pub duplicate: bool,
    pub user_sync_seq: i64,
}

#[derive(Debug, Serialize)]
pub struct RecallMessageResp {
    pub message: Message,
    pub already_recalled: bool,
}

#[derive(Debug, Serialize)]
pub struct ReadCursorResp {
    pub conv_id: String,
    pub last_read_seq: i64,
    pub advanced: bool,
}

fn parse_conv_cursor(raw: &str) -> Result<(bool, i64, String), ApiError> {
    let mut parts = raw.splitn(3, ':');
    let (Some(p_raw), Some(ts_raw), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(ApiError(AppError::validation("invalid pagination cursor")));
    };
    let pinned = match p_raw {
        "0" => false,
        "1" => true,
        _ => return Err(ApiError(AppError::validation("invalid pagination cursor"))),
    };
    let ts = ts_raw
        .parse::<i64>()
        .map_err(|_| ApiError(AppError::validation("invalid pagination cursor")))?;
    if id.is_empty() {
        return Err(ApiError(AppError::validation("invalid pagination cursor")));
    }
    Ok((pinned, ts, id.to_string()))
}

pub async fn list_conversations(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListConversationsQuery>,
) -> ApiResult<Json<ConversationListPage>> {
    let limit = query
        .limit
        .unwrap_or(DEFAULT_PAGE_LIMIT)
        .clamp(1, MAX_PAGE_LIMIT);
    let cursor = match query.cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_conv_cursor(raw)?),
        None => None,
    };
    let page = state
        .repo
        .list_conversations(&auth.user_id, limit, cursor)
        .await?;
    Ok(Json(page))
}

pub async fn create_direct(
    State(state): State<AppState>,
    auth: AuthContext,
    AppJson(req): AppJson<CreateDirectReq>,
) -> ApiResult<(StatusCode, Json<ConversationResp>)> {
    let peer_id = req.peer_id.trim();
    if peer_id.is_empty() {
        return Err(ApiError(AppError::validation("peer_id is required")));
    }
    let mutation = state
        .repo
        .get_or_create_direct_conversation(&auth.user_id, peer_id, now_ms())
        .await?;
    if mutation.created {
        realtime::fanout_sync_events(&state, &mutation.fanout).await;
    }
    let status = if mutation.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(ConversationResp {
            conversation: mutation.conversation,
            system_message: None,
        }),
    ))
}

pub async fn create_group(
    State(state): State<AppState>,
    auth: AuthContext,
    AppJson(req): AppJson<CreateGroupReq>,
) -> ApiResult<(StatusCode, Json<ConversationResp>)> {
    let title = validate_conv_title(&req.title)?;
    let mutation = state
        .repo
        .create_group_conversation(&auth.user_id, title, req.member_ids, now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok((
        StatusCode::CREATED,
        Json(ConversationResp {
            conversation: mutation.conversation,
            system_message: mutation.system_message,
        }),
    ))
}

pub async fn get_conversation(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
) -> ApiResult<Json<ConversationDetail>> {
    let detail = state
        .repo
        .get_conversation_detail(&auth.user_id, conv_id.trim())
        .await?;
    Ok(Json(detail))
}

pub async fn patch_conversation(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
    AppJson(req): AppJson<PatchConversationReq>,
) -> ApiResult<Json<ConversationResp>> {
    let title = match req.title {
        Some(raw) => Some(validate_conv_title(&raw)?),
        None => None,
    };
    let avatar_sha256 = match req.avatar_sha256 {
        Some(Some(raw)) if raw.trim().is_empty() => Some(None),
        Some(Some(raw)) => Some(Some(validate_sha256_hex(&raw)?)),
        Some(None) => Some(None),
        None => None,
    };

    if title.is_none() && avatar_sha256.is_none() {
        return Err(ApiError(AppError::validation(
            "at least one field (title or avatar_sha256) must be provided",
        )));
    }

    let mutation = state
        .repo
        .update_conversation(&auth.user_id, conv_id.trim(), title, avatar_sha256, now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok(Json(ConversationResp {
        conversation: mutation.conversation,
        system_message: mutation.system_message,
    }))
}

pub async fn patch_preferences(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
    AppJson(req): AppJson<PatchPreferencesReq>,
) -> ApiResult<Json<ConversationResp>> {
    if req.muted.is_none() && req.pinned.is_none() {
        return Err(ApiError(AppError::validation(
            "at least one preference (muted or pinned) must be provided",
        )));
    }
    let mutation = state
        .repo
        .update_conversation_preferences(
            &auth.user_id,
            conv_id.trim(),
            req.muted,
            req.pinned,
            now_ms(),
        )
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok(Json(ConversationResp {
        conversation: mutation.conversation,
        system_message: None,
    }))
}

pub async fn add_members(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
    AppJson(req): AppJson<AddMembersReq>,
) -> ApiResult<Json<MemberMutationResp>> {
    if req.user_ids.is_empty() {
        return Err(ApiError(AppError::validation("user_ids cannot be empty")));
    }
    let mutation = state
        .repo
        .add_group_members(&auth.user_id, conv_id.trim(), req.user_ids, now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok(Json(MemberMutationResp {
        ok: true,
        affected_user_ids: mutation.affected_user_ids,
        new_owner_id: mutation.new_owner_id,
        system_message: mutation.system_message,
    }))
}

pub async fn remove_member(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((conv_id, user_id)): Path<(String, String)>,
) -> ApiResult<Json<MemberMutationResp>> {
    let mutation = state
        .repo
        .remove_group_member(&auth.user_id, conv_id.trim(), user_id.trim(), now_ms())
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok(Json(MemberMutationResp {
        ok: true,
        affected_user_ids: mutation.affected_user_ids,
        new_owner_id: mutation.new_owner_id,
        system_message: mutation.system_message,
    }))
}

pub async fn update_member_role(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((conv_id, user_id)): Path<(String, String)>,
    AppJson(req): AppJson<UpdateMemberRoleReq>,
) -> ApiResult<Json<MemberMutationResp>> {
    let mutation = state
        .repo
        .update_group_member_role(
            &auth.user_id,
            conv_id.trim(),
            user_id.trim(),
            req.role,
            now_ms(),
        )
        .await?;
    realtime::fanout_sync_events(&state, &mutation.fanout).await;
    Ok(Json(MemberMutationResp {
        ok: true,
        affected_user_ids: mutation.affected_user_ids,
        new_owner_id: mutation.new_owner_id,
        system_message: mutation.system_message,
    }))
}

pub async fn list_messages(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
    Query(query): Query<ListMessagesQuery>,
) -> ApiResult<Json<MessagesPageResp>> {
    if query.before_seq.is_some() && query.after_seq.is_some() {
        return Err(ApiError(AppError::validation(
            "cannot specify both before_seq and after_seq",
        )));
    }
    let limit = query
        .limit
        .unwrap_or(DEFAULT_PAGE_LIMIT)
        .clamp(1, MAX_PAGE_LIMIT);
    let (messages, has_more) = state
        .repo
        .list_messages(
            &auth.user_id,
            conv_id.trim(),
            query.before_seq,
            query.after_seq,
            limit,
        )
        .await?;
    Ok(Json(MessagesPageResp { messages, has_more }))
}

pub async fn send_message(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
    AppJson(req): AppJson<SendMessageReq>,
) -> ApiResult<(StatusCode, Json<SendMessageResp>)> {
    let out = messaging::send_message(
        &state,
        SendMessageCommand {
            conv_id,
            sender_id: auth.user_id,
            client_msg_id: req.client_msg_id,
            msg_type: req.msg_type,
            content: req.content,
            media_sha256: req.media_sha256,
            media_meta_json: req.media_meta_json,
            reply_to_id: req.reply_to_id,
        },
    )
    .await?;

    if !out.duplicate {
        realtime::fanout_new_message(&state, &out.message, &out.fanout, None).await;
    }

    let status = if out.duplicate {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        status,
        Json(SendMessageResp {
            message: out.message,
            duplicate: out.duplicate,
            user_sync_seq: out.sender_sync_seq,
        }),
    ))
}

pub async fn recall_message(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((conv_id, msg_id)): Path<(String, String)>,
) -> ApiResult<Json<RecallMessageResp>> {
    let out = messaging::recall_message(&state, &auth.user_id, conv_id.trim(), msg_id.trim()).await?;
    if !out.already_recalled {
        realtime::fanout_recall(&state, &out).await;
    }
    Ok(Json(RecallMessageResp {
        message: out.message,
        already_recalled: out.already_recalled,
    }))
}

pub async fn mark_read(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(conv_id): Path<String>,
    AppJson(req): AppJson<MarkReadReq>,
) -> ApiResult<Json<ReadCursorResp>> {
    let out =
        messaging::mark_conversation_read(&state, &auth.user_id, conv_id.trim(), req.last_read_seq)
            .await?;
    if out.advanced {
        realtime::fanout_read_receipt(&state, &out).await;
    }
    Ok(Json(ReadCursorResp {
        conv_id: out.conv_id,
        last_read_seq: out.last_read_seq,
        advanced: out.advanced,
    }))
}
