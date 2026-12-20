use application_storage::db::DbError;
use application_storage::layout::LayoutError;
use application_storage::profile::ProfileError;
use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::PolicyError;
use runtime_core::proto::ProtoError;
use thiserror::Error;

/// Error type for `root-manager`, mapping every failure to a canonical [`ExitCode`].
#[derive(Debug, Error)]
pub enum RootManagerError {
    #[error("validation error: {0}")]
    Validation(String),

    #[error("policy violation: {0}")]
    PolicyViolation(String),

    #[error("anti-cheat policy gate rejected action: {0}")]
    PolicyGate(#[from] PolicyError),

    #[error("profile not found: {0}")]
    ProfileNotFound(String),

    #[error("IPC / socket error: {0}")]
    Ipc(String),

    #[error("protocol error: {0}")]
    Proto(#[from] ProtoError),

    #[error("database error: {0}")]
    Db(#[from] DbError),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("layout error: {0}")]
    Layout(#[from] LayoutError),

    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("prompt error: {0}")]
    Prompt(String),
}

impl RootManagerError {
    /// Maps this error to the canonical `anr` CLI / runtime [`ExitCode`].
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Validation(_) | Self::ProfileNotFound(_) | Self::Json(_) | Self::Proto(_) => {
                ExitCode::ValidationError
            }
            Self::PolicyViolation(_) | Self::Prompt(_) => ExitCode::PolicyViolation,
            Self::PolicyGate(e) => e.exit_code(),
            Self::Layout(LayoutError::InvalidIdentifier { exit_code, .. }) => *exit_code,
            Self::Layout(LayoutError::Io(_)) => ExitCode::ValidationError,
            Self::Profile(ProfileError::NotFound(_)) => ExitCode::ValidationError,
            Self::Profile(ProfileError::CannotDeleteDefault) => ExitCode::PolicyViolation,
            Self::Profile(ProfileError::Layout(LayoutError::InvalidIdentifier {
                exit_code,
                ..
            })) => *exit_code,
            Self::Profile(_) => ExitCode::ValidationError,
            Self::Ipc(_) => ExitCode::IpcUnreachable,
            Self::Db(_) | Self::Sqlite(_) | Self::Io(_) => ExitCode::ValidationError,
        }
    }
}
