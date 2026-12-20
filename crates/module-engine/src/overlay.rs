use crate::error::ModuleError;
use crate::registry::ModuleRegistry;
use application_storage::layout::{validate_safe_segment, StorageLayout};
use runtime_core::overlayfs::{OverlayBackend, OverlaySpec};
use std::path::PathBuf;

/// Assembles a per-profile `OverlaySpec` combining enabled module `system/` layers
/// on top of the base `runtime/system` directory (`F-28`, `F-33`, `F-63`).
/// When `safe_mode == true`, all module overlays are omitted.
pub fn assemble_profile_overlay(
    layout: &StorageLayout,
    profile_id: &str,
    enabled_module_ids: &[String],
    safe_mode: bool,
    backend: OverlayBackend,
) -> Result<OverlaySpec, ModuleError> {
    validate_safe_segment(profile_id, "profile_id")?;

    let mut lowerdirs: Vec<PathBuf> = Vec::new();
    if !safe_mode {
        // In OverlayFS `lowerdir=A:B:base`, earlier entries have higher priority.
        // Push enabled modules in reverse order if `enabled_module_ids` is dependency-ordered
        // (or keep deterministic order with base_system last).
        for module_id in enabled_module_ids.iter().rev() {
            let mod_dir = ModuleRegistry::profile_module_dir(layout, profile_id, module_id)?;
            let sys_dir = mod_dir.join("system");
            if sys_dir.is_dir() {
                lowerdirs.push(sys_dir);
            }
        }
    }
    lowerdirs.push(layout.runtime_system_dir());

    let profile_dir = layout.profile_dir(profile_id)?;
    let spec = OverlaySpec {
        lowerdirs,
        upperdir: profile_dir.join("upperdir"),
        workdir: profile_dir.join("workdir"),
        merged: profile_dir.join("merged"),
        backend,
    };

    spec.validate()?;
    Ok(spec)
}
