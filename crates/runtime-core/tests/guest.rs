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
        "1:100001:65434",
        "99000:165435:100",
        "1:200001:65434",
        "99000:265435:100",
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


#[test]
fn display_protocol_rejects_invalid_packages_and_dimensions() {
    use runtime_core::guest::display::{
        frame_len, start_display, valid_component, valid_dimensions, valid_package, DisplayError,
        MAX_FRAME_BYTES,
    };
    assert!(valid_package("com.example.game"));
    assert!(valid_package("a.b_c"));
    for bad in ["", "single", ".com", "com.", "com..x", "1com.x", "com.x-y", "com.x/y", "com.x;"] {
        assert!(!valid_package(bad), "{bad}");
    }
    assert!(valid_component("com.example", "com.example/.Main"));
    assert!(valid_component("com.example", "com.example/Main$Inner"));
    assert!(!valid_component("com.example", "other.example/Main"));
    assert!(!valid_component("com.example", "com.example/Main;id"));
    assert!(valid_dimensions(128, 4096));
    assert!(!valid_dimensions(127, 600));
    assert!(!valid_dimensions(800, 4097));
    assert_eq!(frame_len(128, 128, 512), Some(127 * 512 + 512));
    assert_eq!(frame_len(128, 128, 511), None);
    assert_eq!(frame_len(128, 128, 16385), None);
    assert_eq!(frame_len(4096, 4096, 16384), Some(67_108_864));
    assert!(frame_len(4096, 4096, 16384).unwrap() < MAX_FRAME_BYTES);
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        start_display(dir.path(), "com.example", 800, 600),
        Err(DisplayError::Unavailable)
    ));
    assert!(matches!(
        start_display(dir.path(), "../bad", 800, 600),
        Err(DisplayError::Rejected(_))
    ));
}

#[test]
fn display_client_roundtrips_guest_socket_responses() {
    use runtime_core::guest::display::{list_displays, start_display, stop_display, DisplayError};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("guest.sock")).unwrap();
    let server = std::thread::spawn(move || {
        let expected = [
            r#"{"ok":true,"display":{"session":"1","package":"com.example","display":2,"socket":"/run/s.sock","activity":"com.example/.Main"}}"#,
            r#"{"ok":true}"#,
            r#"{"ok":true,"displays":[]}"#,
            r#"{"ok":false,"error":"package already has an active display: com.example"}"#,
        ];
        for body in expected {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            stream.read_to_string(&mut request).unwrap();
            assert!(request.ends_with('\n'));
            stream.write_all(body.as_bytes()).unwrap();
        }
    });
    let session = start_display(dir.path(), "com.example", 640, 480).unwrap();
    assert_eq!(session.display, 2);
    assert_eq!(session.activity, "com.example/.Main");
    assert!(stop_display(dir.path(), "1").unwrap());
    assert!(list_displays(dir.path()).unwrap().is_empty());
    assert!(matches!(
        start_display(dir.path(), "com.example", 640, 480),
        Err(DisplayError::Rejected(message)) if message.contains("already has")
    ));
    server.join().unwrap();
}
