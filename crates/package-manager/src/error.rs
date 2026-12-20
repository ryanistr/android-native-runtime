use application_storage::app_storage::AppStorageError;
use application_storage::db::DbError;
use application_storage::layout::LayoutError;
use application_storage::profile::ProfileError;
use application_storage::snapshot::SnapshotError;
use module_engine::error::ModuleError;
use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::PolicyError;
use thiserror::Error;
use translation_cache::TranslationCacheError;

#[derive(Debug, Error)]
pub enum PackageError {
    #[error("Android guest unavailable or launch unconfirmed: {0}")]
    Guest(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("policy violation: {0}")]
    PolicyViolation(String),
    #[error("dependency or collision error: {0}")]
    DependencyOrCollision(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP/module error: {0}")]
    Module(#[from] ModuleError),
    #[error("application storage error: {0}")]
    Storage(#[from] AppStorageError),
    #[error("layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),
    #[error("snapshot error: {0}")]
    Snapshot(#[from] SnapshotError),
    #[error("translation cache error: {0}")]
    Cache(#[from] TranslationCacheError),
    #[error("policy error: {0}")]
    Policy(#[from] PolicyError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

impl PackageError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Guest(_) => ExitCode::IpcUnreachable,
            Self::PolicyViolation(_) | Self::Policy(_) => ExitCode::PolicyViolation,
            Self::DependencyOrCollision(_) => ExitCode::DependencyOrCollision,
            Self::Module(m) => m.exit_code(),
            Self::Layout(LayoutError::InvalidIdentifier { exit_code, .. }) => *exit_code,
            _ => ExitCode::ValidationError,
        }
    }
}
