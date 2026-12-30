/// Protocol version byte shared across server and clients.
pub const PROTOCOL_VERSION: u8 = 0x01;

/// Maximum permitted text message length in Unicode scalar values.
pub const MAX_TEXT_CHARS: usize = 4_000;

/// Maximum binary WebSocket frame size (64 KiB).
pub const MAX_WS_FRAME_BYTES: usize = 64 * 1024;

/// Maximum members allowed in a single Group Conversation.
pub const MAX_GROUP_MEMBERS: usize = 200;

/// Default recall window for message senders (seconds).
pub const DEFAULT_RECALL_WINDOW_SEC: i64 = 120;

/// Default maximum media upload size (25 MiB).
pub const DEFAULT_MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;

/// Extra byte allowance on multipart/form-data requests beyond the file payload itself.
pub const MULTIPART_OVERHEAD_BYTES: usize = 64 * 1024;

/// Signed media URL lifetime (seconds).
pub const MEDIA_URL_TTL_SEC: i64 = 600;

/// Single-use WebSocket ticket TTL (seconds).
pub const WS_TICKET_TTL_SEC: i64 = 30;

/// Client keepalive interval (seconds).
pub const WS_PING_INTERVAL_SEC: u64 = 30;

/// Server idle WebSocket connection timeout without a valid frame (seconds).
pub const WS_IDLE_TIMEOUT_SEC: u64 = 90;

/// Per-connection bounded outbound frame queue capacity.
pub const WS_OUTBOUND_QUEUE_CAP: usize = 256;

/// Short-lived access token TTL (20 minutes).
pub const ACCESS_TOKEN_TTL_SEC: i64 = 20 * 60;

/// Device-bound refresh token TTL (30 days).
pub const REFRESH_TOKEN_TTL_SEC: i64 = 30 * 24 * 3600;

/// Sync event retention window (days).
pub const SYNC_RETENTION_DAYS: i64 = 30;

/// Sync event retention cap per Account.
pub const SYNC_RETENTION_EVENTS: i64 = 10_000;

/// Cipher suite identifier for v1 TLS-only transport encryption.
pub const CIPHER_SUITE_TLS_ONLY: u32 = 0;

/// Minimum required length (bytes) for signing secrets in production mode.
pub const MIN_SECRET_BYTES: usize = 32;

/// Handle constraints.
pub const MIN_HANDLE_LEN: usize = 3;
pub const MAX_HANDLE_LEN: usize = 32;

/// Display name constraints.
pub const MIN_DISPLAY_NAME_CHARS: usize = 1;
pub const MAX_DISPLAY_NAME_CHARS: usize = 64;

/// Password constraints.
pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_PASSWORD_CHARS: usize = 128;

/// Device name max length.
pub const MAX_DEVICE_NAME_CHARS: usize = 64;

/// Maximum length of a per-peer friend remark.
pub const MAX_REMARK_CHARS: usize = 64;

/// Maximum length of a Group Conversation title.
pub const MAX_CONV_TITLE_CHARS: usize = 64;

/// Maximum characters preserved in a Quote Snapshot preview.
pub const MAX_QUOTE_PREVIEW_CHARS: usize = 60;

/// Maximum length of a client idempotency key (`client_msg_id`).
pub const MAX_CLIENT_MSG_ID_CHARS: usize = 128;

/// Default and maximum pagination limits.
pub const DEFAULT_PAGE_LIMIT: usize = 50;
pub const MAX_PAGE_LIMIT: usize = 200;
pub const DEFAULT_SYNC_DIFF_LIMIT: usize = 100;
pub const MAX_SYNC_DIFF_LIMIT: usize = 200;
pub const DEFAULT_SEARCH_LIMIT: usize = 30;
pub const MAX_SEARCH_LIMIT: usize = 30;
pub const MAX_USER_SEARCH_LIMIT: usize = 20;
