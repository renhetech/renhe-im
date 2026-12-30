use std::net::SocketAddr;

use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use renhe_core::{now_ms, MAX_GROUP_MEMBERS, MAX_QUOTE_PREVIEW_CHARS, MAX_TEXT_CHARS};
use renhe_server::{build_app, AppState, RateLimitConfig, RunMode, ServerConfig};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpStream;

struct TestServer {
    _tmp: TempDir,
    addr: SocketAddr,
    state: AppState,
}

impl TestServer {
    async fn spawn(recall_window_sec: i64) -> Self {
        let tmp = TempDir::new().expect("create temp dir");
        let config = ServerConfig {
            mode: RunMode::Prod,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            data_dir: tmp.path().to_path_buf(),
            static_dir: None,
            jwt_secret: b"test-jwt-secret-key-at-least-32-bytes!".to_vec(),
            media_sign_key: b"test-media-sign-key-at-least-32-bytes!".to_vec(),
            max_upload_bytes: 25 * 1024 * 1024,
            recall_window_sec,
            media_accel_prefix: None,
            ntfy_url: None,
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

        let (router, state) = build_app(config).expect("build app");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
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

    async fn register(&self, handle: &str, display_name: &str) -> (String, String) {
        let (status, reg) = self
            .request_json(
                Method::POST,
                "/api/auth/register",
                None,
                Some(json!({
                    "handle": handle,
                    "display_name": display_name,
                    "password": "strong-password-123",
                    "device_name": "test-device",
                    "platform": "web"
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "register failed: {reg}");
        (
            reg["user"]["id"].as_str().unwrap().to_string(),
            reg["access_token"].as_str().unwrap().to_string(),
        )
    }
}

#[tokio::test]
async fn friendship_lifecycle_search_and_sync_events() {
    let srv = TestServer::spawn(120).await;
    let (alice_id, alice_tok) = srv.register("alice_f", "Alice Chen").await;
    let (bob_id, bob_tok) = srv.register("bob_f", "Bob Lin").await;
    let (_charlie_id, _charlie_tok) = srv.register("charlie_f", "Charlie_100%").await;

    // User search excludes self and escapes LIKE wildcards.
    let (st, res) = srv
        .request_json(Method::GET, "/api/users/search?q=bob", Some(&alice_tok), None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["users"].as_array().unwrap().len(), 1);
    assert_eq!(res["users"][0]["id"], bob_id);

    let (st, wildcard_res) = srv
        .request_json(
            Method::GET,
            "/api/users/search?q=%25",
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wildcard_res["users"].as_array().unwrap().len(), 1);
    assert_eq!(wildcard_res["users"][0]["handle"], "charlie_f");

    // Self request rejected.
    let (st, err) = srv
        .request_json(
            Method::POST,
            "/api/friends/request",
            Some(&alice_tok),
            Some(json!({ "user_id": alice_id })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");

    // Alice requests Bob by handle.
    let (st, req_res) = srv
        .request_json(
            Method::POST,
            "/api/friends/request",
            Some(&alice_tok),
            Some(json!({ "handle": "bob_f" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(req_res["friend"]["status"], "pending_out");

    // Bob sees incoming request.
    let (st, bob_friends) = srv
        .request_json(Method::GET, "/api/friends", Some(&bob_tok), None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bob_friends["pending_in"].as_array().unwrap().len(), 1);
    assert_eq!(bob_friends["pending_in"][0]["peer"]["id"], alice_id);

    // Bob accepts.
    let (st, acc_res) = srv
        .request_json(
            Method::POST,
            &format!("/api/friends/{alice_id}/accept"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(acc_res["friend"]["status"], "accepted");

    // Alice sets a remark on Bob.
    let (st, rem_res) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/friends/{bob_id}"),
            Some(&alice_tok),
            Some(json!({ "remark": "B哥" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rem_res["friend"]["remark"], "B哥");

    // Alice's friend list reflects the remark.
    let (st, alice_friends) = srv
        .request_json(Method::GET, "/api/friends", Some(&alice_tok), None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(alice_friends["accepted"].as_array().unwrap().len(), 1);
    assert_eq!(alice_friends["accepted"][0]["remark"], "B哥");

    // Alice removes Bob.
    let (st, del_res) = srv
        .request_json(
            Method::DELETE,
            &format!("/api/friends/{bob_id}"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_res["ok"], true);

    let (st, bob_after) = srv
        .request_json(Method::GET, "/api/friends", Some(&bob_tok), None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(bob_after["accepted"].as_array().unwrap().is_empty());

    // Verify sync_events captured the full transition sequence.
    let (st, diff) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_tok),
            Some(json!({ "after_seq": 0, "limit": 50 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(diff["reset_required"], false);
    let types: Vec<&str> = diff["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        vec![
            "friendship_update",
            "friendship_update",
            "friendship_update",
            "friendship_update"
        ]
    );
}

#[tokio::test]
async fn direct_idempotency_and_group_cap_and_system_notices() {
    let srv = TestServer::spawn(120).await;
    let (alice_id, alice_tok) = srv.register("alice_g", "Alice").await;
    let (bob_id, bob_tok) = srv.register("bob_g", "Bob").await;
    let (carol_id, carol_tok) = srv.register("carol_g", "Carol").await;
    let (_eve_id, eve_tok) = srv.register("eve_g", "Eve").await;

    // Direct conv created by Alice, then requested by Bob -> same ID, 201 then 200.
    let (st1, c1) = srv
        .request_json(
            Method::POST,
            "/api/conversations/direct",
            Some(&alice_tok),
            Some(json!({ "peer_id": bob_id })),
        )
        .await;
    assert_eq!(st1, StatusCode::CREATED);
    let direct_id = c1["conversation"]["id"].as_str().unwrap().to_string();

    let (st2, c2) = srv
        .request_json(
            Method::POST,
            "/api/conversations/direct",
            Some(&bob_tok),
            Some(json!({ "peer_id": alice_id })),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(c2["conversation"]["id"], direct_id);

    // Group creation enforcing 200-member cap.
    let fake_ids: Vec<String> = (0..MAX_GROUP_MEMBERS)
        .map(|i| format!("fake-user-{i}"))
        .collect();
    let (st, err) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&alice_tok),
            Some(json!({ "title": "Too Big", "member_ids": fake_ids })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");

    // Valid group creation emits system message at conv_seq = 1.
    let (st, grp) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&alice_tok),
            Some(json!({ "title": "Core Team", "member_ids": [bob_id] })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let grp_id = grp["conversation"]["id"].as_str().unwrap().to_string();
    assert_eq!(grp["system_message"]["msg_type"], "system");
    assert_eq!(grp["system_message"]["conv_seq"], 1);

    // Invite Carol -> system message at conv_seq = 2.
    let (st, inv) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/members"),
            Some(&alice_tok),
            Some(json!({ "user_ids": [carol_id] })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(inv["system_message"]["msg_type"], "system");
    assert_eq!(inv["system_message"]["conv_seq"], 2);

    // Promote Bob to admin (owner only).
    let (st, _) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{grp_id}/members/{carol_id}"),
            Some(&bob_tok),
            Some(json!({ "role": "admin" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, prom) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{grp_id}/members/{bob_id}"),
            Some(&alice_tok),
            Some(json!({ "role": "admin" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prom["system_message"]["conv_seq"], 3);

    // Rename group by admin Bob succeeds -> conv_seq = 4.
    let (st, ren) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{grp_id}"),
            Some(&bob_tok),
            Some(json!({ "title": "Core Team v2" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ren["conversation"]["title"], "Core Team v2");
    assert_eq!(ren["system_message"]["conv_seq"], 4);

    // Non-admin Carol cannot rename.
    let (st, _) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{grp_id}"),
            Some(&carol_tok),
            Some(json!({ "title": "Hacked" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Owner Alice leaves -> Bob (admin) promoted to owner automatically.
    let (st, leave) = srv
        .request_json(
            Method::DELETE,
            &format!("/api/conversations/{grp_id}/members/{alice_id}"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(leave["new_owner_id"], bob_id);
    assert_eq!(leave["system_message"]["conv_seq"], 5);

    // Non-member Eve cannot view or touch the group.
    let (st, _) = srv
        .request_json(
            Method::GET,
            &format!("/api/conversations/{grp_id}"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn messaging_idempotency_quotes_recall_permissions_fts_and_authz() {
    let srv = TestServer::spawn(120).await;
    let (_alice_id, alice_tok) = srv.register("alice_m", "Alice").await;
    let (bob_id, bob_tok) = srv.register("bob_m", "Bob").await;
    let (carol_id, carol_tok) = srv.register("carol_m", "Carol").await;
    let (_eve_id, eve_tok) = srv.register("eve_m", "Eve").await;

    // Create 1v1 direct chat Alice <-> Bob.
    let (_, d) = srv
        .request_json(
            Method::POST,
            "/api/conversations/direct",
            Some(&alice_tok),
            Some(json!({ "peer_id": bob_id })),
        )
        .await;
    let direct_id = d["conversation"]["id"].as_str().unwrap().to_string();

    // Reject empty, whitespace, oversized text, system type, media without sha256.
    for bad in [
        json!({ "client_msg_id": "bad1", "msg_type": "text", "content": "" }),
        json!({ "client_msg_id": "bad2", "msg_type": "text", "content": "   \n  " }),
        json!({ "client_msg_id": "bad3", "msg_type": "text", "content": "x".repeat(MAX_TEXT_CHARS + 1) }),
        json!({ "client_msg_id": "bad4", "msg_type": "system", "content": "fake" }),
        json!({ "client_msg_id": "bad5", "msg_type": "image", "content": "no hash" }),
    ] {
        let (st, err) = srv
            .request_json(
                Method::POST,
                &format!("/api/conversations/{direct_id}/messages"),
                Some(&alice_tok),
                Some(bad),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400, got {err}");
    }

    // Send first message with long text (>60 chars) for quote truncation & FTS testing.
    let original_text = format!("zephyr_secret {}", "测".repeat(80));
    let (st1, m1) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "idem-1",
                "msg_type": "text",
                "content": original_text
            })),
        )
        .await;
    assert_eq!(st1, StatusCode::CREATED);
    assert_eq!(m1["duplicate"], false);
    assert_eq!(m1["message"]["conv_seq"], 1);
    let msg1_id = m1["message"]["id"].as_str().unwrap().to_string();

    // Duplicate client_msg_id returns existing msg_id & conv_seq, no extra row.
    let (st2, m1_dup) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "idem-1",
                "msg_type": "text",
                "content": original_text
            })),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(m1_dup["duplicate"], true);
    assert_eq!(m1_dup["message"]["id"], msg1_id);
    assert_eq!(m1_dup["message"]["conv_seq"], 1);

    // Bob replies quoting msg1.
    let (st, m2) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages"),
            Some(&bob_tok),
            Some(json!({
                "client_msg_id": "bob-reply-1",
                "msg_type": "text",
                "content": "got it alpha_keep",
                "reply_to_id": msg1_id
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(m2["message"]["conv_seq"], 2);
    assert_eq!(m2["message"]["reply_snapshot"]["sender_name"], "Alice");
    assert_eq!(
        m2["message"]["reply_snapshot"]["preview"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        MAX_QUOTE_PREVIEW_CHARS
    );

    // Unread count for Alice is 1 (msg2 from Bob), 0 for Bob.
    let (_, alice_convs) = srv
        .request_json(Method::GET, "/api/conversations", Some(&alice_tok), None)
        .await;
    assert_eq!(alice_convs["conversations"][0]["unread_count"], 1);
    let (_, bob_convs) = srv
        .request_json(Method::GET, "/api/conversations", Some(&bob_tok), None)
        .await;
    assert_eq!(bob_convs["conversations"][0]["unread_count"], 0);

    // FTS5 finds zephyr_secret for Alice & Bob, NOT for Eve.
    let (st, hits_alice) = srv
        .request_json(
            Method::GET,
            "/api/search/messages?q=zephyr_secret",
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hits_alice["hits"].as_array().unwrap().len(), 1);

    let (st, hits_eve) = srv
        .request_json(
            Method::GET,
            "/api/search/messages?q=zephyr_secret",
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(hits_eve["hits"].as_array().unwrap().is_empty());

    // Special FTS5 syntax chars must not error.
    let (st, _) = srv
        .request_json(
            Method::GET,
            "/api/search/messages?q=%22OR%20-NOT*:",
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Cross-account authorization checks for non-member Eve.
    let (st, _) = srv
        .request_json(
            Method::GET,
            &format!("/api/conversations/{direct_id}/messages"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages"),
            Some(&eve_tok),
            Some(json!({ "client_msg_id": "eve1", "msg_type": "text", "content": "intrude" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages/{msg1_id}/recall"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = srv
        .request_json(
            Method::GET,
            &format!("/api/search/messages?q=zephyr_secret&conv_id={direct_id}"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Non-admin peer Bob cannot recall Alice's message in 1v1.
    let (st, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages/{msg1_id}/recall"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Alice recalls msg1 within window.
    let (st, rec) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/messages/{msg1_id}/recall"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rec["message"]["content"], "");
    assert!(rec["message"]["recalled_at"].is_i64());
    assert_eq!(rec["message"]["conv_seq"], 1);

    // Recalled message disappears from FTS5 search.
    let (st, hits_after) = srv
        .request_json(
            Method::GET,
            "/api/search/messages?q=zephyr_secret",
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(hits_after["hits"].as_array().unwrap().is_empty());

    // Quote snapshot on msg2 remains intact & conv_seq stays contiguous (1, 2).
    let (st, list) = srv
        .request_json(
            Method::GET,
            &format!("/api/conversations/{direct_id}/messages"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let msgs = list["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["conv_seq"], 1);
    assert_eq!(msgs[0]["content"], "");
    assert_eq!(msgs[1]["conv_seq"], 2);
    assert_eq!(msgs[1]["reply_snapshot"]["sender_name"], "Alice");
    assert!(msgs[1]["reply_snapshot"]["preview"]
        .as_str()
        .unwrap()
        .starts_with("zephyr_secret"));

    // Mark read clears Alice's unread badge.
    let (st, read_res) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{direct_id}/read"),
            Some(&alice_tok),
            Some(json!({ "last_read_seq": 2 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(read_res["advanced"], true);
    assert_eq!(read_res["last_read_seq"], 2);

    let (_, alice_convs2) = srv
        .request_json(Method::GET, "/api/conversations", Some(&alice_tok), None)
        .await;
    assert_eq!(alice_convs2["conversations"][0]["unread_count"], 0);

    // Reusing client_msg_id in a different conversation fails with 409 conflict.
    let (_, grp) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&alice_tok),
            Some(json!({ "title": "Recall Lab", "member_ids": [bob_id, carol_id] })),
        )
        .await;
    let grp_id = grp["conversation"]["id"].as_str().unwrap().to_string();

    let (st, err) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "idem-1",
                "msg_type": "text",
                "content": "reused key"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "client_msg_id_conflict");

    // Carol sends a message in group; non-admin Bob cannot recall Carol's message, owner Alice can.
    let (_, cm) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages"),
            Some(&carol_tok),
            Some(json!({ "client_msg_id": "c-1", "msg_type": "text", "content": "oops" })),
        )
        .await;
    let carol_msg_id = cm["message"]["id"].as_str().unwrap().to_string();

    let (st, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages/{carol_msg_id}/recall"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, owner_rec) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages/{carol_msg_id}/recall"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(owner_rec["message"]["recalled_at"].is_i64());
}

#[tokio::test]
async fn recall_window_expiry_and_group_owner_override() {
    // 0-second recall window simulates an immediately expired sender window.
    let srv = TestServer::spawn(0).await;
    let (_alice_id, alice_tok) = srv.register("alice_w", "Alice").await;
    let (bob_id, bob_tok) = srv.register("bob_w", "Bob").await;

    let (_, grp) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&alice_tok),
            Some(json!({ "title": "Window Test", "member_ids": [bob_id] })),
        )
        .await;
    let grp_id = grp["conversation"]["id"].as_str().unwrap().to_string();

    let (_, bm) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages"),
            Some(&bob_tok),
            Some(json!({ "client_msg_id": "b-exp", "msg_type": "text", "content": "late" })),
        )
        .await;
    let bmsg_id = bm["message"]["id"].as_str().unwrap().to_string();

    tokio::time::sleep(std::time::Duration::from_millis(15)).await;

    // Sender Bob (member) cannot recall after window expired.
    let (st, err) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages/{bmsg_id}/recall"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(err["error"]["message"]
        .as_str()
        .unwrap()
        .contains("expired"));

    // Group owner Alice overrides and recalls successfully.
    let (st, rec) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{grp_id}/messages/{bmsg_id}/recall"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(rec["message"]["recalled_at"].is_i64());
}

#[tokio::test]
async fn pinned_order_pagination_sync_batches_and_retention_reset() {
    let srv = TestServer::spawn(120).await;
    let (_alice_id, alice_tok) = srv.register("alice_s", "Alice").await;
    let (bob_id, _bob_tok) = srv.register("bob_s", "Bob").await;
    let (carol_id, _carol_tok) = srv.register("carol_s", "Carol").await;

    let (_, d1) = srv
        .request_json(
            Method::POST,
            "/api/conversations/direct",
            Some(&alice_tok),
            Some(json!({ "peer_id": bob_id })),
        )
        .await;
    let conv_bob = d1["conversation"]["id"].as_str().unwrap().to_string();

    let (_, d2) = srv
        .request_json(
            Method::POST,
            "/api/conversations/direct",
            Some(&alice_tok),
            Some(json!({ "peer_id": carol_id })),
        )
        .await;
    let conv_carol = d2["conversation"]["id"].as_str().unwrap().to_string();

    // Send 5 messages to Bob's conv.
    for i in 1..=5 {
        let (st, _) = srv
            .request_json(
                Method::POST,
                &format!("/api/conversations/{conv_bob}/messages"),
                Some(&alice_tok),
                Some(json!({
                    "client_msg_id": format!("batch-{i}"),
                    "msg_type": "text",
                    "content": format!("msg {i}")
                })),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    // Pin Carol's older conversation -> appears before Bob's newer one!
    let (st, pref) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{conv_carol}/preferences"),
            Some(&alice_tok),
            Some(json!({ "pinned": true, "muted": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pref["conversation"]["pinned"], true);
    assert_eq!(pref["conversation"]["muted"], true);

    let (st, page1) = srv
        .request_json(
            Method::GET,
            "/api/conversations?limit=1",
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page1["conversations"][0]["id"], conv_carol);
    let cursor = page1["next_cursor"].as_str().unwrap();

    let (st, page2) = srv
        .request_json(
            Method::GET,
            &format!("/api/conversations?limit=1&cursor={cursor}"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page2["conversations"][0]["id"], conv_bob);
    assert!(page2["next_cursor"].is_null());

    // History pagination (before_seq / after_seq).
    let (st, hist) = srv
        .request_json(
            Method::GET,
            &format!("/api/conversations/{conv_bob}/messages?before_seq=4&limit=2"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hist["has_more"], true);
    let seqs: Vec<i64> = hist["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["conv_seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![2, 3]);

    // Sync diff limit validation (> 200 rejected).
    let (st, _) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_tok),
            Some(json!({ "after_seq": 0, "limit": 201 })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Sync diff batched catch-up collects all events gap-free.
    let mut after = 0i64;
    let mut collected = Vec::new();
    let mut latest;
    loop {
        let (st, diff) = srv
            .request_json(
                Method::POST,
                "/api/sync/diff",
                Some(&alice_tok),
                Some(json!({ "after_seq": after, "limit": 3 })),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(diff["reset_required"], false);
        latest = diff["latest_seq"].as_i64().unwrap();
        for ev in diff["events"].as_array().unwrap() {
            let s = ev["user_sync_seq"].as_i64().unwrap();
            collected.push(s);
            after = s;
        }
        if !diff["has_more"].as_bool().unwrap() {
            break;
        }
    }
    assert_eq!(after, latest);
    assert_eq!(collected, (1..=latest).collect::<Vec<_>>());

    // Prune keeping only last 2 events per user -> after_seq = 0 requires reset!
    let pruned = srv
        .state
        .repo
        .prune_sync_events(now_ms(), 30, 2)
        .await
        .expect("prune");
    assert!(pruned > 0);

    let (st, reset_diff) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_tok),
            Some(json!({ "after_seq": 0, "limit": 50 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_diff["reset_required"], true);
    assert_eq!(reset_diff["latest_seq"], latest);
    assert!(reset_diff["events"].as_array().unwrap().is_empty());

    // Valid tail catch-up starting at latest - 2 still works.
    let (st, tail_diff) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_tok),
            Some(json!({ "after_seq": latest - 2, "limit": 50 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tail_diff["reset_required"], false);
    assert_eq!(tail_diff["events"].as_array().unwrap().len(), 2);

    // Client ahead of server also signals reset_required.
    let (st, ahead_diff) = srv
        .request_json(
            Method::POST,
            "/api/sync/diff",
            Some(&alice_tok),
            Some(json!({ "after_seq": latest + 100, "limit": 50 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ahead_diff["reset_required"], true);
}
