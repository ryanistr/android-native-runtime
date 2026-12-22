use crate::error::CliError;
use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use application_storage::profile::{ProfileKind, ProfileManager};
use root_manager::config::RootRuntimeConfig;
use root_manager::policy_store::RootDecision;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Persistent runtime hardware/display configuration stored at `runtime/runtime_config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeHardwareConfig {
    pub gpu_backend: String,
    pub fps_limit: u32,
    pub cpu_cores: u32,
    pub memory_mb: u32,
    pub resolution: String,
    pub dpi: u32,
    #[serde(default)]
    pub spoof_play_integrity: bool,
}

impl Default for RuntimeHardwareConfig {
    fn default() -> Self {
        Self {
            gpu_backend: "vulkan".to_string(),
            fps_limit: 60,
            cpu_cores: 8,
            memory_mb: 8192,
            resolution: "1920x1080".to_string(),
            dpi: 320,
            spoof_play_integrity: true,
        }
    }
}

impl RuntimeHardwareConfig {
    pub fn default_path(layout: &StorageLayout) -> PathBuf {
        layout.runtime_dir().join("runtime_config.json")
    }

    pub fn load_or_default(path: &Path) -> Result<Self, CliError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, path: &Path) -> Result<(), CliError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Shared CLI execution context holding `StorageLayout`, `StateDb`, `RootRuntimeConfig`, and `RuntimeHardwareConfig`.
pub struct CliContext {
    pub layout: StorageLayout,
    pub db: StateDb,
    pub root_cfg: RootRuntimeConfig,
    pub root_cfg_path: PathBuf,
    pub hw_cfg: RuntimeHardwareConfig,
    pub hw_cfg_path: PathBuf,
}

impl CliContext {
    pub fn open() -> Result<Self, CliError> {
        let layout = resolve_storage_layout();
        layout.ensure_initialized()?;

        let mut db = StateDb::open(&layout.state_db_path())?;
        seed_profiles(&mut db, &layout)?;

        let root_cfg_path = RootRuntimeConfig::default_path(&layout);
        let root_cfg_existed = root_cfg_path.exists();
        let mut root_cfg = RootRuntimeConfig::load_or_default(&root_cfg_path)?;
        if !root_cfg_existed {
            root_cfg.default_prompt_action = RootDecision::Deny;
        }
        let mut needs_save = !root_cfg_existed;
        {
            let pm = ProfileManager::new(&mut db, &layout);
            if let Some(active) = pm.get_active_profile()? {
                if root_cfg.active_profile != active.id {
                    root_cfg.active_profile = active.id;
                    needs_save = true;
                }
            }
        }
        if needs_save {
            root_cfg.save(&root_cfg_path)?;
        }

        let hw_cfg_path = RuntimeHardwareConfig::default_path(&layout);
        let hw_cfg = RuntimeHardwareConfig::load_or_default(&hw_cfg_path)?;

        Ok(Self {
            layout,
            db,
            root_cfg,
            root_cfg_path,
            hw_cfg,
            hw_cfg_path,
        })
    }

    pub fn save_root_cfg(&self) -> Result<(), CliError> {
        self.root_cfg.save(&self.root_cfg_path)?;
        Ok(())
    }

    pub fn save_hw_cfg(&self) -> Result<(), CliError> {
        self.hw_cfg.save(&self.hw_cfg_path)?;
        Ok(())
    }

    pub fn active_profile_id(&self) -> &str {
        &self.root_cfg.active_profile
    }
}

pub fn resolve_storage_layout() -> StorageLayout {
    if let Ok(anr_dir) = std::env::var("ANR_DATA_DIR") {
        if !anr_dir.trim().is_empty() {
            return StorageLayout::new(PathBuf::from(anr_dir));
        }
    }
    StorageLayout::default_root()
}

pub fn resolve_socket_path(layout: &StorageLayout) -> PathBuf {
    if let Ok(anr_dir) = std::env::var("ANR_DATA_DIR") {
        if !anr_dir.trim().is_empty() {
            return layout.runtime_dir().join("rootsvc.sock");
        }
    }
    runtime_core::proto::host_socket_path()
}

/// Idempotently seeds both `default` (`root_enabled=false`, `active=true` if no active)
/// and `rooted` (`root_enabled=true`, `active=false`) profiles on DB initialization.
pub fn seed_profiles(db: &mut StateDb, layout: &StorageLayout) -> Result<(), CliError> {
    let mut pm = ProfileManager::new(db, layout);
    pm.ensure_default_profile()?;
    if pm.get_profile("rooted")?.is_none() {
        pm.create_profile("rooted", "Rooted (Development)", ProfileKind::Rooted, true)?;
    }
    Ok(())
}
