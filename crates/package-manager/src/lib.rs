pub mod apk;
pub mod error;
pub mod manager;
pub mod pms_sync;
pub mod signature;
pub mod updates;

pub use apk::{parse_apk_bytes, parse_apk_file, parse_app_bundle, NativeLibEntry, ParsedApk, ParsedAppBundle};
pub use error::PackageError;
pub use manager::{InstallResult, PackageManager, UpdateResult};
pub use pms_sync::{sync_pms_library, PmsPackageEntry, PmsSyncReport, PmsSyncSource};
pub use signature::{
    ensure_signature_preservation_allowed, extract_apk_signature, reject_signature_mutation,
    verify_matching_signature, ApkSignatureInfo,
};
pub use updates::{DecoupledUpdateEngine, UpdateDomain, UpdatePayload, UpdateReceipt};

#[cfg(test)]
mod tests {
    use super::*;
    use application_storage::db::StateDb;
    use application_storage::layout::StorageLayout;
    use application_storage::profile::ProfileManager;
    use module_engine::zip_extract::crc32;
    use runtime_core::exit_codes::ExitCode;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;
    use translation_cache::{CacheKeyParams, TranslationBackend, TranslationCacheStore};

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let local_off = out.len() as u32;
            let name_bytes = name.as_bytes();
            let crc = crc32(data);
            let size = data.len() as u32;

            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&0x031Eu16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }

        let cd_off = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn setup_env() -> (TempDir, StorageLayout, StateDb) {
        let tmp = TempDir::new().unwrap();
        let layout = StorageLayout::new(tmp.path().to_path_buf());
        layout.ensure_initialized().unwrap();
        let mut db = StateDb::open(&layout.state_db_path()).unwrap();
        ProfileManager::new(&mut db, &layout)
            .ensure_default_profile()
            .unwrap();
        (tmp, layout, db)
    }

    #[test]
    fn reject_traversal_and_signature_mutation() {
        let bad_zip = build_stored_zip(&[("../evil.txt", b"pwn")]);
        let err = parse_apk_bytes(&bad_zip).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::PolicyViolation);

        let sig_err = reject_signature_mutation().unwrap_err();
        assert_eq!(sig_err.exit_code(), ExitCode::PolicyViolation);
    }

    #[test]
    fn split_apk_install_update_and_incremental_cache_invalidation() {
        let (tmp, layout, mut db) = setup_env();
        let pm = PackageManager::new();

        let base_v1 = tmp.path().join("base_v1.apk");
        let split_v1 = tmp.path().join("split_arm64_v1.apk");
        let cert = b"TEST-CERT-DER-V1";

        fs::write(
            &base_v1,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" android:versionCode="10" android:versionName="1.0.0"/>"#,
                ),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();
        fs::write(
            &split_v1,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" split="config.arm64_v8a" android:versionCode="10"/>"#,
                ),
                ("lib/arm64-v8a/libgame.so", b"ELF-ARM64-V1"),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();

        let res = pm
            .install_app(&db, &layout, "default", &[base_v1.as_path(), split_v1.as_path()])
            .unwrap();
        assert_eq!(res.record.package_name, "com.anr.game");
        assert_eq!(res.record.version_code, 10);
        assert_eq!(res.native_libs.len(), 1);

        // Original APK bytes preserved untouched
        let stored_base = fs::read(&res.installed_apks[0]).unwrap();
        assert_eq!(stored_base, fs::read(&base_v1).unwrap());

        // Populate translation cache for com.anr.game
        let key = CacheKeyParams::new(
            "com.anr.game",
            &res.native_libs[0].sha256,
            "arm64-v8a",
            TranslationBackend::HybridAot,
        );
        TranslationCacheStore::new(&db, &layout)
            .put(&key, b"translated-x86_64")
            .unwrap();

        // Update v11 with IDENTICAL native libs -> cache must NOT be invalidated
        let base_v2 = tmp.path().join("base_v2.apk");
        fs::write(
            &base_v2,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" android:versionCode="11" android:versionName="1.0.1"/>"#,
                ),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();
        let upd_same = pm
            .update_app(&mut db, &layout, "default", &[base_v2.as_path(), split_v1.as_path()])
            .unwrap();
        assert!(!upd_same.native_libs_changed);
        assert!(!upd_same.cache_invalidated);
        assert!(TranslationCacheStore::new(&db, &layout).get(&key).unwrap().is_some());

        // Update v12 with CHANGED native lib -> cache MUST be invalidated
        let split_v2 = tmp.path().join("split_arm64_v2.apk");
        fs::write(
            &split_v2,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" split="config.arm64_v8a" android:versionCode="12"/>"#,
                ),
                ("lib/arm64-v8a/libgame.so", b"ELF-ARM64-V2-CHANGED"),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();
        let base_v3 = tmp.path().join("base_v3.apk");
        fs::write(
            &base_v3,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" android:versionCode="12" android:versionName="1.0.2"/>"#,
                ),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();
        let upd_changed = pm
            .update_app(&mut db, &layout, "default", &[base_v3.as_path(), split_v2.as_path()])
            .unwrap();
        assert!(upd_changed.native_libs_changed);
        assert!(upd_changed.cache_invalidated);
        assert!(TranslationCacheStore::new(&db, &layout).get(&key).unwrap().is_none());

        // Downgrade v11 < v12 must fail with DependencyOrCollision (4)
        let downgrade_err = pm
            .update_app(&mut db, &layout, "default", &[base_v2.as_path(), split_v1.as_path()])
            .unwrap_err();
        assert_eq!(downgrade_err.exit_code(), ExitCode::DependencyOrCollision);

        // Tampered / mismatched signature update must fail with PolicyViolation (3)
        let tampered = tmp.path().join("tampered.apk");
        fs::write(
            &tampered,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" android:versionCode="13" android:versionName="1.0.3"/>"#,
                ),
                ("META-INF/CERT.RSA", b"DIFFERENT-ATTACKER-CERT"),
            ]),
        )
        .unwrap();
        let sig_err = pm
            .update_app(&mut db, &layout, "default", &[tampered.as_path()])
            .unwrap_err();
        assert_eq!(sig_err.exit_code(), ExitCode::PolicyViolation);
    }

    #[test]
    fn decoupled_updates_and_pms_sync_fallback() {
        let (tmp, layout, mut db) = setup_env();
        let engine = DecoupledUpdateEngine::new();

        // Populate translation cache for HybridAot
        let key = CacheKeyParams::new(
            "com.anr.cached",
            "deadbeef",
            "arm64-v8a",
            TranslationBackend::HybridAot,
        );
        TranslationCacheStore::new(&db, &layout)
            .put(&key, b"aot-bytes")
            .unwrap();

        // GameAssets update does NOT invalidate cache
        let asset_rec = engine
            .apply_update(
                &mut db,
                &layout,
                "default",
                UpdatePayload::GameAssets {
                    package_name: "com.anr.cached".to_string(),
                    asset_version: "2.1.0".to_string(),
                },
            )
            .unwrap();
        assert!(!asset_rec.cache_invalidated);
        assert!(TranslationCacheStore::new(&db, &layout).get(&key).unwrap().is_some());

        // TranslationBackend update invalidates matching backend cache
        let be_rec = engine
            .apply_update(
                &mut db,
                &layout,
                "default",
                UpdatePayload::TranslationBackend {
                    backend: TranslationBackend::HybridAot,
                    version: "0.2.0".to_string(),
                },
            )
            .unwrap();
        assert!(be_rec.cache_invalidated);
        assert_eq!(be_rec.invalidated_entries, 1);
        assert!(TranslationCacheStore::new(&db, &layout).get(&key).unwrap().is_none());

        // PMS sync with local APK fallback
        let apk_dir = layout.app_dir("com.anr.local").unwrap().join("apk");
        fs::create_dir_all(&apk_dir).unwrap();
        let local_apk = apk_dir.join("base.apk");
        fs::write(
            &local_apk,
            build_stored_zip(&[(
                "anr-manifest.json",
                br#"{"package_name":"com.anr.local","version_name":"1.0","version_code":5}"#,
            )]),
        )
        .unwrap();

        let sync_report = sync_pms_library(&db, &layout, "default", None).unwrap();
        assert_eq!(sync_report.source, PmsSyncSource::LocalApkFallback);
        assert_eq!(sync_report.added, vec!["com.anr.local".to_string()]);
        let _ = PathBuf::from(tmp.path());
    }
}
