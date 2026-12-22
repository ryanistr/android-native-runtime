use super::{
    print_output, resolve_modules, CliContext, CliError, ModuleNode, ModuleRegistry,
    ModuleStructure, RootPolicyStore,
};
use application_storage::images;
use runtime_core::guest::{self, GuestModules, Provision, Status};
use serde_json::json;
use std::{
    fs::{self, File},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn boot(error: impl std::fmt::Display) -> CliError {
    CliError::BootFailure(error.to_string())
}

fn guest_modules(ctx: &CliContext, profile: &str) -> Result<GuestModules, CliError> {
    let mut nodes = Vec::new();
    let mut by_id = std::collections::BTreeMap::new();
    for module in ModuleRegistry::new()
        .list_modules(&ctx.db, profile)?
        .into_iter()
        .filter(|m| m.enabled)
    {
        let dir = ModuleRegistry::profile_module_dir(&ctx.layout, profile, &module.id)?;
        if dir.canonicalize()? != dir {
            return Err(boot("Invalid guest module directory"));
        }
        let structure = ModuleStructure::inspect(&dir)?;
        if structure.is_removed || structure.is_disabled {
            continue;
        }
        nodes.push(ModuleNode {
            id: module.id.clone(),
            dependencies: module.dependencies,
            conflicts: module.conflicts,
            enabled: true,
            system_files: structure.system_files,
        });
        by_id.insert(module.id, dir);
    }
    let ordered = resolve_modules(&nodes)?;
    let modules = ordered
        .into_iter()
        .filter_map(|id| by_id.remove(&id).map(|dir| (id, dir)))
        .collect();
    GuestModules::from_ordered(modules).map_err(boot)
}

pub fn start(ctx: &mut CliContext, args: &[String], json_mode: bool) -> Result<(), CliError> {
    let command = args[0].as_str();
    let runtime = ctx.layout.runtime_dir();
    let images = runtime.join("images");
    let profile = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| ctx.active_profile_id().to_owned());
    let policy = RootPolicyStore::new(&ctx.db);
    let configured = policy.is_root_enabled(&profile)?;
    let rooted = match args.get(2).map(String::as_str) {
        None => !ctx.root_cfg.safe_mode && configured,
        Some("off") => false,
        Some("on") if profile != "default" && !ctx.root_cfg.safe_mode => true,
        Some("on") => {
            return Err(CliError::PolicyViolation(
                "Root requires an isolated profile outside safe mode".into(),
            ))
        }
        _ => return Err(CliError::Validation("Expected profile and on/off".into())),
    };
    let selected = if images.try_exists()? {
        images::read_active(&images).map_err(boot)?
    } else {
        None
    }
    .ok_or_else(|| {
        boot("No active ANR image generation; provision a verified headless system/vendor pair")
    })?;
    let id = selected.id;
    let matches = |s: &Status| s.profile == profile && s.rooted == rooted && s.generation == id;
    let report = |state: &Status| {
        print_output(
            json_mode,
            &json!({"scope":"local_android","running":true,"available":true,"guest":state}),
            &format!("Android ready: profile={profile} init={}", state.init_pid),
        );
    };
    let current = guest::request(&runtime, false).map_err(boot)?;
    if command == "start" {
        if let Some(state) = &current {
            if !matches(state) || !state.ready {
                return Err(boot(
                    "Existing Android instance is incompatible or still initializing",
                ));
            }
            report(state);
            return Ok(());
        }
    }
    images::verify(&images, &id).map_err(boot)?;
    let config: Provision = serde_json::from_slice(
        &fs::read(runtime.join("provision.json"))
            .map_err(|e| boot(format!("provision.json: {e}")))?,
    )
    .map_err(boot)?;
    config.validate(&images.join(&id)).map_err(boot)?;
    let modules = if rooted {
        guest_modules(ctx, &profile)?
    } else {
        GuestModules::default()
    };
    if command == "supervise" {
        let dir = ctx.layout.profile_dir(&profile)?;
        return guest::supervise(&runtime, &dir, &profile, rooted, config, id, modules)
            .map_err(boot);
    }
    let log_path = runtime.join("guest.log");
    let log = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&log_path)?;
    if current.is_some() {
        guest::request(&runtime, true).map_err(boot)?;
    }
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "runtime",
            "supervise",
            &profile,
            if rooted { "on" } else { "off" },
        ])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .map_err(boot)?;
    let deadline = Instant::now() + Duration::from_secs(210);
    loop {
        if let Some(exit) = child.try_wait()? {
            return Err(boot(format!(
                "Android supervisor exited ({exit}); see {}",
                log_path.display()
            )));
        }
        if let Some(state) = guest::request(&runtime, false).map_err(boot)? {
            if !matches(&state) {
                return Err(boot("Android profile or generation changed during startup"));
            }
            if state.ready {
                images::mark_active_healthy(&images, &id).map_err(boot)?;
                if args.len() == 3 && configured != rooted {
                    policy.set_profile_root_enabled(&profile, rooted)?;
                }
                report(&state);
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(boot(format!(
                "Android startup timed out; see {}",
                log_path.display()
            )));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[test]
fn guest_modules_reject_overlay_separators() {
    assert!(GuestModules::from_ordered(vec![(
        "bad:id".to_string(),
        std::path::PathBuf::from("/tmp/mod")
    )])
    .is_err());
    assert!(GuestModules::from_ordered(vec![(
        "ok".to_string(),
        std::path::PathBuf::from("/tmp/mod:name")
    )])
    .is_err());
}
