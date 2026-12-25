use super::{
    print_output, resolve_modules, CliContext, CliError, ModuleNode, ModuleRegistry,
    ModuleStructure, RootPolicyStore,
};
use application_storage::images;
use application_storage::layout::StorageLayout;
use runtime_core::guest::{self, GuestModules, Provision, Status};
use serde_json::json;
use std::{
    fs::{self, File},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn boot(error: impl std::fmt::Display) -> CliError {
    CliError::BootFailure(error.to_string())
}

fn parse_subordinate(text: &str, user: &str) -> Option<u32> {
    for line in text.lines() {
        let mut fields = line.split(':');
        let name = fields.next()?;
        if name != user {
            continue;
        }
        let id = fields.next()?.parse::<u32>().ok()?;
        let count = fields.next()?.parse::<u32>().ok()?;
        if id > 0 && count >= 1 {
            return Some(id);
        }
    }
    None
}

fn subordinate_ids() -> (u32, u32) {
    let name = unsafe {
        let passwd = libc::getpwuid(libc::getuid());
        if passwd.is_null() {
            None
        } else {
            std::ffi::CStr::from_ptr((*passwd).pw_name)
                .to_str()
                .ok()
                .map(str::to_owned)
        }
    };
    let user = name.unwrap_or_else(|| std::env::var("USER").unwrap_or_default());
    let subuid = fs::read_to_string("/etc/subuid")
        .ok()
        .and_then(|text| parse_subordinate(&text, &user))
        .unwrap_or(100_000);
    let subgid = fs::read_to_string("/etc/subgid")
        .ok()
        .and_then(|text| parse_subordinate(&text, &user))
        .unwrap_or(100_000);
    (subuid, subgid)
}

fn write_provision(runtime: &Path, config: &Provision) -> Result<(), CliError> {
    let data = serde_json::to_vec(config).map_err(|e| boot(format!("provision.json: {e}")))?;
    let tmp = runtime.join("provision.json.tmp");
    fs::write(&tmp, data).map_err(|e| boot(format!("provision.json: {e}")))?;
    fs::rename(&tmp, runtime.join("provision.json"))
        .map_err(|e| boot(format!("provision.json: {e}")))?;
    Ok(())
}

/// Ensures the active generation is mounted at read-only idmapped loop
/// mounts. Existing valid mounts (including manually prepared ones) are
/// reused. Otherwise the helper is run through pkexec; the first invocation
/// installs a narrowly scoped polkit rule for this user, so later boots mount
/// silently.
fn ensure_image_provision(
    layout: &StorageLayout,
    runtime: &Path,
    image_dir: &Path,
    id: &str,
) -> Result<Provision, CliError> {
    let provision_path = runtime.join("provision.json");
    let mut config: Provision = match fs::read(&provision_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| boot(format!("provision.json: {e}")))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let (subuid, subgid) = subordinate_ids();
            Provision {
                system: PathBuf::new(),
                vendor: PathBuf::new(),
                subuid,
                subgid,
            }
        }
        Err(error) => return Err(boot(format!("provision.json: {error}"))),
    };
    if config.validate(image_dir).is_ok() {
        return Ok(config);
    }
    let mounts = runtime.join("mounts").join(id);
    config.system = mounts.join("system");
    config.vendor = mounts.join("vendor");
    let data_root = layout
        .root_dir()
        .canonicalize()
        .map_err(|e| boot(format!("runtime data directory: {e}")))?;
    let installed = PathBuf::from("/usr/local/libexec/anr-runtime-mount");
    let embedded = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/anr-runtime-mount.sh"
    ));
    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    let Some(data_root_text) = data_root.to_str() else {
        return Err(boot("runtime data directory is not UTF-8"));
    };
    let args: Vec<String> = vec![
        "mount".into(),
        data_root_text.into(),
        id.into(),
        uid.to_string(),
        gid.to_string(),
        config.subuid.to_string(),
        config.subgid.to_string(),
    ];
    let installed_current = installed.is_file()
        && fs::read(&installed).ok().as_deref() == Some(&embedded[..]);
    let mut command = if installed_current {
        let mut command = Command::new("pkexec");
        command.arg(&installed);
        command
    } else {
        let path = runtime.join("anr-runtime-mount.sh");
        if fs::read(&path).ok().as_deref() != Some(&embedded[..]) {
            fs::write(&path, embedded).map_err(|e| boot(format!("mount helper: {e}")))?;
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
            .map_err(|e| boot(format!("mount helper: {e}")))?;
        let mut command = Command::new("pkexec");
        command.arg("/bin/sh").arg(&path);
        command
    };
    let output = command
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| boot(format!("automatic image mount could not start pkexec: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = stderr.trim();
        let detail = if detail.is_empty() { stdout.trim() } else { detail };
        let detail = detail.lines().last().unwrap_or("administrator authorization required");
        return Err(boot(format!(
            "automatic image mount failed: {detail}. Activate an image and authorize the mount prompt (or run scripts/anr-runtime-mount.sh as root)."
        )));
    }
    write_provision(runtime, &config)?;
    config
        .validate(image_dir)
        .map_err(|e| boot(format!("image mounts incomplete after setup: {e}")))?;
    Ok(config)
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
    let config = ensure_image_provision(&ctx.layout, &runtime, &images.join(&id), &id)?;
    let modules = if rooted {
        guest_modules(ctx, &profile)?
    } else {
        GuestModules::default()
    };
    if command == "supervise" {
        let dir = ctx.layout.profile_dir(&profile)?;
        let storage: Vec<guest::PerAppStorage> =
            application_storage::game_storage::GameStorage::new(&ctx.db)
                .list()
                .map_err(|e| CliError::Validation(e.to_string()))?
                .into_iter()
                .map(|record| {
                    let source = record.directory();
                    guest::PerAppStorage {
                        package: record.package_name,
                        source,
                        internal: record.kind
                            == application_storage::game_storage::GameStorageKind::Internal,
                    }
                })
                .collect();
        return guest::supervise(
            &runtime,
            &dir,
            &profile,
            rooted,
            config,
            id,
            modules,
            &storage,
            Some(ctx.hw_cfg.cpu_cores),
        )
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
    let deadline = Instant::now() + guest::READY_TIMEOUT + Duration::from_secs(60);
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
fn subordinate_ids_parse_expected_user_only() {
    let text = "alice:100200:65536\nbob:100000:65536\n";
    assert_eq!(parse_subordinate(text, "bob"), Some(100000));
    assert_eq!(parse_subordinate(text, "alice"), Some(100200));
    assert_eq!(parse_subordinate(text, "carol"), None);
    assert_eq!(parse_subordinate("bad:0:1\n", "bad"), None);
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
