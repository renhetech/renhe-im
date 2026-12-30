use std::sync::Arc;

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use renhe_core::{now_sec, AppError, AppResult, ACCESS_TOKEN_TTL_SEC};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::state::AppState;

type HmacSha256 = Hmac<Sha256>;

const JWT_HEADER_JSON: &str = r#"{"alg":"HS256","typ":"JWT"}"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessClaims {
    pub sub: String,
    pub did: String,
    pub iat: i64,
    pub exp: i64,
}

/// Authenticated caller extracted from `Authorization: Bearer <token>`.
#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user_id: String,
    pub device_id: String,
}

/// Verify an `Authorization: Bearer <token>` header value and ensure the backing
/// Device belongs to the token subject and has not been revoked.
pub async fn authenticate_bearer(state: &AppState, auth_header: &str) -> Result<AuthContext, ApiError> {
    let token = auth_header
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError(AppError::unauthorized(
                "invalid_token",
                "invalid Authorization header format",
            ))
        })?;

    let claims = state.auth.verify_access_token(token, now_sec())?;

    let device = state
        .repo
        .get_device_by_id(&claims.did)
        .await?
        .ok_or_else(|| {
            ApiError(AppError::unauthorized(
                "device_not_found",
                "device session not found",
            ))
        })?;
    if device.user_id != claims.sub || device.revoked_at.is_some() {
        return Err(ApiError(AppError::unauthorized(
            "device_revoked",
            "device session has been revoked",
        )));
    }

    Ok(AuthContext {
        user_id: claims.sub,
        device_id: claims.did,
    })
}

impl FromRequestParts<AppState> for AuthContext {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                ApiError(AppError::unauthorized(
                    "missing_token",
                    "missing Authorization bearer token",
                ))
            })?;

        authenticate_bearer(state, header).await
    }
}

#[derive(Clone)]
pub struct AuthService {
    jwt_secret: Arc<Vec<u8>>,
}

impl AuthService {
    pub fn new(jwt_secret: Vec<u8>) -> Self {
        Self {
            jwt_secret: Arc::new(jwt_secret),
        }
    }

    pub async fn hash_password(&self, password: String) -> AppResult<String> {
        tokio::task::spawn_blocking(move || {
            let salt = SaltString::generate(&mut OsRng);
            let argon2 = Argon2::default();
            argon2
                .hash_password(password.as_bytes(), &salt)
                .map(|h| h.to_string())
                .map_err(|e| AppError::internal(format!("password hashing failed: {e}")))
        })
        .await
        .map_err(|e| AppError::internal(format!("password task failed: {e}")))?
    }

    pub async fn verify_password(&self, password: String, hash: String) -> AppResult<bool> {
        tokio::task::spawn_blocking(move || {
            let parsed = match PasswordHash::new(&hash) {
                Ok(p) => p,
                Err(_) => return Ok(false),
            };
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok())
        })
        .await
        .map_err(|e| AppError::internal(format!("password verify task failed: {e}")))?
    }

    pub fn sign_access_token(&self, user_id: &str, device_id: &str, now: i64) -> AppResult<String> {
        let claims = AccessClaims {
            sub: user_id.to_string(),
            did: device_id.to_string(),
            iat: now,
            exp: now + ACCESS_TOKEN_TTL_SEC,
        };
        let header_b64 = URL_SAFE_NO_PAD.encode(JWT_HEADER_JSON.as_bytes());
        let claims_json = serde_json::to_vec(&claims)
            .map_err(|e| AppError::internal(format!("serialize claims failed: {e}")))?;
        let payload_b64 = URL_SAFE_NO_PAD.encode(&claims_json);
        let signing_input = format!("{header_b64}.{payload_b64}");

        let mut mac = HmacSha256::new_from_slice(&self.jwt_secret)
            .map_err(|e| AppError::internal(format!("hmac init failed: {e}")))?;
        mac.update(signing_input.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());

        Ok(format!("{signing_input}.{sig_b64}"))
    }

    pub fn verify_access_token(&self, token: &str, now: i64) -> AppResult<AccessClaims> {
        let mut parts = token.split('.');
        let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(AppError::unauthorized(
                "invalid_token",
                "malformed access token",
            ));
        };

        let header_bytes = URL_SAFE_NO_PAD
            .decode(header_b64)
            .map_err(|_| AppError::unauthorized("invalid_token", "invalid token header"))?;
        let header: serde_json::Value = serde_json::from_slice(&header_bytes)
            .map_err(|_| AppError::unauthorized("invalid_token", "invalid token header"))?;
        if header.get("alg").and_then(|v| v.as_str()) != Some("HS256") {
            return Err(AppError::unauthorized(
                "invalid_token",
                "unsupported token algorithm",
            ));
        }

        let sig_bytes = URL_SAFE_NO_PAD
            .decode(sig_b64)
            .map_err(|_| AppError::unauthorized("invalid_token", "invalid token signature"))?;
        let signing_input = format!("{header_b64}.{payload_b64}");
        let mut mac = HmacSha256::new_from_slice(&self.jwt_secret)
            .map_err(|e| AppError::internal(format!("hmac init failed: {e}")))?;
        mac.update(signing_input.as_bytes());
        mac.verify_slice(&sig_bytes)
            .map_err(|_| AppError::unauthorized("invalid_token", "invalid token signature"))?;

        let payload_bytes = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| AppError::unauthorized("invalid_token", "invalid token payload"))?;
        let claims: AccessClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|_| AppError::unauthorized("invalid_token", "invalid token claims"))?;

        if claims.exp < now {
            return Err(AppError::unauthorized(
                "token_expired",
                "access token expired",
            ));
        }
        Ok(claims)
    }

    pub fn generate_opaque_token() -> String {
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        URL_SAFE_NO_PAD.encode(raw)
    }

    pub fn hash_refresh_token(&self, token: &str) -> AppResult<String> {
        let mut mac = HmacSha256::new_from_slice(&self.jwt_secret)
            .map_err(|e| AppError::internal(format!("hmac init failed: {e}")))?;
        mac.update(token.as_bytes());
        Ok(hex::encode(mac.finalize().into_bytes()))
    }

    pub fn verify_refresh_token(&self, token: &str, expected_hex: &str) -> AppResult<bool> {
        let expected = match hex::decode(expected_hex) {
            Ok(b) => b,
            Err(_) => return Ok(false),
        };
        let mut mac = HmacSha256::new_from_slice(&self.jwt_secret)
            .map_err(|e| AppError::internal(format!("hmac init failed: {e}")))?;
        mac.update(token.as_bytes());
        Ok(mac.verify_slice(&expected).is_ok())
    }

    pub fn hash_ws_ticket(ticket: &str) -> String {
        let digest = Sha256::digest(ticket.as_bytes());
        hex::encode(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn password_round_trip() {
        let auth = AuthService::new(b"0123456789abcdef0123456789abcdef".to_vec());
        let hash = auth.hash_password("correct-horse-battery".into()).await.unwrap();
        assert!(auth.verify_password("correct-horse-battery".into(), hash.clone()).await.unwrap());
        assert!(!auth.verify_password("wrong-password".into(), hash).await.unwrap());
    }

    #[test]
    fn access_token_round_trip_and_expiry() {
        let auth = AuthService::new(b"0123456789abcdef0123456789abcdef".to_vec());
        let now = 1_700_000_000;
        let tok = auth.sign_access_token("u1", "d1", now).unwrap();
        let claims = auth.verify_access_token(&tok, now + 60).unwrap();
        assert_eq!(claims.sub, "u1");
        assert_eq!(claims.did, "d1");

        let expired = auth.verify_access_token(&tok, now + ACCESS_TOKEN_TTL_SEC + 1);
        assert!(expired.is_err());

        let other = AuthService::new(b"fedcba9876543210fedcba9876543210".to_vec());
        assert!(other.verify_access_token(&tok, now + 10).is_err());
    }

    #[test]
    fn refresh_token_hmac_verification() {
        let auth = AuthService::new(b"0123456789abcdef0123456789abcdef".to_vec());
        let raw = AuthService::generate_opaque_token();
        let hash = auth.hash_refresh_token(&raw).unwrap();
        assert!(auth.verify_refresh_token(&raw, &hash).unwrap());
        assert!(!auth.verify_refresh_token("tampered", &hash).unwrap());
    }
}
