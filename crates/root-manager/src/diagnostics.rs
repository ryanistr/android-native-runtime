use crate::error::RootManagerError;
use runtime_core::proto::DiagReportResponse;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Status of an externally provisioned GMS component (F-41, F-61).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GmsComponentStatus {
    pub component: String,
    pub package_or_module: String,
    pub present: bool,
    pub shared_across_apps: bool,
    pub path: Option<String>,
    pub notes: String,
}

/// External GMS provisioning report (F-41, F-61).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GmsProvisioningReport {
    pub components: Vec<GmsComponentStatus>,
    pub play_services_present: bool,
    pub play_store_present: bool,
    pub gsf_present: bool,
    pub account_manager_present: bool,
    pub droidguard_present: bool,
    pub webview_present: bool,
    pub shared_across_apps: bool,
    pub zero_proprietary_binaries_in_repo: bool,
    pub auth_state: String,
}

/// Granular Play Integrity & hardware attestation verdict (F-42, F-64).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrityVerdict {
    pub meets_basic_integrity: bool,
    pub meets_device_integrity: bool,
    pub meets_strong_integrity: bool,
    pub tee_available: bool,
    pub strongbox_available: bool,
    pub device_certified: bool,
    pub notes: Vec<String>,
}

/// Category of compatibility / detection indicator (F-43, F-64).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionCategory {
    RootIndicator,
    EmulatorIndicator,
    HardwareAttestation,
    AntiCheatBlocker,
    GmsDependency,
}

/// Individual detection or compatibility indicator (F-43).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionIndicator {
    pub category: DetectionCategory,
    pub indicator: String,
    pub detected: bool,
    pub severity: String,
    pub detail: String,
}

/// Full compatibility, GMS, Play Integrity, and anti-cheat diagnostics report (F-41..F-44, F-61, F-64).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsReport {
    pub profile_id: String,
    pub root_enabled: bool,
    pub gms: GmsProvisioningReport,
    pub integrity: IntegrityVerdict,
    pub indicators: Vec<DetectionIndicator>,
    pub compatibility_blockers: Vec<String>,
    pub integrity_fixes_allowed: bool,
    pub notes: Vec<String>,
}

impl DiagnosticsReport {
    pub fn to_rpc_response(&self) -> DiagReportResponse {
        DiagReportResponse {
            play_services_present: self.gms.play_services_present,
            tee_available: self.integrity.tee_available,
            basic_integrity_possible: self.integrity.meets_basic_integrity,
            device_integrity_possible: self.integrity.meets_device_integrity,
            strong_integrity_possible: self.integrity.meets_strong_integrity,
            root_enabled: self.root_enabled,
            notes: self.notes.clone(),
        }
    }
}

/// Diagnostics engine probing GMS, TEE, Play Integrity, root/emulator indicators,
/// and guest compatibility module status.
pub struct DiagnosticsEngine;

impl DiagnosticsEngine {
    /// Probes external GMS provisioning directory (if configured) without committing or fabricating proprietary binaries.
    pub fn probe_gms(external_gms_dir: Option<&Path>) -> GmsProvisioningReport {
        let specs = [
            ("Play Services", "com.google.android.gms"),
            ("Play Store", "com.android.vending"),
            ("GSF", "com.google.android.gsf"),
            ("AccountManager", "AccountManager"),
            ("DroidGuard", "DroidGuard"),
            ("WebView", "com.google.android.webview"),
        ];

        let mut components = Vec::with_capacity(specs.len());
        for (label, id) in specs {
            let (present, path_str, notes) = match external_gms_dir {
                Some(base) if base.exists() => {
                    let candidate_dir = base.join(id);
                    let candidate_apk = base.join(format!("{id}.apk"));
                    if candidate_dir.exists() {
                        (
                            true,
                            Some(candidate_dir.display().to_string()),
                            "Externally provisioned component detected (shared across apps in runtime instance)".to_string(),
                        )
                    } else if candidate_apk.exists() {
                        (
                            true,
                            Some(candidate_apk.display().to_string()),
                            "Externally provisioned APK detected (shared across apps in runtime instance)".to_string(),
                        )
                    } else {
                        (
                            false,
                            None,
                            format!("{label} not provisioned in {}", base.display()),
                        )
                    }
                }
                _ => (
                    false,
                    None,
                    format!("{label} not provisioned externally (zero proprietary binaries bundled)"),
                ),
            };

            components.push(GmsComponentStatus {
                component: label.to_string(),
                package_or_module: id.to_string(),
                present,
                shared_across_apps: true,
                path: path_str,
                notes,
            });
        }

        let play_services_present = components[0].present;
        let play_store_present = components[1].present;
        let gsf_present = components[2].present;
        let account_manager_present = components[3].present;
        let droidguard_present = components[4].present;
        let webview_present = components[5].present;

        let auth_state = if play_services_present && gsf_present && account_manager_present {
            "provisioned_ready".to_string()
        } else if play_services_present {
            "partial_gms_auth_unavailable".to_string()
        } else {
            "unprovisioned".to_string()
        };

        GmsProvisioningReport {
            components,
            play_services_present,
            play_store_present,
            gsf_present,
            account_manager_present,
            droidguard_present,
            webview_present,
            shared_across_apps: true,
            zero_proprietary_binaries_in_repo: true,
            auth_state,
        }
    }

    /// Probes host Linux TEE / StrongBox device availability.
    pub fn probe_tee_and_strongbox() -> (bool, bool) {
        let tee_available = Path::new("/dev/tee0").exists()
            || Path::new("/dev/teepriv0").exists()
            || Path::new("/sys/class/tee").exists();
        // StrongBox hardware secure element is not available on standard x86_64 Linux hosts.
        let strongbox_available = false;
        (tee_available, strongbox_available)
    }

    /// Generates a complete compatibility & integrity diagnostics report for `profile_id`.
    pub fn generate_report(
        profile_id: &str,
        root_enabled: bool,
        external_gms_dir: Option<&Path>,
    ) -> Result<DiagnosticsReport, RootManagerError> {
        let gms = Self::probe_gms(external_gms_dir);
        let (tee_available, strongbox_available) = Self::probe_tee_and_strongbox();

        let binder_present = Path::new("/dev/binder").exists() || Path::new("/dev/binderfs").exists();

        // Baseline Play Integrity assessment without integrity-fix modules:
        // - MEETS_BASIC_INTEGRITY: requires unrooted profile + Play Services + DroidGuard
        // - MEETS_DEVICE_INTEGRITY: requires certified device + unrooted + hardware/verified boot
        // - MEETS_STRONG_INTEGRITY: requires hardware-backed TEE/StrongBox key attestation
        // Rooted profiles can satisfy these checks with guest Magisk/Zygisk integrity modules.
        let meets_basic_integrity =
            !root_enabled && gms.play_services_present && gms.droidguard_present;
        let meets_device_integrity = false;
        let meets_strong_integrity = false;
        let device_certified = false;

        let mut integrity_notes = Vec::new();
        if root_enabled {
            integrity_notes.push(
                "Root is enabled on this profile; MEETS_BASIC/DEVICE/STRONG_INTEGRITY will fail honesty checks.".to_string(),
            );
        }
        if !tee_available {
            integrity_notes.push(
                "Hardware TEE (/dev/tee0) is unavailable on host; hardware-backed key attestation & MEETS_STRONG_INTEGRITY unsupported.".to_string(),
            );
        }
        if !strongbox_available {
            integrity_notes.push(
                "StrongBox Keymaster is unavailable on x86_64 Linux host.".to_string(),
            );
        }
        if !gms.play_services_present {
            integrity_notes.push(
                "External GMS (Play Services) is not provisioned; Play Integrity APIs unavailable.".to_string(),
            );
        }

        let integrity = IntegrityVerdict {
            meets_basic_integrity,
            meets_device_integrity,
            meets_strong_integrity,
            tee_available,
            strongbox_available,
            device_certified,
            notes: integrity_notes.clone(),
        };

        let mut indicators = vec![
            DetectionIndicator {
                category: DetectionCategory::RootIndicator,
                indicator: "profile_root_enabled".to_string(),
                detected: root_enabled,
                severity: if root_enabled { "high" } else { "info" }.to_string(),
                detail: if root_enabled {
                    "Profile has controlled anr-su root enabled".to_string()
                } else {
                    "Profile is unrooted".to_string()
                },
            },
            DetectionIndicator {
                category: DetectionCategory::EmulatorIndicator,
                indicator: "x86_64_linux_container_env".to_string(),
                detected: true,
                severity: "medium".to_string(),
                detail: format!(
                    "Running on Linux {} container environment (binder_present={})",
                    std::env::consts::ARCH,
                    binder_present
                ),
            },
            DetectionIndicator {
                category: DetectionCategory::HardwareAttestation,
                indicator: "tee_strongbox_unavailable".to_string(),
                detected: !tee_available,
                severity: "high".to_string(),
                detail: "Host lacks /dev/tee0 and StrongBox hardware keystore".to_string(),
            },
            DetectionIndicator {
                category: DetectionCategory::GmsDependency,
                indicator: "gms_provisioning".to_string(),
                detected: !gms.play_services_present,
                severity: if gms.play_services_present { "info" } else { "medium" }.to_string(),
                detail: format!("GMS auth_state={}", gms.auth_state),
            },
        ];

        let mut compatibility_blockers = Vec::new();
        if !root_enabled {
            compatibility_blockers.push(
                "Rooted profile required to run Magisk/Zygisk Play Integrity fix modules (e.g., AlwaysStrong, ReZygisk)."
                    .to_string(),
            );
        }
        if root_enabled && !tee_available {
            compatibility_blockers.push(
                "Host lacks a hardware TEE; strong-integrity support requires a guest TEE-emulation module such as AlwaysStrong."
                    .to_string(),
            );
        }

        indicators.push(DetectionIndicator {
            category: DetectionCategory::AntiCheatBlocker,
            indicator: "guest_integrity_compat_supported".to_string(),
            detected: false,
            severity: "info".to_string(),
            detail: "Play Integrity fixes and anti-cheat/DRM compatibility modules are supported in the isolated rooted guest profile."
                .to_string(),
        });

        let mut notes = vec![
            format!("profile={profile_id}"),
            format!("gms_auth_state={}", gms.auth_state),
            "Integrity compatibility policy: Play Integrity fixes and anti-cheat/DRM compatibility modules are permitted in the isolated rooted guest; host isolation and clean-room rules remain in force."
                .to_string(),
        ];
        notes.extend(integrity_notes);

        Ok(DiagnosticsReport {
            profile_id: profile_id.to_string(),
            root_enabled,
            gms,
            integrity,
            indicators,
            compatibility_blockers,
            integrity_fixes_allowed: true,
            notes,
        })
    }
}
