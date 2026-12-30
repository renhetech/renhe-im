use std::collections::HashSet;

use renhe_core::{
    make_direct_key, make_message_preview, new_id, AppError, AppResult, ConvMemberInfo,
    ConversationDetail, ConversationKind, ConversationListPage, ConversationMutation,
    ConversationSummary, FriendEntry, FriendsOverview, FriendshipMutation, FriendshipStatus,
    MediaObject, MemberMutation, MemberRole, Message, MessageType, PublicUser, QuoteSnapshot,
    ReadCursorOutput, RecallMessageOutput, SearchMessageHit, SendMessageInput, SendMessageOutput,
    SyncDiffResult, SyncEvent, CIPHER_SUITE_TLS_ONLY, MAX_GROUP_MEMBERS,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::json;

/// Apply schema migration v2 (friendships, conversations, members, messages, sync_events, FTS5).
pub(crate) fn run_migration_v2(conn: &mut Connection, now_ms: i64) -> AppResult<()> {
    let applied_v2: Option<i64> = conn
        .query_row(
            "SELECT version FROM schema_migrations WHERE version = 2",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AppError::internal(format!("check migration v2 failed: {e}")))?;

    if applied_v2.is_some() {
        return Ok(());
    }

    let tx = conn
        .transaction()
        .map_err(|e| AppError::internal(format!("begin migration v2 failed: {e}")))?;

    tx.execute_batch(
        "CREATE TABLE friendships (
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             peer_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             status TEXT NOT NULL CHECK (status IN ('pending_out', 'pending_in', 'accepted', 'blocked')),
             remark TEXT,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (user_id, peer_id)
         );
         CREATE INDEX idx_friendships_user_status ON friendships(user_id, status);

         CREATE TABLE conversations (
             id TEXT PRIMARY KEY,
             kind TEXT NOT NULL CHECK (kind IN ('direct', 'group')),
             direct_key TEXT UNIQUE,
             title TEXT,
             avatar_sha256 TEXT,
             owner_id TEXT REFERENCES users(id) ON DELETE SET NULL,
             last_seq INTEGER NOT NULL DEFAULT 0,
             last_msg_id TEXT,
             last_msg_preview TEXT,
             last_msg_at INTEGER,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX idx_conversations_last_msg_at ON conversations(last_msg_at DESC);

         CREATE TABLE conv_members (
             conv_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             role TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'member')),
             last_read_seq INTEGER NOT NULL DEFAULT 0,
             muted INTEGER NOT NULL DEFAULT 0,
             pinned INTEGER NOT NULL DEFAULT 0,
             pinned_at INTEGER,
             joined_at INTEGER NOT NULL,
             PRIMARY KEY (conv_id, user_id)
         );
         CREATE INDEX idx_conv_members_user_order ON conv_members(user_id, pinned DESC, pinned_at DESC);

         CREATE TABLE messages (
             id TEXT PRIMARY KEY,
             conv_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
             conv_seq INTEGER NOT NULL,
             sender_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             client_msg_id TEXT NOT NULL,
             msg_type TEXT NOT NULL CHECK (msg_type IN ('text', 'emoji', 'image', 'file', 'voice', 'system')),
             content TEXT NOT NULL DEFAULT '',
             media_sha256 TEXT,
             media_meta_json TEXT,
             reply_to_id TEXT,
             reply_snapshot_json TEXT,
             cipher_suite INTEGER NOT NULL DEFAULT 0,
             recalled_at INTEGER,
             recalled_by TEXT,
             created_at INTEGER NOT NULL,
             UNIQUE (conv_id, conv_seq),
             UNIQUE (sender_id, client_msg_id)
         );
         CREATE INDEX idx_messages_conv_seq ON messages(conv_id, conv_seq DESC);

         CREATE TABLE sync_events (
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             user_sync_seq INTEGER NOT NULL,
             event_type TEXT NOT NULL,
             conv_id TEXT,
             payload_json TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             PRIMARY KEY (user_id, user_sync_seq)
         );
         CREATE INDEX idx_sync_events_user_created ON sync_events(user_id, created_at);

         CREATE VIRTUAL TABLE messages_fts USING fts5(
             content,
             msg_id UNINDEXED,
             conv_id UNINDEXED,
             tokenize='unicode61'
         );",
    )
    .map_err(|e| AppError::internal(format!("apply migration v2 failed: {e}")))?;

    tx.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
        params![now_ms],
    )
    .map_err(|e| AppError::internal(format!("record migration v2 failed: {e}")))?;

    tx.commit()
        .map_err(|e| AppError::internal(format!("commit migration v2 failed: {e}")))?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn db_err(context: &str, err: rusqlite::Error) -> AppError {
    AppError::internal(format!("{context}: {err}"))
}

fn map_public_user(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<PublicUser> {
    Ok(PublicUser {
        id: row.get(offset)?,
        handle: row.get(offset + 1)?,
        display_name: row.get(offset + 2)?,
        avatar_sha256: row.get(offset + 3)?,
        created_at: row.get(offset + 4)?,
        updated_at: row.get(offset + 5)?,
    })
}

fn map_message_row(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<Message> {
    let msg_type_raw: String = row.get(offset + 5)?;
    let msg_type = MessageType::parse(&msg_type_raw).unwrap_or(MessageType::Text);
    let reply_snapshot_raw: Option<String> = row.get(offset + 10)?;
    let reply_snapshot: Option<QuoteSnapshot> =
        reply_snapshot_raw.and_then(|s| serde_json::from_str(&s).ok());
    Ok(Message {
        id: row.get(offset)?,
        conv_id: row.get(offset + 1)?,
        conv_seq: row.get(offset + 2)?,
        sender_id: row.get(offset + 3)?,
        client_msg_id: row.get(offset + 4)?,
        msg_type,
        content: row.get(offset + 6)?,
        media_sha256: row.get(offset + 7)?,
        media_meta_json: row.get(offset + 8)?,
        reply_to_id: row.get(offset + 9)?,
        reply_snapshot,
        cipher_suite: row.get::<_, i64>(offset + 11)? as u32,
        recalled_at: row.get(offset + 12)?,
        recalled_by: row.get(offset + 13)?,
        created_at: row.get(offset + 14)?,
    })
}

fn load_public_user(conn: &Connection, user_id: &str) -> AppResult<PublicUser> {
    conn.query_row(
        "SELECT id, handle, display_name, avatar_sha256, created_at, updated_at
         FROM users WHERE id = ?1",
        params![user_id],
        |row| map_public_user(row, 0),
    )
    .optional()
    .map_err(|e| db_err("load user failed", e))?
    .ok_or_else(|| AppError::not_found("user not found"))
}

fn get_user_next_sync_seq(conn: &Connection, user_id: &str) -> AppResult<i64> {
    conn.query_row(
        "SELECT next_sync_seq FROM users WHERE id = ?1",
        params![user_id],
        |row| row.get(0),
    )
    .map_err(|e| db_err("load user sync seq failed", e))
}

/// Atomically advance `users.next_sync_seq` and append a `sync_events` row inside an open tx.
fn emit_sync_event(
    tx: &Transaction<'_>,
    user_id: &str,
    event_type: &str,
    conv_id: Option<&str>,
    payload_json: &str,
    created_at: i64,
) -> AppResult<i64> {
    let seq: i64 = tx
        .query_row(
            "UPDATE users SET next_sync_seq = next_sync_seq + 1 WHERE id = ?1 RETURNING next_sync_seq",
            params![user_id],
            |row| row.get(0),
        )
        .map_err(|e| db_err("bump user next_sync_seq failed", e))?;

    tx.execute(
        "INSERT INTO sync_events (user_id, user_sync_seq, event_type, conv_id, payload_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![user_id, seq, event_type, conv_id, payload_json, created_at],
    )
    .map_err(|e| db_err("insert sync_event failed", e))?;

    Ok(seq)
}

/// Ensure conversation exists and caller is a member; returns `(ConversationKind, MemberRole, last_seq, last_read_seq)`.
fn check_membership(
    conn: &Connection,
    conv_id: &str,
    user_id: &str,
) -> AppResult<(ConversationKind, MemberRole, i64, i64)> {
    let kind_raw: Option<String> = conn
        .query_row(
            "SELECT kind FROM conversations WHERE id = ?1",
            params![conv_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("check conversation exists failed", e))?;

    let kind_raw = kind_raw.ok_or_else(|| AppError::not_found("conversation not found"))?;
    let kind = ConversationKind::parse(&kind_raw)
        .ok_or_else(|| AppError::internal("corrupt conversation kind"))?;

    let membership: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT cm.role, c.last_seq, cm.last_read_seq
             FROM conv_members cm
             JOIN conversations c ON c.id = cm.conv_id
             WHERE cm.conv_id = ?1 AND cm.user_id = ?2",
            params![conv_id, user_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| db_err("check membership failed", e))?;

    let (role_raw, last_seq, last_read_seq) =
        membership.ok_or_else(|| AppError::forbidden("not a member of this conversation"))?;
    let role =
        MemberRole::parse(&role_raw).ok_or_else(|| AppError::internal("corrupt member role"))?;

    Ok((kind, role, last_seq, last_read_seq))
}

fn load_conv_summary_for_user(
    conn: &Connection,
    conv_id: &str,
    user_id: &str,
) -> AppResult<ConversationSummary> {
    let row = conn
        .query_row(
            "SELECT c.id, c.kind, c.title, c.avatar_sha256, c.owner_id,
                    c.last_seq, c.last_msg_id, c.last_msg_preview, c.last_msg_at,
                    cm.last_read_seq, cm.muted, cm.pinned, cm.pinned_at, cm.role,
                    c.created_at, c.updated_at
             FROM conversations c
             JOIN conv_members cm ON cm.conv_id = c.id AND cm.user_id = ?2
             WHERE c.id = ?1",
            params![conv_id, user_id],
            |r| {
                let kind_raw: String = r.get(1)?;
                let kind = ConversationKind::parse(&kind_raw).unwrap_or(ConversationKind::Direct);
                let role_raw: String = r.get(13)?;
                let role = MemberRole::parse(&role_raw).unwrap_or(MemberRole::Member);
                let last_seq: i64 = r.get(5)?;
                let last_read_seq: i64 = r.get(9)?;
                Ok(ConversationSummary {
                    id: r.get(0)?,
                    kind,
                    title: r.get(2)?,
                    avatar_sha256: r.get(3)?,
                    owner_id: r.get(4)?,
                    last_seq,
                    last_msg_id: r.get(6)?,
                    last_msg_preview: r.get(7)?,
                    last_msg_at: r.get(8)?,
                    last_read_seq,
                    unread_count: (last_seq - last_read_seq).max(0),
                    muted: r.get::<_, i64>(10)? != 0,
                    pinned: r.get::<_, i64>(11)? != 0,
                    pinned_at: r.get(12)?,
                    role,
                    peer: None,
                    peer_remark: None,
                    created_at: r.get(14)?,
                    updated_at: r.get(15)?,
                })
            },
        )
        .optional()
        .map_err(|e| db_err("load conversation summary failed", e))?
        .ok_or_else(|| AppError::forbidden("not a member of this conversation"))?;

    let mut summary = row;
    if summary.kind == ConversationKind::Direct {
        let peer_row: Option<(PublicUser, Option<String>)> = conn
            .query_row(
                "SELECT u.id, u.handle, u.display_name, u.avatar_sha256, u.created_at, u.updated_at,
                        f.remark
                 FROM conv_members cm
                 JOIN users u ON u.id = cm.user_id
                 LEFT JOIN friendships f ON f.user_id = ?2 AND f.peer_id = u.id
                 WHERE cm.conv_id = ?1 AND cm.user_id != ?2
                 LIMIT 1",
                params![conv_id, user_id],
                |r| Ok((map_public_user(r, 0)?, r.get(6)?)),
            )
            .optional()
            .map_err(|e| db_err("load direct peer failed", e))?;
        if let Some((peer, remark)) = peer_row {
            summary.peer = Some(peer);
            summary.peer_remark = remark;
        }
    }

    Ok(summary)
}

fn list_conv_member_ids(conn: &Connection, conv_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT user_id FROM conv_members WHERE conv_id = ?1 ORDER BY joined_at ASC")
        .map_err(|e| db_err("prepare member ids failed", e))?;
    let rows = stmt
        .query_map(params![conv_id], |r| r.get::<_, String>(0))
        .map_err(|e| db_err("query member ids failed", e))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| db_err("read member id failed", e))?);
    }
    Ok(out)
}

fn insert_system_message_in_tx(
    tx: &Transaction<'_>,
    conv_id: &str,
    actor_id: &str,
    text: String,
    now_ms: i64,
    extra_fanout_users: &[String],
) -> AppResult<(Message, Vec<(String, i64)>)> {
    let conv_seq: i64 = tx
        .query_row(
            "UPDATE conversations SET last_seq = last_seq + 1 WHERE id = ?1 RETURNING last_seq",
            params![conv_id],
            |row| row.get(0),
        )
        .map_err(|e| db_err("bump conv last_seq failed", e))?;

    let msg_id = new_id();
    let client_msg_id = format!("sys:{msg_id}");
    let preview = make_message_preview(MessageType::System, &text, None, false);

    tx.execute(
        "INSERT INTO messages (
             id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
             media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
             cipher_suite, recalled_at, recalled_by, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, 'system', ?6, NULL, NULL, NULL, NULL, ?7, NULL, NULL, ?8)",
        params![
            msg_id,
            conv_id,
            conv_seq,
            actor_id,
            client_msg_id,
            text,
            CIPHER_SUITE_TLS_ONLY as i64,
            now_ms
        ],
    )
    .map_err(|e| db_err("insert system message failed", e))?;

    tx.execute(
        "UPDATE conversations
         SET last_msg_id = ?1, last_msg_preview = ?2, last_msg_at = ?3, updated_at = ?3
         WHERE id = ?4",
        params![msg_id, preview, now_ms, conv_id],
    )
    .map_err(|e| db_err("update conv last_msg failed", e))?;

    let msg = Message {
        id: msg_id,
        conv_id: conv_id.to_string(),
        conv_seq,
        sender_id: actor_id.to_string(),
        client_msg_id,
        msg_type: MessageType::System,
        content: text,
        media_sha256: None,
        media_meta_json: None,
        reply_to_id: None,
        reply_snapshot: None,
        cipher_suite: CIPHER_SUITE_TLS_ONLY,
        recalled_at: None,
        recalled_by: None,
        created_at: now_ms,
    };

    let payload_json = serde_json::to_string(&msg)
        .map_err(|e| AppError::internal(format!("serialize system msg failed: {e}")))?;

    let mut targets = list_conv_member_ids(tx, conv_id)?;
    for extra in extra_fanout_users {
        if !targets.contains(extra) {
            targets.push(extra.clone());
        }
    }

    let mut fanout = Vec::with_capacity(targets.len());
    for uid in targets {
        let seq = emit_sync_event(tx, &uid, "message_new", Some(conv_id), &payload_json, now_ms)?;
        fanout.push((uid, seq));
    }

    Ok((msg, fanout))
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            c => out.push(c),
        }
    }
    out
}

/// Convert free-form user input into a safe SQLite FTS5 MATCH query string.
/// Each whitespace-separated term is double-quoted with internal quotes escaped,
/// eliminating syntax errors from punctuation or FTS5 operators (`OR`, `NOT`, `-`, `*`, etc.).
fn build_fts_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

// ---------------------------------------------------------------------------
// Users Search
// ---------------------------------------------------------------------------

pub(crate) fn search_users(
    conn: &Connection,
    query: &str,
    exclude_user_id: &str,
    limit: usize,
) -> AppResult<Vec<PublicUser>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = format!("%{}%", escape_like(&trimmed.to_ascii_lowercase()));
    let mut stmt = conn
        .prepare(
            "SELECT id, handle, display_name, avatar_sha256, created_at, updated_at
             FROM users
             WHERE id != ?1
               AND (LOWER(handle) LIKE ?2 ESCAPE '\\' OR LOWER(display_name) LIKE ?2 ESCAPE '\\')
             ORDER BY handle ASC
             LIMIT ?3",
        )
        .map_err(|e| db_err("prepare search users failed", e))?;
    let rows = stmt
        .query_map(params![exclude_user_id, pattern, limit as i64], |r| {
            map_public_user(r, 0)
        })
        .map_err(|e| db_err("query search users failed", e))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| db_err("read search user row failed", e))?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Friendships
// ---------------------------------------------------------------------------

fn load_friend_entry(
    conn: &Connection,
    user_id: &str,
    peer_id: &str,
) -> AppResult<Option<FriendEntry>> {
    conn.query_row(
        "SELECT u.id, u.handle, u.display_name, u.avatar_sha256, u.created_at, u.updated_at,
                f.status, f.remark, f.created_at, f.updated_at
         FROM friendships f
         JOIN users u ON u.id = f.peer_id
         WHERE f.user_id = ?1 AND f.peer_id = ?2",
        params![user_id, peer_id],
        |r| {
            let status_raw: String = r.get(6)?;
            let status = FriendshipStatus::parse(&status_raw).unwrap_or(FriendshipStatus::PendingOut);
            Ok(FriendEntry {
                peer: map_public_user(r, 0)?,
                status,
                remark: r.get(7)?,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        },
    )
    .optional()
    .map_err(|e| db_err("load friend entry failed", e))
}

pub(crate) fn list_friends(conn: &Connection, user_id: &str) -> AppResult<FriendsOverview> {
    let mut stmt = conn
        .prepare(
            "SELECT u.id, u.handle, u.display_name, u.avatar_sha256, u.created_at, u.updated_at,
                    f.status, f.remark, f.created_at, f.updated_at
             FROM friendships f
             JOIN users u ON u.id = f.peer_id
             WHERE f.user_id = ?1
             ORDER BY LOWER(COALESCE(f.remark, u.display_name)) ASC, u.handle ASC",
        )
        .map_err(|e| db_err("prepare list friends failed", e))?;

    let rows = stmt
        .query_map(params![user_id], |r| {
            let status_raw: String = r.get(6)?;
            let status = FriendshipStatus::parse(&status_raw).unwrap_or(FriendshipStatus::Accepted);
            Ok(FriendEntry {
                peer: map_public_user(r, 0)?,
                status,
                remark: r.get(7)?,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        })
        .map_err(|e| db_err("query list friends failed", e))?;

    let mut accepted = Vec::new();
    let mut pending_in = Vec::new();
    let mut pending_out = Vec::new();
    for r in rows {
        let entry = r.map_err(|e| db_err("read friend row failed", e))?;
        match entry.status {
            FriendshipStatus::Accepted => accepted.push(entry),
            FriendshipStatus::PendingIn => pending_in.push(entry),
            FriendshipStatus::PendingOut => pending_out.push(entry),
            FriendshipStatus::Blocked => {}
        }
    }

    Ok(FriendsOverview {
        accepted,
        pending_in,
        pending_out,
    })
}

pub(crate) fn request_friend(
    conn: &mut Connection,
    user_id: &str,
    peer_id: &str,
    now_ms: i64,
) -> AppResult<FriendshipMutation> {
    if user_id == peer_id {
        return Err(AppError::validation("cannot send a friend request to yourself"));
    }

    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin request_friend tx failed", e))?;
    let _peer = load_public_user(&tx, peer_id)?;

    let existing: Option<String> = tx
        .query_row(
            "SELECT status FROM friendships WHERE user_id = ?1 AND peer_id = ?2",
            params![user_id, peer_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("check existing friendship failed", e))?;

    let mut fanout = Vec::new();
    match existing.as_deref() {
        Some("accepted") => {
            return Err(AppError::conflict("already_friends", "users are already friends"));
        }
        Some("pending_out") => {
            let entry = load_friend_entry(&tx, user_id, peer_id)?;
            tx.commit().map_err(|e| db_err("commit tx failed", e))?;
            return Ok(FriendshipMutation { entry, fanout });
        }
        Some("pending_in") => {
            // Mutual request: auto-accept both sides.
            tx.execute(
                "UPDATE friendships SET status = 'accepted', updated_at = ?3
                 WHERE (user_id = ?1 AND peer_id = ?2) OR (user_id = ?2 AND peer_id = ?1)",
                params![user_id, peer_id, now_ms],
            )
            .map_err(|e| db_err("auto accept friendship failed", e))?;

            let payload_self = json!({ "peer_id": peer_id, "status": "accepted" }).to_string();
            let payload_peer = json!({ "peer_id": user_id, "status": "accepted" }).to_string();
            fanout.push((
                user_id.to_string(),
                emit_sync_event(&tx, user_id, "friendship_update", None, &payload_self, now_ms)?,
            ));
            fanout.push((
                peer_id.to_string(),
                emit_sync_event(&tx, peer_id, "friendship_update", None, &payload_peer, now_ms)?,
            ));
        }
        _ => {
            tx.execute(
                "INSERT INTO friendships (user_id, peer_id, status, remark, created_at, updated_at)
                 VALUES (?1, ?2, 'pending_out', NULL, ?3, ?3)
                 ON CONFLICT(user_id, peer_id) DO UPDATE SET status = 'pending_out', updated_at = ?3",
                params![user_id, peer_id, now_ms],
            )
            .map_err(|e| db_err("insert outgoing friendship failed", e))?;
            tx.execute(
                "INSERT INTO friendships (user_id, peer_id, status, remark, created_at, updated_at)
                 VALUES (?1, ?2, 'pending_in', NULL, ?3, ?3)
                 ON CONFLICT(user_id, peer_id) DO UPDATE SET status = 'pending_in', updated_at = ?3",
                params![peer_id, user_id, now_ms],
            )
            .map_err(|e| db_err("insert incoming friendship failed", e))?;

            let payload_self = json!({ "peer_id": peer_id, "status": "pending_out" }).to_string();
            let payload_peer = json!({ "peer_id": user_id, "status": "pending_in" }).to_string();
            fanout.push((
                user_id.to_string(),
                emit_sync_event(&tx, user_id, "friendship_update", None, &payload_self, now_ms)?,
            ));
            fanout.push((
                peer_id.to_string(),
                emit_sync_event(&tx, peer_id, "friendship_update", None, &payload_peer, now_ms)?,
            ));
        }
    }

    let entry = load_friend_entry(&tx, user_id, peer_id)?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(FriendshipMutation { entry, fanout })
}

pub(crate) fn accept_friend(
    conn: &mut Connection,
    user_id: &str,
    peer_id: &str,
    now_ms: i64,
) -> AppResult<FriendshipMutation> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin accept_friend tx failed", e))?;

    let status: Option<String> = tx
        .query_row(
            "SELECT status FROM friendships WHERE user_id = ?1 AND peer_id = ?2",
            params![user_id, peer_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("query friendship status failed", e))?;

    match status.as_deref() {
        Some("pending_in") => {}
        Some("accepted") => {
            let entry = load_friend_entry(&tx, user_id, peer_id)?;
            tx.commit().map_err(|e| db_err("commit tx failed", e))?;
            return Ok(FriendshipMutation {
                entry,
                fanout: Vec::new(),
            });
        }
        _ => {
            return Err(AppError::not_found("no pending friend request from this user"));
        }
    }

    tx.execute(
        "UPDATE friendships SET status = 'accepted', updated_at = ?3
         WHERE (user_id = ?1 AND peer_id = ?2) OR (user_id = ?2 AND peer_id = ?1)",
        params![user_id, peer_id, now_ms],
    )
    .map_err(|e| db_err("accept friendship failed", e))?;

    let payload_self = json!({ "peer_id": peer_id, "status": "accepted" }).to_string();
    let payload_peer = json!({ "peer_id": user_id, "status": "accepted" }).to_string();
    let fanout = vec![
        (
            user_id.to_string(),
            emit_sync_event(&tx, user_id, "friendship_update", None, &payload_self, now_ms)?,
        ),
        (
            peer_id.to_string(),
            emit_sync_event(&tx, peer_id, "friendship_update", None, &payload_peer, now_ms)?,
        ),
    ];

    let entry = load_friend_entry(&tx, user_id, peer_id)?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(FriendshipMutation { entry, fanout })
}

pub(crate) fn remove_friend(
    conn: &mut Connection,
    user_id: &str,
    peer_id: &str,
    now_ms: i64,
) -> AppResult<FriendshipMutation> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin remove_friend tx failed", e))?;

    let deleted = tx
        .execute(
            "DELETE FROM friendships
             WHERE (user_id = ?1 AND peer_id = ?2) OR (user_id = ?2 AND peer_id = ?1)",
            params![user_id, peer_id],
        )
        .map_err(|e| db_err("delete friendship failed", e))?;

    if deleted == 0 {
        return Err(AppError::not_found("friendship not found"));
    }

    let payload_self = json!({ "peer_id": peer_id, "status": "removed" }).to_string();
    let payload_peer = json!({ "peer_id": user_id, "status": "removed" }).to_string();
    let fanout = vec![
        (
            user_id.to_string(),
            emit_sync_event(&tx, user_id, "friendship_update", None, &payload_self, now_ms)?,
        ),
        (
            peer_id.to_string(),
            emit_sync_event(&tx, peer_id, "friendship_update", None, &payload_peer, now_ms)?,
        ),
    ];

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(FriendshipMutation {
        entry: None,
        fanout,
    })
}

pub(crate) fn update_friend_remark(
    conn: &mut Connection,
    user_id: &str,
    peer_id: &str,
    remark: Option<String>,
    now_ms: i64,
) -> AppResult<(FriendEntry, Vec<(String, i64)>)> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin update_friend_remark tx failed", e))?;

    let changed = tx
        .execute(
            "UPDATE friendships SET remark = ?3, updated_at = ?4
             WHERE user_id = ?1 AND peer_id = ?2 AND status = 'accepted'",
            params![user_id, peer_id, remark, now_ms],
        )
        .map_err(|e| db_err("update friend remark failed", e))?;

    if changed == 0 {
        return Err(AppError::not_found("accepted friendship not found"));
    }

    let payload = json!({
        "peer_id": peer_id,
        "status": "accepted",
        "remark": remark,
    })
    .to_string();
    let seq = emit_sync_event(&tx, user_id, "friendship_update", None, &payload, now_ms)?;
    let entry = load_friend_entry(&tx, user_id, peer_id)?
        .ok_or_else(|| AppError::not_found("friendship not found"))?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;

    Ok((entry, vec![(user_id.to_string(), seq)]))
}

// ---------------------------------------------------------------------------
// Conversations & Members
// ---------------------------------------------------------------------------

pub(crate) fn list_conversations(
    conn: &Connection,
    user_id: &str,
    limit: usize,
    cursor: Option<(bool, i64, String)>,
) -> AppResult<ConversationListPage> {
    let user_sync_seq = get_user_next_sync_seq(conn, user_id)?;
    let fetch_limit = (limit + 1) as i64;

    let mut rows_meta: Vec<(String, bool, i64)> = Vec::new();
    if let Some((cur_pinned, cur_ts, cur_id)) = cursor {
        let cur_p = if cur_pinned { 1i64 } else { 0i64 };
        let mut stmt = conn
            .prepare(
                "SELECT c.id, cm.pinned, COALESCE(c.last_msg_at, c.created_at) AS sort_ts
                 FROM conv_members cm
                 JOIN conversations c ON c.id = cm.conv_id
                 WHERE cm.user_id = ?1
                   AND (
                       cm.pinned < ?2
                       OR (cm.pinned = ?2 AND COALESCE(c.last_msg_at, c.created_at) < ?3)
                       OR (cm.pinned = ?2 AND COALESCE(c.last_msg_at, c.created_at) = ?3 AND c.id < ?4)
                   )
                 ORDER BY cm.pinned DESC, sort_ts DESC, c.id DESC
                 LIMIT ?5",
            )
            .map_err(|e| db_err("prepare paged conversations failed", e))?;
        let mapped = stmt
            .query_map(params![user_id, cur_p, cur_ts, cur_id, fetch_limit], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?))
            })
            .map_err(|e| db_err("query paged conversations failed", e))?;
        for r in mapped {
            rows_meta.push(r.map_err(|e| db_err("read conv meta failed", e))?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT c.id, cm.pinned, COALESCE(c.last_msg_at, c.created_at) AS sort_ts
                 FROM conv_members cm
                 JOIN conversations c ON c.id = cm.conv_id
                 WHERE cm.user_id = ?1
                 ORDER BY cm.pinned DESC, sort_ts DESC, c.id DESC
                 LIMIT ?2",
            )
            .map_err(|e| db_err("prepare conversations failed", e))?;
        let mapped = stmt
            .query_map(params![user_id, fetch_limit], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?))
            })
            .map_err(|e| db_err("query conversations failed", e))?;
        for r in mapped {
            rows_meta.push(r.map_err(|e| db_err("read conv meta failed", e))?);
        }
    }

    let has_more = rows_meta.len() > limit;
    if has_more {
        rows_meta.truncate(limit);
    }

    let next_cursor = if has_more {
        rows_meta
            .last()
            .map(|(id, pinned, sort_ts)| format!("{}:{}:{}", if *pinned { 1 } else { 0 }, sort_ts, id))
    } else {
        None
    };

    let mut conversations = Vec::with_capacity(rows_meta.len());
    for (conv_id, _, _) in rows_meta {
        conversations.push(load_conv_summary_for_user(conn, &conv_id, user_id)?);
    }

    Ok(ConversationListPage {
        conversations,
        next_cursor,
        user_sync_seq,
    })
}

pub(crate) fn get_or_create_direct_conversation(
    conn: &mut Connection,
    user_id: &str,
    peer_id: &str,
    now_ms: i64,
) -> AppResult<ConversationMutation> {
    if user_id == peer_id {
        return Err(AppError::validation(
            "cannot create a direct conversation with yourself",
        ));
    }
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin direct conv tx failed", e))?;
    let _peer = load_public_user(&tx, peer_id)?;

    let direct_key = make_direct_key(user_id, peer_id);
    let existing_id: Option<String> = tx
        .query_row(
            "SELECT id FROM conversations WHERE direct_key = ?1",
            params![direct_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("check direct_key failed", e))?;

    if let Some(conv_id) = existing_id {
        let summary = load_conv_summary_for_user(&tx, &conv_id, user_id)?;
        tx.commit().map_err(|e| db_err("commit tx failed", e))?;
        return Ok(ConversationMutation {
            conversation: summary,
            created: false,
            system_message: None,
            fanout: Vec::new(),
        });
    }

    let conv_id = new_id();
    tx.execute(
        "INSERT INTO conversations (
             id, kind, direct_key, title, avatar_sha256, owner_id,
             last_seq, last_msg_id, last_msg_preview, last_msg_at, created_at, updated_at
         ) VALUES (?1, 'direct', ?2, NULL, NULL, NULL, 0, NULL, NULL, NULL, ?3, ?3)",
        params![conv_id, direct_key, now_ms],
    )
    .map_err(|e| db_err("insert direct conversation failed", e))?;

    tx.execute(
        "INSERT INTO conv_members (conv_id, user_id, role, last_read_seq, muted, pinned, pinned_at, joined_at)
         VALUES (?1, ?2, 'member', 0, 0, 0, NULL, ?3)",
        params![conv_id, user_id, now_ms],
    )
    .map_err(|e| db_err("insert direct member 1 failed", e))?;

    tx.execute(
        "INSERT INTO conv_members (conv_id, user_id, role, last_read_seq, muted, pinned, pinned_at, joined_at)
         VALUES (?1, ?2, 'member', 0, 0, 0, NULL, ?3)",
        params![conv_id, peer_id, now_ms],
    )
    .map_err(|e| db_err("insert direct member 2 failed", e))?;

    let payload = json!({ "conv_id": conv_id, "kind": "direct" }).to_string();
    let fanout = vec![
        (
            user_id.to_string(),
            emit_sync_event(&tx, user_id, "conv_update", Some(&conv_id), &payload, now_ms)?,
        ),
        (
            peer_id.to_string(),
            emit_sync_event(&tx, peer_id, "conv_update", Some(&conv_id), &payload, now_ms)?,
        ),
    ];

    let summary = load_conv_summary_for_user(&tx, &conv_id, user_id)?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;

    Ok(ConversationMutation {
        conversation: summary,
        created: true,
        system_message: None,
        fanout,
    })
}

pub(crate) fn create_group_conversation(
    conn: &mut Connection,
    owner_id: &str,
    title: String,
    member_ids: Vec<String>,
    now_ms: i64,
) -> AppResult<ConversationMutation> {
    let mut seen = HashSet::new();
    seen.insert(owner_id.to_string());
    let mut others = Vec::new();
    for uid in member_ids {
        let trimmed = uid.trim().to_string();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            others.push(trimmed);
        }
    }

    let total_members = 1 + others.len();
    if total_members > MAX_GROUP_MEMBERS {
        return Err(AppError::validation(format!(
            "group conversation cannot exceed {MAX_GROUP_MEMBERS} members"
        )));
    }

    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin create_group tx failed", e))?;

    let owner = load_public_user(&tx, owner_id)?;
    for uid in &others {
        let _ = load_public_user(&tx, uid)?;
    }

    let conv_id = new_id();
    tx.execute(
        "INSERT INTO conversations (
             id, kind, direct_key, title, avatar_sha256, owner_id,
             last_seq, last_msg_id, last_msg_preview, last_msg_at, created_at, updated_at
         ) VALUES (?1, 'group', NULL, ?2, NULL, ?3, 0, NULL, NULL, NULL, ?4, ?4)",
        params![conv_id, title, owner_id, now_ms],
    )
    .map_err(|e| db_err("insert group conversation failed", e))?;

    tx.execute(
        "INSERT INTO conv_members (conv_id, user_id, role, last_read_seq, muted, pinned, pinned_at, joined_at)
         VALUES (?1, ?2, 'owner', 0, 0, 0, NULL, ?3)",
        params![conv_id, owner_id, now_ms],
    )
    .map_err(|e| db_err("insert group owner failed", e))?;

    for uid in &others {
        tx.execute(
            "INSERT INTO conv_members (conv_id, user_id, role, last_read_seq, muted, pinned, pinned_at, joined_at)
             VALUES (?1, ?2, 'member', 0, 0, 0, NULL, ?3)",
            params![conv_id, uid, now_ms],
        )
        .map_err(|e| db_err("insert group member failed", e))?;
    }

    let sys_text = format!("{} 创建了群聊「{}」", owner.display_name, title);
    let (sys_msg, mut fanout) =
        insert_system_message_in_tx(&tx, &conv_id, owner_id, sys_text, now_ms, &[])?;

    // Owner has read the creation notice they triggered.
    tx.execute(
        "UPDATE conv_members SET last_read_seq = ?1 WHERE conv_id = ?2 AND user_id = ?3",
        params![sys_msg.conv_seq, conv_id, owner_id],
    )
    .map_err(|e| db_err("advance owner read seq failed", e))?;

    let conv_payload = json!({
        "conv_id": conv_id,
        "kind": "group",
        "title": title,
    })
    .to_string();
    let all_members = list_conv_member_ids(&tx, &conv_id)?;
    for uid in all_members {
        let seq = emit_sync_event(&tx, &uid, "conv_update", Some(&conv_id), &conv_payload, now_ms)?;
        fanout.push((uid, seq));
    }

    let summary = load_conv_summary_for_user(&tx, &conv_id, owner_id)?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;

    Ok(ConversationMutation {
        conversation: summary,
        created: true,
        system_message: Some(sys_msg),
        fanout,
    })
}

pub(crate) fn get_conversation_detail(
    conn: &Connection,
    user_id: &str,
    conv_id: &str,
) -> AppResult<ConversationDetail> {
    let _ = check_membership(conn, conv_id, user_id)?;
    let conversation = load_conv_summary_for_user(conn, conv_id, user_id)?;

    let mut stmt = conn
        .prepare(
            "SELECT u.id, u.handle, u.display_name, u.avatar_sha256, u.created_at, u.updated_at,
                    cm.role, cm.last_read_seq, cm.muted, cm.pinned, cm.pinned_at, cm.joined_at
             FROM conv_members cm
             JOIN users u ON u.id = cm.user_id
             WHERE cm.conv_id = ?1
             ORDER BY CASE cm.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END, cm.joined_at ASC",
        )
        .map_err(|e| db_err("prepare conv members failed", e))?;

    let rows = stmt
        .query_map(params![conv_id], |r| {
            let role_raw: String = r.get(6)?;
            let role = MemberRole::parse(&role_raw).unwrap_or(MemberRole::Member);
            Ok(ConvMemberInfo {
                user: map_public_user(r, 0)?,
                role,
                last_read_seq: r.get(7)?,
                muted: r.get::<_, i64>(8)? != 0,
                pinned: r.get::<_, i64>(9)? != 0,
                pinned_at: r.get(10)?,
                joined_at: r.get(11)?,
            })
        })
        .map_err(|e| db_err("query conv members failed", e))?;

    let mut members = Vec::new();
    for r in rows {
        members.push(r.map_err(|e| db_err("read member row failed", e))?);
    }

    Ok(ConversationDetail {
        conversation,
        members,
    })
}

pub(crate) fn update_conversation(
    conn: &mut Connection,
    user_id: &str,
    conv_id: &str,
    title: Option<String>,
    avatar_sha256: Option<Option<String>>,
    now_ms: i64,
) -> AppResult<ConversationMutation> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin update_conversation tx failed", e))?;
    let (kind, role, _, _) = check_membership(&tx, conv_id, user_id)?;
    if kind != ConversationKind::Group {
        return Err(AppError::validation(
            "only group conversations can be updated",
        ));
    }
    if !role.is_privileged() {
        return Err(AppError::forbidden(
            "only group owner or admin can update group metadata",
        ));
    }

    let actor = load_public_user(&tx, user_id)?;
    let renamed_to = title.clone();
    if let Some(ref t) = title {
        tx.execute(
            "UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![t, now_ms, conv_id],
        )
        .map_err(|e| db_err("update conv title failed", e))?;
    }
    if let Some(ref av) = avatar_sha256 {
        if let Some(ref sha) = av {
            ensure_inline_safe_image(&tx, sha, user_id)?;
        }
        tx.execute(
            "UPDATE conversations SET avatar_sha256 = ?1, updated_at = ?2 WHERE id = ?3",
            params![av, now_ms, conv_id],
        )
        .map_err(|e| db_err("update conv avatar failed", e))?;
    }

    let mut sys_msg_out = None;
    let mut fanout = Vec::new();
    if let Some(new_title) = renamed_to {
        let sys_text = format!("{} 将群名修改为「{}」", actor.display_name, new_title);
        let (msg, msg_fanout) =
            insert_system_message_in_tx(&tx, conv_id, user_id, sys_text, now_ms, &[])?;
        sys_msg_out = Some(msg);
        fanout.extend(msg_fanout);
    }

    let payload = json!({
        "conv_id": conv_id,
        "title": title,
    })
    .to_string();
    for uid in list_conv_member_ids(&tx, conv_id)? {
        let seq = emit_sync_event(&tx, &uid, "conv_update", Some(conv_id), &payload, now_ms)?;
        fanout.push((uid, seq));
    }

    let summary = load_conv_summary_for_user(&tx, conv_id, user_id)?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;

    Ok(ConversationMutation {
        conversation: summary,
        created: false,
        system_message: sys_msg_out,
        fanout,
    })
}

pub(crate) fn update_conversation_preferences(
    conn: &mut Connection,
    user_id: &str,
    conv_id: &str,
    muted: Option<bool>,
    pinned: Option<bool>,
    now_ms: i64,
) -> AppResult<ConversationMutation> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin update_preferences tx failed", e))?;
    let _ = check_membership(&tx, conv_id, user_id)?;

    if let Some(m) = muted {
        tx.execute(
            "UPDATE conv_members SET muted = ?1 WHERE conv_id = ?2 AND user_id = ?3",
            params![if m { 1i64 } else { 0i64 }, conv_id, user_id],
        )
        .map_err(|e| db_err("update muted failed", e))?;
    }
    if let Some(p) = pinned {
        let pinned_at = if p { Some(now_ms) } else { None };
        tx.execute(
            "UPDATE conv_members SET pinned = ?1, pinned_at = ?2 WHERE conv_id = ?3 AND user_id = ?4",
            params![if p { 1i64 } else { 0i64 }, pinned_at, conv_id, user_id],
        )
        .map_err(|e| db_err("update pinned failed", e))?;
    }

    let payload = json!({
        "conv_id": conv_id,
        "muted": muted,
        "pinned": pinned,
    })
    .to_string();
    let seq = emit_sync_event(&tx, user_id, "conv_update", Some(conv_id), &payload, now_ms)?;
    let summary = load_conv_summary_for_user(&tx, conv_id, user_id)?;
    tx.commit().map_err(|e| db_err("commit tx failed", e))?;

    Ok(ConversationMutation {
        conversation: summary,
        created: false,
        system_message: None,
        fanout: vec![(user_id.to_string(), seq)],
    })
}

pub(crate) fn add_group_members(
    conn: &mut Connection,
    actor_id: &str,
    conv_id: &str,
    user_ids: Vec<String>,
    now_ms: i64,
) -> AppResult<MemberMutation> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin add_group_members tx failed", e))?;
    let (kind, role, _, _) = check_membership(&tx, conv_id, actor_id)?;
    if kind != ConversationKind::Group {
        return Err(AppError::validation("cannot add members to a direct conversation"));
    }
    if !role.is_privileged() {
        return Err(AppError::forbidden(
            "only group owner or admin can invite members",
        ));
    }

    let current_ids: HashSet<String> = list_conv_member_ids(&tx, conv_id)?.into_iter().collect();
    let mut to_add = Vec::new();
    let mut seen = HashSet::new();
    for uid in user_ids {
        let trimmed = uid.trim().to_string();
        if !trimmed.is_empty() && !current_ids.contains(&trimmed) && seen.insert(trimmed.clone()) {
            to_add.push(trimmed);
        }
    }

    if to_add.is_empty() {
        tx.commit().map_err(|e| db_err("commit tx failed", e))?;
        return Ok(MemberMutation {
            system_message: None,
            affected_user_ids: Vec::new(),
            new_owner_id: None,
            fanout: Vec::new(),
        });
    }

    if current_ids.len() + to_add.len() > MAX_GROUP_MEMBERS {
        return Err(AppError::validation(format!(
            "group conversation cannot exceed {MAX_GROUP_MEMBERS} members"
        )));
    }

    let actor = load_public_user(&tx, actor_id)?;
    let mut added_names = Vec::with_capacity(to_add.len());
    for uid in &to_add {
        let u = load_public_user(&tx, uid)?;
        added_names.push(u.display_name);
        tx.execute(
            "INSERT INTO conv_members (conv_id, user_id, role, last_read_seq, muted, pinned, pinned_at, joined_at)
             VALUES (?1, ?2, 'member', 0, 0, 0, NULL, ?3)",
            params![conv_id, uid, now_ms],
        )
        .map_err(|e| db_err("insert group member failed", e))?;
    }

    let sys_text = format!(
        "{} 邀请了 {} 加入群聊",
        actor.display_name,
        added_names.join("、")
    );
    let (sys_msg, mut fanout) =
        insert_system_message_in_tx(&tx, conv_id, actor_id, sys_text, now_ms, &[])?;

    let payload = json!({
        "conv_id": conv_id,
        "action": "added",
        "user_ids": to_add,
        "actor_id": actor_id,
    })
    .to_string();
    for uid in list_conv_member_ids(&tx, conv_id)? {
        let seq = emit_sync_event(&tx, &uid, "member_update", Some(conv_id), &payload, now_ms)?;
        fanout.push((uid, seq));
    }

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(MemberMutation {
        system_message: Some(sys_msg),
        affected_user_ids: to_add,
        new_owner_id: None,
        fanout,
    })
}

pub(crate) fn remove_group_member(
    conn: &mut Connection,
    actor_id: &str,
    conv_id: &str,
    target_user_id: &str,
    now_ms: i64,
) -> AppResult<MemberMutation> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin remove_group_member tx failed", e))?;
    let (kind, actor_role, _, _) = check_membership(&tx, conv_id, actor_id)?;
    if kind != ConversationKind::Group {
        return Err(AppError::validation(
            "cannot remove members from a direct conversation",
        ));
    }

    let target_role_raw: Option<String> = tx
        .query_row(
            "SELECT role FROM conv_members WHERE conv_id = ?1 AND user_id = ?2",
            params![conv_id, target_user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("load target member role failed", e))?;
    let target_role_raw =
        target_role_raw.ok_or_else(|| AppError::not_found("target user is not in this group"))?;
    let target_role =
        MemberRole::parse(&target_role_raw).ok_or_else(|| AppError::internal("corrupt role"))?;

    let is_self = actor_id == target_user_id;
    if !is_self {
        match (actor_role, target_role) {
            (MemberRole::Owner, _) => {}
            (MemberRole::Admin, MemberRole::Member) => {}
            _ => {
                return Err(AppError::forbidden(
                    "insufficient role to remove this member",
                ));
            }
        }
    }

    let actor = load_public_user(&tx, actor_id)?;
    let target = load_public_user(&tx, target_user_id)?;

    tx.execute(
        "DELETE FROM conv_members WHERE conv_id = ?1 AND user_id = ?2",
        params![conv_id, target_user_id],
    )
    .map_err(|e| db_err("delete conv member failed", e))?;

    let mut new_owner_id = None;
    if target_role == MemberRole::Owner {
        let next_owner: Option<String> = tx
            .query_row(
                "SELECT user_id FROM conv_members
                 WHERE conv_id = ?1
                 ORDER BY CASE role WHEN 'admin' THEN 0 ELSE 1 END, joined_at ASC
                 LIMIT 1",
                params![conv_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| db_err("find successor owner failed", e))?;
        if let Some(ref successor) = next_owner {
            tx.execute(
                "UPDATE conv_members SET role = 'owner' WHERE conv_id = ?1 AND user_id = ?2",
                params![conv_id, successor],
            )
            .map_err(|e| db_err("promote successor owner failed", e))?;
            tx.execute(
                "UPDATE conversations SET owner_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![successor, now_ms, conv_id],
            )
            .map_err(|e| db_err("update conv owner_id failed", e))?;
            new_owner_id = Some(successor.clone());
        } else {
            tx.execute(
                "UPDATE conversations SET owner_id = NULL, updated_at = ?1 WHERE id = ?2",
                params![now_ms, conv_id],
            )
            .map_err(|e| db_err("clear conv owner_id failed", e))?;
        }
    }

    let sys_text = if is_self {
        format!("{} 退出了群聊", target.display_name)
    } else {
        format!("{} 将 {} 移出了群聊", actor.display_name, target.display_name)
    };

    let extra = vec![target_user_id.to_string()];
    let (sys_msg, mut fanout) =
        insert_system_message_in_tx(&tx, conv_id, actor_id, sys_text, now_ms, &extra)?;

    let payload = json!({
        "conv_id": conv_id,
        "action": if is_self { "left" } else { "removed" },
        "user_id": target_user_id,
        "actor_id": actor_id,
        "new_owner_id": new_owner_id,
    })
    .to_string();

    let mut targets = list_conv_member_ids(&tx, conv_id)?;
    targets.push(target_user_id.to_string());
    for uid in targets {
        let seq = emit_sync_event(&tx, &uid, "member_update", Some(conv_id), &payload, now_ms)?;
        fanout.push((uid, seq));
    }

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(MemberMutation {
        system_message: Some(sys_msg),
        affected_user_ids: vec![target_user_id.to_string()],
        new_owner_id,
        fanout,
    })
}

pub(crate) fn update_group_member_role(
    conn: &mut Connection,
    actor_id: &str,
    conv_id: &str,
    target_user_id: &str,
    new_role: MemberRole,
    now_ms: i64,
) -> AppResult<MemberMutation> {
    if new_role == MemberRole::Owner {
        return Err(AppError::validation(
            "role may only be set to 'admin' or 'member'",
        ));
    }
    if actor_id == target_user_id {
        return Err(AppError::validation("owner cannot change their own role"));
    }

    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin update_member_role tx failed", e))?;
    let (kind, actor_role, _, _) = check_membership(&tx, conv_id, actor_id)?;
    if kind != ConversationKind::Group {
        return Err(AppError::validation("direct conversations do not have roles"));
    }
    if actor_role != MemberRole::Owner {
        return Err(AppError::forbidden("only group owner can assign admin roles"));
    }

    let changed = tx
        .execute(
            "UPDATE conv_members SET role = ?1 WHERE conv_id = ?2 AND user_id = ?3",
            params![new_role.as_str(), conv_id, target_user_id],
        )
        .map_err(|e| db_err("update member role failed", e))?;
    if changed == 0 {
        return Err(AppError::not_found("target user is not in this group"));
    }

    let target = load_public_user(&tx, target_user_id)?;
    let sys_text = match new_role {
        MemberRole::Admin => format!("{} 被设为管理员", target.display_name),
        MemberRole::Member => format!("{} 已被取消管理员身份", target.display_name),
        MemberRole::Owner => unreachable!(),
    };
    let (sys_msg, mut fanout) =
        insert_system_message_in_tx(&tx, conv_id, actor_id, sys_text, now_ms, &[])?;

    let payload = json!({
        "conv_id": conv_id,
        "action": "role_changed",
        "user_id": target_user_id,
        "role": new_role.as_str(),
    })
    .to_string();
    for uid in list_conv_member_ids(&tx, conv_id)? {
        let seq = emit_sync_event(&tx, &uid, "member_update", Some(conv_id), &payload, now_ms)?;
        fanout.push((uid, seq));
    }

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(MemberMutation {
        system_message: Some(sys_msg),
        affected_user_ids: vec![target_user_id.to_string()],
        new_owner_id: None,
        fanout,
    })
}

// ---------------------------------------------------------------------------
// Messages, Idempotency, Quotes, Recall, Read Cursors
// ---------------------------------------------------------------------------

pub(crate) fn list_messages(
    conn: &Connection,
    user_id: &str,
    conv_id: &str,
    before_seq: Option<i64>,
    after_seq: Option<i64>,
    limit: usize,
) -> AppResult<(Vec<Message>, bool)> {
    let _ = check_membership(conn, conv_id, user_id)?;
    let fetch_limit = (limit + 1) as i64;

    let mut messages = Vec::new();
    let ascending = after_seq.is_some();

    if let Some(after) = after_seq {
        let mut stmt = conn
            .prepare(
                "SELECT id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
                        media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
                        cipher_suite, recalled_at, recalled_by, created_at
                 FROM messages
                 WHERE conv_id = ?1 AND conv_seq > ?2
                 ORDER BY conv_seq ASC
                 LIMIT ?3",
            )
            .map_err(|e| db_err("prepare list messages after failed", e))?;
        let rows = stmt
            .query_map(params![conv_id, after, fetch_limit], |r| map_message_row(r, 0))
            .map_err(|e| db_err("query messages after failed", e))?;
        for r in rows {
            messages.push(r.map_err(|e| db_err("read msg row failed", e))?);
        }
    } else if let Some(before) = before_seq {
        let mut stmt = conn
            .prepare(
                "SELECT id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
                        media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
                        cipher_suite, recalled_at, recalled_by, created_at
                 FROM messages
                 WHERE conv_id = ?1 AND conv_seq < ?2
                 ORDER BY conv_seq DESC
                 LIMIT ?3",
            )
            .map_err(|e| db_err("prepare list messages before failed", e))?;
        let rows = stmt
            .query_map(params![conv_id, before, fetch_limit], |r| map_message_row(r, 0))
            .map_err(|e| db_err("query messages before failed", e))?;
        for r in rows {
            messages.push(r.map_err(|e| db_err("read msg row failed", e))?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
                        media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
                        cipher_suite, recalled_at, recalled_by, created_at
                 FROM messages
                 WHERE conv_id = ?1
                 ORDER BY conv_seq DESC
                 LIMIT ?2",
            )
            .map_err(|e| db_err("prepare list latest messages failed", e))?;
        let rows = stmt
            .query_map(params![conv_id, fetch_limit], |r| map_message_row(r, 0))
            .map_err(|e| db_err("query latest messages failed", e))?;
        for r in rows {
            messages.push(r.map_err(|e| db_err("read msg row failed", e))?);
        }
    }

    let has_more = messages.len() > limit;
    if has_more {
        messages.truncate(limit);
    }
    if !ascending {
        messages.reverse();
    }

    Ok((messages, has_more))
}

pub(crate) fn send_message(
    conn: &mut Connection,
    input: SendMessageInput,
) -> AppResult<SendMessageOutput> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin send_message tx failed", e))?;

    // 1. Check membership before anything else so non-members cannot probe client_msg_id or conv state.
    let _ = check_membership(&tx, &input.conv_id, &input.sender_id)?;

    // 2. Idempotency check keyed by (sender_id, client_msg_id).
    let existing: Option<Message> = tx
        .query_row(
            "SELECT id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
                    media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
                    cipher_suite, recalled_at, recalled_by, created_at
             FROM messages
             WHERE sender_id = ?1 AND client_msg_id = ?2",
            params![input.sender_id, input.client_msg_id],
            |r| map_message_row(r, 0),
        )
        .optional()
        .map_err(|e| db_err("check idempotency failed", e))?;

    if let Some(msg) = existing {
        if msg.conv_id != input.conv_id {
            return Err(AppError::conflict(
                "client_msg_id_conflict",
                "client_msg_id was already used in a different conversation",
            ));
        }
        let sender_sync_seq = get_user_next_sync_seq(&tx, &input.sender_id)?;
        tx.commit().map_err(|e| db_err("commit tx failed", e))?;
        return Ok(SendMessageOutput {
            message: msg,
            duplicate: true,
            sender_sync_seq,
            fanout: Vec::new(),
        });
    }

    // 2.5 Validate referenced media object exists and caller is authorized to reference it.
    if let Some(ref sha) = input.media_sha256 {
        ensure_media_exists(&tx, sha, &input.sender_id)?;
    }

    // 3. Build embedded Quote Snapshot if replying to an existing message in the SAME conversation.
    let reply_snapshot: Option<QuoteSnapshot> = if let Some(ref reply_id) = input.reply_to_id {
        let quoted: Option<(String, String, String, Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT u.display_name, m.msg_type, m.content, m.media_meta_json, m.recalled_at
                 FROM messages m
                 JOIN users u ON u.id = m.sender_id
                 WHERE m.id = ?1 AND m.conv_id = ?2",
                params![reply_id, input.conv_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| db_err("load quoted message failed", e))?;

        let (sender_name, mt_raw, content, meta_json, recalled_at) = quoted.ok_or_else(|| {
            AppError::not_found("reply_to_id does not exist in this conversation")
        })?;
        let mt = MessageType::parse(&mt_raw).unwrap_or(MessageType::Text);
        let preview = make_message_preview(mt, &content, meta_json.as_deref(), recalled_at.is_some());
        Some(QuoteSnapshot {
            sender_name,
            preview,
            msg_type: mt,
        })
    } else {
        None
    };

    let reply_snapshot_json = reply_snapshot
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| AppError::internal(format!("serialize reply_snapshot failed: {e}")))?;

    // 4. Atomically increment conv_seq.
    let conv_seq: i64 = tx
        .query_row(
            "UPDATE conversations SET last_seq = last_seq + 1 WHERE id = ?1 RETURNING last_seq",
            params![input.conv_id],
            |r| r.get(0),
        )
        .map_err(|e| db_err("bump conv last_seq failed", e))?;

    let msg_id = new_id();
    let preview = make_message_preview(
        input.msg_type,
        &input.content,
        input.media_meta_json.as_deref(),
        false,
    );

    // 5. Insert message row.
    tx.execute(
        "INSERT INTO messages (
             id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
             media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
             cipher_suite, recalled_at, recalled_by, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, NULL, ?13)",
        params![
            msg_id,
            input.conv_id,
            conv_seq,
            input.sender_id,
            input.client_msg_id,
            input.msg_type.as_str(),
            input.content,
            input.media_sha256,
            input.media_meta_json,
            input.reply_to_id,
            reply_snapshot_json,
            CIPHER_SUITE_TLS_ONLY as i64,
            input.created_at,
        ],
    )
    .map_err(|e| db_err("insert message failed", e))?;

    // 6. Sync FTS5 index for text/emoji messages.
    if input.msg_type.is_indexed_in_fts() {
        tx.execute(
            "INSERT INTO messages_fts (content, msg_id, conv_id) VALUES (?1, ?2, ?3)",
            params![input.content, msg_id, input.conv_id],
        )
        .map_err(|e| db_err("insert messages_fts failed", e))?;
    }

    // 7. Update conversation last message metadata + advance sender read cursor.
    tx.execute(
        "UPDATE conversations
         SET last_msg_id = ?1, last_msg_preview = ?2, last_msg_at = ?3, updated_at = ?3
         WHERE id = ?4",
        params![msg_id, preview, input.created_at, input.conv_id],
    )
    .map_err(|e| db_err("update conv last_msg failed", e))?;

    tx.execute(
        "UPDATE conv_members
         SET last_read_seq = MAX(last_read_seq, ?1)
         WHERE conv_id = ?2 AND user_id = ?3",
        params![conv_seq, input.conv_id, input.sender_id],
    )
    .map_err(|e| db_err("advance sender read cursor failed", e))?;

    let message = Message {
        id: msg_id,
        conv_id: input.conv_id.clone(),
        conv_seq,
        sender_id: input.sender_id.clone(),
        client_msg_id: input.client_msg_id,
        msg_type: input.msg_type,
        content: input.content,
        media_sha256: input.media_sha256,
        media_meta_json: input.media_meta_json,
        reply_to_id: input.reply_to_id,
        reply_snapshot,
        cipher_suite: CIPHER_SUITE_TLS_ONLY,
        recalled_at: None,
        recalled_by: None,
        created_at: input.created_at,
    };

    // 8. Fan out user_sync_seq + sync_events to every member.
    let payload_json = serde_json::to_string(&message)
        .map_err(|e| AppError::internal(format!("serialize message failed: {e}")))?;
    let members = list_conv_member_ids(&tx, &input.conv_id)?;
    let mut fanout = Vec::with_capacity(members.len());
    let mut sender_sync_seq = 0i64;
    for uid in members {
        let seq = emit_sync_event(
            &tx,
            &uid,
            "message_new",
            Some(&input.conv_id),
            &payload_json,
            input.created_at,
        )?;
        if uid == input.sender_id {
            sender_sync_seq = seq;
        }
        fanout.push((uid, seq));
    }

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;

    Ok(SendMessageOutput {
        message,
        duplicate: false,
        sender_sync_seq,
        fanout,
    })
}

pub(crate) fn recall_message(
    conn: &mut Connection,
    user_id: &str,
    conv_id: &str,
    msg_id: &str,
    recall_window_sec: i64,
    now_ms: i64,
) -> AppResult<RecallMessageOutput> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin recall_message tx failed", e))?;

    let (kind, role, _, _) = check_membership(&tx, conv_id, user_id)?;

    let mut msg: Message = tx
        .query_row(
            "SELECT id, conv_id, conv_seq, sender_id, client_msg_id, msg_type, content,
                    media_sha256, media_meta_json, reply_to_id, reply_snapshot_json,
                    cipher_suite, recalled_at, recalled_by, created_at
             FROM messages
             WHERE id = ?1 AND conv_id = ?2",
            params![msg_id, conv_id],
            |r| map_message_row(r, 0),
        )
        .optional()
        .map_err(|e| db_err("load message for recall failed", e))?
        .ok_or_else(|| AppError::not_found("message not found"))?;

    if msg.msg_type == MessageType::System {
        return Err(AppError::validation("system messages cannot be recalled"));
    }

    if msg.recalled_at.is_some() {
        tx.commit().map_err(|e| db_err("commit tx failed", e))?;
        return Ok(RecallMessageOutput {
            message: msg,
            already_recalled: true,
            fanout: Vec::new(),
        });
    }

    let is_group_priv = kind == ConversationKind::Group && role.is_privileged();
    let is_sender = msg.sender_id == user_id;
    let window_ms = recall_window_sec.saturating_mul(1000);

    if is_group_priv {
        // Group owner/admin may recall at any time.
    } else if is_sender {
        if now_ms.saturating_sub(msg.created_at) > window_ms {
            return Err(AppError::forbidden(format!(
                "recall window of {recall_window_sec}s has expired"
            )));
        }
    } else {
        return Err(AppError::forbidden(
            "you do not have permission to recall this message",
        ));
    }

    // Turn into Recall Tombstone while keeping conv_seq & any reply_snapshot intact.
    tx.execute(
        "UPDATE messages
         SET content = '', media_sha256 = NULL, media_meta_json = NULL,
             recalled_at = ?1, recalled_by = ?2
         WHERE id = ?3 AND conv_id = ?4",
        params![now_ms, user_id, msg_id, conv_id],
    )
    .map_err(|e| db_err("update message recall tombstone failed", e))?;

    tx.execute(
        "DELETE FROM messages_fts WHERE msg_id = ?1",
        params![msg_id],
    )
    .map_err(|e| db_err("delete recalled message from FTS failed", e))?;

    tx.execute(
        "UPDATE conversations
         SET last_msg_preview = '[消息已撤回]', updated_at = ?1
         WHERE id = ?2 AND last_msg_id = ?3",
        params![now_ms, conv_id, msg_id],
    )
    .map_err(|e| db_err("update conv recall preview failed", e))?;

    msg.content.clear();
    msg.media_sha256 = None;
    msg.media_meta_json = None;
    msg.recalled_at = Some(now_ms);
    msg.recalled_by = Some(user_id.to_string());

    let payload_json = json!({
        "conv_id": conv_id,
        "msg_id": msg.id,
        "conv_seq": msg.conv_seq,
        "recalled_by": user_id,
        "recalled_at": now_ms,
    })
    .to_string();

    let members = list_conv_member_ids(&tx, conv_id)?;
    let mut fanout = Vec::with_capacity(members.len());
    for uid in members {
        let seq = emit_sync_event(&tx, &uid, "message_recall", Some(conv_id), &payload_json, now_ms)?;
        fanout.push((uid, seq));
    }

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(RecallMessageOutput {
        message: msg,
        already_recalled: false,
        fanout,
    })
}

pub(crate) fn mark_conversation_read(
    conn: &mut Connection,
    user_id: &str,
    conv_id: &str,
    requested_seq: i64,
    now_ms: i64,
) -> AppResult<ReadCursorOutput> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin mark_read tx failed", e))?;
    let (kind, _, conv_last_seq, current_read_seq) = check_membership(&tx, conv_id, user_id)?;

    let target_seq = requested_seq.max(0).min(conv_last_seq);
    if target_seq <= current_read_seq {
        tx.commit().map_err(|e| db_err("commit tx failed", e))?;
        return Ok(ReadCursorOutput {
            conv_id: conv_id.to_string(),
            user_id: user_id.to_string(),
            last_read_seq: current_read_seq,
            advanced: false,
            fanout: Vec::new(),
        });
    }

    tx.execute(
        "UPDATE conv_members SET last_read_seq = ?1 WHERE conv_id = ?2 AND user_id = ?3",
        params![target_seq, conv_id, user_id],
    )
    .map_err(|e| db_err("update last_read_seq failed", e))?;

    let payload_json = json!({
        "conv_id": conv_id,
        "user_id": user_id,
        "last_read_seq": target_seq,
    })
    .to_string();

    let mut targets = vec![user_id.to_string()];
    if kind == ConversationKind::Direct {
        for uid in list_conv_member_ids(&tx, conv_id)? {
            if uid != user_id {
                targets.push(uid);
            }
        }
    }

    let mut fanout = Vec::with_capacity(targets.len());
    for uid in targets {
        let seq = emit_sync_event(&tx, &uid, "read_receipt", Some(conv_id), &payload_json, now_ms)?;
        fanout.push((uid, seq));
    }

    tx.commit().map_err(|e| db_err("commit tx failed", e))?;
    Ok(ReadCursorOutput {
        conv_id: conv_id.to_string(),
        user_id: user_id.to_string(),
        last_read_seq: target_seq,
        advanced: true,
        fanout,
    })
}

// ---------------------------------------------------------------------------
// Dual-Sequence Sync & Retention Prune
// ---------------------------------------------------------------------------

pub(crate) fn sync_diff(
    conn: &Connection,
    user_id: &str,
    after_seq: i64,
    limit: usize,
) -> AppResult<SyncDiffResult> {
    let latest_seq = get_user_next_sync_seq(conn, user_id)?;
    if after_seq < 0 || after_seq > latest_seq {
        return Ok(SyncDiffResult {
            events: Vec::new(),
            latest_seq,
            has_more: false,
            reset_required: true,
        });
    }

    if after_seq == latest_seq {
        return Ok(SyncDiffResult {
            events: Vec::new(),
            latest_seq,
            has_more: false,
            reset_required: false,
        });
    }

    let min_retained: Option<i64> = conn
        .query_row(
            "SELECT MIN(user_sync_seq) FROM sync_events WHERE user_id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .map_err(|e| db_err("query min retained sync seq failed", e))?;

    match min_retained {
        None => {
            return Ok(SyncDiffResult {
                events: Vec::new(),
                latest_seq,
                has_more: false,
                reset_required: true,
            });
        }
        Some(min_seq) if min_seq > after_seq + 1 => {
            return Ok(SyncDiffResult {
                events: Vec::new(),
                latest_seq,
                has_more: false,
                reset_required: true,
            });
        }
        _ => {}
    }

    let fetch_limit = (limit + 1) as i64;
    let mut stmt = conn
        .prepare(
            "SELECT user_sync_seq, event_type, conv_id, payload_json, created_at
             FROM sync_events
             WHERE user_id = ?1 AND user_sync_seq > ?2
             ORDER BY user_sync_seq ASC
             LIMIT ?3",
        )
        .map_err(|e| db_err("prepare sync_diff failed", e))?;

    let rows = stmt
        .query_map(params![user_id, after_seq, fetch_limit], |r| {
            Ok(SyncEvent {
                user_sync_seq: r.get(0)?,
                event_type: r.get(1)?,
                conv_id: r.get(2)?,
                payload_json: r.get(3)?,
                created_at: r.get(4)?,
            })
        })
        .map_err(|e| db_err("query sync_diff failed", e))?;

    let mut events = Vec::new();
    for r in rows {
        events.push(r.map_err(|e| db_err("read sync_event row failed", e))?);
    }

    let has_more = events.len() > limit;
    if has_more {
        events.truncate(limit);
    }

    Ok(SyncDiffResult {
        events,
        latest_seq,
        has_more,
        reset_required: false,
    })
}

pub(crate) fn prune_sync_events(
    conn: &mut Connection,
    now_ms: i64,
    retention_days: i64,
    max_events_per_user: i64,
) -> AppResult<usize> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin prune_sync_events tx failed", e))?;

    let mut pruned = 0usize;
    let cutoff_ms = now_ms.saturating_sub(retention_days.saturating_mul(86_400_000));
    pruned += tx
        .execute(
            "DELETE FROM sync_events WHERE created_at < ?1",
            params![cutoff_ms],
        )
        .map_err(|e| db_err("prune sync_events by age failed", e))?;

    if max_events_per_user > 0 {
        let mut users_over = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT user_id FROM sync_events
                     GROUP BY user_id
                     HAVING COUNT(*) > ?1",
                )
                .map_err(|e| db_err("prepare prune users query failed", e))?;
            let rows = stmt
                .query_map(params![max_events_per_user], |r| r.get::<_, String>(0))
                .map_err(|e| db_err("query over-cap users failed", e))?;
            for r in rows {
                users_over.push(r.map_err(|e| db_err("read over-cap user failed", e))?);
            }
        }

        for uid in users_over {
            // Find the sequence threshold for the N-th newest event and delete strictly older ones.
            let threshold: Option<i64> = tx
                .query_row(
                    "SELECT user_sync_seq FROM sync_events
                     WHERE user_id = ?1
                     ORDER BY user_sync_seq DESC
                     LIMIT 1 OFFSET ?2",
                    params![uid, max_events_per_user - 1],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| db_err("query prune threshold failed", e))?;
            if let Some(min_keep_seq) = threshold {
                pruned += tx
                    .execute(
                        "DELETE FROM sync_events WHERE user_id = ?1 AND user_sync_seq < ?2",
                        params![uid, min_keep_seq],
                    )
                    .map_err(|e| db_err("prune sync_events by count failed", e))?;
            }
        }
    }

    tx.commit().map_err(|e| db_err("commit prune tx failed", e))?;
    Ok(pruned)
}

// ---------------------------------------------------------------------------
// Scoped FTS5 Search
// ---------------------------------------------------------------------------

pub(crate) fn search_messages(
    conn: &Connection,
    user_id: &str,
    query: &str,
    conv_id: Option<&str>,
    limit: usize,
) -> AppResult<Vec<SearchMessageHit>> {
    if let Some(cid) = conv_id {
        let _ = check_membership(conn, cid, user_id)?;
    }

    let Some(fts_query) = build_fts_query(query) else {
        return Ok(Vec::new());
    };

    let sql = if conv_id.is_some() {
        "SELECT m.id, m.conv_id, m.conv_seq, m.sender_id, m.client_msg_id, m.msg_type, m.content,
                m.media_sha256, m.media_meta_json, m.reply_to_id, m.reply_snapshot_json,
                m.cipher_suite, m.recalled_at, m.recalled_by, m.created_at,
                u.display_name, c.kind, c.title
         FROM messages_fts
         JOIN messages m ON m.id = messages_fts.msg_id
         JOIN conv_members cm ON cm.conv_id = m.conv_id AND cm.user_id = ?1
         JOIN conversations c ON c.id = m.conv_id
         JOIN users u ON u.id = m.sender_id
         WHERE messages_fts MATCH ?2
           AND m.conv_id = ?3
           AND m.recalled_at IS NULL
         ORDER BY m.created_at DESC
         LIMIT ?4"
    } else {
        "SELECT m.id, m.conv_id, m.conv_seq, m.sender_id, m.client_msg_id, m.msg_type, m.content,
                m.media_sha256, m.media_meta_json, m.reply_to_id, m.reply_snapshot_json,
                m.cipher_suite, m.recalled_at, m.recalled_by, m.created_at,
                u.display_name, c.kind, c.title
         FROM messages_fts
         JOIN messages m ON m.id = messages_fts.msg_id
         JOIN conv_members cm ON cm.conv_id = m.conv_id AND cm.user_id = ?1
         JOIN conversations c ON c.id = m.conv_id
         JOIN users u ON u.id = m.sender_id
         WHERE messages_fts MATCH ?2
           AND m.recalled_at IS NULL
         ORDER BY m.created_at DESC
         LIMIT ?3"
    };

    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| db_err("prepare search messages failed", e))?;

    let row_mapper = |r: &rusqlite::Row<'_>| {
        let message = map_message_row(r, 0)?;
        let sender_display_name: String = r.get(15)?;
        let kind_raw: String = r.get(16)?;
        let conv_kind = ConversationKind::parse(&kind_raw).unwrap_or(ConversationKind::Direct);
        let conv_title: Option<String> = r.get(17)?;
        Ok(SearchMessageHit {
            message,
            sender_display_name,
            conv_kind,
            conv_title,
        })
    };

    let mut hits = Vec::new();
    if let Some(cid) = conv_id {
        let rows = stmt
            .query_map(params![user_id, fts_query, cid, limit as i64], row_mapper)
            .map_err(|e| db_err("query search messages failed", e))?;
        for r in rows {
            hits.push(r.map_err(|e| db_err("read search hit failed", e))?);
        }
    } else {
        let rows = stmt
            .query_map(params![user_id, fts_query, limit as i64], row_mapper)
            .map_err(|e| db_err("query search messages failed", e))?;
        for r in rows {
            hits.push(r.map_err(|e| db_err("read search hit failed", e))?);
        }
    }

    Ok(hits)
}

// ---------------------------------------------------------------------------
// Realtime hub helpers (read-only peer lookups + profile_update fanout)
// ---------------------------------------------------------------------------

pub(crate) fn list_conv_member_ids_conn(conn: &Connection, conv_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT user_id FROM conv_members WHERE conv_id = ?1")
        .map_err(|e| db_err("prepare member id list failed", e))?;
    let rows = stmt
        .query_map(params![conv_id], |r| r.get::<_, String>(0))
        .map_err(|e| db_err("query member id list failed", e))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| db_err("read member id failed", e))?);
    }
    Ok(out)
}

pub(crate) fn list_friend_and_peer_ids(conn: &Connection, user_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT peer_id FROM (
                 SELECT peer_id FROM friendships WHERE user_id = ?1 AND status = 'accepted'
                 UNION
                 SELECT cm2.user_id AS peer_id
                 FROM conv_members cm1
                 JOIN conv_members cm2 ON cm2.conv_id = cm1.conv_id
                 WHERE cm1.user_id = ?1 AND cm2.user_id != ?1
             )",
        )
        .map_err(|e| db_err("prepare peer ids failed", e))?;
    let rows = stmt
        .query_map(params![user_id], |r| r.get::<_, String>(0))
        .map_err(|e| db_err("query peer ids failed", e))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| db_err("read peer id failed", e))?);
    }
    Ok(out)
}

pub(crate) fn get_sync_events_batch(
    conn: &Connection,
    pairs: &[(String, i64)],
) -> AppResult<Vec<(String, SyncEvent)>> {
    let mut stmt = conn
        .prepare(
            "SELECT user_sync_seq, event_type, conv_id, payload_json, created_at
             FROM sync_events
             WHERE user_id = ?1 AND user_sync_seq = ?2",
        )
        .map_err(|e| db_err("prepare sync event lookup failed", e))?;

    let mut out = Vec::with_capacity(pairs.len());
    for (uid, seq) in pairs {
        let ev = stmt
            .query_row(params![uid, seq], |r| {
                Ok(SyncEvent {
                    user_sync_seq: r.get(0)?,
                    event_type: r.get(1)?,
                    conv_id: r.get(2)?,
                    payload_json: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .optional()
            .map_err(|e| db_err("query sync event failed", e))?;
        if let Some(event) = ev {
            out.push((uid.clone(), event));
        }
    }
    Ok(out)
}

pub(crate) fn emit_profile_update_events(
    tx: &Transaction<'_>,
    user: &renhe_core::User,
    now_ms: i64,
) -> AppResult<Vec<(String, i64)>> {
    let payload = json!({
        "user_id": user.id,
        "handle": user.handle,
        "display_name": user.display_name,
        "avatar_sha256": user.avatar_sha256,
        "updated_at": user.updated_at,
    })
    .to_string();

    let mut targets = vec![user.id.clone()];
    let peers = list_friend_and_peer_ids(tx, &user.id)?;
    targets.extend(peers);

    let mut fanout = Vec::with_capacity(targets.len());
    for uid in targets {
        let seq = emit_sync_event(tx, &uid, "profile_update", None, &payload, now_ms)?;
        fanout.push((uid, seq));
    }
    Ok(fanout)
}

// ---------------------------------------------------------------------------
// Media Objects (migration v3)
// ---------------------------------------------------------------------------

pub(crate) fn run_migration_v3(conn: &mut Connection, now_ms: i64) -> AppResult<()> {
    let applied_v3: Option<i64> = conn
        .query_row(
            "SELECT version FROM schema_migrations WHERE version = 3",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AppError::internal(format!("check migration v3 failed: {e}")))?;

    if applied_v3.is_some() {
        return Ok(());
    }

    let tx = conn
        .transaction()
        .map_err(|e| AppError::internal(format!("begin migration v3 failed: {e}")))?;

    tx.execute_batch(
        "CREATE TABLE media_objects (
             sha256 TEXT PRIMARY KEY,
             size_bytes INTEGER NOT NULL,
             detected_mime TEXT NOT NULL,
             original_ext TEXT,
             is_inline_safe INTEGER NOT NULL DEFAULT 0,
             width INTEGER,
             height INTEGER,
             duration_ms INTEGER,
             storage_key TEXT NOT NULL,
             uploader_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             created_at INTEGER NOT NULL
         );
         CREATE INDEX idx_media_objects_uploader ON media_objects(uploader_id);",
    )
    .map_err(|e| AppError::internal(format!("apply migration v3 failed: {e}")))?;

    tx.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (3, ?1)",
        params![now_ms],
    )
    .map_err(|e| AppError::internal(format!("record migration v3 failed: {e}")))?;

    tx.commit()
        .map_err(|e| AppError::internal(format!("commit migration v3 failed: {e}")))?;

    Ok(())
}

/// Apply schema migration v4 (media_uploaders table for deduplication-safe ACL checks).
pub(crate) fn run_migration_v4(conn: &mut Connection, now_ms: i64) -> AppResult<()> {
    let applied_v4: Option<i64> = conn
        .query_row(
            "SELECT version FROM schema_migrations WHERE version = 4",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AppError::internal(format!("check migration v4 failed: {e}")))?;

    if applied_v4.is_some() {
        return Ok(());
    }

    let tx = conn
        .transaction()
        .map_err(|e| AppError::internal(format!("begin migration v4 failed: {e}")))?;

    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS media_uploaders (
             sha256 TEXT NOT NULL REFERENCES media_objects(sha256) ON DELETE CASCADE,
             user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
             created_at INTEGER NOT NULL,
             PRIMARY KEY (sha256, user_id)
         );
         CREATE INDEX IF NOT EXISTS idx_media_uploaders_user ON media_uploaders(user_id);
         INSERT OR IGNORE INTO media_uploaders (sha256, user_id, created_at)
         SELECT sha256, uploader_id, created_at FROM media_objects;",
    )
    .map_err(|e| AppError::internal(format!("apply migration v4 failed: {e}")))?;

    tx.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (4, ?1)",
        params![now_ms],
    )
    .map_err(|e| AppError::internal(format!("record migration v4 failed: {e}")))?;

    tx.commit()
        .map_err(|e| AppError::internal(format!("commit migration v4 failed: {e}")))?;

    Ok(())
}

fn map_media_object_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaObject> {
    Ok(MediaObject {
        sha256: row.get(0)?,
        size_bytes: row.get::<_, i64>(1)? as u64,
        detected_mime: row.get(2)?,
        original_ext: row.get(3)?,
        is_inline_safe: row.get::<_, i64>(4)? != 0,
        width: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
        height: row.get::<_, Option<i64>>(6)?.map(|v| v as u32),
        duration_ms: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
        storage_key: row.get(8)?,
        uploader_id: row.get(9)?,
        created_at: row.get(10)?,
    })
}

pub(crate) fn get_media_object(conn: &Connection, sha256: &str) -> AppResult<Option<MediaObject>> {
    conn.query_row(
        "SELECT sha256, size_bytes, detected_mime, original_ext, is_inline_safe,
                width, height, duration_ms, storage_key, uploader_id, created_at
         FROM media_objects WHERE sha256 = ?1",
        params![sha256],
        map_media_object_row,
    )
    .optional()
    .map_err(|e| db_err("query media_object failed", e))
}

pub(crate) fn upsert_media_object(
    conn: &mut Connection,
    obj: MediaObject,
) -> AppResult<MediaObject> {
    let tx = conn
        .transaction()
        .map_err(|e| db_err("begin upsert_media_object tx failed", e))?;

    tx.execute(
        "INSERT OR IGNORE INTO media_objects (
             sha256, size_bytes, detected_mime, original_ext, is_inline_safe,
             width, height, duration_ms, storage_key, uploader_id, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            obj.sha256,
            obj.size_bytes as i64,
            obj.detected_mime,
            obj.original_ext,
            if obj.is_inline_safe { 1i64 } else { 0i64 },
            obj.width.map(|v| v as i64),
            obj.height.map(|v| v as i64),
            obj.duration_ms.map(|v| v as i64),
            obj.storage_key,
            obj.uploader_id,
            obj.created_at,
        ],
    )
    .map_err(|e| db_err("insert media_object failed", e))?;

    tx.execute(
        "INSERT OR IGNORE INTO media_uploaders (sha256, user_id, created_at)
         VALUES (?1, ?2, ?3)",
        params![obj.sha256, obj.uploader_id, obj.created_at],
    )
    .map_err(|e| db_err("insert media_uploader failed", e))?;

    let saved = get_media_object(&tx, &obj.sha256)?
        .ok_or_else(|| AppError::internal("media_object missing after insert"))?;
    tx.commit()
        .map_err(|e| db_err("commit upsert_media_object tx failed", e))?;
    Ok(saved)
}

pub(crate) fn record_media_uploader(
    conn: &mut Connection,
    sha256: &str,
    user_id: &str,
    created_at: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO media_uploaders (sha256, user_id, created_at)
         VALUES (?1, ?2, ?3)",
        params![sha256, user_id, created_at],
    )
    .map_err(|e| db_err("record media_uploader failed", e))?;
    Ok(())
}

/// Returns true if `user_id` is authorized to access `sha256`:
/// 1. Original uploader or a subsequent deduplicated uploader who possessed the exact bytes.
/// 2. Member of a conversation containing a non-recalled message referencing `sha256`.
/// 3. Member of a conversation using `sha256` as its group avatar.
/// 4. Self, friend, or co-conversation member of a user using `sha256` as their avatar.
pub(crate) fn can_access_media(conn: &Connection, sha256: &str, user_id: &str) -> AppResult<bool> {
    let allowed: bool = conn
        .query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM media_objects WHERE sha256 = ?1 AND uploader_id = ?2
                 UNION ALL
                 SELECT 1 FROM media_uploaders WHERE sha256 = ?1 AND user_id = ?2
                 UNION ALL
                 SELECT 1 FROM messages m
                 JOIN conv_members cm ON cm.conv_id = m.conv_id
                 WHERE m.media_sha256 = ?1 AND cm.user_id = ?2 AND m.recalled_at IS NULL
                 UNION ALL
                 SELECT 1 FROM conversations c
                 JOIN conv_members cm ON cm.conv_id = c.id
                 WHERE c.avatar_sha256 = ?1 AND cm.user_id = ?2
                 UNION ALL
                 SELECT 1 FROM users u
                 WHERE u.avatar_sha256 = ?1
                   AND (
                       u.id = ?2
                       OR EXISTS (
                           SELECT 1 FROM friendships f
                           WHERE f.user_id = ?2 AND f.peer_id = u.id AND f.status = 'accepted'
                       )
                       OR EXISTS (
                           SELECT 1 FROM conv_members a
                           JOIN conv_members b ON a.conv_id = b.conv_id
                           WHERE a.user_id = ?2 AND b.user_id = u.id
                       )
                   )
             )",
            params![sha256, user_id],
            |row| row.get(0),
        )
        .map_err(|e| db_err("check media ACL failed", e))?;
    Ok(allowed)
}

pub(crate) fn ensure_media_exists(
    conn: &Connection,
    sha256: &str,
    actor_id: &str,
) -> AppResult<MediaObject> {
    let obj = get_media_object(conn, sha256)?
        .ok_or_else(|| AppError::validation("referenced media_sha256 does not exist"))?;
    if !can_access_media(conn, sha256, actor_id)? {
        return Err(AppError::forbidden(
            "you do not have permission to reference this media object",
        ));
    }
    Ok(obj)
}

pub(crate) fn ensure_inline_safe_image(
    conn: &Connection,
    sha256: &str,
    actor_id: &str,
) -> AppResult<MediaObject> {
    let obj = get_media_object(conn, sha256)?
        .ok_or_else(|| AppError::validation("referenced avatar_sha256 does not exist"))?;
    if !can_access_media(conn, sha256, actor_id)? {
        return Err(AppError::forbidden(
            "you do not have permission to use this media object as an avatar",
        ));
    }
    if !obj.is_inline_safe || !obj.detected_mime.starts_with("image/") {
        return Err(AppError::validation(
            "avatar_sha256 must reference an inline-safe raster image",
        ));
    }
    Ok(obj)
}
