pub mod domain;
pub mod error;
pub mod limits;
pub mod traits;
pub mod validation;

pub use domain::*;
pub use error::{AppError, AppResult};
pub use limits::*;
pub use traits::{ByteRange, PushPayload, PushProvider, Repo, StorageBackend, StoredObject};
pub use validation::*;

/// Generate a new time-ordered UUIDv7 string for primary keys.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Current Unix timestamp in milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Current Unix timestamp in seconds.
pub fn now_sec() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
