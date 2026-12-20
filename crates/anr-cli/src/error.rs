use anr_su::error::AnrSuError;
use application_storage::app_storage::AppStorageError;
use application_storage::db::DbError;
use application_storage::layout::LayoutError;
use application_storage::profile::ProfileError;
use application_storage::snapshot::SnapshotError;
use binary_translator::{ElfError, TranslatorError};
use module_engine::error::ModuleError;
use package_manager::PackageError;
use root_manager::error::RootManagerError;
use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::PolicyError;
use thiserror::Error;
use translation_cache::TranslationCacheError;

#[derive(Debug, Error)]
pub enum CliError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    PolicyViolation(String),
    #[error("{0}")]
    BootFailure(String),
    #[error("{0}")]
    IpcUnreachable(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),
    #[error("snapshot error: {0}")]
    Snapshot(#[from] SnapshotError),
    #[error("app storage error: {0}")]
    AppStorage(#[from] AppStorageError),
    #[error("policy error: {0}")]
    Policy(#[from] PolicyError),
    #[error("root manager error: {0}")]
    RootManager(#[from] RootManagerError),
    #[error("module error: {0}")]
    Module(#[from] ModuleError),
    #[error("package error: {0}")]
    Package(#[from] PackageError),
    #[error("su client error: {0}")]
    AnrSu(#[from] AnrSuError),
    #[error("translation cache error: {0}")]
    Cache(#[from] TranslationCacheError),
    #[error("translator error: {0}")]
    Translator(#[from] TranslatorError),
    #[error("ELF error: {0}")]
    Elf(#[from] ElfError),
}

impl CliError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Validation(_) => ExitCode::ValidationError,
            Self::PolicyViolation(_) | Self::Policy(_) => ExitCode::PolicyViolation,
            Self::BootFailure(_) => ExitCode::BootFailure,
            Self::IpcUnreachable(_) => ExitCode::IpcUnreachable,
            Self::Layout(LayoutError::InvalidIdentifier { exit_code, .. }) => *exit_code,
            Self::RootManager(e) => e.exit_code(),
            Self::Module(e) => e.exit_code(),
            Self::Package(e) => e.exit_code(),
            Self::AnrSu(e) => e.exit_code(),
            _ => ExitCode::ValidationError,
        }
    }
}
