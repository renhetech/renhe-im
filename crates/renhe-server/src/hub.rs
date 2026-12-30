use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use std::time::Duration;

use renhe_core::{WS_IDLE_TIMEOUT_SEC, WS_OUTBOUND_QUEUE_CAP};
use renhe_proto::{Frame, FramePayload, KickOrResetFrame};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, Notify};

/// Unique identifier for a live WebSocket connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(u64);

/// Command sent from the hub to a connection's writer loop.
#[derive(Debug)]
pub enum OutboundCommand {
    /// Send a binary frame.
    Frame(Vec<u8>),
    /// Send a final binary frame (typically `KICK_OR_RESET`), send Close, and exit.
    KickAndClose(Vec<u8>),
}

struct ConnEntry {
    id: ConnId,
    device_id: String,
    tx: mpsc::Sender<OutboundCommand>,
    close_signal: Arc<Notify>,
}

struct HubInner {
    next_id: u64,
    by_user: HashMap<String, Vec<ConnEntry>>,
    by_device: HashMap<String, Vec<(String, ConnId)>>,
}

/// Returned when registering a connection; dropping it unregisters the connection cleanly.
pub struct ConnGuard {
    hub: WsHub,
    user_id: String,
    device_id: String,
    conn_id: ConnId,
    /// True if this was the first live connection for `user_id` (transitioned offline -> online).
    pub became_online: bool,
    pub rx: mpsc::Receiver<OutboundCommand>,
    pub close_signal: Arc<Notify>,
}

impl ConnGuard {
    pub fn conn_id(&self) -> ConnId {
        self.conn_id
    }

    pub fn unregister_now(&self) -> bool {
        self.hub
            .unregister(&self.user_id, &self.device_id, self.conn_id)
    }
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.hub
            .unregister(&self.user_id, &self.device_id, self.conn_id);
    }
}

/// Lightweight in-memory WebSocket connection registry with bounded outbound queues.
#[derive(Clone)]
pub struct WsHub {
    inner: Arc<RwLock<HubInner>>,
    active_ws: Arc<AtomicUsize>,
    queue_cap: usize,
    idle_timeout: Duration,
}

impl WsHub {
    pub fn new(active_ws: Arc<AtomicUsize>) -> Self {
        Self::with_limits(
            active_ws,
            WS_OUTBOUND_QUEUE_CAP,
            Duration::from_secs(WS_IDLE_TIMEOUT_SEC),
        )
    }

    pub fn with_limits(
        active_ws: Arc<AtomicUsize>,
        queue_cap: usize,
        idle_timeout: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(RwLock::new(HubInner {
                next_id: 1,
                by_user: HashMap::new(),
                by_device: HashMap::new(),
            })),
            active_ws,
            queue_cap: queue_cap.max(1),
            idle_timeout,
        }
    }

    pub fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    pub fn queue_capacity(&self) -> usize {
        self.queue_cap
    }

    pub fn active_count(&self) -> usize {
        self.active_ws.load(Ordering::Relaxed)
    }

    pub fn is_user_online(&self, user_id: &str) -> bool {
        let guard = self.inner.read().expect("ws hub lock poisoned");
        guard
            .by_user
            .get(user_id)
            .is_some_and(|conns| !conns.is_empty())
    }

    pub fn has_any_user_online<'a, I>(&self, user_ids: I) -> bool
    where
        I: IntoIterator<Item = &'a str>,
    {
        let guard = self.inner.read().expect("ws hub lock poisoned");
        user_ids
            .into_iter()
            .any(|uid| guard.by_user.get(uid).is_some_and(|c| !c.is_empty()))
    }

    pub fn register(&self, user_id: String, device_id: String) -> ConnGuard {
        let (tx, rx) = mpsc::channel(self.queue_cap);
        let close_signal = Arc::new(Notify::new());

        let (conn_id, became_online) = {
            let mut guard = self.inner.write().expect("ws hub lock poisoned");
            let id = ConnId(guard.next_id);
            guard.next_id += 1;

            let user_conns = guard.by_user.entry(user_id.clone()).or_default();
            let became_online = user_conns.is_empty();
            user_conns.push(ConnEntry {
                id,
                device_id: device_id.clone(),
                tx,
                close_signal: close_signal.clone(),
            });

            guard
                .by_device
                .entry(device_id.clone())
                .or_default()
                .push((user_id.clone(), id));

            (id, became_online)
        };

        self.active_ws.fetch_add(1, Ordering::Relaxed);

        ConnGuard {
            hub: self.clone(),
            user_id,
            device_id,
            conn_id,
            became_online,
            rx,
            close_signal,
        }
    }

    /// Removes a connection if still present. Returns `true` if `user_id` transitioned online -> offline.
    pub fn unregister(&self, user_id: &str, device_id: &str, conn_id: ConnId) -> bool {
        let (removed, became_offline) = {
            let mut guard = self.inner.write().expect("ws hub lock poisoned");
            let mut removed = false;
            let mut became_offline = false;

            if let Some(conns) = guard.by_user.get_mut(user_id) {
                let before = conns.len();
                conns.retain(|c| c.id != conn_id);
                removed = conns.len() < before;
                if conns.is_empty() {
                    guard.by_user.remove(user_id);
                    became_offline = removed;
                }
            }

            if let Some(devs) = guard.by_device.get_mut(device_id) {
                devs.retain(|(uid, cid)| !(uid == user_id && *cid == conn_id));
                if devs.is_empty() {
                    guard.by_device.remove(device_id);
                }
            }

            (removed, became_offline)
        };

        if removed {
            self.active_ws.fetch_sub(1, Ordering::Relaxed);
        }
        became_offline
    }

    /// Send an encoded frame to all live connections of `user_id`, disconnecting slow consumers.
    pub fn send_to_user(&self, user_id: &str, bytes: &[u8], exclude_conn: Option<ConnId>) {
        let mut slow: Vec<(String, ConnId, Arc<Notify>)> = Vec::new();
        {
            let guard = self.inner.read().expect("ws hub lock poisoned");
            let Some(conns) = guard.by_user.get(user_id) else {
                return;
            };
            for conn in conns {
                if exclude_conn == Some(conn.id) {
                    continue;
                }
                match conn.tx.try_send(OutboundCommand::Frame(bytes.to_vec())) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        tracing::warn!(
                            user_id = %user_id,
                            device_id = %conn.device_id,
                            conn_id = conn.id.0,
                            "disconnecting slow WebSocket consumer (outbound queue full)"
                        );
                        slow.push((conn.device_id.clone(), conn.id, conn.close_signal.clone()));
                    }
                    Err(TrySendError::Closed(_)) => {
                        slow.push((conn.device_id.clone(), conn.id, conn.close_signal.clone()));
                    }
                }
            }
        }

        for (device_id, conn_id, close_signal) in slow {
            self.unregister(user_id, &device_id, conn_id);
            close_signal.notify_waiters();
        }
    }

    /// Send an encoded frame to every user in `user_ids`.
    pub fn broadcast_to_users(
        &self,
        user_ids: &[String],
        bytes: &[u8],
        exclude_conn: Option<ConnId>,
    ) {
        for uid in user_ids {
            self.send_to_user(uid, bytes, exclude_conn);
        }
    }

    /// Immediately send `KICK_OR_RESET` and disconnect all live connections belonging to `device_id`.
    /// Returns the number of connections kicked.
    pub fn kick_device(&self, device_id: &str, reason: &str, message: &str) -> usize {
        let frame = Frame::new(
            0,
            FramePayload::KickOrReset(KickOrResetFrame {
                reason: reason.to_string(),
                message: message.to_string(),
            }),
        );
        let bytes = match frame.encode() {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(error = %e, "failed to encode KICK_OR_RESET frame");
                return 0;
            }
        };

        let targets: Vec<ConnEntry> = {
            let mut guard = self.inner.write().expect("ws hub lock poisoned");
            let Some(refs) = guard.by_device.remove(device_id) else {
                return 0;
            };
            let mut extracted = Vec::with_capacity(refs.len());
            for (user_id, conn_id) in refs {
                if let Some(conns) = guard.by_user.get_mut(&user_id) {
                    if let Some(pos) = conns.iter().position(|c| c.id == conn_id) {
                        extracted.push(conns.remove(pos));
                    }
                    if conns.is_empty() {
                        guard.by_user.remove(&user_id);
                    }
                }
            }
            extracted
        };

        let count = targets.len();
        if count > 0 {
            self.active_ws.fetch_sub(count, Ordering::Relaxed);
        }

        for entry in targets {
            match entry
                .tx
                .try_send(OutboundCommand::KickAndClose(bytes.clone()))
            {
                Ok(()) => {}
                Err(_) => {
                    // Queue full or closed: still force immediate disconnect.
                    entry.close_signal.notify_waiters();
                }
            }
        }
        count
    }
}
