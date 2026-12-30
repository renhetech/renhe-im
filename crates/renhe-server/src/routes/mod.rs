pub mod auth;
pub mod conversations;
pub mod devices;
pub mod friends;
pub mod health;
pub mod me;
pub mod media;
pub mod sync;
pub mod ws;

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts};
use axum::http::request::Parts;
use axum::routing::{delete, get, patch, post};
use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::state::AppState;
use crate::static_files::static_fallback;

/// Client IP extractor for rate limiting.
///
/// Security model:
/// - When `RENHE_TRUST_PROXY_HEADERS=false` (default), forwarded headers are ignored and the
///   direct socket peer IP from `ConnectInfo<SocketAddr>` is always used so clients cannot spoof
///   rate-limit buckets.
/// - When `RENHE_TRUST_PROXY_HEADERS=true` (behind a single trusted reverse proxy such as Caddy
///   or Nginx), the right-most valid IP appended to `X-Forwarded-For` is extracted (falling back
///   to `X-Real-IP`, then `ConnectInfo<SocketAddr>`), preventing clients from spoofing leading XFF entries.
#[derive(Debug, Clone)]
pub struct ClientIp(pub String);

fn is_trusted_proxy_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unique_local()
                || v6.to_ipv4_mapped().is_some_and(|m| m.is_loopback() || m.is_private())
        }
    }
}

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let peer_ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());

        if state.config.trust_proxy_headers
            && matches!(peer_ip, Some(ip) if is_trusted_proxy_peer(ip))
        {
            if let Some(xff_ip) = parts
                .headers
                .get_all("x-forwarded-for")
                .iter()
                .rev()
                .filter_map(|v| v.to_str().ok())
                .find_map(|s| s.split(',').rev().find_map(|tok| tok.trim().parse::<IpAddr>().ok()))
            {
                return Ok(Self(xff_ip.to_string()));
            }
            if let Some(real_ip) = parts
                .headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<IpAddr>().ok())
            {
                return Ok(Self(real_ip.to_string()));
            }
        }

        if let Some(ip) = peer_ip {
            return Ok(Self(ip.to_string()));
        }
        Ok(Self("local".to_string()))
    }
}

pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/api/health", get(health::get_health))
        .route("/api/auth/register", post(auth::register))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/refresh", post(auth::refresh))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/ws-ticket", post(auth::ws_ticket))
        .route("/api/devices", get(devices::list_devices))
        .route("/api/devices/{device_id}", delete(devices::revoke_device))
        .route("/api/me", get(me::get_me).patch(me::patch_me))
        .route("/api/users/search", get(friends::search_users))
        .route("/api/friends", get(friends::list_friends))
        .route("/api/friends/request", post(friends::request_friend))
        .route("/api/friends/{peer_id}/accept", post(friends::accept_friend))
        .route(
            "/api/friends/{peer_id}",
            delete(friends::remove_friend).patch(friends::update_remark),
        )
        .route("/api/conversations", get(conversations::list_conversations))
        .route("/api/conversations/direct", post(conversations::create_direct))
        .route("/api/conversations/group", post(conversations::create_group))
        .route(
            "/api/conversations/{id}",
            get(conversations::get_conversation).patch(conversations::patch_conversation),
        )
        .route(
            "/api/conversations/{id}/preferences",
            patch(conversations::patch_preferences),
        )
        .route(
            "/api/conversations/{id}/members",
            post(conversations::add_members),
        )
        .route(
            "/api/conversations/{id}/members/{user_id}",
            delete(conversations::remove_member).patch(conversations::update_member_role),
        )
        .route(
            "/api/conversations/{id}/messages",
            get(conversations::list_messages).post(conversations::send_message),
        )
        .route(
            "/api/conversations/{id}/messages/{msg_id}/recall",
            post(conversations::recall_message),
        )
        .route(
            "/api/conversations/{id}/read",
            post(conversations::mark_read),
        )
        .route("/api/sync/diff", post(sync::sync_diff))
        .route("/api/search/messages", get(sync::search_messages))
        .route(
            "/api/media/upload",
            post(media::upload_media).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/media/{sha256}/sign", post(media::sign_media))
        .route("/api/media/{sha256}", get(media::get_media))
        .route("/ws", get(ws::ws_upgrade))
        .fallback(static_fallback)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
