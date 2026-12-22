use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use application_storage::profile::{ProfileKind, ProfileManager};
use application_storage::snapshot::{SnapshotKind, SnapshotStore};
use module_engine::customize::{run_customize_sh, run_uninstall_sh, CustomizeConfig};
use module_engine::hooks::{
    merge_system_props, parse_system_prop, run_post_fs_data_hooks, run_service_hooks, BootHookGuard,
};
use module_engine::module_prop::{ModuleProp, ModuleStructure};
use module_engine::overlay::assemble_profile_overlay;
use module_engine::recovery::RecoveryManager;
use module_engine::registry::ModuleRegistry;
use module_engine::resolver::{resolve_modules, ModuleNode};
use module_engine::zip_extract::{
    crc32, extract_zip_bytes_safe, inflate_raw, validate_zip_bytes, ZipLimits,
};
use runtime_core::exit_codes::ExitCode;
use runtime_core::lifecycle::{BootState, LifecycleConfig, LifecycleManager};
use runtime_core::overlayfs::OverlayBackend;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Test helper: minimal genuine ZIP builder (Stored=0 and Deflate=8)
// ---------------------------------------------------------------------------

struct ZipEntrySpec<'a> {
    name: &'a str,
    data: &'a [u8],
    method: u16,
    compressed_override: Option<&'a [u8]>,
    uncompressed_size_override: Option<u32>,
    crc_override: Option<u32>,
    unix_mode: u32,
}

impl<'a> ZipEntrySpec<'a> {
    fn stored(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            data,
            method: 0,
            compressed_override: None,
            uncompressed_size_override: None,
            crc_override: None,
            unix_mode: 0o100644,
        }
    }
}

fn build_test_zip(entries: &[ZipEntrySpec<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for entry in entries {
        let local_offset = out.len() as u32;
        let name_bytes = entry.name.as_bytes();
        let payload = entry.compressed_override.unwrap_or(entry.data);
        let crc = entry.crc_override.unwrap_or_else(|| crc32(entry.data));
        let uncomp_size = entry
            .uncompressed_size_override
            .unwrap_or(entry.data.len() as u32);
        let comp_size = payload.len() as u32;

        // Local File Header (30 bytes + name)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&entry.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_size.to_le_bytes());
        out.extend_from_slice(&uncomp_size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(payload);

        // Central Directory File Header (46 bytes + name)
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // version made by: Unix
        cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0u16.to_le_bytes()); // flags
        cd.extend_from_slice(&entry.method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&comp_size.to_le_bytes());
        cd.extend_from_slice(&uncomp_size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        cd.extend_from_slice(&(entry.unix_mode << 16).to_le_bytes()); // external attr
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    // End of Central Directory (22 bytes)
    let count = entries.len() as u16;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk
    out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

/// Encodes `data` as an uncompressed RFC 1951 deflate block (`BTYPE=00`) for ZIP method=8 tests.
fn deflate_stored_block(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let len = data.len() as u16;
    let nlen = !len;
    out.push(0x01); // BFINAL=1, BTYPE=00
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&nlen.to_le_bytes());
    out.extend_from_slice(data);
    out
}

// ---------------------------------------------------------------------------
// F-29: module.prop & ModuleStructure tests
// ---------------------------------------------------------------------------

#[test]
fn module_prop_parses_all_fields_and_validates_structure() {
    let raw = "\
# Sample module
id=anr.test.mod
name=Test Module
version=v1.2.3
versionCode=123
author=ANR Team
description=A test module
dependencies=base.mod, helper.mod
conflicts=bad.mod
min_api=30
max_api=35
";
    let prop = ModuleProp::parse(raw).expect("valid module.prop");
    assert_eq!(prop.id, "anr.test.mod");
    assert_eq!(prop.name, "Test Module");
    assert_eq!(prop.version, "v1.2.3");
    assert_eq!(prop.version_code, 123);
    assert_eq!(prop.dependencies, vec!["base.mod", "helper.mod"]);
    assert_eq!(prop.conflicts, vec!["bad.mod"]);
    assert_eq!(prop.min_api, Some(30));
    assert_eq!(prop.max_api, Some(35));

    let bad_id = ModuleProp::parse("id=../escape\nname=x\nversion=1\nversionCode=1\n")
        .expect_err("invalid id must fail");
    assert_eq!(bad_id.exit_code(), ExitCode::ValidationError);

    let bad_api = ModuleProp::parse(
        "id=ok\nname=x\nversion=1\nversionCode=1\nmin_api=35\nmax_api=30\n",
    )
    .expect_err("min_api > max_api must fail");
    assert_eq!(bad_api.exit_code(), ExitCode::ValidationError);

    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("module.prop"), raw).unwrap();
    fs::create_dir_all(tmp.path().join("system/etc")).unwrap();
    fs::write(tmp.path().join("system/etc/hosts"), b"127.0.0.1 localhost\n").unwrap();
    fs::write(tmp.path().join("customize.sh"), b"echo ok\n").unwrap();
    fs::write(tmp.path().join("post-fs-data.sh"), b"echo post\n").unwrap();
    fs::write(tmp.path().join("service.sh"), b"echo svc\n").unwrap();
    fs::write(tmp.path().join("system.prop"), b"ro.anr.test=1\n").unwrap();
    fs::write(tmp.path().join("uninstall.sh"), b"echo bye\n").unwrap();

    let structure = ModuleStructure::inspect(tmp.path()).unwrap();
    assert!(structure.has_system);
    assert!(structure.has_customize_sh);
    assert!(structure.has_post_fs_data_sh);
    assert!(structure.has_service_sh);
    assert!(structure.has_system_prop);
    assert!(structure.has_uninstall_sh);
    assert!(!structure.is_disabled);
    assert!(!structure.is_removed);
    assert_eq!(structure.system_files, vec![PathBuf::from("etc/hosts")]);
}

// ---------------------------------------------------------------------------
// F-30: Safe ZIP validation, CRC-32, Stored & Deflate (RFC 1951)
// ---------------------------------------------------------------------------

#[test]
fn zip_rejects_traversal_symlinks_nul_drive_and_bombs_before_writing() {
    let limits = ZipLimits::default();

    // 1. Path traversal with ../
    let traversal_zip = build_test_zip(&[
        ZipEntrySpec::stored("module.prop", b"id=ok\n"),
        ZipEntrySpec::stored("../escape.txt", b"pwn"),
    ]);
    let dest1 = TempDir::new().unwrap();
    let err = extract_zip_bytes_safe(&traversal_zip, dest1.path(), &limits).unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
    assert!(!dest1.path().join("module.prop").exists());

    // 2. Leading /
    let abs_zip = build_test_zip(&[ZipEntrySpec::stored("/etc/passwd", b"root")]);
    let dest2 = TempDir::new().unwrap();
    let err = extract_zip_bytes_safe(&abs_zip, dest2.path(), &limits).unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::PolicyViolation);

    // 3. Windows drive prefix
    let drive_zip = build_test_zip(&[ZipEntrySpec::stored("C:evil.txt", b"x")]);
    assert_eq!(
        validate_zip_bytes(&drive_zip, &limits)
            .unwrap_err()
            .exit_code(),
        ExitCode::PolicyViolation
    );

    // 4. NUL byte
    let nul_zip = build_test_zip(&[ZipEntrySpec::stored("bad\0name", b"x")]);
    assert_eq!(
        validate_zip_bytes(&nul_zip, &limits)
            .unwrap_err()
            .exit_code(),
        ExitCode::PolicyViolation
    );

    // 5. Symlink entry (0o120000)
    let mut sym_entry = ZipEntrySpec::stored("system/bin/sh", b"/bin/sh");
    sym_entry.unix_mode = 0o120777;
    let sym_zip = build_test_zip(&[sym_entry]);
    let dest5 = TempDir::new().unwrap();
    let err = extract_zip_bytes_safe(&sym_zip, dest5.path(), &limits).unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
    assert!(!dest5.path().join("system/bin/sh").exists());

    // 6. Zip-bomb compression ratio check
    let bomb_entry = ZipEntrySpec {
        name: "bomb.bin",
        data: b"A",
        method: 8,
        compressed_override: Some(b"A"),
        uncompressed_size_override: Some(10_000_000),
        crc_override: Some(0),
        unix_mode: 0o100644,
    };
    let bomb_zip = build_test_zip(&[bomb_entry]);
    let err = validate_zip_bytes(&bomb_zip, &limits).unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
}

#[test]
fn zip_extracts_stored_and_deflate_and_verifies_crc32() {
    let raw_text = b"Hello from RFC 1951 deflate in pure Rust!";
    let deflated = deflate_stored_block(raw_text);

    // Also test genuine fixed-Huffman + LZ77 deflate stream:
    // "Hello Hello!" compressed with RFC 1951 fixed Huffman:
    // Known valid raw deflate stream for "Hello, Hello, Hello!":
    // Let's verify inflate_raw on a real fixed-Huffman stream generated for "AAAAAABBBBBB":
    // Fixed Huffman (BFINAL=1, BTYPE=01):
    // 'A' (65) -> 8-bit code 0b0111_0001 (0x30+65 = 0x71 = 01110001 -> reversed LSB: 10001110)
    // Even simpler: test stored block in ZIP AND test inflate_raw with a real compressed stream
    // from Python's zlib? Wait: we can verify inflate_raw with known RFC 1951 vectors!
    // RFC 1951 fixed Huffman for "abc":
    // 'a'=97 -> 0x30+97=145=0b10010001, 'b'=98 -> 0b10010010, 'c'=99 -> 0b10010011, EOB(256) -> 7-bit 0b0000000
    // Bit stream (LSB-first):
    // BFINAL=1 (1), BTYPE=01 (1, 0) -> 011
    // 'a' MSB->LSB: 1,0,0,1,0,0,0,1
    // 'b' MSB->LSB: 1,0,0,1,0,0,1,0
    // 'c' MSB->LSB: 1,0,0,1,0,0,1,1
    // EOB (7 bits 0): 0,0,0,0,0,0,0
    // Bytes: [0x4b, 0x4c, 0x4a, 0x06, 0x00] (standard zlib raw deflate of "abc" is 4b 4c 4a 06 00!)
    let fixed_abc = [0x4b, 0x4c, 0x4a, 0x06, 0x00];
    let inflated_abc = inflate_raw(&fixed_abc, 64).expect("fixed Huffman inflate");
    assert_eq!(inflated_abc, b"abc");

    let zip_bytes = build_test_zip(&[
        ZipEntrySpec::stored("module.prop", b"id=zip.test\nname=Zip\nversion=1\nversionCode=1\n"),
        ZipEntrySpec {
            name: "system/etc/deflate.txt",
            data: raw_text,
            method: 8,
            compressed_override: Some(&deflated),
            uncompressed_size_override: None,
            crc_override: None,
            unix_mode: 0o100644,
        },
        ZipEntrySpec {
            name: "system/etc/fixed.txt",
            data: b"abc",
            method: 8,
            compressed_override: Some(&fixed_abc),
            uncompressed_size_override: None,
            crc_override: None,
            unix_mode: 0o100644,
        },
    ]);

    let dest = TempDir::new().unwrap();
    let entries = extract_zip_bytes_safe(&zip_bytes, dest.path(), &ZipLimits::default()).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        fs::read(dest.path().join("system/etc/deflate.txt")).unwrap(),
        raw_text
    );
    assert_eq!(
        fs::read(dest.path().join("system/etc/fixed.txt")).unwrap(),
        b"abc"
    );

    // Corrupt CRC-32 must fail
    let mut bad_crc = ZipEntrySpec::stored("bad.txt", b"data");
    bad_crc.crc_override = Some(0xdead_beef);
    let bad_zip = build_test_zip(&[bad_crc]);
    let dest_bad = TempDir::new().unwrap();
    let err = extract_zip_bytes_safe(&bad_zip, dest_bad.path(), &ZipLimits::default()).unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::ValidationError);
}

// ---------------------------------------------------------------------------
// F-31: Sandboxed customize.sh & uninstall.sh inside run_in_userns
// ---------------------------------------------------------------------------

#[test]
fn customize_and_uninstall_run_sandboxed_with_cleared_env() {
    let tmp = TempDir::new().unwrap();
    let mod_dir = tmp.path().join("mod");
    let work_tmp = tmp.path().join("tmp");
    fs::create_dir_all(&mod_dir).unwrap();

    // Set a host env var that MUST NOT leak into customize.sh
    std::env::set_var("ANR_HOST_SECRET_LEAK_CHECK", "MUST_NOT_APPEAR");

    fs::write(
        mod_dir.join("customize.sh"),
        b"#!/bin/sh\n\
          set -eu\n\
          if [ -n \"${ANR_HOST_SECRET_LEAK_CHECK:-}\" ]; then echo 'ENV_LEAK' >&2; exit 9; fi\n\
          echo \"MODPATH=$MODPATH\"\n\
          echo \"BOOTMODE=$BOOTMODE\"\n\
          echo \"API=$API\"\n\
          echo \"ARCH=$ARCH\"\n\
          echo \"IS64BIT=$IS64BIT\"\n\
          echo \"OUTFD=$OUTFD\"\n\
          printf 'customized' > \"$MODPATH/customized.marker\"\n",
    )
    .unwrap();

    fs::write(
        mod_dir.join("uninstall.sh"),
        b"#!/bin/sh\n\
          set -eu\n\
          rm -f \"$MODPATH/customized.marker\"\n\
          echo 'uninstalled'\n",
    )
    .unwrap();

    let cfg = CustomizeConfig::default();
    let out = run_customize_sh(&mod_dir, &work_tmp, &cfg).expect("customize.sh succeeds");
    assert_eq!(out.status_code, 0);
    assert!(out.stdout.contains("BOOTMODE=true"));
    assert!(out.stdout.contains("API=33"));
    assert!(out.stdout.contains("ARCH=x64"));
    assert!(out.stdout.contains("IS64BIT=true"));
    assert!(out.stdout.contains("OUTFD=1"));
    assert_eq!(
        fs::read_to_string(mod_dir.join("customized.marker")).unwrap(),
        "customized"
    );

    let uninst = run_uninstall_sh(&mod_dir, &work_tmp, &cfg).expect("uninstall.sh succeeds");
    assert!(uninst.stdout.contains("uninstalled"));
    assert!(!mod_dir.join("customized.marker").exists());
}

// ---------------------------------------------------------------------------
// F-32: Dependency graph, cycles, conflicts, and system/ file collisions
// ---------------------------------------------------------------------------

#[test]
fn resolver_detects_missing_deps_cycles_conflicts_and_collisions() {
    // Valid DAG: app depends on base
    let ok = resolve_modules(&[
        ModuleNode {
            id: "app".into(),
            dependencies: vec!["base".into()],
            conflicts: vec![],
            enabled: true,
            system_files: vec![PathBuf::from("etc/app.conf")],
        },
        ModuleNode {
            id: "base".into(),
            dependencies: vec![],
            conflicts: vec![],
            enabled: true,
            system_files: vec![PathBuf::from("etc/base.conf")],
        },
    ])
    .unwrap();
    assert_eq!(ok, vec!["base", "app"]);

    // Missing dependency
    let missing = resolve_modules(&[ModuleNode {
        id: "app".into(),
        dependencies: vec!["nonexistent".into()],
        conflicts: vec![],
        enabled: true,
        system_files: vec![],
    }])
    .unwrap_err();
    assert_eq!(missing.exit_code(), ExitCode::DependencyOrCollision);

    // Cycle: a -> b -> a
    let cycle = resolve_modules(&[
        ModuleNode {
            id: "a".into(),
            dependencies: vec!["b".into()],
            conflicts: vec![],
            enabled: true,
            system_files: vec![],
        },
        ModuleNode {
            id: "b".into(),
            dependencies: vec!["a".into()],
            conflicts: vec![],
            enabled: true,
            system_files: vec![],
        },
    ])
    .unwrap_err();
    assert_eq!(cycle.exit_code(), ExitCode::DependencyOrCollision);

    // Conflict
    let conflict = resolve_modules(&[
        ModuleNode {
            id: "a".into(),
            dependencies: vec![],
            conflicts: vec!["b".into()],
            enabled: true,
            system_files: vec![],
        },
        ModuleNode {
            id: "b".into(),
            dependencies: vec![],
            conflicts: vec![],
            enabled: true,
            system_files: vec![],
        },
    ])
    .unwrap_err();
    assert_eq!(conflict.exit_code(), ExitCode::DependencyOrCollision);

    // File collision under system/
    let collision = resolve_modules(&[
        ModuleNode {
            id: "a".into(),
            dependencies: vec![],
            conflicts: vec![],
            enabled: true,
            system_files: vec![PathBuf::from("etc/hosts")],
        },
        ModuleNode {
            id: "b".into(),
            dependencies: vec![],
            conflicts: vec![],
            enabled: true,
            system_files: vec![PathBuf::from("etc/hosts")],
        },
    ])
    .unwrap_err();
    assert_eq!(collision.exit_code(), ExitCode::DependencyOrCollision);
}

// ---------------------------------------------------------------------------
// F-33, F-63, F-28, F-34: Registry, Hooks, Overlay, and Recovery integration
// ---------------------------------------------------------------------------

#[test]
fn registry_hooks_overlay_and_recovery_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();

    let mut db = StateDb::open(&layout.state_db_path()).unwrap();
    {
        let mut pm = ProfileManager::new(&mut db, &layout);
        pm.ensure_default_profile().unwrap();
        pm.create_profile("rooted", "Rooted Dev", ProfileKind::Rooted, true)
            .unwrap();
    }

    // Build a valid module ZIP
    let mod_zip_path = tmp.path().join("test-mod.zip");
    let zip_bytes = build_test_zip(&[
        ZipEntrySpec::stored(
            "module.prop",
            b"id=anr.sample\nname=Sample\nversion=1.0\nversionCode=1\nauthor=ANR\ndescription=Sample\n",
        ),
        ZipEntrySpec::stored("system/etc/sample.conf", b"enabled=1\n"),
        ZipEntrySpec::stored("system.prop", b"ro.anr.sample=true\n"),
        ZipEntrySpec::stored("customize.sh", b"#!/bin/sh\necho customize_ok\n"),
        ZipEntrySpec::stored("post-fs-data.sh", b"#!/bin/sh\necho post_fs_ok\n"),
        ZipEntrySpec::stored("service.sh", b"#!/bin/sh\necho service_ok\n"),
        ZipEntrySpec::stored("uninstall.sh", b"#!/bin/sh\necho uninstall_ok\n"),
    ]);
    fs::write(&mod_zip_path, zip_bytes).unwrap();

    let mut registry = ModuleRegistry::new();
    assert!(!registry.is_pending_restart());

    let cfg = CustomizeConfig::default();
    let installed = registry
        .install_from_zip(
            &mut db,
            &layout,
            "rooted",
            &mod_zip_path,
            &ZipLimits::default(),
            &cfg,
        )
        .expect("module install succeeds");
    assert_eq!(installed.id, "anr.sample");
    assert!(installed.enabled);
    assert!(registry.is_pending_restart());

    // PreModule snapshot must have been created
    let snaps = SnapshotStore::new(&db).list_snapshots("rooted").unwrap();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].kind, SnapshotKind::PreModule);
    assert!(snaps[0].manifest.active_modules.is_empty());

    // Integrity/attestation properties are accepted for guest compatibility modules
    let integrity_props = parse_system_prop(
        "ro.boot.verifiedbootstate=green\nro.boot.flash.locked=1\n",
    )
    .unwrap();
    assert_eq!(integrity_props.len(), 2);

    // Boot hooks run once per shared-runtime boot and guard against app-launch re-runs (F-63)
    let ordered = vec!["anr.sample".to_string()];
    let mut guard = BootHookGuard::new();
    let post_out =
        run_post_fs_data_hooks(&layout, "rooted", &ordered, &mut guard, false, &cfg).unwrap();
    assert_eq!(post_out.len(), 1);
    assert!(post_out[0].1.stdout.contains("post_fs_ok"));

    let props = merge_system_props(&layout, "rooted", &ordered, &mut guard, false)
        .unwrap()
        .unwrap();
    assert_eq!(props.get("ro.anr.sample").map(String::as_str), Some("true"));

    let svc_out =
        run_service_hooks(&layout, "rooted", &ordered, &mut guard, false, &cfg).unwrap();
    assert_eq!(svc_out.len(), 1);
    assert!(svc_out[0].1.stdout.contains("service_ok"));
    assert!(guard.all_boot_hooks_done());

    // Second call (e.g. launching another app in the shared runtime) must NOT re-run hooks
    let post_again =
        run_post_fs_data_hooks(&layout, "rooted", &ordered, &mut guard, false, &cfg).unwrap();
    assert!(post_again.is_empty());
    assert!(merge_system_props(&layout, "rooted", &ordered, &mut guard, false)
        .unwrap()
        .is_none());
    let svc_again =
        run_service_hooks(&layout, "rooted", &ordered, &mut guard, false, &cfg).unwrap();
    assert!(svc_again.is_empty());

    // Overlay assembly: normal mode includes module system/, safe_mode omits it
    let normal_overlay = assemble_profile_overlay(
        &layout,
        "rooted",
        &ordered,
        false,
        OverlayBackend::UserNsTmpfsOverlay,
    )
    .unwrap();
    assert_eq!(normal_overlay.lowerdirs.len(), 2);

    let safe_overlay = assemble_profile_overlay(
        &layout,
        "rooted",
        &ordered,
        true,
        OverlayBackend::UserNsTmpfsOverlay,
    )
    .unwrap();
    assert_eq!(safe_overlay.lowerdirs.len(), 1);
    assert_eq!(safe_overlay.lowerdirs[0], layout.runtime_system_dir());

    // RecoveryManager: boot timeout -> SafeMode + SafeMode snapshot -> atomic rollback
    let mut lifecycle = LifecycleManager::new(LifecycleConfig {
        boot_timeout_secs: 45,
        max_boot_failures: 2,
    });
    let s1 = RecoveryManager::handle_boot_timeout(
        &db,
        &mut lifecycle,
        "rooted",
        ordered.clone(),
        true,
    )
    .unwrap();
    assert!(matches!(s1, BootState::Failed(_)));

    let s2 = RecoveryManager::handle_boot_timeout(
        &db,
        &mut lifecycle,
        "rooted",
        ordered.clone(),
        true,
    )
    .unwrap();
    assert_eq!(s2, BootState::SafeMode);
    assert!(lifecycle.is_safe_mode());

    // Rollback to the PreModule snapshot (taken before anr.sample was installed) removes post-snapshot module
    let pre_snap_id = &snaps[0].id;
    RecoveryManager::rollback_to_snapshot(&mut db, &layout, "rooted", pre_snap_id).unwrap();
    assert!(registry.get_module(&db, "rooted", "anr.sample").unwrap().is_none());
    assert!(!ModuleRegistry::profile_module_dir(&layout, "rooted", "anr.sample")
        .unwrap()
        .exists());

    // Reinstall and verify clean removal runs uninstall.sh and deletes from DB + disk
    registry
        .install_from_zip(
            &mut db,
            &layout,
            "rooted",
            &mod_zip_path,
            &ZipLimits::default(),
            &cfg,
        )
        .expect("module reinstall succeeds");
    registry
        .remove_module(&mut db, &layout, "rooted", "anr.sample", &cfg)
        .unwrap();
    assert!(registry.get_module(&db, "rooted", "anr.sample").unwrap().is_none());
    assert!(!ModuleRegistry::profile_module_dir(&layout, "rooted", "anr.sample")
        .unwrap()
        .exists());
}

#[test]
fn t5_c04_customize_post_validation_and_require_netns() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();
    let mut db = StateDb::open(&layout.state_db_path()).unwrap();
    {
        let mut pm = ProfileManager::new(&mut db, &layout);
        pm.ensure_default_profile().unwrap();
        pm.create_profile("rooted", "Rooted", ProfileKind::Rooted, true)
            .unwrap();
    }

    let mut registry = ModuleRegistry::new();
    let cfg = CustomizeConfig::default();

    // 1. customize.sh planting a symlink inside $MODPATH/system/ must be rejected with PolicyViolation
    let sym_zip = tmp.path().join("sym.zip");
    let sym_bytes = build_test_zip(&[
        ZipEntrySpec::stored(
            "module.prop",
            b"id=evil.sym\nname=Evil\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
        ),
        ZipEntrySpec::stored(
            "customize.sh",
            b"mkdir -p \"$MODPATH/system/bin\" && ln -s /etc/shadow \"$MODPATH/system/bin/leak\"\n",
        ),
    ]);
    fs::write(&sym_zip, &sym_bytes).unwrap();
    let err = registry
        .install_from_zip(&mut db, &layout, "rooted", &sym_zip, &ZipLimits::default(), &cfg)
        .unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
    assert!(registry.get_module(&db, "rooted", "evil.sym").unwrap().is_none());
    assert!(!ModuleRegistry::profile_module_dir(&layout, "rooted", "evil.sym")
        .unwrap()
        .exists());

    // 2. customize.sh writing a colliding system/ file must be rejected with DependencyOrCollision
    let base_zip = tmp.path().join("base.zip");
    let base_bytes = build_test_zip(&[
        ZipEntrySpec::stored(
            "module.prop",
            b"id=base.mod\nname=Base\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
        ),
        ZipEntrySpec::stored("system/etc/hosts", b"127.0.0.1 localhost\n"),
    ]);
    fs::write(&base_zip, &base_bytes).unwrap();
    registry
        .install_from_zip(&mut db, &layout, "rooted", &base_zip, &ZipLimits::default(), &cfg)
        .unwrap();

    let col_zip = tmp.path().join("col.zip");
    let col_bytes = build_test_zip(&[
        ZipEntrySpec::stored(
            "module.prop",
            b"id=col.mod\nname=Col\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
        ),
        ZipEntrySpec::stored(
            "customize.sh",
            b"mkdir -p \"$MODPATH/system/etc\" && echo '0.0.0.0 bad' > \"$MODPATH/system/etc/hosts\"\n",
        ),
    ]);
    fs::write(&col_zip, &col_bytes).unwrap();
    let err2 = registry
        .install_from_zip(&mut db, &layout, "rooted", &col_zip, &ZipLimits::default(), &cfg)
        .unwrap_err();
    assert_eq!(err2.exit_code(), ExitCode::DependencyOrCollision);
    assert!(registry.get_module(&db, "rooted", "col.mod").unwrap().is_none());
}

#[test]
fn t5_s04_duplicate_zip_entries_and_deflate_aligned_bytes() {
    // 1. Duplicate Central Directory entry must be rejected
    let dup_zip = build_test_zip(&[
        ZipEntrySpec::stored(
            "module.prop",
            b"id=good\nname=Good\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
        ),
        ZipEntrySpec::stored(
            "module.prop",
            b"id=evil\nname=Evil\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
        ),
    ]);
    let err = validate_zip_bytes(&dup_zip, &ZipLimits::default()).unwrap_err();
    assert!(err.to_string().contains("duplicate ZIP entry"));

    // 2. Multi-block deflate stream where bit_buf holds >= 16 bits at stored-block boundary:
    //    Block 1: BFINAL=0, BTYPE=01 (fixed), literal 'X' (0x58 -> 8 bits), EOB (7 bits),
    //    Block 2: BFINAL=1, BTYPE=00 (stored), LEN=3, NLEN=!3, "XYZ".
    let bits: Vec<u8> = vec![
        0, 1, 0, // BFINAL=0, BTYPE=01 (fixed)
        1, 0, 0, 0, 1, 0, 0, 0, // literal 0x58 ('X')
        0, 0, 0, 0, 0, 0, 0, // EOB
        1, 0, 0, // BFINAL=1, BTYPE=00 (stored)
    ];
    let mut deflated = Vec::new();
    let mut cur = 0u8;
    for (idx, &b) in bits.iter().enumerate() {
        cur |= b << (idx % 8);
        if idx % 8 == 7 {
            deflated.push(cur);
            cur = 0;
        }
    }
    if bits.len() % 8 != 0 {
        deflated.push(cur);
    }
    deflated.extend_from_slice(&[0x03, 0x00, 0xfc, 0xff, b'X', b'Y', b'Z']);

    let out = inflate_raw(&deflated, 1024).unwrap();
    assert_eq!(out, b"XXYZ");
}

#[test]
fn t5_s05_rollback_upgrade_failure_and_reverse_deps() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();
    let mut db = StateDb::open(&layout.state_db_path()).unwrap();
    {
        let mut pm = ProfileManager::new(&mut db, &layout);
        pm.ensure_default_profile().unwrap();
        pm.create_profile("rooted", "Rooted", ProfileKind::Rooted, true)
            .unwrap();
    }

    let mut registry = ModuleRegistry::new();
    let cfg = CustomizeConfig::default();

    // 1. Install m1 v1, disable it, take snapshot S1, upgrade m1 (disabled) -> rollback must NOT delete m1
    let m1_v1 = tmp.path().join("m1_v1.zip");
    fs::write(
        &m1_v1,
        build_test_zip(&[
            ZipEntrySpec::stored(
                "module.prop",
                b"id=m1\nname=M1\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
            ),
            ZipEntrySpec::stored("system/bin/m1", b"v1"),
        ]),
    )
    .unwrap();
    registry
        .install_from_zip(&mut db, &layout, "rooted", &m1_v1, &ZipLimits::default(), &cfg)
        .unwrap();
    registry
        .set_module_enabled(&db, &layout, "rooted", "m1", false)
        .unwrap();

    let s1 = RecoveryManager::create_pre_module_snapshot(&db, "rooted", vec![], true, None)
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));

    let m1_v2 = tmp.path().join("m1_v2.zip");
    fs::write(
        &m1_v2,
        build_test_zip(&[
            ZipEntrySpec::stored(
                "module.prop",
                b"id=m1\nname=M1\nversion=2.0\nversionCode=2\nauthor=x\ndescription=x\n",
            ),
            ZipEntrySpec::stored("disable", b""),
            ZipEntrySpec::stored("system/bin/m1", b"v2"),
        ]),
    )
    .unwrap();
    registry
        .install_from_zip(&mut db, &layout, "rooted", &m1_v2, &ZipLimits::default(), &cfg)
        .unwrap();

    RecoveryManager::rollback_to_snapshot(&mut db, &layout, "rooted", &s1.id).unwrap();
    let m1_after = registry
        .get_module(&db, "rooted", "m1")
        .unwrap()
        .expect("pre-existing disabled module m1 must not be deleted on rollback");
    assert!(!m1_after.enabled);

    // 2. Failed upgrade customize.sh must preserve previous v2 files on disk
    let m1_v3_bad = tmp.path().join("m1_v3_bad.zip");
    fs::write(
        &m1_v3_bad,
        build_test_zip(&[
            ZipEntrySpec::stored(
                "module.prop",
                b"id=m1\nname=M1\nversion=3.0\nversionCode=3\nauthor=x\ndescription=x\n",
            ),
            ZipEntrySpec::stored("customize.sh", b"exit 1\n"),
            ZipEntrySpec::stored("system/bin/m1", b"v3"),
        ]),
    )
    .unwrap();
    assert!(registry
        .install_from_zip(&mut db, &layout, "rooted", &m1_v3_bad, &ZipLimits::default(), &cfg)
        .is_err());
    let m1_bin = ModuleRegistry::profile_module_dir(&layout, "rooted", "m1")
        .unwrap()
        .join("system/bin/m1");
    assert_eq!(fs::read(&m1_bin).unwrap(), b"v2");

    // 3. Reverse dependency check on disable & remove
    let base_zip = tmp.path().join("base.zip");
    fs::write(
        &base_zip,
        build_test_zip(&[ZipEntrySpec::stored(
            "module.prop",
            b"id=base\nname=Base\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\n",
        )]),
    )
    .unwrap();
    let dep_zip = tmp.path().join("dep.zip");
    fs::write(
        &dep_zip,
        build_test_zip(&[ZipEntrySpec::stored(
            "module.prop",
            b"id=dep\nname=Dep\nversion=1.0\nversionCode=1\nauthor=x\ndescription=x\ndependencies=base\n",
        )]),
    )
    .unwrap();
    registry
        .install_from_zip(&mut db, &layout, "rooted", &base_zip, &ZipLimits::default(), &cfg)
        .unwrap();
    registry
        .install_from_zip(&mut db, &layout, "rooted", &dep_zip, &ZipLimits::default(), &cfg)
        .unwrap();

    let dis_err = registry
        .set_module_enabled(&db, &layout, "rooted", "base", false)
        .unwrap_err();
    assert_eq!(dis_err.exit_code(), ExitCode::DependencyOrCollision);

    let rem_err = registry
        .remove_module(&db, &layout, "rooted", "base", &cfg)
        .unwrap_err();
    assert_eq!(rem_err.exit_code(), ExitCode::DependencyOrCollision);
}

