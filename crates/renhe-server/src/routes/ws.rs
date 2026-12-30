use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use renhe_core::{now_sec, AppError, MessageType};
use renhe_proto::{Frame, FramePayload, ProtoError, SendAckResp, MAX_FRAME_SIZE};
use serde::Deserialize;

use crate::auth::{authenticate_bearer, AuthService};
use crate::error::ApiError;
use crate::hub::{ConnId, OutboundCommand};
use crate::messaging::{self, SendMessageCommand};
use crate::realtime;
use crate::state::AppState;

const CLOSE_PROTOCOL_ERROR: u16 = 1002;
const CLOSE_UNSUPPORTED_DATA: u16 = 1003;
const CLOSE_POLICY_VIOLATION: u16 = 1008;
const CLOSE_MESSAGE_TOO_BIG: u16 = 1009;

#[derive(Debug, Deserialize)]
pub struct WsQuery {
    pub ticket: Option<String>,
}

/// Authenticate via single-use 30s `?ticket=` query parameter (browser default) or
/// `Authorization: Bearer <access_token>` header fallback (CLI/bench clients).
async fn authenticate_ws(
    state: &AppState,
    query: &WsQuery,
    headers: &HeaderMap,
) -> Result<(String, String), ApiError> {
    if let Some(raw_ticket) = query
        .ticket
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let ticket_hash = AuthService::hash_ws_ticket(raw_ticket);
        let (user_id, device_id) = state
            .repo
            .consume_ws_ticket(&ticket_hash, now_sec())
            .await?
            .ok_or_else(|| {
                ApiError(AppError::unauthorized(
                    "invalid_ws_ticket",
                    "invalid, expired, or already used ws ticket",
                ))
            })?;

        let device = state
            .repo
            .get_device_by_id(&device_id)
            .await?
            .ok_or_else(|| {
                ApiError(AppError::unauthorized(
                    "device_not_found",
                    "device session not found",
                ))
            })?;
        if device.user_id != user_id || device.revoked_at.is_some() {
            return Err(ApiError(AppError::unauthorized(
                "device_revoked",
                "device session has been revoked",
            )));
        }

        return Ok((user_id, device_id));
    }

    if let Some(header) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        let ctx = authenticate_bearer(state, header).await?;
        return Ok((ctx.user_id, ctx.device_id));
    }

    Err(ApiError(AppError::unauthorized(
        "missing_auth",
        "missing ws ticket or Authorization bearer token",
    )))
}

pub async fn ws_upgrade(
    State(state): State<AppState>,
    Query(query): Query<WsQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let (user_id, device_id) = match authenticate_ws(&state, &query, &headers).await {
        Ok(pair) => pair,
        Err(api_err) => return api_err.into_response(),
    };

    ws.max_message_size(MAX_FRAME_SIZE)
        .max_frame_size(MAX_FRAME_SIZE)
        .on_upgrade(move |socket| handle_socket(state, user_id, device_id, socket))
}

async fn handle_socket(state: AppState, user_id: String, device_id: String, socket: WebSocket) {
    let mut guard = state.hub.register(user_id.clone(), device_id.clone());
    let conn_id = guard.conn_id();
    let close_signal = guard.close_signal.clone();
    let mut outbound_rx = std::mem::replace(
        &mut guard.rx,
        tokio::sync::mpsc::channel(1).1,
    );

    if guard.became_online {
        let state_presence = state.clone();
        let uid = user_id.clone();
        tokio::spawn(async move {
            realtime::broadcast_presence(&state_presence, &uid, true).await;
        });
    }

    let (mut ws_sink, mut ws_stream) = socket.split();
    let idle_duration = state.hub.idle_timeout();
    let idle_sleep = tokio::time::sleep(idle_duration);
    tokio::pin!(idle_sleep);

    let mut close_code: Option<(u16, &'static str)> = None;

    loop {
        tokio::select! {
            biased;

            _ = close_signal.notified() => {
                close_code = Some((CLOSE_POLICY_VIOLATION, "connection closed by server"));
                break;
            }

            out = outbound_rx.recv() => {
                match out {
                    Some(OutboundCommand::Frame(bytes)) => {
                        if ws_sink.send(Message::Binary(bytes.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(OutboundCommand::KickAndClose(bytes)) => {
                        let _ = ws_sink.send(Message::Binary(bytes.into())).await;
                        let _ = ws_sink.send(Message::Close(Some(CloseFrame {
                            code: CLOSE_POLICY_VIOLATION,
                            reason: "kicked".into(),
                        }))).await;
                        break;
                    }
                    None => break,
                }
            }

            _ = &mut idle_sleep => {
                tracing::debug!(user_id = %user_id, device_id = %device_id, "closing idle WebSocket");
                close_code = Some((CLOSE_POLICY_VIOLATION, "idle timeout"));
                break;
            }

            incoming = ws_stream.next() => {
                match incoming {
                    Some(Ok(Message::Binary(bytes))) => {
                        let frame = match Frame::decode(&bytes) {
                            Ok(f) => f,
                            Err(ProtoError::FrameTooLarge(_)) => {
                                close_code = Some((CLOSE_MESSAGE_TOO_BIG, "frame exceeds 64 KiB"));
                                break;
                            }
                            Err(err) => {
                                tracing::debug!(error = %err, "closing ws on malformed binary frame");
                                close_code = Some((CLOSE_PROTOCOL_ERROR, "invalid binary frame"));
                                break;
                            }
                        };

                        idle_sleep
                            .as_mut()
                            .reset(tokio::time::Instant::now() + idle_duration);

                        if let Some(reply) =
                            handle_inbound_frame(&state, &user_id, conn_id, frame).await
                        {
                            if let Ok(encoded) = reply.encode() {
                                if ws_sink.send(Message::Binary(encoded.into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if ws_sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Text(_))) => {
                        close_code = Some((CLOSE_UNSUPPORTED_DATA, "binary frames required"));
                        break;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => {
                        let msg = err.to_string().to_lowercase();
                        if msg.contains("too long") || msg.contains("space limit") || msg.contains("exceed") {
                            close_code = Some((CLOSE_MESSAGE_TOO_BIG, "frame exceeds 64 KiB"));
                        }
                        break;
                    }
                }
            }
        }
    }

    if let Some((code, reason)) = close_code {
        let _ = ws_sink
            .send(Message::Close(Some(CloseFrame {
                code,
                reason: reason.into(),
            })))
            .await;
    }

    let became_offline = guard.unregister_now();
    drop(guard);

    if became_offline {
        realtime::broadcast_presence(&state, &user_id, false).await;
    }
}

async fn handle_inbound_frame(
    state: &AppState,
    user_id: &str,
    conn_id: ConnId,
    frame: Frame,
) -> Option<Frame> {
    let req_id = frame.req_id;
    match frame.payload {
        FramePayload::Ping => Some(Frame::new(req_id, FramePayload::Pong)),
        FramePayload::Pong => None,

        FramePayload::SendMsg(req) => {
            let client_msg_id = req.client_msg_id.clone();
            let conv_id = req.conv_id.clone();

            let msg_type = match MessageType::parse(&req.msg_type) {
                Some(t) => t,
                None => {
                    return Some(Frame::new(
                        req_id,
                        FramePayload::SendAck(SendAckResp {
                            client_msg_id,
                            msg_id: String::new(),
                            conv_id,
                            conv_seq: 0,
                            user_sync_seq: 0,
                            created_at: 0,
                            duplicate: false,
                            error_code: "validation_error".to_string(),
                            error_message: format!("unknown msg_type '{}'", req.msg_type),
                        }),
                    ));
                }
            };

            let opt_str = |s: String| {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            };

            let res = messaging::send_message(
                state,
                SendMessageCommand {
                    conv_id: conv_id.clone(),
                    sender_id: user_id.to_string(),
                    client_msg_id: client_msg_id.clone(),
                    msg_type,
                    content: req.content,
                    media_sha256: opt_str(req.media_sha256),
                    media_meta_json: opt_str(req.media_meta_json),
                    reply_to_id: opt_str(req.reply_to_id),
                },
            )
            .await;

            match res {
                Ok(out) => {
                    if !out.duplicate {
                        realtime::fanout_new_message(
                            state,
                            &out.message,
                            &out.fanout,
                            Some(conn_id),
                        )
                        .await;
                    }
                    Some(Frame::new(
                        req_id,
                        FramePayload::SendAck(SendAckResp {
                            client_msg_id: out.message.client_msg_id,
                            msg_id: out.message.id,
                            conv_id: out.message.conv_id,
                            conv_seq: out.message.conv_seq.max(0) as u64,
                            user_sync_seq: out.sender_sync_seq.max(0) as u64,
                            created_at: out.message.created_at,
                            duplicate: out.duplicate,
                            error_code: String::new(),
                            error_message: String::new(),
                        }),
                    ))
                }
                Err(err) => Some(Frame::new(
                    req_id,
                    FramePayload::SendAck(SendAckResp {
                        client_msg_id,
                        msg_id: String::new(),
                        conv_id,
                        conv_seq: 0,
                        user_sync_seq: 0,
                        created_at: 0,
                        duplicate: false,
                        error_code: err.code().to_string(),
                        error_message: err.message().to_string(),
                    }),
                )),
            }
        }

        FramePayload::ReadReceipt(req) => {
            let clamped_seq = i64::try_from(req.last_read_seq).unwrap_or(i64::MAX);
            match messaging::mark_conversation_read(
                state,
                user_id,
                req.conv_id.trim(),
                clamped_seq,
            )
            .await
            {
                Ok(out) => {
                    if out.advanced {
                        realtime::fanout_read_receipt(state, &out).await;
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        user_id = %user_id,
                        conv_id = %req.conv_id,
                        last_read_seq = req.last_read_seq,
                        error = %err,
                        "ws ReadReceipt update failed"
                    );
                }
            }
            None
        }

        FramePayload::Typing(req) => {
            realtime::broadcast_typing(state, user_id, conn_id, &req.conv_id, req.is_typing).await;
            None
        }

        FramePayload::Presence(req) => {
            // Always bind presence to the authenticated user_id and prevent a live socket
            // from spoofing `online: false`; real offline transitions happen on disconnect.
            if !req.online {
                tracing::debug!(
                    user_id = %user_id,
                    "ignoring spoofed offline PRESENCE frame on active WebSocket"
                );
                return None;
            }
            realtime::broadcast_presence(state, user_id, true).await;
            None
        }

        // Server-to-client commands are ignored if sent inbound.
        FramePayload::SendAck(_)
        | FramePayload::SyncEvent(_)
        | FramePayload::RecallNotify(_)
        | FramePayload::KickOrReset(_) => None,
    }
}
