use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::CliContext;
use crate::error::CliError;
use root_manager::diagnostics::DiagnosticsEngine;
use root_manager::policy_store::RootPolicyStore;
use runtime_core::distribution::MinimalDistributionSpec;
use runtime_core::policy::RUNTIME_SU_SELINUX_CONTEXT;
use runtime_core::sandbox::{BLOCKED_SYSCALLS_X86_64, DROP_CAPABILITIES};
use serde_json::json;
use std::path::PathBuf;

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let mut profile_override: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--profile" {
            profile_override = Some(require_flag_value(args, &mut i, "--profile")?);
        } else {
            return Err(CliError::Validation(format!(
                "unknown flag '{}' in diag",
                args[i]
            )));
        }
        i += 1;
    }

    let ctx = CliContext::open()?;
    let profile_id = profile_override.unwrap_or_else(|| ctx.active_profile_id().to_string());
    let root_enabled = RootPolicyStore::new(&ctx.db).is_root_enabled(&profile_id)?;

    let ext_gms = std::env::var("ANR_EXTERNAL_GMS_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let report = DiagnosticsEngine::generate_report(&profile_id, root_enabled, ext_gms.as_deref())?;

    let retained_components = MinimalDistributionSpec::REQUIRED_CORE.to_vec();
    let stripped_components = MinimalDistributionSpec::DEFAULT_STRIPPED.to_vec();
    let guest = package_manager::AndroidUser::load(&ctx.db, &ctx.layout, &profile_id)
        .and_then(|user| package_manager::check_guest(&user));
    let payload = json!({
        "profile_id": report.profile_id,
        "root_enabled": report.root_enabled,
        "play_integrity": {
            "MEETS_BASIC_INTEGRITY": null,
            "MEETS_DEVICE_INTEGRITY": null,
            "MEETS_STRONG_INTEGRITY": null,
            "tee_available": report.integrity.tee_available,
            "strongbox_available": report.integrity.strongbox_available,
            "device_certified": null,
            "notes": report.integrity.notes,
        },
        "gms": {
            "source": "external_file_inventory",
            "play_services_present": report.gms.play_services_present,
            "play_store_present": report.gms.play_store_present,
            "gsf_present": report.gms.gsf_present,
            "account_manager_present": report.gms.account_manager_present,
            "droidguard_present": report.gms.droidguard_present,
            "webview_present": report.gms.webview_present,
            "microg_compatible": null,
            "oauth_ready": null,
            "auth_state": report.gms.auth_state,
            "zero_proprietary_binaries_in_repo": report.gms.zero_proprietary_binaries_in_repo,
            "zero_spoofing": report.gms.zero_spoofing,
            "components": report.gms.components,
        },
        "indicators": report.indicators,
        "anti_cheat_blockers": report.anti_cheat_blockers,
        "policy_gate_enforced": report.policy_gate_enforced,
        "security_policy": {
            "dropped_capabilities": ["CAP_SYS_MODULE", "CAP_SYS_RAWIO", "CAP_SYS_BOOT", "CAP_MAC_ADMIN", "CAP_NET_ADMIN"],
            "drop_cap_ids": DROP_CAPABILITIES.to_vec(),
            "seccomp_blocked_syscalls": BLOCKED_SYSCALLS_X86_64.to_vec(),
            "selinux_context": RUNTIME_SU_SELINUX_CONTEXT,
        },
        "android_runtime": {
            "available": guest.is_ok(),
            "error": guest.as_ref().err().map(|e|e.to_string()),
            "requested_mode": "minimal_headless",
            "headless": null,
            "minimal": null,
            "retained_components": retained_components,
            "stripped_components": stripped_components,
            "art": null,
            "bionic": null,
            "binder": null,
        },
        "gpu_backend": ctx.hw_cfg.gpu_backend,
        "fps_limit": ctx.hw_cfg.fps_limit,
        "dpi": ctx.hw_cfg.dpi,
        "cpu_cores": ctx.hw_cfg.cpu_cores,
        "memory_mb": ctx.hw_cfg.memory_mb,
        "resolution": ctx.hw_cfg.resolution,
        "notes": report.notes,
    });

    print_output(
        json_mode,
        &payload,
        &format!(
            "diag profile={} root_enabled={} tee={} strongbox={} gpu_backend={} fps_limit={} resolution={} dpi={}",
            report.profile_id,
            report.root_enabled,
            report.integrity.tee_available,
            report.integrity.strongbox_available,
            ctx.hw_cfg.gpu_backend,
            ctx.hw_cfg.fps_limit,
            ctx.hw_cfg.resolution,
            ctx.hw_cfg.dpi
        ),
    );
    Ok(())
}
