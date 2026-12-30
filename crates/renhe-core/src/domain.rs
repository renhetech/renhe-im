use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Web,
    Android,
    Desktop,
    Cli,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Android => "android",
            Self::Desktop => "desktop",
            Self::Cli => "cli",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "web" => Some(Self::Web),
            "android" => Some(Self::Android),
            "desktop" => Some(Self::Desktop),
            "cli" => Some(Self::Cli),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Direct,
    Group,
}

impl ConversationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "direct" => Some(Self::Direct),
            "group" => Some(Self::Group),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Owner,
    Admin,
    Member,
}

impl MemberRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "owner" => Some(Self::Owner),
            "admin" => Some(Self::Admin),
            "member" => Some(Self::Member),
            _ => None,
        }
    }

    pub fn is_privileged(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FriendshipStatus {
    PendingOut,
    PendingIn,
    Accepted,
    Blocked,
}

impl FriendshipStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PendingOut => "pending_out",
            Self::PendingIn => "pending_in",
            Self::Accepted => "accepted",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending_out" => Some(Self::PendingOut),
            "pending_in" => Some(Self::PendingIn),
            "accepted" => Some(Self::Accepted),
            "blocked" => Some(Self::Blocked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageType {
    Text,
    Emoji,
    Image,
    File,
    Voice,
    System,
}

impl MessageType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Emoji => "emoji",
            Self::Image => "image",
            Self::File => "file",
            Self::Voice => "voice",
            Self::System => "system",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "text" => Some(Self::Text),
            "emoji" => Some(Self::Emoji),
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            "voice" => Some(Self::Voice),
            "system" => Some(Self::System),
            _ => None,
        }
    }

    pub fn is_indexed_in_fts(self) -> bool {
        matches!(self, Self::Text | Self::Emoji)
    }
}

/// Full Account record persisted in the database (includes password hash).
#[derive(Debug, Clone)]
pub struct User {
    pub id: String,
    pub handle: String,
    pub display_name: String,
    pub avatar_sha256: Option<String>,
    pub password_hash: String,
    pub next_sync_seq: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Safe Account projection returned over HTTP APIs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicUser {
    pub id: String,
    pub handle: String,
    pub display_name: String,
    pub avatar_sha256: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<User> for PublicUser {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            handle: u.handle,
            display_name: u.display_name,
            avatar_sha256: u.avatar_sha256,
            created_at: u.created_at,
            updated_at: u.updated_at,
        }
    }
}

/// Full Device record persisted in the database.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub user_id: String,
    pub platform: Platform,
    pub device_name: String,
    pub refresh_token_hash: String,
    pub last_sync_seq: i64,
    pub revoked_at: Option<i64>,
    pub last_seen_at: i64,
    pub created_at: i64,
}

/// Safe Device projection returned over HTTP APIs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicDevice {
    pub id: String,
    pub platform: Platform,
    pub device_name: String,
    pub last_sync_seq: i64,
    pub revoked_at: Option<i64>,
    pub last_seen_at: i64,
    pub created_at: i64,
    pub is_current: bool,
}

impl Device {
    pub fn to_public(&self, current_device_id: &str) -> PublicDevice {
        PublicDevice {
            id: self.id.clone(),
            platform: self.platform,
            device_name: self.device_name.clone(),
            last_sync_seq: self.last_sync_seq,
            revoked_at: self.revoked_at,
            last_seen_at: self.last_seen_at,
            created_at: self.created_at,
            is_current: self.id == current_device_id,
        }
    }
}

/// Single-use WebSocket ticket record (stores only SHA-256 hash).
#[derive(Debug, Clone)]
pub struct WsTicket {
    pub ticket_hash: String,
    pub user_id: String,
    pub device_id: String,
    pub expires_at: i64,
    pub used_at: Option<i64>,
}

/// Parameters for creating a new Account and initial Device atomically.
#[derive(Debug, Clone)]
pub struct NewUserWithDevice {
    pub user: User,
    pub device: Device,
}

/// Friendship record with projected peer Account info.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FriendEntry {
    pub peer: PublicUser,
    pub status: FriendshipStatus,
    pub remark: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FriendsOverview {
    pub accepted: Vec<FriendEntry>,
    pub pending_in: Vec<FriendEntry>,
    pub pending_out: Vec<FriendEntry>,
}

/// Result of a friendship state transition with sync fanout metadata.
#[derive(Debug, Clone)]
pub struct FriendshipMutation {
    pub entry: Option<FriendEntry>,
    pub fanout: Vec<(String, i64)>,
}

/// Core Conversation record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub kind: ConversationKind,
    pub direct_key: Option<String>,
    pub title: Option<String>,
    pub avatar_sha256: Option<String>,
    pub owner_id: Option<String>,
    pub last_seq: i64,
    pub last_msg_id: Option<String>,
    pub last_msg_preview: Option<String>,
    pub last_msg_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Conversation projection tailored for a specific Conversation Member.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub id: String,
    pub kind: ConversationKind,
    pub title: Option<String>,
    pub avatar_sha256: Option<String>,
    pub owner_id: Option<String>,
    pub last_seq: i64,
    pub last_msg_id: Option<String>,
    pub last_msg_preview: Option<String>,
    pub last_msg_at: Option<i64>,
    pub last_read_seq: i64,
    pub unread_count: i64,
    pub muted: bool,
    pub pinned: bool,
    pub pinned_at: Option<i64>,
    pub role: MemberRole,
    pub peer: Option<PublicUser>,
    pub peer_remark: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationListPage {
    pub conversations: Vec<ConversationSummary>,
    pub next_cursor: Option<String>,
    pub user_sync_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvMemberInfo {
    pub user: PublicUser,
    pub role: MemberRole,
    pub last_read_seq: i64,
    pub muted: bool,
    pub pinned: bool,
    pub pinned_at: Option<i64>,
    pub joined_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationDetail {
    pub conversation: ConversationSummary,
    pub members: Vec<ConvMemberInfo>,
}

/// Embedded quote snapshot so replies remain legible if the original is recalled or unloaded.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuoteSnapshot {
    pub sender_name: String,
    pub preview: String,
    pub msg_type: MessageType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub conv_id: String,
    pub conv_seq: i64,
    pub sender_id: String,
    pub client_msg_id: String,
    pub msg_type: MessageType,
    pub content: String,
    pub media_sha256: Option<String>,
    pub media_meta_json: Option<String>,
    pub reply_to_id: Option<String>,
    pub reply_snapshot: Option<QuoteSnapshot>,
    pub cipher_suite: u32,
    pub recalled_at: Option<i64>,
    pub recalled_by: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct SendMessageInput {
    pub conv_id: String,
    pub sender_id: String,
    pub client_msg_id: String,
    pub msg_type: MessageType,
    pub content: String,
    pub media_sha256: Option<String>,
    pub media_meta_json: Option<String>,
    pub reply_to_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct SendMessageOutput {
    pub message: Message,
    pub duplicate: bool,
    pub sender_sync_seq: i64,
    pub fanout: Vec<(String, i64)>,
}

#[derive(Debug, Clone)]
pub struct RecallMessageOutput {
    pub message: Message,
    pub already_recalled: bool,
    pub fanout: Vec<(String, i64)>,
}

#[derive(Debug, Clone)]
pub struct ReadCursorOutput {
    pub conv_id: String,
    pub user_id: String,
    pub last_read_seq: i64,
    pub advanced: bool,
    pub fanout: Vec<(String, i64)>,
}

#[derive(Debug, Clone)]
pub struct ConversationMutation {
    pub conversation: ConversationSummary,
    pub created: bool,
    pub system_message: Option<Message>,
    pub fanout: Vec<(String, i64)>,
}

#[derive(Debug, Clone)]
pub struct MemberMutation {
    pub system_message: Option<Message>,
    pub affected_user_ids: Vec<String>,
    pub new_owner_id: Option<String>,
    pub fanout: Vec<(String, i64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncEvent {
    pub user_sync_seq: i64,
    pub event_type: String,
    pub conv_id: Option<String>,
    pub payload_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncDiffResult {
    pub events: Vec<SyncEvent>,
    pub latest_seq: i64,
    pub has_more: bool,
    pub reset_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchMessageHit {
    pub message: Message,
    pub sender_display_name: String,
    pub conv_kind: ConversationKind,
    pub conv_title: Option<String>,
}

/// Content-addressed Media Object metadata persisted in `media_objects`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaObject {
    pub sha256: String,
    pub size_bytes: u64,
    pub detected_mime: String,
    pub original_ext: Option<String>,
    pub is_inline_safe: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    pub storage_key: String,
    pub uploader_id: String,
    pub created_at: i64,
}
