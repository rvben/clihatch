//! Error type, the stable error `kind` set, and the exit-code contract.
//!
//! Errors are reported as a clispec structured envelope on the last line of
//! stderr.
//!
//! Exit codes (also declared in the schema):
//! - `2` an IO or git failure
//! - `3` usage error (bad arguments, or the target directory already exists),
//!   or an invalid `.fleetlint.toml`
//!
//! `audit` also exits `1` when it finds an error-severity violation; that is
//! an outcome (the report is on stdout), not an error.

use thiserror::Error;

/// All failure modes of a clihatch run.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ClihatchError {
    /// Invalid command-line arguments (also wraps clap errors).
    #[error("{message}")]
    Usage { message: String },

    /// The target directory already exists (clihatch never overwrites).
    #[error("{path} already exists")]
    Exists { path: String },

    /// A filesystem operation failed.
    #[error("{message}")]
    Io { message: String },

    /// The audited repo's `.fleetlint.toml` is malformed or incomplete.
    #[error("{message}")]
    Config { message: String },

    /// A git operation failed.
    #[error("git: {message}")]
    Git { message: String },

    /// An external tool (gh, ssh-keygen) failed.
    #[error("{tool}: {message}")]
    Backend { tool: &'static str, message: String },
}

impl ClihatchError {
    /// Build a `Backend` error from an external tool's (trimmed) message.
    pub fn backend(tool: &'static str, message: impl Into<String>) -> Self {
        ClihatchError::Backend {
            tool,
            message: message.into().trim().to_string(),
        }
    }

    /// Stable snake_case identifier consumers branch on (the schema `errors` set).
    pub fn kind(&self) -> &'static str {
        match self {
            ClihatchError::Usage { .. } => "usage",
            ClihatchError::Exists { .. } => "exists",
            ClihatchError::Io { .. } => "io",
            ClihatchError::Config { .. } => "config",
            ClihatchError::Git { .. } => "git",
            ClihatchError::Backend { .. } => "backend",
        }
    }

    /// Actionable remediation, when there is one.
    pub fn hint(&self) -> Option<&'static str> {
        match self {
            ClihatchError::Usage { .. } => Some("see `clihatch --help` or `clihatch schema`"),
            ClihatchError::Exists { .. } => {
                Some("choose another name, or remove the existing directory")
            }
            ClihatchError::Config { .. } => {
                Some("fix .fleetlint.toml; see the audit command in `clihatch schema`")
            }
            ClihatchError::Backend { .. } => {
                Some("ensure `gh` is installed and authenticated (`gh auth status`)")
            }
            _ => None,
        }
    }

    /// The process exit code associated with this error.
    pub fn exit_code(&self) -> i32 {
        match self {
            ClihatchError::Io { .. }
            | ClihatchError::Git { .. }
            | ClihatchError::Backend { .. } => 2,
            ClihatchError::Usage { .. }
            | ClihatchError::Exists { .. }
            | ClihatchError::Config { .. } => 3,
        }
    }
}
