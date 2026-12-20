use application_storage::app_storage::AppStorageStore;
use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use application_storage::profile::{ProfileError, ProfileKind, ProfileManager};
use application_storage::snapshot::{SnapshotKind, SnapshotManifest, SnapshotStore};
use tempfile::TempDir;

#[test]
fn layout_initializes_expected_directories_and_rejects_traversal() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();

    assert!(layout.runtime_system_dir().is_dir());
    assert!(layout.runtime_framework_dir().is_dir());
    assert!(layout.runtime_vendor_dir().is_dir());
    assert!(layout.runtime_native_bridge_dir().is_dir());
    assert!(layout.modules_dir().is_dir());
    assert!(layout.logs_dir().is_dir());
    assert!(layout.profiles_dir().join("default").is_dir());
    assert!(layout.profiles_dir().join("rooted").is_dir());
    assert!(layout.profiles_dir().join("custom").is_dir());
    assert!(layout.applications_dir().is_dir());

    assert!(layout.app_dir("../evil").is_err());
    assert!(layout.app_dir("a/b").is_err());
    assert!(layout.app_dir("").is_err());
}

#[test]
fn sqlite_schema_enforces_check_constraints() {
    let db = StateDb::open_in_memory().unwrap();

    // Invalid profile kind
    let bad_profile = db.conn().execute(
        "INSERT INTO profiles (id, name, kind, root_enabled, active, created_at)
         VALUES ('x', 'X', 'invalid_kind', 0, 0, '2026-01-01T00:00:00Z')",
        [],
    );
    assert!(bad_profile.is_err());

    // Invalid root_policies decision
    let bad_policy = db.conn().execute(
        "INSERT INTO root_policies (profile_id, package_name, uid, decision, updated_at)
         VALUES ('default', 'com.test', 1000, 'always_ignore', '2026-01-01T00:00:00Z')",
        [],
    );
    assert!(bad_policy.is_err());

    // Invalid snapshot kind
    let bad_snapshot = db.conn().execute(
        "INSERT INTO snapshots (id, profile_id, kind, manifest_json, created_at)
         VALUES ('s1', 'default', 'unknown_kind', '{}', '2026-01-01T00:00:00Z')",
        [],
    );
    assert!(bad_snapshot.is_err());
}

#[test]
fn profile_manager_default_unrooted_switching_and_delete_protection() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();
    let mut db = StateDb::open(&layout.state_db_path()).unwrap();

    let mut mgr = ProfileManager::new(&mut db, &layout);
    let def = mgr.ensure_default_profile().unwrap();
    assert_eq!(def.id, "default");
    assert_eq!(def.kind, ProfileKind::Default);
    assert!(!def.root_enabled);
    assert!(def.active);

    let rooted = mgr
        .create_profile("rooted", "Rooted Dev", ProfileKind::Rooted, true)
        .unwrap();
    assert!(rooted.root_enabled);
    assert!(!rooted.active);

    let switched = mgr.switch_profile("rooted").unwrap();
    assert!(switched.active);
    let active = mgr.get_active_profile().unwrap().unwrap();
    assert_eq!(active.id, "rooted");

    // Cannot delete default
    assert!(matches!(
        mgr.delete_profile("default"),
        Err(ProfileError::CannotDeleteDefault)
    ));

    // Deleting active rooted profile falls back to default
    mgr.delete_profile("rooted").unwrap();
    let active_after = mgr.get_active_profile().unwrap().unwrap();
    assert_eq!(active_after.id, "default");
    assert_eq!(mgr.list_profiles().unwrap().len(), 1);
}

#[test]
fn snapshot_and_app_storage_crud_isolation() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();
    let db = StateDb::open(&layout.state_db_path()).unwrap();

    // Snapshots
    let snaps = SnapshotStore::new(&db);
    let manifest = SnapshotManifest {
        active_modules: vec!["busybox-ndk".into()],
        root_enabled: true,
        notes: Some("pre-module snapshot".into()),
    };
    let created = snaps
        .create_snapshot("rooted", SnapshotKind::PreModule, &manifest)
        .unwrap();
    let fetched = snaps.get_snapshot(&created.id).unwrap().unwrap();
    assert_eq!(fetched.manifest, manifest);
    assert_eq!(snaps.list_snapshots("rooted").unwrap().len(), 1);

    // App storage
    let apps = AppStorageStore::new(&db, &layout);
    let rec = apps
        .upsert_application(
            "com.HoYoverse.hkrpgoversea",
            "2.7.0",
            270,
            "/tmp/hsr.apk",
            "deadbeef",
            "default",
            "arm64-v8a",
        )
        .unwrap();
    assert_eq!(rec.package_name, "com.HoYoverse.hkrpgoversea");
    let app_root = layout.app_dir("com.HoYoverse.hkrpgoversea").unwrap();
    assert!(app_root.join("apk").is_dir());
    assert!(app_root.join("data").is_dir());
    assert!(app_root.join("cache").is_dir());
    assert!(app_root.join("translated").is_dir());

    assert_eq!(apps.list_applications().unwrap().len(), 1);
    assert!(!apps.remove_application("rooted", "com.HoYoverse.hkrpgoversea").unwrap());
    assert!(app_root.exists());
    assert!(apps.remove_application("default", "com.HoYoverse.hkrpgoversea").unwrap());
    assert!(!app_root.exists());
    assert_eq!(apps.list_applications().unwrap().len(), 0);
}

#[test]
fn t5_s03_profile_delete_cascades_rows_and_dir() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path());
    layout.ensure_initialized().unwrap();
    let mut db = StateDb::open(&layout.state_db_path()).unwrap();

    {
        let mut mgr = ProfileManager::new(&mut db, &layout);
        mgr.create_profile("other", "Other", ProfileKind::Custom, false)
            .unwrap();
        mgr.create_profile("temp-prof", "Temp", ProfileKind::Rooted, true)
            .unwrap();
        mgr.switch_profile("temp-prof").unwrap();
    }

    db.conn()
        .execute(
            "INSERT INTO modules (id, version, version_code, name, author, description, dependencies_json, conflicts_json, enabled, profile_id, installed_at)
             VALUES ('m1', '1.0', 1, 'M1', 'A', 'D', '[]', '[]', 1, 'temp-prof', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    db.conn()
        .execute(
            "INSERT INTO root_policies (profile_id, package_name, uid, decision, updated_at)
             VALUES ('temp-prof', 'com.test', 10001, 'allow', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    SnapshotStore::new(&db)
        .create_snapshot(
            "temp-prof",
            SnapshotKind::Manual,
            &SnapshotManifest {
                active_modules: vec![],
                root_enabled: true,
                notes: None,
            },
        )
        .unwrap();

    assert!(layout.profile_dir("temp-prof").unwrap().is_dir());

    {
        let mut mgr = ProfileManager::new(&mut db, &layout);
        mgr.delete_profile("temp-prof").unwrap();
        // Since 'default' didn't exist, 'other' should have been promoted to active
        let active = mgr.get_active_profile().unwrap().unwrap();
        assert_eq!(active.id, "other");
    }

    assert!(!layout.profile_dir("temp-prof").unwrap().exists());
    let mod_cnt: i64 = db
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM modules WHERE profile_id = 'temp-prof'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let pol_cnt: i64 = db
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM root_policies WHERE profile_id = 'temp-prof'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let snap_cnt: i64 = db
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM snapshots WHERE profile_id = 'temp-prof'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mod_cnt, 0);
    assert_eq!(pol_cnt, 0);
    assert_eq!(snap_cnt, 0);
}

