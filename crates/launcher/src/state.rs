use application_storage::app_storage::{AppRecord, AppStorageError};
use application_storage::db::{DbError, StateDb};
use application_storage::game_storage::{GameStorage, GameStorageError, GameStorageKind, GameStorageRecord};
use application_storage::layout::{LayoutError, StorageLayout};
use application_storage::profile::{ProfileError, ProfileKind, ProfileManager, ProfileRecord};
use application_storage::snapshot::{
    SnapshotError, SnapshotKind, SnapshotManifest, SnapshotRecord, SnapshotStore,
};
use binary_translator::TranslatorError;
use graphics_bridge::{
    probe_gpu_diagnostics, probe_wayland_display, GpuDiagnosticsReport, GpuSelection, GraphicsApi,
    GraphicsConfig, WaylandConnectionReport,
};
use input_bridge::{FpsLimiter, InputBridgeError};
use module_engine::customize::CustomizeConfig;
use module_engine::error::ModuleError;
use module_engine::module_prop::ModuleStructure;
use module_engine::recovery::RecoveryManager;
use module_engine::registry::{ModuleRecord, ModuleRegistry};
use module_engine::resolver::{resolve_modules, ModuleNode};
use module_engine::zip_extract::ZipLimits;
use package_manager::{PackageError, PackageManager, PmsSyncReport};
use root_manager::audit::{AuditEntry, AuditLogger};
use root_manager::config::RootRuntimeConfig;
use root_manager::diagnostics::{DiagnosticsEngine, DiagnosticsReport};
use root_manager::error::RootManagerError;
use root_manager::policy_store::{RootDecision, RootPolicyRecord, RootPolicyStore};
use root_manager::prompt::{PromptBroker, PromptRequest};
use runtime_core::lifecycle::{DaemonConfig, SharedRuntimeDaemon};
use runtime_core::proto::host_socket_path;
use runtime_core::sandbox::{probe_host_capabilities, HostCapabilities};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use thiserror::Error;
use translation_cache::{TranslationBackend, TranslationCacheError};

mod package_task;
pub(crate) use package_task::{PackageAction, PackageTask};
mod runtime_images;
pub use runtime_images::{ImageGeneration, DEFAULT_RELEASE_URL};
pub(crate) use runtime_images::ImageJob;

#[derive(Debug, Error)]
pub enum LauncherError {
    #[error("storage layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("game storage error: {0}")]
    GameStorage(#[from] GameStorageError),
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

/// Physical limits of the machine the launcher is running on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostLimits {
    pub cores: u32,
    pub memory_mb: u32,
}

impl HostLimits {
    pub fn detect() -> Self {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(8)
            .max(1);
        let memory_mb = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("MemTotal:"))?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .map(|kb| (kb / 1024) as u32)
            .unwrap_or(8192)
            .max(512);
        Self { cores, memory_mb }
    }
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
            dpi: 160,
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

    pub fn for_host(host: &HostLimits) -> Self {
        Self {
            cpu_cores: host.cores,
            memory_mb: host.memory_mb,
            ..Self::default()
        }
    }

    /// Keeps persisted CPU/memory preferences inside what this machine can provide.
    pub fn clamp_to(&mut self, host: &HostLimits) {
        self.cpu_cores = self.cpu_cores.clamp(1, host.cores);
        self.memory_mb = self.memory_mb.clamp(256, host.memory_mb);
    }

    pub fn display_size(&self) -> (u32, u32) {
        self.resolution
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .unwrap_or((1920, 1080))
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

/// Sidebar navigation tabs covering all 8 launcher views (F-48..F-56).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NavTab {
    Apps,
    PlayStore,
    Images,
    Runtime,
    Root,
    Modules,
    Profiles,
    Diagnostics,
    Recovery,
}

impl NavTab {
    pub const ALL: [NavTab; 9] = [
        NavTab::Apps,
        NavTab::PlayStore,
        NavTab::Images,
        NavTab::Runtime,
        NavTab::Root,
        NavTab::Modules,
        NavTab::Profiles,
        NavTab::Diagnostics,
        NavTab::Recovery,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Apps => "App list",
            Self::PlayStore => "Play Store",
            Self::Images => "Images",
            Self::Runtime => "Performance",
            Self::Root => "Root access",
            Self::Modules => "Modules",
            Self::Profiles => "Profiles",
            Self::Diagnostics => "Diagnostics",
            Self::Recovery => "Recovery",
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RootSettings {
    #[serde(default)]
    global_root_enabled: bool,
}

impl RootSettings {
    fn path(layout: &StorageLayout) -> PathBuf {
        layout.runtime_dir().join("root_settings.json")
    }

    fn load_or_default(layout: &StorageLayout) -> Self {
        let path = Self::path(layout);
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save(&self, layout: &StorageLayout) -> Result<(), String> {
        let path = Self::path(layout);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, data).map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Shared launcher state wired directly to all backend crates.
pub const PLAY_STORE_PACKAGE: &str = "com.android.vending";

pub struct LauncherState {
    pub layout: StorageLayout,
    pub db: StateDb,
    pub root_cfg: RootRuntimeConfig,
    pub root_cfg_path: PathBuf,
    pub hw_cfg: RuntimeHardwareConfig,
    pub hw_cfg_path: PathBuf,
    pub host: HostLimits,
    pub global_root_enabled: bool,
    pub(crate) android: crate::android::Monitor,
    pub notifications: Vec<crate::notifications::Notification>,
    notifications_worker: Option<std::thread::JoinHandle<Result<Vec<crate::notifications::Notification>, String>>>,
    notifications_next: std::time::Instant,
    pub(crate) task: Option<PackageTask>,
    pub(crate) pms_worker: Option<std::thread::JoinHandle<Result<PmsSyncReport, String>>>,
    pub(crate) pms_worker_profile: String,
    pub(crate) pms_next: std::time::Instant,
    pub play: crate::playstore::EmbeddedPlay,
    pub webui: crate::playstore::EmbeddedPlay,
    pub webui_module: Option<String>,

    pub images: Vec<ImageGeneration>,
    pub active_image: Option<String>,
    pub active_image_healthy: bool,
    pub active_image_mounted: bool,
    pub last_good_image: Option<String>,
    pub image_auto_load: bool,
    pub image_release_url: String,
    pub image_import_path: String,
    pub confirm_image_delete: Option<String>,
    pub(crate) image_job: Option<ImageJob>,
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
    pub host_caps: HostCapabilities,
    pub wayland_report: WaylandConnectionReport,
    pub diag_report: Option<DiagnosticsReport>,
    pub rootsvc_reachable: bool,
    pub hook_status_summary: String,

    // View input buffers
    pub artwork: crate::artwork::Artwork,
    pub vertical_list: bool,
    artwork_guest_pid: Option<u32>,
    pub app_stage: usize,
    pub app_search: String,
    pub import_open: bool,
    pub confirm_remove: Option<String>,
    pub app_apk_input: String,
    pub app_splits_input: String,
    pub module_zip_input: String,
    pub module_install_log: String,
    pub selected_module_id: Option<String>,
    pub system_prop_editor: String,

    pub perm_pkg_input: String,
    pub perm_uid_input: String,
    pub perm_decision_input: RootDecision,

    pub delete_candidate: Option<String>,
    pub new_profile_name: String,
    pub editing_profile_id: Option<String>,
    pub edit_profile_name: String,
    pub edit_profile_root: bool,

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
        let host = HostLimits::detect();
        let mut hw_cfg = if hw_cfg_path.exists() {
            RuntimeHardwareConfig::load_or_default(&hw_cfg_path)?
        } else {
            RuntimeHardwareConfig::for_host(&host)
        };
        hw_cfg.clamp_to(&host);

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
        let host_caps = probe_host_capabilities();
        let wayland_report = probe_wayland_display(None);
        let global_root_enabled = RootSettings::load_or_default(&layout).global_root_enabled;

        let mut state = Self {
            layout,
            db,
            root_cfg,
            root_cfg_path,
            hw_cfg,
            hw_cfg_path,
            host,
            global_root_enabled,
            android: Default::default(),
            notifications: Vec::new(),
            notifications_worker: None,
            notifications_next: std::time::Instant::now(),
            task: None,
            pms_worker: None,
            pms_worker_profile: String::new(),
            pms_next: std::time::Instant::now(),
            play: Default::default(),
            webui: Default::default(),
            webui_module: None,
            images: Vec::new(),
            active_image: None,
            active_image_healthy: false,
            active_image_mounted: false,
            last_good_image: None,
            image_auto_load: true,
            image_release_url: DEFAULT_RELEASE_URL.to_string(),
            image_import_path: String::new(),
            confirm_image_delete: None,
            image_job: None,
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
            host_caps,
            wayland_report,
            diag_report: None,
            rootsvc_reachable: false,
            hook_status_summary: String::new(),
            artwork: Default::default(),
            vertical_list: false,
            artwork_guest_pid: None,
            app_stage: 0,
            app_search: String::new(),
            import_open: false,
            confirm_remove: None,
            app_apk_input: String::new(),
            app_splits_input: String::new(),
            module_zip_input: String::new(),
            module_install_log: String::new(),
            selected_module_id: None,
            system_prop_editor: String::new(),
            perm_pkg_input: String::new(),
            perm_uid_input: "10000".to_string(),
            perm_decision_input: RootDecision::Prompt,
            new_profile_name: String::new(),
            editing_profile_id: None,
            edit_profile_name: String::new(),
            edit_profile_root: false,
            delete_candidate: None,
            audit_search: String::new(),
            snapshot_notes_input: String::new(),
            prompt_remember: true,
        };
        state.refresh_all()?;
        state.load_image_prefs();
        state.auto_select_image();
        state.refresh_images();
        if state.active_image.is_none() {
            state.active_tab = NavTab::Images;
        }
        Ok(state)
    }

    pub fn active_profile_id(&self) -> &str {
        &self.root_cfg.active_profile
    }

    /// Refreshes the notification strip from the running guest.
    pub(crate) fn poll_notifications(&mut self) {
        if let Some(worker) = self
            .notifications_worker
            .as_ref()
            .filter(|worker| worker.is_finished())
        {
            let _ = worker;
            let worker = self.notifications_worker.take().unwrap();
            match worker.join() {
                Ok(Ok(list)) => self.notifications = list,
                Ok(Err(error)) => {
                    eprintln!("notifications: {error}");
                    self.notifications.clear();
                }
                Err(_) => {
                    eprintln!("notifications: worker stopped");
                    self.notifications.clear();
                }
            }
            self.notifications_next = std::time::Instant::now() + std::time::Duration::from_secs(3);
        }
        let ready = self
            .android
            .last
            .as_ref()
            .is_some_and(|status| status.ready);
        if ready
            && self.notifications_worker.is_none()
            && std::time::Instant::now() >= self.notifications_next
        {
            let pid = self.android.last.as_ref().map(|status| status.init_pid).unwrap_or(0);
            self.notifications_worker = Some(std::thread::spawn(move || {
                let text = crate::notifications::read_guest_log(pid)?;
                Ok(crate::notifications::latest(&text, 5))
            }));
        }
    }

    pub fn set_status(&mut self, is_error: bool, msg: impl Into<String>) {
        self.status_banner = Some((is_error, msg.into()));
    }

    pub fn refresh_all(&mut self) -> Result<(), LauncherError> {
        let profile_id = self.root_cfg.active_profile.clone();

        let mut inventory =
            PackageManager::new().list_apps(&self.db, &self.layout, Some(&profile_id))?;
        // Play Store has its own launcher tab; the app list shows ordinary apps only.
        inventory.retain(|app| app.package_name != PLAY_STORE_PACKAGE);
        if inventory != self.apps {
            let guest_root = self
                .android
                .last
                .as_ref()
                .filter(|status| status.ready)
                .map(|status| PathBuf::from(format!("/proc/{}/root", status.init_pid)));
            self.artwork.refresh(&inventory, guest_root);
        }
        self.apps = inventory;
        self.vertical_list = self
            .layout
            .profile_dir(&profile_id)?
            .join("list-view")
            .is_file();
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

        self.gpu_diag = probe_gpu_diagnostics();
        self.host_caps = probe_host_capabilities();
        self.wayland_report = probe_wayland_display(None);
        self.hook_status_summary = Self::derive_hook_status(
            &self.host_caps,
            self.rootsvc_reachable,
            self.global_root_enabled,
        );

        let ext_gms = std::env::var("ANR_EXTERNAL_GMS_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        self.diag_report = Some(DiagnosticsEngine::generate_report(
            &profile_id,
            self.root_enabled,
            ext_gms.as_deref(),
        )?);
        self.refresh_images();

        Ok(())
    }

    fn derive_hook_status(
        host_caps: &HostCapabilities,
        rootsvc_reachable: bool,
        global_root_enabled: bool,
    ) -> String {
        let blockers = host_caps.container_blockers();
        if !blockers.is_empty() {
            format!("unavailable ({})", blockers.join(", "))
        } else if !global_root_enabled {
            "disabled (global root off)".to_string()
        } else if rootsvc_reachable {
            "connected".to_string()
        } else {
            "ready (service offline)".to_string()
        }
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
        self.run_package(PackageAction::Import, apk_paths)
    }

    pub fn update_app(&mut self, apk_paths: &[PathBuf]) -> Result<(), LauncherError> {
        self.run_package(PackageAction::Update, apk_paths)
    }

    pub fn remove_app(&mut self, pkg: &str) -> Result<(), LauncherError> {
        PackageManager::new().uninstall_app(
            &self.db,
            &self.layout,
            self.active_profile_id(),
            pkg,
        )?;
        self.refresh_all()?;
        self.set_status(false, format!("Removed package '{pkg}'"));
        Ok(())
    }

    pub fn launch_app(&mut self, pkg: &str) -> Result<(), LauncherError> {
        self.run_package(PackageAction::Launch(pkg.into()), &[])
    }

    fn run_package(
        &mut self,
        action: PackageAction,
        paths: &[PathBuf],
    ) -> Result<(), LauncherError> {
        let profile = self.active_profile_id().to_owned();
        let message = action.run(&mut self.db, &self.layout, &profile, paths)?;
        if !matches!(action, PackageAction::Launch(_)) {
            self.refresh_all()?;
        }
        self.set_status(false, message);
        Ok(())
    }

    /// True when the installed module ships a `webroot/index.html`.
    pub fn module_has_webui(&self, module_id: &str) -> bool {
        ModuleRegistry::profile_module_dir(
            &self.layout,
            self.active_profile_id(),
            module_id,
        )
        .is_ok_and(|dir| dir.join("webroot/index.html").is_file())
    }

    /// Shows one module WebUI at a time; the display stays until explicitly closed.
    pub fn open_webui(&mut self, module_id: &str) {
        if self.webui_module.as_deref() != Some(module_id) {
            self.webui.stop();
            self.webui_module = Some(module_id.to_string());
        }
    }

    pub fn close_webui(&mut self) {
        self.webui.stop();
        self.webui_module = None;
    }

    pub fn game_storage(
        &self,
        package: &str,
    ) -> Result<Option<GameStorageRecord>, LauncherError> {
        Ok(GameStorage::new(&self.db).get(package)?)
    }

    pub fn game_storages(&self) -> Result<Vec<GameStorageRecord>, LauncherError> {
        Ok(GameStorage::new(&self.db).list()?)
    }

    pub fn set_game_storage(
        &mut self,
        package: &str,
        root: &Path,
        folder: &str,
        kind: GameStorageKind,
    ) -> Result<(), LauncherError> {
        let record = GameStorage::new(&self.db).set(package, root, folder, kind)?;
        std::fs::create_dir_all(record.directory())?;
        self.set_status(false, format!("Game storage: {}", record.directory().display()));
        Ok(())
    }

    pub fn clear_game_storage(&mut self, package: &str) -> Result<(), LauncherError> {
        if GameStorage::new(&self.db).remove(package)? {
            self.set_status(false, format!("Removed storage mapping for '{package}'"));
        }
        Ok(())
    }

    pub fn sync_pms(&mut self) -> Result<PmsSyncReport, LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        let report = package_task::sync_pms_live(&self.db, &self.layout, &profile_id)?;
        self.refresh_all()?;
        self.set_status(false, package_task::sync_message(&report));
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
        self.set_status(
            false,
            format!("Created shortcut at {}", desktop_path.display()),
        );
        Ok(desktop_path)
    }

    // --- F-49 Runtime & Performance Config ---

    pub fn save_hardware_config(&mut self) -> Result<(), LauncherError> {
        self.hw_cfg.clamp_to(&self.host);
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

    pub fn set_global_root_enabled(&mut self, enabled: bool) -> Result<(), String> {
        RootSettings {
            global_root_enabled: enabled,
        }
        .save(&self.layout)?;
        self.global_root_enabled = enabled;
        self.root_cfg.pending_restart = true;
        self.root_cfg
            .save(&self.root_cfg_path)
            .map_err(|e| e.to_string())?;
        let msg = if enabled {
            "Root enabled — restart Android instance to mount modules and apply root access."
        } else {
            "Root disabled — restart Android instance to unmount modules and boot without root."
        };
        self.set_status(false, msg);
        Ok(())
    }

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
            format!("Saved host root policy={enabled} for '{profile_id}' (restart required)"),
        );
        Ok(())
    }

    /// One-tap root toggle that keeps the `default` profile isolated and unrooted.
    /// Turning root ON from `default` switches to an existing rooted profile (enabling
    /// root on it if needed) or creates an isolated `Rooted` profile and switches to it.
    pub fn toggle_root_one_tap(&mut self, desired: bool) -> Result<(), LauncherError> {
        let active_id = self.active_profile_id().to_string();
        if active_id != "default" {
            return self.set_root_enabled(desired);
        }
        if !desired {
            return Ok(());
        }
        let target_id = if let Some(existing) = self
            .profiles
            .iter()
            .find(|p| p.id == "rooted")
            .or_else(|| self.profiles.iter().find(|p| p.kind == ProfileKind::Rooted))
        {
            existing.id.clone()
        } else {
            let rec = self.create_profile("rooted", "Rooted", ProfileKind::Rooted, true)?;
            rec.id
        };
        if self.active_profile_id() != target_id {
            self.switch_profile(&target_id)?;
        }
        if !self.root_enabled {
            self.set_root_enabled(true)?;
        }
        Ok(())
    }

    pub fn save_default_prompt_action(
        &mut self,
        decision: RootDecision,
    ) -> Result<(), LauncherError> {
        self.root_cfg.default_prompt_action = decision;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.set_status(false, format!("Default prompt action set to {decision}"));
        Ok(())
    }

    // --- F-51 & F-52 Modules & ZIP Installer ---

    pub fn toggle_module(&mut self, id: &str, enabled: bool) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        ModuleRegistry::new().set_module_enabled(
            &self.db,
            &self.layout,
            &profile_id,
            id,
            enabled,
        )?;
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(
            false,
            format!("Module '{id}' enabled={enabled} (restart required)"),
        );
        Ok(())
    }

    pub fn remove_module(&mut self, id: &str) -> Result<(), LauncherError> {
        let profile_id = self.active_profile_id().to_string();
        ModuleRegistry::new().remove_module(
            &self.db,
            &self.layout,
            &profile_id,
            id,
            &CustomizeConfig {
                block_lifecycle_scripts: self.root_cfg.safe_mode,
                ..Default::default()
            },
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
        self.set_status(
            false,
            format!("Saved system.prop for '{id}' (restart required)"),
        );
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
            &CustomizeConfig {
                block_lifecycle_scripts: self.root_cfg.safe_mode,
                ..Default::default()
            },
        )?;
        self.module_install_log = format!(
            "[install_from_zip] profile={profile_id}\nmodule={} v{} ({})\nstatus=stored in host registry\npending_restart=true\n",
            rec.id, rec.version, rec.name
        );
        self.root_cfg.pending_restart = true;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(
            false,
            format!("Installed module '{}' v{}", rec.id, rec.version),
        );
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
        self.set_status(
            false,
            format!("Policy updated: {pkg} (uid {uid}) -> {decision}"),
        );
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

    pub fn set_list_view(&mut self, list: bool) -> Result<(), LauncherError> {
        let path = self
            .layout
            .profile_dir(self.active_profile_id())?
            .join("list-view");
        if list {
            std::fs::write(path, [])?;
        } else if path.try_exists()? {
            std::fs::remove_file(path)?;
        }
        self.vertical_list = list;
        self.app_stage = 0;
        Ok(())
    }
    pub fn switch_profile(&mut self, id: &str) -> Result<(), LauncherError> {
        if self.task.is_some() {
            return Err(LauncherError::Validation(
                "Wait for the current app operation to finish".into(),
            ));
        }
        let record = {
            let mut pm = ProfileManager::new(&mut self.db, &self.layout);
            pm.switch_profile(id)?
        };
        self.play.stop();
        self.webui.stop();
        self.webui_module = None;
        self.app_stage = 0;
        self.app_search.clear();
        self.import_open = false;
        self.app_apk_input.clear();
        self.app_splits_input.clear();
        self.confirm_remove = None;
        self.selected_module_id = None;
        self.system_prop_editor.clear();
        self.module_install_log.clear();
        self.root_cfg.active_profile = record.id.clone();
        self.root_cfg.pending_restart |= self.root_enabled != record.root_enabled;
        self.root_cfg.save(&self.root_cfg_path)?;
        self.refresh_all()?;
        self.set_status(false, format!("Switched to {}", record.name));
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

    pub fn clone_profile(
        &mut self,
        source_id: &str,
        new_id: &str,
        new_name: &str,
    ) -> Result<ProfileRecord, LauncherError> {
        let (src_kind, src_root) = {
            let pm = ProfileManager::new(&mut self.db, &self.layout);
            let src = pm.get_profile(source_id)?.ok_or_else(|| {
                LauncherError::Validation(format!("source profile '{source_id}' not found"))
            })?;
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

    pub fn validate_profile_name(
        &self,
        name: &str,
        exclude_id: Option<&str>,
    ) -> Result<String, LauncherError> {
        let trimmed = name.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > 40
            || trimmed.chars().any(char::is_control)
        {
            return Err(LauncherError::Validation(
                "Enter a profile name of up to 40 characters.".into(),
            ));
        }
        if self.profiles.iter().any(|p| {
            Some(p.id.as_str()) != exclude_id
                && (p.name.eq_ignore_ascii_case(trimmed) || p.id.eq_ignore_ascii_case(trimmed))
        }) {
            return Err(LauncherError::Validation(
                "Choose a different profile name.".into(),
            ));
        }
        Ok(trimmed.to_owned())
    }

    pub fn update_profile(
        &mut self,
        profile_id: &str,
        new_name: &str,
        root_enabled: bool,
    ) -> Result<(), LauncherError> {
        let Some(existing) = self.profiles.iter().find(|p| p.id == profile_id).cloned() else {
            let err = LauncherError::Validation(format!("profile '{profile_id}' not found"));
            self.set_status(true, err.to_string());
            return Err(err);
        };
        let validated_name = match self.validate_profile_name(new_name, Some(profile_id)) {
            Ok(name) => name,
            Err(err) => {
                self.set_status(true, err.to_string());
                return Err(err);
            }
        };
        if profile_id == "default" && root_enabled {
            let err = LauncherError::Validation(
                "Root cannot be enabled on the 'default' unrooted profile".into(),
            );
            self.set_status(true, err.to_string());
            return Err(err);
        }
        let updated = match self
            .db
            .update_profile(profile_id, &validated_name, root_enabled)
        {
            Ok(n) => n,
            Err(err) => {
                let le = LauncherError::from(err);
                self.set_status(true, le.to_string());
                return Err(le);
            }
        };
        if updated == 0 {
            let err = LauncherError::Validation(format!("profile '{profile_id}' not found"));
            self.set_status(true, err.to_string());
            return Err(err);
        }
        let root_changed = existing.root_enabled != root_enabled;
        if root_changed && self.active_profile_id() == profile_id {
            self.root_cfg.pending_restart = true;
            if let Err(err) = self.root_cfg.save(&self.root_cfg_path) {
                let le = LauncherError::from(err);
                self.set_status(true, le.to_string());
                return Err(le);
            }
        }
        self.refresh_all()?;
        let msg = if root_changed {
            format!("Updated '{validated_name}' (restart required)")
        } else {
            format!("Updated '{validated_name}'")
        };
        self.set_status(false, msg);
        Ok(())
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<(), LauncherError> {
        {
            let mut pm = ProfileManager::new(&mut self.db, &self.layout);
            pm.delete_profile(id)?;
        }
        if self.editing_profile_id.as_deref() == Some(id) {
            self.editing_profile_id = None;
            self.edit_profile_name.clear();
        }
        self.refresh_all()?;
        self.set_status(false, format!("Deleted profile '{id}'"));
        Ok(())
    }

    // --- F-56 Recovery & Safe Mode ---

    pub fn create_manual_snapshot(
        &mut self,
        notes: Option<String>,
    ) -> Result<SnapshotRecord, LauncherError> {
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

    pub fn rollback_snapshot(
        &mut self,
        snapshot_id: &str,
    ) -> Result<SnapshotRecord, LauncherError> {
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
            self.set_status(
                false,
                "Safe Mode enabled (modules & root bypassed on next start)",
            );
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
