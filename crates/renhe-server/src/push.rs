use std::time::Duration;

use async_trait::async_trait;
use http::{header, Method, Request, Uri};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use renhe_core::{AppResult, PushPayload, PushProvider};
use tokio::net::TcpStream;

const NTFY_TIMEOUT: Duration = Duration::from_secs(2);

/// Optional wakeup push adapter (noop when `RENHE_NTFY_URL` is unset).
///
/// Dispatches best-effort non-blocking HTTP POST requests to an `ntfy`-compatible endpoint
/// without ever failing or blocking message delivery if the endpoint is unreachable.
#[derive(Clone)]
pub struct NoopOrNtfyPush {
    ntfy_url: Option<String>,
}

impl NoopOrNtfyPush {
    pub fn new(ntfy_url: Option<String>) -> Self {
        let cleaned = ntfy_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self { ntfy_url: cleaned }
    }

    pub fn is_enabled(&self) -> bool {
        self.ntfy_url.is_some()
    }
}

fn sanitize_header_value(raw: &str) -> String {
    raw.chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .take(120)
        .collect()
}

async fn post_ntfy(url_str: &str, title: &str, body: &str) -> Result<(), String> {
    let uri: Uri = url_str
        .parse()
        .map_err(|e| format!("invalid ntfy url '{url_str}': {e}"))?;

    let scheme = uri.scheme_str().unwrap_or("http");
    if scheme != "http" {
        return Err(format!(
            "unsupported ntfy scheme '{scheme}'; configure an http:// endpoint or local proxy"
        ));
    }

    let host = uri
        .host()
        .ok_or_else(|| "ntfy url missing host".to_string())?;
    let port = uri.port_u16().unwrap_or(80);
    let authority = uri
        .authority()
        .map(|a| a.as_str().to_string())
        .unwrap_or_else(|| format!("{host}:{port}"));
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());

    let stream = TcpStream::connect((host, port))
        .await
        .map_err(|e| format!("connect {host}:{port} failed: {e}"))?;
    let io = TokioIo::new(stream);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|e| format!("http1 handshake failed: {e}"))?;

    tokio::spawn(async move {
        let _ = conn.await;
    });

    let req = Request::builder()
        .method(Method::POST)
        .uri(path_and_query)
        .header(header::HOST, authority)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header("Title", sanitize_header_value(title))
        .body(Full::new(Bytes::from(body.as_bytes().to_vec())))
        .map_err(|e| format!("build ntfy request failed: {e}"))?;

    let resp = sender
        .send_request(req)
        .await
        .map_err(|e| format!("send ntfy request failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("ntfy returned HTTP {}", resp.status()));
    }
    Ok(())
}

#[async_trait]
impl PushProvider for NoopOrNtfyPush {
    async fn send_wakeup(&self, payload: PushPayload) -> AppResult<()> {
        let Some(ref url) = self.ntfy_url else {
            return Ok(());
        };
        let url = url.clone();
        let title = payload.title;
        let body = payload.body;
        let user_id = payload.user_id;

        tokio::spawn(async move {
            match tokio::time::timeout(NTFY_TIMEOUT, post_ntfy(&url, &title, &body)).await {
                Ok(Ok(())) => {
                    tracing::debug!(user_id = %user_id, "ntfy wakeup delivered");
                }
                Ok(Err(err)) => {
                    tracing::warn!(user_id = %user_id, error = %err, "ntfy wakeup failed; continuing as noop");
                }
                Err(_) => {
                    tracing::warn!(user_id = %user_id, "ntfy wakeup timed out; continuing as noop");
                }
            }
        });
        Ok(())
    }
}
