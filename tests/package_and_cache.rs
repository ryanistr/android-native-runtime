mod common;

use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use common::{write_zip, TestHarness};
use std::fs;
use translation_cache::{CacheKeyParams, TranslationBackend, TranslationCacheStore};

fn seed_cache(h: &TestHarness, pkg: &str) {
    let layout = StorageLayout::new(h.data_home.join("android-native-runtime"));
    let db = StateDb::open(&layout.state_db_path()).unwrap();
    let cache = TranslationCacheStore::new(&db, &layout);
    assert_eq!(cache.stats().unwrap().entry_count, 0);
    let key = CacheKeyParams::new(
        pkg,
        "a".repeat(64),
        "arm64-v8a",
        TranslationBackend::HybridAot,
    );
    cache.put(&key, b"test artifact").unwrap();
    assert!(cache.get(&key).unwrap().is_some());
}

#[test]
fn split_apk_install_launch_cache_and_update_invalidation() {
    let h = TestHarness::new();
    let cert = b"ANR-RELEASE-CERT-DER";

    let base_v1 = h.work_path("game_base_v1.apk");
    let split_v1 = h.work_path("game_arm64_v1.apk");
    write_zip(
        &base_v1,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" android:versionCode="100" android:versionName="1.0.0"/>"#,
            ),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    write_zip(
        &split_v1,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" split="config.arm64_v8a" android:versionCode="100"/>"#,
            ),
            ("lib/arm64-v8a/libunity.so", b"UNITY-ARM64-V1"),
            ("META-INF/CERT.RSA", cert),
        ],
    );

    // 1. Install split APK bundle
    let (code, inst_val, _) = h.run_anr_json(&[
        "app",
        "install",
        base_v1.to_str().unwrap(),
        "--split",
        split_v1.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    assert_eq!(inst_val["record"]["package_name"], "com.anr.hsr");
    assert_eq!(inst_val["record"]["version_code"], 100);

    // Verify original APK bytes are preserved untouched
    let stored_base = h
        .data_home
        .join("android-native-runtime/applications/com.anr.hsr/apk/base.apk");
    assert_eq!(fs::read(&stored_base).unwrap(), fs::read(&base_v1).unwrap());

    // An imported APK alone cannot establish Android execution.
    let (code, result, _) = h.run_anr_json(&["app", "launch", "com.anr.hsr"]);
    assert_eq!(code, 6);
    assert_ne!(result["launched"], true);
    seed_cache(&h, "com.anr.hsr");

    // Verify translation_cache table has entry
    let layout = StorageLayout::new(h.data_home.join("android-native-runtime"));
    let db = StateDb::open(&layout.state_db_path()).unwrap();
    let stats_before = TranslationCacheStore::new(&db, &layout).stats().unwrap();
    assert_eq!(stats_before.entry_count, 1);
    drop(db);

    // 3. Update with unchanged native libs -> native_libs_changed=false, CLI still invalidates cache
    let base_v2 = h.work_path("game_base_v2.apk");
    write_zip(
        &base_v2,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" android:versionCode="101" android:versionName="1.0.1"/>"#,
            ),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    write_zip(
        &split_v1,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" split="config.arm64_v8a" android:versionCode="101"/>"#,
            ),
            ("lib/arm64-v8a/libunity.so", b"UNITY-ARM64-V1"),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    let (code, upd_same, _) = h.run_anr_json(&[
        "app",
        "update",
        base_v2.to_str().unwrap(),
        "--split",
        split_v1.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    assert_eq!(upd_same["native_libs_changed"], false);
    assert_eq!(upd_same["cache_invalidated"], false);

    // 4. Update with changed native libs -> cache invalidated
    let base_v3 = h.work_path("game_base_v3.apk");
    let split_v3 = h.work_path("game_arm64_v3.apk");
    write_zip(
        &base_v3,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" android:versionCode="102" android:versionName="1.0.2"/>"#,
            ),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    write_zip(
        &split_v3,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" split="config.arm64_v8a" android:versionCode="102"/>"#,
            ),
            ("lib/arm64-v8a/libunity.so", b"UNITY-ARM64-V3-UPDATED"),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    let (code, upd_changed, _) = h.run_anr_json(&[
        "app",
        "update",
        base_v3.to_str().unwrap(),
        "--split",
        split_v3.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    assert_eq!(upd_changed["native_libs_changed"], true);
    assert_eq!(upd_changed["cache_invalidated"], true);

    let db = StateDb::open(&layout.state_db_path()).unwrap();
    let stats_after = TranslationCacheStore::new(&db, &layout).stats().unwrap();
    assert_eq!(stats_after.entry_count, 0);
    drop(db);

    // 5. Tampered / mismatched signature APK update rejected with exit 3 (PolicyViolation)
    let tampered = h.work_path("game_tampered.apk");
    write_zip(
        &tampered,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.hsr" android:versionCode="103" android:versionName="1.0.3"/>"#,
            ),
            ("META-INF/CERT.RSA", b"TAMPERED-CERT"),
        ],
    );
    let (code, _, _) = h.run_anr_json(&["app", "update", tampered.to_str().unwrap()]);
    assert_eq!(code, 3);

    // A foreign profile cannot list or delete the package or its saves.
    let save = stored_base
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("data/save");
    fs::write(&save, b"keep").unwrap();
    assert_eq!(h.run_anr_json(&["profile", "switch", "rooted"]).0, 0);
    assert_eq!(
        h.run_anr_json(&["app", "list"]).1["apps"],
        serde_json::json!([])
    );
    assert_eq!(h.run_anr_json(&["app", "remove", "com.anr.hsr"]).0, 3);
    assert_eq!(fs::read(&save).unwrap(), b"keep");
    assert_eq!(h.run_anr_json(&["profile", "switch", "default"]).0, 0);
    // 6. List and remove
    let (code, list_val, _) = h.run_anr_json(&["app", "list"]);
    assert_eq!(code, 0);
    assert_eq!(list_val["apps"].as_array().unwrap().len(), 1);

    let (code, rem_val, _) = h.run_anr_json(&["app", "remove", "com.anr.hsr"]);
    assert_eq!(code, 0);
    assert_eq!(rem_val["removed"], true);
}

#[test]
fn adv_pm_01_incremental_cache_update() {
    let h = TestHarness::new();
    let cert = b"ANR-ADV-PM-01-CERT";

    let base_v1 = h.work_path("adv_base_v1.apk");
    let split_v1 = h.work_path("adv_split_v1.apk");
    write_zip(
        &base_v1,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.advpm01" android:versionCode="1" android:versionName="1.0.0"/>"#,
            ),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    write_zip(
        &split_v1,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.advpm01" split="config.arm64_v8a" android:versionCode="1"/>"#,
            ),
            ("lib/arm64-v8a/libgame.so", b"ELF-GAME-V1"),
            ("META-INF/CERT.RSA", cert),
        ],
    );

    let (code, _, _) = h.run_anr_json(&[
        "app",
        "install",
        base_v1.to_str().unwrap(),
        "--split",
        split_v1.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);

    seed_cache(&h, "com.anr.advpm01");

    let base_v2 = h.work_path("adv_base_v2.apk");
    write_zip(
        &base_v2,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.advpm01" android:versionCode="2" android:versionName="1.0.1"/>"#,
            ),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    write_zip(
        &split_v1,
        &[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.advpm01" split="config.arm64_v8a" android:versionCode="2"/>"#,
            ),
            ("lib/arm64-v8a/libgame.so", b"ELF-GAME-V1"),
            ("META-INF/CERT.RSA", cert),
        ],
    );
    let (code, upd_same, _) = h.run_anr_json(&[
        "app",
        "update",
        base_v2.to_str().unwrap(),
        "--split",
        split_v1.to_str().unwrap(),
        "--incremental-cache",
    ]);
    assert_eq!(code, 0);
    assert_eq!(upd_same["native_libs_changed"], false);
    assert_eq!(upd_same["cache_invalidated"], false);

    let layout = StorageLayout::new(h.data_home.join("android-native-runtime"));
    let db = StateDb::open(&layout.state_db_path()).unwrap();
    let stats = TranslationCacheStore::new(&db, &layout).stats().unwrap();
    assert_eq!(stats.entry_count, 1);
}

fn run_raw(h: &TestHarness, args: &[&str]) -> (i32, String, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_anr"))
        .args(args)
        .env("ANR_DATA_DIR", &h.data_home)
        .env("XDG_DATA_HOME", &h.data_home)
        .env("XDG_RUNTIME_DIR", &h.runtime_dir)
        .output()
        .expect("failed to execute anr");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn adv_cli_01_json_error_purity_and_unknown_flags() {
    let h = TestHarness::new();

    let (code, stdout, stderr) = run_raw(&h, &["--json"]);
    assert_eq!(code, 2);
    assert!(stdout.trim().is_empty());
    let val: serde_json::Value = serde_json::from_str(stderr.trim())
        .unwrap_or_else(|e| panic!("stderr is not pure JSON: {e}\nstderr={stderr}"));
    assert_eq!(val["exit_code"], 2);

    for args in [
        &["--json", "module", "list", "--bogus"][..],
        &["--json", "app", "list", "--bogus"][..],
        &["--json", "profile", "list", "--bogus"][..],
        &["--json", "snapshot", "list", "--bogus"][..],
        &["--json", "runtime", "status", "--bogus"][..],
        &["--json", "root", "status", "--bogus"][..],
        &["--json", "profile", "create", "--name", "foo"][..],
    ] {
        let (c, _, err) = run_raw(&h, args);
        assert_eq!(c, 2, "expected exit 2 for {:?}", args);
        let v: serde_json::Value = serde_json::from_str(err.trim())
            .unwrap_or_else(|e| panic!("stderr not JSON for {:?}: {e}\nstderr={err}", args));
        assert_eq!(v["exit_code"], 2);
    }
}

#[test]
fn adv_cli_02_runtime_config_rejects_invalid_params() {
    let h = TestHarness::new();
    for args in [
        &["--json", "runtime", "config", "--fps-limit", "0"][..],
        &["--json", "runtime", "config", "--fps-limit", "99999"][..],
        &["--json", "runtime", "config", "--cpu-cores", "0"][..],
        &["--json", "runtime", "config", "--memory-mb", "0"][..],
        &["--json", "runtime", "config", "--dpi", "10"][..],
        &["--json", "runtime", "config", "--resolution", "x"][..],
        &["--json", "runtime", "config", "--resolution", "abcxdef"][..],
        &["--json", "runtime", "config", "--gpu-backend", "bogus"][..],
    ] {
        let (c, _, err) = run_raw(&h, args);
        assert_eq!(c, 2, "expected exit 2 for {:?}", args);
        let v: serde_json::Value = serde_json::from_str(err.trim())
            .unwrap_or_else(|e| panic!("stderr not JSON for {:?}: {e}\nstderr={err}", args));
        assert_eq!(v["exit_code"], 2);
    }
}

#[test]
fn adv_cli_03_corrupt_state_db_returns_json_error() {
    let h = TestHarness::new();
    let db_path = h.data_home.join("state.db");
    fs::create_dir_all(&h.data_home).unwrap();
    fs::write(&db_path, b"not-sqlite").unwrap();

    let (code, _, stderr) = run_raw(&h, &["--json", "runtime", "status"]);
    assert_ne!(code, 0);
    let v: serde_json::Value = serde_json::from_str(stderr.trim())
        .unwrap_or_else(|e| panic!("stderr not JSON: {e}\nstderr={stderr}"));
    assert!(v["exit_code"].as_i64().unwrap_or(0) != 0);
}

#[test]
fn adv_pkg_01_packaging_metadata_and_script_hardening() {
    let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let control = fs::read_to_string(repo_root.join("packaging/deb/DEBIAN/control")).unwrap();
    assert!(control.contains("libegl1"), "control missing libegl1");
    assert!(
        control.contains("libxkbcommon0"),
        "control missing libxkbcommon0"
    );

    let build_dist = fs::read_to_string(repo_root.join("packaging/build-dist.sh")).unwrap();
    assert!(build_dist.contains("Installed-Size:"));
    assert!(build_dist.contains("desktop-file-validate"));
    assert!(build_dist.contains("dpkg-deb --info"));
    assert!(build_dist.contains("dpkg-deb --contents"));
    assert!(build_dist.contains("archive --format=tar.gz"));
    assert!(build_dist.contains("-o \"$SRC_TAR_OUT\" HEAD"));
    assert!(build_dist.contains("cargo build --locked"));
    assert!(!build_dist.contains("/home/"));
    assert!(build_dist.contains("SHA256SUMS"));

    let desktop_path = repo_root.join("packaging/anr-launcher.desktop");
    assert!(desktop_path.is_file());
    let status = std::process::Command::new("desktop-file-validate")
        .arg(&desktop_path)
        .status()
        .expect("install desktop-file-utils");
    assert!(status.success(), "desktop-file-validate failed");
}

#[test]
fn legacy_device_configuration_cannot_supply_an_execution_backend() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let h = TestHarness::new();
    let apk = h.work_path("example.apk");
    write_zip(&apk, &[
        ("AndroidManifest.xml", br#"<manifest package="org.example" android:versionCode="1" android:versionName="1"/>"#),
        ("META-INF/CERT.RSA", b"TEST-CERT"),
    ]);
    let (code, result, _) = h.run_anr_json(&["app", "install", apk.to_str().unwrap()]);
    assert_eq!(code, 0, "{result}");
    let root = h.data_home.join("android-native-runtime");
    fs::write(root.join("profiles/default/adb-serial"), "test-guest\n").unwrap();
    let adb = h.work_path("adb");
    let marker = h.work_path("external-access");
    fs::write(&adb, "#!/bin/sh\ntouch \"$MARKER\"\nexit 1\n").unwrap();
    fs::set_permissions(&adb, fs::Permissions::from_mode(0o700)).unwrap();
    for (args, code) in [
        (&["app", "launch", "org.example"][..], 6),
        (&["runtime", "start"], 5),
        (&["runtime", "status"], 0),
        (&["diag"], 0),
        (&["profile", "bind", "test-guest", "0"], 2),
        (&["profile", "accounts", "show"], 2),
    ] {
        let out = Command::new(TestHarness::anr_bin())
            .arg("--json")
            .args(args)
            .env_remove("ANR_DATA_DIR")
            .env("XDG_DATA_HOME", &h.data_home)
            .env("XDG_RUNTIME_DIR", &h.runtime_dir)
            .env("MARKER", &marker)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", adb.parent().unwrap().display()),
            )
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        assert!(
            !marker.exists(),
            "external device command attempted by {args:?}"
        );
        let response: serde_json::Value =
            serde_json::from_slice(if code == 0 { &out.stdout } else { &out.stderr }).unwrap();
        assert_ne!(response["launched"], true);
        assert_ne!(response["running"], true);
    }
    assert_eq!(h.run_anr_json(&["profile", "switch", "rooted"]).0, 0);
    assert_eq!(h.run_anr_json(&["app", "launch", "org.example"]).0, 3);
}

#[test]
fn pinned_filesystem_pair_is_atomic_and_never_implies_boot() {
    use translation_cache::sha256_hex;
    let h = TestHarness::new();
    let dir = h.work_path("source");
    fs::create_dir(&dir).unwrap();
    let system = dir.join("system.img");
    let vendor = dir.join("vendor.img");
    for path in [&system, &vendor] {
        fs::File::create(path).unwrap().set_len(4 << 20).unwrap();
        assert!(std::process::Command::new("mke2fs")
            .args(["-q", "-F", "-t", "ext4"])
            .arg(path)
            .status()
            .expect("install e2fsprogs")
            .success());
    }
    let manifest = |arch: &str| {
        let data=serde_json::to_vec(&serde_json::json!({"format":1,"arch":arch,"system_sha256":sha256_hex(&fs::read(&system).unwrap()),"vendor_sha256":sha256_hex(&fs::read(&vendor).unwrap())})).unwrap();
        fs::write(dir.join("manifest.json"), &data).unwrap();
        sha256_hex(&data)
    };
    let stage = |id: &str| {
        h.run_anr_json(&["runtime", "stage", dir.to_str().unwrap(), id])
            .0
    };
    let verify = |id: &str| h.run_anr_json(&["runtime", "verify", id]).0;
    assert_eq!(stage(&manifest("arm64")), 2);
    assert_eq!(stage("../bad"), 2);
    assert_eq!(stage(&"0".repeat(64)), 2);
    let id = manifest("x86_64");
    assert_eq!(stage(&id), 0);
    assert_eq!(stage(&id), 0);
    assert_eq!(verify(&id), 0);
    assert_eq!(h.run_anr_json(&["runtime", "start"]).0, 5);
    let root = h.data_home.join("android-native-runtime/runtime/images");
    fs::copy(&system, &vendor).unwrap();
    let next = manifest("x86_64");
    fs::copy(root.join(&id).join("vendor.img"), &vendor).unwrap();
    assert_eq!(stage(&next), 2);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert_eq!(verify(&id), 0);
    fs::remove_file(&vendor).unwrap();
    std::os::unix::fs::symlink(&system, &vendor).unwrap();
    assert_eq!(stage(&next), 2);
    let stored = root.join(&id).join("system.img");
    fs::remove_file(&stored).unwrap();
    fs::write(stored, b"broken").unwrap();
    assert_eq!(verify(&id), 2);
    assert_eq!(stage(&id), 2);
}
