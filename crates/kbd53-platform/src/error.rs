//! Common error type for the platform layer.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    /// Physical input arrived during preflight, before any text was sent.
    /// An interrupted write must never return this retryable error.
    #[error("input queued before correction")]
    InputQueued,

    /// The desktop no longer matches the ordered maps captured at startup.
    #[error("{0}")]
    LayoutsChanged(String),

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("not supported on this platform: {0}")]
    Unsupported(String),

    #[error("backend unavailable: {0}")]
    Unavailable(String),

    #[error("i/o error during {context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("malformed input from system: {0}")]
    Malformed(String),

    #[error("{0}")]
    Other(String),
}

impl PlatformError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}
