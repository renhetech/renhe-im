use renhe_core::{
    now_ms, validate_client_msg_id, validate_sha256_hex, validate_text_content, AppError,
    AppResult, MessageType, ReadCursorOutput, RecallMessageOutput, SendMessageInput,
    SendMessageOutput,
};

use crate::state::AppState;

/// Input accepted by the shared transactional messaging service (reused by REST & WSS).
#[derive(Debug, Clone)]
pub struct SendMessageCommand {
    pub conv_id: String,
    pub sender_id: String,
    pub client_msg_id: String,
    pub msg_type: MessageType,
    pub content: String,
    pub media_sha256: Option<String>,
    pub media_meta_json: Option<String>,
    pub reply_to_id: Option<String>,
}

/// Validate and persist a new message atomically inside the single SQLite writer transaction.
/// Returns `fanout` `(user_id, user_sync_seq)` pairs so WSS (ticket 03) can push immediately.
pub async fn send_message(state: &AppState, cmd: SendMessageCommand) -> AppResult<SendMessageOutput> {
    if cmd.conv_id.trim().is_empty() {
        return Err(AppError::validation("conv_id is required"));
    }
    let client_msg_id = validate_client_msg_id(&cmd.client_msg_id)?;

    if cmd.msg_type == MessageType::System {
        return Err(AppError::validation("system messages cannot be sent by clients"));
    }

    validate_text_content(&cmd.content)?;

    let media_sha256 = match cmd.media_sha256 {
        Some(ref s) if !s.trim().is_empty() => Some(validate_sha256_hex(s)?),
        _ => None,
    };

    let media_meta_json = match cmd.media_meta_json {
        Some(ref raw) if !raw.trim().is_empty() => {
            // Validate well-formed JSON metadata.
            serde_json::from_str::<serde_json::Value>(raw)
                .map_err(|_| AppError::validation("media_meta_json must be valid JSON"))?;
            Some(raw.trim().to_string())
        }
        _ => None,
    };

    let content = match cmd.msg_type {
        MessageType::Text | MessageType::Emoji => {
            if cmd.content.trim().is_empty() {
                return Err(AppError::validation("message content cannot be empty"));
            }
            cmd.content
        }
        MessageType::Image | MessageType::File | MessageType::Voice => {
            if media_sha256.is_none() {
                return Err(AppError::validation(
                    "media_sha256 is required for image, file, and voice messages",
                ));
            }
            cmd.content
        }
        MessageType::System => unreachable!(),
    };

    let reply_to_id = cmd
        .reply_to_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    state
        .repo
        .send_message(SendMessageInput {
            conv_id: cmd.conv_id.trim().to_string(),
            sender_id: cmd.sender_id,
            client_msg_id,
            msg_type: cmd.msg_type,
            content,
            media_sha256,
            media_meta_json,
            reply_to_id,
            created_at: now_ms(),
        })
        .await
}

/// Recall a message into a tombstone preserving `conv_seq` and clearing content + FTS5 index.
pub async fn recall_message(
    state: &AppState,
    user_id: &str,
    conv_id: &str,
    msg_id: &str,
) -> AppResult<RecallMessageOutput> {
    state
        .repo
        .recall_message(
            user_id,
            conv_id,
            msg_id,
            state.config.recall_window_sec,
            now_ms(),
        )
        .await
}

/// Advance the caller's read cursor monotonically and fan out `read_receipt` events.
pub async fn mark_conversation_read(
    state: &AppState,
    user_id: &str,
    conv_id: &str,
    last_read_seq: i64,
) -> AppResult<ReadCursorOutput> {
    state
        .repo
        .mark_conversation_read(user_id, conv_id, last_read_seq, now_ms())
        .await
}
