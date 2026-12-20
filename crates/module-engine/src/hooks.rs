use crate::customize::{run_sandboxed_module_script, CustomizeConfig, ScriptOutput};
use crate::error::ModuleError;
use crate::registry::ModuleRegistry;
use application_storage::layout::StorageLayout;
use runtime_core::policy::{AntiCheatPolicyGate, PolicyAction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// A single parsed `key=value` entry from `system.prop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropEntry {
    pub key: String,
    pub value: String,
}

/// Boot-stage hook phases for module execution (F-33).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BootHookStage {
    PostFsData,
    SystemPropMerge,
    Service,
}

/// Guards boot-stage hooks so they execute once per shared-runtime instance boot,
/// preventing duplicate execution on subsequent app launches (`F-63`).
#[derive(Debug, Clone, Default)]
pub struct BootHookGuard {
    post_fs_data_executed: bool,
    system_prop_merged: bool,
    service_executed: bool,
}

impl BootHookGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_post_fs_data_done(&self) -> bool {
        self.post_fs_data_executed
    }

    pub fn is_system_prop_done(&self) -> bool {
        self.system_prop_merged
    }

    pub fn is_service_done(&self) -> bool {
        self.service_executed
    }

    pub fn all_boot_hooks_done(&self) -> bool {
        self.post_fs_data_executed && self.system_prop_merged && self.service_executed
    }

    pub fn reset_for_reboot(&mut self) {
        self.post_fs_data_executed = false;
        self.system_prop_merged = false;
        self.service_executed = false;
    }
}

/// Checks whether a `system.prop` key violates `AntiCheatPolicyGate` (F-44).
fn check_prop_policy(key: &str) -> Result<(), ModuleError> {
    let lower = key.to_ascii_lowercase();
    const SPOOF_KEYS: &[&str] = &[
        "ro.boot.verifiedbootstate",
        "ro.boot.flash.locked",
        "ro.boot.vbmeta.device_state",
        "ro.boot.warranty_bit",
        "ro.warranty_bit",
        "ro.vendor.boot.warranty_bit",
        "ro.is_ever_orange",
    ];
    let is_spoof = SPOOF_KEYS.contains(&lower.as_str())
        || lower.starts_with("persist.sys.phh.")
        || lower.starts_with("anr.integrity.spoof")
        || lower.contains("playintegrity.spoof")
        || lower.contains("safetynet.spoof");

    if is_spoof {
        AntiCheatPolicyGate::evaluate(PolicyAction::IntegritySpoof)?;
    } else {
        AntiCheatPolicyGate::evaluate(PolicyAction::AuthorizedRootOp)?;
    }
    Ok(())
}

/// Parses a `system.prop` file and enforces `AntiCheatPolicyGate` on every property key.
pub fn parse_system_prop(content: &str) -> Result<Vec<PropEntry>, ModuleError> {
    let mut entries = Vec::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(ModuleError::Validation(format!(
                "malformed system.prop line {}: missing '='",
                idx + 1
            )));
        };
        let key = k.trim();
        let value = v.trim();
        if key.is_empty() {
            return Err(ModuleError::Validation(format!(
                "malformed system.prop line {}: empty property key",
                idx + 1
            )));
        }
        check_prop_policy(key)?;
        entries.push(PropEntry {
            key: key.to_string(),
            value: value.to_string(),
        });
    }
    Ok(entries)
}

/// Merges `system.prop` files from enabled modules in topological order.
/// Returns `Ok(None)` if already executed for the current shared-runtime boot (`F-63`).
pub fn merge_system_props(
    layout: &StorageLayout,
    profile_id: &str,
    ordered_module_ids: &[String],
    guard: &mut BootHookGuard,
    safe_mode: bool,
) -> Result<Option<BTreeMap<String, String>>, ModuleError> {
    if guard.system_prop_merged {
        return Ok(None);
    }

    let mut merged = BTreeMap::new();
    if !safe_mode {
        for module_id in ordered_module_ids {
            let mod_dir = ModuleRegistry::profile_module_dir(layout, profile_id, module_id)?;
            let prop_path = mod_dir.join("system.prop");
            if prop_path.is_file() {
                let content = fs::read_to_string(&prop_path)?;
                for entry in parse_system_prop(&content)? {
                    merged.insert(entry.key, entry.value);
                }
            }
        }
    }

    guard.system_prop_merged = true;
    Ok(Some(merged))
}

/// Runs `post-fs-data.sh` (pre-zygote) for enabled modules in topological order inside `run_in_userns`.
/// Skips execution if already run for the current shared-runtime boot (`F-63`).
pub fn run_post_fs_data_hooks(
    layout: &StorageLayout,
    profile_id: &str,
    ordered_module_ids: &[String],
    guard: &mut BootHookGuard,
    safe_mode: bool,
    customize_cfg: &CustomizeConfig,
) -> Result<Vec<(String, ScriptOutput)>, ModuleError> {
    if guard.post_fs_data_executed {
        return Ok(Vec::new());
    }

    let outputs = run_stage_scripts(
        layout,
        profile_id,
        ordered_module_ids,
        "post-fs-data.sh",
        safe_mode,
        customize_cfg,
    )?;
    guard.post_fs_data_executed = true;
    Ok(outputs)
}

/// Runs `service.sh` (post-`boot_completed`) for enabled modules in topological order inside `run_in_userns`.
/// Skips execution if already run for the current shared-runtime boot (`F-63`).
pub fn run_service_hooks(
    layout: &StorageLayout,
    profile_id: &str,
    ordered_module_ids: &[String],
    guard: &mut BootHookGuard,
    safe_mode: bool,
    customize_cfg: &CustomizeConfig,
) -> Result<Vec<(String, ScriptOutput)>, ModuleError> {
    if guard.service_executed {
        return Ok(Vec::new());
    }

    let outputs = run_stage_scripts(
        layout,
        profile_id,
        ordered_module_ids,
        "service.sh",
        safe_mode,
        customize_cfg,
    )?;
    guard.service_executed = true;
    Ok(outputs)
}

fn run_stage_scripts(
    layout: &StorageLayout,
    profile_id: &str,
    ordered_module_ids: &[String],
    script_name: &str,
    safe_mode: bool,
    customize_cfg: &CustomizeConfig,
) -> Result<Vec<(String, ScriptOutput)>, ModuleError> {
    let mut results = Vec::new();
    if safe_mode {
        return Ok(results);
    }

    let stage_tmp_parent = layout.modules_dir().join(".hook-tmp");
    fs::create_dir_all(&stage_tmp_parent)?;

    for module_id in ordered_module_ids {
        let mod_dir = ModuleRegistry::profile_module_dir(layout, profile_id, module_id)?;
        let script_path = mod_dir.join(script_name);
        if is_regular_file(&script_path) {
            let tmp_dir = TempDir::new_in(&stage_tmp_parent)?;
            let out = run_sandboxed_module_script(
                &script_path,
                &mod_dir,
                tmp_dir.path(),
                customize_cfg,
            )?;
            results.push((module_id.clone(), out));
        }
    }

    Ok(results)
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.is_file() && !m.file_type().is_symlink())
        .unwrap_or(false)
}
