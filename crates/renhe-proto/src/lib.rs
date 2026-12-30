use bytes::{Buf, BufMut, BytesMut};
use prost::Message;
use thiserror::Error;

/// Canonical wire protocol version byte.
pub const PROTOCOL_VERSION: u8 = 0x01;

/// Fixed frame header size: [1B version][1B cmd_id][4B req_id big-endian].
pub const FRAME_HEADER_LEN: usize = 6;

/// Maximum permitted binary WebSocket frame size (64 KiB).
pub const MAX_FRAME_SIZE: usize = 64 * 1024;

/// Command identifier byte in the frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CommandId {
    Ping = 0x00,
    Pong = 0x01,
    SendMsg = 0x10,
    SendAck = 0x11,
    SyncEvent = 0x20,
    ReadReceipt = 0x21,
    Typing = 0x22,
    Presence = 0x23,
    RecallNotify = 0x30,
    KickOrReset = 0x31,
}

impl CommandId {
    pub fn from_u8(value: u8) -> Result<Self, ProtoError> {
        match value {
            0x00 => Ok(Self::Ping),
            0x01 => Ok(Self::Pong),
            0x10 => Ok(Self::SendMsg),
            0x11 => Ok(Self::SendAck),
            0x20 => Ok(Self::SyncEvent),
            0x21 => Ok(Self::ReadReceipt),
            0x22 => Ok(Self::Typing),
            0x23 => Ok(Self::Presence),
            0x30 => Ok(Self::RecallNotify),
            0x31 => Ok(Self::KickOrReset),
            other => Err(ProtoError::UnknownCommand(other)),
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ping => "PING",
            Self::Pong => "PONG",
            Self::SendMsg => "SEND_MSG",
            Self::SendAck => "SEND_ACK",
            Self::SyncEvent => "SYNC_EVENT",
            Self::ReadReceipt => "READ_RECEIPT",
            Self::Typing => "TYPING",
            Self::Presence => "PRESENCE",
            Self::RecallNotify => "RECALL_NOTIFY",
            Self::KickOrReset => "KICK_OR_RESET",
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    #[error("frame too short: {0} bytes (minimum {FRAME_HEADER_LEN})")]
    FrameTooShort(usize),
    #[error("frame too large: {0} bytes (maximum {MAX_FRAME_SIZE})")]
    FrameTooLarge(usize),
    #[error("unsupported protocol version: 0x{0:02x}")]
    UnsupportedVersion(u8),
    #[error("unknown command id: 0x{0:02x}")]
    UnknownCommand(u8),
    #[error("expected empty payload for {0}, got {1} bytes")]
    UnexpectedPayload(&'static str, usize),
    #[error("protobuf decode error: {0}")]
    Decode(String),
    #[error("protobuf encode error: {0}")]
    Encode(String),
}

// ---------------------------------------------------------------------------
// Canonical Protobuf messages (mirroring proto/renhe.proto)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Message)]
pub struct MessageProto {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub conv_id: String,
    #[prost(uint64, tag = "3")]
    pub conv_seq: u64,
    #[prost(string, tag = "4")]
    pub sender_id: String,
    #[prost(string, tag = "5")]
    pub client_msg_id: String,
    #[prost(string, tag = "6")]
    pub msg_type: String,
    #[prost(string, tag = "7")]
    pub content: String,
    #[prost(string, tag = "8")]
    pub media_sha256: String,
    #[prost(string, tag = "9")]
    pub media_meta_json: String,
    #[prost(string, tag = "10")]
    pub reply_to_id: String,
    #[prost(string, tag = "11")]
    pub reply_snapshot_json: String,
    #[prost(uint32, tag = "12")]
    pub cipher_suite: u32,
    #[prost(int64, tag = "13")]
    pub recalled_at: i64,
    #[prost(string, tag = "14")]
    pub recalled_by: String,
    #[prost(int64, tag = "15")]
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct SendMsgReq {
    #[prost(string, tag = "1")]
    pub conv_id: String,
    #[prost(string, tag = "2")]
    pub client_msg_id: String,
    #[prost(string, tag = "3")]
    pub msg_type: String,
    #[prost(string, tag = "4")]
    pub content: String,
    #[prost(string, tag = "5")]
    pub media_sha256: String,
    #[prost(string, tag = "6")]
    pub media_meta_json: String,
    #[prost(string, tag = "7")]
    pub reply_to_id: String,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct SendAckResp {
    #[prost(string, tag = "1")]
    pub client_msg_id: String,
    #[prost(string, tag = "2")]
    pub msg_id: String,
    #[prost(string, tag = "3")]
    pub conv_id: String,
    #[prost(uint64, tag = "4")]
    pub conv_seq: u64,
    #[prost(uint64, tag = "5")]
    pub user_sync_seq: u64,
    #[prost(int64, tag = "6")]
    pub created_at: i64,
    #[prost(bool, tag = "7")]
    pub duplicate: bool,
    #[prost(string, tag = "8")]
    pub error_code: String,
    #[prost(string, tag = "9")]
    pub error_message: String,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct SyncEventPush {
    #[prost(uint64, tag = "1")]
    pub user_sync_seq: u64,
    #[prost(string, tag = "2")]
    pub event_type: String,
    #[prost(string, tag = "3")]
    pub conv_id: String,
    #[prost(message, optional, tag = "4")]
    pub msg: Option<MessageProto>,
    #[prost(string, tag = "5")]
    pub payload_json: String,
    #[prost(int64, tag = "6")]
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct ReadReceiptFrame {
    #[prost(string, tag = "1")]
    pub conv_id: String,
    #[prost(string, tag = "2")]
    pub user_id: String,
    #[prost(uint64, tag = "3")]
    pub last_read_seq: u64,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct TypingFrame {
    #[prost(string, tag = "1")]
    pub conv_id: String,
    #[prost(string, tag = "2")]
    pub user_id: String,
    #[prost(bool, tag = "3")]
    pub is_typing: bool,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct PresenceFrame {
    #[prost(string, tag = "1")]
    pub user_id: String,
    #[prost(bool, tag = "2")]
    pub online: bool,
    #[prost(int64, tag = "3")]
    pub last_seen_at: i64,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct RecallNotifyFrame {
    #[prost(string, tag = "1")]
    pub conv_id: String,
    #[prost(string, tag = "2")]
    pub msg_id: String,
    #[prost(uint64, tag = "3")]
    pub conv_seq: u64,
    #[prost(string, tag = "4")]
    pub recalled_by: String,
    #[prost(int64, tag = "5")]
    pub recalled_at: i64,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct KickOrResetFrame {
    #[prost(string, tag = "1")]
    pub reason: String,
    #[prost(string, tag = "2")]
    pub message: String,
}

// ---------------------------------------------------------------------------
// Frame envelope
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FramePayload {
    Ping,
    Pong,
    SendMsg(SendMsgReq),
    SendAck(SendAckResp),
    SyncEvent(SyncEventPush),
    ReadReceipt(ReadReceiptFrame),
    Typing(TypingFrame),
    Presence(PresenceFrame),
    RecallNotify(RecallNotifyFrame),
    KickOrReset(KickOrResetFrame),
}

impl FramePayload {
    pub fn cmd_id(&self) -> CommandId {
        match self {
            Self::Ping => CommandId::Ping,
            Self::Pong => CommandId::Pong,
            Self::SendMsg(_) => CommandId::SendMsg,
            Self::SendAck(_) => CommandId::SendAck,
            Self::SyncEvent(_) => CommandId::SyncEvent,
            Self::ReadReceipt(_) => CommandId::ReadReceipt,
            Self::Typing(_) => CommandId::Typing,
            Self::Presence(_) => CommandId::Presence,
            Self::RecallNotify(_) => CommandId::RecallNotify,
            Self::KickOrReset(_) => CommandId::KickOrReset,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub req_id: u32,
    pub payload: FramePayload,
}

impl Frame {
    pub fn new(req_id: u32, payload: FramePayload) -> Self {
        Self { req_id, payload }
    }

    pub fn cmd_id(&self) -> CommandId {
        self.payload.cmd_id()
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        let mut payload_len = 0usize;
        match &self.payload {
            FramePayload::Ping | FramePayload::Pong => {}
            FramePayload::SendMsg(m) => payload_len = m.encoded_len(),
            FramePayload::SendAck(m) => payload_len = m.encoded_len(),
            FramePayload::SyncEvent(m) => payload_len = m.encoded_len(),
            FramePayload::ReadReceipt(m) => payload_len = m.encoded_len(),
            FramePayload::Typing(m) => payload_len = m.encoded_len(),
            FramePayload::Presence(m) => payload_len = m.encoded_len(),
            FramePayload::RecallNotify(m) => payload_len = m.encoded_len(),
            FramePayload::KickOrReset(m) => payload_len = m.encoded_len(),
        }

        let total = FRAME_HEADER_LEN + payload_len;
        if total > MAX_FRAME_SIZE {
            return Err(ProtoError::FrameTooLarge(total));
        }

        let mut buf = BytesMut::with_capacity(total);
        buf.put_u8(PROTOCOL_VERSION);
        buf.put_u8(self.cmd_id().as_u8());
        buf.put_u32(self.req_id);

        let enc_res = match &self.payload {
            FramePayload::Ping | FramePayload::Pong => Ok(()),
            FramePayload::SendMsg(m) => m.encode(&mut buf),
            FramePayload::SendAck(m) => m.encode(&mut buf),
            FramePayload::SyncEvent(m) => m.encode(&mut buf),
            FramePayload::ReadReceipt(m) => m.encode(&mut buf),
            FramePayload::Typing(m) => m.encode(&mut buf),
            FramePayload::Presence(m) => m.encode(&mut buf),
            FramePayload::RecallNotify(m) => m.encode(&mut buf),
            FramePayload::KickOrReset(m) => m.encode(&mut buf),
        };
        enc_res.map_err(|e| ProtoError::Encode(e.to_string()))?;

        Ok(buf.to_vec())
    }

    pub fn decode(raw: &[u8]) -> Result<Self, ProtoError> {
        if raw.len() > MAX_FRAME_SIZE {
            return Err(ProtoError::FrameTooLarge(raw.len()));
        }
        if raw.len() < FRAME_HEADER_LEN {
            return Err(ProtoError::FrameTooShort(raw.len()));
        }

        let mut header = &raw[..FRAME_HEADER_LEN];
        let version = header.get_u8();
        if version != PROTOCOL_VERSION {
            return Err(ProtoError::UnsupportedVersion(version));
        }
        let cmd_id = CommandId::from_u8(header.get_u8())?;
        let req_id = header.get_u32();
        let body = &raw[FRAME_HEADER_LEN..];

        let payload = match cmd_id {
            CommandId::Ping => {
                if !body.is_empty() {
                    return Err(ProtoError::UnexpectedPayload("PING", body.len()));
                }
                FramePayload::Ping
            }
            CommandId::Pong => {
                if !body.is_empty() {
                    return Err(ProtoError::UnexpectedPayload("PONG", body.len()));
                }
                FramePayload::Pong
            }
            CommandId::SendMsg => FramePayload::SendMsg(
                SendMsgReq::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::SendAck => FramePayload::SendAck(
                SendAckResp::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::SyncEvent => FramePayload::SyncEvent(
                SyncEventPush::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::ReadReceipt => FramePayload::ReadReceipt(
                ReadReceiptFrame::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::Typing => FramePayload::Typing(
                TypingFrame::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::Presence => FramePayload::Presence(
                PresenceFrame::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::RecallNotify => FramePayload::RecallNotify(
                RecallNotifyFrame::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
            CommandId::KickOrReset => FramePayload::KickOrReset(
                KickOrResetFrame::decode(body).map_err(|e| ProtoError::Decode(e.to_string()))?,
            ),
        };

        Ok(Self { req_id, payload })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_frames() -> Vec<(&'static str, Frame)> {
        vec![
            ("ping", Frame::new(1, FramePayload::Ping)),
            ("pong", Frame::new(1, FramePayload::Pong)),
            (
                "send_msg",
                Frame::new(
                    42,
                    FramePayload::SendMsg(SendMsgReq {
                        conv_id: "conv_01".into(),
                        client_msg_id: "cmid_001".into(),
                        msg_type: "text".into(),
                        content: "你好，renhe-im!".into(),
                        media_sha256: String::new(),
                        media_meta_json: String::new(),
                        reply_to_id: "msg_00".into(),
                    }),
                ),
            ),
            (
                "send_ack",
                Frame::new(
                    42,
                    FramePayload::SendAck(SendAckResp {
                        client_msg_id: "cmid_001".into(),
                        msg_id: "msg_01".into(),
                        conv_id: "conv_01".into(),
                        conv_seq: 17,
                        user_sync_seq: 105,
                        created_at: 1_767_081_600_000,
                        duplicate: false,
                        error_code: String::new(),
                        error_message: String::new(),
                    }),
                ),
            ),
            (
                "sync_event",
                Frame::new(
                    0,
                    FramePayload::SyncEvent(SyncEventPush {
                        user_sync_seq: 106,
                        event_type: "message_new".into(),
                        conv_id: "conv_01".into(),
                        msg: Some(MessageProto {
                            id: "msg_01".into(),
                            conv_id: "conv_01".into(),
                            conv_seq: 17,
                            sender_id: "usr_alice".into(),
                            client_msg_id: "cmid_001".into(),
                            msg_type: "text".into(),
                            content: "你好，renhe-im!".into(),
                            media_sha256: String::new(),
                            media_meta_json: String::new(),
                            reply_to_id: "msg_00".into(),
                            reply_snapshot_json: r#"{"sender":"Bob","preview":"hi","msg_type":"text"}"#.into(),
                            cipher_suite: 0,
                            recalled_at: 0,
                            recalled_by: String::new(),
                            created_at: 1_767_081_600_000,
                        }),
                        payload_json: String::new(),
                        created_at: 1_767_081_600_000,
                    }),
                ),
            ),
            (
                "read_receipt",
                Frame::new(
                    7,
                    FramePayload::ReadReceipt(ReadReceiptFrame {
                        conv_id: "conv_01".into(),
                        user_id: "usr_bob".into(),
                        last_read_seq: 17,
                    }),
                ),
            ),
            (
                "typing",
                Frame::new(
                    8,
                    FramePayload::Typing(TypingFrame {
                        conv_id: "conv_01".into(),
                        user_id: "usr_alice".into(),
                        is_typing: true,
                    }),
                ),
            ),
            (
                "presence",
                Frame::new(
                    9,
                    FramePayload::Presence(PresenceFrame {
                        user_id: "usr_alice".into(),
                        online: true,
                        last_seen_at: 1_767_081_600_500,
                    }),
                ),
            ),
            (
                "recall_notify",
                Frame::new(
                    10,
                    FramePayload::RecallNotify(RecallNotifyFrame {
                        conv_id: "conv_01".into(),
                        msg_id: "msg_01".into(),
                        conv_seq: 17,
                        recalled_by: "usr_alice".into(),
                        recalled_at: 1_767_081_610_000,
                    }),
                ),
            ),
            (
                "kick_or_reset",
                Frame::new(
                    11,
                    FramePayload::KickOrReset(KickOrResetFrame {
                        reason: "device_revoked".into(),
                        message: "Session revoked by owner".into(),
                    }),
                ),
            ),
        ]
    }

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("proto")
            .join("fixtures")
    }

    #[test]
    fn round_trips_all_commands() {
        for (name, frame) in sample_frames() {
            let encoded = frame.encode().expect(name);
            let decoded = Frame::decode(&encoded).expect(name);
            assert_eq!(frame, decoded, "round-trip mismatch for {name}");
        }
    }

    #[test]
    fn golden_fixtures_match_byte_for_byte() {
        let dir = fixtures_dir();
        let update = std::env::var("UPDATE_FIXTURES").as_deref() == Ok("1");
        if update {
            std::fs::create_dir_all(&dir).expect("create fixtures dir");
        }

        #[derive(serde::Serialize)]
        struct ManifestEntry {
            name: String,
            cmd_id: u8,
            req_id: u32,
            file: String,
            hex: String,
        }

        let mut manifest = Vec::new();
        for (name, frame) in sample_frames() {
            let encoded = frame.encode().expect(name);
            let file_name = format!("{name}.bin");
            let path = dir.join(&file_name);

            if update {
                std::fs::write(&path, &encoded).expect("write fixture");
            } else {
                let expected = std::fs::read(&path)
                    .unwrap_or_else(|e| panic!("missing fixture {}: {e}", path.display()));
                assert_eq!(encoded, expected, "fixture mismatch for {file_name}");
                let decoded = Frame::decode(&expected).expect(name);
                assert_eq!(frame, decoded, "fixture decode mismatch for {file_name}");
            }

            manifest.push(ManifestEntry {
                name: name.to_string(),
                cmd_id: frame.cmd_id().as_u8(),
                req_id: frame.req_id,
                file: file_name,
                hex: hex::encode(&encoded),
            });
        }

        let manifest_path = dir.join("manifest.json");
        let manifest_json = serde_json::to_string_pretty(&manifest).expect("serialize manifest");
        if update {
            std::fs::write(&manifest_path, format!("{manifest_json}\n")).expect("write manifest");
        } else {
            let existing = std::fs::read_to_string(&manifest_path).expect("read manifest");
            assert_eq!(existing.trim(), manifest_json.trim(), "manifest mismatch");
        }
    }

    #[test]
    fn rejects_invalid_envelopes() {
        assert_eq!(
            Frame::decode(&[0x01, 0x00, 0x00]),
            Err(ProtoError::FrameTooShort(3))
        );
        assert_eq!(
            Frame::decode(&[0x99, 0x00, 0x00, 0x00, 0x00, 0x01]),
            Err(ProtoError::UnsupportedVersion(0x99))
        );
        assert_eq!(
            Frame::decode(&[0x01, 0xfe, 0x00, 0x00, 0x00, 0x01]),
            Err(ProtoError::UnknownCommand(0xfe))
        );
        assert_eq!(
            Frame::decode(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0xaa]),
            Err(ProtoError::UnexpectedPayload("PING", 1))
        );

        let oversized = vec![0u8; MAX_FRAME_SIZE + 1];
        assert_eq!(
            Frame::decode(&oversized),
            Err(ProtoError::FrameTooLarge(MAX_FRAME_SIZE + 1))
        );

        let too_big_msg = Frame::new(
            1,
            FramePayload::SendMsg(SendMsgReq {
                conv_id: "c".into(),
                client_msg_id: "m".into(),
                msg_type: "text".into(),
                content: "a".repeat(MAX_FRAME_SIZE),
                media_sha256: String::new(),
                media_meta_json: String::new(),
                reply_to_id: String::new(),
            }),
        );
        assert!(matches!(
            too_big_msg.encode(),
            Err(ProtoError::FrameTooLarge(_))
        ));
    }
}
