use std::net::SocketAddr;
use std::path::Path;

use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use renhe_core::now_sec;
use renhe_server::media::sign_media_token_at;
use renhe_server::{build_app, RateLimitConfig, RunMode, ServerConfig};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpStream;

const TEST_MEDIA_KEY: &[u8] = b"test-media-sign-key-at-least-32-bytes!";

struct TestServer {
    tmp: TempDir,
    addr: SocketAddr,
}

impl TestServer {
    async fn spawn(max_upload_bytes: usize, media_accel_prefix: Option<String>) -> Self {
        let tmp = TempDir::new().expect("create temp dir");
        let config = ServerConfig {
            mode: RunMode::Prod,
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            data_dir: tmp.path().to_path_buf(),
            static_dir: None,
            jwt_secret: b"test-jwt-secret-key-at-least-32-bytes!".to_vec(),
            media_sign_key: TEST_MEDIA_KEY.to_vec(),
            max_upload_bytes,
            recall_window_sec: 120,
            media_accel_prefix,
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

        let (router, _state) = build_app(config).expect("build app");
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

        Self { tmp, addr }
    }

    async fn send_raw(
        &self,
        req: Request<Full<Bytes>>,
    ) -> (StatusCode, http::HeaderMap, Bytes) {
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
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, headers, bytes)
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
        let (status, _, bytes) = self.send_raw(req).await;
        let json: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("non-json response ({status}): {e}: {:?}", bytes));
        (status, json)
    }

    async fn upload_multipart(
        &self,
        bearer: &str,
        filename: &str,
        claimed_mime: &str,
        file_bytes: &[u8],
        duration_ms: Option<u64>,
    ) -> (StatusCode, Value) {
        let boundary = "----renheTestBoundary7MA4YWxkTrZu0gW";
        let mut body = Vec::new();
        if let Some(dur) = duration_ms {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"duration_ms\"\r\n\r\n{dur}\r\n"
                )
                .as_bytes(),
            );
        }
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {claimed_mime}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(file_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/media/upload")
            .header("host", self.addr.to_string())
            .header("authorization", format!("Bearer {bearer}"))
            .header(
                "content-type",
                format!("multipart/form-data; boundary=\"{boundary}\""),
            )
            .body(Full::new(Bytes::from(body)))
            .unwrap();
        let (status, _, bytes) = self.send_raw(req).await;
        let json: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("non-json upload response ({status}): {e}: {:?}", bytes));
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
                    "device_name": "media-test-device",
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

    fn media_dir(&self) -> std::path::PathBuf {
        self.tmp.path().join("media")
    }
}

fn count_files(dir: &Path) -> (usize, usize) {
    let mut blobs = 0usize;
    let mut temps = 0usize;
    if !dir.exists() {
        return (0, 0);
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        for entry in std::fs::read_dir(cur).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with(".tmp-") {
                    temps += 1;
                } else {
                    blobs += 1;
                }
            }
        }
    }
    (blobs, temps)
}

fn sample_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder
    out.extend_from_slice(b"IDATfake-pixel-bytes-0123456789");
    out
}

#[tokio::test]
async fn media_upload_dedup_dimensions_and_range_delivery() {
    let srv = TestServer::spawn(25 * 1024 * 1024, None).await;
    let (_, alice_tok) = srv.register("alice", "Alice").await;

    let png = sample_png(640, 480);

    // 1. First upload stores blob and extracts dimensions
    let (status, up1) = srv
        .upload_multipart(&alice_tok, "photo.PNG", "application/octet-stream", &png, None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{up1}");
    let sha = up1["sha256"].as_str().unwrap().to_string();
    assert_eq!(up1["mime"], "image/png");
    assert_eq!(up1["original_ext"], "png");
    assert_eq!(up1["is_inline_safe"], true);
    assert_eq!(up1["width"], 640);
    assert_eq!(up1["height"], 480);
    assert_eq!(up1["deduplicated"], false);
    assert_eq!(up1["size_bytes"], png.len() as u64);

    // 2. Identical upload deduplicates to a single blob on disk with zero temp files
    let (status, up2) = srv
        .upload_multipart(&alice_tok, "copy.png", "image/png", &png, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{up2}");
    assert_eq!(up2["sha256"], sha);
    assert_eq!(up2["deduplicated"], true);
    assert_eq!(count_files(&srv.media_dir()), (1, 0));

    // 3. Unauthenticated GET rejected with 401
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{sha}"))
        .header("host", srv.addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 4. Sign URL and fetch inline with immutable cache headers
    let (status, sign) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{sha}/sign"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sign}");
    let signed_url = sign["url"].as_str().unwrap().to_string();
    let token = sign["token"].as_str().unwrap().to_string();

    let req = Request::builder()
        .method(Method::GET)
        .uri(&signed_url)
        .header("host", srv.addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, headers, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_ref(), png.as_slice());
    assert_eq!(headers.get("content-type").unwrap(), "image/png");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert!(headers
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("inline;"));
    assert_eq!(
        headers.get("cache-control").unwrap(),
        "private, max-age=31536000, immutable"
    );
    let etag = headers.get("etag").unwrap().to_str().unwrap().to_string();
    assert_eq!(etag, format!("\"{sha}\""));

    // 5. Conditional If-None-Match returns 304 Not Modified
    let req = Request::builder()
        .method(Method::GET)
        .uri(&signed_url)
        .header("host", srv.addr.to_string())
        .header("if-none-match", &etag)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());

    // 6. Range request returns 206 Partial Content
    let req = Request::builder()
        .method(Method::GET)
        .uri(&signed_url)
        .header("host", srv.addr.to_string())
        .header("range", "bytes=0-7")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, headers, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body.as_ref(), &png[0..8]);
    assert_eq!(
        headers.get("content-range").unwrap(),
        format!("bytes 0-7/{}", png.len()).as_str()
    );

    // Suffix range
    let req = Request::builder()
        .method(Method::GET)
        .uri(&signed_url)
        .header("host", srv.addr.to_string())
        .header("range", "bytes=-5")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body.as_ref(), &png[png.len() - 5..]);

    // Unsatisfiable range returns 416
    let req = Request::builder()
        .method(Method::GET)
        .uri(&signed_url)
        .header("host", srv.addr.to_string())
        .header("range", "bytes=99999-100000")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);

    // 7. Tampered, expired, and cross-object signed tokens rejected with 403
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{sha}?token={token}tamper"))
        .header("host", srv.addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let expired_tok = sign_media_token_at(TEST_MEDIA_KEY, &sha, now_sec() - 5).unwrap();
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{sha}?token={expired_tok}"))
        .header("host", srv.addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let other_sha = "f".repeat(64);
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{other_sha}?token={token}"))
        .header("host", srv.addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 8. Bearer token also works directly on GET /api/media/:sha256
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {alice_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_ref(), png.as_slice());
}

#[tokio::test]
async fn disguised_svg_html_and_pdf_are_sandboxed_attachments() {
    let srv = TestServer::spawn(25 * 1024 * 1024, None).await;
    let (_, alice_tok) = srv.register("alice", "Alice").await;

    let cases: &[(&str, &str, &[u8], &str)] = &[
        (
            "innocent.png",
            "image/png",
            br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"></svg>"#,
            "image/svg+xml",
        ),
        (
            "vacation.jpg",
            "image/jpeg",
            br#"<!DOCTYPE html><html><body><script>alert(1)</script></body></html>"#,
            "text/html",
        ),
        (
            "report.pdf",
            "application/pdf",
            b"%PDF-1.7\n1 0 obj<<>>endobj\n",
            "application/pdf",
        ),
    ];

    for (filename, claimed_mime, payload, expected_mime) in cases {
        let (status, up) = srv
            .upload_multipart(&alice_tok, filename, claimed_mime, payload, None)
            .await;
        assert_eq!(status, StatusCode::CREATED, "failed for {filename}: {up}");
        assert_eq!(up["mime"], *expected_mime, "wrong mime for {filename}");
        assert_eq!(up["is_inline_safe"], false, "{filename} must not be inline-safe");

        let sha = up["sha256"].as_str().unwrap();
        let (status, sign) = srv
            .request_json(
                Method::POST,
                &format!("/api/media/{sha}/sign"),
                Some(&alice_tok),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);

        let req = Request::builder()
            .method(Method::GET)
            .uri(sign["url"].as_str().unwrap())
            .header("host", srv.addr.to_string())
            .body(Full::new(Bytes::new()))
            .unwrap();
        let (status, headers, body) = srv.send_raw(req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_ref(), *payload);
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(headers.get("content-security-policy").unwrap(), "sandbox");
        assert!(
            headers
                .get("content-disposition")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("attachment;"),
            "{filename} must be served as attachment"
        );
    }
}

#[tokio::test]
async fn oversized_empty_and_traversal_requests_fail_cleanly() {
    let srv = TestServer::spawn(1024, None).await;
    let (_, alice_tok) = srv.register("alice", "Alice").await;

    // 1. Oversized file slightly over 1024 bytes (passes HTTP body cap, caught by multipart file limit)
    let too_big = vec![b'x'; 1025];
    let (status, err) = srv
        .upload_multipart(&alice_tok, "big.bin", "application/octet-stream", &too_big, None)
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{err}");
    assert_eq!(err["error"]["code"], "payload_too_large");

    // 2. Way oversized file (caught by streaming body limit)
    let way_too_big = vec![b'y'; 100 * 1024];
    let (status, err) = srv
        .upload_multipart(&alice_tok, "huge.bin", "application/octet-stream", &way_too_big, None)
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{err}");
    assert_eq!(err["error"]["code"], "payload_too_large");

    // 3. Empty file rejected
    let (status, err) = srv
        .upload_multipart(&alice_tok, "empty.bin", "application/octet-stream", &[], None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");

    // Ensure zero blobs or temp files left on disk
    assert_eq!(count_files(&srv.media_dir()), (0, 0));

    // 4. Malformed / path-traversal SHA-256 rejected cleanly before touching filesystem
    let bad_paths = [
        "/api/media/not-a-sha256",
        "/api/media/..%2F..%2Fetc%2Fpasswd",
        "/api/media/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ];
    for p in bad_paths {
        let req = Request::builder()
            .method(Method::GET)
            .uri(p)
            .header("host", srv.addr.to_string())
            .header("authorization", format!("Bearer {alice_tok}"))
            .body(Full::new(Bytes::new()))
            .unwrap();
        let (status, _, _) = srv.send_raw(req).await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
            "unexpected status {status} for {p}"
        );
    }
}

#[tokio::test]
async fn accel_redirect_preserves_sandbox_headers() {
    let srv = TestServer::spawn(25 * 1024 * 1024, Some("/_internal_media".into())).await;
    let (_, alice_tok) = srv.register("alice", "Alice").await;

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
    let (status, up) = srv
        .upload_multipart(&alice_tok, "icon.svg", "image/svg+xml", svg, None)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let sha = up["sha256"].as_str().unwrap();

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {alice_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, headers, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_empty());
    assert_eq!(
        headers.get("x-accel-redirect").unwrap(),
        format!("/_internal_media/{}/{}/{}", &sha[..2], &sha[2..4], sha).as_str()
    );
    assert_eq!(headers.get("content-security-policy").unwrap(), "sandbox");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert!(headers
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("attachment;"));
}

#[tokio::test]
async fn message_and_avatar_media_references_are_validated() {
    let srv = TestServer::spawn(25 * 1024 * 1024, None).await;
    let (alice_id, alice_tok) = srv.register("alice", "Alice").await;
    let (bob_id, bob_tok) = srv.register("bob", "Bob").await;
    let (_, eve_tok) = srv.register("eve", "Eve").await;

    // Create a group conversation with Alice (owner) and Bob
    let (status, grp) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&alice_tok),
            Some(json!({ "title": "Media Room", "member_ids": [bob_id] })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let conv_id = grp["conversation"]["id"].as_str().unwrap().to_string();

    let fake_sha = "0123456789abcdef".repeat(4);

    // Non-existent media_sha256 rejected on message send
    let (status, err) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "missing-img-1",
                "msg_type": "image",
                "content": "",
                "media_sha256": fake_sha
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");

    // Non-existent avatar_sha256 rejected on PATCH /api/me and PATCH /api/conversations/:id
    let (status, _) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": fake_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{conv_id}"),
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": fake_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Upload real PNG, Ogg voice clip, PDF file, and SVG
    let png = sample_png(128, 128);
    let (_, img_up) = srv
        .upload_multipart(&alice_tok, "pic.png", "image/png", &png, None)
        .await;
    let img_sha = img_up["sha256"].as_str().unwrap().to_string();

    let ogg = b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00fake-opus-voice-clip";
    let (status, voice_up) = srv
        .upload_multipart(&bob_tok, "clip.ogg", "audio/ogg", ogg, Some(3450))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(voice_up["mime"], "audio/ogg");
    assert_eq!(voice_up["is_inline_safe"], true);
    assert_eq!(voice_up["duration_ms"], 3450);
    let voice_sha = voice_up["sha256"].as_str().unwrap().to_string();

    let pdf = b"%PDF-1.7\n%renhe\n";
    let (_, file_up) = srv
        .upload_multipart(&alice_tok, "notes.pdf", "application/pdf", pdf, None)
        .await;
    let file_sha = file_up["sha256"].as_str().unwrap().to_string();

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let (_, svg_up) = srv
        .upload_multipart(&alice_tok, "bad.svg", "image/svg+xml", svg, None)
        .await;
    let svg_sha = svg_up["sha256"].as_str().unwrap().to_string();

    // SVG cannot be used as user or group avatar
    let (status, _) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": svg_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{conv_id}"),
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": svg_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid PNG works as user & group avatar
    let (status, me) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": img_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["id"], alice_id);
    assert_eq!(me["avatar_sha256"], img_sha);

    let (status, grp_upd) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{conv_id}"),
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": img_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grp_upd["conversation"]["avatar_sha256"], img_sha);

    // Valid image, voice, and file messages succeed
    let (status, m_img) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "img-1",
                "msg_type": "image",
                "content": "",
                "media_sha256": img_sha,
                "media_meta_json": r#"{"width":128,"height":128,"mime":"image/png"}"#
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{m_img}");

    let (status, m_voice) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&bob_tok),
            Some(json!({
                "client_msg_id": "voice-1",
                "msg_type": "voice",
                "content": "",
                "media_sha256": voice_sha,
                "media_meta_json": r#"{"duration_ms":3450,"mime":"audio/ogg"}"#
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{m_voice}");

    let (status, m_file) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "file-1",
                "msg_type": "file",
                "content": "",
                "media_sha256": file_sha,
                "media_meta_json": r#"{"file_name":"notes.pdf","mime":"application/pdf"}"#
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{m_file}");

    // Non-member Eve receives 403 before media lookup (cannot probe media hashes)
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{conv_id}/messages"),
            Some(&eve_tok),
            Some(json!({
                "client_msg_id": "eve-probe",
                "msg_type": "image",
                "content": "",
                "media_sha256": fake_sha
            })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn media_acl_blocks_cross_user_idor_and_preserves_legit_access() {
    let srv = TestServer::spawn(25 * 1024 * 1024, None).await;
    let (_alice_id, alice_tok) = srv.register("alice_acl", "Alice").await;
    let (bob_id, bob_tok) = srv.register("bob_acl", "Bob").await;
    let (_eve_id, eve_tok) = srv.register("eve_acl", "Eve").await;

    // 1. Alice uploads a private image not yet attached to any conversation.
    let secret_png = sample_png(96, 64);
    let (status, up) = srv
        .upload_multipart(&alice_tok, "secret.png", "image/png", &secret_png, None)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let secret_sha = up["sha256"].as_str().unwrap().to_string();

    // 2. Eve cannot sign, Bearer-GET, attach to a message, or steal as avatar -> all 403.
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{secret_sha}/sign"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{secret_sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {eve_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&eve_tok),
            Some(json!({ "avatar_sha256": secret_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Even in Eve's own group, Eve cannot attach Alice's private sha256 to a message.
    let (status, eve_grp) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&eve_tok),
            Some(json!({ "title": "Eve Room", "member_ids": [] })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let eve_conv_id = eve_grp["conversation"]["id"].as_str().unwrap().to_string();

    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{eve_conv_id}/messages"),
            Some(&eve_tok),
            Some(json!({
                "client_msg_id": "eve-steal-1",
                "msg_type": "image",
                "content": "",
                "media_sha256": secret_sha
            })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = srv
        .request_json(
            Method::PATCH,
            &format!("/api/conversations/{eve_conv_id}"),
            Some(&eve_tok),
            Some(json!({ "avatar_sha256": secret_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Alice shares the image in a group with Bob -> Bob CAN sign and download it (with Cache-Control: private).
    let (status, ab_grp) = srv
        .request_json(
            Method::POST,
            "/api/conversations/group",
            Some(&alice_tok),
            Some(json!({ "title": "Alice Bob", "member_ids": [bob_id] })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let ab_conv_id = ab_grp["conversation"]["id"].as_str().unwrap().to_string();

    let (status, sent) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{ab_conv_id}/messages"),
            Some(&alice_tok),
            Some(json!({
                "client_msg_id": "ab-img-1",
                "msg_type": "image",
                "content": "",
                "media_sha256": secret_sha
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let sent_msg_id = sent["message"]["id"].as_str().unwrap().to_string();

    let (status, bob_sign) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{secret_sha}/sign"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{bob_sign}");

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{secret_sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {bob_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, headers, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_ref(), secret_png.as_slice());
    assert_eq!(
        headers.get("cache-control").unwrap(),
        "private, max-age=31536000, immutable"
    );

    // Non-member Eve still gets 403.
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{secret_sha}/sign"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 4. Recalling the message revokes Bob's access again (since Bob never uploaded the bytes).
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/conversations/{ab_conv_id}/messages/{sent_msg_id}/recall"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{secret_sha}/sign"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 5. If Bob independently uploads the exact same bytes (dedup hit), Bob gains uploader ACL.
    let (status, bob_up) = srv
        .upload_multipart(&bob_tok, "bob-copy.png", "image/png", &secret_png, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bob_up["deduplicated"], true);
    assert_eq!(bob_up["sha256"], secret_sha);

    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{secret_sha}/sign"),
            Some(&bob_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Eve still has no access.
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{secret_sha}/sign"),
            Some(&eve_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn avatar_media_acl_requires_accepted_friendship() {
    let srv = TestServer::spawn(25 * 1024 * 1024, None).await;
    let (alice_id, alice_tok) = srv.register("alice_av", "Alice").await;
    let (pending_id, pending_tok) = srv.register("pending_av", "Pending").await;
    let (blocked_id, blocked_tok) = srv.register("blocked_av", "Blocked").await;
    let (friend_id, friend_tok) = srv.register("friend_av", "Friend").await;

    // Alice uploads and sets her avatar.
    let avatar_png = sample_png(64, 64);
    let (status, up) = srv
        .upload_multipart(&alice_tok, "avatar.png", "image/png", &avatar_png, None)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let avatar_sha = up["sha256"].as_str().unwrap().to_string();

    let (status, _) = srv
        .request_json(
            Method::PATCH,
            "/api/me",
            Some(&alice_tok),
            Some(json!({ "avatar_sha256": avatar_sha })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Pending user sends a friend request: pending user sees `pending_out`, Alice sees `pending_in`.
    let (status, _) = srv
        .request_json(
            Method::POST,
            "/api/friends/request",
            Some(&pending_tok),
            Some(json!({ "user_id": alice_id })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // pending_out must be rejected (403) when signing or fetching Alice's avatar.
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{avatar_sha}/sign"),
            Some(&pending_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{avatar_sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {pending_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Flip perspective so pending_av has status = 'pending_in' toward Alice -> still 403.
    let db_path = srv.tmp.path().join("renhe.db");
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open db");
        conn.execute(
            "UPDATE friendships SET status = 'pending_in' WHERE user_id = ?1 AND peer_id = ?2",
            rusqlite::params![pending_id, alice_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO friendships (user_id, peer_id, status, remark, created_at, updated_at)
             VALUES (?1, ?2, 'blocked', NULL, 1000, 1000)",
            rusqlite::params![blocked_id, alice_id],
        )
        .unwrap();
    }

    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{avatar_sha}/sign"),
            Some(&pending_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // blocked relationship must also be rejected (403).
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{avatar_sha}/sign"),
            Some(&blocked_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{avatar_sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {blocked_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, _) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Accepted friend CAN sign and download Alice's avatar (200).
    let (status, _) = srv
        .request_json(
            Method::POST,
            "/api/friends/request",
            Some(&friend_tok),
            Some(json!({ "user_id": alice_id })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/friends/{friend_id}/accept"),
            Some(&alice_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = srv
        .request_json(
            Method::POST,
            &format!("/api/media/{avatar_sha}/sign"),
            Some(&friend_tok),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/media/{avatar_sha}"))
        .header("host", srv.addr.to_string())
        .header("authorization", format!("Bearer {friend_tok}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let (status, _, body) = srv.send_raw(req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_ref(), avatar_png.as_slice());
}
