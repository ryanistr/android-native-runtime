use crate::apk::{parse_app_bundle, NativeLibEntry, ParsedAppBundle};
use crate::error::PackageError;
use crate::signature::{ensure_signature_preservation_allowed, verify_matching_signature};
use application_storage::app_storage::{AppRecord, AppStorageStore};
use application_storage::db::StateDb;
use application_storage::layout::{validate_safe_segment, StorageLayout};
use application_storage::profile::ProfileManager;
use application_storage::snapshot::{SnapshotKind, SnapshotManifest, SnapshotStore};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use translation_cache::TranslationCacheStore;

const NATIVE_LIBS_MANIFEST: &str = "native-libs.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallResult {
    pub record: AppRecord,
    pub installed_apks: Vec<PathBuf>,
    pub native_libs: Vec<NativeLibEntry>,
    pub cache_invalidated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub record: AppRecord,
    pub previous_version_code: i64,
    pub snapshot_id: String,
    pub native_libs_changed: bool,
    pub cache_invalidated: bool,
    pub installed_apks: Vec<PathBuf>,
}

/// Manages APK and split-APK installation, signature-verified updates, incremental
/// translation cache invalidation, and uninstallation (`F-12`, `F-40`, `F-62`).
#[derive(Debug, Default)]
pub struct PackageManager;

impl PackageManager {
    pub fn new() -> Self {
        Self
    }

    /// Installs a base APK and optional split APKs (or a `.xapk`/`.apks` bundle) into `profile_id`.
    /// Preserves original APK bytes untouched under `applications/<pkg>/apk/`.
    pub fn install_app(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        apk_paths: &[&Path],
    ) -> Result<InstallResult, PackageError> {
        validate_safe_segment(profile_id, "profile_id")?;
        ensure_signature_preservation_allowed()?;

        let staged = StagedPackage::prepare(layout, apk_paths)?;
        let bundle = parse_app_bundle(
            &staged
                .files
                .iter()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
        )?;
        let pkg = &bundle.base.package_name;

        let tx = db.conn().unchecked_transaction()?;
        let storage = AppStorageStore::new(db, layout);
        if storage.get_application(pkg)?.is_some() {
            return Err(PackageError::DependencyOrCollision(format!(
                "package '{pkg}' is already installed; use update_app instead"
            )));
        }

        let app_dirs = storage.ensure_app_dirs(pkg)?;
        let installed_apks = staged.destinations(&app_dirs.apk);
        save_native_libs_manifest(staged.dir.path(), &bundle.merged_native_libs)?;

        let primary_apk_path = installed_apks
            .first()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let record = storage.upsert_application(
            pkg,
            &bundle.base.version_name,
            bundle.base.version_code,
            &primary_apk_path,
            &bundle.base.sig_sha256,
            profile_id,
            &bundle.primary_abi,
        )?;

        staged.publish(&app_dirs.apk, tx)?;
        Ok(InstallResult {
            record,
            installed_apks,
            native_libs: bundle.merged_native_libs.into_values().collect(),
            cache_invalidated: false,
        })
    }

    /// Updates an already-installed application:
    /// - Verifies signature matches the installed `sig_sha256` (`ExitCode::PolicyViolation = 3`)
    /// - Enforces non-downgrade (`ExitCode::DependencyOrCollision = 4`)
    /// - Creates a `SnapshotKind::PreRuntimeUpdate` snapshot
    /// - Incrementally invalidates `TranslationCacheStore::invalidate_package()` ONLY if `lib/<abi>/*.so` digests changed
    /// - Preserves new original APK bytes untouched in `applications/<pkg>/apk/`
    pub fn update_app(
        &self,
        db: &mut StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        apk_paths: &[&Path],
    ) -> Result<UpdateResult, PackageError> {
        validate_safe_segment(profile_id, "profile_id")?;
        ensure_signature_preservation_allowed()?;

        let staged = StagedPackage::prepare(layout, apk_paths)?;
        let bundle = parse_app_bundle(
            &staged
                .files
                .iter()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
        )?;
        let pkg = &bundle.base.package_name;

        let existing = AppStorageStore::new(db, layout)
            .get_application(pkg)?
            .ok_or_else(|| {
                PackageError::Validation(format!(
                    "package '{pkg}' is not installed; install it before updating"
                ))
            })?;

        if existing.profile_id != profile_id {
            return Err(PackageError::DependencyOrCollision(format!(
                "package '{pkg}' belongs to profile '{}', cannot update under profile '{profile_id}'",
                existing.profile_id
            )));
        }

        verify_matching_signature(
            &existing.sig_sha256,
            &bundle.base.sig_sha256,
            &format!("update for '{pkg}'"),
        )?;

        if bundle.base.version_code < existing.version_code {
            return Err(PackageError::DependencyOrCollision(format!(
                "downgrade rejected for '{pkg}': installed version_code={} > new version_code={}",
                existing.version_code, bundle.base.version_code
            )));
        }

        let root_enabled = {
            let pm = ProfileManager::new(db, layout);
            pm.get_profile(profile_id)?
                .map(|p| p.root_enabled)
                .unwrap_or(false)
        };

        let snapshot = SnapshotStore::new(db).create_snapshot(
            profile_id,
            SnapshotKind::PreRuntimeUpdate,
            &SnapshotManifest {
                active_modules: Vec::new(),
                root_enabled,
                notes: Some(format!(
                    "Pre-update snapshot for '{pkg}' ({} -> {})",
                    existing.version_code, bundle.base.version_code
                )),
            },
        )?;

        let tx = db.conn().unchecked_transaction()?;
        let storage = AppStorageStore::new(db, layout);
        let app_dirs = storage.ensure_app_dirs(pkg)?;

        if storage.get_application(pkg)?.as_ref() != Some(&existing) {
            return Err(PackageError::DependencyOrCollision(
                "package changed during update".into(),
            ));
        }
        let old_libs = load_native_libs_manifest(&app_dirs.apk)?;
        let native_libs_changed = native_libs_differ(&old_libs, &bundle.merged_native_libs);

        let cache_invalidated = if native_libs_changed {
            let cache = TranslationCacheStore::new(db, layout);
            let _removed = cache.invalidate_package(pkg)?;
            true
        } else {
            false
        };

        let installed_apks = staged.destinations(&app_dirs.apk);
        save_native_libs_manifest(staged.dir.path(), &bundle.merged_native_libs)?;

        let primary_apk_path = installed_apks
            .first()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let record = storage.upsert_application(
            pkg,
            &bundle.base.version_name,
            bundle.base.version_code,
            &primary_apk_path,
            &bundle.base.sig_sha256,
            profile_id,
            &bundle.primary_abi,
        )?;

        staged.publish(&app_dirs.apk, tx)?;
        Ok(UpdateResult {
            record,
            previous_version_code: existing.version_code,
            snapshot_id: snapshot.id,
            native_libs_changed,
            cache_invalidated,
            installed_apks,
        })
    }

    pub fn uninstall_app(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package_name: &str,
    ) -> Result<bool, PackageError> {
        validate_safe_segment(package_name, "package_name")?;
        let tx = db.conn().unchecked_transaction()?;
        let Some(record) = self.get_app(db, layout, package_name)? else {
            return Ok(false);
        };
        if record.profile_id != profile {
            return Err(PackageError::PolicyViolation(
                "package belongs to another profile".into(),
            ));
        }
        let cache = TranslationCacheStore::new(db, layout);
        let _ = cache.invalidate_package(package_name)?;
        let removed = AppStorageStore::new(db, layout).remove_application(profile, package_name)?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn list_apps(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile_id: Option<&str>,
    ) -> Result<Vec<AppRecord>, PackageError> {
        let all = AppStorageStore::new(db, layout).list_applications()?;
        if let Some(pid) = profile_id {
            validate_safe_segment(pid, "profile_id")?;
            let mut visible = Vec::new();
            for record in all {
                if record.profile_id == pid || self.is_shared(db, &record.package_name, pid)? {
                    visible.push(record);
                }
            }
            Ok(visible)
        } else {
            Ok(all)
        }
    }

    pub fn get_app(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        package_name: &str,
    ) -> Result<Option<AppRecord>, PackageError> {
        validate_safe_segment(package_name, "package_name")?;
        Ok(AppStorageStore::new(db, layout).get_application(package_name)?)
    }

    pub fn read_native_libs_manifest(
        layout: &StorageLayout,
        package_name: &str,
    ) -> Result<BTreeMap<String, NativeLibEntry>, PackageError> {
        validate_safe_segment(package_name, "package_name")?;
        let apk_dir = layout.app_dir(package_name)?.join("apk");
        load_native_libs_manifest(&apk_dir)
    }
}

// Verify private copies and publish those same bytes, even if the original
// paths change while the verifier is running.
struct StagedPackage {
    dir: tempfile::TempDir,
    files: Vec<PathBuf>,
}
impl StagedPackage {
    fn prepare(layout: &StorageLayout, sources: &[&Path]) -> Result<Self, PackageError> {
        fs::create_dir_all(layout.applications_dir())?;
        let dir = tempfile::Builder::new()
            .prefix(".staged-")
            .tempdir_in(layout.applications_dir())?;
        let mut files = Vec::new();
        for (i, src) in sources.iter().enumerate() {
            let ext = src
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("apk")
                .to_ascii_lowercase();
            let name = if i == 0 {
                format!("base.{ext}")
            } else {
                format!("split_{i}.apk")
            };
            let path = dir.path().join(name);
            fs::copy(src, &path)?;
            files.push(path);
        }
        Ok(Self { dir, files })
    }
    fn destinations(&self, dir: &Path) -> Vec<PathBuf> {
        self.files
            .iter()
            .map(|p| dir.join(p.file_name().unwrap()))
            .collect()
    }
    fn publish(self, live: &Path, tx: rusqlite::Transaction<'_>) -> Result<(), PackageError> {
        let backup = live.with_file_name("apk.previous");
        if backup.try_exists()? {
            return Err(PackageError::DependencyOrCollision(
                "previous APK backup needs reconciliation".into(),
            ));
        }
        fs::rename(live, &backup)?;
        if let Err(e) = fs::rename(self.dir.path(), live) {
            fs::rename(backup, live)?;
            return Err(e.into());
        }
        if let Err(e) = tx.commit() {
            fs::rename(live, self.dir.path())?;
            fs::rename(backup, live)?;
            return Err(e.into());
        }
        fs::remove_dir_all(backup)?;
        Ok(())
    }
}

fn save_native_libs_manifest(
    apk_dir: &Path,
    libs: &BTreeMap<String, NativeLibEntry>,
) -> Result<(), PackageError> {
    let manifest_path = apk_dir.join(NATIVE_LIBS_MANIFEST);
    let json = serde_json::to_string_pretty(libs)?;
    fs::write(manifest_path, json)?;
    Ok(())
}

fn load_native_libs_manifest(
    apk_dir: &Path,
) -> Result<BTreeMap<String, NativeLibEntry>, PackageError> {
    let manifest_path = apk_dir.join(NATIVE_LIBS_MANIFEST);
    if !manifest_path.is_file() {
        return Ok(BTreeMap::new());
    }
    let raw = fs::read_to_string(manifest_path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn native_libs_differ(
    old_libs: &BTreeMap<String, NativeLibEntry>,
    new_libs: &BTreeMap<String, NativeLibEntry>,
) -> bool {
    if old_libs.len() != new_libs.len() {
        return true;
    }
    for (path, new_entry) in new_libs {
        match old_libs.get(path) {
            Some(old_entry) if old_entry.sha256 == new_entry.sha256 => {}
            _ => return true,
        }
    }
    false
}

/// Helper to summarize a parsed bundle's native library count.
pub fn bundle_native_lib_count(bundle: &ParsedAppBundle) -> usize {
    bundle.merged_native_libs.len()
}
