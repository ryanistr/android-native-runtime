mod common;

use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use common::{write_zip, TestHarness};
use std::fs;
use translation_cache::TranslationCacheStore;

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

    // 2. Launch populates translation_cache via HybridTranslator
    let (code, launch1, _) = h.run_anr_json(&["app", "launch", "com.anr.hsr"]);
    assert_eq!(code, 0);
    assert_eq!(launch1["launched"], true);
    assert_eq!(launch1["cache_hit"], false);

    // Second launch hits the warm cache
    let (code, launch2, _) = h.run_anr_json(&["app", "launch", "com.anr.hsr"]);
    assert_eq!(code, 0);
    assert_eq!(launch2["cache_hit"], true);
    assert_eq!(launch2["cache_key"], launch1["cache_key"]);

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
    let (code, upd_same, _) = h.run_anr_json(&[
        "app",
        "update",
        base_v2.to_str().unwrap(),
        "--split",
        split_v1.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    assert_eq!(upd_same["native_libs_changed"], false);
    assert_eq!(upd_same["cache_invalidated"], true);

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

    // 6. List and remove
    let (code, list_val, _) = h.run_anr_json(&["app", "list"]);
    assert_eq!(code, 0);
    assert_eq!(list_val["apps"].as_array().unwrap().len(), 1);

    let (code, rem_val, _) = h.run_anr_json(&["app", "remove", "com.anr.hsr"]);
    assert_eq!(code, 0);
    assert_eq!(rem_val["removed"], true);
}
