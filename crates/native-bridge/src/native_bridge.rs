use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Error returned when parsing an unrecognized Android ABI identifier.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("unsupported or unknown Android ABI: '{0}'")]
pub struct GuestAbiParseError(pub String);

/// Android guest ABI identifiers reported in APKs and `build.prop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum GuestAbi {
    X86_64,
    X86,
    Arm64V8a,
    ArmeabiV7a,
}

impl GuestAbi {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::X86 => "x86",
            Self::Arm64V8a => "arm64-v8a",
            Self::ArmeabiV7a => "armeabi-v7a",
        }
    }

    pub const fn is_arm(self) -> bool {
        matches!(self, Self::Arm64V8a | Self::ArmeabiV7a)
    }

    pub const fn is_x86(self) -> bool {
        matches!(self, Self::X86_64 | Self::X86)
    }
}

impl fmt::Display for GuestAbi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for GuestAbi {
    type Err = GuestAbiParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "x86_64" => Ok(Self::X86_64),
            "x86" => Ok(Self::X86),
            "arm64-v8a" => Ok(Self::Arm64V8a),
            "armeabi-v7a" => Ok(Self::ArmeabiV7a),
            other => Err(GuestAbiParseError(other.to_string())),
        }
    }
}

/// Honest native-bridge capability status parsed from Android `build.prop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeBridgeStatus {
    /// `ro.dalvik.vm.native.bridge` is absent, empty, or `"0"`.
    Absent,
    /// `ro.dalvik.vm.native.bridge` names a bridge library and declares supported ABIs.
    Configured {
        bridge_lib: String,
        supported_abis: Vec<GuestAbi>,
    },
}

impl NativeBridgeStatus {
    /// Parse native-bridge status from Android `build.prop` text.
    ///
    /// Inspects `ro.dalvik.vm.native.bridge`, `ro.system.product.cpu.abilist`, and
    /// `ro.product.cpu.abilist`. Never fabricates ARM64 support when the bridge property
    /// is missing, empty, or `"0"`, or when an ABI is not listed in the image abilist.
    pub fn from_build_prop(content: &str) -> Self {
        let props = parse_build_props(content);
        let bridge_lib = props
            .get("ro.dalvik.vm.native.bridge")
            .map(|v| v.trim())
            .unwrap_or("");

        if bridge_lib.is_empty() || bridge_lib == "0" {
            return Self::Absent;
        }

        let abilist_raw = props
            .get("ro.system.product.cpu.abilist")
            .filter(|v| !v.trim().is_empty())
            .or_else(|| props.get("ro.product.cpu.abilist"))
            .map(|v| v.as_str())
            .unwrap_or("");

        let mut supported_abis = Vec::new();
        for token in abilist_raw.split(',') {
            if let Ok(abi) = GuestAbi::from_str(token) {
                if !supported_abis.contains(&abi) {
                    supported_abis.push(abi);
                }
            }
        }

        Self::Configured {
            bridge_lib: bridge_lib.to_string(),
            supported_abis,
        }
    }

    /// Returns whether the runtime can honestly execute the given guest ABI.
    ///
    /// Always returns `false` for ARM ABIs (`arm64-v8a`, `armeabi-v7a`) when no native
    /// bridge is configured or when the ABI is absent from `supported_abis`.
    pub fn can_execute_abi(&self, abi: GuestAbi) -> bool {
        match self {
            Self::Absent => abi.is_x86(),
            Self::Configured {
                bridge_lib,
                supported_abis,
            } => {
                let lib = bridge_lib.trim();
                if lib.is_empty() || lib == "0" {
                    return abi.is_x86();
                }
                if supported_abis.is_empty() {
                    return abi.is_x86();
                }
                supported_abis.contains(&abi)
            }
        }
    }

    pub fn bridge_lib(&self) -> Option<&str> {
        match self {
            Self::Absent => None,
            Self::Configured { bridge_lib, .. } => Some(bridge_lib.as_str()),
        }
    }
}

/// Result of checking an APK's required ABIs against the runtime's `NativeBridgeStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiDiagnostic {
    pub runnable: bool,
    pub required_abis: Vec<GuestAbi>,
    pub executable_abis: Vec<GuestAbi>,
    pub missing_abis: Vec<GuestAbi>,
    pub selected_abi: Option<GuestAbi>,
    pub bridge_required: bool,
    pub reason: String,
}

/// Evaluate whether an APK requiring `required` ABIs can execute under `status`.
pub fn diagnose_apk_abis(required: &[GuestAbi], status: &NativeBridgeStatus) -> AbiDiagnostic {
    let mut required_abis = Vec::new();
    for &abi in required {
        if !required_abis.contains(&abi) {
            required_abis.push(abi);
        }
    }

    if required_abis.is_empty() {
        return AbiDiagnostic {
            runnable: false,
            required_abis,
            executable_abis: Vec::new(),
            missing_abis: Vec::new(),
            selected_abi: None,
            bridge_required: false,
            reason: "APK declares no supported guest ABIs".to_string(),
        };
    }

    let mut executable_abis = Vec::new();
    let mut missing_abis = Vec::new();

    for &abi in &required_abis {
        if status.can_execute_abi(abi) {
            executable_abis.push(abi);
        } else {
            missing_abis.push(abi);
        }
    }

    let selected_abi = [
        GuestAbi::X86_64,
        GuestAbi::X86,
        GuestAbi::Arm64V8a,
        GuestAbi::ArmeabiV7a,
    ]
    .into_iter()
    .find(|candidate| executable_abis.contains(candidate));

    if let Some(selected) = selected_abi {
        let reason = if selected.is_arm() {
            let bridge = status.bridge_lib().unwrap_or("unknown");
            format!(
                "APK can execute using {selected} via configured native bridge ({bridge})"
            )
        } else {
            format!("APK can execute natively using {selected}")
        };
        return AbiDiagnostic {
            runnable: true,
            required_abis,
            executable_abis,
            missing_abis,
            selected_abi: Some(selected),
            bridge_required: false,
            reason,
        };
    }

    let missing_list = missing_abis
        .iter()
        .map(|a| a.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let bridge_required = missing_abis.iter().any(|a| a.is_arm());

    let reason = if bridge_required {
        match status {
            NativeBridgeStatus::Absent => format!(
                "Missing ARM native bridge for required ABI(s) [{missing_list}]: \
                 ro.dalvik.vm.native.bridge is absent or 0; \
                 install/configure a translator (e.g. libndk_translation.so or libhoudini.so) \
                 to run ARM-only APKs such as Honkai: Star Rail"
            ),
            NativeBridgeStatus::Configured { bridge_lib, .. } => format!(
                "Configured native bridge ({bridge_lib}) does not advertise required ABI(s) \
                 [{missing_list}] in cpu.abilist"
            ),
        }
    } else {
        format!("Runtime does not support required ABI(s) [{missing_list}]")
    };

    AbiDiagnostic {
        runnable: false,
        required_abis,
        executable_abis,
        missing_abis,
        selected_abi: None,
        bridge_required,
        reason,
    }
}

fn parse_build_props(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            map.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINEAGEOS_20_X86_64_BUILD_PROP: &str = r#"
# LineageOS 20.0 x86_64 stock image properties
ro.product.cpu.abilist=x86_64,x86
ro.system.product.cpu.abilist=x86_64,x86
ro.dalvik.vm.native.bridge=0
"#;

    const LIBNDK_TRANSLATION_BUILD_PROP: &str = r#"
ro.system.product.cpu.abilist=x86_64,x86,arm64-v8a,armeabi-v7a
ro.product.cpu.abilist=x86_64,x86
ro.dalvik.vm.native.bridge=libndk_translation.so
"#;

    const LIBHOUDINI_BUILD_PROP: &str = r#"
ro.product.cpu.abilist=x86_64,arm64-v8a
ro.dalvik.vm.native.bridge=libhoudini.so
"#;

    #[test]
    fn guest_abi_parse_and_display_roundtrip() {
        let cases = [
            (GuestAbi::X86_64, "x86_64"),
            (GuestAbi::X86, "x86"),
            (GuestAbi::Arm64V8a, "arm64-v8a"),
            (GuestAbi::ArmeabiV7a, "armeabi-v7a"),
        ];
        for (abi, text) in cases {
            assert_eq!(abi.to_string(), text);
            assert_eq!(GuestAbi::from_str(text).unwrap(), abi);
        }
        assert!(GuestAbi::from_str("mips64").is_err());
        assert!(GuestAbi::from_str("  arm64-v8a ").unwrap().is_arm());
        assert!(GuestAbi::X86_64.is_x86());
    }

    #[test]
    fn lineageos_20_x86_64_reports_absent_bridge_and_rejects_arm64() {
        let status = NativeBridgeStatus::from_build_prop(LINEAGEOS_20_X86_64_BUILD_PROP);
        assert_eq!(status, NativeBridgeStatus::Absent);
        assert!(status.can_execute_abi(GuestAbi::X86_64));
        assert!(status.can_execute_abi(GuestAbi::X86));
        assert!(!status.can_execute_abi(GuestAbi::Arm64V8a));
        assert!(!status.can_execute_abi(GuestAbi::ArmeabiV7a));

        let empty_prop = NativeBridgeStatus::from_build_prop("ro.dalvik.vm.native.bridge=\n");
        assert_eq!(empty_prop, NativeBridgeStatus::Absent);
        assert!(!empty_prop.can_execute_abi(GuestAbi::Arm64V8a));
    }

    #[test]
    fn configured_libndk_translation_and_libhoudini_parse_accurately() {
        let ndk = NativeBridgeStatus::from_build_prop(LIBNDK_TRANSLATION_BUILD_PROP);
        assert_eq!(
            ndk,
            NativeBridgeStatus::Configured {
                bridge_lib: "libndk_translation.so".to_string(),
                supported_abis: vec![
                    GuestAbi::X86_64,
                    GuestAbi::X86,
                    GuestAbi::Arm64V8a,
                    GuestAbi::ArmeabiV7a,
                ],
            }
        );
        assert!(ndk.can_execute_abi(GuestAbi::Arm64V8a));
        assert!(ndk.can_execute_abi(GuestAbi::ArmeabiV7a));
        assert!(ndk.can_execute_abi(GuestAbi::X86_64));

        let houdini = NativeBridgeStatus::from_build_prop(LIBHOUDINI_BUILD_PROP);
        assert_eq!(
            houdini,
            NativeBridgeStatus::Configured {
                bridge_lib: "libhoudini.so".to_string(),
                supported_abis: vec![GuestAbi::X86_64, GuestAbi::Arm64V8a],
            }
        );
        assert!(houdini.can_execute_abi(GuestAbi::Arm64V8a));
        assert!(!houdini.can_execute_abi(GuestAbi::ArmeabiV7a));
    }

    #[test]
    fn bridge_lib_without_arm_abilist_does_not_fake_arm64_support() {
        let prop = r#"
ro.dalvik.vm.native.bridge=libndk_translation.so
ro.system.product.cpu.abilist=x86_64,x86
"#;
        let status = NativeBridgeStatus::from_build_prop(prop);
        assert!(!status.can_execute_abi(GuestAbi::Arm64V8a));
        let diag = diagnose_apk_abis(&[GuestAbi::Arm64V8a], &status);
        assert!(!diag.runnable);
        assert!(diag.bridge_required);
        assert!(diag.reason.contains("libndk_translation.so"));
        assert!(diag.reason.contains("arm64-v8a"));
    }

    #[test]
    fn diagnose_arm64_only_apk_like_hsr() {
        let absent = NativeBridgeStatus::from_build_prop(LINEAGEOS_20_X86_64_BUILD_PROP);
        let hsr_diag = diagnose_apk_abis(&[GuestAbi::Arm64V8a], &absent);
        assert!(!hsr_diag.runnable);
        assert!(hsr_diag.bridge_required);
        assert_eq!(hsr_diag.selected_abi, None);
        assert_eq!(hsr_diag.missing_abis, vec![GuestAbi::Arm64V8a]);
        assert!(hsr_diag.reason.contains("arm64-v8a"));
        assert!(hsr_diag.reason.contains("ro.dalvik.vm.native.bridge"));

        let ndk = NativeBridgeStatus::from_build_prop(LIBNDK_TRANSLATION_BUILD_PROP);
        let hsr_with_bridge = diagnose_apk_abis(&[GuestAbi::Arm64V8a], &ndk);
        assert!(hsr_with_bridge.runnable);
        assert!(!hsr_with_bridge.bridge_required);
        assert_eq!(hsr_with_bridge.selected_abi, Some(GuestAbi::Arm64V8a));
        assert!(hsr_with_bridge.reason.contains("libndk_translation.so"));

        let universal = diagnose_apk_abis(&[GuestAbi::Arm64V8a, GuestAbi::X86_64], &absent);
        assert!(universal.runnable);
        assert_eq!(universal.selected_abi, Some(GuestAbi::X86_64));
        assert_eq!(universal.missing_abis, vec![GuestAbi::Arm64V8a]);
    }
}
