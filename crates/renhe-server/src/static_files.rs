use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::error::{ErrorBody, ErrorEnvelope};
use crate::state::AppState;

/// Serve static SPA assets when `RENHE_STATIC_DIR` / `--static-dir` is configured.
/// Strictly excludes `/api/*` and `/ws` (always returning JSON 404 for unknown API paths).
pub async fn static_fallback(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
) -> Response {
    let path = uri.path();

    // Never serve SPA HTML for API or WebSocket namespaces.
    if is_reserved_namespace(path) {
        return json_not_found();
    }

    let Some(static_dir) = state.config.static_dir.as_deref() else {
        return json_not_found();
    };

    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
            Json(ErrorEnvelope {
                error: ErrorBody {
                    code: "method_not_allowed",
                    message: "method not allowed",
                },
            }),
        )
            .into_response();
    }

    serve_from_dir(static_dir, path, method == Method::HEAD).await
}

fn is_reserved_namespace(path: &str) -> bool {
    path == "/api"
        || path.starts_with("/api/")
        || path == "/ws"
        || path.starts_with("/ws/")
}

fn json_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorEnvelope {
            error: ErrorBody {
                code: "not_found",
                message: "endpoint not found",
            },
        }),
    )
        .into_response()
}

fn sanitize_rel_path(raw_path: &str) -> Option<PathBuf> {
    if raw_path.contains('\0') || raw_path.contains('\\') {
        return None;
    }
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%00") || lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return None;
    }

    let trimmed = raw_path.trim_start_matches('/');
    if trimmed.is_empty() {
        return Some(PathBuf::from("index.html"));
    }

    let mut rel = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(seg) => rel.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if rel.as_os_str().is_empty() {
        Some(PathBuf::from("index.html"))
    } else {
        Some(rel)
    }
}

async fn serve_from_dir(root: &Path, raw_path: &str, head_only: bool) -> Response {
    let Ok(canonical_root) = tokio::fs::canonicalize(root).await else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorEnvelope {
                error: ErrorBody {
                    code: "static_dir_unavailable",
                    message: "static directory not available",
                },
            }),
        )
            .into_response();
    };

    let Some(rel) = sanitize_rel_path(raw_path) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let candidate = canonical_root.join(&rel);
    if let Ok(canonical_file) = tokio::fs::canonicalize(&candidate).await {
        if !canonical_file.starts_with(&canonical_root) {
            return StatusCode::FORBIDDEN.into_response();
        }
        if let Ok(meta) = tokio::fs::metadata(&canonical_file).await {
            if meta.is_file() {
                return build_file_response(&canonical_file, &rel, head_only).await;
            }
        }
    }

    // Missing paths with an explicit file extension must return 404 rather than HTML fallback.
    if rel.extension().is_some() {
        return StatusCode::NOT_FOUND.into_response();
    }

    // SPA history fallback -> index.html (no-cache).
    let index_rel = PathBuf::from("index.html");
    let index_candidate = canonical_root.join(&index_rel);
    let Ok(canonical_index) = tokio::fs::canonicalize(&index_candidate).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !canonical_index.starts_with(&canonical_root) {
        return StatusCode::FORBIDDEN.into_response();
    }

    build_file_response(&canonical_index, &index_rel, head_only).await
}

async fn build_file_response(file_path: &Path, rel: &Path, head_only: bool) -> Response {
    let Ok(bytes) = tokio::fs::read(file_path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let len = bytes.len();
    let content_type = mime_for_path(rel);
    let cache_control = cache_control_for_rel(rel);

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");

    if is_service_worker(rel) {
        builder = builder.header(
            header::HeaderName::from_static("service-worker-allowed"),
            HeaderValue::from_static("/"),
        );
    }

    let body = if head_only {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    builder.body(body).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn is_service_worker(rel: &Path) -> bool {
    rel.to_str() == Some("sw.js")
}

fn cache_control_for_rel(rel: &Path) -> &'static str {
    let rel_str = rel.to_str().unwrap_or("");
    if rel_str == "index.html" || rel_str == "sw.js" || rel_str == "manifest.webmanifest" {
        "no-cache"
    } else if rel_str.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=86400"
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("webmanifest") => "application/manifest+json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}
