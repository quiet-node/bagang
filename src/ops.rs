//! The engine's operations (ADR-0025). Every error an operation returns has one stable code, given by the one `code()` match below.

use crate::storage::StorageError;

/// An operation's error. Its code is returned in the response envelope, and a released code is never renamed (ADR-0025 decision 8).
#[derive(Debug, thiserror::Error)]
#[cfg_attr(not(test), expect(dead_code, reason = "called from #9"))]
pub(crate) enum OpError {
    /// An unexpected storage or file failure. The message carries no source text; the source is kept for the log.
    #[error("internal error")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("a key with this name exists or existed; choose another name")]
    KeyNameTaken,
    #[error("no key has this identifier")]
    KeyNotFound,
}

impl OpError {
    /// The stable code: lower snake_case.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #9"))]
    pub(crate) fn code(&self) -> &'static str {
        todo!("{self:?}")
    }
}

impl From<StorageError> for OpError {
    fn from(error: StorageError) -> Self {
        let _ = error;
        todo!()
    }
}

#[cfg(test)]
mod tests;
