use crate::domain::MessageType;
use crate::error::{AppError, AppResult};
use crate::limits::{
    MAX_CLIENT_MSG_ID_CHARS, MAX_CONV_TITLE_CHARS, MAX_DEVICE_NAME_CHARS, MAX_DISPLAY_NAME_CHARS,
    MAX_HANDLE_LEN, MAX_PASSWORD_CHARS, MAX_QUOTE_PREVIEW_CHARS, MAX_REMARK_CHARS, MAX_TEXT_CHARS,
    MIN_DISPLAY_NAME_CHARS, MIN_HANDLE_LEN, MIN_PASSWORD_CHARS,
};

/// Normalize a handle to lowercase trimmed ASCII.
pub fn normalize_handle(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// Validate a normalized account handle (3–32 chars: lowercase ASCII, digits, `_`, `.`).
pub fn validate_handle(raw: &str) -> AppResult<String> {
    let handle = normalize_handle(raw);
    if handle.len() < MIN_HANDLE_LEN || handle.len() > MAX_HANDLE_LEN {
        return Err(AppError::validation(format!(
            "handle must be {MIN_HANDLE_LEN}-{MAX_HANDLE_LEN} characters"
        )));
    }
    if !handle
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
    {
        return Err(AppError::validation(
            "handle may only contain lowercase letters, digits, '_' and '.'",
        ));
    }
    Ok(handle)
}

/// Validate and trim a display name.
pub fn validate_display_name(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count < MIN_DISPLAY_NAME_CHARS || count > MAX_DISPLAY_NAME_CHARS {
        return Err(AppError::validation(format!(
            "display_name must be {MIN_DISPLAY_NAME_CHARS}-{MAX_DISPLAY_NAME_CHARS} characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// Validate password length bounds.
pub fn validate_password(password: &str) -> AppResult<()> {
    let count = password.chars().count();
    if count < MIN_PASSWORD_CHARS || count > MAX_PASSWORD_CHARS {
        return Err(AppError::validation(format!(
            "password must be {MIN_PASSWORD_CHARS}-{MAX_PASSWORD_CHARS} characters"
        )));
    }
    Ok(())
}

/// Validate and trim a device name.
pub fn validate_device_name(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("Unknown device".to_string());
    }
    if trimmed.chars().count() > MAX_DEVICE_NAME_CHARS {
        return Err(AppError::validation(format!(
            "device_name must be at most {MAX_DEVICE_NAME_CHARS} characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// Validate a lowercase 64-character SHA-256 hex digest.
pub fn validate_sha256_hex(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.len() != 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(AppError::validation(
            "sha256 must be a 64-character lowercase hex digest",
        ));
    }
    Ok(trimmed.to_string())
}

/// Validate message text length.
pub fn validate_text_content(content: &str) -> AppResult<()> {
    let count = content.chars().count();
    if count > MAX_TEXT_CHARS {
        return Err(AppError::validation(format!(
            "text content exceeds maximum length of {MAX_TEXT_CHARS} characters"
        )));
    }
    Ok(())
}

/// Validate a Group Conversation title.
pub fn validate_conv_title(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > MAX_CONV_TITLE_CHARS {
        return Err(AppError::validation(format!(
            "title must be 1-{MAX_CONV_TITLE_CHARS} characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// Validate an optional friend remark (empty string normalizes to `None`).
pub fn validate_remark(raw: Option<&str>) -> AppResult<Option<String>> {
    match raw {
        None => Ok(None),
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.chars().count() > MAX_REMARK_CHARS {
                return Err(AppError::validation(format!(
                    "remark must be at most {MAX_REMARK_CHARS} characters"
                )));
            }
            Ok(Some(trimmed.to_string()))
        }
    }
}

/// Validate a client-supplied idempotency key (`client_msg_id`).
pub fn validate_client_msg_id(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_CLIENT_MSG_ID_CHARS {
        return Err(AppError::validation(format!(
            "client_msg_id must be 1-{MAX_CLIENT_MSG_ID_CHARS} characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// Canonical unique key for a 1v1 Direct Conversation regardless of caller order.
pub fn make_direct_key(user_a: &str, user_b: &str) -> String {
    if user_a <= user_b {
        format!("{user_a}:{user_b}")
    } else {
        format!("{user_b}:{user_a}")
    }
}

/// Truncate text cleanly by Unicode scalar values.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        collected
    } else {
        text.to_string()
    }
}

/// Build a compact preview string (≤ 60 chars) for quote snapshots and conversation lists.
pub fn make_message_preview(
    msg_type: MessageType,
    content: &str,
    media_meta_json: Option<&str>,
    recalled: bool,
) -> String {
    if recalled {
        return "[消息已撤回]".to_string();
    }
    let normalized = content.replace(['\r', '\n'], " ");
    let trimmed = normalized.trim();
    let raw = match msg_type {
        MessageType::Text | MessageType::Emoji | MessageType::System => trimmed.to_string(),
        MessageType::Image => {
            if !trimmed.is_empty() {
                format!("[图片] {trimmed}")
            } else {
                "[图片]".to_string()
            }
        }
        MessageType::Voice => "[语音]".to_string(),
        MessageType::File => {
            let file_name = media_meta_json
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|v| v.get("file_name").and_then(|n| n.as_str()).map(String::from));
            match file_name {
                Some(name) if !name.trim().is_empty() => format!("[文件] {}", name.trim()),
                _ => "[文件]".to_string(),
            }
        }
    };
    truncate_chars(&raw, MAX_QUOTE_PREVIEW_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_validation() {
        assert_eq!(validate_handle(" Alice_01.a ").unwrap(), "alice_01.a");
        assert!(validate_handle("ab").is_err());
        assert!(validate_handle(&"a".repeat(33)).is_err());
        assert!(validate_handle("alice-bob").is_err());
        assert!(validate_handle("用户").is_err());
    }

    #[test]
    fn sha256_validation() {
        let valid = "0123456789abcdef".repeat(4);
        assert_eq!(validate_sha256_hex(&valid).unwrap(), valid);
        assert!(validate_sha256_hex("0123").is_err());
        assert!(validate_sha256_hex(&"A".repeat(64)).is_err());
    }

    #[test]
    fn text_limit_validation() {
        assert!(validate_text_content(&"中".repeat(MAX_TEXT_CHARS)).is_ok());
        assert!(validate_text_content(&"中".repeat(MAX_TEXT_CHARS + 1)).is_err());
    }

    #[test]
    fn direct_key_is_order_independent() {
        assert_eq!(make_direct_key("u_b", "u_a"), "u_a:u_b");
        assert_eq!(make_direct_key("u_a", "u_b"), "u_a:u_b");
    }

    #[test]
    fn preview_truncates_unicode_safely() {
        let long = "你".repeat(120);
        let p = make_message_preview(MessageType::Text, &long, None, false);
        assert_eq!(p.chars().count(), MAX_QUOTE_PREVIEW_CHARS);
        assert_eq!(
            make_message_preview(MessageType::Text, "secret", None, true),
            "[消息已撤回]"
        );
        assert_eq!(
            make_message_preview(
                MessageType::File,
                "",
                Some(r#"{"file_name":"report.pdf"}"#),
                false
            ),
            "[文件] report.pdf"
        );
    }
}
