use std::net::SocketAddr;
use std::path::PathBuf;

use mimalloc::MiMalloc;
use renhe_server::{build_app, spawn_maintenance_tasks, ServerConfig};
use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

struct CliArgs {
    static_dir: Option<PathBuf>,
}

fn parse_cli_args() -> Result<CliArgs, String> {
    let mut static_dir = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(raw_arg) = args.next() {
        let arg = raw_arg.to_string_lossy();
        if arg == "--help" || arg == "-h" {
            println!("Usage: renhe-im-server [--static-dir <DIR>]");
            println!("Environment: RENHE_BIND, RENHE_DATA_DIR, RENHE_STATIC_DIR, RENHE_MODE, RENHE_JWT_SECRET, RENHE_MEDIA_SIGN_KEY");
            std::process::exit(0);
        } else if arg == "--static-dir" {
            let value = args
                .next()
                .ok_or_else(|| "missing path value after --static-dir".to_string())?;
            if value.is_empty() {
                return Err("--static-dir path cannot be empty".to_string());
            }
            static_dir = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--static-dir=") {
            if value.is_empty() {
                return Err("--static-dir path cannot be empty".to_string());
            }
            static_dir = Some(PathBuf::from(value));
        } else {
            return Err(format!("unknown argument: {arg}"));
        }
    }
    Ok(CliArgs { static_dir })
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = match parse_cli_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("FATAL: {err}");
            std::process::exit(2);
        }
    };

    let mut config = match ServerConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("FATAL: configuration error: {err}");
            std::process::exit(1);
        }
    };

    if let Some(dir) = cli.static_dir {
        config.static_dir = Some(dir);
    }

    let bind_addr = config.bind_addr;
    let mode = config.mode;
    let static_dir_log = config
        .static_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "disabled".to_string());
    let (router, state) = match build_app(config) {
        Ok(app) => app,
        Err(err) => {
            eprintln!("FATAL: failed to initialize server: {err}");
            std::process::exit(1);
        }
    };

    let maintenance_handle = spawn_maintenance_tasks(state);

    let listener = match tokio::net::TcpListener::bind(bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            eprintln!("FATAL: failed to bind {bind_addr}: {err}");
            std::process::exit(1);
        }
    };

    tracing::info!(
        addr = %bind_addr,
        mode = %mode.as_str(),
        static_dir = %static_dir_log,
        cipher_mode = "tls_only",
        "renhe-im-server listening"
    );

    if let Err(err) = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    {
        maintenance_handle.abort();
        eprintln!("FATAL: server error: {err}");
        std::process::exit(1);
    }
    maintenance_handle.abort();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
