use runtime_core::distribution::{DistributionError, MinimalDistributionSpec};
use runtime_core::lifecycle::CoreService;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Core Android framework compatibility subsystems (`F-05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FrameworkSubsystem {
    Art,
    Dex,
    Jni,
    Bionic,
    Binder,
    Ams,
    Pms,
    Wms,
    SurfaceFlinger,
    WebView,
    NativeBridge,
}

impl FrameworkSubsystem {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Art => "art",
            Self::Dex => "dex",
            Self::Jni => "jni",
            Self::Bionic => "bionic",
            Self::Binder => "binder",
            Self::Ams => "ams",
            Self::Pms => "pms",
            Self::Wms => "wms",
            Self::SurfaceFlinger => "surfaceflinger",
            Self::WebView => "webview",
            Self::NativeBridge => "native_bridge",
        }
    }

    pub const fn to_core_service(self) -> CoreService {
        match self {
            Self::Art | Self::Dex | Self::Jni | Self::Bionic => CoreService::Zygote,
            Self::Binder => CoreService::Binder,
            Self::Ams => CoreService::Ams,
            Self::Pms => CoreService::Pms,
            Self::Wms => CoreService::Wms,
            Self::SurfaceFlinger => CoreService::SurfaceFlinger,
            Self::WebView => CoreService::WebView,
            Self::NativeBridge => CoreService::NativeBridge,
        }
    }
}

/// Tracks readiness of Android framework compatibility layers aligned with `MinimalDistributionSpec`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameworkCompatRegistry {
    distribution: MinimalDistributionSpec,
    subsystem_ready: BTreeMap<FrameworkSubsystem, bool>,
}

impl Default for FrameworkCompatRegistry {
    fn default() -> Self {
        Self::new(MinimalDistributionSpec::default())
    }
}

impl FrameworkCompatRegistry {
    pub fn new(distribution: MinimalDistributionSpec) -> Self {
        let mut subsystem_ready = BTreeMap::new();
        for s in [
            FrameworkSubsystem::Art,
            FrameworkSubsystem::Dex,
            FrameworkSubsystem::Jni,
            FrameworkSubsystem::Bionic,
            FrameworkSubsystem::Binder,
            FrameworkSubsystem::Ams,
            FrameworkSubsystem::Pms,
            FrameworkSubsystem::Wms,
            FrameworkSubsystem::SurfaceFlinger,
            FrameworkSubsystem::WebView,
            FrameworkSubsystem::NativeBridge,
        ] {
            subsystem_ready.insert(s, false);
        }
        Self {
            distribution,
            subsystem_ready,
        }
    }

    pub fn validate_distribution(&self) -> Result<(), DistributionError> {
        self.distribution.validate()
    }

    pub fn set_ready(&mut self, subsystem: FrameworkSubsystem, ready: bool) {
        self.subsystem_ready.insert(subsystem, ready);
    }

    pub fn is_ready(&self, subsystem: FrameworkSubsystem) -> bool {
        self.subsystem_ready.get(&subsystem).copied().unwrap_or(false)
    }

    pub fn all_ready(&self) -> bool {
        self.subsystem_ready.values().all(|&v| v)
    }
}
