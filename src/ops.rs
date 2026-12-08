//! The engine's operations (ADR-0025). Every error an operation returns has one stable code, given by the one `code()` match below.

use crate::storage::StorageError;

/// The engine's own version, which the tool states in `Bagang-Version` and the server checks (ADR-0016 decision 13).
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The command that restarts the server, named when the tool and the server are different versions.
const RESTART: &str = "restart the server so it runs the same version as the tool: brew services restart bagang, or stop bagang serve and start it again";

/// Who calls an operation. Each operation decides inside itself whether the caller may run it (ADR-0025 decision 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Caller {
    /// The owner, on the owner socket.
    Owner,
}

/// The request of `status`. It takes no fields; an unknown field is refused.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StatusRequest {}

/// The answer of `status`.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Status {
    /// The server's version.
    pub(crate) version: &'static str,
}

/// Reports the server's health. An owner command (ADR-0025 decision 3).
pub(crate) fn status(caller: Caller, _request: StatusRequest) -> Result<Status, OpError> {
    match caller {
        Caller::Owner => Ok(Status { version: VERSION }),
    }
}

/// An operation's error. Its code is returned in the response envelope, and a released code is never renamed (ADR-0025 decision 8).
#[derive(Debug, thiserror::Error)]
pub(crate) enum OpError {
    /// An unexpected storage or file failure. The message carries no source text; the source is kept for the log.
    #[error("internal error")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("a key with this name exists or existed; choose another name")]
    KeyNameTaken,
    #[error("no key has this identifier")]
    KeyNotFound,
    /// The HTTP request's Host, or its absolute address, does not name the address and port the server is bound to.
    #[error("the request does not name this server's address")]
    HostRefused,
    /// The HTTP request carries an `Origin` header, so it comes from a web page.
    #[error("the request comes from a web page, and the engine serves no web page")]
    OriginRefused,
    /// No operation or owner command has the requested path.
    #[error("no operation or command has this name")]
    UnknownOperation,
    /// The body is not the request of the operation or command.
    #[error("the request body is not valid for this operation or command")]
    InvalidRequest,
    /// The request states no version in `Bagang-Version`.
    #[error("the request states no version; the server is version {server}")]
    VersionMissing { server: &'static str },
    /// The tool and the server are different versions (ADR-0016 decision 13).
    #[error("the command-line tool is version {tool} and the server is version {server}")]
    VersionMismatch { tool: String, server: &'static str },
}

impl OpError {
    /// The stable code: lower snake_case.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Internal(_) => "internal",
            Self::KeyNameTaken => "key_name_taken",
            Self::KeyNotFound => "key_not_found",
            Self::HostRefused => "host_refused",
            Self::OriginRefused => "origin_refused",
            Self::UnknownOperation => "unknown_operation",
            Self::InvalidRequest => "invalid_request",
            Self::VersionMissing { .. } => "version_missing",
            Self::VersionMismatch { .. } => "version_mismatch",
        }
    }

    /// How to correct the error.
    pub(crate) fn hint(&self) -> &'static str {
        match self {
            Self::Internal(_) => {
                "try again; if it fails again, read the engine's log in the logs folder of the data folder"
            }
            Self::KeyNameTaken => "choose a name no key has used",
            Self::KeyNotFound => "list the keys to find the identifier",
            Self::HostRefused => {
                "send the request to 127.0.0.1 and the port in settings.json, directly and not through a proxy"
            }
            Self::OriginRefused => {
                "call the engine from an agent or the command-line tool, not from a web page"
            }
            Self::UnknownOperation => "run bagang --help to see the commands",
            Self::InvalidRequest => "send a JSON object with only the fields the request takes",
            Self::VersionMissing { .. } => {
                "send the request with the bagang command-line tool of the server's version"
            }
            Self::VersionMismatch { .. } => RESTART,
        }
    }
}

impl From<StorageError> for OpError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Internal(source) => Self::Internal(source),
            StorageError::UpgradeViolation { .. } => Self::Internal(Box::new(error)),
            StorageError::KeyNameTaken => Self::KeyNameTaken,
            StorageError::KeyNotFound => Self::KeyNotFound,
        }
    }
}

#[cfg(test)]
mod tests;
