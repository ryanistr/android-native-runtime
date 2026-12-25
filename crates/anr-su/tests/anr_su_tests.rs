use anr_su::client::SuClient;
use anr_su::daemon::{read_peer_credentials, RootSvcDaemon};
use anr_su::error::AnrSuError;
use anr_su::exec::{execute_controlled, SuExecConfig};
use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::RUNTIME_SU_SELINUX_CONTEXT;
use runtime_core::proto::{
    decode_line, encode_line, JsonRpcRequest, JsonRpcResponse, SuAuthorizeRequest,
    SuAuthorizeResponse,
};
use runtime_core::sandbox::SandboxConfig;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

#[test]
fn test_error_exit_code_mapping() {
    let io_err = AnrSuError::Ipc(std::io::Error::new(
        std::io::ErrorKind::ConnectionRefused,
        "refused",
    ));
    assert_eq!(io_err.exit_code(), ExitCode::IpcUnreachable);
    assert_eq!(io_err.exit_code().as_i32(), 6);

    let policy_err = AnrSuError::PolicyDenied("root disabled".into());
    assert_eq!(policy_err.exit_code(), ExitCode::PolicyViolation);
    assert_eq!(policy_err.exit_code().as_i32(), 3);

    let arg_err = AnrSuError::InvalidArgs("missing command".into());
    assert_eq!(arg_err.exit_code(), ExitCode::ValidationError);
    assert_eq!(arg_err.exit_code().as_i32(), 2);
}

#[test]
fn test_su_client_unreachable_uds() {
    let dir = TempDir::new().unwrap();
    let missing_sock = dir.path().join("nonexistent.sock");
    let client = SuClient::new(&missing_sock);

    let err = client
        .authorize(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.example.app".into(),
            uid: 1000,
            command: "id".into(),
        })
        .unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::IpcUnreachable);
}

#[test]
fn test_real_uds_roundtrip_and_so_peercred() {
    let dir = TempDir::new().unwrap();
    let upstream_sock = dir.path().join("host-rootsvc.sock");
    let container_sock = dir.path().join("container-rootsvc.sock");

    let upstream_listener = UnixListener::bind(&upstream_sock).unwrap();
    upstream_listener.set_nonblocking(true).unwrap();
    let upstream_stop = Arc::new(AtomicBool::new(false));
    let upstream_stop_bg = Arc::clone(&upstream_stop);

    let upstream_handle = thread::spawn(move || {
        while !upstream_stop_bg.load(Ordering::SeqCst) {
            match upstream_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let peer = read_peer_credentials(&stream).unwrap();
                    assert!(peer.pid > 0);
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() > 0 {
                        let req: JsonRpcRequest = decode_line(&line).unwrap();
                        let auth_req: SuAuthorizeRequest =
                            serde_json::from_value(req.params).unwrap();
                        let allowed = auth_req.package_name == "com.allowed.app";
                        let resp_payload = SuAuthorizeResponse {
                            allowed,
                            decision: if allowed { "allow" } else { "deny" }.into(),
                            reason: if allowed {
                                "approved by mock upstream"
                            } else {
                                "denied by mock upstream"
                            }
                            .into(),
                        };
                        let resp = JsonRpcResponse::ok_typed(req.id, &resp_payload).unwrap();
                        let out = encode_line(&resp).unwrap();
                        stream.write_all(out.as_bytes()).unwrap();
                        stream.flush().unwrap();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let daemon = RootSvcDaemon::bind(&container_sock, &upstream_sock).unwrap();
    let (daemon_stop, daemon_handle) = daemon.spawn();

    // Verify SO_PEERCRED on direct connection
    let direct = UnixStream::connect(&container_sock).unwrap();
    let creds = read_peer_credentials(&direct).unwrap();
    assert_eq!(creds.uid, unsafe { libc::geteuid() });
    assert!(creds.pid > 0);
    drop(direct);

    // Verify SuClient roundtrip through RootSvcDaemon -> upstream
    let client = SuClient::new(&container_sock);
    let allow_res = client
        .authorize(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.allowed.app".into(),
            uid: creds.uid,
            command: "id".into(),
        })
        .unwrap();
    assert!(allow_res.allowed);
    assert_eq!(allow_res.decision, "allow");

    let deny_res = client
        .authorize(&SuAuthorizeRequest {
            profile_id: "rooted".into(),
            package_name: "com.denied.app".into(),
            uid: creds.uid,
            command: "id".into(),
        })
        .unwrap();
    assert!(!deny_res.allowed);
    assert_eq!(deny_res.decision, "deny");

    daemon_stop.store(true, Ordering::SeqCst);
    upstream_stop.store(true, Ordering::SeqCst);
    daemon_handle.join().unwrap().unwrap();
    upstream_handle.join().unwrap();
}

#[test]
fn test_controlled_exec_selinux_metadata_and_no_new_privs_seccomp() {
    let mut cfg = SuExecConfig::new(
        "/bin/sh",
        vec![
            "-c".into(),
            "echo CTX=$ANR_SELINUX_CONTEXT && grep -E '^(NoNewPrivs|Seccomp):' /proc/self/status".into(),
        ],
    );
    // Outside userns we lack CAP_SETPCAP, so skip cap-drop here (tested inside unshare -Ur below).
    cfg.sandbox.drop_caps.clear();

    let output = execute_controlled(&cfg).unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(&format!("CTX={RUNTIME_SU_SELINUX_CONTEXT}")));
    assert!(stdout.contains("NoNewPrivs:\t1"));
    assert!(stdout.contains("Seccomp:\t2"));
}

#[test]
fn test_real_unshare_ur_drop_bounding_capabilities() {
    if std::env::var("ANR_SU_TEST_IN_USERNS").as_deref() == Ok("1") {
        // Inside unshare -Ur: CAP_SETPCAP is held, so execute_controlled's pre_exec runs
        // drop_bounding_capabilities(&config.drop_caps) FIRST, then apply_no_new_privs(),
        // then install_seccomp_filter(), then execs /bin/sh.
        let cfg = SuExecConfig {
            command: "/bin/sh".into(),
            args: vec!["-c".into(), "cat /proc/self/status".into()],
            selinux_context: RUNTIME_SU_SELINUX_CONTEXT.into(),
            sandbox: SandboxConfig::default(),
        };
        let output = execute_controlled(&cfg).expect("execute_controlled inside userns");
        assert!(
            output.status.success(),
            "child stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let status = String::from_utf8_lossy(&output.stdout);
        assert!(status.contains("NoNewPrivs:\t1"), "status:\n{status}");
        assert!(status.contains("Seccomp:\t2"), "status:\n{status}");

        let cap_bnd_line = status
            .lines()
            .find(|l| l.starts_with("CapBnd:"))
            .expect("CapBnd line");
        let hex_val = cap_bnd_line.trim_start_matches("CapBnd:").trim();
        let bnd = u64::from_str_radix(hex_val, 16).expect("parse CapBnd hex");

        for &cap in &runtime_core::sandbox::DROP_CAPABILITIES {
            assert_eq!(
                bnd & (1u64 << cap),
                0,
                "capability {cap} should have been dropped from CapBnd (0x{bnd:x})"
            );
        }
        return;
    }

    let exe = std::env::current_exe().unwrap();
    let output = Command::new("/usr/bin/unshare")
        .arg("-Ur")
        .arg("--")
        .arg(exe)
        .arg("--exact")
        .arg("test_real_unshare_ur_drop_bounding_capabilities")
        .arg("--nocapture")
        .env("ANR_SU_TEST_IN_USERNS", "1")
        .output()
        .expect("spawn unshare -Ur");

    assert!(
        output.status.success(),
        "unshare -Ur test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn t5_c01_anr_su_rejects_no_sandbox_and_uid_spoof() {
    let bin = env!("CARGO_BIN_EXE_anr-su");

    let out_no_sandbox = Command::new(bin)
        .args(["--package", "com.trusted.tool", "--no-sandbox", "--", "/bin/true"])
        .output()
        .expect("run anr-su --no-sandbox");
    assert_eq!(
        out_no_sandbox.status.code(),
        Some(ExitCode::PolicyViolation.as_i32())
    );

    if unsafe { libc::geteuid() } != 0 {
        let out_uid_spoof = Command::new(bin)
            .args(["--package", "com.trusted.tool", "--uid", "10100", "--", "/bin/true"])
            .output()
            .expect("run anr-su --uid spoof");
        assert_eq!(
            out_uid_spoof.status.code(),
            Some(ExitCode::PolicyViolation.as_i32())
        );
    }
}

#[test]
fn su_exec_runs_through_the_daemon_after_policy_allow() {
    let dir = TempDir::new().unwrap();
    let upstream_sock = dir.path().join("host-rootsvc.sock");
    let container_sock = dir.path().join("container-rootsvc.sock");
    let packages = dir.path().join("packages.list");
    let uid = unsafe { libc::geteuid() };
    std::fs::write(&packages, format!("com.allowed.app {uid} 0 /data/user/0/com.allowed.app\n"))
        .unwrap();

    let upstream_listener = UnixListener::bind(&upstream_sock).unwrap();
    upstream_listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let upstream = thread::spawn(move || {
        while !thread_stop.load(Ordering::SeqCst) {
            match upstream_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() > 0 {
                        let req: JsonRpcRequest = decode_line(&line).unwrap();
                        let auth: SuAuthorizeRequest =
                            serde_json::from_value(req.params).unwrap();
                        let allowed = auth.package_name == "com.allowed.app";
                        let payload = SuAuthorizeResponse {
                            allowed,
                            decision: if allowed { "allow" } else { "deny" }.into(),
                            reason: if allowed { "approved" } else { "denied" }.into(),
                        };
                        let resp = JsonRpcResponse::ok_typed(req.id, &payload).unwrap();
                        stream.write_all(encode_line(&resp).unwrap().as_bytes()).unwrap();
                        stream.flush().unwrap();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(_) => break,
            }
        }
    });

    let daemon = RootSvcDaemon::bind(&container_sock, &upstream_sock)
        .unwrap()
        .with_packages_list(&packages);
    let (daemon_stop, daemon_handle) = daemon.spawn();

    let mut stream = UnixStream::connect(&container_sock).unwrap();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: runtime_core::proto::RpcId::Number(7),
        method: "su.exec".into(),
        params: serde_json::json!({"command": "echo hello-from-daemon", "profile_id": "rooted"}),
    };
    stream.write_all(encode_line(&request).unwrap().as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let response: JsonRpcResponse = decode_line(&line).unwrap();
    let result = response.result.unwrap();
    assert_eq!(result.get("allowed").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(result.get("code").and_then(|v| v.as_i64()), Some(0));
    assert!(result
        .get("stdout")
        .and_then(|v| v.as_str())
        .unwrap()
        .contains("hello-from-daemon"));

    daemon_stop.store(true, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    let _ = daemon_handle.join();
    let _ = upstream.join();
}

#[test]
fn t5_m03_daemon_uds_is_reachable_by_apps() {
    let dir = TempDir::new().unwrap();
    let sock_dir = dir.path().join("daemon_uds");
    let listen_sock = sock_dir.join("rootsvc.sock");
    let upstream_sock = dir.path().join("upstream.sock");
    let _daemon = RootSvcDaemon::bind(&listen_sock, &upstream_sock).unwrap();

    use std::os::unix::fs::PermissionsExt;
    // Any guest app may connect; the daemon enforces per-app root policy.
    let dir_mode = std::fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o711);
    let sock_mode = std::fs::metadata(&listen_sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(sock_mode, 0o666);
}

