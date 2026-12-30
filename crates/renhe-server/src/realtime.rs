use renhe_core::{
    make_message_preview, now_ms, Message, PushPayload, ReadCursorOutput, RecallMessageOutput,
    SyncEvent,
};
use renhe_proto::{
    Frame, FramePayload, MessageProto, PresenceFrame, ReadReceiptFrame, RecallNotifyFrame,
    SyncEventPush, TypingFrame,
};

use crate::hub::ConnId;
use crate::state::AppState;

/// Convert a domain `Message` into its wire `MessageProto` representation.
pub fn message_to_proto(m: &Message) -> MessageProto {
    let reply_snapshot_json = m
        .reply_snapshot
        .as_ref()
        .and_then(|s| serde_json::to_string(s).ok())
        .unwrap_or_default();

    MessageProto {
        id: m.id.clone(),
        conv_id: m.conv_id.clone(),
        conv_seq: m.conv_seq.max(0) as u64,
        sender_id: m.sender_id.clone(),
        client_msg_id: m.client_msg_id.clone(),
        msg_type: m.msg_type.as_str().to_string(),
        content: m.content.clone(),
        media_sha256: m.media_sha256.clone().unwrap_or_default(),
        media_meta_json: m.media_meta_json.clone().unwrap_or_default(),
        reply_to_id: m.reply_to_id.clone().unwrap_or_default(),
        reply_snapshot_json,
        cipher_suite: m.cipher_suite,
        recalled_at: m.recalled_at.unwrap_or(0),
        recalled_by: m.recalled_by.clone().unwrap_or_default(),
        created_at: m.created_at,
    }
}

fn encode_frame(frame: &Frame) -> Option<Vec<u8>> {
    match frame.encode() {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            tracing::error!(cmd = frame.cmd_id().name(), error = %e, "failed to encode outbound frame");
            None
        }
    }
}

fn sync_event_to_frame(event: &SyncEvent) -> Frame {
    let (msg, payload_json) = if event.event_type == "message_new" {
        match serde_json::from_str::<Message>(&event.payload_json) {
            Ok(parsed) => (Some(message_to_proto(&parsed)), String::new()),
            Err(_) => (None, event.payload_json.clone()),
        }
    } else {
        (None, event.payload_json.clone())
    };

    Frame::new(
        0,
        FramePayload::SyncEvent(SyncEventPush {
            user_sync_seq: event.user_sync_seq.max(0) as u64,
            event_type: event.event_type.clone(),
            conv_id: event.conv_id.clone().unwrap_or_default(),
            msg,
            payload_json,
            created_at: event.created_at,
        }),
    )
}

/// Push a newly persisted message to all connected target sessions and schedule optional
/// wakeup push notifications for offline recipients.
pub async fn fanout_new_message(
    state: &AppState,
    message: &Message,
    fanout: &[(String, i64)],
    exclude_conn: Option<ConnId>,
) {
    if fanout.is_empty() {
        return;
    }

    let msg_proto = message_to_proto(message);
    for (uid, seq) in fanout {
        if state.hub.is_user_online(uid) {
            let frame = Frame::new(
                0,
                FramePayload::SyncEvent(SyncEventPush {
                    user_sync_seq: (*seq).max(0) as u64,
                    event_type: "message_new".to_string(),
                    conv_id: message.conv_id.clone(),
                    msg: Some(msg_proto.clone()),
                    payload_json: String::new(),
                    created_at: message.created_at,
                }),
            );
            if let Some(bytes) = encode_frame(&frame) {
                state.hub.send_to_user(uid, &bytes, exclude_conn);
            }
        } else if uid != &message.sender_id {
            let push = state.push.clone();
            let payload = PushPayload {
                user_id: uid.clone(),
                title: "renhe-im".to_string(),
                body: make_message_preview(
                    message.msg_type,
                    &message.content,
                    message.media_meta_json.as_deref(),
                    message.recalled_at.is_some(),
                ),
                conv_id: Some(message.conv_id.clone()),
            };
            tokio::spawn(async move {
                if let Err(e) = push.send_wakeup(payload).await {
                    tracing::warn!(error = %e, "wakeup push provider error");
                }
            });
        }
    }
}

/// Propagate `RECALL_NOTIFY` and the matching `SYNC_EVENT(message_recall)` to connected recipients.
pub async fn fanout_recall(state: &AppState, out: &RecallMessageOutput) {
    if out.fanout.is_empty() {
        return;
    }
    let recall_frame = Frame::new(
        0,
        FramePayload::RecallNotify(RecallNotifyFrame {
            conv_id: out.message.conv_id.clone(),
            msg_id: out.message.id.clone(),
            conv_seq: out.message.conv_seq.max(0) as u64,
            recalled_by: out.message.recalled_by.clone().unwrap_or_default(),
            recalled_at: out.message.recalled_at.unwrap_or_else(now_ms),
        }),
    );
    let recall_bytes = encode_frame(&recall_frame);

    let payload_json = serde_json::json!({
        "conv_id": out.message.conv_id,
        "msg_id": out.message.id,
        "conv_seq": out.message.conv_seq,
        "recalled_by": out.message.recalled_by,
        "recalled_at": out.message.recalled_at,
    })
    .to_string();

    for (uid, seq) in &out.fanout {
        if !state.hub.is_user_online(uid) {
            continue;
        }
        if let Some(ref bytes) = recall_bytes {
            state.hub.send_to_user(uid, bytes, None);
        }
        let sync_frame = Frame::new(
            0,
            FramePayload::SyncEvent(SyncEventPush {
                user_sync_seq: (*seq).max(0) as u64,
                event_type: "message_recall".to_string(),
                conv_id: out.message.conv_id.clone(),
                msg: None,
                payload_json: payload_json.clone(),
                created_at: out.message.recalled_at.unwrap_or_else(now_ms),
            }),
        );
        if let Some(bytes) = encode_frame(&sync_frame) {
            state.hub.send_to_user(uid, &bytes, None);
        }
    }
}

/// Propagate `READ_RECEIPT` and the matching `SYNC_EVENT(read_receipt)` to connected recipients.
pub async fn fanout_read_receipt(state: &AppState, out: &ReadCursorOutput) {
    if out.fanout.is_empty() {
        return;
    }
    let rr_frame = Frame::new(
        0,
        FramePayload::ReadReceipt(ReadReceiptFrame {
            conv_id: out.conv_id.clone(),
            user_id: out.user_id.clone(),
            last_read_seq: out.last_read_seq.max(0) as u64,
        }),
    );
    let rr_bytes = encode_frame(&rr_frame);

    let ts = now_ms();
    let payload_json = serde_json::json!({
        "conv_id": out.conv_id,
        "user_id": out.user_id,
        "last_read_seq": out.last_read_seq,
    })
    .to_string();

    for (uid, seq) in &out.fanout {
        if !state.hub.is_user_online(uid) {
            continue;
        }
        if let Some(ref bytes) = rr_bytes {
            state.hub.send_to_user(uid, bytes, None);
        }
        let sync_frame = Frame::new(
            0,
            FramePayload::SyncEvent(SyncEventPush {
                user_sync_seq: (*seq).max(0) as u64,
                event_type: "read_receipt".to_string(),
                conv_id: out.conv_id.clone(),
                msg: None,
                payload_json: payload_json.clone(),
                created_at: ts,
            }),
        );
        if let Some(bytes) = encode_frame(&sync_frame) {
            state.hub.send_to_user(uid, &bytes, None);
        }
    }
}

/// Fetch exact committed `sync_events` rows for currently-online recipients and push them as
/// `SYNC_EVENT` frames. Performs zero DB queries if no target user is currently connected.
pub async fn fanout_sync_events(state: &AppState, fanout: &[(String, i64)]) {
    if fanout.is_empty() {
        return;
    }
    let online_pairs: Vec<(String, i64)> = fanout
        .iter()
        .filter(|(uid, _)| state.hub.is_user_online(uid))
        .cloned()
        .collect();
    if online_pairs.is_empty() {
        return;
    }

    match state.repo.get_sync_events_batch(&online_pairs).await {
        Ok(events) => {
            for (uid, event) in events {
                let frame = sync_event_to_frame(&event);
                if let Some(bytes) = encode_frame(&frame) {
                    state.hub.send_to_user(&uid, &bytes, None);
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "failed to load sync_events for live fanout");
        }
    }
}

/// Ephemeral `TYPING` fanout (never persisted).
pub async fn broadcast_typing(
    state: &AppState,
    sender_user_id: &str,
    sender_conn_id: ConnId,
    conv_id: &str,
    is_typing: bool,
) {
    let conv_id = conv_id.trim();
    if conv_id.is_empty() {
        return;
    }
    let members = match state.repo.list_conversation_member_ids(conv_id).await {
        Ok(m) => m,
        Err(e) => {
            tracing::debug!(conv_id = %conv_id, error = %e, "typing member lookup failed");
            return;
        }
    };
    if !members.iter().any(|m| m == sender_user_id) {
        return;
    }

    let frame = Frame::new(
        0,
        FramePayload::Typing(TypingFrame {
            conv_id: conv_id.to_string(),
            user_id: sender_user_id.to_string(),
            is_typing,
        }),
    );
    let Some(bytes) = encode_frame(&frame) else {
        return;
    };
    state
        .hub
        .broadcast_to_users(&members, &bytes, Some(sender_conn_id));
}

/// Ephemeral `PRESENCE` fanout to friends and shared-conversation peers (never persisted).
pub async fn broadcast_presence(state: &AppState, user_id: &str, online: bool) {
    let peers = match state.repo.list_friend_and_peer_ids(user_id).await {
        Ok(p) => p,
        Err(e) => {
            tracing::debug!(user_id = %user_id, error = %e, "presence peer lookup failed");
            return;
        }
    };
    if peers.is_empty() {
        return;
    }

    let frame = Frame::new(
        0,
        FramePayload::Presence(PresenceFrame {
            user_id: user_id.to_string(),
            online,
            last_seen_at: now_ms(),
        }),
    );
    let Some(bytes) = encode_frame(&frame) else {
        return;
    };
    state.hub.broadcast_to_users(&peers, &bytes, None);
}
