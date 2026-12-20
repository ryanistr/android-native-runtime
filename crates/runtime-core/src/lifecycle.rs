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
