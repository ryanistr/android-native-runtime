use crate::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DistributionError {
    #[error("distribution validation failed ({exit_code}): {message}")]
    Validation {
        message: String,
        exit_code: ExitCode,
    },
}

impl DistributionError {
    pub const fn exit_code(&self) -> ExitCode {
        match self {
            Self::Validation { exit_code, .. } => *exit_code,
        }
    }
}

/// Minimal headless Android distribution specification (`F-60`).
/// Strips launcher/home/wallpaper/bootanim/telephony/bloat while retaining core Android
/// runtime services and required system/auth/permission dialogs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinimalDistributionSpec {
    pub retained_core_services: Vec<String>,
    pub preserved_ui_activities: Vec<String>,
    pub stripped_components: Vec<String>,
}

impl MinimalDistributionSpec {
    pub const REQUIRED_CORE: [&'static str; 19] = [
        "init",
        "bionic",
        "art",
        "zygote",
        "system_server",
        "binder",
        "ams",
        "pms",
        "wms",
        "surfaceflinger",
        "keystore",
        "permission_controller",
        "webview",
        "networking",
        "audio",
        "input",
        "storage",
        "native_bridge",
        "rootsvc",
    ];

    pub const REQUIRED_DIALOGS: [&'static str; 3] = [
        "system_dialogs",
        "permission_prompts",
        "auth_activities",
    ];

    pub const DEFAULT_STRIPPED: [&'static str; 7] = [
        "android_launcher",
        "home_screen",
        "wallpaper",
        "bootanim",
        "unused_telephony",
        "unnecessary_systemui",
        "stock_bloat_apps",
    ];

    pub fn validate(&self) -> Result<(), DistributionError> {
        let retained: BTreeSet<&str> = self
            .retained_core_services
            .iter()
            .map(String::as_str)
            .collect();
        let dialogs: BTreeSet<&str> = self
            .preserved_ui_activities
            .iter()
            .map(String::as_str)
            .collect();
        let stripped: BTreeSet<&str> = self
            .stripped_components
            .iter()
            .map(String::as_str)
            .collect();

        for req in Self::REQUIRED_CORE {
            if !retained.contains(req) {
                return Err(DistributionError::Validation {
                    message: format!("missing required core component '{req}'"),
                    exit_code: ExitCode::ValidationError,
                });
            }
        }

        for dlg in Self::REQUIRED_DIALOGS {
            if !dialogs.contains(dlg) {
                return Err(DistributionError::Validation {
                    message: format!("missing preserved UI/auth component '{dlg}'"),
                    exit_code: ExitCode::ValidationError,
                });
            }
        }

        for s in &stripped {
            if retained.contains(s) || dialogs.contains(s) {
                return Err(DistributionError::Validation {
                    message: format!(
                        "stripped component '{s}' must not appear in retained components"
                    ),
                    exit_code: ExitCode::ValidationError,
                });
            }
        }

        Ok(())
    }
}

impl Default for MinimalDistributionSpec {
    fn default() -> Self {
        Self {
            retained_core_services: Self::REQUIRED_CORE.iter().map(|s| s.to_string()).collect(),
            preserved_ui_activities: Self::REQUIRED_DIALOGS.iter().map(|s| s.to_string()).collect(),
            stripped_components: Self::DEFAULT_STRIPPED.iter().map(|s| s.to_string()).collect(),
        }
    }
}
