use crate::error::RootManagerError;
use crate::policy_store::RootDecision;
use application_storage::layout::StorageLayout;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Persistent root runtime configuration stored at `root/root_config.json` (F-27).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootRuntimeConfig {
    pub active_profile: String,
    pub pending_restart: bool,
    pub safe_mode: bool,
    pub default_prompt_action: RootDecision,
    pub prompt_timeout_secs: u64,
}

impl Default for RootRuntimeConfig {
    fn default() -> Self {
        Self {
            active_profile: "default".to_string(),
            pending_restart: false,
            safe_mode: false,
            default_prompt_action: RootDecision::Prompt,
            prompt_timeout_secs: 2,
        }
    }
}

impl RootRuntimeConfig {
    pub fn default_path(layout: &StorageLayout) -> PathBuf {
        layout.root_management_dir().join("root_config.json")
    }

    pub fn load_or_default(path: &Path) -> Result<Self, RootManagerError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<(), RootManagerError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("root_config.json");
        let tmp_path = path.with_file_name(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
        let content = serde_json::to_string_pretty(self)?;
        fs::write(&tmp_path, content)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }
}
