//! Domain error type shared by every layer, plus the serialisable form that is
//! sent across the IPC boundary.

use serde::Serialize;
use thiserror::Error;

pub type Result<T, E = NoirError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum NoirError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("database migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// Transport level failure (DNS, connect, timeout, TLS).
    #[error("network request to {provider} failed: {detail}")]
    Network { provider: String, detail: String },
    #[error("{provider} is unreachable (offline)")]
    Offline { provider: String },
    #[error("{provider} rejected the configured credentials")]
    InvalidCredentials { provider: String },
    #[error("{provider} credentials are not configured")]
    MissingCredentials { provider: String },
    #[error("{provider} rate limit reached; retry in {retry_after_secs}s")]
    RateLimited {
        provider: String,
        retry_after_secs: u64,
    },
    #[error("{provider} returned an unexpected response: {detail}")]
    Provider { provider: String, detail: String },
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0} was not found")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("the operation was cancelled")]
    Cancelled,
    #[error("unknown command: {0}")]
    UnknownCommand(String),
    #[error("{0}")]
    Playback(String),
    #[error("libmpv is not available: {0}")]
    MpvUnavailable(String),
    #[error("{0}")]
    Other(String),
}

impl NoirError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::InvalidInput(msg.into())
    }
    pub fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound(what.into())
    }
    pub fn other(msg: impl Into<String>) -> Self {
        Self::Other(msg.into())
    }

    /// Stable machine readable code used by the frontend to pick UI treatment.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Database(_) | Self::Migration(_) => "database",
            Self::Io(_) => "io",
            Self::Json(_) => "json",
            Self::Network { .. } => "network",
            Self::Offline { .. } => "offline",
            Self::InvalidCredentials { .. } => "invalid_credentials",
            Self::MissingCredentials { .. } => "missing_credentials",
            Self::RateLimited { .. } => "rate_limited",
            Self::Provider { .. } => "provider",
            Self::InvalidInput(_) => "invalid_input",
            Self::NotFound(_) => "not_found",
            Self::Conflict(_) => "conflict",
            Self::Cancelled => "cancelled",
            Self::UnknownCommand(_) => "unknown_command",
            Self::Playback(_) => "playback",
            Self::MpvUnavailable(_) => "mpv_unavailable",
            Self::Other(_) => "internal",
        }
    }

    /// Whether offering a "Retry" action makes sense to the user.
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Network { .. }
                | Self::Offline { .. }
                | Self::RateLimited { .. }
                | Self::Provider { .. }
        )
    }

    pub fn to_ipc(&self) -> IpcError {
        IpcError {
            code: self.code().to_string(),
            message: self.to_string(),
            retryable: self.retryable(),
        }
    }
}

/// Error shape delivered to the frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl From<NoirError> for IpcError {
    fn from(e: NoirError) -> Self {
        e.to_ipc()
    }
}

impl From<anyhow::Error> for NoirError {
    fn from(e: anyhow::Error) -> Self {
        NoirError::Other(format!("{e:#}"))
    }
}
