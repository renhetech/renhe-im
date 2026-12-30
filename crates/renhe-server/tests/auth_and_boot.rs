use std::net::SocketAddr;
use std::process::Command;

use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use renhe_core::{now_ms, now_sec, REFRESH_TOKEN_TTL_SEC};
use renhe_server::auth::AuthService;
use renhe_server::{
    build_app, spawn_maintenance_tasks_with_interval, AppState, RateLimitConfig, RunMode,
    ServerConfig,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpStream;

struct TestServer {
    _tmp: TempDir,
    addr: SocketAddr,
    state: AppState,
}

impl TestServer {
    async fn spawn(rate_limits: RateLimitConfig) -> Self {
        Self::spawn_with_proxy(rate_limits, false).await
    }

    async fn spawn_with_proxy(rate_limits: RateLimitConfig, trust_proxy_headers: bool) -> Self {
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
            ntfy_url: None,
            trust_proxy_headers,
            rate_limits,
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

    async fn send(&self, req: Request<Full<Bytes>>) -> (StatusCode, Bytes) {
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
        (status, bytes)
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
        let (status, bytes) = self.send(req).await;
        let json: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("non-json response ({status}): {e}: {:?}", bytes));
        (status, json)
    }

    async fn request_raw(
        &self,
        method: Method,
        path: &str,
        content_type: &str,
        raw_body: &'static str,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", self.addr.to_string())
            .header("content-type", content_type)
            .body(Full::new(Bytes::from_static(raw_body.as_bytes())))
            .unwrap();
        let (status, bytes) = self.send(req).await;
        let json: Value = serde_json::from_slice(&bytes).expect("json error envelope");
        (status, json)
    }
}

#[tokio::test]
async fn health_and_error_envelopes() {
    let srv = TestServer::spawn(RateLimitConfig::default()).await;

    let (status, health) = srv
        .request_json(Method::GET, "/api/health", None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["status"], "ok");
    assert_eq!(health["cipher_mode"], "tls_only");
    assert_eq!(health["active_ws"], 0);
    assert!(health.get("jwt_secret").is_none());
    assert!(health.get("data_dir").is_none());

    // Unknown route returns standard JSON error envelope
    let (status, err) = srv
        .request_json(Method::GET, "/api/does-not-exist", None, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(err["error"]["code"], "not_found");
    assert!(err["error"]["message"].is_string());

    // Malformed JSON returns standard JSON error envelope
    let (status, err) = srv
        .request_raw(
            Method::POST,
            "/api/auth/login",
            "application/json",
            "{not valid json",
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");
}

#[tokio::test]
async fn full_auth_device_profile_ticket_lifecycle() {
    let srv = TestServer::spawn(RateLimitConfig::default()).await;

    // 1. Register Alice
    let (status, reg) = srv
        .request_json(
            Method::POST,
            "/api/auth/register",
            None,
            Some(json!({
                "handle": "Alice_01",
                "display_name": "Alice",
                "password": "super-secret-password",
                "device_name": "Mac Browser",
                "platform": "web"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(reg["user"]["handle"], "alice_01");
    assert_eq!(reg["user"]["display_name"], "Alice");
    assert_eq!(reg["device"]["platform"], "web");
    assert_eq!(reg["device"]["is_current"], true);
    let alice_token1 = reg["access_token"].as_str().unwrap().to_string();
    let alice_refresh1 = reg["refresh_token"].as_str().unwrap().to_string();
    let alice_dev1 = reg["device"]["id"].as_str().unwrap().to_string();

    // 2. Duplicate handle rejected (case-insensitive)
    let (status, err) = srv
        .request_json(
            Method::POST,
            "/api/auth/register",
            None,
            Some(json!({
                "handle": "alice_01",
                "display_name": "Alice Clone",
                "password": "another-password",
                "device_name": "Clone",
                "platform": "web"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "handle_taken");

    // 3. Invalid validation rejected with envelope
    let (status, err) = srv
        .request_json(
            Method::POST,
            "/api/auth/register",
            None,
            Some(json!({
                "handle": "ab",
                "display_name": "Short",
                "password": "short",
                "platform": "web"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");

    // 4. Login wrong password fails
    let (status, err) = srv
        .request_json(
            Method::POST,
            "/api/auth/login",
            None,
            Some(json!({
                "handle": "alice_01",
                "password": "wrong-password",
                "platform": "android"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "invalid_credentials");

    // 5. Login second device (RMX3708 Android)
    let (status, login2) = srv
        .request_json(
            Method::POST,
            "/api/auth/login",
            None,
            Some(json!({
                "handle": "alice_01",
                "password": "super-secret-password",
                "device_name": "RMX3708",
                "platform": "android"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let alice_token2 = login2["access_token"].as_str().unwrap().to_string();
    let alice_refresh2 = login2["refresh_token"].as_str().unwrap().to_string();
    let alice_dev2 = login2["device"]["id"].as_str().unwrap().to_string();
    assert_ne!(alice_dev1, alice_dev2);

    // 6. Refresh rotates refresh token and rejects old token
    let (status, refreshed) = srv
        .request_json(
            Method::POST,
            "/api/auth/refresh",
            None,
            Some(json!({
                "device_id": alice_dev1,
                "refresh_token": alice_refresh1
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let new_token1 = refreshed["access_token"].as_str().unwrap().to_string();
    let new_refresh1 = refreshed["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(new_refresh1, alice_refresh1);

    let (status, err) = srv
        .request_json(
            Method::POST,
            "/api/auth/refresh",
            None,
            Some(json!({
                "device_id": alice_dev1,
                "refresh_token": alice_refresh1
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "invalid_refresh");

    // 7. GET/PATCH /api/me
    let (status, me) = srv
        .request_json(Method::GET, "/api/me", Some(&new_token1), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["display_name"], "Alice");

    // Upload a real PNG avatar first (ticket 04 validates avatar references exist & are inline-safe images)
    let png_bytes: [u8; 33] = [
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
        0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x10,
        0x08, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    let boundary = "----renheauthavatar";
    let mut mp = Vec::new();
    mp.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"avatar.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    mp.extend_from_slice(&png_bytes);
    mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let upload_req = Request::builder()
        .method(Method::POST)
        .uri("/api/media/upload")
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {new_token1}"))
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(Full::new(Bytes::from(mp)))
        .unwrap();
    let (up_status, up_bytes) = srv.send(upload_req).await;
    assert_eq!(up_status, StatusCode::CREATED);
    let up_json: Value = serde_json::from_slice(&up_bytes).unwrap();
    let avatar_hash = up_json["sha256"].as_str().unwrap().to_string();

    let (status, updated) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&new_token1),
            Some(json!({
                "display_name": "Alice Renovated",
                "avatar_sha256": avatar_hash
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["display_name"], "Alice Renovated");
    assert_eq!(updated["avatar_sha256"], avatar_hash);

    // Invalid avatar hash rejected
    let (status, err) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&new_token1),
            Some(json!({ "avatar_sha256": "not-a-sha256" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");

    // Clearing avatar with null works
    let (status, cleared) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&new_token1),
            Some(json!({ "avatar_sha256": null })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(cleared["avatar_sha256"].is_null());

    // 8. WS ticket is single-use
    let (status, ticket_resp) = srv
        .request_json(Method::POST, "/api/auth/ws-ticket", Some(&new_token1), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ticket_resp["expires_in"], 30);
    let raw_ticket = ticket_resp["ticket"].as_str().unwrap();
    let ticket_hash = AuthService::hash_ws_ticket(raw_ticket);

    let first_use = srv
        .state
        .repo
        .consume_ws_ticket(&ticket_hash, now_sec())
        .await
        .unwrap();
    assert!(first_use.is_some());
    let second_use = srv
        .state
        .repo
        .consume_ws_ticket(&ticket_hash, now_sec())
        .await
        .unwrap();
    assert!(second_use.is_none());

    // 9. Device list & remote revocation
    let (status, list) = srv
        .request_json(Method::GET, "/api/devices", Some(&new_token1), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["devices"].as_array().unwrap().len(), 2);

    // Revoke device 2 from device 1
    let (status, rev) = srv
        .request_json(
            Method::DELETE,
            &format!("/api/devices/{alice_dev2}"),
            Some(&new_token1),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rev["ok"], true);

    // Device 2 access token & refresh token are immediately rejected
    let (status, err) = srv
        .request_json(Method::GET, "/api/me", Some(&alice_token2), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "device_revoked");

    let (status, err) = srv
        .request_json(
            Method::POST,
            "/api/auth/refresh",
            None,
            Some(json!({
                "device_id": alice_dev2,
                "refresh_token": alice_refresh2
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "device_revoked");

    // 10. Cross-account revocation blocked (register Bob)
    let (status, bob_reg) = srv
        .request_json(
            Method::POST,
            "/api/auth/register",
            None,
            Some(json!({
                "handle": "bob_01",
                "display_name": "Bob",
                "password": "bob-secret-password",
                "platform": "web"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let bob_token = bob_reg["access_token"].as_str().unwrap().to_string();

    let (status, err) = srv
        .request_json(
            Method::DELETE,
            &format!("/api/devices/{alice_dev1}"),
            Some(&bob_token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(err["error"]["code"], "not_found");

    // 11. Logout revokes current device
    let (status, logout) = srv
        .request_json(Method::POST, "/api/auth/logout", Some(&new_token1), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(logout["ok"], true);

    let (status, err) = srv
        .request_json(Method::GET, "/api/me", Some(&new_token1), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "device_revoked");

    // Original unused token1 is also rejected because its backing device is revoked
    let (status, _) = srv
        .request_json(Method::GET, "/api/me", Some(&alice_token1), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_rate_limiting_throttles_bursts() {
    let srv = TestServer::spawn(RateLimitConfig {
        login_burst: 2.0,
        login_per_sec: 0.01,
        register_burst: 5.0,
        register_per_sec: 1.0,
        refresh_burst: 10.0,
        refresh_per_sec: 1.0,
    })
    .await;

    let payload = json!({
        "handle": "nobody",
        "password": "wrong-password",
        "platform": "web"
    });

    let (s1, _) = srv
        .request_json(Method::POST, "/api/auth/login", None, Some(payload.clone()))
        .await;
    let (s2, _) = srv
        .request_json(Method::POST, "/api/auth/login", None, Some(payload.clone()))
        .await;
    let (s3, err3) = srv
        .request_json(Method::POST, "/api/auth/login", None, Some(payload))
        .await;

    assert_eq!(s1, StatusCode::UNAUTHORIZED);
    assert_eq!(s2, StatusCode::UNAUTHORIZED);
    assert_eq!(s3, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(err3["error"]["code"], "rate_limited");
}

#[test]
fn binary_refuses_to_boot_in_prod_without_secrets() {
    let bin = env!("CARGO_BIN_EXE_renhe-im-server");
    let tmp = TempDir::new().unwrap();

    let output = Command::new(bin)
        .env_remove("RENHE_MODE")
        .env_remove("RENHE_JWT_SECRET")
        .env_remove("RENHE_MEDIA_SIGN_KEY")
        .env("RENHE_DATA_DIR", tmp.path())
        .output()
        .expect("run renhe-im-server");

    assert!(!output.status.success(), "expected non-zero exit in prod without secrets");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("RENHE_JWT_SECRET"), "unexpected stderr: {stderr}");

    let short_output = Command::new(bin)
        .env_remove("RENHE_MODE")
        .env("RENHE_JWT_SECRET", "too-short")
        .env("RENHE_MEDIA_SIGN_KEY", "x".repeat(32))
        .env("RENHE_DATA_DIR", tmp.path())
        .output()
        .expect("run renhe-im-server");

    assert!(!short_output.status.success(), "expected non-zero exit with short secret");
    let stderr2 = String::from_utf8_lossy(&short_output.stderr);
    assert!(stderr2.contains("too short"), "unexpected stderr: {stderr2}");
}

#[tokio::test]
async fn expired_refresh_token_is_rejected_with_401() {
    let srv = TestServer::spawn(RateLimitConfig::default()).await;

    let (status, reg) = srv
        .request_json(
            Method::POST,
            "/api/auth/register",
            None,
            Some(json!({
                "handle": "exp_user",
                "display_name": "Expiry User",
                "password": "super-secret-password",
                "device_name": "Old Phone",
                "platform": "android"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let device_id = reg["device"]["id"].as_str().unwrap().to_string();
    let refresh_token = reg["refresh_token"].as_str().unwrap().to_string();

    // Backdate device last_seen_at past REFRESH_TOKEN_TTL_SEC.
    let db_path = srv._tmp.path().join("renhe.db");
    let expired_ts = now_ms() - (REFRESH_TOKEN_TTL_SEC + 60) * 1000;
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open db");
        conn.execute(
            "UPDATE devices SET last_seen_at = ?1 WHERE id = ?2",
            rusqlite::params![expired_ts, device_id],
        )
        .expect("backdate last_seen_at");
    }

    // REST /api/auth/refresh must reject with 401 refresh_expired.
    let (status, err) = srv
        .request_json(
            Method::POST,
            "/api/auth/refresh",
            None,
            Some(json!({
                "device_id": device_id,
                "refresh_token": refresh_token
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{err}");
    assert_eq!(err["error"]["code"], "refresh_expired");

    // Repository atomic guard rotate_device_refresh must also reject directly.
    let err = srv
        .state
        .repo
        .rotate_device_refresh(&device_id, "new_hash", now_ms())
        .await
        .unwrap_err();
    assert_eq!(err.code(), "refresh_expired");
}

#[tokio::test]
async fn client_ip_rate_limiting_respects_trusted_proxy_flag() {
    let strict_rl = RateLimitConfig {
        login_burst: 1.0,
        login_per_sec: 0.001,
        register_burst: 5.0,
        register_per_sec: 1.0,
        refresh_burst: 10.0,
        refresh_per_sec: 1.0,
    };

    async fn post_login_with_xff(srv: &TestServer, xff: &str) -> (StatusCode, Bytes) {
        let body = serde_json::to_vec(&json!({
            "handle": "victim_handle",
            "password": "wrong-password",
            "platform": "web"
        }))
        .unwrap();
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header("host", srv.addr.to_string())
            .header("content-type", "application/json")
            .header("x-forwarded-for", xff)
            .body(Full::new(Bytes::from(body)))
            .unwrap();
        srv.send(req).await
    }

    // 1. Default trust_proxy_headers=false ignores spoofed X-Forwarded-For.
    let untrusted = TestServer::spawn_with_proxy(strict_rl.clone(), false).await;
    let (s1, _) = post_login_with_xff(&untrusted, "203.0.113.10").await;
    let (s2, _) = post_login_with_xff(&untrusted, "198.51.100.20").await;
    assert_eq!(s1, StatusCode::UNAUTHORIZED);
    assert_eq!(s2, StatusCode::TOO_MANY_REQUESTS);

    // 2. trust_proxy_headers=true isolates clients by right-most XFF IP.
    let trusted = TestServer::spawn_with_proxy(strict_rl, true).await;
    let (s1, _) = post_login_with_xff(&trusted, "203.0.113.10").await;
    let (s2, _) = post_login_with_xff(&trusted, "198.51.100.20").await;
    assert_eq!(s1, StatusCode::UNAUTHORIZED);
    assert_eq!(s2, StatusCode::UNAUTHORIZED);

    // Spoofing leading entry while proxy appends same real IP still throttles.
    let (s3, _) = post_login_with_xff(&trusted, "192.0.2.99, 203.0.113.10").await;
    assert_eq!(s3, StatusCode::TOO_MANY_REQUESTS);

    // Multi-header X-Forwarded-For uses right-most header appended by proxy.
    let body = serde_json::to_vec(&json!({
        "handle": "victim_handle",
        "password": "wrong-password",
        "platform": "web"
    }))
    .unwrap();
    let req_multi = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header("host", trusted.addr.to_string())
        .header("content-type", "application/json")
        .header("x-forwarded-for", "198.51.100.77")
        .header("x-forwarded-for", "203.0.113.10")
        .body(Full::new(Bytes::from(body.clone())))
        .unwrap();
    let (s_multi, _) = trusted.send(req_multi).await;
    assert_eq!(s_multi, StatusCode::TOO_MANY_REQUESTS);

    // X-Real-IP fallback works when X-Forwarded-For is absent.
    let req_real_ip = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header("host", trusted.addr.to_string())
        .header("content-type", "application/json")
        .header("x-real-ip", "203.0.113.55")
        .body(Full::new(Bytes::from(body.clone())))
        .unwrap();
    let (s_real_1, _) = trusted.send(req_real_ip).await;
    assert_eq!(s_real_1, StatusCode::UNAUTHORIZED);

    let req_real_ip_2 = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header("host", trusted.addr.to_string())
        .header("content-type", "application/json")
        .header("x-real-ip", "203.0.113.55")
        .body(Full::new(Bytes::from(body)))
        .unwrap();
    let (s_real_2, _) = trusted.send(req_real_ip_2).await;
    assert_eq!(s_real_2, StatusCode::TOO_MANY_REQUESTS);

    // Direct ClientIp check: untrusted public peer & missing ConnectInfo fail closed.
    use axum::extract::{ConnectInfo, FromRequestParts};
    use renhe_server::routes::ClientIp;

    let mut req_pub = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header("x-forwarded-for", "198.51.100.99")
        .header("x-real-ip", "198.51.100.88")
        .body(())
        .unwrap();
    req_pub
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([198, 51, 100, 1], 45678))));
    let (mut parts_pub, _) = req_pub.into_parts();
    let ip_pub = ClientIp::from_request_parts(&mut parts_pub, &trusted.state)
        .await
        .unwrap();
    assert_eq!(ip_pub.0, "198.51.100.1");

    let req_none = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header("x-forwarded-for", "198.51.100.99")
        .header("x-real-ip", "198.51.100.88")
        .body(())
        .unwrap();
    let (mut parts_none, _) = req_none.into_parts();
    let ip_none = ClientIp::from_request_parts(&mut parts_none, &trusted.state)
        .await
        .unwrap();
    assert_eq!(ip_none.0, "local");
}

#[tokio::test]
async fn scheduled_maintenance_prunes_stale_sync_events_and_ws_tickets() {
    let srv = TestServer::spawn(RateLimitConfig::default()).await;

    let (status, reg) = srv
        .request_json(
            Method::POST,
            "/api/auth/register",
            None,
            Some(json!({
                "handle": "maint_user",
                "display_name": "Maint User",
                "password": "super-secret-password",
                "platform": "web"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let user_id = reg["user"]["id"].as_str().unwrap().to_string();
    let device_id = reg["device"]["id"].as_str().unwrap().to_string();

    let db_path = srv._tmp.path().join("renhe.db");
    let old_ms = now_ms() - 40 * 86_400_000;
    let fresh_ms = now_ms();
    let old_sec = now_sec() - 3600;
    let fresh_sec = now_sec() + 300;
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open db");
        conn.execute(
            "INSERT INTO sync_events (user_id, user_sync_seq, event_type, conv_id, payload_json, created_at)
             VALUES (?1, 1, 'profile_update', NULL, '{}', ?2)",
            rusqlite::params![user_id, old_ms],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_events (user_id, user_sync_seq, event_type, conv_id, payload_json, created_at)
             VALUES (?1, 2, 'profile_update', NULL, '{}', ?2)",
            rusqlite::params![user_id, fresh_ms],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ws_tickets (ticket_hash, user_id, device_id, expires_at, used_at)
             VALUES ('expired_hash_1', ?1, ?2, ?3, NULL)",
            rusqlite::params![user_id, device_id, old_sec],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ws_tickets (ticket_hash, user_id, device_id, expires_at, used_at)
             VALUES ('fresh_hash_1', ?1, ?2, ?3, NULL)",
            rusqlite::params![user_id, device_id, fresh_sec],
        )
        .unwrap();
    }

    let handle = spawn_maintenance_tasks_with_interval(
        srv.state.clone(),
        std::time::Duration::from_millis(50),
    );
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    handle.abort();

    let conn = rusqlite::Connection::open(&db_path).expect("open db");
    let expired_sync_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sync_events WHERE user_id = ?1 AND user_sync_seq = 1",
            rusqlite::params![user_id],
            |r| r.get(0),
        )
        .unwrap();
    let fresh_sync_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sync_events WHERE user_id = ?1 AND user_sync_seq = 2",
            rusqlite::params![user_id],
            |r| r.get(0),
        )
        .unwrap();
    let expired_ticket_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM ws_tickets WHERE ticket_hash = 'expired_hash_1'", [], |r| r.get(0))
        .unwrap();
    let fresh_ticket_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM ws_tickets WHERE ticket_hash = 'fresh_hash_1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(expired_sync_count, 0);
    assert_eq!(fresh_sync_count, 1);
    assert_eq!(expired_ticket_count, 0);
    assert_eq!(fresh_ticket_count, 1);
}
