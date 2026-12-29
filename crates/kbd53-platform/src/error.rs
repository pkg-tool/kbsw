//! Common error type for the platform layer.

use kbd53_i18n::{io_error, text};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    /// Physical input arrived during preflight, before any text was sent.
    /// An interrupted write must never return this retryable error.
    #[error("{}", text::input_queued())]
    InputQueued,

    /// A temporary error before a switch or write. The original edit was
    /// revalidated and remains available for an explicit retry.
    #[error(transparent)]
    BeforeWrite(Box<PlatformError>),

    /// The desktop no longer matches the ordered maps captured at startup.
    #[error("{0}")]
    LayoutsChanged(String),

    #[error("{}", text::platform_permission_denied(.0))]
    PermissionDenied(String),

    #[error("{}", text::platform_unsupported(.0))]
    Unsupported(String),

    #[error("{}", text::platform_unavailable(.0))]
    Unavailable(String),

    #[error("{}", text::platform_io(.context, io_error(.source)))]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("{}", text::platform_malformed(.0))]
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
