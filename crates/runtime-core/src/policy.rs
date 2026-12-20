use crate::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

/// Controlled SELinux domain for in-container `anr-su` operations.
pub const RUNTIME_SU_SELINUX_CONTEXT: &str = "u:r:runtime_su:s0";

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("policy violation ({exit_code}): action {action:?} is strictly prohibited")]
    Rejected {
        action: PolicyAction,
        exit_code: ExitCode,
    },
}

impl PolicyError {
    pub const fn exit_code(&self) -> ExitCode {
        match self {
            Self::Rejected { exit_code, .. } => *exit_code,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyAction {
    IntegritySpoof,
    AttestationFabrication,
    AntiCheatBypass,
    DrmBypass,
    SignatureModification,
    AuthorizedDiagnostic,
    AuthorizedRootOp,
}

/// Policy gate enforcing F-44: zero Play Integrity spoofing, zero anti-cheat/DRM bypass,
/// and strict preservation of original APK signatures.
pub struct AntiCheatPolicyGate;

impl AntiCheatPolicyGate {
    pub fn evaluate(action: PolicyAction) -> Result<(), PolicyError> {
        match action {
            PolicyAction::AuthorizedDiagnostic | PolicyAction::AuthorizedRootOp => Ok(()),
            PolicyAction::IntegritySpoof
            | PolicyAction::AttestationFabrication
            | PolicyAction::AntiCheatBypass
            | PolicyAction::DrmBypass
            | PolicyAction::SignatureModification => Err(PolicyError::Rejected {
                action,
                exit_code: ExitCode::PolicyViolation,
            }),
        }
    }
}

/// AppArmor confinement profile specification for the host container boundary (F-20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppArmorProfileSpec {
    pub profile_name: String,
    pub container_root: PathBuf,
    pub allow_wayland: bool,
    pub allow_dri: bool,
}

impl AppArmorProfileSpec {
    pub fn new(profile_name: impl Into<String>, container_root: PathBuf) -> Self {
        Self {
            profile_name: profile_name.into(),
            container_root,
            allow_wayland: true,
            allow_dri: true,
        }
    }

    pub fn render_profile(&self) -> String {
        let root = self.container_root.display();
        let mut out = format!(
            "#include <tunables/global>\n\n\
             profile {name} flags=(attach_disconnected,mediate_deleted) {{\n\
             \x20 #include <abstractions/base>\n\n\
             \x20 # Container rootfs and OverlayFS mount points\n\
             \x20 {root}/** rwk,\n\
             \x20 /dev/anr/rootsvc.sock rw,\n\n\
             \x20 # Deny host kernel module loading and raw kernel memory\n\
             \x20 deny capability sys_module,\n\
             \x20 deny capability sys_rawio,\n\
             \x20 deny capability sys_boot,\n\
             \x20 deny /sys/kernel/** w,\n\
             \x20 deny /proc/kcore r,\n",
            name = self.profile_name,
            root = root
        );

        if self.allow_wayland {
            out.push_str("  /run/user/*/wayland-* rw,\n");
        }
        if self.allow_dri {
            out.push_str("  /dev/dri/renderD* rw,\n");
        }

        out.push_str("}\n");
        out
    }
}
