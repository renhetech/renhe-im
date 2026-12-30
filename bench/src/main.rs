use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use http::{header, Method, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::Request;
use hyper_util::rt::TokioIo;
use rand::RngCore;
use renhe_proto::{Frame, FramePayload, SendMsgReq};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

const TARGET_IDLE_RSS_MB: f64 = 50.0;
const TARGET_P95_MS: f64 = 100.0;

#[derive(Debug, Clone)]
struct Args {
    server_bin: PathBuf,
    static_dir: Option<PathBuf>,
    external_url: Option<String>,
    external_pid: Option<u32>,
    connections: usize,
    latency_messages: usize,
    throughput_messages: usize,
    throughput_window: usize,
    fts_queries: usize,
    idle_wait_ms: u64,
    json_out: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            server_bin: PathBuf::from("target/release/renhe-im-server"),
            static_dir: None,
            external_url: None,
            external_pid: None,
            connections: 200,
            latency_messages: 500,
            throughput_messages: 2000,
            throughput_window: 32,
            fts_queries: 50,
            idle_wait_ms: 1000,
            json_out: false,
        }
    }
}

fn parse_args() -> Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args_os().skip(1);
    while let Some(raw_flag) = it.next() {
        let flag = raw_flag
            .into_string()
            .map_err(|_| anyhow!("invalid UTF-8 flag"))?;
        match flag.as_str() {
            "--help" | "-h" => {
                println!(
                    "Usage: renhe-bench [OPTIONS]\n\
                     Options:\n\
                       --server-bin <PATH>          Path to renhe-im-server binary (default: target/release/renhe-im-server)\n\
                       --static-dir <DIR>           Optional static web/dist dir passed to spawned server\n\
                       --url <HTTP_URL>             Connect to an existing server instead of spawning one\n\
                       --pid <PID>                  PID of external server for RSS measurement\n\
                       --connections <N>            Concurrent WS connections (default: 200)\n\
                       --latency-messages <N>       Sequential E2E latency probes (default: 500)\n\
                       --throughput-messages <N>    Sustained throughput messages (default: 2000)\n\
                       --throughput-window <N>      In-flight pipelined sends per sender (default: 32)\n\
                       --fts-queries <N>            FTS5 search query samples (default: 50)\n\
                       --idle-wait-ms <MS>          Wait after health OK before idle RSS read (default: 1000)\n\
                       --json                       Emit JSON report instead of human text"
                );
                std::process::exit(0);
            }
            "--server-bin" => args.server_bin = PathBuf::from(next_os_val(&mut it, "--server-bin")?),
            "--static-dir" => {
                args.static_dir = Some(PathBuf::from(next_os_val(&mut it, "--static-dir")?))
            }
            "--url" => args.external_url = Some(next_val(&mut it, "--url")?),
            "--pid" => args.external_pid = Some(next_val(&mut it, "--pid")?.parse()?),
            "--connections" => args.connections = next_val(&mut it, "--connections")?.parse()?,
            "--latency-messages" => {
                args.latency_messages = next_val(&mut it, "--latency-messages")?.parse()?
            }
            "--throughput-messages" => {
                args.throughput_messages = next_val(&mut it, "--throughput-messages")?.parse()?
            }
            "--throughput-window" => {
                args.throughput_window = next_val(&mut it, "--throughput-window")?.parse()?
            }
            "--fts-queries" => args.fts_queries = next_val(&mut it, "--fts-queries")?.parse()?,
            "--idle-wait-ms" => args.idle_wait_ms = next_val(&mut it, "--idle-wait-ms")?.parse()?,
            "--json" => args.json_out = true,
            other => bail!("unknown flag: {other}"),
        }
    }
    if args.connections == 0 {
        bail!("--connections must be >= 1");
    }
    if args.throughput_window == 0 {
        bail!("--throughput-window must be >= 1");
    }
    Ok(args)
}

fn next_os_val(
    it: &mut impl Iterator<Item = std::ffi::OsString>,
    flag: &str,
) -> Result<std::ffi::OsString> {
    it.next().ok_or_else(|| anyhow!("missing value for {flag}"))
}

fn next_val(it: &mut impl Iterator<Item = std::ffi::OsString>, flag: &str) -> Result<String> {
    next_os_val(it, flag)?
        .into_string()
        .map_err(|_| anyhow!("invalid UTF-8 value for {flag}"))
}

struct ChildGuard {
    child: Child,
    _data_dir: TempDir,
}

impl ChildGuard {
    fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Serialize)]
struct Percentiles {
    count: usize,
    min_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
    mean_ms: f64,
}

impl Percentiles {
    fn from_durations(mut samples: Vec<Duration>) -> Self {
        let count = samples.len();
        if count == 0 {
            return Self {
                count: 0,
                min_ms: 0.0,
                p50_ms: 0.0,
                p95_ms: 0.0,
                p99_ms: 0.0,
                max_ms: 0.0,
                mean_ms: 0.0,
            };
        }
        samples.sort_unstable();
        let to_ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let pick = |pct: f64| -> f64 {
            let idx = ((count as f64 - 1.0) * pct).round() as usize;
            to_ms(samples[idx.min(count - 1)])
        };
        let sum: f64 = samples.iter().map(|d| to_ms(*d)).sum();
        Self {
            count,
            min_ms: to_ms(samples[0]),
            p50_ms: pick(0.50),
            p95_ms: pick(0.95),
            p99_ms: pick(0.99),
            max_ms: to_ms(samples[count - 1]),
            mean_ms: sum / count as f64,
        }
    }
}

#[derive(Debug, Serialize)]
struct BenchReport {
    os: String,
    arch: String,
    server_url: String,
    server_pid: Option<u32>,
    idle_rss_mb: Option<f64>,
    connections_target: usize,
    connections_active_health: usize,
    connections_open_ms: f64,
    loaded_rss_mb: Option<f64>,
    ws_ping_rtt: Percentiles,
    send_ack_latency: Percentiles,
    e2e_send_to_recv_latency: Percentiles,
    throughput_messages: usize,
    throughput_elapsed_ms: f64,
    throughput_msg_per_sec: f64,
    post_load_rss_mb: Option<f64>,
    fts_search_latency: Option<Percentiles>,
    fts_hits_sample: usize,
    targets: TargetChecks,
}

#[derive(Debug, Serialize)]
struct TargetChecks {
    idle_rss_le_50mb: Option<bool>,
    e2e_p95_lt_100ms: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct AuthResp {
    access_token: String,
    user: UserInfo,
}

#[derive(Debug, Clone, Deserialize)]
struct UserInfo {
    id: String,
    #[allow(dead_code)]
    handle: String,
}

#[derive(Debug, Deserialize)]
struct HealthResp {
    status: String,
    active_ws: usize,
}

#[derive(Debug, Deserialize)]
struct WsTicketResp {
    ticket: String,
}

#[derive(Debug, Deserialize)]
struct ConvResp {
    conversation: ConvInfo,
}

#[derive(Debug, Deserialize)]
struct ConvInfo {
    id: String,
}

#[derive(Debug, Deserialize)]
struct SearchResp {
    hits: Vec<serde_json::Value>,
}

#[derive(Clone, Default)]
struct HttpClient;

fn make_http_client() -> HttpClient {
    HttpClient
}

async fn http_json<T: for<'de> Deserialize<'de>>(
    _client: &HttpClient,
    method: Method,
    url: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> Result<T> {
    let uri: http::Uri = url.parse().with_context(|| format!("invalid uri: {url}"))?;
    let host = uri
        .host()
        .ok_or_else(|| anyhow!("missing host in uri: {url}"))?
        .to_string();
    let port = uri.port_u16().unwrap_or(80);
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    let stream = TcpStream::connect((host.as_str(), port))
        .await
        .with_context(|| format!("connect failed: {host}:{port}"))?;
    let _ = stream.set_nodelay(true);
    let io = TokioIo::new(stream);
    let (mut sender, conn) = http1::handshake(io).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let authority = uri.authority().map(|a| a.as_str()).unwrap_or(&host);
    let mut req = Request::builder()
        .method(method)
        .uri(path_and_query)
        .header(header::HOST, authority)
        .header(header::CONNECTION, "close");
    if let Some(tok) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let bytes = if let Some(b) = body {
        req = req.header(header::CONTENT_TYPE, "application/json");
        Bytes::from(serde_json::to_vec(&b)?)
    } else {
        Bytes::new()
    };
    let resp = sender
        .send_request(req.body(Full::new(bytes))?)
        .await
        .with_context(|| format!("request failed: {url}"))?;
    let status = resp.status();
    let payload = resp.into_body().collect().await?.to_bytes();
    if !status.is_success() {
        bail!(
            "HTTP {status} from {url}: {}",
            String::from_utf8_lossy(&payload)
        );
    }
    Ok(serde_json::from_slice(&payload)?)
}

fn free_local_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn random_hex_secret() -> String {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn spawn_server(bin: &PathBuf, static_dir: Option<&PathBuf>) -> Result<(ChildGuard, String)> {
    if !bin.exists() {
        bail!("server binary not found: {}", bin.display());
    }
    let port = free_local_port()?;
    let data_dir = TempDir::new()?;
    let bind = format!("127.0.0.1:{port}");
    let url = format!("http://{bind}");

    let mut cmd = Command::new(bin);
    cmd.env("RENHE_MODE", "prod")
        .env("RENHE_BIND", &bind)
        .env("RENHE_DATA_DIR", data_dir.path())
        .env("RENHE_JWT_SECRET", random_hex_secret())
        .env("RENHE_MEDIA_SIGN_KEY", random_hex_secret())
        .env("RUST_LOG", "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    if let Some(dir) = static_dir {
        cmd.arg("--static-dir").arg(dir);
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", bin.display()))?;
    Ok((
        ChildGuard {
            child,
            _data_dir: data_dir,
        },
        url,
    ))
}

async fn wait_for_health(
    client: &HttpClient,
    base_url: &str,
    mut guard: Option<&mut ChildGuard>,
) -> Result<HealthResp> {
    let health_url = format!("{base_url}/api/health");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(g) = guard.as_deref_mut() {
            if let Some(status) = g.child.try_wait()? {
                bail!("server exited prematurely with status: {status}");
            }
        }
        match http_json::<HealthResp>(client, Method::GET, &health_url, None, None).await {
            Ok(h) if h.status == "ok" => return Ok(h),
            _ if Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(err) => return Err(err),
            Ok(h) => bail!("unexpected health status: {}", h.status),
        }
    }
}

fn read_rss_mb(pid: u32) -> Option<f64> {
    // Linux: read VmRSS from /proc/<pid>/status (in kB)
    #[cfg(target_os = "linux")]
    {
        let content = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb / 1024.0);
            }
        }
        None
    }

    // macOS / Unix fallback: `ps -o rss= -p <pid>` (in KiB)
    #[cfg(not(target_os = "linux"))]
    {
        let out = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let kb: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(kb / 1024.0)
    }
}

async fn register_user(
    client: &HttpClient,
    base_url: &str,
    handle: &str,
    display_name: &str,
) -> Result<AuthResp> {
    http_json(
        client,
        Method::POST,
        &format!("{base_url}/api/auth/register"),
        None,
        Some(serde_json::json!({
            "handle": handle,
            "display_name": display_name,
            "password": "bench-password-123!",
            "device_name": "renhe-bench",
            "platform": "cli"
        })),
    )
    .await
}

async fn open_ws_with_ticket(
    client: &HttpClient,
    base_url: &str,
    token: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let ticket: WsTicketResp = http_json(
        client,
        Method::POST,
        &format!("{base_url}/api/auth/ws-ticket"),
        Some(token),
        None,
    )
    .await?;
    let ws_base = if let Some(rest) = base_url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base_url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base_url.to_string()
    };
    let ws_url = format!("{ws_base}/ws?ticket={}", ticket.ticket);
    let (stream, resp) = connect_async(&ws_url).await?;
    if resp.status() != StatusCode::SWITCHING_PROTOCOLS {
        bail!("unexpected WS upgrade status: {}", resp.status());
    }
    Ok(stream)
}

async fn ensure_friendship(
    client: &HttpClient,
    base_url: &str,
    a: &AuthResp,
    b: &AuthResp,
) -> Result<String> {
    let _: serde_json::Value = http_json(
        client,
        Method::POST,
        &format!("{base_url}/api/friends/request"),
        Some(&a.access_token),
        Some(serde_json::json!({ "user_id": b.user.id })),
    )
    .await?;
    let _: serde_json::Value = http_json(
        client,
        Method::POST,
        &format!("{base_url}/api/friends/{}/accept", a.user.id),
        Some(&b.access_token),
        None,
    )
    .await?;
    let conv: ConvResp = http_json(
        client,
        Method::POST,
        &format!("{base_url}/api/conversations/direct"),
        Some(&a.access_token),
        Some(serde_json::json!({ "peer_id": b.user.id })),
    )
    .await?;
    Ok(conv.conversation.id)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = parse_args()?;
    let client = make_http_client();

    let (mut guard, base_url, pid) = if let Some(url) = args.external_url.clone() {
        (None, url.trim_end_matches('/').to_string(), args.external_pid)
    } else {
        let (guard, url) = spawn_server(&args.server_bin, args.static_dir.as_ref())?;
        let pid = guard.pid();
        (Some(guard), url, Some(pid))
    };

    wait_for_health(&client, &base_url, guard.as_mut()).await?;
    let _guard = guard;
    tokio::time::sleep(Duration::from_millis(args.idle_wait_ms)).await;

    let idle_rss_mb = pid.and_then(read_rss_mb);

    // Register 4 accounts (stays within default prod register_burst = 5).
    let run_id = format!("{:06x}", rand::thread_rng().next_u32() & 0xffffff);
    let user_a = register_user(&client, &base_url, &format!("ba_{run_id}"), "Bench A").await?;
    let user_b = register_user(&client, &base_url, &format!("bb_{run_id}"), "Bench B").await?;
    let user_c = register_user(&client, &base_url, &format!("bc_{run_id}"), "Bench C").await?;
    let user_d = register_user(&client, &base_url, &format!("bd_{run_id}"), "Bench D").await?;

    let conv_ab = ensure_friendship(&client, &base_url, &user_a, &user_b).await?;
    let conv_cd = ensure_friendship(&client, &base_url, &user_c, &user_d).await?;

    let tokens = [
        user_a.access_token.clone(),
        user_b.access_token.clone(),
        user_c.access_token.clone(),
        user_d.access_token.clone(),
    ];

    // -----------------------------------------------------------------------
    // 1. Concurrent WebSocket capacity & PING/PONG RTT
    // -----------------------------------------------------------------------
    let open_start = Instant::now();
    let sem = Arc::new(tokio::sync::Semaphore::new(64));
    let mut open_tasks = Vec::with_capacity(args.connections);
    for i in 0..args.connections {
        let client_c = client.clone();
        let url_c = base_url.clone();
        let tok = tokens[i % tokens.len()].clone();
        let sem_c = sem.clone();
        open_tasks.push(tokio::spawn(async move {
            let _permit = sem_c.acquire().await.expect("sem");
            let ws = open_ws_with_ticket(&client_c, &url_c, &tok).await?;
            Ok::<_, anyhow::Error>(ws)
        }));
    }

    let mut conns = Vec::with_capacity(args.connections);
    for task in open_tasks {
        conns.push(task.await??);
    }
    let connections_open_ms = open_start.elapsed().as_secs_f64() * 1000.0;

    // Give server a moment to settle active_ws counter.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let health_loaded: HealthResp = http_json(
        &client,
        Method::GET,
        &format!("{base_url}/api/health"),
        None,
        None,
    )
    .await?;
    let loaded_rss_mb = pid.and_then(read_rss_mb);

    // Sample PING/PONG RTT across every live connection concurrently.
    let rtts = Arc::new(Mutex::new(Vec::with_capacity(conns.len())));
    let mut ping_handles = Vec::with_capacity(conns.len());
    for (idx, mut ws) in conns.into_iter().enumerate() {
        let rtts_c = rtts.clone();
        ping_handles.push(tokio::spawn(async move {
            let req_id = (idx + 1) as u32;
            let frame = Frame::new(req_id, FramePayload::Ping).encode()?;
            let t0 = Instant::now();
            ws.send(WsMessage::Binary(frame.into())).await?;
            while let Some(msg) = ws.next().await {
                let msg = msg?;
                if let WsMessage::Binary(bin) = msg {
                    if let Ok(decoded) = Frame::decode(&bin) {
                        if matches!(decoded.payload, FramePayload::Pong) && decoded.req_id == req_id
                        {
                            rtts_c.lock().await.push(t0.elapsed());
                            break;
                        }
                    }
                }
            }
            let _ = ws.close(None).await;
            Ok::<_, anyhow::Error>(())
        }));
    }
    for h in ping_handles {
        h.await??;
    }
    let ws_ping_rtt = Percentiles::from_durations(Arc::try_unwrap(rtts).unwrap().into_inner());

    // Wait briefly so all closed sockets clear active_ws before clean pair latency test.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // -----------------------------------------------------------------------
    // 2. End-to-end send -> receive latency (P50 / P95 / P99)
    // -----------------------------------------------------------------------
    let mut sender_a = open_ws_with_ticket(&client, &base_url, &user_a.access_token).await?;
    let mut receiver_b = open_ws_with_ticket(&client, &base_url, &user_b.access_token).await?;

    let mut ack_samples = Vec::with_capacity(args.latency_messages);
    let mut e2e_samples = Vec::with_capacity(args.latency_messages);

    for i in 0..args.latency_messages {
        let cmid = format!("lat_{run_id}_{i}");
        let req_id = (i + 1) as u32;
        let payload = Frame::new(
            req_id,
            FramePayload::SendMsg(SendMsgReq {
                conv_id: conv_ab.clone(),
                client_msg_id: cmid.clone(),
                msg_type: "text".into(),
                content: format!("benchmark latency probe #{i}"),
                media_sha256: String::new(),
                media_meta_json: String::new(),
                reply_to_id: String::new(),
            }),
        )
        .encode()?;

        let t0 = Instant::now();
        sender_a.send(WsMessage::Binary(payload.into())).await?;

        let mut got_ack: Option<Duration> = None;
        let mut got_recv: Option<Duration> = None;

        while got_ack.is_none() || got_recv.is_none() {
            tokio::select! {
                Some(res) = sender_a.next(), if got_ack.is_none() => {
                    let msg = res?;
                    if let WsMessage::Binary(bin) = msg {
                        let f = Frame::decode(&bin)?;
                        if let FramePayload::SendAck(ack) = f.payload {
                            if ack.client_msg_id == cmid {
                                if !ack.error_code.is_empty() {
                                    bail!("SEND_ACK error: {} {}", ack.error_code, ack.error_message);
                                }
                                got_ack = Some(t0.elapsed());
                            }
                        }
                    }
                }
                Some(res) = receiver_b.next(), if got_recv.is_none() => {
                    let msg = res?;
                    if let WsMessage::Binary(bin) = msg {
                        let f = Frame::decode(&bin)?;
                        if let FramePayload::SyncEvent(ev) = f.payload {
                            if let Some(m) = ev.msg {
                                if m.client_msg_id == cmid {
                                    got_recv = Some(t0.elapsed());
                                }
                            }
                        }
                    }
                }
            }
        }
        ack_samples.push(got_ack.unwrap());
        e2e_samples.push(got_recv.unwrap());
    }

    let send_ack_latency = Percentiles::from_durations(ack_samples);
    let e2e_send_to_recv_latency = Percentiles::from_durations(e2e_samples);

    // -----------------------------------------------------------------------
    // 3. Sustained throughput (pipelined sends across 2 direct conversations)
    // -----------------------------------------------------------------------
    let sender_c = open_ws_with_ticket(&client, &base_url, &user_c.access_token).await?;
    let receiver_d = open_ws_with_ticket(&client, &base_url, &user_d.access_token).await?;

    let half_a = args.throughput_messages / 2;
    let half_b = args.throughput_messages - half_a;
    let win = args.throughput_window;

    let tp_start = Instant::now();
    let t1 = run_throughput_pair(sender_a, receiver_b, conv_ab.clone(), format!("tpa_{run_id}"), half_a, win);
    let t2 = run_throughput_pair(sender_c, receiver_d, conv_cd.clone(), format!("tpb_{run_id}"), half_b, win);
    tokio::try_join!(t1, t2)?;
    let tp_elapsed = tp_start.elapsed();
    let throughput_elapsed_ms = tp_elapsed.as_secs_f64() * 1000.0;
    let throughput_msg_per_sec = if tp_elapsed.as_secs_f64() > 0.0 {
        args.throughput_messages as f64 / tp_elapsed.as_secs_f64()
    } else {
        0.0
    };
    let post_load_rss_mb = pid.and_then(read_rss_mb);

    // -----------------------------------------------------------------------
    // 4. Optional FTS5 search latency sample
    // -----------------------------------------------------------------------
    let (fts_search_latency, fts_hits_sample) = if args.fts_queries > 0 {
        let mut samples = Vec::with_capacity(args.fts_queries);
        let mut last_hits = 0usize;
        let search_url = format!("{base_url}/api/search/messages?q=benchmark&limit=30");
        for _ in 0..args.fts_queries {
            let t0 = Instant::now();
            let resp: SearchResp = http_json(
                &client,
                Method::GET,
                &search_url,
                Some(&user_a.access_token),
                None,
            )
            .await?;
            samples.push(t0.elapsed());
            last_hits = resp.hits.len();
        }
        (Some(Percentiles::from_durations(samples)), last_hits)
    } else {
        (None, 0)
    };

    let targets = TargetChecks {
        idle_rss_le_50mb: idle_rss_mb.map(|v| v <= TARGET_IDLE_RSS_MB),
        e2e_p95_lt_100ms: e2e_send_to_recv_latency.p95_ms < TARGET_P95_MS,
    };

    let report = BenchReport {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        server_url: base_url,
        server_pid: pid,
        idle_rss_mb,
        connections_target: args.connections,
        connections_active_health: health_loaded.active_ws,
        connections_open_ms,
        loaded_rss_mb,
        ws_ping_rtt,
        send_ack_latency,
        e2e_send_to_recv_latency,
        throughput_messages: args.throughput_messages,
        throughput_elapsed_ms,
        throughput_msg_per_sec,
        post_load_rss_mb,
        fts_search_latency,
        fts_hits_sample,
        targets,
    };

    if args.json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_human_report(&report);
    }

    Ok(())
}

async fn run_throughput_pair(
    sender: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    mut receiver: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    conv_id: String,
    prefix: String,
    total: usize,
    window: usize,
) -> Result<()> {
    if total == 0 {
        return Ok(());
    }
    let (mut s_tx, mut s_rx) = sender.split();
    let sem = Arc::new(tokio::sync::Semaphore::new(window));

    let sem_send = sem.clone();
    let conv_c = conv_id.clone();
    let prefix_c = prefix.clone();
    let send_task = tokio::spawn(async move {
        for i in 0..total {
            let permit = sem_send.clone().acquire_owned().await.expect("sem");
            let frame = Frame::new(
                (i + 1) as u32,
                FramePayload::SendMsg(SendMsgReq {
                    conv_id: conv_c.clone(),
                    client_msg_id: format!("{prefix_c}_{i}"),
                    msg_type: "text".into(),
                    content: format!("benchmark throughput payload #{i}"),
                    media_sha256: String::new(),
                    media_meta_json: String::new(),
                    reply_to_id: String::new(),
                }),
            )
            .encode()?;
            s_tx.send(WsMessage::Binary(frame.into())).await?;
            // Forget permit here; ack loop releases it via add_permits(1).
            permit.forget();
        }
        Ok::<_, anyhow::Error>(s_tx)
    });

    let sem_ack = sem.clone();
    let ack_task = tokio::spawn(async move {
        let mut acks = 0usize;
        while acks < total {
            let msg = s_rx
                .next()
                .await
                .ok_or_else(|| anyhow!("sender WS closed early at {acks}/{total}"))??;
            if let WsMessage::Binary(bin) = msg {
                let f = Frame::decode(&bin)?;
                if let FramePayload::SendAck(ack) = f.payload {
                    if !ack.error_code.is_empty() {
                        bail!("throughput SEND_ACK error: {} {}", ack.error_code, ack.error_message);
                    }
                    acks += 1;
                    sem_ack.add_permits(1);
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    });

    let recv_task = tokio::spawn(async move {
        let mut recvd = 0usize;
        while recvd < total {
            let msg = receiver
                .next()
                .await
                .ok_or_else(|| anyhow!("receiver WS closed early at {recvd}/{total}"))??;
            if let WsMessage::Binary(bin) = msg {
                let f = Frame::decode(&bin)?;
                if let FramePayload::SyncEvent(ev) = f.payload {
                    if ev.event_type == "message_new" {
                        if let Some(m) = ev.msg {
                            if m.client_msg_id.starts_with(&prefix) {
                                recvd += 1;
                            }
                        }
                    }
                }
            }
        }
        let _ = receiver.close(None).await;
        Ok::<_, anyhow::Error>(())
    });

    let (s_tx_res, ack_res, recv_res) = tokio::try_join!(send_task, ack_task, recv_task)
        .map_err(|e| anyhow!("throughput task join error: {e}"))?;
    let mut s_tx = s_tx_res?;
    ack_res?;
    recv_res?;
    let _ = s_tx.close().await;
    Ok(())
}

fn fmt_rss(v: Option<f64>) -> String {
    match v {
        Some(mb) => format!("{mb:.2} MB"),
        None => "n/a".to_string(),
    }
}

fn print_human_report(r: &BenchReport) {
    println!("=== renhe-im Performance Benchmark ===");
    println!("OS / Arch        : {} / {}", r.os, r.arch);
    println!("Server URL       : {}", r.server_url);
    println!(
        "Idle RSS         : {}  [target <= {:.1} MB: {}]",
        fmt_rss(r.idle_rss_mb),
        TARGET_IDLE_RSS_MB,
        match r.targets.idle_rss_le_50mb {
            Some(true) => "PASS",
            Some(false) => "FAIL",
            None => "UNKNOWN",
        }
    );
    println!(
        "Concurrency      : {} / {} active WS (opened in {:.1} ms)",
        r.connections_active_health, r.connections_target, r.connections_open_ms
    );
    println!("Loaded RSS       : {}", fmt_rss(r.loaded_rss_mb));
    println!(
        "WS PING/PONG RTT : n={} min={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms mean={:.2}ms",
        r.ws_ping_rtt.count,
        r.ws_ping_rtt.min_ms,
        r.ws_ping_rtt.p50_ms,
        r.ws_ping_rtt.p95_ms,
        r.ws_ping_rtt.p99_ms,
        r.ws_ping_rtt.max_ms,
        r.ws_ping_rtt.mean_ms
    );
    println!(
        "SEND -> ACK      : n={} min={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms mean={:.2}ms",
        r.send_ack_latency.count,
        r.send_ack_latency.min_ms,
        r.send_ack_latency.p50_ms,
        r.send_ack_latency.p95_ms,
        r.send_ack_latency.p99_ms,
        r.send_ack_latency.max_ms,
        r.send_ack_latency.mean_ms
    );
    println!(
        "E2E Send -> Recv : n={} min={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms mean={:.2}ms  [target P95 < {:.1} ms: {}]",
        r.e2e_send_to_recv_latency.count,
        r.e2e_send_to_recv_latency.min_ms,
        r.e2e_send_to_recv_latency.p50_ms,
        r.e2e_send_to_recv_latency.p95_ms,
        r.e2e_send_to_recv_latency.p99_ms,
        r.e2e_send_to_recv_latency.max_ms,
        r.e2e_send_to_recv_latency.mean_ms,
        TARGET_P95_MS,
        if r.targets.e2e_p95_lt_100ms { "PASS" } else { "FAIL" }
    );
    println!(
        "Throughput (E2E) : {} msgs in {:.1} ms => {:.1} msg/s",
        r.throughput_messages, r.throughput_elapsed_ms, r.throughput_msg_per_sec
    );
    println!("Post-Load RSS    : {}", fmt_rss(r.post_load_rss_mb));
    if let Some(fts) = &r.fts_search_latency {
        println!(
            "FTS5 Search      : n={} (hits={}) min={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms mean={:.2}ms",
            fts.count,
            r.fts_hits_sample,
            fts.min_ms,
            fts.p50_ms,
            fts.p95_ms,
            fts.p99_ms,
            fts.max_ms,
            fts.mean_ms
        );
    }
}
