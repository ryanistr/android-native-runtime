mod common;

use common::{write_zip, TestHarness};

#[test]
fn unprovisioned_android_never_reports_a_running_guest() {
    let h = TestHarness::new();
    for op in ["start", "restart", "supervise"] {
        assert_eq!(h.run_anr_json(&["runtime", op]).0, 5);
    }
    for op in ["stop", "status"] {
        let (code, status, _) = h.run_anr_json(&["runtime", op]);
        assert_eq!(code, 0);
        assert_eq!(status["running"], false);
        assert_eq!(status["available"], false);
        assert!(status["guest"].is_null());
    }
}

#[test]
fn cli_contracts_all_subcommands_and_exit_codes() {
    let h = TestHarness::new();

    // ExitCode::ValidationError = 2 on invalid args
    let (code, _, _) = h.run_anr_json(&["nonexistent"]);
    assert_eq!(code, 2);

    // ExitCode::IpcUnreachable = 6 when daemon is not running
    let (code, _, _) = h.run_anr_json(&[
        "root",
        "exec",
        "--package",
        "com.anr.test",
        "--",
        "/bin/echo",
        "hi",
    ]);
    assert_eq!(code, 6);

    // Profile list: default + rooted seeded idempotently
    let (code, profs, _) = h.run_anr_json(&["profile", "list"]);
    assert_eq!(code, 0);
    let arr = profs["profiles"].as_array().unwrap();
    assert!(arr
        .iter()
        .any(|p| p["id"] == "default" && p["active"] == true && p["root_enabled"] == false));
    assert!(arr
        .iter()
        .any(|p| p["id"] == "rooted" && p["root_enabled"] == true));

    assert_eq!(h.run_anr_json(&["root", "enable"]).0, 3);
    let (code, dis_val, _) = h.run_anr_json(&["root", "disable"]);
    assert_eq!(code, 0);
    assert_eq!(dis_val["root_enabled"], false);
    assert_eq!(dis_val["scope"], "host_policy");
    assert!(dis_val["android_root"]["active"].is_null());

    // Play Integrity spoofing is permitted for guest game compatibility
    let (code, spoof_val, _) = h.run_anr_json(&["runtime", "config", "--spoof-play-integrity"]);
    assert_eq!(code, 0);
    assert_eq!(spoof_val["spoof_play_integrity"], true);

    // Runtime config updates hardware settings
    let (code, cfg_val, _) = h.run_anr_json(&[
        "runtime",
        "config",
        "--gpu-backend",
        "vulkan",
        "--fps-limit",
        "120",
        "--cpu-cores",
        "8",
        "--memory-mb",
        "8192",
        "--resolution",
        "2560x1440",
        "--dpi",
        "420",
    ]);
    assert_eq!(code, 0);
    assert_eq!(cfg_val["fps_limit"], 120);
    assert_eq!(cfg_val["resolution"], "2560x1440");

    // Create custom profile and switch
    let (code, _, _) = h.run_anr_json(&[
        "profile",
        "create",
        "gaming-root",
        "--name",
        "Gaming Root",
        "--kind",
        "custom",
        "--root",
    ]);
    assert_eq!(code, 0);

    let (code, sw_val, _) = h.run_anr_json(&["profile", "switch", "gaming-root"]);
    assert_eq!(code, 0);
    assert_eq!(sw_val["active_profile"], "gaming-root");
    assert_eq!(sw_val["pending_restart"], true);

    // Start host policy daemon -> clears pending_restart
    let (code, start_val, _) = h.run_anr_json(&["policy-service", "start"]);
    assert_eq!(code, 0);
    assert_eq!(start_val["running"], true);
    assert_eq!(start_val["state"], "running");
    assert_eq!(start_val["pending_restart"], false);
    assert_eq!(start_val["safe_mode"], false);

    // Runtime status
    let (code, st_val, _) = h.run_anr_json(&["policy-service", "status"]);
    assert_eq!(code, 0);
    assert_eq!(st_val["running"], true);
    assert_eq!(st_val["scope"], "host_policy_service");
    let (code, android, _) = h.run_anr_json(&["runtime", "status"]);
    assert_eq!(code, 0);
    assert_eq!(android["running"], false);
    assert_eq!(android["scope"], "local_android");
    assert_eq!(st_val["root_enabled"], true);

    // Read-only runtime plan audits hardened BootPlan without touching host mounts
    let (code, plan_val, _) = h.run_anr_json(&["runtime", "plan"]);
    assert_eq!(code, 0);
    assert_eq!(plan_val["dry_run"], true);
    assert_eq!(plan_val["dry_run_validated"], true);
    assert_eq!(plan_val["namespace_flags"]["clone_newnet"], true);
    let ns_arr = plan_val["namespace_flags"]["flags"].as_array().unwrap();
    assert!(ns_arr.iter().any(|f| f == "CLONE_NEWNET"));
    let cmds = plan_val["boot_plan"]["mount_commands"].as_array().unwrap();
    assert!(cmds.iter().any(|c| {
        let s = c.as_str().unwrap_or("");
        s.starts_with("mount -t overlay overlay -o lowerdir=")
            && s.contains("upperdir=")
            && s.contains("workdir=")
            && s.ends_with("rootfs/system")
    }));
    assert!(cmds.iter().any(|c| {
        let s = c.as_str().unwrap_or("");
        s.starts_with("mount -t sysfs sysfs -o ro,nosuid,noexec,nodev ")
            && s.ends_with("rootfs/sys")
    }));
    assert!(cmds.iter().any(|c| {
        let s = c.as_str().unwrap_or("");
        s.starts_with("mount --bind /dev/binderfs/binder ") && s.ends_with("rootfs/dev/binder")
    }));
    let probes = plan_val["boot_plan"]["readiness_probe"]["processes"]
        .as_array()
        .unwrap();
    assert_eq!(probes.len(), 4);
    assert!(probes.iter().any(|p| p["name"] == "servicemanager"));
    assert!(probes.iter().any(|p| p["name"] == "zygote64"));
    assert!(probes.iter().any(|p| p["name"] == "system_server"));
    assert!(probes.iter().any(|p| p["name"] == "surfaceflinger"));

    // Root exec denied before policy allow -> ExitCode::PolicyViolation = 3
    let (code, _, _) = h.run_anr_json(&[
        "root",
        "exec",
        "--package",
        "com.anr.shelltest",
        "--",
        "/bin/echo",
        "denied",
    ]);
    assert_eq!(code, 3);

    // Policy approval never permits host command execution
    let (code, _, _) = h.run_anr_json(&[
        "root",
        "policy",
        "set",
        "com.anr.shelltest",
        "allow",
        "--uid",
        "10123",
    ]);
    assert_eq!(code, 0);

    let (code, _, _) = h.run_anr_json(&[
        "root",
        "exec",
        "--package",
        "com.anr.shelltest",
        "--uid",
        "10123",
        "--",
        "/bin/echo",
        "hello-anr-su",
    ]);
    assert_eq!(
        code, 3,
        "even an allowed policy cannot dispatch host commands"
    );

    // Root audit log recorded both deny and allow
    let (code, audit_val, _) = h.run_anr_json(&["root", "audit", "--limit", "10"]);
    assert_eq!(code, 0);
    assert!(audit_val["entries"].as_array().unwrap().len() >= 2);

    // Diag & Bench subcommands
    let (code, diag_val, _) = h.run_anr_json(&["diag"]);
    assert_eq!(code, 0);
    assert_eq!(diag_val["integrity_fixes_allowed"], true);
    assert!(diag_val["android_runtime"]["headless"].is_null());
    assert!(diag_val["android_runtime"]["art"].is_null());
    assert_eq!(diag_val["android_runtime"]["available"], false);
    assert!(diag_val["android_runtime"]["stripped_components"].is_null());
    assert!(diag_val["android_runtime"]["retained_components"].is_null());
    assert_eq!(
        diag_val["android_runtime"]["image_plan"]["architecture"],
        "x86_64"
    );
    assert_eq!(diag_val["fps_limit"], 120);

    let (code, bench_val, _) = h.run_anr_json(&["bench"]);
    assert_eq!(code, 0);
    assert!(bench_val["cold_jit_ms"].is_number());
    assert!(bench_val["frame_pacing_avg_fps"].is_number());

    // Snapshot create (includes top-level "id")
    let (code, snap_val, _) = h.run_anr_json(&[
        "snapshot",
        "create",
        "--kind",
        "manual",
        "--notes",
        "pre-bad-module",
    ]);
    assert_eq!(code, 0);
    let snap_id = snap_val["id"].as_str().unwrap().to_string();

    // Stop daemon, install module with failing post-fs-data.sh -> policy-service start triggers Safe Mode (exit 5)
    let (code, _, _) = h.run_anr_json(&["policy-service", "stop"]);
    assert_eq!(code, 0);

    let bad_mod = h.work_path("bad-hook-mod.zip");
    write_zip(
        &bad_mod,
        &[
            ("module.prop", b"id=bad-hook\nname=BadHook\nversion=1.0\nversionCode=1\nauthor=test\ndescription=fails boot\n"),
            ("post-fs-data.sh", b"exit 1\n"),
        ],
    );
    let (code, _, _) = h.run_anr_json(&["module", "install", bad_mod.to_str().unwrap()]);
    assert_eq!(code, 0);

    // A disabled policy must leave the failing hook dormant and retain its configuration.
    assert_eq!(h.run_anr_json(&["root", "disable"]).0, 0);
    assert_eq!(h.run_anr_json(&["policy-service", "start"]).0, 0);
    assert_eq!(h.run_anr_json(&["policy-service", "stop"]).0, 0);
    let (_, stored, _) = h.run_anr_json(&["module", "list"]);
    assert_eq!(stored["modules"][0]["id"], "bad-hook");
    assert_eq!(stored["modules"][0]["enabled"], true);
    let (_, off, _) = h.run_anr_json(&["root", "status"]);
    assert_eq!(off["root_enabled"], false);
    assert!(off["android_root"]["active"].is_null());
    assert_eq!(h.run_anr_json(&["root", "enable"]).0, 0);
    let (code, _, _) = h.run_anr_json(&["policy-service", "start"]);
    assert_eq!(code, 5);

    let (code, safe_status, _) = h.run_anr_json(&["policy-service", "status"]);
    assert_eq!(code, 0);
    assert_eq!(safe_status["safe_mode"], true);
    assert_eq!(safe_status["state"], "safe_mode");

    // Rollback to pre-bad-module snapshot clears safe_mode and disables bad-hook
    let (code, rb_val, _) = h.run_anr_json(&["snapshot", "rollback", &snap_id]);
    assert_eq!(code, 0);
    assert_eq!(rb_val["restored"], true);
    assert_eq!(rb_val["safe_mode"], false);

    // Runtime starts cleanly again after rollback
    let (code, restart_val, _) = h.run_anr_json(&["policy-service", "start"]);
    assert_eq!(code, 0);
    assert_eq!(restart_val["running"], true);
    assert_eq!(restart_val["safe_mode"], false);

    let (code, _, _) = h.run_anr_json(&["policy-service", "stop"]);
    assert_eq!(code, 0);
}
