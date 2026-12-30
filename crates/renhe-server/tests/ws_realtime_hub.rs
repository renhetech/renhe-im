use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use renhe_core::WsTicket;
use renhe_proto::{
    Frame, FramePayload, PresenceFrame, ReadReceiptFrame, SendMsgReq, TypingFrame, MAX_FRAME_SIZE,
};
use renhe_server::auth::AuthService;
use renhe_server::hub::WsHub;
use renhe_server::{build_app, AppState, RateLimitConfig, RunMode, ServerConfig};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct TestServer {
    _tmp: TempDir,
    addr: SocketAddr,
    state: AppState,
}

impl TestServer {
    async fn spawn(ntfy_url: Option<String>, hub_limits: Option<(usize, Duration)>) -> Self {
        let tmp = TempDir::new().expect("create temp dir");
        let config = ServerConfig {
            mode: RunMode::Prod,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            data_dir: tmp.path().to_path_buf(),
            static_dir: None,
            jwt_secret: b"test-jwt-secret-key-at-least-32-bytes!".to_vec(),
            media_sign_key: b"test-media-sign-key-at-least-32-bytes!".to_vec(),
            max_upload_bytes: 25 * 1024 * 1024,
            recall_window_sec: 120,
            media_accel_prefix: None,
            ntfy_url,
            trust_proxy_headers: false,
            rate_limits: RateLimitConfig {
                login_burst: 200.0,
                login_per_sec: 100.0,
                register_burst: 200.0,
                register_per_sec: 100.0,
                refresh_burst: 200.0,
                refresh_per_sec: 100.0,
            },
        };

        let (mut router, mut state) = build_app(config).expect("build app");
        if let Some((queue_cap, idle_timeout)) = hub_limits {
            let active_ws = Arc::new(AtomicUsize::new(0));
            state.active_ws = active_ws.clone();
            state.hub = WsHub::with_limits(active_ws, queue_cap, idle_timeout);
            router = renhe_server::build_router(state.clone());
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });

        Self {
            _tmp: tmp,
            addr,
            state,
        }
    }

    async fn request_json(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", self.addr.to_string());
        if let Some(tok) = bearer {
            builder = builder.header("authorization", format!("Bearer {tok}"));
        }
        let full_body = match body {
            Some(v) => {
                builder = builder.header("content-type", "application/json");
                Full::new(Bytes::from(serde_json::to_vec(&v).unwrap()))
            }
            None => Full::new(Bytes::new()),
        };
        let req = builder.body(full_body).unwrap();

        let stream = TcpStream::connect(self.addr).await.expect("tcp connect");
        let io = TokioIo::new(stream);
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .expect("http1 handshake");
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let resp = sender.send_request(req).await.expect("send request");
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("non-json response ({status}): {e}: {:?}", bytes));
        (status, json)
    }

    async fn register(&self, handle: &str, display_name: &str) -> (String, String, String) {
        let (status, reg) = self
            .request_json(
                Method::POST,
                "/api/auth/register",
                None,
                Some(json!({
                    "handle": handle,
                    "display_name": display_name,
                    "password": "strong-password-123",
                    "device_name": "dev-1",
                    "platform": "web"
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "register failed: {reg}");
        (
            reg["user"]["id"].as_str().unwrap().to_string(),
            reg["device"]["id"].as_str().unwrap().to_string(),
            reg["access_token"].as_str().unwrap().to_string(),
        )
    }

    async fn login(&self, handle: &str, device_name: &str) -> (String, String) {
        let (status, resp) = self
            .request_json(
                Method::POST,
                "/api/auth/login",
                None,
                Some(json!({
                    "handle": handle,
                    "password": "strong-password-123",
                    "device_name": device_name,
                    "platform": "android"
                })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "login failed: {resp}");
        (
            resp["device"]["id"].as_str().unwrap().to_string(),
            resp["access_token"].as_str().unwrap().to_string(),
        )
    }

    async fn ws_ticket(&self, bearer: &str) -> String {
        let (status, resp) = self
            .request_json(Method::POST, "/api/auth/ws-ticket", Some(bearer), None)
            .await;
        assert_eq!(status, StatusCode::OK, "ws-ticket failed: {resp}");
        resp["ticket"].as_str().unwrap().to_string()
    }

    async fn connect_ws_ticket(&self, ticket: &str) -> WsClient {
        let url = format!("ws://{}/ws?ticket={ticket}", self.addr);
        let (ws, resp) = connect_async(&url).await.expect("ws connect with ticket");
        assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);
        ws
    }

    async fn connect_ws_bearer(&self, bearer: &str) -> WsClient {
        let url = format!("ws://{}/ws", self.addr);
        let mut req = url.into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {bearer}").parse().unwrap(),
        );
        let (ws, resp) = connect_async(req).await.expect("ws connect with bearer");
        assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);
        ws
    }

    async fn active_ws(&self) -> usize {
        let (status, body) = self
            .request_json(Method::GET, "/api/health", None, None)
            .await;
        assert_eq!(status, StatusCode::OK);
        body["active_ws"].as_u64().unwrap() as usize
    }

    async fn wait_for_active_ws(&self, expected: usize) {
        for _ in 0..40 {
            if self.active_ws().await == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "timed out waiting for active_ws == {expected}, got {}",
            self.active_ws().await
        );
    }

    async fn create_direct(&self, bearer: &str, peer_id: &str) -> String {
        let (status, resp) = self
            .request_json(
                Method::POST,
                "/api/conversations/direct",
                Some(bearer),
                Some(json!({ "peer_id": peer_id })),
            )
            .await;
        assert!(
            status == StatusCode::CREATED || status == StatusCode::OK,
            "create_direct failed: {resp}"
        );
        resp["conversation"]["id"].as_str().unwrap().to_string()
    }
}

async fn send_frame(ws: &mut WsClient, frame: &Frame) {
    let encoded = frame.encode().expect("encode frame");
    ws.send(WsMsg::Binary(encoded.into()))
        .await
        .expect("send binary frame");
}

async fn recv_frame_timeout(ws: &mut WsClient, timeout: Duration) -> Option<Frame> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remain.is_zero() {
            return None;
        }
        match tokio::time::timeout(remain, ws.next()).await {
            Ok(Some(Ok(WsMsg::Binary(bytes)))) => {
                return Some(Frame::decode(&bytes).expect("decode server binary frame"));
            }
            Ok(Some(Ok(WsMsg::Ping(_)))) | Ok(Some(Ok(WsMsg::Pong(_)))) => continue,
            Ok(Some(Ok(WsMsg::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(other))) => panic!("unexpected ws message: {other:?}"),
            Err(_) => return None,
        }
    }
}

async fn recv_matching<F>(ws: &mut WsClient, timeout: Duration, mut pred: F) -> Frame
where
    F: FnMut(&Frame) -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remain.is_zero(), "timed out waiting for matching WS frame");
        let frame = recv_frame_timeout(ws, remain)
            .await
            .expect("socket closed before matching frame arrived");
        if pred(&frame) {
            return frame;
        }
    }
}

#[tokio::test]
async fn ws_ticket_auth_single_use_expiry_and_bearer_fallback() {
    let srv = TestServer::spawn(None, None).await;
    let (user_id, device_id, token) = srv.register("alice", "Alice").await;

    // 1. Missing auth rejected with 401.
    let err = connect_async(format!("ws://{}/ws", srv.addr))
        .await
        .expect_err("missing auth must fail");
    let msg = err.to_string();
    assert!(msg.contains("401"), "expected 401, got: {msg}");

    // 2. Valid ticket works once.
    let ticket = srv.ws_ticket(&token).await;
    let mut ws = srv.connect_ws_ticket(&ticket).await;
    send_frame(&mut ws, &Frame::new(7, FramePayload::Ping)).await;
    let pong = recv_frame_timeout(&mut ws, Duration::from_secs(2))
        .await
        .expect("expected pong");
    assert_eq!(pong.req_id, 7);
    assert_eq!(pong.payload, FramePayload::Pong);
    assert_eq!(srv.active_ws().await, 1);

    // 3. Replaying the exact same ticket fails cleanly.
    let replay_err = connect_async(format!("ws://{}/ws?ticket={ticket}", srv.addr))
        .await
        .expect_err("replayed ticket must fail");
    assert!(replay_err.to_string().contains("401"));

    // 4. Expired ticket fails cleanly.
    let expired_raw = "expired-ticket-raw-token";
    srv.state
        .repo
        .create_ws_ticket(WsTicket {
            ticket_hash: AuthService::hash_ws_ticket(expired_raw),
            user_id,
            device_id,
            expires_at: renhe_core::now_sec() - 5,
            used_at: None,
        })
        .await
        .unwrap();
    let exp_err = connect_async(format!("ws://{}/ws?ticket={expired_raw}", srv.addr))
        .await
        .expect_err("expired ticket must fail");
    assert!(exp_err.to_string().contains("401"));

    // 5. Bearer fallback works for CLI/bench clients.
    let mut ws2 = srv.connect_ws_bearer(&token).await;
    assert_eq!(srv.active_ws().await, 2);
    send_frame(&mut ws2, &Frame::new(99, FramePayload::Ping)).await;
    let pong2 = recv_frame_timeout(&mut ws2, Duration::from_secs(2))
        .await
        .expect("expected pong on bearer ws");
    assert_eq!(pong2.req_id, 99);
    assert_eq!(pong2.payload, FramePayload::Pong);

    let _ = ws.close(None).await;
    let _ = ws2.close(None).await;
    srv.wait_for_active_ws(0).await;
}

#[tokio::test]
async fn realtime_send_ack_sync_multidevice_and_idempotency() {
    let srv = TestServer::spawn(None, None).await;
    let (alice_id, _alice_d1, alice_t1) = srv.register("alice", "Alice").await;
    let (_alice_d2, alice_t2) = srv.login("alice", "alice-phone").await;
    let (bob_id, _bob_d1, bob_t1) = srv.register("bob", "Bob").await;

    let conv_id = srv.create_direct(&alice_t1, &bob_id).await;

    let mut alice_ws1 = srv.connect_ws_ticket(&srv.ws_ticket(&alice_t1).await).await;
    let mut alice_ws2 = srv.connect_ws_ticket(&srv.ws_ticket(&alice_t2).await).await;
    let mut bob_ws = srv.connect_ws_ticket(&srv.ws_ticket(&bob_t1).await).await;
    srv.wait_for_active_ws(3).await;

    // 1. Alice D1 sends message over WSS.
    let send_frame_req = Frame::new(
        101,
        FramePayload::SendMsg(SendMsgReq {
            conv_id: conv_id.clone(),
            client_msg_id: "cmid-ws-1".into(),
            msg_type: "text".into(),
            content: "hello realtime world".into(),
            media_sha256: String::new(),
            media_meta_json: String::new(),
            reply_to_id: String::new(),
        }),
    );
    send_frame(&mut alice_ws1, &send_frame_req).await;

    let ack = recv_matching(&mut alice_ws1, Duration::from_secs(2), |f| {
        matches!(f.payload, FramePayload::SendAck(_))
    })
    .await;
    assert_eq!(ack.req_id, 101);
    let FramePayload::SendAck(ack_body) = ack.payload else {
        unreachable!()
    };
    assert!(ack_body.error_code.is_empty());
    assert!(!ack_body.duplicate);
    assert_eq!(ack_body.conv_seq, 1);
    assert!(ack_body.user_sync_seq >= 1);
    let orig_msg_id = ack_body.msg_id.clone();

    // 2. Bob receives SYNC_EVENT(message_new).
    let bob_ev = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::SyncEvent(ev) if ev.event_type == "message_new")
    })
    .await;
    let FramePayload::SyncEvent(bob_ev) = bob_ev.payload else {
        unreachable!()
    };
    let bob_msg = bob_ev.msg.expect("message_new should include MessageProto");
    assert_eq!(bob_msg.id, orig_msg_id);
    assert_eq!(bob_msg.sender_id, alice_id);
    assert_eq!(bob_msg.conv_seq, 1);
    assert_eq!(bob_msg.content, "hello realtime world");

    // 3. Alice's second device receives the same SYNC_EVENT(message_new).
    let alice2_ev = recv_matching(&mut alice_ws2, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::SyncEvent(ev) if ev.event_type == "message_new")
    })
    .await;
    let FramePayload::SyncEvent(alice2_ev) = alice2_ev.payload else {
        unreachable!()
    };
    assert_eq!(alice2_ev.msg.unwrap().id, orig_msg_id);

    // 4. Retrying SEND_MSG with the same client_msg_id returns duplicate: true and emits NO extra push.
    send_frame(
        &mut alice_ws1,
        &Frame::new(
            102,
            FramePayload::SendMsg(SendMsgReq {
                conv_id: conv_id.clone(),
                client_msg_id: "cmid-ws-1".into(),
                msg_type: "text".into(),
                content: "hello realtime world".into(),
                media_sha256: String::new(),
                media_meta_json: String::new(),
                reply_to_id: String::new(),
            }),
        ),
    )
    .await;

    let dup_ack = recv_matching(&mut alice_ws1, Duration::from_secs(2), |f| {
        f.req_id == 102 && matches!(f.payload, FramePayload::SendAck(_))
    })
    .await;
    let FramePayload::SendAck(dup_body) = dup_ack.payload else {
        unreachable!()
    };
    assert!(dup_body.duplicate);
    assert_eq!(dup_body.msg_id, orig_msg_id);
    assert_eq!(dup_body.conv_seq, 1);

    let extra_bob = recv_frame_timeout(&mut bob_ws, Duration::from_millis(200)).await;
    assert!(
        extra_bob.is_none(),
        "duplicate retry must not broadcast duplicate message: {extra_bob:?}"
    );
    let extra_a2 = recv_frame_timeout(&mut alice_ws2, Duration::from_millis(200)).await;
    assert!(
        extra_a2.is_none(),
        "duplicate retry must not echo to sibling device: {extra_a2:?}"
    );

    // 5. Invalid SEND_MSG returns error in SEND_ACK and keeps socket open.
    send_frame(
        &mut alice_ws1,
        &Frame::new(
            103,
            FramePayload::SendMsg(SendMsgReq {
                conv_id,
                client_msg_id: "cmid-ws-empty".into(),
                msg_type: "text".into(),
                content: "   ".into(),
                media_sha256: String::new(),
                media_meta_json: String::new(),
                reply_to_id: String::new(),
            }),
        ),
    )
    .await;
    let err_ack = recv_matching(&mut alice_ws1, Duration::from_secs(2), |f| {
        f.req_id == 103 && matches!(f.payload, FramePayload::SendAck(_))
    })
    .await;
    let FramePayload::SendAck(err_body) = err_ack.payload else {
        unreachable!()
    };
    assert!(!err_body.error_code.is_empty());

    // Socket still answers PING after error ACK.
    send_frame(&mut alice_ws1, &Frame::new(104, FramePayload::Ping)).await;
    let pong = recv_matching(&mut alice_ws1, Duration::from_secs(2), |f| f.req_id == 104).await;
    assert_eq!(pong.payload, FramePayload::Pong);

    let _ = alice_ws1.close(None).await;
    let _ = alice_ws2.close(None).await;
    let _ = bob_ws.close(None).await;
    srv.wait_for_active_ws(0).await;
}

#[tokio::test]
async fn recall_read_receipt_and_rest_mutations_fanout_live() {
    let srv = TestServer::spawn(None, None).await;
    let (alice_id, _alice_d1, alice_t1) = srv.register("alice", "Alice").await;
    let (_alice_d2, alice_t2) = srv.login("alice", "alice-tab").await;
    let (bob_id, _bob_d1, bob_t1) = srv.register("bob", "Bob").await;

    let mut alice_ws1 = srv.connect_ws_bearer(&alice_t1).await;
    let mut alice_ws2 = srv.connect_ws_bearer(&alice_t2).await;
    let mut bob_ws = srv.connect_ws_bearer(&bob_t1).await;
    srv.wait_for_active_ws(3).await;

    // 1. Friend request triggers live SYNC_EVENT(friendship_update).
    let (st, _) = srv
        .request_json(
            Method::POST,
            "/api/friends/request",
            Some(&alice_t1),
            Some(json!({ "user_id": bob_id })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let _ = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::SyncEvent(ev) if ev.event_type == "friendship_update")
    })
    .await;

    // 2. REST conversation create + message send pushes SYNC_EVENT live.
    let conv_id = srv.create_direct(&alice_t1, &bob_id).await;
    let (st, send_resp) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&alice_t1),
            Some(json!({
                "client_msg_id": "cmid-rest-1",
                "msg_type": "text",
                "content": "sent over rest"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let msg_id = send_resp["message"]["id"].as_str().unwrap().to_string();

    let _ = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::SyncEvent(ev) if ev.event_type == "message_new")
    })
    .await;
    let _ = recv_matching(&mut alice_ws2, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::SyncEvent(ev) if ev.event_type == "message_new")
    })
    .await;

    // 3. Bob sends READ_RECEIPT over WS; propagates to Alice D1 (peer) and D2.
    send_frame(
        &mut bob_ws,
        &Frame::new(
            20,
            FramePayload::ReadReceipt(ReadReceiptFrame {
                conv_id: conv_id.clone(),
                user_id: bob_id.clone(),
                last_read_seq: 1,
            }),
        ),
    )
    .await;
    let rr = recv_matching(&mut alice_ws1, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::ReadReceipt(r) if r.conv_id == conv_id && r.last_read_seq == 1)
    })
    .await;
    let FramePayload::ReadReceipt(rr) = rr.payload else {
        unreachable!()
    };
    assert_eq!(rr.user_id, bob_id);

    // 4. Alice recalls the message over REST; RECALL_NOTIFY propagates to Bob and Alice D2.
    let (st, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages/{msg_id}/recall"),
            Some(&alice_t1),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let bob_recall = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::RecallNotify(r) if r.msg_id == msg_id)
    })
    .await;
    let FramePayload::RecallNotify(bob_recall) = bob_recall.payload else {
        unreachable!()
    };
    assert_eq!(bob_recall.recalled_by, alice_id);

    let _ = recv_matching(&mut alice_ws2, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::RecallNotify(r) if r.msg_id == msg_id)
    })
    .await;

    // 5. Alice updates profile -> profile_update SYNC_EVENT pushes to Alice D2 and Bob (peer).
    let (st, _) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&alice_t1),
            Some(json!({ "display_name": "Alice Renamed" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let bob_prof = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::SyncEvent(ev) if ev.event_type == "profile_update")
    })
    .await;
    let FramePayload::SyncEvent(bob_prof) = bob_prof.payload else {
        unreachable!()
    };
    assert!(bob_prof.payload_json.contains("Alice Renamed"));

    let _ = alice_ws1.close(None).await;
    let _ = alice_ws2.close(None).await;
    let _ = bob_ws.close(None).await;
    srv.wait_for_active_ws(0).await;
}

#[tokio::test]
async fn ephemeral_typing_and_presence_do_not_write_sqlite() {
    let srv = TestServer::spawn(None, None).await;
    let (alice_id, _d1, alice_t) = srv.register("alice", "Alice").await;
    let (bob_id, _d2, bob_t) = srv.register("bob", "Bob").await;
    let (_eve_id, _d3, eve_t) = srv.register("eve", "Eve").await;

    let conv_id = srv.create_direct(&alice_t, &bob_id).await;

    let mut alice_ws = srv.connect_ws_bearer(&alice_t).await;
    let mut bob_ws = srv.connect_ws_bearer(&bob_t).await;
    let mut eve_ws = srv.connect_ws_bearer(&eve_t).await;
    srv.wait_for_active_ws(3).await;

    // Drain initial presence event on Alice when Bob connected.
    let pres_on = recv_matching(&mut alice_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::Presence(p) if p.user_id == bob_id && p.online)
    })
    .await;
    assert!(matches!(pres_on.payload, FramePayload::Presence(_)));

    // Record Alice & Bob's sync seq watermarks before ephemeral frames.
    let (_, alice_before) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_t),
            Some(json!({ "after_seq": 0, "limit": 50 })),
        )
        .await;
    let alice_seq_before = alice_before["latest_seq"].as_i64().unwrap();
    let (_, bob_before) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&bob_t),
            Some(json!({ "after_seq": 0, "limit": 50 })),
        )
        .await;
    let bob_seq_before = bob_before["latest_seq"].as_i64().unwrap();

    // Alice sends TYPING (attempting to spoof sender user_id -> server overrides with alice_id).
    send_frame(
        &mut alice_ws,
        &Frame::new(
            1,
            FramePayload::Typing(TypingFrame {
                conv_id: conv_id.clone(),
                user_id: "spoofed-user".into(),
                is_typing: true,
            }),
        ),
    )
    .await;
    let typing = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::Typing(_))
    })
    .await;
    let FramePayload::Typing(t) = typing.payload else {
        unreachable!()
    };
    assert_eq!(t.conv_id, conv_id);
    assert_eq!(t.user_id, alice_id);
    assert!(t.is_typing);

    // Non-member Eve's TYPING must not reach Bob.
    send_frame(
        &mut eve_ws,
        &Frame::new(
            2,
            FramePayload::Typing(TypingFrame {
                conv_id: conv_id.clone(),
                user_id: alice_id.clone(),
                is_typing: true,
            }),
        ),
    )
    .await;
    assert!(recv_frame_timeout(&mut bob_ws, Duration::from_millis(150))
        .await
        .is_none());

    // Spoofed offline PRESENCE on an active socket must be ignored (no fake offline broadcast).
    send_frame(
        &mut alice_ws,
        &Frame::new(
            3,
            FramePayload::Presence(PresenceFrame {
                user_id: "spoofed".into(),
                online: false,
                last_seen_at: 0,
            }),
        ),
    )
    .await;
    assert!(recv_frame_timeout(&mut bob_ws, Duration::from_millis(150))
        .await
        .is_none());

    // Explicit online PRESENCE overrides spoofed user_id with the authenticated caller.
    send_frame(
        &mut alice_ws,
        &Frame::new(
            4,
            FramePayload::Presence(PresenceFrame {
                user_id: "spoofed".into(),
                online: true,
                last_seen_at: 0,
            }),
        ),
    )
    .await;
    let p_on = recv_matching(&mut bob_ws, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::Presence(p) if p.user_id == alice_id && p.online)
    })
    .await;
    assert!(matches!(p_on.payload, FramePayload::Presence(_)));

    // Verify ZERO SQLite sync_events were written.
    let (_, alice_after) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_t),
            Some(json!({ "after_seq": 0, "limit": 50 })),
        )
        .await;
    let (_, bob_after) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&bob_t),
            Some(json!({ "after_seq": 0, "limit": 50 })),
        )
        .await;
    assert_eq!(alice_after["latest_seq"].as_i64().unwrap(), alice_seq_before);
    assert_eq!(bob_after["latest_seq"].as_i64().unwrap(), bob_seq_before);

    let _ = alice_ws.close(None).await;
    let _ = bob_ws.close(None).await;
    let _ = eve_ws.close(None).await;
    srv.wait_for_active_ws(0).await;
}

#[tokio::test]
async fn revoke_device_emits_kick_or_reset_and_closes_socket() {
    let srv = TestServer::spawn(None, None).await;
    let (_uid, _d1, t1) = srv.register("alice", "Alice").await;
    let (d2, t2) = srv.login("alice", "alice-tablet").await;

    let mut ws1 = srv.connect_ws_bearer(&t1).await;
    let mut ws2 = srv.connect_ws_bearer(&t2).await;
    srv.wait_for_active_ws(2).await;

    // Revoke d2 from d1.
    let (status, _) = srv
        .request_json(
            Method::DELETE,
            &format!("/api/devices/{d2}"),
            Some(&t1),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let kick = recv_matching(&mut ws2, Duration::from_secs(2), |f| {
        matches!(&f.payload, FramePayload::KickOrReset(_))
    })
    .await;
    let FramePayload::KickOrReset(k) = kick.payload else {
        unreachable!()
    };
    assert_eq!(k.reason, "device_revoked");

    // Socket closes right after kick frame.
    let closed = recv_frame_timeout(&mut ws2, Duration::from_secs(2)).await;
    assert!(closed.is_none());
    srv.wait_for_active_ws(1).await;

    // Reconnecting with revoked device bearer fails with 401.
    let mut req = format!("ws://{}/ws", srv.addr).into_client_request().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {t2}").parse().unwrap());
    let err = connect_async(req)
        .await
        .expect_err("revoked device must not reconnect");
    assert!(err.to_string().contains("401"));

    let _ = ws1.close(None).await;
    srv.wait_for_active_ws(0).await;
}

#[tokio::test]
async fn oversized_frame_idle_timeout_and_slow_consumer_cleanup() {
    // Small queue (2) and short idle timeout (250ms) to verify cleanup deterministically.
    let srv = TestServer::spawn(None, Some((2, Duration::from_millis(250)))).await;
    let (_uid, _d1, t1) = srv.register("alice", "Alice").await;

    // 1. Oversized binary frame (> 64 KiB) closes cleanly and drops active_ws back to 0.
    let mut ws = srv.connect_ws_bearer(&t1).await;
    assert_eq!(srv.active_ws().await, 1);
    let oversized = vec![0x01u8; MAX_FRAME_SIZE + 128];
    let _ = ws.send(WsMsg::Binary(oversized.into())).await;
    assert!(recv_frame_timeout(&mut ws, Duration::from_secs(2))
        .await
        .is_none());
    srv.wait_for_active_ws(0).await;

    // 2. Idle connection closes after timeout without valid frame.
    let mut idle_ws = srv.connect_ws_bearer(&t1).await;
    assert_eq!(srv.active_ws().await, 1);
    assert!(recv_frame_timeout(&mut idle_ws, Duration::from_secs(2))
        .await
        .is_none());
    srv.wait_for_active_ws(0).await;

    // 3. Slow consumer whose bounded outbound queue fills gets disconnected cleanly.
    let guard = srv.state.hub.register("slow-user".into(), "slow-dev".into());
    assert_eq!(srv.active_ws().await, 1);
    for _ in 0..5 {
        srv.state.hub.send_to_user("slow-user", b"frame", None);
    }
    assert_eq!(srv.active_ws().await, 0);
    drop(guard);
    assert_eq!(srv.active_ws().await, 0);
}

#[tokio::test]
async fn ntfy_push_unreachable_falls_back_and_reachable_receives_wakeup() {
    // 1. Unreachable URL must not fail or block message send.
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let srv_down = TestServer::spawn(Some(format!("http://{closed_addr}/renhe")), None).await;
    let (_a_id, _ad, a_tok) = srv_down.register("alice", "Alice").await;
    let (b_id, _bd, _b_tok) = srv_down.register("bob", "Bob").await;
    let conv_id = srv_down.create_direct(&a_tok, &b_id).await;

    let (st, resp) = srv_down
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&a_tok),
            Some(json!({
                "client_msg_id": "cmid-ntfy-down",
                "msg_type": "text",
                "content": "should succeed despite unreachable ntfy"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "send failed with down ntfy: {resp}");

    // 2. Reachable local mock HTTP endpoint receives wakeup POST for offline recipient.
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();

    tokio::spawn(async move {
        if let Ok((mut stream, _)) = mock_listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let raw = String::from_utf8_lossy(&buf[..n]).to_string();
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await;
            let _ = tx.send(raw);
        }
    });

    let srv_up = TestServer::spawn(Some(format!("http://{mock_addr}/renhe-topic")), None).await;
    let (_a_id, _ad, a_tok) = srv_up.register("alice", "Alice").await;
    let (b_id, _bd, _b_tok) = srv_up.register("bob", "Bob").await;
    let conv_id = srv_up.create_direct(&a_tok, &b_id).await;

    let (st, _) = srv_up
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&a_tok),
            Some(json!({
                "client_msg_id": "cmid-ntfy-up",
                "msg_type": "text",
                "content": "wake up bob"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);

    let captured = tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .expect("timed out waiting for ntfy POST")
        .expect("mock channel dropped");
    assert!(captured.starts_with("POST /renhe-topic HTTP/1.1"));
    assert!(captured.contains("wake up bob"), "body missing in: {captured}");
}
