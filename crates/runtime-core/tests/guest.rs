use runtime_core::guest::{namespace_args, request};

#[test]
fn isolated_netd_uid_endpoint_and_no_host_root() {
    let args = namespace_args(1000, 1000, 100000, 200000).unwrap();
    for required in [
        "--net",
        "--mount",
        "--pid",
        "--user",
        "--kill-child",
        "0:1000:1",
        "2147483647:165535:1",
        "1:200001:65535",
    ] {
        assert!(args.iter().any(|a| a == required), "{required}");
    }
    assert!(namespace_args(0, 0, 100000, 200000).is_err());
    assert!(namespace_args(1000, 1000, u32::MAX, 200000).is_err());
}

#[test]
fn stale_socket_does_not_authorize_pid_signalling() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("guest.sock");
    drop(std::os::unix::net::UnixListener::bind(socket).unwrap());
    assert!(request(dir.path(), true).unwrap().is_none());
}
