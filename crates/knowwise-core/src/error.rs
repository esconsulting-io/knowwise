//! Library errors. Per-file extraction problems are data on reports, not `Err`.

use std::path::PathBuf;

/// Stable failure of a KnowWise library call.
///
/// Per-file outcomes (corrupt PDF, legacy `.doc`, secret ignore) are recorded
/// on [`crate::UpdateReport`] and are never returned as `Err`.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No index exists. `search` never creates one.
    #[error("no KnowWise index found for {root}")]
    NoIndex { root: PathBuf, hint: String },
    /// The on-disk index is newer, corrupt, or incompatible and was not rebuilt.
    ///
    /// `reason` is the message printed and returned in `knowwise.error/v1`.
    /// An index from 0.3.0 or earlier uses the migration sentence, including
    /// the `Run: knowwise up --rebuild` command.
    #[error("{reason}")]
    IncompatibleIndex { reason: String },
    /// Another writer held the index lock until the wait expired.
    #[error("index is locked by another writer")]
    Locked,
    /// Filesystem error (unreadable root, disk full, index directory not writable for `up`).
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Bad arguments that are not a query-syntax error (keyword queries have none).
    #[error("{message}")]
    InvalidRequest { message: String },
    /// The caller cancelled the operation.
    #[error("cancelled")]
    Cancelled,
    /// A programming failure, not a bad document.
    #[error("{message}")]
    Internal { message: String },
}

impl Error {
    /// Process exit code used by the `knowwise` CLI.
    pub fn code(&self) -> i32 {
        match self {
            Error::NoIndex { .. } => 3,
            Error::IncompatibleIndex { .. } => 4,
            Error::Locked => 5,
            Error::Io(_) => 10,
            Error::InvalidRequest { .. } => 2,
            Error::Cancelled => 130,
            Error::Internal { .. } => 70,
        }
    }

    /// Stable machine name for `knowwise.error/v1`.
    pub fn name(&self) -> &'static str {
        match self {
            Error::NoIndex { .. } => "no_index",
            Error::IncompatibleIndex { .. } => "incompatible_index",
            Error::Locked => "locked",
            Error::Io(_) => "io_error",
            Error::InvalidRequest { .. } => "invalid_request",
            Error::Cancelled => "cancelled",
            Error::Internal { .. } => "internal",
        }
    }

    /// A sentence telling a person what to do next, when there is one. The
    /// CLI prints it under the error and puts it in `knowwise.error/v1`.
    pub fn hint(&self) -> Option<&str> {
        match self {
            Error::NoIndex { hint, .. } => Some(hint.as_str()),
            Error::IncompatibleIndex { reason } => Some(reason.find("Run:").map_or(
                "re-run `knowwise up` to rebuild, or pass --no-auto-rebuild to keep this error",
                |i| reason[i..].trim(),
            )),
            _ => None,
        }
    }

    /// Build an invalid-request error. Exit code 2.
    pub fn invalid(message: impl Into<String>) -> Self {
        Error::InvalidRequest {
            message: message.into(),
        }
    }

    /// Build an internal error. Exit code 70.
    pub fn internal(message: impl Into<String>) -> Self {
        Error::Internal {
            message: message.into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_match_the_cli_table() {
        let err = Error::NoIndex {
            root: PathBuf::from("/data"),
            hint: "run knowwise up".into(),
        };
        assert_eq!(err.code(), 3);
        assert_eq!(err.name(), "no_index");
        assert_eq!(Error::Locked.code(), 5);
        assert_eq!(Error::Cancelled.code(), 130);
        assert_eq!(Error::Io(std::io::Error::other("disk")).code(), 10);
    }
}
