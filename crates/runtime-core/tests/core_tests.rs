use runtime_core::distribution::MinimalDistributionSpec;
use runtime_core::exit_codes::ExitCode;
use runtime_core::lifecycle::{
    BootState, CoreService, DaemonConfig, DaemonState, LifecycleConfig, LifecycleManager,
    SharedRuntimeDaemon,
};
use runtime_core::overlayfs::{
    detect_best_backend, execute_ephemeral_userns_overlay_test, OverlayBackend, OverlaySpec,
};
use runtime_core::policy::{
    AntiCheatPolicyGate, AppArmorProfileSpec, PolicyAction, RUNTIME_SU_SELINUX_CONTEXT,
};
use runtime_core::proto::{
    decode_line, encode_line, host_socket_path, AppInstallRequest, AppLaunchRequest,
    AppListRequest, AppUpdateRequest, DiagReportRequest, JsonRpcRequest, JsonRpcResponse,
    ModuleInstallRequest, ModuleListRequest, ModuleRemoveRequest, ModuleToggleRequest,
    ProfileListRequest, ProfileSwitchRequest, RpcId, RpcMethod, RuntimeStatusRequest,
    SnapshotCreateRequest, SnapshotRollbackRequest, SuAuthorizeRequest, CONTAINER_SOCKET_PATH,
};
use runtime_core::sandbox::{
    apply_no_new_privs, drop_bounding_capabilities, install_seccomp_filter, run_in_userns,
    SandboxConfig, BLOCKED_SYSCALLS_X86_64, DROP_CAPABILITIES,
};
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn exit_codes_match_contract() {
    assert_eq!(ExitCode::Success.as_i32(), 0);
    assert_eq!(ExitCode::ValidationError.as_i32(), 2);
    assert_eq!(ExitCode::PolicyViolation.as_i32(), 3);
    assert_eq!(ExitCode::DependencyOrCollision.as_i32(), 4);
    assert_eq!(ExitCode::BootFailure.as_i32(), 5);
    assert_eq!(ExitCode::IpcUnreachable.as_i32(), 6);
}

#[test]
fn json_rpc_roundtrip_all_15_methods() {
    assert_eq!(CONTAINER_SOCKET_PATH, "/dev/anr/rootsvc.sock");
    assert!(host_socket_path().ends_with("rootsvc.sock"));

    let cases: Vec<(RpcMethod, serde_json::Value)> = vec![
        (
            RpcMethod::SuAuthorize,
            serde_json::to_value(SuAuthorizeRequest {
                profile_id: "rooted".into(),
                package_name: "com.example.tool".into(),
                uid: 10123,
                command: "/system/bin/id".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::RuntimeStatus,
            serde_json::to_value(RuntimeStatusRequest {
                profile_id: Some("default".into()),
            })
            .unwrap(),
        ),
        (
            RpcMethod::ModuleList,
            serde_json::to_value(ModuleListRequest {
                profile_id: "rooted".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::ModuleInstall,
            serde_json::to_value(ModuleInstallRequest {
                profile_id: "rooted".into(),
                zip_path: "/tmp/mod.zip".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::ModuleToggle,
            serde_json::to_value(ModuleToggleRequest {
                profile_id: "rooted".into(),
                module_id: "busybox-ndk".into(),
                enabled: true,
            })
            .unwrap(),
        ),
        (
            RpcMethod::ModuleRemove,
            serde_json::to_value(ModuleRemoveRequest {
                profile_id: "rooted".into(),
                module_id: "busybox-ndk".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::ProfileList,
            serde_json::to_value(ProfileListRequest {}).unwrap(),
        ),
        (
            RpcMethod::ProfileSwitch,
            serde_json::to_value(ProfileSwitchRequest {
                profile_id: "rooted".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::SnapshotCreate,
            serde_json::to_value(SnapshotCreateRequest {
                profile_id: "rooted".into(),
                kind: "manual".into(),
                notes: Some("before test".into()),
            })
            .unwrap(),
        ),
        (
            RpcMethod::SnapshotRollback,
            serde_json::to_value(SnapshotRollbackRequest {
                snapshot_id: "snap-1".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::AppInstall,
            serde_json::to_value(AppInstallRequest {
                profile_id: "default".into(),
                apk_paths: vec!["/tmp/base.apk".into()],
            })
            .unwrap(),
        ),
        (
            RpcMethod::AppUpdate,
            serde_json::to_value(AppUpdateRequest {
                profile_id: "default".into(),
                apk_paths: vec!["/tmp/base_v2.apk".into()],
            })
            .unwrap(),
        ),
        (
            RpcMethod::AppLaunch,
            serde_json::to_value(AppLaunchRequest {
                profile_id: "default".into(),
                package_name: "com.HoYoverse.hkrpgoversea".into(),
            })
            .unwrap(),
        ),
        (
            RpcMethod::AppList,
            serde_json::to_value(AppListRequest {
                profile_id: Some("default".into()),
            })
            .unwrap(),
        ),
        (
            RpcMethod::DiagReport,
            serde_json::to_value(DiagReportRequest {
                profile_id: Some("default".into()),
            })
            .unwrap(),
        ),
    ];

    assert_eq!(cases.len(), RpcMethod::ALL.len());

    for (idx, (method, params)) in cases.into_iter().enumerate() {
        let req = JsonRpcRequest::new(RpcId::Number(idx as i64 + 1), method, params);
        let line = encode_line(&req).unwrap();
        assert!(line.ends_with('\n'));
        let decoded: JsonRpcRequest = decode_line(&line).unwrap();
        assert_eq!(decoded.parsed_method().unwrap(), method);
        assert_eq!(decoded, req);

        let resp = JsonRpcResponse::ok(RpcId::Number(idx as i64 + 1), serde_json::json!({"ok": true}));
        let resp_line = encode_line(&resp).unwrap();
        let decoded_resp: JsonRpcResponse = decode_line(&resp_line).unwrap();
        assert_eq!(decoded_resp, resp);
    }
}

#[test]
fn sandbox_userns_maps_uid_zero() {
    let cfg = SandboxConfig::default();
    let out = run_in_userns("id", &["-u"], &cfg).expect("run_in_userns failed");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(uid, "0");
}

#[test]
fn sandbox_fork_enforces_no_new_privs_cap_drop_and_seccomp_bpf() {
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");

    if pid == 0 {
        // Child process: enter user namespace so we have CAP_SETPCAP to drop bounding caps,
        // apply PR_SET_NO_NEW_PRIVS, drop dangerous capabilities, and install seccomp-bpf.
        let unshare_rc = unsafe { libc::unshare(libc::CLONE_NEWUSER) };
        if unshare_rc != 0 {
            unsafe { libc::_exit(10) };
        }
        if apply_no_new_privs().is_err() {
            unsafe { libc::_exit(11) };
        }
        if drop_bounding_capabilities(&DROP_CAPABILITIES).is_err() {
            unsafe { libc::_exit(12) };
        }
        // Verify CAP_SYS_MODULE (16) is dropped from bounding set
        let cap_present = unsafe { libc::prctl(libc::PR_CAPBSET_READ, 16, 0, 0, 0) };
        if cap_present != 0 {
            unsafe { libc::_exit(13) };
        }
        if install_seccomp_filter(&BLOCKED_SYSCALLS_X86_64).is_err() {
            unsafe { libc::_exit(14) };
        }

        // Verify bpf() syscall is blocked with EPERM
        let bpf_rc = unsafe { libc::syscall(libc::SYS_bpf, 0, 0, 0) };
        let err = std::io::Error::last_os_error().raw_os_error();
        if bpf_rc != -1 || err != Some(libc::EPERM) {
            unsafe { libc::_exit(15) };
        }

        // Normal syscall (getpid) still works
        let my_pid = unsafe { libc::getpid() };
        if my_pid <= 0 {
            unsafe { libc::_exit(16) };
        }
        unsafe { libc::_exit(0) };
    } else {
        let mut status: libc::c_int = 0;
        let wait_rc = unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(wait_rc, pid);
        assert!(libc::WIFEXITED(status), "child did not exit normally");
        assert_eq!(
            libc::WEXITSTATUS(status),
            0,
            "child sandbox verification failed with code {}",
            libc::WEXITSTATUS(status)
        );
    }
}

#[test]
fn overlayfs_validation_and_userns_mount() {
    let invalid_empty = OverlaySpec {
        lowerdirs: vec![],
        upperdir: PathBuf::from("/tmp/u"),
        workdir: PathBuf::from("/tmp/w"),
        merged: PathBuf::from("/tmp/m"),
        backend: OverlayBackend::UserNsTmpfsOverlay,
    };
    assert!(invalid_empty.validate().is_err());

    let invalid_traversal = OverlaySpec {
        lowerdirs: vec![PathBuf::from("/tmp/../etc")],
        upperdir: PathBuf::from("/tmp/u"),
        workdir: PathBuf::from("/tmp/w"),
        merged: PathBuf::from("/tmp/m"),
        backend: OverlayBackend::UserNsTmpfsOverlay,
    };
    assert!(invalid_traversal.validate().is_err());

    let valid = OverlaySpec {
        lowerdirs: vec![PathBuf::from("/tmp/l1"), PathBuf::from("/tmp/l2")],
        upperdir: PathBuf::from("/tmp/u"),
        workdir: PathBuf::from("/tmp/w"),
        merged: PathBuf::from("/tmp/m"),
        backend: detect_best_backend(),
    };
    assert_eq!(
        valid.mount_options_string().unwrap(),
        "lowerdir=/tmp/l1:/tmp/l2,upperdir=/tmp/u,workdir=/tmp/w"
    );

    let tmp = TempDir::new().unwrap();
    let res = execute_ephemeral_userns_overlay_test(
        tmp.path(),
        "base.txt",
        "immutable-base",
        "overlay.txt",
        "systemless-write",
    )
    .expect("ephemeral userns overlay mount failed");

    assert_eq!(res.lower_read_content, "immutable-base");
    assert_eq!(res.upper_written_content, "systemless-write");
    assert!(res.lower_untouched);
}

#[test]
fn lifecycle_normal_boot_and_safe_mode_trigger() {
    let mut mgr = LifecycleManager::new(LifecycleConfig {
        boot_timeout_secs: 45,
        max_boot_failures: 2,
    });

    assert_eq!(mgr.state(), &BootState::Stopped);
    mgr.start_boot().unwrap();
    assert_eq!(mgr.state(), &BootState::StartingInit);
    mgr.mark_zygote_ready().unwrap();
    assert_eq!(mgr.state(), &BootState::ZygoteReady);
    mgr.mark_boot_completed().unwrap();
    assert_eq!(mgr.state(), &BootState::BootCompleted);

    mgr.begin_shutdown().unwrap();
    assert_eq!(mgr.state(), &BootState::ShuttingDown);
    mgr.finish_shutdown().unwrap();
    assert_eq!(mgr.state(), &BootState::Stopped);

    // Trigger crash loop / timeout -> SafeMode
    mgr.start_boot().unwrap();
    let s1 = mgr.record_boot_timeout();
    assert!(matches!(s1, BootState::Failed(_)));
    assert!(!mgr.is_safe_mode());

    mgr.start_boot().unwrap();
    let s2 = mgr.record_boot_failure("zygote crashed");
    assert_eq!(s2, BootState::SafeMode);
    assert!(mgr.is_safe_mode());
    assert!(mgr.overlays_disabled());
    assert!(mgr.root_disabled());

    mgr.reset_safe_mode();
    assert_eq!(mgr.state(), &BootState::Stopped);
    assert!(!mgr.overlays_disabled());
    assert!(!mgr.root_disabled());
}

#[test]
fn policy_gate_blocks_spoofing_and_anticheat_bypass() {
    assert_eq!(RUNTIME_SU_SELINUX_CONTEXT, "u:r:runtime_su:s0");

    let aa = AppArmorProfileSpec::new("anr-container", PathBuf::from("/var/lib/anr"));
    let rendered = aa.render_profile();
    assert!(rendered.contains("profile anr-container"));
    assert!(rendered.contains("deny capability sys_module"));

    assert!(AntiCheatPolicyGate::evaluate(PolicyAction::AuthorizedDiagnostic).is_ok());
    assert!(AntiCheatPolicyGate::evaluate(PolicyAction::AuthorizedRootOp).is_ok());

    for forbidden in [
        PolicyAction::IntegritySpoof,
        PolicyAction::AttestationFabrication,
        PolicyAction::AntiCheatBypass,
        PolicyAction::DrmBypass,
        PolicyAction::SignatureModification,
    ] {
        let err = AntiCheatPolicyGate::evaluate(forbidden).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
    }
}

#[test]
fn shared_runtime_daemon_lifecycle_sessions_and_idle_shutdown() {
    let mut daemon = SharedRuntimeDaemon::new(DaemonConfig {
        profile_id: "default".into(),
        require_root_service: false,
        idle_timeout_secs: 300,
        max_crashes: 2,
    });

    assert_eq!(daemon.state(), &DaemonState::Stopped);
    daemon.start_initializing().unwrap();
    assert_eq!(daemon.state(), &DaemonState::Initializing);

    // Cannot become Ready while core services are missing
    assert!(!daemon.all_services_ready());
    assert!(daemon.finish_initializing().is_err());

    for svc in CoreService::ALL {
        daemon.mark_service_ready(svc);
        assert!(daemon.is_service_ready(svc));
    }
    assert!(daemon.all_services_ready());
    daemon.finish_initializing().unwrap();
    assert_eq!(daemon.state(), &DaemonState::Ready);

    // Concurrent app sessions in the same shared runtime
    daemon
        .start_session("com.HoYoverse.hkrpgoversea", 101, 1000)
        .unwrap();
    assert_eq!(daemon.state(), &DaemonState::Active);
    assert_eq!(daemon.active_sessions().len(), 1);

    daemon.start_session("com.example.tool", 102, 1010).unwrap();
    assert_eq!(daemon.state(), &DaemonState::Active);
    assert_eq!(daemon.active_sessions().len(), 2);

    // Duplicate active package rejected
    assert!(daemon.start_session("com.example.tool", 103, 1015).is_err());

    // Stop first session -> still Active
    assert!(daemon
        .stop_session("com.HoYoverse.hkrpgoversea", 1020)
        .unwrap());
    assert_eq!(daemon.state(), &DaemonState::Active);
    assert_eq!(daemon.active_sessions().len(), 1);

    // Stop last session -> transitions to Idle
    assert!(daemon.stop_session("com.example.tool", 1030).unwrap());
    assert_eq!(daemon.state(), &DaemonState::Idle);
    assert!(daemon.active_sessions().is_empty());

    assert!(!daemon.should_idle_shutdown(1030 + 299));
    assert!(daemon.should_idle_shutdown(1030 + 300));

    // Re-attaching from Idle -> Active without rebooting
    daemon.start_session("com.example.app3", 104, 1100).unwrap();
    assert_eq!(daemon.state(), &DaemonState::Active);

    daemon.begin_stopping().unwrap();
    assert_eq!(daemon.state(), &DaemonState::Stopping);
    daemon.finish_stopping().unwrap();
    assert_eq!(daemon.state(), &DaemonState::Stopped);
}

#[test]
fn shared_runtime_daemon_crash_recovery_and_safe_mode() {
    let mut daemon = SharedRuntimeDaemon::new(DaemonConfig {
        profile_id: "rooted".into(),
        require_root_service: true,
        idle_timeout_secs: 60,
        max_crashes: 2,
    });

    daemon.start_initializing().unwrap();
    let s1 = daemon.record_crash("zygote exited unexpectedly");
    assert_eq!(s1, DaemonState::Stopped);
    assert_eq!(daemon.consecutive_crashes(), 1);
    assert!(!daemon.is_safe_mode());

    daemon.start_initializing().unwrap();
    let s2 = daemon.record_crash("surfaceflinger crashed");
    assert_eq!(s2, DaemonState::SafeMode);
    assert!(daemon.is_safe_mode());
    assert!(daemon.overlays_disabled());
    assert!(daemon.root_disabled());

    daemon.reset_safe_mode();
    assert_eq!(daemon.state(), &DaemonState::Stopped);
    assert!(!daemon.overlays_disabled());
    assert!(!daemon.root_disabled());
}

#[test]
fn minimal_distribution_spec_validates_retained_and_removal_candidates() {
    let spec = MinimalDistributionSpec::default();
    assert!(spec.validate().is_ok());
    assert!(spec
        .removal_candidates
        .contains(&"android_launcher".to_string()));
    assert!(spec
        .preserved_ui_activities
        .contains(&"auth_activities".to_string()));

    let mut missing_core = MinimalDistributionSpec::default();
    missing_core.retained_core_services.retain(|s| s != "zygote");
    let err = missing_core.validate().unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::ValidationError);

    let mut missing_dialog = MinimalDistributionSpec::default();
    missing_dialog
        .preserved_ui_activities
        .retain(|s| s != "auth_activities");
    assert_eq!(
        missing_dialog.validate().unwrap_err().exit_code(),
        ExitCode::ValidationError
    );

    let mut leaked_bloat = MinimalDistributionSpec::default();
    leaked_bloat
        .retained_core_services
        .push("android_launcher".to_string());
    assert_eq!(
        leaked_bloat.validate().unwrap_err().exit_code(),
        ExitCode::ValidationError
    );
}

#[test]
fn t5_c02_run_in_userns_drops_bounding_caps() {
    let out = run_in_userns(
        "/bin/sh",
        &["-c", "grep ^CapBnd: /proc/self/status"],
        &SandboxConfig::default(),
    )
    .expect("run_in_userns should succeed");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let hex_str = stdout
        .split_whitespace()
        .nth(1)
        .expect("CapBnd line should have hex mask");
    let bnd = u64::from_str_radix(hex_str, 16).expect("valid hex CapBnd");
    for &cap in &DROP_CAPABILITIES {
        assert_eq!(
            bnd & (1u64 << cap),
            0,
            "capability {} was NOT dropped from CapBnd ({:#x})",
            cap,
            bnd
        );
    }
}

#[test]
fn t5_c03_overlayfs_prevents_shell_injection_and_overflow() {
    let tmp = TempDir::new().unwrap();
    let payload = "x'; echo INJECTED >&2; true '";
    let res = execute_ephemeral_userns_overlay_test(
        tmp.path(),
        "a.txt",
        payload,
        "b.txt",
        "y'; touch /tmp/anr_should_not_exist; printf '",
    )
    .expect("positional argv should safely handle quotes without injection");
    assert_eq!(res.lower_read_content, payload);
    assert_eq!(
        res.upper_written_content,
        "y'; touch /tmp/anr_should_not_exist; printf '"
    );
    assert!(res.lower_untouched);
    assert!(!std::path::Path::new("/tmp/anr_should_not_exist").exists());

    let bad_spec = OverlaySpec {
        lowerdirs: vec![PathBuf::from("/tmp/l")],
        upperdir: PathBuf::from("/tmp/u"),
        workdir: PathBuf::from("/tmp/w"),
        merged: PathBuf::from("/tmp/m'; id; echo '"),
        backend: OverlayBackend::UserNsTmpfsOverlay,
    };
    assert!(bad_spec.mount_in_userns_script().is_err());

    let img = tmp.path().join("overflow.img");
    let err = runtime_core::overlayfs::create_sparse_ext4(&img, u64::MAX, None).unwrap_err();
    assert!(matches!(err, runtime_core::overlayfs::OverlayError::Validation { .. }));
}

#[test]
fn t5_m01_seccomp_masks_x32_syscall_bit() {
    assert!(runtime_core::sandbox::build_seccomp_bpf(&[-1]).is_err());

    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        if apply_no_new_privs().is_err() {
            unsafe { libc::_exit(10) };
        }
        if install_seccomp_filter(&BLOCKED_SYSCALLS_X86_64).is_err() {
            unsafe { libc::_exit(11) };
        }
        let x32_bpf = libc::SYS_bpf | 0x4000_0000;
        let rc = unsafe { libc::syscall(x32_bpf, 0, 0, 0) };
        let err = std::io::Error::last_os_error().raw_os_error();
        if rc != -1 || err != Some(libc::EPERM) {
            unsafe { libc::_exit(12) };
        }
        unsafe { libc::_exit(0) };
    } else {
        let mut status: libc::c_int = 0;
        let wait_rc = unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(wait_rc, pid);
        assert!(libc::WIFEXITED(status));
        assert_eq!(libc::WEXITSTATUS(status), 0);
    }
}

#[test]
fn t5_m04_daemon_begin_stopping_from_initializing() {
    let mut daemon = SharedRuntimeDaemon::new(DaemonConfig::default());
    daemon.start_initializing().unwrap();
    assert_eq!(*daemon.state(), DaemonState::Initializing);
    daemon.begin_stopping().unwrap();
    assert_eq!(*daemon.state(), DaemonState::Stopping);
    daemon.finish_stopping().unwrap();
    assert_eq!(*daemon.state(), DaemonState::Stopped);
}



#[test]
fn clean_boot_model_does_not_require_a_superuser_service() {
    assert!(!MinimalDistributionSpec::REQUIRED_CORE.contains(&"rootsvc"));
    let mut missing = MinimalDistributionSpec::default();
    missing.retained_core_services.retain(|c| c != "embedded_root_infrastructure");
    assert!(missing.validate().is_err());
    for require_root_service in [false,true] {
        let mut model=SharedRuntimeDaemon::new(DaemonConfig{require_root_service,..Default::default()});
        model.start_initializing().unwrap();
        for svc in CoreService::ALL {
            if svc!=CoreService::RootSvc {model.mark_service_ready(svc);}
        }
        assert_eq!(model.all_services_ready(),!require_root_service);
        if require_root_service {
            assert_eq!(model.missing_services(),vec![CoreService::RootSvc]);
            assert!(model.finish_initializing().is_err());
            model.mark_service_ready(CoreService::RootSvc);
        }
        model.finish_initializing().unwrap();
    }
}
