use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use renhe_core::{
    now_ms, AppError, AppResult, ConversationDetail, ConversationListPage, ConversationMutation,
    Device, FriendEntry, FriendsOverview, FriendshipMutation, MediaObject, MemberMutation,
    MemberRole, Message, NewUserWithDevice, Platform, PublicUser, ReadCursorOutput,
    RecallMessageOutput, Repo, SearchMessageHit, SendMessageInput, SendMessageOutput,
    SyncDiffResult, SyncEvent, User, WsTicket, REFRESH_TOKEN_TTL_SEC,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use tokio::sync::{mpsc, oneshot, Semaphore};

use crate::db_im;

const WRITER_QUEUE_CAPACITY: usize = 256;
const READ_POOL_SIZE: usize = 4;

type WriteFn = Box<dyn FnOnce(&mut Connection) -> AppResult<()> + Send + 'static>;

struct WriteJob {
    op: WriteFn,
    done: oneshot::Sender<AppResult<()>>,
}

struct ReadPool {
    conns: Mutex<Vec<Connection>>,
    permits: Semaphore,
}

impl ReadPool {
    fn open(path: &Path, size: usize) -> AppResult<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut conns = Vec::with_capacity(size);
        for _ in 0..size {
            let conn = Connection::open_with_flags(path, flags)
                .map_err(|e| AppError::internal(format!("open read sqlite failed: {e}")))?;
            conn.busy_timeout(std::time::Duration::from_millis(5000))
                .map_err(|e| AppError::internal(format!("set busy_timeout failed: {e}")))?;
            conn.execute_batch("PRAGMA foreign_keys = ON;")
                .map_err(|e| AppError::internal(format!("set read pragmas failed: {e}")))?;
            conns.push(conn);
        }
        Ok(Self {
            conns: Mutex::new(conns),
            permits: Semaphore::new(size),
        })
    }

    async fn with_conn<T, F>(&self, f: F) -> AppResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> AppResult<T> + Send + 'static,
    {
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| AppError::internal("read pool closed"))?;
        let conn = self
            .conns
            .lock()
            .expect("read pool mutex poisoned")
            .pop()
            .ok_or_else(|| AppError::internal("read pool exhausted"))?;

        let (conn, result) = tokio::task::spawn_blocking(move || {
            let res = f(&conn);
            (conn, res)
        })
        .await
        .map_err(|e| AppError::internal(format!("read task panicked: {e}")))?;

        self.conns.lock().expect("read pool mutex poisoned").push(conn);
        result
    }
}

/// SQLite implementation of `Repo`: single bounded async writer thread + pooled readers.
#[derive(Clone)]
pub struct SqliteRepo {
    writer_tx: mpsc::Sender<WriteJob>,
    readers: Arc<ReadPool>,
}

impl SqliteRepo {
    pub fn open(db_path: &Path) -> AppResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::internal(format!("create db dir failed: {e}")))?;
        }

        let mut writer_conn = Connection::open(db_path)
            .map_err(|e| AppError::internal(format!("open write sqlite failed: {e}")))?;
        configure_writer(&writer_conn)?;
        run_migrations(&mut writer_conn)?;

        let readers = Arc::new(ReadPool::open(db_path, READ_POOL_SIZE)?);
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriteJob>(WRITER_QUEUE_CAPACITY);

        std::thread::Builder::new()
            .name("renhe-sqlite-writer".into())
            .spawn(move || {
                while let Some(job) = writer_rx.blocking_recv() {
                    let res = (job.op)(&mut writer_conn);
                    let _ = job.done.send(res);
                }
            })
            .map_err(|e| AppError::internal(format!("spawn sqlite writer failed: {e}")))?;

        Ok(Self { writer_tx, readers })
    }

    async fn write<T, F>(&self, op: F) -> AppResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
    {
        let (val_tx, val_rx) = oneshot::channel();
        let (done_tx, done_rx) = oneshot::channel();

        let job = WriteJob {
            op: Box::new(move |conn| {
                let result = op(conn);
                match result {
                    Ok(v) => {
                        let _ = val_tx.send(v);
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }),
            done: done_tx,
        };

        self.writer_tx
            .send(job)
            .await
            .map_err(|_| AppError::internal("sqlite writer queue closed"))?;

        done_rx
            .await
            .map_err(|_| AppError::internal("sqlite writer task dropped"))??;
        val_rx
            .await
            .map_err(|_| AppError::internal("sqlite writer value missing"))
    }
}

fn configure_writer(conn: &Connection) -> AppResult<()> {
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| AppError::internal(format!("set busy_timeout failed: {e}")))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )
    .map_err(|e| AppError::internal(format!("configure sqlite pragmas failed: {e}")))?;
    Ok(())
}

fn run_migrations(conn: &mut Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version INTEGER PRIMARY KEY,
             applied_at INTEGER NOT NULL
         );",
    )
    .map_err(|e| AppError::internal(format!("create schema_migrations failed: {e}")))?;

    let applied_v1: Option<i64> = conn
        .query_row(
            "SELECT version FROM schema_migrations WHERE version = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AppError::internal(format!("check migration v1 failed: {e}")))?;

    if applied_v1.is_none() {
        let tx = conn
            .transaction()
            .map_err(|e| AppError::internal(format!("begin migration v1 failed: {e}")))?;

        tx.execute_batch(
            "CREATE TABLE users (
                 id TEXT PRIMARY KEY,
                 handle TEXT NOT NULL UNIQUE,
                 display_name TEXT NOT NULL,
                 avatar_sha256 TEXT,
                 password_hash TEXT NOT NULL,
                 next_sync_seq INTEGER NOT NULL DEFAULT 0,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );

             CREATE TABLE devices (
                 id TEXT PRIMARY KEY,
                 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 platform TEXT NOT NULL,
                 device_name TEXT NOT NULL,
                 refresh_token_hash TEXT NOT NULL,
                 last_sync_seq INTEGER NOT NULL DEFAULT 0,
                 revoked_at INTEGER,
                 last_seen_at INTEGER NOT NULL,
                 created_at INTEGER NOT NULL
             );
             CREATE INDEX idx_devices_user_id ON devices(user_id);

             CREATE TABLE ws_tickets (
                 ticket_hash TEXT PRIMARY KEY,
                 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 device_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                 expires_at INTEGER NOT NULL,
                 used_at INTEGER
             );
             CREATE INDEX idx_ws_tickets_expires_at ON ws_tickets(expires_at);",
        )
        .map_err(|e| AppError::internal(format!("apply migration v1 failed: {e}")))?;

        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
            params![now_ms()],
        )
        .map_err(|e| AppError::internal(format!("record migration v1 failed: {e}")))?;

        tx.commit()
            .map_err(|e| AppError::internal(format!("commit migration v1 failed: {e}")))?;
    }

    db_im::run_migration_v2(conn, now_ms())?;
    db_im::run_migration_v3(conn, now_ms())?;
    db_im::run_migration_v4(conn, now_ms())?;

    Ok(())
}

fn map_user_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(0)?,
        handle: row.get(1)?,
        display_name: row.get(2)?,
        avatar_sha256: row.get(3)?,
        password_hash: row.get(4)?,
        next_sync_seq: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn map_device_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Device> {
    let platform_raw: String = row.get(2)?;
    let platform = Platform::parse(&platform_raw).unwrap_or(Platform::Web);
    Ok(Device {
        id: row.get(0)?,
        user_id: row.get(1)?,
        platform,
        device_name: row.get(3)?,
        refresh_token_hash: row.get(4)?,
        last_sync_seq: row.get(5)?,
        revoked_at: row.get(6)?,
        last_seen_at: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn map_sqlite_write_err(err: rusqlite::Error) -> AppError {
    if let rusqlite::Error::SqliteFailure(inner, Some(ref msg)) = err {
        if inner.code == rusqlite::ErrorCode::ConstraintViolation
            && msg.contains("users.handle")
        {
            return AppError::conflict("handle_taken", "handle is already registered");
        }
    }
    AppError::internal(format!("sqlite error: {err}"))
}

#[async_trait]
impl Repo for SqliteRepo {
    async fn create_user_with_device(&self, data: NewUserWithDevice) -> AppResult<(User, Device)> {
        self.write(move |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| AppError::internal(format!("begin tx failed: {e}")))?;

            tx.execute(
                "INSERT INTO users (id, handle, display_name, avatar_sha256, password_hash, next_sync_seq, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    data.user.id,
                    data.user.handle,
                    data.user.display_name,
                    data.user.avatar_sha256,
                    data.user.password_hash,
                    data.user.next_sync_seq,
                    data.user.created_at,
                    data.user.updated_at,
                ],
            )
            .map_err(map_sqlite_write_err)?;

            tx.execute(
                "INSERT INTO devices (id, user_id, platform, device_name, refresh_token_hash, last_sync_seq, revoked_at, last_seen_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    data.device.id,
                    data.device.user_id,
                    data.device.platform.as_str(),
                    data.device.device_name,
                    data.device.refresh_token_hash,
                    data.device.last_sync_seq,
                    data.device.revoked_at,
                    data.device.last_seen_at,
                    data.device.created_at,
                ],
            )
            .map_err(map_sqlite_write_err)?;

            tx.commit()
                .map_err(|e| AppError::internal(format!("commit tx failed: {e}")))?;

            Ok((data.user, data.device))
        })
        .await
    }

    async fn get_user_by_id(&self, user_id: &str) -> AppResult<Option<User>> {
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| {
                conn.query_row(
                    "SELECT id, handle, display_name, avatar_sha256, password_hash, next_sync_seq, created_at, updated_at
                     FROM users WHERE id = ?1",
                    params![user_id],
                    map_user_row,
                )
                .optional()
                .map_err(|e| AppError::internal(format!("query user failed: {e}")))
            })
            .await
    }

    async fn get_user_by_handle(&self, handle: &str) -> AppResult<Option<User>> {
        let handle = handle.to_string();
        self.readers
            .with_conn(move |conn| {
                conn.query_row(
                    "SELECT id, handle, display_name, avatar_sha256, password_hash, next_sync_seq, created_at, updated_at
                     FROM users WHERE handle = ?1",
                    params![handle],
                    map_user_row,
                )
                .optional()
                .map_err(|e| AppError::internal(format!("query user by handle failed: {e}")))
            })
            .await
    }

    async fn update_user_profile(
        &self,
        user_id: &str,
        display_name: Option<String>,
        avatar_sha256: Option<Option<String>>,
        updated_at: i64,
    ) -> AppResult<(User, Vec<(String, i64)>)> {
        let user_id = user_id.to_string();
        self.write(move |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| AppError::internal(format!("begin tx failed: {e}")))?;

            let mut user = tx
                .query_row(
                    "SELECT id, handle, display_name, avatar_sha256, password_hash, next_sync_seq, created_at, updated_at
                     FROM users WHERE id = ?1",
                    params![user_id],
                    map_user_row,
                )
                .optional()
                .map_err(|e| AppError::internal(format!("load user failed: {e}")))?
                .ok_or_else(|| AppError::not_found("user not found"))?;

            if let Some(name) = display_name {
                user.display_name = name;
            }
            if let Some(avatar) = avatar_sha256 {
                if let Some(ref sha) = avatar {
                    db_im::ensure_inline_safe_image(&tx, sha, &user.id)?;
                }
                user.avatar_sha256 = avatar;
            }
            user.updated_at = updated_at;

            tx.execute(
                "UPDATE users SET display_name = ?1, avatar_sha256 = ?2, updated_at = ?3 WHERE id = ?4",
                params![user.display_name, user.avatar_sha256, user.updated_at, user.id],
            )
            .map_err(map_sqlite_write_err)?;

            let fanout = db_im::emit_profile_update_events(&tx, &user, updated_at)?;

            tx.commit()
                .map_err(|e| AppError::internal(format!("commit tx failed: {e}")))?;
            Ok((user, fanout))
        })
        .await
    }

    async fn create_device(&self, device: Device) -> AppResult<Device> {
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO devices (id, user_id, platform, device_name, refresh_token_hash, last_sync_seq, revoked_at, last_seen_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    device.id,
                    device.user_id,
                    device.platform.as_str(),
                    device.device_name,
                    device.refresh_token_hash,
                    device.last_sync_seq,
                    device.revoked_at,
                    device.last_seen_at,
                    device.created_at,
                ],
            )
            .map_err(map_sqlite_write_err)?;
            Ok(device)
        })
        .await
    }

    async fn get_device_by_id(&self, device_id: &str) -> AppResult<Option<Device>> {
        let device_id = device_id.to_string();
        self.readers
            .with_conn(move |conn| {
                conn.query_row(
                    "SELECT id, user_id, platform, device_name, refresh_token_hash, last_sync_seq, revoked_at, last_seen_at, created_at
                     FROM devices WHERE id = ?1",
                    params![device_id],
                    map_device_row,
                )
                .optional()
                .map_err(|e| AppError::internal(format!("query device failed: {e}")))
            })
            .await
    }

    async fn list_devices_for_user(&self, user_id: &str) -> AppResult<Vec<Device>> {
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, user_id, platform, device_name, refresh_token_hash, last_sync_seq, revoked_at, last_seen_at, created_at
                         FROM devices WHERE user_id = ?1
                         ORDER BY revoked_at IS NOT NULL ASC, last_seen_at DESC",
                    )
                    .map_err(|e| AppError::internal(format!("prepare list devices failed: {e}")))?;
                let rows = stmt
                    .query_map(params![user_id], map_device_row)
                    .map_err(|e| AppError::internal(format!("list devices failed: {e}")))?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r.map_err(|e| AppError::internal(format!("read device row failed: {e}")))?);
                }
                Ok(out)
            })
            .await
    }

    async fn rotate_device_refresh(
        &self,
        device_id: &str,
        new_refresh_hash: &str,
        last_seen_at: i64,
    ) -> AppResult<()> {
        let device_id = device_id.to_string();
        let new_refresh_hash = new_refresh_hash.to_string();
        let min_last_seen_at =
            last_seen_at.saturating_sub(REFRESH_TOKEN_TTL_SEC.saturating_mul(1000));
        self.write(move |conn| {
            let changed = conn
                .execute(
                    "UPDATE devices SET refresh_token_hash = ?1, last_seen_at = ?2
                     WHERE id = ?3 AND revoked_at IS NULL AND last_seen_at >= ?4",
                    params![new_refresh_hash, last_seen_at, device_id, min_last_seen_at],
                )
                .map_err(map_sqlite_write_err)?;
            if changed == 0 {
                let exists_unrevoked: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1 AND revoked_at IS NULL)",
                        params![device_id],
                        |row| row.get(0),
                    )
                    .map_err(|e| AppError::internal(format!("check device failed: {e}")))?;
                if exists_unrevoked {
                    return Err(AppError::unauthorized(
                        "refresh_expired",
                        "refresh token has expired; please sign in again",
                    ));
                }
                return Err(AppError::unauthorized(
                    "device_revoked",
                    "device session has been revoked",
                ));
            }
            Ok(())
        })
        .await
    }

    async fn revoke_device(
        &self,
        user_id: &str,
        device_id: &str,
        revoked_at: i64,
    ) -> AppResult<bool> {
        let user_id = user_id.to_string();
        let device_id = device_id.to_string();
        self.write(move |conn| {
            let changed = conn
                .execute(
                    "UPDATE devices SET revoked_at = COALESCE(revoked_at, ?1)
                     WHERE id = ?2 AND user_id = ?3",
                    params![revoked_at, device_id, user_id],
                )
                .map_err(map_sqlite_write_err)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn create_ws_ticket(&self, ticket: WsTicket) -> AppResult<()> {
        self.write(move |conn| {
            // Best-effort purge of expired tickets.
            let _ = conn.execute(
                "DELETE FROM ws_tickets WHERE expires_at < ?1",
                params![ticket.expires_at - 60],
            );
            conn.execute(
                "INSERT INTO ws_tickets (ticket_hash, user_id, device_id, expires_at, used_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    ticket.ticket_hash,
                    ticket.user_id,
                    ticket.device_id,
                    ticket.expires_at,
                    ticket.used_at,
                ],
            )
            .map_err(map_sqlite_write_err)?;
            Ok(())
        })
        .await
    }

    async fn consume_ws_ticket(
        &self,
        ticket_hash: &str,
        now_sec: i64,
    ) -> AppResult<Option<(String, String)>> {
        let ticket_hash = ticket_hash.to_string();
        self.write(move |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| AppError::internal(format!("begin tx failed: {e}")))?;
            let found: Option<(String, String)> = tx
                .query_row(
                    "SELECT user_id, device_id FROM ws_tickets
                     WHERE ticket_hash = ?1 AND used_at IS NULL AND expires_at >= ?2",
                    params![ticket_hash, now_sec],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| AppError::internal(format!("query ws_ticket failed: {e}")))?;

            if let Some((user_id, device_id)) = found {
                tx.execute(
                    "UPDATE ws_tickets SET used_at = ?1 WHERE ticket_hash = ?2",
                    params![now_sec, ticket_hash],
                )
                .map_err(map_sqlite_write_err)?;
                tx.commit()
                    .map_err(|e| AppError::internal(format!("commit tx failed: {e}")))?;
                Ok(Some((user_id, device_id)))
            } else {
                Ok(None)
            }
        })
        .await
    }

    async fn purge_expired_ws_tickets(&self, now_sec: i64) -> AppResult<usize> {
        self.write(move |conn| {
            let deleted = conn
                .execute(
                    "DELETE FROM ws_tickets WHERE expires_at < ?1",
                    params![now_sec],
                )
                .map_err(map_sqlite_write_err)?;
            Ok(deleted)
        })
        .await
    }

    async fn search_users(
        &self,
        query: &str,
        exclude_user_id: &str,
        limit: usize,
    ) -> AppResult<Vec<PublicUser>> {
        let query = query.to_string();
        let exclude_user_id = exclude_user_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::search_users(conn, &query, &exclude_user_id, limit))
            .await
    }

    async fn list_friends(&self, user_id: &str) -> AppResult<FriendsOverview> {
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::list_friends(conn, &user_id))
            .await
    }

    async fn request_friend(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<FriendshipMutation> {
        let user_id = user_id.to_string();
        let peer_id = peer_id.to_string();
        self.write(move |conn| db_im::request_friend(conn, &user_id, &peer_id, now_ms))
            .await
    }

    async fn accept_friend(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<FriendshipMutation> {
        let user_id = user_id.to_string();
        let peer_id = peer_id.to_string();
        self.write(move |conn| db_im::accept_friend(conn, &user_id, &peer_id, now_ms))
            .await
    }

    async fn remove_friend(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<FriendshipMutation> {
        let user_id = user_id.to_string();
        let peer_id = peer_id.to_string();
        self.write(move |conn| db_im::remove_friend(conn, &user_id, &peer_id, now_ms))
            .await
    }

    async fn update_friend_remark(
        &self,
        user_id: &str,
        peer_id: &str,
        remark: Option<String>,
        now_ms: i64,
    ) -> AppResult<(FriendEntry, Vec<(String, i64)>)> {
        let user_id = user_id.to_string();
        let peer_id = peer_id.to_string();
        self.write(move |conn| db_im::update_friend_remark(conn, &user_id, &peer_id, remark, now_ms))
            .await
    }

    async fn list_conversations(
        &self,
        user_id: &str,
        limit: usize,
        cursor: Option<(bool, i64, String)>,
    ) -> AppResult<ConversationListPage> {
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::list_conversations(conn, &user_id, limit, cursor))
            .await
    }

    async fn get_or_create_direct_conversation(
        &self,
        user_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> AppResult<ConversationMutation> {
        let user_id = user_id.to_string();
        let peer_id = peer_id.to_string();
        self.write(move |conn| {
            db_im::get_or_create_direct_conversation(conn, &user_id, &peer_id, now_ms)
        })
        .await
    }

    async fn create_group_conversation(
        &self,
        owner_id: &str,
        title: String,
        member_ids: Vec<String>,
        now_ms: i64,
    ) -> AppResult<ConversationMutation> {
        let owner_id = owner_id.to_string();
        self.write(move |conn| {
            db_im::create_group_conversation(conn, &owner_id, title, member_ids, now_ms)
        })
        .await
    }

    async fn get_conversation_detail(
        &self,
        user_id: &str,
        conv_id: &str,
    ) -> AppResult<ConversationDetail> {
        let user_id = user_id.to_string();
        let conv_id = conv_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::get_conversation_detail(conn, &user_id, &conv_id))
            .await
    }

    async fn update_conversation(
        &self,
        user_id: &str,
        conv_id: &str,
        title: Option<String>,
        avatar_sha256: Option<Option<String>>,
        now_ms: i64,
    ) -> AppResult<ConversationMutation> {
        let user_id = user_id.to_string();
        let conv_id = conv_id.to_string();
        self.write(move |conn| {
            db_im::update_conversation(conn, &user_id, &conv_id, title, avatar_sha256, now_ms)
        })
        .await
    }

    async fn update_conversation_preferences(
        &self,
        user_id: &str,
        conv_id: &str,
        muted: Option<bool>,
        pinned: Option<bool>,
        now_ms: i64,
    ) -> AppResult<ConversationMutation> {
        let user_id = user_id.to_string();
        let conv_id = conv_id.to_string();
        self.write(move |conn| {
            db_im::update_conversation_preferences(conn, &user_id, &conv_id, muted, pinned, now_ms)
        })
        .await
    }

    async fn add_group_members(
        &self,
        actor_id: &str,
        conv_id: &str,
        user_ids: Vec<String>,
        now_ms: i64,
    ) -> AppResult<MemberMutation> {
        let actor_id = actor_id.to_string();
        let conv_id = conv_id.to_string();
        self.write(move |conn| db_im::add_group_members(conn, &actor_id, &conv_id, user_ids, now_ms))
            .await
    }

    async fn remove_group_member(
        &self,
        actor_id: &str,
        conv_id: &str,
        target_user_id: &str,
        now_ms: i64,
    ) -> AppResult<MemberMutation> {
        let actor_id = actor_id.to_string();
        let conv_id = conv_id.to_string();
        let target_user_id = target_user_id.to_string();
        self.write(move |conn| {
            db_im::remove_group_member(conn, &actor_id, &conv_id, &target_user_id, now_ms)
        })
        .await
    }

    async fn update_group_member_role(
        &self,
        actor_id: &str,
        conv_id: &str,
        target_user_id: &str,
        new_role: MemberRole,
        now_ms: i64,
    ) -> AppResult<MemberMutation> {
        let actor_id = actor_id.to_string();
        let conv_id = conv_id.to_string();
        let target_user_id = target_user_id.to_string();
        self.write(move |conn| {
            db_im::update_group_member_role(
                conn,
                &actor_id,
                &conv_id,
                &target_user_id,
                new_role,
                now_ms,
            )
        })
        .await
    }

    async fn list_messages(
        &self,
        user_id: &str,
        conv_id: &str,
        before_seq: Option<i64>,
        after_seq: Option<i64>,
        limit: usize,
    ) -> AppResult<(Vec<Message>, bool)> {
        let user_id = user_id.to_string();
        let conv_id = conv_id.to_string();
        self.readers
            .with_conn(move |conn| {
                db_im::list_messages(conn, &user_id, &conv_id, before_seq, after_seq, limit)
            })
            .await
    }

    async fn send_message(&self, input: SendMessageInput) -> AppResult<SendMessageOutput> {
        self.write(move |conn| db_im::send_message(conn, input)).await
    }

    async fn recall_message(
        &self,
        user_id: &str,
        conv_id: &str,
        msg_id: &str,
        recall_window_sec: i64,
        now_ms: i64,
    ) -> AppResult<RecallMessageOutput> {
        let user_id = user_id.to_string();
        let conv_id = conv_id.to_string();
        let msg_id = msg_id.to_string();
        self.write(move |conn| {
            db_im::recall_message(conn, &user_id, &conv_id, &msg_id, recall_window_sec, now_ms)
        })
        .await
    }

    async fn mark_conversation_read(
        &self,
        user_id: &str,
        conv_id: &str,
        last_read_seq: i64,
        now_ms: i64,
    ) -> AppResult<ReadCursorOutput> {
        let user_id = user_id.to_string();
        let conv_id = conv_id.to_string();
        self.write(move |conn| {
            db_im::mark_conversation_read(conn, &user_id, &conv_id, last_read_seq, now_ms)
        })
        .await
    }

    async fn sync_diff(
        &self,
        user_id: &str,
        after_seq: i64,
        limit: usize,
    ) -> AppResult<SyncDiffResult> {
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::sync_diff(conn, &user_id, after_seq, limit))
            .await
    }

    async fn get_sync_events_batch(
        &self,
        pairs: &[(String, i64)],
    ) -> AppResult<Vec<(String, SyncEvent)>> {
        let pairs = pairs.to_vec();
        self.readers
            .with_conn(move |conn| db_im::get_sync_events_batch(conn, &pairs))
            .await
    }

    async fn list_conversation_member_ids(&self, conv_id: &str) -> AppResult<Vec<String>> {
        let conv_id = conv_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::list_conv_member_ids_conn(conn, &conv_id))
            .await
    }

    async fn list_friend_and_peer_ids(&self, user_id: &str) -> AppResult<Vec<String>> {
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::list_friend_and_peer_ids(conn, &user_id))
            .await
    }

    async fn prune_sync_events(
        &self,
        now_ms: i64,
        retention_days: i64,
        max_events_per_user: i64,
    ) -> AppResult<usize> {
        self.write(move |conn| {
            db_im::prune_sync_events(conn, now_ms, retention_days, max_events_per_user)
        })
        .await
    }

    async fn search_messages(
        &self,
        user_id: &str,
        query: &str,
        conv_id: Option<&str>,
        limit: usize,
    ) -> AppResult<Vec<SearchMessageHit>> {
        let user_id = user_id.to_string();
        let query = query.to_string();
        let conv_id = conv_id.map(String::from);
        self.readers
            .with_conn(move |conn| {
                db_im::search_messages(conn, &user_id, &query, conv_id.as_deref(), limit)
            })
            .await
    }

    async fn upsert_media_object(&self, obj: MediaObject) -> AppResult<MediaObject> {
        self.write(move |conn| db_im::upsert_media_object(conn, obj))
            .await
    }

    async fn record_media_uploader(
        &self,
        sha256: &str,
        user_id: &str,
        created_at: i64,
    ) -> AppResult<()> {
        let sha256 = sha256.to_string();
        let user_id = user_id.to_string();
        self.write(move |conn| db_im::record_media_uploader(conn, &sha256, &user_id, created_at))
            .await
    }

    async fn get_media_object(&self, sha256: &str) -> AppResult<Option<MediaObject>> {
        let sha256 = sha256.to_string();
        self.readers
            .with_conn(move |conn| db_im::get_media_object(conn, &sha256))
            .await
    }

    async fn can_access_media(&self, sha256: &str, user_id: &str) -> AppResult<bool> {
        let sha256 = sha256.to_string();
        let user_id = user_id.to_string();
        self.readers
            .with_conn(move |conn| db_im::can_access_media(conn, &sha256, &user_id))
            .await
    }
}
