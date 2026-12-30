use std::net::SocketAddr;

use http::StatusCode;
use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::Request;
use hyper_util::rt::TokioIo;
use renhe_server::{build_app, RunMode, ServerConfig};
use tempfile::TempDir;
use tokio::net::TcpStream;

async fn spawn_static_server(
) -> (SocketAddr, TempDir, TempDir, tokio::task::JoinHandle<()>) {
    let data_dir = TempDir::new().unwrap();
    let static_dir = TempDir::new().unwrap();

    // Create a minimal representative dist/ layout.
    std::fs::create_dir_all(static_dir.path().join("assets")).unwrap();
    std::fs::create_dir_all(static_dir.path().join("icons")).unwrap();
    std::fs::write(
        static_dir.path().join("index.html"),
        "<!doctype html><title>renhe-im-spa</title>",
    )
    .unwrap();
    std::fs::write(
        static_dir.path().join("assets/index-deadbeef.js"),
        "console.log('renhe');",
    )
    .unwrap();
    std::fs::write(static_dir.path().join("sw.js"), "// sw").unwrap();
    std::fs::write(
        static_dir.path().join("manifest.webmanifest"),
        r#"{"name":"renhe-im"}"#,
    )
    .unwrap();
    std::fs::write(
        static_dir.path().join("icons/icon.svg"),
        "<svg xmlns='http://www.w3.org/2000/svg'></svg>",
    )
    .unwrap();

    let cfg = ServerConfig {
        mode: RunMode::Prod,
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        data_dir: data_dir.path().to_path_buf(),
        static_dir: Some(static_dir.path().to_path_buf()),
        jwt_secret: b"0123456789abcdef0123456789abcdef".to_vec(),
        media_sign_key: b"fedcba9876543210fedcba9876543210".to_vec(),
        max_upload_bytes: 26_214_400,
        recall_window_sec: 120,
        media_accel_prefix: None,
        ntfy_url: None,
        trust_proxy_headers: false,
        rate_limits: Default::default(),
    };

    let (router, _state) = build_app(cfg).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    (addr, data_dir, static_dir, handle)
}

async fn get(addr: SocketAddr, path: &str) -> (StatusCode, http::HeaderMap, String) {
    let stream = TcpStream::connect(addr).await.unwrap();
    let io = TokioIo::new(stream);
    let (mut sender, conn) = http1::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let req = Request::builder()
        .method("GET")
        .uri(path)
        .header(http::header::HOST, addr.to_string())
        .header(http::header::CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .unwrap();
    let resp = sender.send_request(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).to_string())
}

#[tokio::test]
async fn serves_spa_assets_pwa_headers_and_excludes_api_ws() {
    let (addr, _data_dir, _static_dir, handle) = spawn_static_server().await;

    // 1. Root serves index.html with no-cache and nosniff.
    let (status, headers, body) = get(addr, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("renhe-im-spa"));
    assert_eq!(headers.get("cache-control").unwrap(), "no-cache");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert!(headers
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));

    // 2. Hashed assets are immutable.
    let (status, headers, body) = get(addr, "/assets/index-deadbeef.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("console.log"));
    assert_eq!(
        headers.get("cache-control").unwrap(),
        "public, max-age=31536000, immutable"
    );
    assert!(headers
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("javascript"));

    // 3. Service Worker is no-cache + Service-Worker-Allowed: /.
    let (status, headers, _) = get(addr, "/sw.js").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("cache-control").unwrap(), "no-cache");
    assert_eq!(headers.get("service-worker-allowed").unwrap(), "/");

    // 4. Web App Manifest uses application/manifest+json and no-cache.
    let (status, headers, body) = get(addr, "/manifest.webmanifest").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("renhe-im"));
    assert_eq!(headers.get("cache-control").unwrap(), "no-cache");
    assert!(headers
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("application/manifest+json"));

    // 5. SPA route fallback serves index.html.
    let (status, headers, body) = get(addr, "/chat/conv_123").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("renhe-im-spa"));
    assert_eq!(headers.get("cache-control").unwrap(), "no-cache");

    // 6. Missing asset with file extension returns 404 (not SPA HTML).
    let (status, _, body) = get(addr, "/assets/missing.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!body.contains("renhe-im-spa"));

    // 7. API health route works normally on the same port.
    let (status, _, body) = get(addr, "/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("tls_only"));

    // 8. Unknown /api/* and /ws/* return JSON 404, never SPA HTML.
    let (status, _, body) = get(addr, "/api/does-not-exist").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("not_found"));
    assert!(!body.contains("renhe-im-spa"));

    let (status, _, body) = get(addr, "/ws/subpath").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("not_found"));

    // 9. Path traversal attempts are rejected.
    let (status, _, _) = get(addr, "/%2e%2e/Cargo.toml").await;
    assert!(status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND);

    let (status, _, _) = get(addr, "/../../etc/passwd").await;
    assert!(status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND);

    handle.abort();
}
