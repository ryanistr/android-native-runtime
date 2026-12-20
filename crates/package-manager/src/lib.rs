pub mod apk;
pub mod error;
mod launch;
pub use launch::{check_guest, AccountAction, AndroidUser};
pub mod manager;
pub mod pms_sync;
pub mod signature;
pub mod updates;

pub use apk::{
    parse_apk_bytes, parse_apk_file, parse_app_bundle, NativeLibEntry, ParsedApk, ParsedAppBundle,
};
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
    fn reject_unsigned_and_modified_signed_apks() {
        let (tmp, layout, db) = setup_env();
        let path = tmp.path().join("fixture.apk");
        let data = build_stored_zip(&[
            (
                "AndroidManifest.xml",
                br#"<manifest package="org.example.test" android:versionCode="7"/>"#,
            ),
            ("META-INF/CERT.RSA", b"fake"),
            (
                "anr-manifest.json",
                br#"{"package_name":"org.example.other","version_code":99}"#,
            ),
        ]);
        fs::write(&path, &data).unwrap();
        let pm = PackageManager::new();
        assert!(matches!(
            pm.install_app(&db, &layout, "default", &[&path]),
            Err(PackageError::PolicyViolation(_))
        ));
        crate::sign::sign(&path, false);
        let apk = parse_apk_file(&path).unwrap();
        assert_eq!(apk.primary_abi, "unknown");
        assert_eq!(apk.package_name, "org.example.test");
        assert_eq!(apk.version_code, 7);
        let mut bytes = fs::read(&path).unwrap();
        let index = bytes
            .windows(16)
            .position(|w| w == b"org.example.test")
            .unwrap();
        bytes[index] ^= 1;
        assert!(extract_apk_signature(&bytes).is_err());
        assert!(pm.list_apps(&db, &layout, None).unwrap().is_empty());
    }

    #[test]
    fn failed_database_commit_restores_apks_and_saved_data() {
        let (tmp, layout, mut db) = setup_env();
        let path = tmp.path().join("fixture.apk");
        let write_version = |version| {
            let manifest = format!(
                r#"<manifest package="org.example.test" android:versionCode="{version}"/>"#
            );
            fs::write(
                &path,
                build_stored_zip(&[("AndroidManifest.xml", manifest.as_bytes())]),
            )
            .unwrap();
            crate::sign::sign(&path, false);
        };
        let pm = PackageManager::new();
        write_version(1);
        let installed = pm.install_app(&db, &layout, "default", &[&path]).unwrap();
        let original = fs::read(&path).unwrap();
        let save = layout
            .app_dir("org.example.test")
            .unwrap()
            .join("data/save");
        fs::write(&save, b"saved").unwrap();
        db.conn().execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE parent(id INTEGER PRIMARY KEY);
            CREATE TABLE child(id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER fail_commit AFTER UPDATE ON applications BEGIN INSERT INTO child VALUES(1); END;").unwrap();
        write_version(2);
        assert!(matches!(
            pm.update_app(&mut db, &layout, "default", &[&path]),
            Err(PackageError::Sqlite(_))
        ));
        assert_eq!(fs::read(&installed.installed_apks[0]).unwrap(), original);
        assert_eq!(fs::read(save).unwrap(), b"saved");
        assert_eq!(
            pm.get_app(&db, &layout, "org.example.test")
                .unwrap()
                .unwrap()
                .version_code,
            1
        );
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
        crate::sign::sign(&base_v1, false);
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
        crate::sign::sign(&split_v1, false);

        let res = pm
            .install_app(
                &db,
                &layout,
                "default",
                &[base_v1.as_path(), split_v1.as_path()],
            )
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
        crate::sign::sign(&base_v2, false);
        assert!(parse_app_bundle(&[&base_v2, &split_v1]).is_err());
        fs::write(
            &split_v1,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.game" split="config.arm64_v8a" android:versionCode="11"/>"#,
                ),
                ("lib/arm64-v8a/libgame.so", b"ELF-ARM64-V1"),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();
        crate::sign::sign(&split_v1, false);
        let upd_same = pm
            .update_app(
                &mut db,
                &layout,
                "default",
                &[base_v2.as_path(), split_v1.as_path()],
            )
            .unwrap();
        assert!(!upd_same.native_libs_changed);
        assert!(!upd_same.cache_invalidated);
        assert!(TranslationCacheStore::new(&db, &layout)
            .get(&key)
            .unwrap()
            .is_some());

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
        crate::sign::sign(&split_v2, false);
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
        crate::sign::sign(&base_v3, false);
        let upd_changed = pm
            .update_app(
                &mut db,
                &layout,
                "default",
                &[base_v3.as_path(), split_v2.as_path()],
            )
            .unwrap();
        assert!(upd_changed.native_libs_changed);
        assert!(upd_changed.cache_invalidated);
        assert!(TranslationCacheStore::new(&db, &layout)
            .get(&key)
            .unwrap()
            .is_none());

        // Downgrade v11 < v12 must fail with DependencyOrCollision (4)
        let downgrade_err = pm
            .update_app(
                &mut db,
                &layout,
                "default",
                &[base_v2.as_path(), split_v1.as_path()],
            )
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
        crate::sign::sign(&tampered, true);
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
        assert!(TranslationCacheStore::new(&db, &layout)
            .get(&key)
            .unwrap()
            .is_some());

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
        assert!(TranslationCacheStore::new(&db, &layout)
            .get(&key)
            .unwrap()
            .is_none());

        // PMS sync with local APK fallback
        let apk_dir = layout.app_dir("com.anr.local").unwrap().join("apk");
        fs::create_dir_all(&apk_dir).unwrap();
        let local_apk = apk_dir.join("base.apk");
        fs::write(
            &local_apk,
            build_stored_zip(&[(
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.local" android:versionName="1.0" android:versionCode="5"/>"#,
            )]),
        )
        .unwrap();
        crate::sign::sign(&local_apk, false);

        let sync_report = sync_pms_library(&db, &layout, "default", None).unwrap();
        assert_eq!(sync_report.source, PmsSyncSource::LocalApkFallback);
        assert_eq!(sync_report.added, vec!["com.anr.local".to_string()]);
        let _ = PathBuf::from(tmp.path());
    }

    fn build_minimal_axml(long_str: &str, version_code: u32) -> Vec<u8> {
        // Build ResStringPool (UTF-8) with: ["manifest", "package", "versionCode", "com.anr.axml", long_str]
        let strs = [
            "manifest",
            "package",
            "versionCode",
            "com.anr.axml",
            long_str,
        ];
        let mut str_data = Vec::new();
        let mut offsets = Vec::new();
        for s in &strs {
            offsets.push(str_data.len() as u32);
            let char_len = s.chars().count();
            let byte_len = s.len();
            if char_len >= 0x80 {
                str_data.push(0x80 | ((char_len >> 8) as u8));
                str_data.push((char_len & 0xff) as u8);
            } else {
                str_data.push(char_len as u8);
            }
            if byte_len >= 0x80 {
                str_data.push(0x80 | ((byte_len >> 8) as u8));
                str_data.push((byte_len & 0xff) as u8);
            } else {
                str_data.push(byte_len as u8);
            }
            str_data.extend_from_slice(s.as_bytes());
            str_data.push(0);
        }
        while str_data.len() % 4 != 0 {
            str_data.push(0);
        }

        let pool_header_size = 28u16;
        let strings_start = pool_header_size as u32 + (strs.len() as u32) * 4;
        let pool_chunk_size = strings_start + str_data.len() as u32;
        let mut pool = Vec::new();
        pool.extend_from_slice(&0x0001u16.to_le_bytes()); // RES_STRING_POOL_TYPE
        pool.extend_from_slice(&pool_header_size.to_le_bytes());
        pool.extend_from_slice(&pool_chunk_size.to_le_bytes());
        pool.extend_from_slice(&(strs.len() as u32).to_le_bytes()); // stringCount
        pool.extend_from_slice(&0u32.to_le_bytes()); // styleCount
        pool.extend_from_slice(&(1u32 << 8).to_le_bytes()); // UTF8_FLAG
        pool.extend_from_slice(&strings_start.to_le_bytes());
        pool.extend_from_slice(&0u32.to_le_bytes()); // stylesStart
        for off in offsets {
            pool.extend_from_slice(&off.to_le_bytes());
        }
        pool.extend_from_slice(&str_data);

        // RES_XML_START_ELEMENT_TYPE (0x0102) for <manifest package="com.anr.axml" versionCode=version_code>
        let attr_count = 2u16;
        let elem_chunk_size = 16u32 + 20u32 + (attr_count as u32) * 20u32;
        let mut elem = Vec::new();
        elem.extend_from_slice(&0x0102u16.to_le_bytes());
        elem.extend_from_slice(&16u16.to_le_bytes());
        elem.extend_from_slice(&elem_chunk_size.to_le_bytes());
        elem.extend_from_slice(&1u32.to_le_bytes()); // lineNumber
        elem.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // comment
                                                               // ResXMLTree_attrExt
        elem.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
        elem.extend_from_slice(&0u32.to_le_bytes()); // name = "manifest"
        elem.extend_from_slice(&20u16.to_le_bytes()); // attributeStart
        elem.extend_from_slice(&20u16.to_le_bytes()); // attributeSize
        elem.extend_from_slice(&attr_count.to_le_bytes());
        elem.extend_from_slice(&0u16.to_le_bytes()); // idIndex
        elem.extend_from_slice(&0u16.to_le_bytes()); // classIndex
        elem.extend_from_slice(&0u16.to_le_bytes()); // styleIndex
                                                     // Attr 0: package="com.anr.axml"
        elem.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
        elem.extend_from_slice(&1u32.to_le_bytes()); // name = "package"
        elem.extend_from_slice(&3u32.to_le_bytes()); // rawValue = "com.anr.axml"
        elem.extend_from_slice(&8u16.to_le_bytes()); // size
        elem.push(0); // res0
        elem.push(0x03); // TYPE_STRING
        elem.extend_from_slice(&3u32.to_le_bytes()); // data = 3
                                                     // Attr 1: versionCode=42
        elem.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
        elem.extend_from_slice(&2u32.to_le_bytes()); // name = "versionCode"
        elem.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // rawValue
        elem.extend_from_slice(&8u16.to_le_bytes()); // size
        elem.push(0); // res0
        elem.push(0x10); // TYPE_INT_DEC
        elem.extend_from_slice(&version_code.to_le_bytes());

        let total_size = 8u32 + pool.len() as u32 + elem.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(&0x0003u16.to_le_bytes()); // RES_XML_TYPE
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&total_size.to_le_bytes());
        out.extend_from_slice(&pool);
        out.extend_from_slice(&elem);
        out
    }

    #[test]
    fn adv_pm_02_binary_axml_version_code_varint_and_xml_boundary() {
        let long_str = "a".repeat(200);
        let axml = build_minimal_axml(&long_str, 42);
        let apk_bytes = build_stored_zip(&[("AndroidManifest.xml", &axml)]);
        let parsed = apk::parse_metadata(&apk_bytes, String::new()).unwrap();
        assert_eq!(parsed.package_name, "com.anr.axml");
        assert_eq!(parsed.version_code, 42);

        // PM-07: my_package="evil" before package="com.good"
        let xml =
            br#"<manifest my_package="com.evil" package="com.good" android:versionCode="7"/>"#;
        let apk_xml = build_stored_zip(&[("AndroidManifest.xml", xml)]);
        let parsed_xml = apk::parse_metadata(&apk_xml, String::new()).unwrap();
        assert_eq!(parsed_xml.package_name, "com.good");
        assert_eq!(parsed_xml.version_code, 7);
    }

    #[test]
    fn adv_pm_03_manifest_mf_sha256_base64_and_path_traversal() {
        let bad_digest_apk = build_stored_zip(&[
            ("AndroidManifest.xml", br#"<manifest package="com.anr.mf" android:versionCode="1"/>"#),
            ("lib/arm64-v8a/libgame.so", b"REAL-SO"),
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\n\nName: lib/arm64-v8a/libgame.so\nSHA-256-Digest: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n",
            ),
        ]);
        let err = extract_apk_signature(&bad_digest_apk).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::PolicyViolation);

        let abs_path_apk = build_stored_zip(&[
            ("AndroidManifest.xml", br#"<manifest package="com.anr.mf2" android:versionCode="1"/>"#),
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\n\nName: /etc/passwd\nSHA-256-Digest: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n",
            ),
        ]);
        let err2 = extract_apk_signature(&abs_path_apk).unwrap_err();
        assert_eq!(err2.exit_code(), ExitCode::PolicyViolation);
    }

    #[test]
    fn adv_pm_04_spoofed_apk_sig_block_v2_in_entry_rejected() {
        let spoofed = build_stored_zip(&[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.spoof" android:versionCode="1"/>"#,
            ),
            ("assets/payload.bin", b"prefix-data-APK Sig Block 42-suffix"),
        ]);
        assert!(matches!(
            extract_apk_signature(&spoofed),
            Err(PackageError::PolicyViolation(_))
        ));
    }

    #[test]
    fn adv_pm_05_update_app_preserves_apks_on_missing_split() {
        let (tmp, layout, mut db) = setup_env();
        let pm = PackageManager::new();
        let cert = b"CERT-ADV-05";
        let base_v1 = tmp.path().join("base_v1.apk");
        let original_bytes = build_stored_zip(&[
            (
                "AndroidManifest.xml",
                br#"<manifest package="com.anr.atomic" android:versionCode="1"/>"#,
            ),
            ("META-INF/CERT.RSA", cert),
        ]);
        fs::write(&base_v1, &original_bytes).unwrap();
        crate::sign::sign(&base_v1, false);
        let original_bytes = fs::read(&base_v1).unwrap();
        let inst = pm
            .install_app(&db, &layout, "default", &[base_v1.as_path()])
            .unwrap();

        let base_v2 = tmp.path().join("base_v2.apk");
        fs::write(
            &base_v2,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.atomic" android:versionCode="2"/>"#,
                ),
                ("META-INF/CERT.RSA", cert),
            ]),
        )
        .unwrap();
        crate::sign::sign(&base_v2, false);
        let missing_split = tmp.path().join("does_not_exist.apk");
        let err = pm
            .update_app(
                &mut db,
                &layout,
                "default",
                &[base_v2.as_path(), missing_split.as_path()],
            )
            .unwrap_err();
        let _ = err;
        assert_eq!(fs::read(&inst.installed_apks[0]).unwrap(), original_bytes);
    }

    #[test]
    fn adv_pm_06_pms_sync_rejects_signature_mismatch_on_local_fallback() {
        let (_tmp, layout, db) = setup_env();
        let pm = PackageManager::new();
        let apk_dir = layout.app_dir("com.anr.sync").unwrap().join("apk");
        fs::create_dir_all(&apk_dir).unwrap();
        let base_apk = apk_dir.join("base.apk");
        fs::write(
            &base_apk,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.sync" android:versionCode="10"/>"#,
                ),
                ("META-INF/CERT.RSA", b"LEGIT-CERT"),
            ]),
        )
        .unwrap();
        crate::sign::sign(&base_apk, false);

        let r1 = sync_pms_library(&db, &layout, "default", None).unwrap();
        assert_eq!(r1.added, vec!["com.anr.sync".to_string()]);

        // Replace base.apk with same versionCode=10 but attacker CERT.RSA
        fs::write(
            &base_apk,
            build_stored_zip(&[
                (
                    "AndroidManifest.xml",
                    br#"<manifest package="com.anr.sync" android:versionCode="10"/>"#,
                ),
                ("META-INF/CERT.RSA", b"ATTACKER-CERT"),
            ]),
        )
        .unwrap();
        crate::sign::sign(&base_apk, true);

        let err = sync_pms_library(&db, &layout, "default", None).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
        let _ = pm;
    }
}

#[cfg(test)]
#[path = "../../../tests/common/sign.rs"]
mod sign;
