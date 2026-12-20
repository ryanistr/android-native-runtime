use runtime_core::exit_codes::ExitCode;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LayoutError {
    #[error("invalid package or profile identifier ({exit_code}): {message}")]
    InvalidIdentifier {
        message: String,
        exit_code: ExitCode,
    },
    #[error("storage I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Persistent directory layout under `~/.local/share/android-native-runtime/` (F-13, F-35).
#[derive(Debug, Clone)]
pub struct StorageLayout {
    root_dir: PathBuf,
}

impl StorageLayout {
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        Self {
            root_dir: root_dir.into(),
        }
    }

    pub fn default_root() -> Self {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.trim().is_empty() {
                return Self::new(PathBuf::from(xdg).join("android-native-runtime"));
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        Self::new(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("android-native-runtime"),
        )
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn state_db_path(&self) -> PathBuf {
        self.root_dir.join("state.db")
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root_dir.join("runtime")
    }

    pub fn runtime_system_dir(&self) -> PathBuf {
        self.runtime_dir().join("system")
    }

    pub fn runtime_framework_dir(&self) -> PathBuf {
        self.runtime_dir().join("framework")
    }

    pub fn runtime_vendor_dir(&self) -> PathBuf {
        self.runtime_dir().join("vendor")
    }

    pub fn runtime_native_bridge_dir(&self) -> PathBuf {
        self.runtime_dir().join("native-bridge")
    }

    pub fn root_management_dir(&self) -> PathBuf {
        self.root_dir.join("root")
    }

    pub fn modules_dir(&self) -> PathBuf {
        self.root_management_dir().join("modules")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root_management_dir().join("logs")
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.root_dir.join("profiles")
    }

    pub fn profile_dir(&self, profile_id: &str) -> Result<PathBuf, LayoutError> {
        validate_safe_segment(profile_id, "profile_id")?;
        Ok(self.profiles_dir().join(profile_id))
    }

    pub fn applications_dir(&self) -> PathBuf {
        self.root_dir.join("applications")
    }

    pub fn app_dir(&self, package_name: &str) -> Result<PathBuf, LayoutError> {
        validate_safe_segment(package_name, "package_name")?;
        Ok(self.applications_dir().join(package_name))
    }

    /// Creates all top-level directories idempotently.
    pub fn ensure_initialized(&self) -> Result<(), LayoutError> {
        let dirs = [
            self.root_dir.clone(),
            self.runtime_system_dir(),
            self.runtime_framework_dir(),
            self.runtime_vendor_dir(),
            self.runtime_native_bridge_dir(),
            self.modules_dir(),
            self.logs_dir(),
            self.profiles_dir().join("default"),
            self.profiles_dir().join("rooted"),
            self.profiles_dir().join("custom"),
            self.applications_dir(),
        ];
        for dir in dirs {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

pub fn validate_safe_segment(segment: &str, label: &str) -> Result<(), LayoutError> {
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment.contains('/')
        || segment.contains('\\')
        || segment.contains('\0')
    {
        return Err(LayoutError::InvalidIdentifier {
            message: format!("{label} '{segment}' is invalid"),
            exit_code: ExitCode::ValidationError,
        });
    }
    Ok(())
}
