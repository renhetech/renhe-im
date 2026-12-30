use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::config::RateLimitConfig;

#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    last_refill: Instant,
}

/// Lightweight in-memory token-bucket rate limiter for auth endpoints.
#[derive(Clone)]
pub struct RateLimiter {
    cfg: RateLimitConfig,
    buckets: Arc<Mutex<HashMap<String, Bucket>>>,
}

impl RateLimiter {
    pub fn new(cfg: RateLimitConfig) -> Self {
        Self {
            cfg,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn allow_login(&self, key: &str) -> bool {
        self.check(
            format!("login:{key}"),
            self.cfg.login_burst,
            self.cfg.login_per_sec,
        )
    }

    pub fn allow_register(&self, key: &str) -> bool {
        self.check(
            format!("register:{key}"),
            self.cfg.register_burst,
            self.cfg.register_per_sec,
        )
    }

    pub fn allow_refresh(&self, key: &str) -> bool {
        self.check(
            format!("refresh:{key}"),
            self.cfg.refresh_burst,
            self.cfg.refresh_per_sec,
        )
    }

    fn check(&self, key: String, capacity: f64, refill_per_sec: f64) -> bool {
        let now = Instant::now();
        let mut guard = self.buckets.lock().expect("rate limiter mutex poisoned");

        // Opportunistically prune stale buckets to keep memory bounded.
        if guard.len() > 4096 {
            guard.retain(|_, b| now.duration_since(b.last_refill).as_secs() < 600);
        }

        let bucket = guard.entry(key).or_insert(Bucket {
            tokens: capacity,
            last_refill: now,
        });

        let elapsed = now.duration_since(bucket.last_refill).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * refill_per_sec).min(capacity);
        bucket.last_refill = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}
