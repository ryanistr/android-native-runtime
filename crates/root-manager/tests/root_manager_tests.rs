use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use application_storage::profile::{ProfileKind, ProfileManager};
use root_manager::config::RootRuntimeConfig;
use root_manager::diagnostics::{DetectionCategory, DiagnosticsEngine};
use root_manager::policy_store::{RootDecision, RootPolicyStore};
use root_manager::server::RootRpcServer;
use root_manager::service::RootManagerService;
use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::PolicyAction;
use runtime_core::proto::{
    decode_line, encode_line, DiagReportRequest, DiagReportResponse, JsonRpcRequest,
    JsonRpcResponse, ProfileListRequest, ProfileListResponse, ProfileSwitchRequest,
    ProfileSwitchResponse, RpcId, RpcMethod, RuntimeStatusRequest, RuntimeStatusResponse,
    SuAuthorizeRequest, SuAuthorizeResponse,
};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

fn setup_service() -> (TempDir, Arc<RootManagerService>) {
    let dir = TempDir::new().expect("tempdir");
    let layout = StorageLayout::new(dir.path());
    layout.ensure_initialized().expect("layout init");
    let db = StateDb::open(&layout.state_db_path()).expect("open state.db");
    let svc = Arc::new(RootManagerService::new(layout, db).expect("service init"));
    (dir, svc)
}

fn create_profile(svc: &RootManagerService, id: &str, name: &str, kind: ProfileKind, root: bool) {
    let mut db = svc.db().lock().unwrap();
    let mut pm = ProfileManager::new(&mut db, svc.layout());
    pm.create_profile(id, name, kind, root).unwrap();
}

#[test]
fn test_default_profile_starts_unrooted_and_can_be_toggled() {
    let (_dir, svc) = setup_service();
    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        assert!(!store.is_root_enabled("default").unwrap());
    }

    let resp = svc
        .authorize_su(&SuAuthorizeRequest {
            profile_id: "default".into(),
            package_name: "com.example.tool".into(),
            uid: 10001,
            command: "id".into(),
        })
        .unwrap();
    assert!(!resp.allowed);
    assert_eq!(resp.decision, "deny");

    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        assert!(store.set_profile_root_enabled("default", true).is_err());
        assert!(!store.is_root_enabled("default").unwrap());

        let rec = store
            .set_policy("default", "com.example.tool", 10001, RootDecision::Allow)
            .unwrap();
        assert_eq!(rec.decision, RootDecision::Allow);

        store.set_profile_root_enabled("default", false).unwrap();
        assert!(!store.is_root_enabled("default").unwrap());
    }
}

#[test]
fn test_rooted_and_custom_profile_policies() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);
    create_profile(&svc, "custom-1", "Custom 1", ProfileKind::Custom, false);

    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        assert!(store.is_root_enabled("rooted").unwrap());
        assert!(!store.is_root_enabled("custom-1").unwrap());

        // Enable root on custom profile
        store.set_profile_root_enabled("custom-1", true).unwrap();
        assert!(store.is_root_enabled("custom-1").unwrap());

        // Per-app policies are isolated per profile
        store
            .set_policy("rooted", "com.termux", 10042, RootDecision::Allow)
            .unwrap();
        store
            .set_policy("custom-1", "com.termux", 10042, RootDecision::Deny)
            .unwrap();

        let rooted_pol = store.get_policy("rooted", "com.termux").unwrap().unwrap();
        assert_eq!(rooted_pol.decision, RootDecision::Allow);
        let custom_pol = store.get_policy("custom-1", "com.termux").unwrap().unwrap();
        assert_eq!(custom_pol.decision, RootDecision::Deny);

        assert_eq!(store.list_policies("rooted").unwrap().len(), 1);
        assert!(store.remove_policy("custom-1", "com.termux").unwrap());
        assert!(store.list_policies("custom-1").unwrap().is_empty());
    }

    let allow_res = svc
        .authorize_su(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.termux".into(),
            uid: 10042,
            command: "whoami".into(),
        })
        .unwrap();
    assert!(allow_res.allowed);
    assert_eq!(allow_res.decision, "allow");
}

#[test]
fn test_prompt_broker_resolve_and_remember() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);

    let svc_bg = Arc::clone(&svc);
    let handle = thread::spawn(move || {
        svc_bg
            .authorize_su(&SuAuthorizeRequest {
                profile_id: "rooted".into(),
                package_name: "com.dev.inspector".into(),
                uid: 10123,
                command: "ls /data".into(),
            })
            .unwrap()
    });

    // Wait for prompt to appear
    let mut prompt_id = None;
    for _ in 0..50 {
        let pending = svc.prompt_broker().list_pending().unwrap();
        if let Some(p) = pending.first() {
            prompt_id = Some(p.request_id.clone());
            assert_eq!(p.package_name, "com.dev.inspector");
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let req_id = prompt_id.expect("pending prompt should be queued");
    assert!(svc
        .prompt_broker()
        .resolve(&req_id, RootDecision::Allow, true, None)
        .unwrap());

    let res = handle.join().unwrap();
    assert!(res.allowed);
    assert_eq!(res.decision, "allow");

    // Verify policy was persisted for future calls
    let db = svc.db().lock().unwrap();
    let store = RootPolicyStore::new(&db);
    let stored = store
        .get_policy("rooted", "com.dev.inspector")
        .unwrap()
        .expect("remembered policy should be saved");
    assert_eq!(stored.decision, RootDecision::Allow);
}

#[test]
fn test_prompt_broker_timeout_default_deny() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);
    svc.update_config(|c| {
        c.prompt_timeout_secs = 1;
        c.default_prompt_action = RootDecision::Prompt;
    })
    .unwrap();

    let res = svc
        .authorize_su(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.unanswered.app".into(),
            uid: 10999,
            command: "id".into(),
        })
        .unwrap();
    assert!(!res.allowed);
    assert_eq!(res.decision, "deny");
    assert!(res.reason.contains("timed out"));
}

#[test]
fn test_audit_logger_db_and_jsonl() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);
    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        store
            .set_policy("rooted", "com.audit.app", 10200, RootDecision::Allow)
            .unwrap();
    }

    svc.authorize_su(&SuAuthorizeRequest {
        profile_id: "rooted".into(),
        package_name: "com.audit.app".into(),
        uid: 10200,
        command: "cat /proc/version".into(),
    })
    .unwrap();

    let db = svc.db().lock().unwrap();
    let db_entries = svc
        .audit_logger()
        .query_recent(&db, Some("rooted"), 10)
        .unwrap();
    assert_eq!(db_entries.len(), 1);
    assert_eq!(db_entries[0].package_name, "com.audit.app");
    assert_eq!(db_entries[0].decision, "allow");

    let jsonl_entries = svc.audit_logger().read_jsonl().unwrap();
    assert_eq!(jsonl_entries.len(), 1);
    assert_eq!(jsonl_entries[0].command, "cat /proc/version");
}

#[test]
fn test_config_persistence_and_pending_restart() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);

    let switched = svc.switch_profile("rooted").unwrap();
    assert_eq!(switched.active_profile, "rooted");
    assert!(switched.pending_restart);

    let cfg_path = RootRuntimeConfig::default_path(svc.layout());
    let reloaded = RootRuntimeConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(reloaded.active_profile, "rooted");
    assert!(reloaded.pending_restart);
}

#[test]
fn test_safe_mode_blocks_root() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);
    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        store
            .set_policy("rooted", "com.termux", 10042, RootDecision::Allow)
            .unwrap();
    }

    svc.update_config(|c| {
        c.active_profile = "rooted".into();
        c.safe_mode = true;
    })
    .unwrap();

    let status = svc.runtime_status(None).unwrap();
    assert!(status.safe_mode);
    assert!(!status.root_enabled);
    assert_eq!(status.state, "SafeMode");

    let auth = svc
        .authorize_su(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.termux".into(),
            uid: 10042,
            command: "id".into(),
        })
        .unwrap();
    assert!(!auth.allowed);
    assert_eq!(auth.decision, "deny");
}

#[test]
fn test_diagnostics_gms_tee_integrity_and_policy_gate() {
    // AntiCheatPolicyGate must reject all spoofing / bypass actions with PolicyViolation
    for forbidden in [
        PolicyAction::IntegritySpoof,
        PolicyAction::AttestationFabrication,
        PolicyAction::AntiCheatBypass,
        PolicyAction::DrmBypass,
        PolicyAction::SignatureModification,
    ] {
        let err = DiagnosticsEngine::evaluate_policy_action(forbidden).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
    }
    DiagnosticsEngine::evaluate_policy_action(PolicyAction::AuthorizedDiagnostic).unwrap();

    // Unprovisioned GMS + unrooted
    let unprov = DiagnosticsEngine::generate_report("default", false, None).unwrap();
    assert!(!unprov.gms.play_services_present);
    assert!(unprov.gms.shared_across_apps);
    assert!(unprov.gms.zero_proprietary_binaries_in_repo);
    assert!(unprov.gms.zero_spoofing);
    assert_eq!(unprov.gms.components.len(), 6);
    assert!(!unprov.integrity.meets_basic_integrity);
    assert!(!unprov.integrity.meets_strong_integrity);

    // Mock external GMS directory
    let gms_dir = TempDir::new().unwrap();
    for comp in [
        "com.google.android.gms",
        "com.android.vending",
        "com.google.android.gsf",
        "AccountManager",
        "DroidGuard",
        "com.google.android.webview",
    ] {
        fs::create_dir_all(gms_dir.path().join(comp)).unwrap();
    }

    let prov_unrooted =
        DiagnosticsEngine::generate_report("default", false, Some(gms_dir.path())).unwrap();
    assert!(prov_unrooted.gms.play_services_present);
    assert!(prov_unrooted.gms.play_store_present);
    assert!(prov_unrooted.gms.gsf_present);
    assert!(prov_unrooted.gms.account_manager_present);
    assert!(prov_unrooted.gms.droidguard_present);
    assert!(prov_unrooted.gms.webview_present);
    assert!(prov_unrooted.integrity.meets_basic_integrity);
    assert!(!prov_unrooted.integrity.meets_strong_integrity);

    let prov_rooted =
        DiagnosticsEngine::generate_report("rooted", true, Some(gms_dir.path())).unwrap();
    assert!(!prov_rooted.integrity.meets_basic_integrity);
    assert!(prov_rooted
        .indicators
        .iter()
        .any(|i| i.category == DetectionCategory::RootIndicator && i.detected));
    assert!(!prov_rooted.anti_cheat_blockers.is_empty());
}

#[test]
fn test_uds_server_0600_permissions_and_jsonrpc_roundtrip() {
    let (dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);
    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        store
            .set_policy("rooted", "com.rpc.client", 10300, RootDecision::Allow)
            .unwrap();
    }

    let sock_path = dir.path().join("rootsvc.sock");
    let server = RootRpcServer::bind(&sock_path, Arc::clone(&svc)).unwrap();

    let mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let (shutdown, handle) = server.spawn();

    let mut stream = UnixStream::connect(&sock_path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    let mut call = |method: RpcMethod, params: serde_json::Value| -> JsonRpcResponse {
        let req = JsonRpcRequest::new(RpcId::Number(1), method, params);
        let line = encode_line(&req).unwrap();
        stream.write_all(line.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).unwrap();
        decode_line(&resp_line).unwrap()
    };

    // 1. runtime.status
    let r1 = call(
        RpcMethod::RuntimeStatus,
        serde_json::to_value(RuntimeStatusRequest::default()).unwrap(),
    );
    let status: RuntimeStatusResponse = serde_json::from_value(r1.result.unwrap()).unwrap();
    assert_eq!(status.active_profile, "default");

    // 2. profile.list
    let r2 = call(
        RpcMethod::ProfileList,
        serde_json::to_value(ProfileListRequest::default()).unwrap(),
    );
    let plist: ProfileListResponse = serde_json::from_value(r2.result.unwrap()).unwrap();
    assert_eq!(plist.profiles.len(), 2);

    // 3. profile.switch
    let r3 = call(
        RpcMethod::ProfileSwitch,
        serde_json::to_value(ProfileSwitchRequest {
            profile_id: "rooted".into(),
        })
        .unwrap(),
    );
    let pswitch: ProfileSwitchResponse = serde_json::from_value(r3.result.unwrap()).unwrap();
    assert_eq!(pswitch.active_profile, "rooted");
    assert!(pswitch.pending_restart);

    // 4. diag.report
    let r4 = call(
        RpcMethod::DiagReport,
        serde_json::to_value(DiagReportRequest {
            profile_id: Some("rooted".into()),
        })
        .unwrap(),
    );
    let diag: DiagReportResponse = serde_json::from_value(r4.result.unwrap()).unwrap();
    assert!(diag.root_enabled);
    assert!(!diag.strong_integrity_possible);

    // 5. su.authorize
    let r5 = call(
        RpcMethod::SuAuthorize,
        serde_json::to_value(SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.rpc.client".into(),
            uid: 10300,
            command: "id".into(),
        })
        .unwrap(),
    );
    let auth: SuAuthorizeResponse = serde_json::from_value(r5.result.unwrap()).unwrap();
    assert!(auth.allowed);

    drop(stream);
    shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().unwrap().unwrap();
}

#[test]
fn t5_c01_uid_package_mismatch_rejected() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);
    {
        let db = svc.db().lock().unwrap();
        let store = RootPolicyStore::new(&db);
        store
            .set_policy("rooted", "com.trusted.tool", 10100, RootDecision::Allow)
            .unwrap();
        store
            .set_policy("rooted", "com.evil.app", 10200, RootDecision::Deny)
            .unwrap();
    }

    // Spoofed UID 10200 claiming package com.trusted.tool (policy UID 10100) must be denied
    let res = svc
        .authorize_su(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.trusted.tool".into(),
            uid: 10200,
            command: "id".into(),
        })
        .unwrap();
    assert!(!res.allowed);
    assert_eq!(res.decision, "deny");
    assert!(res.reason.contains("does not match policy UID"));
}

#[test]
fn t5_s01_uds_server_rejects_oversized_frame_without_oom() {
    let (dir, svc) = setup_service();
    let sock_path = dir.path().join("ipc").join("rootsvc.sock");
    let server = RootRpcServer::bind(&sock_path, Arc::clone(&svc)).unwrap();
    let (shutdown, handle) = server.spawn();

    // Send >1 MiB without newline
    let mut bad_stream = UnixStream::connect(&sock_path).unwrap();
    bad_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = vec![b' '; 1024 * 1024 + 64];
    let _ = bad_stream.write_all(&payload);
    let _ = bad_stream.flush();

    let mut bad_reader = BufReader::new(bad_stream);
    let mut err_line = String::new();
    let n = bad_reader.read_line(&mut err_line).unwrap();
    assert!(n > 0);
    let err_resp: JsonRpcResponse = decode_line(&err_line).unwrap();
    assert_eq!(err_resp.error.unwrap().code, -32600);

    // Server must remain responsive to subsequent valid requests
    let mut good_stream = UnixStream::connect(&sock_path).unwrap();
    good_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let req = JsonRpcRequest::new(
        RpcId::Number(1),
        RpcMethod::RuntimeStatus,
        serde_json::json!({}),
    );
    good_stream
        .write_all(encode_line(&req).unwrap().as_bytes())
        .unwrap();
    good_stream.flush().unwrap();
    let mut ok_line = String::new();
    BufReader::new(good_stream).read_line(&mut ok_line).unwrap();
    let ok_resp: JsonRpcResponse = decode_line(&ok_line).unwrap();
    assert!(ok_resp.error.is_none());

    shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().unwrap().unwrap();
}

#[test]
fn t5_s02_prompt_toctou_and_duration_max_no_panic() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "rooted", "Rooted Dev", ProfileKind::Rooted, true);

    // 1. Duration::MAX must not panic
    let res_instant = svc.prompt_broker().request_and_wait(
        "rooted",
        "com.max.timeout",
        10100,
        "id",
        Duration::from_millis(10),
    );
    assert!(!res_instant.unwrap().decision.eq(&RootDecision::Allow));

    let broker = svc.prompt_broker().clone();
    let t_max = thread::spawn(move || {
        let _ = broker.request_and_wait("rooted", "com.max.dur", 10101, "id", Duration::MAX);
    });
    // Resolve the Duration::MAX prompt immediately
    let mut max_id = None;
    for _ in 0..50 {
        if let Some(p) = svc.prompt_broker().list_pending().unwrap().first() {
            max_id = Some(p.request_id.clone());
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    svc.prompt_broker()
        .resolve(&max_id.unwrap(), RootDecision::Deny, false, None)
        .unwrap();
    t_max.join().unwrap();

    // 2. TOCTOU: activate safe_mode while prompt is pending, then resolve Allow -> must Deny
    let svc_bg = Arc::clone(&svc);
    let h = thread::spawn(move || {
        svc_bg
            .authorize_su(&SuAuthorizeRequest {
                profile_id: "rooted".into(),
                package_name: "com.toctou.app".into(),
                uid: 10102,
                command: "id".into(),
            })
            .unwrap()
    });

    let mut prompt_id = None;
    for _ in 0..50 {
        if let Some(p) = svc.prompt_broker().list_pending().unwrap().first() {
            prompt_id = Some(p.request_id.clone());
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let pid = prompt_id.expect("pending prompt");
    svc.update_config(|c| c.safe_mode = true).unwrap();
    svc.prompt_broker()
        .resolve(&pid, RootDecision::Allow, true, None)
        .unwrap();

    let auth = h.join().unwrap();
    assert!(!auth.allowed);
    assert_eq!(auth.decision, "deny");
    assert!(auth.reason.contains("safe mode"));
}

#[test]
fn t5_s03_concurrent_switch_profile_and_config_save_atomic() {
    let (_dir, svc) = setup_service();
    create_profile(&svc, "p1", "P1", ProfileKind::Rooted, true);
    create_profile(&svc, "p2", "P2", ProfileKind::Custom, false);

    let mut handles = Vec::new();
    for i in 0..8 {
        let svc_c = Arc::clone(&svc);
        handles.push(thread::spawn(move || {
            for j in 0..10 {
                let target = if (i + j) % 2 == 0 { "p1" } else { "p2" };
                svc_c.switch_profile(target).unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let cfg_path = RootRuntimeConfig::default_path(svc.layout());
    let reloaded = RootRuntimeConfig::load_or_default(&cfg_path).unwrap();
    let db = svc.db().lock().unwrap();
    let active_in_db: String = db
        .conn()
        .query_row("SELECT id FROM profiles WHERE active = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(active_in_db, reloaded.active_profile);
}

#[test]
fn t5_m02_malformed_params_return_invalid_params() {
    let (_dir, svc) = setup_service();
    for method in [RpcMethod::RuntimeStatus, RpcMethod::DiagReport] {
        let req = JsonRpcRequest::new(
            RpcId::Number(99),
            method,
            serde_json::json!({ "profile_id": 12345 }),
        );
        let resp = svc.handle_rpc(&req);
        let err = resp.error.expect("malformed params must return error");
        assert_eq!(err.code, -32602);
    }
}

#[test]
fn t5_m03_uds_parent_dir_is_0700() {
    let (dir, svc) = setup_service();
    let sock_dir = dir.path().join("private_uds");
    let sock_path = sock_dir.join("rootsvc.sock");
    let _server = RootRpcServer::bind(&sock_path, Arc::clone(&svc)).unwrap();
    let dir_mode = fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
    let sock_mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(sock_mode, 0o600);
}

