use crate::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BootState {
    Stopped,
    StartingInit,
    ZygoteReady,
    BootCompleted,
    SafeMode,
    ShuttingDown,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleConfig {
    pub boot_timeout_secs: u64,
    pub max_boot_failures: u32,
}

impl Default for LifecycleConfig {
    fn default() -> Self {
        Self {
            boot_timeout_secs: 45,
            max_boot_failures: 2,
        }
    }
}

#[derive(Debug, Error)]
pub enum LifecycleError {
    #[error("invalid lifecycle state transition from {from:?} via {event}")]
    InvalidTransition { from: BootState, event: &'static str },
    #[error("runtime boot failed ({exit_code}): {reason}")]
    BootFailure { reason: String, exit_code: ExitCode },
}

/// Manages container boot, clean shutdown, crash-loop detection, and Safe Mode fallback.
#[derive(Debug, Clone)]
pub struct LifecycleManager {
    config: LifecycleConfig,
    state: BootState,
    consecutive_failures: u32,
    overlays_disabled: bool,
    root_disabled: bool,
    last_error: Option<String>,
}

impl LifecycleManager {
    pub fn new(config: LifecycleConfig) -> Self {
        Self {
            config,
            state: BootState::Stopped,
            consecutive_failures: 0,
            overlays_disabled: false,
            root_disabled: false,
            last_error: None,
        }
    }

    pub fn config(&self) -> &LifecycleConfig {
        &self.config
    }

    pub fn state(&self) -> &BootState {
        &self.state
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn is_safe_mode(&self) -> bool {
        matches!(self.state, BootState::SafeMode)
    }

    pub fn overlays_disabled(&self) -> bool {
        self.overlays_disabled
    }

    pub fn root_disabled(&self) -> bool {
        self.root_disabled
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn start_boot(&mut self) -> Result<(), LifecycleError> {
        match self.state {
            BootState::Stopped | BootState::Failed(_) | BootState::SafeMode => {
                self.state = BootState::StartingInit;
                Ok(())
            }
            _ => Err(LifecycleError::InvalidTransition {
                from: self.state.clone(),
                event: "start_boot",
            }),
        }
    }

    pub fn mark_zygote_ready(&mut self) -> Result<(), LifecycleError> {
        if self.state == BootState::StartingInit {
            self.state = BootState::ZygoteReady;
            Ok(())
        } else {
            Err(LifecycleError::InvalidTransition {
                from: self.state.clone(),
                event: "mark_zygote_ready",
            })
        }
    }

    pub fn mark_boot_completed(&mut self) -> Result<(), LifecycleError> {
        if self.state == BootState::ZygoteReady {
            self.state = BootState::BootCompleted;
            self.consecutive_failures = 0;
            self.last_error = None;
            Ok(())
        } else {
            Err(LifecycleError::InvalidTransition {
                from: self.state.clone(),
                event: "mark_boot_completed",
            })
        }
    }

    pub fn record_boot_timeout(&mut self) -> BootState {
        self.record_boot_failure(format!(
            "boot timed out after {}s waiting for sys.boot_completed=1",
            self.config.boot_timeout_secs
        ))
    }

    pub fn record_boot_failure(&mut self, reason: impl Into<String>) -> BootState {
        let reason_str = reason.into();
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_error = Some(reason_str.clone());

        if self.consecutive_failures >= self.config.max_boot_failures {
            self.state = BootState::SafeMode;
            self.overlays_disabled = true;
            self.root_disabled = true;
        } else {
            self.state = BootState::Failed(reason_str);
        }

        self.state.clone()
    }

    pub fn begin_shutdown(&mut self) -> Result<(), LifecycleError> {
        match self.state {
            BootState::StartingInit
            | BootState::ZygoteReady
            | BootState::BootCompleted
            | BootState::SafeMode => {
                self.state = BootState::ShuttingDown;
                Ok(())
            }
            _ => Err(LifecycleError::InvalidTransition {
                from: self.state.clone(),
                event: "begin_shutdown",
            }),
        }
    }

    pub fn finish_shutdown(&mut self) -> Result<(), LifecycleError> {
        if self.state == BootState::ShuttingDown {
            self.state = BootState::Stopped;
            Ok(())
        } else {
            Err(LifecycleError::InvalidTransition {
                from: self.state.clone(),
                event: "finish_shutdown",
            })
        }
    }

    pub fn reset_safe_mode(&mut self) {
        self.consecutive_failures = 0;
        self.overlays_disabled = false;
        self.root_disabled = false;
        self.last_error = None;
        if self.state == BootState::SafeMode {
            self.state = BootState::Stopped;
        }
    }
}

/// Persistent shared headless runtime daemon state (`F-59`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DaemonState {
    Stopped,
    Initializing,
    Ready,
    Active,
    Idle,
    Stopping,
    SafeMode,
}

/// Core Android & bridge services monitored before entering `DaemonState::Ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CoreService {
    Init,
    Zygote,
    SystemServer,
    Binder,
    Ams,
    Pms,
    Wms,
    SurfaceFlinger,
    Keystore,
    PermissionController,
    WebView,
    NativeBridge,
    RootSvc,
}

impl CoreService {
    pub const ALL: [CoreService; 13] = [
        Self::Init,
        Self::Zygote,
        Self::SystemServer,
        Self::Binder,
        Self::Ams,
        Self::Pms,
        Self::Wms,
        Self::SurfaceFlinger,
        Self::Keystore,
        Self::PermissionController,
        Self::WebView,
        Self::NativeBridge,
        Self::RootSvc,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Zygote => "zygote",
            Self::SystemServer => "system_server",
            Self::Binder => "binder",
            Self::Ams => "ams",
            Self::Pms => "pms",
            Self::Wms => "wms",
            Self::SurfaceFlinger => "surfaceflinger",
            Self::Keystore => "keystore",
            Self::PermissionController => "permission_controller",
            Self::WebView => "webview",
            Self::NativeBridge => "native_bridge",
            Self::RootSvc => "rootsvc",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default)]
    pub require_root_service: bool,
    pub profile_id: String,
    pub idle_timeout_secs: u64,
    pub max_crashes: u32,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            require_root_service: false,
            profile_id: "default".to_string(),
            idle_timeout_secs: 300,
            max_crashes: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSession {
    pub package_name: String,
    pub pid: u32,
    pub started_at_epoch_secs: u64,
}

/// Manages a single persistent, shared headless Android runtime per profile (`F-59`),
/// tracking service readiness, concurrent app sessions, idle shutdown, and Safe Mode recovery.
#[derive(Debug, Clone)]
pub struct SharedRuntimeDaemon {
    config: DaemonConfig,
    state: DaemonState,
    ready_services: std::collections::BTreeSet<CoreService>,
    sessions: Vec<AppSession>,
    idle_since_secs: Option<u64>,
    consecutive_crashes: u32,
    overlays_disabled: bool,
    root_disabled: bool,
    last_error: Option<String>,
    boot_generation: u64,
    supervisor_pid: Option<u32>,
    active_image_pin: Option<String>,
}

impl SharedRuntimeDaemon {
    pub fn new(config: DaemonConfig) -> Self {
        Self {
            config,
            state: DaemonState::Stopped,
            ready_services: std::collections::BTreeSet::new(),
            sessions: Vec::new(),
            idle_since_secs: None,
            consecutive_crashes: 0,
            overlays_disabled: false,
            root_disabled: false,
            last_error: None,
            boot_generation: 0,
            supervisor_pid: None,
            active_image_pin: None,
        }
    }

    pub fn config(&self) -> &DaemonConfig {
        &self.config
    }

    pub fn profile_id(&self) -> &str {
        &self.config.profile_id
    }

    pub fn state(&self) -> &DaemonState {
        &self.state
    }

    pub fn is_safe_mode(&self) -> bool {
        matches!(self.state, DaemonState::SafeMode)
    }

    pub fn overlays_disabled(&self) -> bool {
        self.overlays_disabled
    }

    pub fn root_disabled(&self) -> bool {
        self.root_disabled
    }

    pub fn consecutive_crashes(&self) -> u32 {
        self.consecutive_crashes
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn active_sessions(&self) -> &[AppSession] {
        &self.sessions
    }

    pub fn boot_generation(&self) -> u64 {
        self.boot_generation
    }

    pub fn supervisor_pid(&self) -> Option<u32> {
        self.supervisor_pid
    }

    pub fn set_supervisor_pid(&mut self, pid: Option<u32>) {
        self.supervisor_pid = pid;
    }

    pub fn active_image_pin(&self) -> Option<&str> {
        self.active_image_pin.as_deref()
    }

    pub fn set_active_image_pin(&mut self, pin: Option<String>) {
        self.active_image_pin = pin;
    }

    pub fn start_initializing(&mut self) -> Result<(), LifecycleError> {
        match self.state {
            DaemonState::Stopped | DaemonState::SafeMode => {
                self.ready_services.clear();
                self.sessions.clear();
                self.idle_since_secs = None;
                self.boot_generation = self.boot_generation.saturating_add(1);
                self.state = DaemonState::Initializing;
                Ok(())
            }
            _ => Err(LifecycleError::BootFailure {
                reason: format!("cannot start initializing from state {:?}", self.state),
                exit_code: ExitCode::BootFailure,
            }),
        }
    }

    pub fn mark_service_ready(&mut self, service: CoreService) {
        self.ready_services.insert(service);
    }

    pub fn is_service_ready(&self, service: CoreService) -> bool {
        self.ready_services.contains(&service)
    }

    pub fn missing_services(&self) -> Vec<CoreService> {
        CoreService::ALL
            .iter()
            .copied()
            .filter(|s| *s != CoreService::RootSvc || (self.config.require_root_service && !self.root_disabled))
            .filter(|s| !self.ready_services.contains(s))
            .collect()
    }

    pub fn all_services_ready(&self) -> bool {
        self.missing_services().is_empty()
    }

    pub fn finish_initializing(&mut self) -> Result<(), LifecycleError> {
        if self.state != DaemonState::Initializing {
            return Err(LifecycleError::BootFailure {
                reason: format!("cannot finish initializing from state {:?}", self.state),
                exit_code: ExitCode::BootFailure,
            });
        }
        let missing = self.missing_services();
        if !missing.is_empty() {
            let names: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
            return Err(LifecycleError::BootFailure {
                reason: format!("core services not ready: {}", names.join(", ")),
                exit_code: ExitCode::BootFailure,
            });
        }
        self.state = DaemonState::Ready;
        self.consecutive_crashes = 0;
        self.last_error = None;
        Ok(())
    }

    pub fn start_session(
        &mut self,
        package_name: impl Into<String>,
        pid: u32,
        now_secs: u64,
    ) -> Result<(), LifecycleError> {
        match self.state {
            DaemonState::Ready | DaemonState::Active | DaemonState::Idle => {}
            _ => {
                return Err(LifecycleError::BootFailure {
                    reason: format!("cannot start app session in state {:?}", self.state),
                    exit_code: ExitCode::BootFailure,
                });
            }
        }

        let pkg = package_name.into();
        if self.sessions.iter().any(|s| s.package_name == pkg) {
            return Err(LifecycleError::BootFailure {
                reason: format!("session already active for package '{pkg}'"),
                exit_code: ExitCode::ValidationError,
            });
        }

        self.sessions.push(AppSession {
            package_name: pkg,
            pid,
            started_at_epoch_secs: now_secs,
        });
        self.idle_since_secs = None;
        self.state = DaemonState::Active;
        Ok(())
    }

    pub fn stop_session(
        &mut self,
        package_name: &str,
        now_secs: u64,
    ) -> Result<bool, LifecycleError> {
        let before = self.sessions.len();
        self.sessions.retain(|s| s.package_name != package_name);
        let removed = self.sessions.len() < before;

        if removed && self.sessions.is_empty() && self.state == DaemonState::Active {
            self.state = DaemonState::Idle;
            self.idle_since_secs = Some(now_secs);
        }
        Ok(removed)
    }

    pub fn enter_idle(&mut self, now_secs: u64) -> Result<(), LifecycleError> {
        if self.state == DaemonState::Ready && self.sessions.is_empty() {
            self.state = DaemonState::Idle;
            self.idle_since_secs = Some(now_secs);
            Ok(())
        } else {
            Err(LifecycleError::BootFailure {
                reason: format!(
                    "cannot enter idle from state {:?} with {} active sessions",
                    self.state,
                    self.sessions.len()
                ),
                exit_code: ExitCode::BootFailure,
            })
        }
    }

    pub fn should_idle_shutdown(&self, now_secs: u64) -> bool {
        if self.state != DaemonState::Idle {
            return false;
        }
        match self.idle_since_secs {
            Some(since) => now_secs.saturating_sub(since) >= self.config.idle_timeout_secs,
            None => false,
        }
    }

    pub fn begin_stopping(&mut self) -> Result<(), LifecycleError> {
        match self.state {
            DaemonState::Initializing
            | DaemonState::Ready
            | DaemonState::Active
            | DaemonState::Idle
            | DaemonState::SafeMode => {
                self.sessions.clear();
                self.idle_since_secs = None;
                self.state = DaemonState::Stopping;
                Ok(())
            }
            _ => Err(LifecycleError::BootFailure {
                reason: format!("cannot stop daemon from state {:?}", self.state),
                exit_code: ExitCode::BootFailure,
            }),
        }
    }

    pub fn finish_stopping(&mut self) -> Result<(), LifecycleError> {
        if self.state == DaemonState::Stopping {
            self.ready_services.clear();
            self.supervisor_pid = None;
            self.state = DaemonState::Stopped;
            Ok(())
        } else {
            Err(LifecycleError::BootFailure {
                reason: format!("cannot finish stopping from state {:?}", self.state),
                exit_code: ExitCode::BootFailure,
            })
        }
    }

    pub fn record_crash(&mut self, reason: impl Into<String>) -> DaemonState {
        let reason_str = reason.into();
        self.consecutive_crashes = self.consecutive_crashes.saturating_add(1);
        self.last_error = Some(reason_str);
        self.ready_services.clear();
        self.sessions.clear();
        self.idle_since_secs = None;
        self.supervisor_pid = None;

        if self.consecutive_crashes >= self.config.max_crashes {
            self.state = DaemonState::SafeMode;
            self.overlays_disabled = true;
            self.root_disabled = true;
        } else {
            self.state = DaemonState::Stopped;
        }
        self.state.clone()
    }

    pub fn reset_safe_mode(&mut self) {
        self.consecutive_crashes = 0;
        self.overlays_disabled = false;
        self.root_disabled = false;
        self.last_error = None;
        if self.state == DaemonState::SafeMode {
            self.state = DaemonState::Stopped;
        }
    }
}
