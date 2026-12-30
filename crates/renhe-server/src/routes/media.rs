use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{
    ACCEPT_RANGES, AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH,
    CONTENT_RANGE, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, RANGE,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use renhe_core::{
    now_ms, now_sec, validate_sha256_hex, AppError, MediaObject, MEDIA_URL_TTL_SEC,
    MULTIPART_OVERHEAD_BYTES,
};
use serde::{Deserialize, Serialize};

use crate::auth::{authenticate_bearer, AuthContext};
use crate::error::{ApiError, ApiResult};
use crate::media::{
    detect_mime, extract_image_dimensions, extract_multipart_boundary, parse_multipart_upload,
    parse_range_header, sanitize_download_filename, sanitize_extension, sha256_hex,
    sign_media_token, verify_media_token, RangeResult,
};
use crate::state::AppState;
use crate::storage::LocalDiskStorage;

#[derive(Debug, Serialize)]
pub struct MediaUploadResp {
    pub sha256: String,
    pub size_bytes: u64,
    pub mime: String,
    pub original_ext: Option<String>,
    pub is_inline_safe: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub download_url: String,
    pub deduplicated: bool,
}

#[derive(Debug, Serialize)]
pub struct SignMediaResp {
    pub sha256: String,
    pub url: String,
    pub token: String,
    pub expires_in: i64,
    pub expires_at: i64,
}

#[derive(Debug, Deserialize)]
pub struct GetMediaQuery {
    pub token: Option<String>,
    pub name: Option<String>,
}

pub async fn upload_media(
    State(state): State<AppState>,
    auth: AuthContext,
    req: Request,
) -> ApiResult<(StatusCode, Json<MediaUploadResp>)> {
    let max_upload = state.config.max_upload_bytes;
    let max_request_bytes = max_upload.saturating_add(MULTIPART_OVERHEAD_BYTES);

    // Fast-fail oversized Content-Length before reading any bytes from the socket.
    if let Some(cl) = req
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
    {
        if cl > max_request_bytes {
            return Err(ApiError(AppError::payload_too_large(format!(
                "upload exceeds maximum size of {max_upload} bytes"
            ))));
        }
    }

    let content_type = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError(AppError::bad_request("missing Content-Type header")))?
        .to_string();

    let boundary = extract_multipart_boundary(&content_type)?;

    let body = axum::body::to_bytes(req.into_body(), max_request_bytes)
        .await
        .map_err(|_| {
            ApiError(AppError::payload_too_large(format!(
                "upload exceeds maximum size of {max_upload} bytes"
            )))
        })?;

    let parsed = parse_multipart_upload(&body, &boundary, max_upload)?;
    let sha256 = sha256_hex(&parsed.file_bytes);
    let storage_key = LocalDiskStorage::key_for_sha(&sha256)?;
    let original_ext = sanitize_extension(parsed.filename.as_deref());
    let (detected_mime, is_inline_safe) = detect_mime(&parsed.file_bytes, original_ext.as_deref());
    let dims = if is_inline_safe && detected_mime.starts_with("image/") {
        extract_image_dimensions(detected_mime, &parsed.file_bytes)
    } else {
        None
    };

    // Deduplicate against existing DB record and blob on disk.
    let existing = state.repo.get_media_object(&sha256).await?;
    let (obj, deduplicated) = if let Some(found) = existing {
        // Ensure backing blob still exists (self-heal if missing).
        if !state.storage.exists(&found.storage_key).await? {
            state.storage.put(&sha256, &parsed.file_bytes).await?;
        }
        // Record this user as a legitimate uploader since they supplied the full content.
        state
            .repo
            .record_media_uploader(&sha256, &auth.user_id, now_ms())
            .await?;
        (found, true)
    } else {
        state.storage.put(&sha256, &parsed.file_bytes).await?;
        let new_obj = MediaObject {
            sha256: sha256.clone(),
            size_bytes: parsed.file_bytes.len() as u64,
            detected_mime: detected_mime.to_string(),
            original_ext,
            is_inline_safe,
            width: dims.map(|d| d.0),
            height: dims.map(|d| d.1),
            duration_ms: parsed.duration_ms,
            storage_key,
            uploader_id: auth.user_id,
            created_at: now_ms(),
        };
        let stored = state.repo.upsert_media_object(new_obj).await?;
        (stored, false)
    };

    let status = if deduplicated {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    let download_url = format!("/api/media/{}", obj.sha256);

    Ok((
        status,
        Json(MediaUploadResp {
            sha256: obj.sha256,
            size_bytes: obj.size_bytes,
            mime: obj.detected_mime,
            original_ext: obj.original_ext,
            is_inline_safe: obj.is_inline_safe,
            width: obj.width,
            height: obj.height,
            duration_ms: obj.duration_ms,
            download_url,
            deduplicated,
        }),
    ))
}

pub async fn sign_media(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(sha256_raw): Path<String>,
) -> ApiResult<Json<SignMediaResp>> {
    let sha256 = validate_sha256_hex(&sha256_raw)?;
    let _obj = state
        .repo
        .get_media_object(&sha256)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found("media object not found")))?;

    if !state.repo.can_access_media(&sha256, &auth.user_id).await? {
        return Err(ApiError(AppError::forbidden(
            "you do not have permission to access this media object",
        )));
    }

    let (token, expires_at) = sign_media_token(&state.config.media_sign_key, &sha256, now_sec())?;
    let url = format!("/api/media/{sha256}?token={token}");

    Ok(Json(SignMediaResp {
        sha256,
        url,
        token,
        expires_in: MEDIA_URL_TTL_SEC,
        expires_at,
    }))
}

pub async fn get_media(
    State(state): State<AppState>,
    Path(sha256_raw): Path<String>,
    Query(query): Query<GetMediaQuery>,
    req: Request,
) -> ApiResult<Response> {
    // Reject malformed / path-traversal SHA-256 before any DB or filesystem access.
    let sha256 = validate_sha256_hex(&sha256_raw)?;

    // Authenticate either via short-lived HMAC signed `?token=` or `Authorization: Bearer`.
    let bearer_user_id = if let Some(token) = query.token.as_deref().filter(|s| !s.is_empty()) {
        verify_media_token(&state.config.media_sign_key, &sha256, token, now_sec())?;
        None
    } else if let Some(auth_hdr) = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        let ctx = authenticate_bearer(&state, auth_hdr).await?;
        Some(ctx.user_id)
    } else {
        return Err(ApiError(AppError::unauthorized(
            "missing_token",
            "media access requires a signed token or Authorization bearer token",
        )));
    };

    let obj = state
        .repo
        .get_media_object(&sha256)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found("media object not found")))?;

    if let Some(ref uid) = bearer_user_id {
        if !state.repo.can_access_media(&sha256, uid).await? {
            return Err(ApiError(AppError::forbidden(
                "you do not have permission to access this media object",
            )));
        }
    }

    let etag_val = format!("\"{}\"", obj.sha256);
    let safe_name = sanitize_download_filename(
        query.name.as_deref(),
        &obj.sha256,
        obj.original_ext.as_deref(),
    );
    let disposition = if obj.is_inline_safe {
        format!("inline; filename=\"{safe_name}\"")
    } else {
        format!("attachment; filename=\"{safe_name}\"")
    };

    // Reverse-proxy offload (nginx X-Accel-Redirect) when configured.
    if let Some(ref prefix) = state.config.media_accel_prefix {
        let trimmed = prefix.trim_end_matches('/');
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::OK;
        apply_media_headers(
            &mut resp,
            &obj,
            &etag_val,
            &disposition,
        );
        let accel_path = format!("{trimmed}/{}", obj.storage_key);
        if let Ok(hv) = HeaderValue::from_str(&accel_path) {
            resp.headers_mut().insert("x-accel-redirect", hv);
        }
        return Ok(resp);
    }

    // Check If-None-Match (only when no Range header is requested).
    let range_header = req.headers().get(RANGE).and_then(|v| v.to_str().ok());
    if range_header.is_none() {
        if let Some(inm) = req.headers().get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
            let matches = inm.split(',').any(|tag| {
                let t = tag.trim().trim_start_matches("W/");
                t == etag_val || t == obj.sha256 || t == "*"
            });
            if matches {
                let mut resp = StatusCode::NOT_MODIFIED.into_response();
                apply_media_headers(&mut resp, &obj, &etag_val, &disposition);
                return Ok(resp);
            }
        }
    }

    let total_len = state
        .storage
        .head(&obj.storage_key)
        .await?
        .ok_or_else(|| ApiError(AppError::not_found("media blob not found")))?;

    if let Some(raw_range) = range_header {
        match parse_range_header(raw_range, total_len) {
            RangeResult::Satisfiable(byte_range) => {
                let chunk = state.storage.get(&obj.storage_key, Some(byte_range)).await?;
                let mut resp = Response::new(Body::from(chunk));
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                apply_media_headers(&mut resp, &obj, &etag_val, &disposition);
                let content_range = format!(
                    "bytes {}-{}/{}",
                    byte_range.start, byte_range.end_inclusive, total_len
                );
                resp.headers_mut().insert(
                    CONTENT_RANGE,
                    HeaderValue::from_str(&content_range).expect("valid content-range"),
                );
                let part_len = byte_range.end_inclusive - byte_range.start + 1;
                resp.headers_mut().insert(
                    CONTENT_LENGTH,
                    HeaderValue::from_str(&part_len.to_string()).expect("valid content-length"),
                );
                return Ok(resp);
            }
            RangeResult::Unsatisfiable => {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                resp.headers_mut().insert(
                    CONTENT_RANGE,
                    HeaderValue::from_str(&format!("bytes */{total_len}"))
                        .expect("valid content-range"),
                );
                resp.headers_mut()
                    .insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
                return Ok(resp);
            }
            RangeResult::None => {}
        }
    }

    let data = state.storage.get(&obj.storage_key, None).await?;
    let mut resp = Response::new(Body::from(data));
    *resp.status_mut() = StatusCode::OK;
    apply_media_headers(&mut resp, &obj, &etag_val, &disposition);
    resp.headers_mut().insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&total_len.to_string()).expect("valid content-length"),
    );
    Ok(resp)
}

fn apply_media_headers(
    resp: &mut Response,
    obj: &MediaObject,
    etag: &str,
    disposition: &str,
) {
    let headers = resp.headers_mut();
    if let Ok(hv) = HeaderValue::from_str(&obj.detected_mime) {
        headers.insert(CONTENT_TYPE, hv);
    } else {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    }
    if let Ok(hv) = HeaderValue::from_str(disposition) {
        headers.insert(CONTENT_DISPOSITION, hv);
    }
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(hv) = HeaderValue::from_str(etag) {
        headers.insert(ETAG, hv);
    }
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    if !obj.is_inline_safe {
        headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
    }
}
