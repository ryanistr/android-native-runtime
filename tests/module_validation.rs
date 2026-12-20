mod common;

use common::{build_zip_with_modes, write_zip, TestHarness};
use std::fs;

#[test]
fn busybox_ndk_module_lifecycle_and_rejections() {
    let h = TestHarness::new();

    // Switch to rooted profile so modules can be tested on rooted profile too
    let (code, _, _) = h.run_anr_json(&["profile", "switch", "rooted"]);
    assert_eq!(code, 0);

    // 1. Valid BusyBox NDK-style module lifecycle
    let busybox_zip = h.work_path("busybox-ndk.zip");
    write_zip(
        &busybox_zip,
        &[
            (
                "module.prop",
                b"id=busybox-ndk\nname=BusyBox for Android NDK\nversion=v1.36.1\nversionCode=1361\nauthor=osm0sis\ndescription=Clean-room BusyBox NDK test module\n",
            ),
            ("system/xbin/busybox", b"#!/bin/sh\necho busybox\n"),
            ("system.prop", b"anr.busybox.installed=1\n"),
            ("customize.sh", b"echo 'installing busybox-ndk'\n"),
            ("post-fs-data.sh", b"echo 'post-fs-data busybox-ndk'\n"),
            ("service.sh", b"echo 'service busybox-ndk'\n"),
            ("uninstall.sh", b"echo 'uninstalling busybox-ndk'\n"),
        ],
    );

    let (code, val, _) = h.run_anr_json(&["module", "install", busybox_zip.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(val["module"]["id"], "busybox-ndk");
    assert_eq!(val["pending_restart"], true);

    let (code, list_val, _) = h.run_anr_json(&["module", "list"]);
    assert_eq!(code, 0);
    assert_eq!(list_val["modules"].as_array().unwrap().len(), 1);

    let (code, dis_val, _) = h.run_anr_json(&["module", "disable", "busybox-ndk"]);
    assert_eq!(code, 0);
    assert_eq!(dis_val["module"]["enabled"], false);
    assert_eq!(dis_val["pending_restart"], true);

    let (code, en_val, _) = h.run_anr_json(&["module", "enable", "busybox-ndk"]);
    assert_eq!(code, 0);
    assert_eq!(en_val["module"]["enabled"], true);

    // Scripted mutations fail closed when policy is disabled, without deleting the module.
    assert_eq!(h.run_anr_json(&["root","disable"]).0,0);
    assert_eq!(h.run_anr_json(&["module","install",busybox_zip.to_str().unwrap()]).0,3);
    assert_eq!(h.run_anr_json(&["module","remove","busybox-ndk"]).0,3);
    assert_eq!(h.run_anr_json(&["module","list"]).1["modules"][0]["enabled"],true);
    assert_eq!(h.run_anr_json(&["root","enable"]).0,0);
    // 2. Reject path traversal (../) -> ExitCode::PolicyViolation = 3
    let traversal_zip = h.work_path("traversal.zip");
    write_zip(
        &traversal_zip,
        &[
            ("module.prop", b"id=evil\nname=Evil\nversion=1.0\nversionCode=1\nauthor=a\ndescription=d\n"),
            ("../escape.txt", b"pwn"),
        ],
    );
    let (code, _, _) = h.run_anr_json(&["module", "install", traversal_zip.to_str().unwrap()]);
    assert_eq!(code, 3);

    // 3. Reject absolute path (/etc/passwd) -> ExitCode::PolicyViolation = 3
    let abs_zip = h.work_path("abs.zip");
    write_zip(
        &abs_zip,
        &[
            ("module.prop", b"id=abs\nname=Abs\nversion=1.0\nversionCode=1\nauthor=a\ndescription=d\n"),
            ("/etc/passwd", b"root:x:0:0"),
        ],
    );
    let (code, _, _) = h.run_anr_json(&["module", "install", abs_zip.to_str().unwrap()]);
    assert_eq!(code, 3);

    // 4. Reject symlink entry -> ExitCode::PolicyViolation = 3
    let symlink_zip = h.work_path("symlink.zip");
    let sym_bytes = build_zip_with_modes(&[
        ("module.prop", b"id=sym\nname=Sym\nversion=1.0\nversionCode=1\nauthor=a\ndescription=d\n", 0o100644),
        ("system/bin/link", b"/etc/shadow", 0o120777),
    ]);
    fs::write(&symlink_zip, sym_bytes).unwrap();
    let (code, _, _) = h.run_anr_json(&["module", "install", symlink_zip.to_str().unwrap()]);
    assert_eq!(code, 3);

    // 5. Reject malformed module.prop -> ExitCode::ValidationError = 2
    let malformed_zip = h.work_path("malformed.zip");
    write_zip(&malformed_zip, &[("module.prop", b"not_a_valid_key_value_line\n")]);
    let (code, _, _) = h.run_anr_json(&["module", "install", malformed_zip.to_str().unwrap()]);
    assert_eq!(code, 2);

    // 6. Reject system/ file collision -> ExitCode::DependencyOrCollision = 4
    let collision_zip = h.work_path("collision.zip");
    write_zip(
        &collision_zip,
        &[
            ("module.prop", b"id=colliding-mod\nname=Colliding\nversion=1.0\nversionCode=1\nauthor=a\ndescription=d\n"),
            ("system/xbin/busybox", b"duplicate"),
        ],
    );
    let (code, _, _) = h.run_anr_json(&["module", "install", collision_zip.to_str().unwrap()]);
    assert_eq!(code, 4);

    // 7. Reject unmet dependency -> ExitCode::DependencyOrCollision = 4
    let unmet_dep_zip = h.work_path("unmet-dep.zip");
    write_zip(
        &unmet_dep_zip,
        &[(
            "module.prop",
            b"id=needs-missing\nname=NeedsMissing\nversion=1.0\nversionCode=1\nauthor=a\ndescription=d\ndependencies=nonexistent-mod\n",
        )],
    );
    let (code, _, _) = h.run_anr_json(&["module", "install", unmet_dep_zip.to_str().unwrap()]);
    assert_eq!(code, 4);

    // 8. Remove BusyBox module cleanly
    let (code, rem_val, _) = h.run_anr_json(&["module", "remove", "busybox-ndk"]);
    assert_eq!(code, 0);
    assert_eq!(rem_val["removed"], true);
}
