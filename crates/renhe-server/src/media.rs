use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use renhe_core::{
    AppError, AppResult, ByteRange, MediaObject, MEDIA_URL_TTL_SEC,
};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// Compute lowercase SHA-256 hex digest of raw bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Extract a sanitized lowercase ASCII extension (no leading dot, max 12 chars).
pub fn sanitize_extension(filename: Option<&str>) -> Option<String> {
    let raw = filename?;
    // Strip any directory components (both POSIX and Windows separators).
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let (_, ext) = base.rsplit_once('.')?;
    let ext = ext.trim().to_ascii_lowercase();
    if ext.is_empty() || ext.len() > 12 {
        return None;
    }
    if ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Some(ext)
    } else {
        None
    }
}

/// Build an ASCII header-safe download filename without CRLF or quote injection.
pub fn sanitize_download_filename(
    requested_name: Option<&str>,
    sha256: &str,
    original_ext: Option<&str>,
) -> String {
    if let Some(raw) = requested_name {
        let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
        let cleaned: String = base
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        let trimmed = cleaned.trim_matches(['.', '_']);
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    match original_ext {
        Some(ext) if !ext.is_empty() => format!("{}.{}", &sha256[..16], ext),
        _ => sha256[..16].to_string(),
    }
}

/// Detect real MIME type strictly from magic bytes / content inspection.
/// Returns `(detected_mime, is_inline_safe)`.
///
/// Only safe raster images (`png`, `jpeg`, `webp`, `gif`) and safe audio
/// (`mpeg`, `mp4`, `ogg`, `webm`, `wav`) are marked `is_inline_safe = true`.
/// Active formats such as `image/svg+xml` and `text/html` are always marked `false`.
pub fn detect_mime(bytes: &[u8], original_ext: Option<&str>) -> (&'static str, bool) {
    // --- Safe raster images ---
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return ("image/png", true);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return ("image/jpeg", true);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return ("image/gif", true);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return ("image/webp", true);
    }

    // --- Safe audio formats ---
    if bytes.starts_with(b"OggS") {
        return ("audio/ogg", true);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return ("audio/wav", true);
    }
    if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2
            && bytes[0] == 0xFF
            && (bytes[1] & 0xE0) == 0xE0
            && (bytes[1] & 0x18) != 0x08
            && (bytes[1] & 0x06) != 0x00
            && (bytes[1] & 0x18) != 0x00)
    {
        // Guard against random UTF-8 / text accidentally matching; MPEG sync bytes start with 0xFF.
        return ("audio/mpeg", true);
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        let header_slice = &bytes[..bytes.len().min(64)];
        if header_slice.windows(4).any(|w| w.eq_ignore_ascii_case(b"webm")) {
            return ("audio/webm", true);
        }
        return ("application/octet-stream", false);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let ftyp_end = box_size.clamp(12, 64).min(bytes.len());
        let brand = &bytes[8..12];
        let compat = &bytes[8..ftyp_end];
        let is_m4a_brand = |b: &[u8]| matches!(b, b"M4A " | b"M4B " | b"M4P ");
        if is_m4a_brand(brand) || compat.chunks_exact(4).any(is_m4a_brand) {
            return ("audio/mp4", true);
        }
        if matches!(brand, b"isom" | b"mp41" | b"mp42")
            && matches!(original_ext, Some("m4a" | "mp4"))
        {
            return ("audio/mp4", true);
        }
        return ("application/octet-stream", false);
    }

    // --- Known non-inline binary containers ---
    if bytes.starts_with(b"%PDF-") {
        return ("application/pdf", false);
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return ("application/zip", false);
    }
    if bytes.starts_with(&[0x1F, 0x8B]) {
        return ("application/gzip", false);
    }
    if bytes.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return ("application/x-7z-compressed", false);
    }
    if bytes.starts_with(b"Rar!\x1A\x07") {
        return ("application/vnd.rar", false);
    }

    // --- Active markup inspection (SVG / HTML / XML are strictly non-inline) ---
    let head = &bytes[..bytes.len().min(4096)];
    let head_no_bom = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    let trimmed = trim_leading_ascii_ws(head_no_bom);
    if !trimmed.is_empty() {
        let lower: String = String::from_utf8_lossy(&trimmed[..trimmed.len().min(4096)])
            .to_ascii_lowercase();
        if lower.contains("<svg") {
            return ("image/svg+xml", false);
        }
        if lower.starts_with("<!doctype html")
            || lower.starts_with("<html")
            || lower.starts_with("<script")
            || lower.starts_with("<head")
            || lower.starts_with("<body")
            || lower.starts_with("<iframe")
            || lower.starts_with("<meta")
            || lower.starts_with("<style")
            || lower.contains("<script")
            || lower.contains("<!doctype html")
            || lower.contains("<html")
        {
            return ("text/html", false);
        }
        if lower.starts_with("<?xml") {
            return ("application/xml", false);
        }
    }

    // Plain UTF-8 text without NUL bytes is still served as attachment + sandbox.
    if !head.contains(&0) && std::str::from_utf8(head).is_ok() {
        return ("text/plain; charset=utf-8", false);
    }

    ("application/octet-stream", false)
}

fn trim_leading_ascii_ws(bytes: &[u8]) -> &[u8] {
    let idx = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(bytes.len());
    &bytes[idx..]
}

/// Lightweight, bounds-checked dimension extraction for safe raster images.
pub fn extract_image_dimensions(mime: &str, bytes: &[u8]) -> Option<(u32, u32)> {
    let dims = match mime {
        "image/png" => parse_png_dimensions(bytes),
        "image/gif" => parse_gif_dimensions(bytes),
        "image/jpeg" => parse_jpeg_dimensions(bytes),
        "image/webp" => parse_webp_dimensions(bytes),
        _ => None,
    }?;
    if dims.0 > 0 && dims.1 > 0 {
        Some(dims)
    } else {
        None
    }
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

fn parse_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 {
        return None;
    }
    let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    Some((w, h))
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let marker = bytes[i];
        i += 1;

        // Standalone markers without length field.
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if marker == 0xDA {
            // Start of Scan: dimensions always precede image data.
            return None;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            return None;
        }

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 7 {
                return None;
            }
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Some((w, h));
        }

        i += seg_len;
    }
    None
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            Some((w, h))
        }
        b"VP8L" => {
            if bytes[20] != 0x2F {
                return None;
            }
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            Some((w, h))
        }
        b"VP8 " => {
            if bytes[23] != 0x9D || bytes[24] != 0x01 || bytes[25] != 0x2A {
                return None;
            }
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
            Some((w, h))
        }
        _ => None,
    }
}

/// Sign a short-lived media URL token scoped strictly to `sha256` and `expires_at`.
pub fn sign_media_token(sign_key: &[u8], sha256: &str, now_sec: i64) -> AppResult<(String, i64)> {
    let expires_at = now_sec + MEDIA_URL_TTL_SEC;
    let token = sign_media_token_at(sign_key, sha256, expires_at)?;
    Ok((token, expires_at))
}

pub fn sign_media_token_at(sign_key: &[u8], sha256: &str, expires_at: i64) -> AppResult<String> {
    let mut mac = HmacSha256::new_from_slice(sign_key)
        .map_err(|e| AppError::internal(format!("hmac init failed: {e}")))?;
    mac.update(format!("{sha256}:{expires_at}").as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{expires_at}.{sig}"))
}

/// Verify an HMAC-signed media token against `sha256` and current time.
/// Returns `403 Forbidden` on malformed, tampered, mismatched, or expired tokens.
pub fn verify_media_token(
    sign_key: &[u8],
    sha256: &str,
    token: &str,
    now_sec: i64,
) -> AppResult<()> {
    let Some((exp_raw, sig_b64)) = token.split_once('.') else {
        return Err(AppError::Forbidden {
            code: "invalid_media_token",
            message: "malformed media token".into(),
        });
    };
    let expires_at: i64 = exp_raw.parse().map_err(|_| AppError::Forbidden {
        code: "invalid_media_token",
        message: "malformed media token expiry".into(),
    })?;
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| AppError::Forbidden {
            code: "invalid_media_token",
            message: "malformed media token signature".into(),
        })?;

    let mut mac = HmacSha256::new_from_slice(sign_key)
        .map_err(|e| AppError::internal(format!("hmac init failed: {e}")))?;
    mac.update(format!("{sha256}:{expires_at}").as_bytes());
    mac.verify_slice(&sig_bytes).map_err(|_| AppError::Forbidden {
        code: "invalid_media_token",
        message: "invalid media token signature".into(),
    })?;

    if expires_at < now_sec {
        return Err(AppError::Forbidden {
            code: "media_token_expired",
            message: "media token has expired".into(),
        });
    }
    Ok(())
}

/// Result of parsing an HTTP `Range` header against a known total file size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeResult {
    None,
    Satisfiable(ByteRange),
    Unsatisfiable,
}

/// Parse single-range `bytes=start-end`, `bytes=start-`, or `bytes=-suffix`.
pub fn parse_range_header(raw: &str, total_len: u64) -> RangeResult {
    let Some(spec) = raw.trim().strip_prefix("bytes=") else {
        return RangeResult::None;
    };
    // Multi-range requests are ignored per RFC 9110 (serve full 200).
    if spec.contains(',') {
        return RangeResult::None;
    }
    let Some((start_s, end_s)) = spec.trim().split_once('-') else {
        return RangeResult::Unsatisfiable;
    };
    if total_len == 0 {
        return RangeResult::Unsatisfiable;
    }

    if start_s.is_empty() {
        let Ok(suffix) = end_s.parse::<u64>() else {
            return RangeResult::Unsatisfiable;
        };
        if suffix == 0 {
            return RangeResult::Unsatisfiable;
        }
        let start = total_len.saturating_sub(suffix);
        return RangeResult::Satisfiable(ByteRange {
            start,
            end_inclusive: total_len - 1,
        });
    }

    let Ok(start) = start_s.parse::<u64>() else {
        return RangeResult::Unsatisfiable;
    };
    if start >= total_len {
        return RangeResult::Unsatisfiable;
    }

    let end_inclusive = if end_s.is_empty() {
        total_len - 1
    } else {
        let Ok(end) = end_s.parse::<u64>() else {
            return RangeResult::Unsatisfiable;
        };
        if end < start {
            return RangeResult::Unsatisfiable;
        }
        end.min(total_len - 1)
    };

    RangeResult::Satisfiable(ByteRange {
        start,
        end_inclusive,
    })
}

/// Parsed fields from a `multipart/form-data` upload.
pub struct ParsedUpload {
    pub file_bytes: Vec<u8>,
    pub filename: Option<String>,
    pub duration_ms: Option<u64>,
}

/// Extract the multipart boundary string from a `Content-Type` header value.
pub fn extract_multipart_boundary(content_type: &str) -> AppResult<String> {
    let mut parts = content_type.split(';');
    let media_type = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    if media_type != "multipart/form-data" {
        return Err(AppError::bad_request(
            "expected Content-Type: multipart/form-data",
        ));
    }
    for param in parts {
        let param = param.trim();
        if let Some((k, v)) = param.split_once('=') {
            if k.trim().eq_ignore_ascii_case("boundary") {
                let b = v.trim().trim_matches('"').trim();
                if b.is_empty() || b.len() > 200 {
                    return Err(AppError::bad_request("invalid multipart boundary"));
                }
                return Ok(b.to_string());
            }
        }
    }
    Err(AppError::bad_request("missing multipart boundary"))
}

/// Parse an RFC 7578 `multipart/form-data` payload enforcing `max_upload_bytes` on the file part.
pub fn parse_multipart_upload(
    body: &[u8],
    boundary: &str,
    max_upload_bytes: usize,
) -> AppResult<ParsedUpload> {
    let delimiter = format!("--{boundary}").into_bytes();
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    let mut duration_ms: Option<u64> = None;

    let mut pos = find_subslice(body, &delimiter, 0)
        .ok_or_else(|| AppError::bad_request("malformed multipart body: missing boundary"))?;

    loop {
        let after_delim = pos + delimiter.len();
        if after_delim + 2 <= body.len() && &body[after_delim..after_delim + 2] == b"--" {
            // Closing boundary reached.
            break;
        }
        let header_start = if after_delim + 2 <= body.len()
            && &body[after_delim..after_delim + 2] == b"\r\n"
        {
            after_delim + 2
        } else if after_delim + 1 <= body.len() && body[after_delim] == b'\n' {
            after_delim + 1
        } else {
            return Err(AppError::bad_request(
                "malformed multipart body: expected CRLF after boundary",
            ));
        };

        let (header_end, body_start) = find_header_end(body, header_start)
            .ok_or_else(|| AppError::bad_request("malformed multipart part headers"))?;

        let header_text = String::from_utf8_lossy(&body[header_start..header_end]);
        let (field_name, part_filename) = parse_content_disposition(&header_text);

        // Locate the next boundary marker.
        let next_delim = find_subslice(body, &delimiter, body_start).ok_or_else(|| {
            AppError::bad_request("malformed multipart body: missing closing boundary")
        })?;

        let mut part_end = next_delim;
        if part_end >= 2 && &body[part_end - 2..part_end] == b"\r\n" {
            part_end -= 2;
        } else if part_end >= 1 && body[part_end - 1] == b'\n' {
            part_end -= 1;
        }
        if part_end < body_start {
            return Err(AppError::bad_request("malformed multipart part boundary"));
        }

        let part_data = &body[body_start..part_end];
        match field_name.as_deref() {
            Some("file") => {
                if part_data.len() > max_upload_bytes {
                    return Err(AppError::payload_too_large(format!(
                        "upload exceeds maximum size of {max_upload_bytes} bytes"
                    )));
                }
                if part_data.is_empty() {
                    return Err(AppError::validation("uploaded file cannot be empty"));
                }
                file_bytes = Some(part_data.to_vec());
                filename = part_filename;
            }
            Some("duration_ms") => {
                let raw = String::from_utf8_lossy(part_data).trim().to_string();
                if !raw.is_empty() {
                    let parsed = raw
                        .parse::<u64>()
                        .map_err(|_| AppError::validation("duration_ms must be a non-negative integer"))?;
                    duration_ms = Some(parsed);
                }
            }
            _ => {
                // Ignore unknown form fields safely.
            }
        }

        pos = next_delim;
    }

    let file_bytes =
        file_bytes.ok_or_else(|| AppError::validation("multipart form must include a 'file' field"))?;

    Ok(ParsedUpload {
        file_bytes,
        filename,
        duration_ms,
    })
}

fn find_header_end(haystack: &[u8], start: usize) -> Option<(usize, usize)> {
    if let Some(idx) = find_subslice(haystack, b"\r\n\r\n", start) {
        return Some((idx, idx + 4));
    }
    find_subslice(haystack, b"\n\n", start).map(|idx| (idx, idx + 2))
}

fn find_subslice(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if start >= haystack.len() || needle.is_empty() || needle.len() > haystack.len() - start {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| start + rel)
}

fn parse_content_disposition(headers: &str) -> (Option<String>, Option<String>) {
    let mut name = None;
    let mut filename = None;

    for line in headers.lines() {
        let Some((hdr_name, hdr_val)) = line.split_once(':') else {
            continue;
        };
        if !hdr_name.trim().eq_ignore_ascii_case("content-disposition") {
            continue;
        }
        for param in hdr_val.split(';').skip(1) {
            let Some((k, v)) = param.trim().split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').to_string();
            match key.as_str() {
                "name" => name = Some(val),
                "filename" => filename = Some(val),
                _ => {}
            }
        }
    }

    (name, filename)
}

/// Format a `MediaObject` upload response summary.
pub fn is_safe_image_object(obj: &MediaObject) -> bool {
    obj.is_inline_safe && obj.detected_mime.starts_with("image/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_bytes_disguised_svg_and_html_are_never_inline() {
        let svg = b"  \xef\xbb\xbf<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"></svg>";
        let (mime, safe) = detect_mime(svg, Some("png"));
        assert_eq!(mime, "image/svg+xml");
        assert!(!safe);

        let html = b"<!DOCTYPE html><html><script>alert(1)</script></html>";
        let (mime, safe) = detect_mime(html, Some("jpg"));
        assert_eq!(mime, "text/html");
        assert!(!safe);
    }

    #[test]
    fn magic_bytes_detect_safe_images_and_dimensions() {
        // Minimal 1x1 PNG
        let png: [u8; 33] = [
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, // signature
            0x00, 0x00, 0x00, 0x0D, // chunk len
            b'I', b'H', b'D', b'R', // IHDR
            0x00, 0x00, 0x01, 0x40, // width = 320
            0x00, 0x00, 0x00, 0xF0, // height = 240
            0x08, 0x06, 0x00, 0x00, 0x00, // bit depth etc
            0x00, 0x00, 0x00, 0x00, // crc placeholder
        ];
        let (mime, safe) = detect_mime(&png, Some("bin"));
        assert_eq!(mime, "image/png");
        assert!(safe);
        assert_eq!(extract_image_dimensions(mime, &png), Some((320, 240)));

        let gif = b"GIF89a\x20\x00\x10\x00\x00\x00\x00";
        let (mime, safe) = detect_mime(gif, None);
        assert_eq!(mime, "image/gif");
        assert!(safe);
        assert_eq!(extract_image_dimensions(mime, gif), Some((32, 16)));
    }

    #[test]
    fn signed_token_binds_to_sha_and_expiry() {
        let key = b"0123456789abcdef0123456789abcdef";
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let (tok, exp) = sign_media_token(key, &sha_a, 1_000).unwrap();
        assert!(verify_media_token(key, &sha_a, &tok, 1_000).is_ok());
        assert!(verify_media_token(key, &sha_a, &tok, exp).is_ok());
        assert!(verify_media_token(key, &sha_a, &tok, exp + 1).is_err());
        assert!(verify_media_token(key, &sha_b, &tok, 1_000).is_err());
        assert!(verify_media_token(key, &sha_a, &format!("{tok}x"), 1_000).is_err());
    }

    #[test]
    fn range_header_parsing() {
        assert_eq!(
            parse_range_header("bytes=0-9", 100),
            RangeResult::Satisfiable(ByteRange {
                start: 0,
                end_inclusive: 9
            })
        );
        assert_eq!(
            parse_range_header("bytes=90-", 100),
            RangeResult::Satisfiable(ByteRange {
                start: 90,
                end_inclusive: 99
            })
        );
        assert_eq!(
            parse_range_header("bytes=-10", 100),
            RangeResult::Satisfiable(ByteRange {
                start: 90,
                end_inclusive: 99
            })
        );
        assert_eq!(
            parse_range_header("bytes=100-110", 100),
            RangeResult::Unsatisfiable
        );
        assert_eq!(
            parse_range_header("bytes=10-5", 100),
            RangeResult::Unsatisfiable
        );
    }

    #[test]
    fn sanitize_extension_and_filename_prevent_traversal() {
        assert_eq!(sanitize_extension(Some("../../evil/photo.PNG")), Some("png".into()));
        assert_eq!(sanitize_extension(Some("noext")), None);
        assert_eq!(sanitize_extension(Some("a.bad!ext")), None);
        let name = sanitize_download_filename(Some("../evil\r\nname.svg"), &"a".repeat(64), Some("svg"));
        assert!(!name.contains('/'));
        assert!(!name.contains('\r'));
        assert!(!name.contains('\n'));
    }
}
