use async_trait::async_trait;

use crate::domain::{
    ConversationDetail, ConversationListPage, ConversationMutation, Device, FriendEntry,
    FriendsOverview, FriendshipMutation, MediaObject, MemberMutation, MemberRole, Message,
    NewUserWithDevice, PublicUser, ReadCursorOutput, RecallMessageOutput, SearchMessageHit,
    SendMessageInput, SendMessageOutput, SyncDiffResult, SyncEvent, User, WsTicket,
};
use crate::error::AppResult;

/// Minimal storage seam for v1 SQLite (swappable for PostgreSQL in v2).
#[async_trait]
pub trait Repo: Send + Sync + 'static {
    // --- Users, Devices, WS Tickets ---
    async fn create_user_with_device(&self, data: NewUserWithDevice) -> AppResult<(User, Device)>;
    async fn get_user_by_id(&self, user_id: &str) -> AppResult<Option<User>>;
    async fn get_user_by_handle(&self, handle: &str) -> AppResult<Option<User>>;
    async fn search_users(
        &self,
        query: &str,
        exclude_user_id: &str,
        limit: usize,
    ) -> AppResult<Vec<PublicUser>>;
    async fn update_user_profile(
        &self,
        user_id: &str,
        display_name: Option<String>,
        avatar_sha256: Option<Option<String>>,
        updated_at: i64,
    ) -> AppResult<(User, Vec<(String, i64)>)>;

    async fn create_device(&self, device: Device) -> AppResult<Device>;
    async fn get_device_by_id(&self, device_id: &str) -> AppResult<Option<Device>>;
    async fn list_devices_for_user(&self, user_id: &str) -> AppResult<Vec<Device>>;
    async fn rotate_device_refresh(
        &self,
        device_id: &str,
        new_refresh_hash: &str,
        last_seen_at: i64,
    ) -> AppResult<()>;
    async fn revoke_device(
        &self,
        user_id: &str,
        device_id: &str,
        revoked_at: i64,
    ) -> AppResult<bool>;

    async fn create_ws_ticket(&self, ticket: WsTicket) -> AppResult<()>;
    async fn consume_ws_ticket(
        &self,
        ticket_hash: &str,
        now_sec: i64,
    ) -> AppResult<Option<(String, String)>>;
    async fn purge_expired_ws_tickets(&self, now_sec: i64) -> AppResult<usize>;

    // --- Friendships ---
    async fn list_friends(&self, user_id: &str) -> AppResult<FriendsOverview>;
    async fn request_friend(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<FriendshipMutation>;
    async fn accept_friend(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<FriendshipMutation>;
    async fn remove_friend(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<FriendshipMutation>;
    async fn update_friend_remark(
        &self,
        user_id: &str,
        peer_id: &str,
        remark: Option<String>,
        now_ms: i64,
    ) -> AppResult<(FriendEntry, Vec<(String, i64)>)>;

    // --- Conversations & Members ---
    async fn list_conversations(
        &self,
        user_id: &str,
        limit: usize,
        cursor: Option<(bool, i64, String)>,
    ) -> AppResult<ConversationListPage>;
    async fn get_or_create_direct_conversation(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<ConversationMutation>;
    async fn create_group_conversation(
        &self,
        owner_id: &str,
        title: String,
        member_ids: Vec<String>,
        now_ms: i64,
    ) -> AppResult<ConversationMutation>;
    async fn get_conversation_detail(
        &self,
        user_id: &str,
        conv_id: &str,
    ) -> AppResult<ConversationDetail>;
    async fn update_conversation(
        &self,
        user_id: &str,
        conv_id: &str,
        title: Option<String>,
        avatar_sha256: Option<Option<String>>,
        now_ms: i64,
    ) -> AppResult<ConversationMutation>;
    async fn update_conversation_preferences(
        &self,
        user_id: &str,
        conv_id: &str,
        muted: Option<bool>,
        pinned: Option<bool>,
        now_ms: i64,
    ) -> AppResult<ConversationMutation>;
    async fn add_group_members(
        &self,
        actor_id: &str,
        conv_id: &str,
        user_ids: Vec<String>,
        now_ms: i64,
    ) -> AppResult<MemberMutation>;
    async fn remove_group_member(
        &self,
        actor_id: &str,
        conv_id: &str,
        target_user_id: &str,
        now_ms: i64,
    ) -> AppResult<MemberMutation>;
    async fn update_group_member_role(
        &self,
        actor_id: &str,
        conv_id: &str,
        target_user_id: &str,
        new_role: MemberRole,
        now_ms: i64,
    ) -> AppResult<MemberMutation>;

    // --- Messages, Recall, Read Cursors ---
    async fn list_messages(
        &self,
        user_id: &str,
        conv_id: &str,
        before_seq: Option<i64>,
        after_seq: Option<i64>,
        limit: usize,
    ) -> AppResult<(Vec<Message>, bool)>;
    async fn send_message(&self, input: SendMessageInput) -> AppResult<SendMessageOutput>;
    async fn recall_message(
        &self,
        user_id: &str,
        conv_id: &str,
        msg_id: &str,
        recall_window_sec: i64,
        now_ms: i64,
    ) -> AppResult<RecallMessageOutput>;
    async fn mark_conversation_read(
        &self,
        user_id: &str,
        conv_id: &str,
        last_read_seq: i64,
        now_ms: i64,
    ) -> AppResult<ReadCursorOutput>;

    // --- Dual-Sequence Sync & FTS5 Search ---
    async fn sync_diff(
        &self,
        user_id: &str,
        after_seq: i64,
        limit: usize,
    ) -> AppResult<SyncDiffResult>;
    async fn get_sync_events_batch(
        &self,
        pairs: &[(String, i64)],
    ) -> AppResult<Vec<(String, SyncEvent)>>;
    async fn list_conversation_member_ids(&self, conv_id: &str) -> AppResult<Vec<String>>;
    async fn list_friend_and_peer_ids(&self, user_id: &str) -> AppResult<Vec<String>>;
    async fn prune_sync_events(
        &self,
        now_ms: i64,
        retention_days: i64,
        max_events_per_user: i64,
    ) -> AppResult<usize>;
    async fn search_messages(
        &self,
        user_id: &str,
        query: &str,
        conv_id: Option<&str>,
        limit: usize,
    ) -> AppResult<Vec<SearchMessageHit>>;

    // --- Media Objects ---
    async fn upsert_media_object(&self, obj: MediaObject) -> AppResult<MediaObject>;
    async fn record_media_uploader(
        &self,
        sha256: &str,
        user_id: &str,
        created_at: i64,
    ) -> AppResult<()>;
    async fn get_media_object(&self, sha256: &str) -> AppResult<Option<MediaObject>>;
    async fn can_access_media(&self, sha256: &str, user_id: &str) -> AppResult<bool>;
}

/// Optional byte range for partial media reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end_inclusive: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub storage_key: String,
    pub size_bytes: u64,
}

/// Minimal content-addressed media seam for v1 local disk (swappable for S3/R2).
#[async_trait]
pub trait StorageBackend: Send + Sync + 'static {
    async fn put(&self, sha256: &str, bytes: &[u8]) -> AppResult<StoredObject>;
    async fn get(&self, storage_key: &str, range: Option<ByteRange>) -> AppResult<Vec<u8>>;
    async fn head(&self, storage_key: &str) -> AppResult<Option<u64>>;
    async fn exists(&self, storage_key: &str) -> AppResult<bool>;
}

/// Minimal wakeup push notification payload.
#[derive(Debug, Clone)]
pub struct PushPayload {
    pub user_id: String,
    pub title: String,
    pub body: String,
    pub conv_id: Option<String>,
}

/// Minimal wakeup push seam for v1 Noop/ntfy (swappable for FCM/vendor push).
#[async_trait]
pub trait PushProvider: Send + Sync + 'static {
    async fn send_wakeup(&self, payload: PushPayload) -> AppResult<()>;
}
