use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use rand::RngCore;
use renhe_core::{DEFAULT_MAX_UPLOAD_BYTES, DEFAULT_RECALL_WINDOW_SEC, MIN_SECRET_BYTES};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Prod,
    Dev,
}

impl RunMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prod => "prod",
            Self::Dev => "dev",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RateLimitConfig {
    pub login_burst: f64,
    pub login_per_sec: f64,
    pub register_burst: f64,
    pub register_per_sec: f64,
    pub refresh_burst: f64,
    pub refresh_per_sec: f64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            login_burst: 10.0,
            login_per_sec: 0.5,
            register_burst: 5.0,
            register_per_sec: 0.2,
            refresh_burst: 20.0,
            refresh_per_sec: 1.0,
        }
    }
}

#[derive(Clone)]
pub struct ServerConfig {
    pub mode: RunMode,
    pub bind_addr: SocketAddr,
    pub data_dir: PathBuf,
    pub static_dir: Option<PathBuf>,
    pub jwt_secret: Vec<u8>,
    pub media_sign_key: Vec<u8>,
    pub max_upload_bytes: usize,
    pub recall_window_sec: i64,
    pub media_accel_prefix: Option<String>,
    pub ntfy_url: Option<String>,
    pub trust_proxy_headers: bool,
    pub rate_limits: RateLimitConfig,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("mode", &self.mode)
            .field("bind_addr", &self.bind_addr)
            .field("data_dir", &self.data_dir)
            .field("static_dir", &self.static_dir)
            .field("jwt_secret", &"[REDACTED]")
            .field("media_sign_key", &"[REDACTED]")
            .field("max_upload_bytes", &self.max_upload_bytes)
            .field("recall_window_sec", &self.recall_window_sec)
            .field("media_accel_prefix", &self.media_accel_prefix)
            .field("ntfy_url", &self.ntfy_url)
            .field("trust_proxy_headers", &self.trust_proxy_headers)
            .finish()
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("invalid RENHE_MODE '{0}': expected 'prod' or 'dev'")]
    InvalidMode(String),
    #[error("invalid RENHE_BIND '{0}': {1}")]
    InvalidBind(String, String),
    #[error("missing required secret {0} in prod mode (minimum {MIN_SECRET_BYTES} bytes)")]
    MissingSecret(&'static str),
    #[error("secret {0} is too short ({1} bytes); minimum is {MIN_SECRET_BYTES} bytes")]
    WeakSecret(&'static str, usize),
    #[error("invalid numeric config {0}='{1}'")]
    InvalidNumber(&'static str, String),
    #[error("invalid boolean config {0}='{1}': expected true/false/1/0")]
    InvalidBool(&'static str, String),
}

impl ServerConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        // Use vars_os() so unrelated non-UTF-8 shell environment variables
        // (e.g., `_` or `OLDPWD` in certain shells/locales) never panic startup.
        let vars: HashMap<String, String> = std::env::vars_os()
            .filter_map(|(k, v)| {
                let key = k.into_string().ok()?;
                if !key.starts_with("RENHE_") {
                    return None;
                }
                let val = v.to_string_lossy().into_owned();
                Some((key, val))
            })
            .collect();
        Self::from_vars(&vars)
    }

    pub fn from_vars(vars: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let mode = match vars.get("RENHE_MODE").map(|s| s.trim().to_ascii_lowercase()) {
            None => RunMode::Prod,
            Some(ref s) if s.is_empty() || s == "prod" => RunMode::Prod,
            Some(ref s) if s == "dev" => RunMode::Dev,
            Some(other) => return Err(ConfigError::InvalidMode(other)),
        };

        let bind_raw = vars
            .get("RENHE_BIND")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1:8080");
        let bind_addr: SocketAddr = bind_raw
            .parse()
            .map_err(|e: std::net::AddrParseError| ConfigError::InvalidBind(bind_raw.into(), e.to_string()))?;

        let data_dir = vars
            .get("RENHE_DATA_DIR")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./data"));

        let static_dir = vars
            .get("RENHE_STATIC_DIR")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let jwt_secret = load_secret(vars, "RENHE_JWT_SECRET", mode)?;
        let media_sign_key = load_secret(vars, "RENHE_MEDIA_SIGN_KEY", mode)?;

        let max_upload_bytes = match vars.get("RENHE_MAX_UPLOAD_BYTES").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            None => DEFAULT_MAX_UPLOAD_BYTES,
            Some(raw) => raw
                .parse::<usize>()
                .map_err(|_| ConfigError::InvalidNumber("RENHE_MAX_UPLOAD_BYTES", raw.into()))?,
        };

        let recall_window_sec = match vars.get("RENHE_RECALL_WINDOW_SEC").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            None => DEFAULT_RECALL_WINDOW_SEC,
            Some(raw) => raw
                .parse::<i64>()
                .map_err(|_| ConfigError::InvalidNumber("RENHE_RECALL_WINDOW_SEC", raw.into()))?,
        };

        let media_accel_prefix = vars
            .get("RENHE_MEDIA_ACCEL_PREFIX")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let ntfy_url = vars
            .get("RENHE_NTFY_URL")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let trust_proxy_headers = match vars
            .get("RENHE_TRUST_PROXY_HEADERS")
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            None => false,
            Some(ref s) if matches!(s.as_str(), "1" | "true" | "yes" | "on") => true,
            Some(ref s) if matches!(s.as_str(), "0" | "false" | "no" | "off") => false,
            Some(other) => return Err(ConfigError::InvalidBool("RENHE_TRUST_PROXY_HEADERS", other)),
        };

        Ok(Self {
            mode,
            bind_addr,
            data_dir,
            static_dir,
            jwt_secret,
            media_sign_key,
            max_upload_bytes,
            recall_window_sec,
            media_accel_prefix,
            ntfy_url,
            trust_proxy_headers,
            rate_limits: RateLimitConfig::default(),
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("renhe.db")
    }

    pub fn media_dir(&self) -> PathBuf {
        self.data_dir.join("media")
    }
}

fn load_secret(
    vars: &HashMap<String, String>,
    name: &'static str,
    mode: RunMode,
) -> Result<Vec<u8>, ConfigError> {
    match vars.get(name).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let bytes = raw.as_bytes();
            if bytes.len() < MIN_SECRET_BYTES {
                return Err(ConfigError::WeakSecret(name, bytes.len()));
            }
            Ok(bytes.to_vec())
        }
        None => match mode {
            RunMode::Prod => Err(ConfigError::MissingSecret(name)),
            RunMode::Dev => {
                let mut key = vec![0u8; MIN_SECRET_BYTES];
                rand::thread_rng().fill_bytes(&mut key);
                eprintln!(
                    "WARNING: {name} is unset in RENHE_MODE=dev; generated ephemeral in-memory key (sessions will reset on restart)"
                );
                Ok(key)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prod_mode_fails_closed_without_secrets() {
        let vars = HashMap::new();
        let err = ServerConfig::from_vars(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::MissingSecret("RENHE_JWT_SECRET")));
    }

    #[test]
    fn prod_mode_rejects_short_secrets() {
        let mut vars = HashMap::new();
        vars.insert("RENHE_JWT_SECRET".into(), "short-secret".into());
        vars.insert("RENHE_MEDIA_SIGN_KEY".into(), "x".repeat(32));
        let err = ServerConfig::from_vars(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::WeakSecret("RENHE_JWT_SECRET", 12)));
    }

    #[test]
    fn prod_mode_requires_media_sign_key() {
        let mut vars = HashMap::new();
        vars.insert("RENHE_JWT_SECRET".into(), "a".repeat(32));
        let err = ServerConfig::from_vars(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::MissingSecret("RENHE_MEDIA_SIGN_KEY")));
    }

    #[test]
    fn prod_mode_succeeds_with_strong_secrets() {
        let mut vars = HashMap::new();
        vars.insert("RENHE_JWT_SECRET".into(), "a".repeat(32));
        vars.insert("RENHE_MEDIA_SIGN_KEY".into(), "b".repeat(40));
        let cfg = ServerConfig::from_vars(&vars).unwrap();
        assert_eq!(cfg.mode, RunMode::Prod);
        assert_eq!(cfg.jwt_secret.len(), 32);
        assert_eq!(cfg.media_sign_key.len(), 40);
        // Debug formatting must never leak secret contents.
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains(&"a".repeat(32)));
        assert!(!dbg.contains(&"b".repeat(40)));
    }

    #[test]
    fn dev_mode_generates_ephemeral_keys() {
        let mut vars = HashMap::new();
        vars.insert("RENHE_MODE".into(), "dev".into());
        let cfg = ServerConfig::from_vars(&vars).unwrap();
        assert_eq!(cfg.mode, RunMode::Dev);
        assert_eq!(cfg.jwt_secret.len(), MIN_SECRET_BYTES);
        assert_eq!(cfg.media_sign_key.len(), MIN_SECRET_BYTES);
    }

    #[test]
    fn invalid_mode_fails_closed() {
        let mut vars = HashMap::new();
        vars.insert("RENHE_MODE".into(), "staging".into());
        let err = ServerConfig::from_vars(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidMode(_)));
    }

    #[test]
    fn trust_proxy_headers_defaults_false_and_parses_strictly() {
        let mut vars = HashMap::new();
        vars.insert("RENHE_MODE".into(), "dev".into());
        assert!(!ServerConfig::from_vars(&vars).unwrap().trust_proxy_headers);

        vars.insert("RENHE_TRUST_PROXY_HEADERS".into(), "true".into());
        assert!(ServerConfig::from_vars(&vars).unwrap().trust_proxy_headers);

        vars.insert("RENHE_TRUST_PROXY_HEADERS".into(), "maybe".into());
        let err = ServerConfig::from_vars(&vars).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidBool("RENHE_TRUST_PROXY_HEADERS", _)));
    }
}
