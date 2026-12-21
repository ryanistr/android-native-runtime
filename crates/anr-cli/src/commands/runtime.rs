use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::{resolve_socket_path, CliContext};
use crate::error::CliError;
use application_storage::db::StateDb;
use module_engine::customize::CustomizeConfig;
use module_engine::hooks::{
    merge_system_props, run_post_fs_data_hooks, run_service_hooks, BootHookGuard,
};
use module_engine::module_prop::ModuleStructure;
use module_engine::recovery::RecoveryManager;
use module_engine::registry::ModuleRegistry;
use module_engine::resolver::{resolve_modules, ModuleNode};
use root_manager::policy_store::RootPolicyStore;
use root_manager::server::RootRpcServer;
use root_manager::service::RootManagerService;
use runtime_core::policy::{AntiCheatPolicyGate, PolicyAction};
use runtime_core::sandbox::SandboxConfig;
use serde_json::json;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn daemon_pid_path(ctx: &CliContext) -> PathBuf {
    ctx.layout.runtime_dir().join("daemon.pid")
}

fn is_daemon_running(ctx: &CliContext) -> bool {
    let sock = resolve_socket_path(&ctx.layout);
    sock.exists() && UnixStream::connect(&sock).is_ok()
}

pub fn policy_service(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "start" => cmd_start(&args[1..], json_mode),
        "stop" => cmd_stop(&args[1..], json_mode),
        "status" => cmd_status(&args[1..], json_mode),
        "_daemon" => cmd_daemon(),
        "" => Err(CliError::Validation(
            "missing policy-service subcommand (start|stop|status)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown policy-service subcommand '{other}'"
        ))),
    }
}

fn cmd_start(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr policy-service start"
        )));
    }
    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();

    let root_enabled = RootPolicyStore::new(&ctx.db)
        .is_root_enabled(&profile_id)
        .unwrap_or(false);

    if ctx.root_cfg.safe_mode {
        return Err(CliError::BootFailure(
            "Safe mode is active. Restore a known configuration before starting hooks.".into(),
        ));
    }
    if root_enabled && !is_daemon_running(&ctx) {
        run_policy_hooks(&mut ctx, &profile_id, root_enabled)?;
    }
    // Spawn daemon if not already listening
    let sock_path = resolve_socket_path(&ctx.layout);
    if !is_daemon_running(&ctx) {
        let exe = std::env::current_exe()?;
        let child = Command::new(exe)
            .args(["policy-service", "_daemon"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let pid_path = daemon_pid_path(&ctx);
        if let Some(parent) = pid_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&pid_path, child.id().to_string())?;

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if UnixStream::connect(&sock_path).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        if UnixStream::connect(&sock_path).is_err() {
            return Err(CliError::BootFailure(format!(
                "daemon failed to bind socket at {}",
                sock_path.display()
            )));
        }
    }

    ctx.root_cfg.pending_restart = false;
    ctx.root_cfg.safe_mode = false;
    ctx.save_root_cfg()?;

    let payload = json!({
        "scope": "host_policy_service",
        "running": true,
        "state": "running",
        "active_profile": profile_id,
        "root_enabled": root_enabled,
        "pending_restart": ctx.root_cfg.pending_restart,
        "safe_mode": ctx.root_cfg.safe_mode,
        "socket_path": sock_path.display().to_string(),
    });
    print_output(
        json_mode,
        &payload,
        &format!(
            "Host policy service started (profile: {profile_id}, socket: {})",
            sock_path.display()
        ),
    );
    Ok(())
}

fn run_policy_hooks(
    ctx: &mut CliContext,
    profile_id: &str,
    root_enabled: bool,
) -> Result<(), CliError> {
    // Resolve enabled modules for this profile
    let registry = ModuleRegistry::new();
    let installed = registry.list_modules(&ctx.db, profile_id)?;
    let mut nodes = Vec::new();
    let mut active_ids = Vec::new();

    for rec in &installed {
        if rec.enabled {
            active_ids.push(rec.id.clone());
        }
        let mod_dir = ModuleRegistry::profile_module_dir(&ctx.layout, profile_id, &rec.id)?;
        let sys_files = if mod_dir.join("module.prop").is_file() {
            ModuleStructure::inspect(&mod_dir)?.system_files
        } else {
            Vec::new()
        };
        nodes.push(ModuleNode {
            id: rec.id.clone(),
            dependencies: rec.dependencies.clone(),
            conflicts: rec.conflicts.clone(),
            enabled: rec.enabled,
            system_files: sys_files,
        });
    }

    let ordered_ids = match resolve_modules(&nodes) {
        Ok(order) => order,
        Err(err) => {
            trigger_safe_mode(ctx, profile_id, active_ids, root_enabled, &err.to_string())?;
            return Err(CliError::BootFailure(format!(
                "module resolution failed, Safe Mode triggered: {err}"
            )));
        }
    };

    // Host sandbox regression path. Never evidence of Android module activation.
    let mut guard = BootHookGuard::new();
    let customize_cfg = CustomizeConfig::default();

    let hook_res: Result<(), String> = (|| {
        merge_system_props(&ctx.layout, profile_id, &ordered_ids, &mut guard, false)
            .map_err(|e| format!("system.prop merge failed: {e}"))?;
        let post_fs = run_post_fs_data_hooks(
            &ctx.layout,
            profile_id,
            &ordered_ids,
            &mut guard,
            false,
            &customize_cfg,
        )
        .map_err(|e| format!("post-fs-data.sh failed: {e}"))?;
        for (mod_id, out) in post_fs {
            if out.status_code != 0 {
                return Err(format!(
                    "post-fs-data.sh for '{mod_id}' exited with code {}",
                    out.status_code
                ));
            }
        }
        let svc = run_service_hooks(
            &ctx.layout,
            profile_id,
            &ordered_ids,
            &mut guard,
            false,
            &customize_cfg,
        )
        .map_err(|e| format!("service.sh failed: {e}"))?;
        for (mod_id, out) in svc {
            if out.status_code != 0 {
                return Err(format!(
                    "service.sh for '{mod_id}' exited with code {}",
                    out.status_code
                ));
            }
        }
        Ok(())
    })();

    if let Err(reason) = hook_res {
        trigger_safe_mode(ctx, profile_id, active_ids, root_enabled, &reason)?;
        return Err(CliError::BootFailure(format!(
            "runtime boot hook failed, Safe Mode triggered: {reason}"
        )));
    }

    Ok(())
}

fn trigger_safe_mode(
    ctx: &mut CliContext,
    profile_id: &str,
    active_modules: Vec<String>,
    root_enabled: bool,
    reason: &str,
) -> Result<(), CliError> {
    RecoveryManager::create_safe_mode_snapshot(
        &ctx.db,
        profile_id,
        active_modules,
        root_enabled,
        reason,
    )?;
    ctx.root_cfg.safe_mode = true;
    ctx.save_root_cfg()?;
    Ok(())
}

fn cmd_daemon() -> Result<(), CliError> {
    let ctx = CliContext::open()?;
    let layout = ctx.layout.clone();
    drop(ctx.db);

    let db = StateDb::open(&layout.state_db_path())?;
    let service = Arc::new(RootManagerService::new(layout.clone(), db)?);
    let sock_path = resolve_socket_path(&layout);
    let server = RootRpcServer::bind(&sock_path, service)?;

    let pid_path = layout.runtime_dir().join("daemon.pid");
    if let Some(parent) = pid_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&pid_path, std::process::id().to_string());

    server.serve()?;
    Ok(())
}

fn cmd_stop(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr policy-service stop"
        )));
    }
    let ctx = CliContext::open()?;
    let pid_path = daemon_pid_path(&ctx);
    let mut stopped_pid: Option<i32> = None;

    if pid_path.is_file() {
        if let Ok(raw) = fs::read_to_string(&pid_path) {
            if let Ok(pid) = raw.trim().parse::<i32>() {
                if pid > 0 {
                    unsafe {
                        libc::kill(pid, libc::SIGTERM);
                    }
                    stopped_pid = Some(pid);
                    for _ in 0..40 {
                        let alive = unsafe { libc::kill(pid, 0) } == 0;
                        if !alive {
                            break;
                        }
                        thread::sleep(Duration::from_millis(25));
                    }
                }
            }
        }
        let _ = fs::remove_file(&pid_path);
    }

    let sock_path = resolve_socket_path(&ctx.layout);
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }

    let payload = json!({
        "scope": "host_policy_service",
        "running": false,
        "state": "stopped",
        "stopped_pid": stopped_pid,
    });
    print_output(json_mode, &payload, "Host policy service stopped");
    Ok(())
}

fn cmd_status(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr policy-service status"
        )));
    }
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let running = is_daemon_running(&ctx);
    let root_enabled = if ctx.root_cfg.safe_mode {
        false
    } else {
        RootPolicyStore::new(&ctx.db)
            .is_root_enabled(&profile_id)
            .unwrap_or(false)
    };

    let state = if ctx.root_cfg.safe_mode {
        "safe_mode"
    } else if running {
        "running"
    } else {
        "stopped"
    };

    let sandbox = SandboxConfig::default();
    let payload = json!({
        "scope": "host_policy_service",
        "running": running,
        "state": state,
        "active_profile": profile_id,
        "root_enabled": root_enabled,
        "pending_restart": ctx.root_cfg.pending_restart,
        "safe_mode": ctx.root_cfg.safe_mode,
        "sandbox": {
            "userns": sandbox.enable_userns,
            "mountns": sandbox.enable_mountns,
            "no_new_privs": sandbox.no_new_privs,
            "drop_caps": sandbox.drop_caps,
            "blocked_syscalls": sandbox.blocked_syscalls,
        },
        "hardware": ctx.hw_cfg,
    });
    print_output(
        json_mode,
        &payload,
        &format!(
            "host_policy_service state={state} running={running} profile={profile_id} root_enabled={root_enabled} pending_restart={} safe_mode={}",
            ctx.root_cfg.pending_restart, ctx.root_cfg.safe_mode
        ),
    );
    Ok(())
}

fn cmd_config(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let mut ctx = CliContext::open()?;
    let mut i = 0;
    let mut changed = false;

    while i < args.len() {
        match args[i].as_str() {
            "--spoof-play-integrity" => {
                AntiCheatPolicyGate::evaluate(PolicyAction::IntegritySpoof)?;
            }
            "--gpu-backend" => {
                let val = require_flag_value(args, &mut i, "--gpu-backend")?;
                let lower = val.to_ascii_lowercase();
                if lower != "vulkan" && lower != "gles" && lower != "xvfb" {
                    return Err(CliError::Validation(format!(
                        "invalid --gpu-backend '{val}' (expected vulkan, gles, or xvfb)"
                    )));
                }
                ctx.hw_cfg.gpu_backend = lower;
                changed = true;
            }
            "--fps-limit" => {
                let val = require_flag_value(args, &mut i, "--fps-limit")?;
                let fps = val
                    .parse::<u32>()
                    .map_err(|_| CliError::Validation(format!("invalid --fps-limit '{val}'")))?;
                if !(1..=240).contains(&fps) {
                    return Err(CliError::Validation(format!(
                        "invalid --fps-limit '{fps}' (must be in 1..=240)"
                    )));
                }
                ctx.hw_cfg.fps_limit = fps;
                changed = true;
            }
            "--cpu-cores" => {
                let val = require_flag_value(args, &mut i, "--cpu-cores")?;
                let cores = val
                    .parse::<u32>()
                    .map_err(|_| CliError::Validation(format!("invalid --cpu-cores '{val}'")))?;
                if !(1..=128).contains(&cores) {
                    return Err(CliError::Validation(format!(
                        "invalid --cpu-cores '{cores}' (must be in 1..=128)"
                    )));
                }
                ctx.hw_cfg.cpu_cores = cores;
                changed = true;
            }
            "--memory-mb" => {
                let val = require_flag_value(args, &mut i, "--memory-mb")?;
                let mem = val
                    .parse::<u32>()
                    .map_err(|_| CliError::Validation(format!("invalid --memory-mb '{val}'")))?;
                if !(256..=262_144).contains(&mem) {
                    return Err(CliError::Validation(format!(
                        "invalid --memory-mb '{mem}' (must be in 256..=262144)"
                    )));
                }
                ctx.hw_cfg.memory_mb = mem;
                changed = true;
            }
            "--resolution" => {
                let val = require_flag_value(args, &mut i, "--resolution")?;
                let (w_str, h_str) = val.split_once('x').ok_or_else(|| {
                    CliError::Validation(format!("invalid --resolution '{val}' (expected WxH)"))
                })?;
                let w = w_str.parse::<u32>().map_err(|_| {
                    CliError::Validation(format!("invalid --resolution width in '{val}'"))
                })?;
                let h = h_str.parse::<u32>().map_err(|_| {
                    CliError::Validation(format!("invalid --resolution height in '{val}'"))
                })?;
                if !(320..=16384).contains(&w) || !(240..=16384).contains(&h) {
                    return Err(CliError::Validation(format!(
                        "invalid --resolution '{val}' (must be 320x240..=16384x16384)"
                    )));
                }
                ctx.hw_cfg.resolution = format!("{w}x{h}");
                changed = true;
            }
            "--dpi" => {
                let val = require_flag_value(args, &mut i, "--dpi")?;
                let dpi = val
                    .parse::<u32>()
                    .map_err(|_| CliError::Validation(format!("invalid --dpi '{val}'")))?;
                if !(120..=640).contains(&dpi) {
                    return Err(CliError::Validation(format!(
                        "invalid --dpi '{dpi}' (must be in 120..=640)"
                    )));
                }
                ctx.hw_cfg.dpi = dpi;
                changed = true;
            }
            other => {
                return Err(CliError::Validation(format!(
                    "unknown runtime config flag '{other}'"
                )));
            }
        }
        i += 1;
    }

    if changed {
        ctx.save_hw_cfg()?;
        ctx.root_cfg.pending_restart = true;
        ctx.save_root_cfg()?;
    }

    print_output(
        json_mode,
        &ctx.hw_cfg,
        &format!(
            "gpu_backend={} fps_limit={} cpu_cores={} memory_mb={} resolution={} dpi={}",
            ctx.hw_cfg.gpu_backend,
            ctx.hw_cfg.fps_limit,
            ctx.hw_cfg.cpu_cores,
            ctx.hw_cfg.memory_mb,
            ctx.hw_cfg.resolution,
            ctx.hw_cfg.dpi
        ),
    );
    Ok(())
}

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    use application_storage::images;
    let command = args.first().map(String::as_str).unwrap_or("");
    if command == "config" {
        return cmd_config(&args[1..], json_mode);
    }
    let ctx = CliContext::open()?;
    let root = ctx.layout.runtime_dir().join("images");
    match (command, args.len()) {
        ("fetch", 3) | ("stage", 3) | ("verify", 2) => {
            let id = args.last().unwrap();
            if command=="fetch" {
                images::fetch(&root,&args[1],id,|name,n|if !json_mode {eprintln!("{name}  {n} bytes");})?;
            } else if command == "stage" {
                images::stage(&root, args[1].as_ref(), id)?;
            } else {
                images::verify(&root, id)?;
            }
            print_output(
                json_mode,
                &json!({"manifest_sha256":id,"verified":true,"activated":false}),
                &format!("Verified image pair {id} (inactive)"),
            );
        }
        ("plan", 1) => {
            let caps = runtime_core::sandbox::probe_host_capabilities();
            let blockers = caps.container_blockers();
            let active = if root.exists() {
                images::read_active(&root)?
            } else {
                None
            };
            let profile_id = ctx.active_profile_id();
            let profile_dir = ctx.layout.profile_dir(profile_id)?;
            let (image_dir, active_image) = match active {
                Some(ptr) => (root.join(&ptr.id), Some(ptr.id)),
                None => (root.join("unassigned"), None),
            };
            let container_layout = runtime_core::container::ContainerLayout::new(
                ctx.layout.root_dir().to_path_buf(),
                image_dir.join("system.img"),
                image_dir.join("vendor.img"),
                profile_dir.join("upper"),
                profile_dir.join("work"),
                profile_dir.join("data"),
                ctx.layout.runtime_dir(),
            );
            let spec = runtime_core::container::ContainerSpec::new(profile_id, container_layout);
            let map_container_err = |err: runtime_core::container::ContainerError| {
                match err.exit_code() {
                    runtime_core::exit_codes::ExitCode::ValidationError => {
                        CliError::Validation(err.to_string())
                    }
                    _ => CliError::BootFailure(err.to_string()),
                }
            };
            let mount_entries = spec.build_mount_plan().map_err(map_container_err)?;
            let boot_plan = spec.build_boot_plan().map_err(map_container_err)?;
            let validated_commands = runtime_core::container_exec::execute_mount_plan(
                &boot_plan,
                runtime_core::container_exec::ExecutionMode::DryRun,
            )
            .map_err(map_container_err)?;

            let ns_raw = runtime_core::container_exec::CONTAINER_NAMESPACE_FLAGS;
            let mut ns_flags = Vec::new();
            if (ns_raw & libc::CLONE_NEWNS) != 0 {
                ns_flags.push("CLONE_NEWNS");
            }
            if (ns_raw & libc::CLONE_NEWPID) != 0 {
                ns_flags.push("CLONE_NEWPID");
            }
            if (ns_raw & libc::CLONE_NEWIPC) != 0 {
                ns_flags.push("CLONE_NEWIPC");
            }
            if (ns_raw & libc::CLONE_NEWUTS) != 0 {
                ns_flags.push("CLONE_NEWUTS");
            }
            if (ns_raw & libc::CLONE_NEWNET) != 0 {
                ns_flags.push("CLONE_NEWNET");
            }

            let mut human = format!(
                "BootPlan (dry-run, read-only) profile={profile_id} image_staged={}\nnamespaces: {}\nmounts:\n",
                active_image.is_some(),
                ns_flags.join(" | "),
            );
            for cmd in &validated_commands {
                human.push_str(&format!("  {cmd}\n"));
            }
            human.push_str("readiness_probes (F-60):");
            for probe in &boot_plan.readiness_probe.processes {
                human.push_str(&format!(" {} ({})", probe.name, probe.path.display()));
            }

            print_output(
                json_mode,
                &json!({
                    "scope": "local_android_boot_plan",
                    "dry_run": true,
                    "dry_run_validated": true,
                    "profile_id": profile_id,
                    "active_image": active_image,
                    "image_staged": active_image.is_some(),
                    "namespace_flags": {
                        "raw": ns_raw,
                        "flags": ns_flags,
                        "clone_newnet": (ns_raw & libc::CLONE_NEWNET) != 0,
                    },
                    "mounts": mount_entries,
                    "boot_plan": boot_plan,
                    "host_capabilities": caps,
                    "blockers": blockers,
                }),
                &human,
            );
        }
        ("start", 1) => {
            let caps = runtime_core::sandbox::probe_host_capabilities();
            let blockers = caps.container_blockers();
            if !caps.can_boot_container() {
                return Err(CliError::BootFailure(format!(
                    "{} Missing host prerequisites: {}",
                    images::BOOT_BLOCKER,
                    blockers.join(", ")
                )));
            }
            let active = match images::read_active(&root) {
                Ok(Some(ptr)) => ptr,
                Ok(None) => {
                    return Err(CliError::BootFailure(format!(
                        "{} No active image pair staged under {}. Stage a verified system.img+vendor.img pair first.",
                        images::BOOT_BLOCKER,
                        root.display()
                    )));
                }
                Err(err) => {
                    return Err(CliError::BootFailure(format!(
                        "{} Failed to read active image pair under {}: {err}",
                        images::BOOT_BLOCKER,
                        root.display()
                    )));
                }
            };
            let profile_id = ctx.active_profile_id();
            let profile_dir = ctx.layout.profile_dir(profile_id)?;
            let image_dir = root.join(&active.id);
            let container_layout = runtime_core::container::ContainerLayout::new(
                ctx.layout.root_dir().to_path_buf(),
                image_dir.join("system.img"),
                image_dir.join("vendor.img"),
                profile_dir.join("upper"),
                profile_dir.join("work"),
                profile_dir.join("data"),
                ctx.layout.runtime_dir(),
            );
            let spec = runtime_core::container::ContainerSpec::new(profile_id, container_layout);
            if let Err(err) = spec.validate(&caps) {
                return Err(CliError::BootFailure(format!(
                    "{} Container layout preflight failed for active image pair '{}': {err}",
                    images::BOOT_BLOCKER,
                    active.id
                )));
            }
            return Err(CliError::BootFailure(images::BOOT_BLOCKER.into()));
        }
        ("status" | "stop", 1) => {
            let caps = runtime_core::sandbox::probe_host_capabilities();
            let blockers = caps.container_blockers();
            print_output(
                json_mode,
                &json!({
                    "scope": "local_android",
                    "available": false,
                    "running": false,
                    "boot_backend": false,
                    "blocker": images::BOOT_BLOCKER,
                    "binderfs_listed": caps.binderfs_listed,
                    "render_node_listed": caps.render_node,
                    "capabilities": caps,
                    "blockers": blockers,
                }),
                images::BOOT_BLOCKER,
            );
        }
        _ => return Err(CliError::Validation(
            "expected runtime status | plan | start | stop | config | stage DIR SHA256 | fetch HTTPS_DIR SHA256 | verify SHA256"
                .into(),
        )),
    }
    Ok(())
}
