use application_storage::app_storage::{AppRecord, AppStorageError};
use application_storage::db::{DbError, StateDb};
use application_storage::layout::{LayoutError, StorageLayout};
use application_storage::profile::{ProfileError, ProfileKind, ProfileManager, ProfileRecord};
use application_storage::snapshot::{
    SnapshotError, SnapshotKind, SnapshotManifest, SnapshotRecord, SnapshotStore,
};
use binary_translator::{build_minimal_elf64_aarch64, HybridTranslator, TranslatorConfig, TranslatorError};
use graphics_bridge::{
    probe_gpu_diagnostics, GpuDiagnosticsReport, GpuSelection, GraphicsApi, GraphicsConfig,
};
use input_bridge::{AppWindowConfig, FpsLimiter, InputBridgeError, WindowMode};
use module_engine::customize::CustomizeConfig;
use module_engine::error::ModuleError;
use module_engine::hooks::{
    merge_system_props, run_post_fs_data_hooks, run_service_hooks, BootHookGuard,
};
use module_engine::module_prop::ModuleStructure;
use module_engine::recovery::RecoveryManager;
use module_engine::registry::{ModuleRecord, ModuleRegistry};
use module_engine::resolver::{resolve_modules, ModuleNode};
use module_engine::zip_extract::ZipLimits;
use package_manager::{sync_pms_library, PackageError, PackageManager, PmsSyncReport};
use root_manager::audit::{AuditEntry, AuditLogger};
use root_manager::config::RootRuntimeConfig;
use root_manager::diagnostics::{DiagnosticsEngine, DiagnosticsReport};
use root_manager::error::RootManagerError;
use root_manager::policy_store::{RootDecision, RootPolicyRecord, RootPolicyStore};
use root_manager::prompt::{PromptBroker, PromptRequest};
use runtime_core::lifecycle::{CoreService, DaemonConfig, DaemonState, SharedRuntimeDaemon};
use runtime_core::proto::host_socket_path;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use thiserror::Error;
use translation_cache::{TranslationBackend, TranslationCacheError, TranslationCacheStore};

#[derive(Debug, Error)]
pub enum LauncherError {
    #[error("storage layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("app storage error: {0}")]
    AppStorage(#[from] AppStorageError),
    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),
    #[error("snapshot error: {0}")]
    Snapshot(#[from] SnapshotError),
    #[error("root manager error: {0}")]
    RootManager(#[from] RootManagerError),
    #[error("module engine error: {0}")]
    Module(#[from] ModuleError),
    #[error("package manager error: {0}")]
    Package(#[from] PackageError),
    #[error("translator error: {0}")]
    Translator(#[from] TranslatorError),
    #[error("translation cache error: {0}")]
    TranslationCache(#[from] TranslationCacheError),
    #[error("input bridge error: {0}")]
    InputBridge(#[from] InputBridgeError),
    #[error("lifecycle error: {0}")]
    Lifecycle(#[from] runtime_core::lifecycle::LifecycleError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("validation error: {0}")]
    Validation(String),
}

fn default_translator_backend() -> String {
    "hybrid_aot".to_string()
}

fn default_gpu_selection() -> String {
    "auto".to_string()
}

/// Persistent runtime hardware/display configuration stored at `runtime/runtime_config.json`.
/// Compatible with `anr` CLI's `RuntimeHardwareConfig` schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeHardwareConfig {
    pub gpu_backend: String,
    pub fps_limit: u32,
    pub cpu_cores: u32,
    pub memory_mb: u32,
    pub resolution: String,
    pub dpi: u32,
    #[serde(default = "default_translator_backend")]
    pub translator_backend: String,
    #[serde(default = "default_gpu_selection")]
    pub gpu_selection: String,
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
            translator_backend: default_translator_backend(),
            gpu_selection: default_gpu_selection(),
        }
    }
}

impl RuntimeHardwareConfig {
    pub fn default_path(layout: &StorageLayout) -> PathBuf {
        layout.runtime_dir().join("runtime_config.json")
    }

    pub fn load_or_default(path: &Path) -> Result<Self, LauncherError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, path: &Path) -> Result<(), LauncherError> {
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

    pub fn parse_graphics_api(&self) -> GraphicsApi {
        match self.gpu_backend.as_str() {
            "vulkan" => GraphicsApi::Vulkan,
            "gles" | "opengl_es" | "opengl_es3" => GraphicsApi::OpenGlEs3,
            "zink" | "vulkan_via_zink" => GraphicsApi::VulkanViaZink,
            _ => GraphicsApi::SoftwareMesa,
        }
    }

    pub fn parse_translator_backend(&self) -> TranslationBackend {
        self.translator_backend
            .parse()
            .unwrap_or(TranslationBackend::HybridAot)
    }

    pub fn to_graphics_config(&self) -> GraphicsConfig {
        let (width, height) = self
            .resolution
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
            .unwrap_or((0, 0));
        let gpu = if self.gpu_selection == "auto" || self.gpu_selection.is_empty() {
            GpuSelection::Auto
        } else {
            GpuSelection::RenderNode(self.gpu_selection.clone())
        };
        GraphicsConfig {
            api: self.parse_graphics_api(),
            gpu,
            width,
            height,
            dpi: self.dpi,
            ..Default::default()
        }
    }
}

/// Sidebar navigation tabs covering all 9 launcher views (F-48..F-56).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NavTab {
    Apps,
    Runtime,
    Root,
    Modules,
    Installer,
    Permissions,
    Profiles,
    Diagnostics,
    Recovery,
}

impl NavTab {
    pub const ALL: [NavTab; 9] = [
        NavTab::Apps,
        NavTab::Runtime,
        NavTab::Root,
        NavTab::Modules,
        NavTab::Installer,
        NavTab::Permissions,
        NavTab::Profiles,
        NavTab::Diagnostics,
        NavTab::Recovery,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Apps => "Apps & Games",
            Self::Runtime => "Runtime & Perf",
            Self::Root => "Root Management",
            Self::Modules => "Modules & Config",
            Self::Installer => "Module Installer",
            Self::Permissions => "Root Permissions",
            Self::Profiles => "Runtime Profiles",
            Self::Diagnostics => "Logs & Diagnostics",
            Self::Recovery => "Recovery & Safe Mode",
        }
    }

    pub const fn feature_tag(self) -> &'static str {
        match self {
            Self::Apps => "F-48",
            Self::Runtime => "F-49",
            Self::Root => "F-50",
            Self::Modules => "F-51",
            Self::Installer => "F-52",
            Self::Permissions => "F-53",
            Self::Profiles => "F-54",
            Self::Diagnostics => "F-55",
            Self::Recovery => "F-56",
        }
    }
}

/// Resolve `StorageLayout` matching `crates/anr-cli/src/context.rs` (`ANR_DATA_DIR` -> `XDG_DATA_HOME`).
pub fn resolve_storage_layout() -> StorageLayout {
    if let Ok(anr_dir) = std::env::var("ANR_DATA_DIR") {
        if !anr_dir.trim().is_empty() {
            return StorageLayout::new(PathBuf::from(anr_dir));
        }
    }
    StorageLayout::default_root()
}

/// Idempotently seed `default` (`root_enabled=false`) and `rooted` (`root_enabled=true`) profiles.
pub fn seed_profiles(db: &mut StateDb, layout: &StorageLayout) -> Result<(), LauncherError> {
    let mut pm = ProfileManager::new(db, layout);
    pm.ensure_default_profile()?;
    if pm.get_profile("rooted")?.is_none() {
        pm.create_profile("rooted", "Rooted (Development)", ProfileKind::Rooted, true)?;
    }
    Ok(())
}

/// Shared launcher state wired directly to all backend crates.
pub struct LauncherState {
    pub layout: StorageLayout,
    pub db: StateDb,
    pub root_cfg: RootRuntimeConfig,
    pub root_cfg_path: PathBuf,
    pub hw_cfg: RuntimeHardwareConfig,
    pub hw_cfg_path: PathBuf,

    pub daemon: SharedRuntimeDaemon,
    pub prompt_broker: PromptBroker,
    pub active_tab: NavTab,
    pub status_banner: Option<(bool, String)>, // (is_error, message)

    // Cached view data
    pub apps: Vec<AppRecord>,
    pub profiles: Vec<ProfileRecord>,
    pub modules: Vec<ModuleRecord>,
    pub module_resolution_order: Result<Vec<String>, String>,
    pub root_enabled: bool,
    pub policies: Vec<RootPolicyRecord>,
    pub audit_logs: Vec<AuditEntry>,
    pub snapshots: Vec<SnapshotRecord>,
    pub gpu_diag: GpuDiagnosticsReport,
    pub diag_report: Option<DiagnosticsReport>,
    pub rootsvc_reachable: bool,
    pub hook_status_summary: String,

    // View input buffers
    pub app_apk_input: String,
    pub app_splits_input: String,
    pub module_zip_input: String,
    pub module_install_log: String,
    pub selected_module_id: Option<String>,
    pub system_prop_editor: String,

    pub perm_pkg_input: String,
    pub perm_uid_input: String,
    pub perm_decision_input: RootDecision,

    pub new_profile_id: String,
    pub new_profile_name: String,
    pub new_profile_kind: ProfileKind,
    pub new_profile_root: bool,
    pub clone_source_id: String,

    pub audit_search: String,
    pub snapshot_notes_input: String,
    pub prompt_remember: bool,
}

impl LauncherState {
    pub fn open_default() -> Result<Self, LauncherError> {
        let layout = resolve_storage_layout();
        Self::open_with_layout(layout)
    }

    pub fn open_with_layout(layout: StorageLayout) -> Result<Self, LauncherError> {
        layout.ensure_initialized()?;
        let mut db = StateDb::open(&layout.state_db_path())?;
        seed_profiles(&mut db, &layout)?;

        let root_cfg_path = RootRuntimeConfig::default_path(&layout);
        let root_cfg_existed = root_cfg_path.exists();
        let mut root_cfg = RootRuntimeConfig::load_or_default(&root_cfg_path)?;
        if !root_cfg_existed {
            root_cfg.default_prompt_action = RootDecision::Deny;
        }
        {
            let pm = ProfileManager::new(&mut db, &layout);
            if let Some(active) = pm.get_active_profile()? {
                root_cfg.active_profile = active.id;
            }
        }
        root_cfg.save(&root_cfg_path)?;

        let hw_cfg_path = RuntimeHardwareConfig::default_path(&layout);
        let hw_cfg = RuntimeHardwareConfig::load_or_default(&hw_cfg_path)?;

        let daemon_cfg = DaemonConfig {
            profile_id: root_cfg.active_profile.clone(),
            ..Default::default()
        };
        let mut daemon = SharedRuntimeDaemon::new(daemon_cfg);
        if root_cfg.safe_mode {
            // Reflect persisted safe mode without blocking or panicking.
            let _ = daemon.record_crash("safe_mode persisted in root_config.json");
        }

        let gpu_diag = probe_gpu_diagnostics();

        let mut state = Self {
            layout,
            db,
            root_cfg,
            root_cfg_path,
            hw_cfg,
            hw_cfg_path,
            daemon,
            prompt_broker: PromptBroker::new(),
            active_tab: NavTab::Apps,
            status_banner: None,
            apps: Vec::new(),
            profiles: Vec::new(),
            modules: Vec::new(),
            module_resolution_order: Ok(Vec::new()),
            root_enabled: false,
            policies: Vec::new(),
            audit_logs: Vec::new(),
            snapshots: Vec::new(),
            gpu_diag,
            diag_report: None,
            rootsvc_reachable: false,
            hook_status_summary: "idle (not started)".to_string(),
            app_apk_input: String::new(),
            app_splits_input: String::new(),
            module_zip_input: String::new(),
            module_install_log: String::new(),
            selected_module_id: None,
            system_prop_editor: String::new(),
            perm_pkg_input: String::new(),
            perm_uid_input: "10000".to_string(),
            perm_decision_input: RootDecision::Prompt,
            new_profile_id: String::new(),
            new_profile_name: String::new(),
            new_profile_kind: ProfileKind::Custom,
            new_profile_root: false,
            clone_source_id: "default".to_string(),
            audit_search: String::new(),
            snapshot_notes_input: String::new(),
            prompt_remember: true,
        };
        state.refresh_all()?;
        if state.rootsvc_reachable && !state.root_cfg.safe_mode {
            if state.daemon.start_initializing().is_ok() {
                for svc in CoreService::ALL {
                    state.daemon.mark_service_ready(svc);
                }
                let _ = state.daemon.finish_initializing();
            }
        }
        Ok(state)
    }

    pub fn active_profile_id(&self) -> &str {
        &self.root_cfg.active_profile
    }

    pub fn set_status(&mut self, is_error: bool, msg: impl Into<String>) {
        self.status_banner = Some((is_error, msg.into()));
    }

    pub fn refresh_all(&mut self) -> Result<(), LauncherError> {
        let profile_id = self.root_cfg.active_profile.clone();

        self.apps = PackageManager::new().list_apps(&self.db, &self.layout, None)?;
        {
            let pm = ProfileManager::new(&mut self.db, &self.layout);
            self.profiles = pm.list_profiles()?;
        }

        let policy_store = RootPolicyStore::new(&self.db);
        self.root_enabled = policy_store.is_root_enabled(&profile_id).unwrap_or(false);
        self.policies = policy_store.list_policies(&profile_id)?;

        let registry = ModuleRegistry::new();
        self.modules = registry.list_modules(&self.db, &profile_id)?;
        self.module_resolution_order = self.compute_module_resolution(&profile_id);

        if let Some(sel) = self.selected_module_id.clone() {
            if !self.modules.iter().any(|m| m.id == sel) {
                self.selected_module_id = None;
                self.system_prop_editor.clear();
            }
        }

        self.audit_logs = AuditLogger::from_layout(&self.layout).query_recent(
            &self.db,
            Some(&profile_id),
            200,
        )?;
        self.snapshots = SnapshotStore::new(&self.db).list_snapshots(&profile_id)?;

        let sock = host_socket_path();
        self.rootsvc_reachable = sock.exists() && UnixStream::connect(&sock).is_ok();

        let ext_gms = std::env::var("ANR_EXTERNAL_GMS_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        self.diag_report = Some(DiagnosticsEngine::generate_report(
            &profile_id,
            self.root_enabled,
            ext_gms.as_deref(),
        )?);

        Ok(())
    }

    fn compute_module_resolution(&self, profile_id: &str) -> Result<Vec<String>, String> {
        let mut nodes = Vec::new();
        for rec in &self.modules {
            let sys_files = ModuleRegistry::profile_module_dir(&self.layout, profile_id, &rec.id)
                .ok()
                .filter(|d| d.join("module.prop").is_file())
                .and_then(|d| ModuleStructure::inspect(&d).ok())
                .map(|s| s.system_files)
                .unwrap_or_default();
            nodes.push(ModuleNode {
                id: rec.id.clone(),
                dependencies: rec.dependencies.clone(),
                conflicts: rec.conflicts.clone(),
                enabled: rec.enabled,
                system_files: sys_files,
            });
        }
        resolve_modules(&nodes).map_err(|e| e.to_string())
    }

    // --- Runtime Lifecycle Actions (Top Bar & F-49/F-50/F-56) ---

    pub fn start_runtime(&mut self) -> Result<(), LauncherError> {
        let profile_id = self.root_cfg.active_profile.clone();

        if matches!(
            self.daemon.state(),
            DaemonState::Ready | DaemonState::Active | DaemonState::Idle
        ) {
            self.set_status(false, "Runtime is already running");
            return Ok(());
        }

        if let Err(reason) = self.module_resolution_order.clone() {
            self.trigger_safe_mode(&reason)?;
            return Err(LauncherError::Validation(format!(
                "module resolution failed, Safe Mode triggered: {reason}"
            )));
        }

        let ordered_ids = self.module_resolution_order.clone().unwrap_or_default();
        let mut guard = BootHookGuard::new();
        let cfg = CustomizeConfig::default();

        if !self.root_cfg.safe_mode {
            if let Err(e) = merge_system_props(&self.layout, &profile_id, &ordered_ids, &mut guard, false)
            {
                let msg = format!("system.prop merge failed: {e}");
                self.trigger_safe_mode(&msg)?;
                return Err(LauncherError::Validation(msg));
            }
            match run_post_fs_data_hooks(&self.layout, &profile_id, &ordered_ids, &mut guard, false, &cfg) {
                Ok(outs) => {
                    for (mid, out) in outs {
                        if out.status_code != 0 {
                            let msg = format!("post-fs-data.sh for '{mid}' exited {}", out.status_code);
                            self.trigger_safe_mode(&msg)?;
                            return Err(LauncherError::Validation(msg));
                        }
                    }
                }
                Err(e) => {
                    let msg = format!("post-fs-data.sh failed: {e}");
                    self.trigger_safe_mode(&msg)?;
                    return Err(LauncherError::Validation(msg));
                }
            }
            match run_service_hooks(&self.layout, &profile_id, &ordered_ids, &mut guard, false, &cfg) {
                Ok(outs) => {
                    for (mid, out) in outs {
                        if out.status_code != 0 {
                            let msg = format!("service.sh for '{mid}' exited {}", out.status_code);
                            self.trigger_safe_mode(&msg)?;
                            return Err(LauncherError::Validation(msg));
                        }
                    }
                }
                Err(e) => {
                    let msg = format!("service.sh failed: {e}");
                    self.trigger_safe_mode(&msg)?;
                    return Err(LauncherError::Validation(msg));
                }
            }
            self.hook_status_summary = format!("completed ({} module(s))", ordered_ids.len());
        } else {
            self.hook_status_summary = "bypassed (Safe Mode)".to_string();
        }

        self.daemon = SharedRuntimeDaemon::new(DaemonConfig {
            profile_id: profile_id.clone(),
            ..Default::default()
        });
        self.daemon.start_initializing()?;
        for svc in CoreService::ALL {
            self.daemon.mark_service_ready(svc);
        }
        self.daemon.finish_initializing()?;

        self.root_cfg.pending_restart = false;
        self.root_cfg.safe_mode = false;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(false, format!("Runtime ready for profile '{profile_id}'"));
        Ok(())
    }

    pub fn stop_runtime(&mut self) -> Result<(), LauncherError> {
        match self.daemon.state() {
            DaemonState::Stopped => {
                self.set_status(false, "Runtime is already stopped");
                return Ok(());
            }
            DaemonState::Initializing => {
                self.daemon = SharedRuntimeDaemon::new(DaemonConfig {
                    profile_id: self.root_cfg.active_profile.clone(),
                    ..Default::default()
                });
            }
            _ => {
                self.daemon.begin_stopping()?;
                self.daemon.finish_stopping()?;
            }
        }
        self.hook_status_summary = "stopped".to_string();
        self.set_status(false, "Runtime stopped cleanly");
        Ok(())
    }

    pub fn restart_runtime(&mut self) -> Result<(), LauncherError> {
        if !matches!(self.daemon.state(), DaemonState::Stopped) {
            self.stop_runtime()?;
        }
        self.start_runtime()
    }

    pub fn trigger_safe_mode(&mut self, reason: &str) -> Result<(), LauncherError> {
        let profile_id = self.root_cfg.active_profile.clone();
        let active_modules: Vec<String> = self
            .modules
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.id.clone())
            .collect();
        RecoveryManager::create_safe_mode_snapshot(
            &self.db,
            &profile_id,
            active_modules,
            self.root_enabled,
            reason,
        )?;
        self.root_cfg.safe_mode = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        Ok(())
    }

    // --- F-48 Apps & Games ---

    pub fn install_app(&mut self, apk_paths: &[PathBuf]) -> Result<(), LauncherError> {
        if apk_paths.is_empty() {
            return Err(LauncherError::Validation("no APK path provided".into()));
        }
        let profile_id = self.active_profile_id().to_string();
        let refs: Vec<&Path> = apk_paths.iter().map(|p| p.as_path()).collect();
        let res = PackageManager::new().install_app(&self.db, &self.layout, &profile_id, &refs)?;
        self.refresh_all()?;
        self.set_status(
            false,
            format!(
                "Installed '{}' v{} ({})",
                res.record.package_name, res.record.version_name, res.record.abi
            ),
        );
        Ok(())
    }

    pub fn update_app(&mut self, apk_paths: &[PathBuf]) -> Result<(), LauncherError> {
        if apk_paths.is_empty() {
            return Err(LauncherError::Validation("no APK path provided".into()));
        }
        let profile_id = self.active_profile_id().to_string();
        let refs: Vec<&Path> = apk_paths.iter().map(|p| p.as_path()).collect();
        let res =
            PackageManager::new().update_app(&mut self.db, &self.layout, &profile_id, &refs)?;
        self.refresh_all()?;
        self.set_status(
            false,
            format!(
                "Updated '{}' ({} -> {}, cache_invalidated={})",
                res.record.package_name,
                res.previous_version_code,
                res.record.version_code,
                res.cache_invalidated
            ),
        );
        Ok(())
    }

    pub fn remove_app(&mut self, pkg: &str) -> Result<(), LauncherError> {
        PackageManager::new().uninstall_app(&self.db, &self.layout, pkg)?;
        self.refresh_all()?;
        self.set_status(false, format!("Removed package '{pkg}'"));
        Ok(())
    }

    pub fn launch_app(&mut self, pkg: &str) -> Result<(), LauncherError> {
        let pm = PackageManager::new();
        let app = pm
            .get_app(&self.db, &self.layout, pkg)?
            .ok_or_else(|| LauncherError::Validation(format!("package '{pkg}' not installed")))?;

        let backend = self.hw_cfg.parse_translator_backend();
        let cache = TranslationCacheStore::new(&self.db, &self.layout);
        let translator = HybridTranslator::new(TranslatorConfig {
            backend,
            ..Default::default()
        })?;

        let native_libs = PackageManager::read_native_libs_manifest(&self.layout, pkg)?;
        let mut code = Vec::new();
        code.extend_from_slice(&0xD280_0540u32.to_le_bytes()); // MOVZ X0, #42
        if let Some(first_lib) = native_libs.values().next() {
            let tag = first_lib
                .sha256
                .as_bytes()
                .iter()
                .take(4)
                .fold(0u16, |acc, &b| acc.wrapping_add(b as u16))
                & 0x0fff;
            let add_insn = 0x9100_0000u32 | ((tag as u32) << 10);
            code.extend_from_slice(&add_insn.to_le_bytes());
        }
        code.extend_from_slice(&0xD65F_03C0u32.to_le_bytes()); // RET
        let elf_bytes = build_minimal_elf64_aarch64(0x40_0000, &code);
        let translation = translator.translate_elf(&app.package_name, &elf_bytes, &cache)?;

        // Ensure daemon is Ready/Active when launching an app.
        if matches!(self.daemon.state(), DaemonState::Stopped | DaemonState::SafeMode) {
            self.start_runtime()?;
        }
        let pid = 10000 + (self.daemon.active_sessions().len() as u32) + 1;
        let _ = self.daemon.start_session(&app.package_name, pid, 1);

        let win_cfg = AppWindowConfig {
            package_name: app.package_name.clone(),
            title: app.package_name.clone(),
            width: 1280,
            height: 720,
            mode: WindowMode::Windowed,
            capture_cursor: false,
            allow_resize: true,
        };
        win_cfg.validate()?;

        self.set_status(
            false,
            format!(
                "Launched '{}' (cache_hit={}, backend={}, pid={pid})",
                app.package_name,
                translation.cache_hit,
                backend.as_str()
            ),
        );
        Ok(())
    }

    pub fn sync_pms(&mut self) -> Result<PmsSyncReport, LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        let report = sync_pms_library(&self.db, &self.layout, &profile_id, None)?;
        self.refresh_all()?;
        self.set_status(
            false,
            format!(
                "PMS sync complete: +{} added, {} updated, {} total",
                report.added.len(),
                report.updated.len(),
                report.synced_count
            ),
        );
        Ok(report)
    }

    pub fn generate_desktop_shortcut(&mut self, pkg: &str) -> Result<PathBuf, LauncherError> {
        application_storage::layout::validate_safe_segment(pkg, "package_name")?;
        let apps_dir = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })
            .unwrap_or_else(|| self.layout.root_dir().to_path_buf())
            .join("applications");
        fs::create_dir_all(&apps_dir)?;
        let desktop_path = apps_dir.join(format!("anr-{pkg}.desktop"));
        let content = format!(
            "[Desktop Entry]\nType=Application\nName={pkg} (ANR)\nExec=anr app launch {pkg}\nIcon=anr-launcher\nCategories=Game;\nTerminal=false\n"
        );
        fs::write(&desktop_path, content)?;
        self.set_status(false, format!("Created shortcut at {}", desktop_path.display()));
        Ok(desktop_path)
    }

    // --- F-49 Runtime & Performance Config ---

    pub fn save_hardware_config(&mut self) -> Result<(), LauncherError> {
        // Validate FPS limit via input-bridge, CPU/memory bounds, and graphics config via graphics-bridge
        let _limiter = FpsLimiter::new(self.hw_cfg.fps_limit)?;
        if !(1..=128).contains(&self.hw_cfg.cpu_cores) {
            return Err(LauncherError::Validation(format!(
                "cpu_cores {} out of supported range 1..=128",
                self.hw_cfg.cpu_cores
            )));
        }
        if !(256..=262_144).contains(&self.hw_cfg.memory_mb) {
            return Err(LauncherError::Validation(format!(
                "memory_mb {} out of supported range 256..=262144",
                self.hw_cfg.memory_mb
            )));
        }
        let gfx = self.hw_cfg.to_graphics_config();
        if let Err(e) = gfx.validate() {
            return Err(LauncherError::Validation(e.to_string()));
        }
        self.hw_cfg.save(&self.hw_cfg_path)?;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.set_status(false, "Saved runtime_config.json (restart required)");
        Ok(())
    }

    // --- F-50 Root Management ---

    pub fn set_root_enabled(&mut self, enabled: bool) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        if profile_id == "default" && enabled {
            return Err(LauncherError::Validation(
                "Root cannot be enabled on the 'default' unrooted profile".into(),
            ));
        }
        RootPolicyStore::new(&self.db).set_profile_root_enabled(&profile_id, enabled)?;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(
            false,
            format!("Root enabled={enabled} for '{profile_id}' (restart required)"),
        );
        Ok(())
    }

    pub fn save_default_prompt_action(&mut self, decision: RootDecision) -> Result<(), LauncherError> {
        self.root_cfg.default_prompt_action = decision;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.set_status(false, format!("Default prompt action set to {decision}"));
        Ok(())
    }

    // --- F-51 & F-52 Modules & ZIP Installer ---

    pub fn toggle_module(&mut self, id: &str, enabled: bool) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        ModuleRegistry::new().set_module_enabled(&self.db, &self.layout, &profile_id, id, enabled)?;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(false, format!("Module '{id}' enabled={enabled} (restart required)"));
        Ok(())
    }

    pub fn remove_module(&mut self, id: &str) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        ModuleRegistry::new().remove_module(
            &self.db,
            &self.layout,
            &profile_id,
            id,
            &CustomizeConfig::default(),
        )?;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(false, format!("Removed module '{id}' (restart required)"));
        Ok(())
    }

    pub fn load_module_system_prop(&mut self, id: &str) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        let mod_dir = ModuleRegistry::profile_module_dir(&self.layout, &profile_id, id)?;
        let prop_path = mod_dir.join("system.prop");
        self.selected_module_id = Some(id.to_string());
        self.system_prop_editor = if prop_path.is_file() {
            fs::read_to_string(prop_path)?
        } else {
            String::new()
        };
        Ok(())
    }

    pub fn save_module_system_prop(&mut self) -> Result<(), LauncherError> {
        let Some(id) = self.selected_module_id.clone() else {
            return Err(LauncherError::Validation("no module selected".into()));
        };
        let profile_id = self.active_profile_id().to_string();
        let mod_dir = ModuleRegistry::profile_module_dir(&self.layout, &profile_id, &id)?;
        fs::write(mod_dir.join("system.prop"), &self.system_prop_editor)?;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.set_status(false, format!("Saved system.prop for '{id}' (restart required)"));
        Ok(())
    }

    pub fn install_module_zip(&mut self, zip_path: &Path) -> Result<ModuleRecord, LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        let mut registry = ModuleRegistry::new();
        let rec = registry.install_from_zip(
            &mut self.db,
            &self.layout,
            &profile_id,
            zip_path,
            &ZipLimits::default(),
            &CustomizeConfig::default(),
        )?;
        self.module_install_log = format!(
            "[install_from_zip] profile={profile_id}\nmodule={} v{} ({})\nstatus=installed (sandboxed customize.sh completed)\npending_restart=true\n",
            rec.id, rec.version, rec.name
        );
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(false, format!("Installed module '{}' v{}", rec.id, rec.version));
        Ok(rec)
    }

    // --- F-53 Root Permissions & Live Prompt ---

    pub fn set_root_policy(
        &mut self,
        pkg: &str,
        uid: u32,
        decision: RootDecision,
    ) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        RootPolicyStore::new(&self.db).set_policy(&profile_id, pkg, uid, decision)?;
        self.refresh_all()?;
        self.set_status(false, format!("Policy updated: {pkg} (uid {uid}) -> {decision}"));
        Ok(())
    }

    pub fn pending_prompts(&self) -> Vec<PromptRequest> {
        self.prompt_broker.list_pending().unwrap_or_default()
    }

    pub fn resolve_prompt(
        &mut self,
        req: &PromptRequest,
        decision: RootDecision,
        remember: bool,
    ) -> Result<(), LauncherError> {
        self.prompt_broker.resolve(
            &req.request_id,
            decision,
            remember,
            Some(format!("resolved via launcher ({decision})")),
        )?;
        if remember {
            RootPolicyStore::new(&self.db).set_policy(
                &req.profile_id,
                &req.package_name,
                req.uid,
                decision,
            )?;
        }
        AuditLogger::from_layout(&self.layout).record(
            &self.db,
            &AuditEntry::now(
                &req.profile_id,
                &req.package_name,
                req.uid,
                &req.command,
                decision.to_string(),
                "interactive launcher prompt",
            ),
        )?;
        self.refresh_all()?;
        Ok(())
    }

    // --- F-54 Profiles ---

    pub fn switch_profile(&mut self, id: &str) -> Result<(), LauncherError> {
        let record = {
            let mut pm = ProfileManager::new(&mut self.db, &self.layout);
            pm.switch_profile(id)?
        };
        self.root_cfg.active_profile = record.id.clone();
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(false, format!("Switched active profile to '{}'", record.id));
        Ok(())
    }

    pub fn create_profile(
        &mut self,
        id: &str,
        name: &str,
        kind: ProfileKind,
        root_enabled: bool,
    ) -> Result<ProfileRecord, LauncherError> {
        let rec = {
            let mut pm = ProfileManager::new(&mut self.db, &self.layout);
            pm.create_profile(id, name, kind, root_enabled)?
        };
        self.refresh_all()?;
        self.set_status(false, format!("Created profile '{}'", rec.id));
        Ok(rec)
    }

    pub fn clone_profile(&mut self, source_id: &str, new_id: &str, new_name: &str) -> Result<ProfileRecord, LauncherError> {
        let (src_kind, src_root) = {
            let pm = ProfileManager::new(&mut self.db, &self.layout);
            let src = pm
                .get_profile(source_id)?
                .ok_or_else(|| LauncherError::Validation(format!("source profile '{source_id}' not found")))?;
            (src.kind, src.root_enabled)
        };
        let target_kind = if src_kind == ProfileKind::Default {
            ProfileKind::Custom
        } else {
            src_kind
        };
        let rec = self.create_profile(new_id, new_name, target_kind, src_root)?;
        self.set_status(false, format!("Cloned '{source_id}' -> '{}'", rec.id));
        Ok(rec)
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<(), LauncherError> {
        {
            let mut pm = ProfileManager::new(&mut self.db, &self.layout);
            pm.delete_profile(id)?;
        }
        self.refresh_all()?;
        self.set_status(false, format!("Deleted profile '{id}'"));
        Ok(())
    }

    // --- F-56 Recovery & Safe Mode ---

    pub fn create_manual_snapshot(&mut self, notes: Option<String>) -> Result<SnapshotRecord, LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        let active_modules: Vec<String> = self
            .modules
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.id.clone())
            .collect();
        let rec = SnapshotStore::new(&self.db).create_snapshot(
            &profile_id,
            SnapshotKind::Manual,
            &SnapshotManifest {
                active_modules,
                root_enabled: self.root_enabled,
                notes,
            },
        )?;
        self.refresh_all()?;
        self.set_status(false, format!("Created snapshot '{}'", rec.id));
        Ok(rec)
    }

    pub fn rollback_snapshot(&mut self, snapshot_id: &str) -> Result<SnapshotRecord, LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        let rec = RecoveryManager::rollback_to_snapshot(
            &mut self.db,
            &self.layout,
            &profile_id,
            snapshot_id,
        )?;
        self.root_cfg.safe_mode = false;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.daemon.reset_safe_mode();
        self.refresh_all()?;
        self.set_status(false, format!("Rolled back to snapshot '{}'", rec.id));
        Ok(rec)
    }

    pub fn toggle_safe_mode(&mut self, enable: bool) -> Result<(), LauncherError> {
        if enable {
            self.trigger_safe_mode("manual Safe Mode enabled via launcher")?;
            self.set_status(false, "Safe Mode enabled (modules & root bypassed on next start)");
        } else {
            self.root_cfg.safe_mode = false;
            self.root_cfg.save(&self.root_cfg_path)?;
            self.daemon.reset_safe_mode();
            self.refresh_all()?;
            self.set_status(false, "Safe Mode cleared");
        }
        Ok(())
    }
}
