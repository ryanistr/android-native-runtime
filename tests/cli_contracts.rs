mod common;

use common::{write_zip, TestHarness};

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
    assert!(arr.iter().any(|p| p["id"] == "default" && p["active"] == true && p["root_enabled"] == false));
    assert!(arr.iter().any(|p| p["id"] == "rooted" && p["root_enabled"] == true));

    // Explicit root enable/disable on default profile succeeds (initializes with root_enabled = false)
    let (code, en_val, _) = h.run_anr_json(&["root", "enable"]);
    assert_eq!(code, 0);
    assert_eq!(en_val["root_enabled"], true);
    let (code, dis_val, _) = h.run_anr_json(&["root", "disable"]);
    assert_eq!(code, 0);
    assert_eq!(dis_val["root_enabled"], false);

    // ExitCode::PolicyViolation = 3 on --spoof-play-integrity
    let (code, _, _) = h.run_anr_json(&["runtime", "config", "--spoof-play-integrity"]);
    assert_eq!(code, 3);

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

    // Start runtime daemon -> clears pending_restart
    let (code, start_val, _) = h.run_anr_json(&["runtime", "start"]);
    assert_eq!(code, 0);
    assert_eq!(start_val["running"], true);
    assert_eq!(start_val["state"], "running");
    assert_eq!(start_val["pending_restart"], false);
    assert_eq!(start_val["safe_mode"], false);

    // Runtime status
    let (code, st_val, _) = h.run_anr_json(&["runtime", "status"]);
    assert_eq!(code, 0);
    assert_eq!(st_val["running"], true);
    assert_eq!(st_val["root_enabled"], true);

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

    // Set root policy to allow, then exec succeeds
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

    let (code, exec_val, _) = h.run_anr_json(&[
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
    assert_eq!(code, 0);
    assert_eq!(exec_val["allowed"], true);
    assert!(exec_val["stdout"].as_str().unwrap().contains("hello-anr-su"));

    // Root audit log recorded both deny and allow
    let (code, audit_val, _) = h.run_anr_json(&["root", "audit", "--limit", "10"]);
    assert_eq!(code, 0);
    assert!(audit_val["entries"].as_array().unwrap().len() >= 2);

    // Diag & Bench subcommands
    let (code, diag_val, _) = h.run_anr_json(&["diag"]);
    assert_eq!(code, 0);
    assert_eq!(diag_val["policy_gate_enforced"], true);
    assert_eq!(diag_val["android_runtime"]["headless"], true);
    assert_eq!(diag_val["android_runtime"]["art"], true);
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

    // Stop daemon, install module with failing post-fs-data.sh -> runtime start triggers Safe Mode (exit 5)
    let (code, _, _) = h.run_anr_json(&["runtime", "stop"]);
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

    let (code, _, _) = h.run_anr_json(&["runtime", "start"]);
    assert_eq!(code, 5);

    let (code, safe_status, _) = h.run_anr_json(&["runtime", "status"]);
    assert_eq!(code, 0);
    assert_eq!(safe_status["safe_mode"], true);
    assert_eq!(safe_status["state"], "safe_mode");

    // Rollback to pre-bad-module snapshot clears safe_mode and disables bad-hook
    let (code, rb_val, _) = h.run_anr_json(&["snapshot", "rollback", &snap_id]);
    assert_eq!(code, 0);
    assert_eq!(rb_val["restored"], true);
    assert_eq!(rb_val["safe_mode"], false);

    // Runtime starts cleanly again after rollback
    let (code, restart_val, _) = h.run_anr_json(&["runtime", "start"]);
    assert_eq!(code, 0);
    assert_eq!(restart_val["running"], true);
    assert_eq!(restart_val["safe_mode"], false);

    let (code, _, _) = h.run_anr_json(&["runtime", "stop"]);
    assert_eq!(code, 0);
}
