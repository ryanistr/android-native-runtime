use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Controlled SELinux domain for in-container `anr-su` operations.
pub const RUNTIME_SU_SELINUX_CONTEXT: &str = "u:r:runtime_su:s0";

/// Runtime policy scope.
///
/// Game compatibility features — including Play Integrity fixes, attestation
/// compatibility layers, anti-cheat/DRM compatibility, and Magisk/Zygisk modules
/// such as AlwaysStrong and ReZygisk — are permitted inside the isolated rooted
/// guest profile. Host isolation, clean-room licensing, credential hygiene, and
/// original APK signature verification remain required.
pub const INTEGRITY_COMPAT_MODULES_SUPPORTED: bool = true;

/// AppArmor confinement profile specification for the host container boundary (F-20).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
