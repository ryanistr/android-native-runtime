use application_storage::db::DbError;
use application_storage::layout::LayoutError;
use application_storage::profile::ProfileError;
use application_storage::snapshot::SnapshotError;
use runtime_core::exit_codes::ExitCode;
use runtime_core::lifecycle::LifecycleError;
use runtime_core::overlayfs::OverlayError;
use runtime_core::policy::PolicyError;
use runtime_core::sandbox::SandboxError;
use thiserror::Error;

/// Unified error type for `module-engine`, mapping cleanly to `runtime_core::exit_codes::ExitCode`.
#[derive(Debug, Error)]
pub enum ModuleError {
    #[error("module validation error: {0}")]
    Validation(String),

    #[error("module policy or security violation: {0}")]
    PolicyViolation(String),

    #[error("module dependency or file collision error: {0}")]
    DependencyOrCollision(String),

    #[error("module boot or runtime failure: {0}")]
    BootFailure(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Db(#[from] DbError),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("storage layout error: {0}")]
    Layout(#[from] LayoutError),

    #[error("snapshot error: {0}")]
    Snapshot(#[from] SnapshotError),

    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),

    #[error("overlay error: {0}")]
    Overlay(#[from] OverlayError),

    #[error("sandbox error: {0}")]
    Sandbox(#[from] SandboxError),

    #[error("policy error: {0}")]
    Policy(#[from] PolicyError),

    #[error("lifecycle error: {0}")]
    Lifecycle(#[from] LifecycleError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

impl ModuleError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Validation(_) => ExitCode::ValidationError,
            Self::PolicyViolation(_) => ExitCode::PolicyViolation,
            Self::DependencyOrCollision(_) => ExitCode::DependencyOrCollision,
            Self::BootFailure(_) => ExitCode::BootFailure,
            Self::Io(_) => ExitCode::ValidationError,
            Self::Db(_) | Self::Sqlite(_) | Self::Json(_) => ExitCode::ValidationError,
            Self::Layout(e) => match e {
                LayoutError::InvalidIdentifier { exit_code, .. } => *exit_code,
                LayoutError::Io(_) => ExitCode::ValidationError,
            },
            Self::Snapshot(_) | Self::Profile(_) => ExitCode::ValidationError,
            Self::Overlay(e) => match e {
                OverlayError::Validation { exit_code, .. } => *exit_code,
                OverlayError::Io(_) | OverlayError::CommandFailed(_) => ExitCode::BootFailure,
            },
            Self::Sandbox(_) => ExitCode::BootFailure,
            Self::Policy(e) => e.exit_code(),
            Self::Lifecycle(e) => match e {
                LifecycleError::BootFailure { exit_code, .. } => *exit_code,
                LifecycleError::InvalidTransition { .. } => ExitCode::BootFailure,
            },
        }
    }
}
