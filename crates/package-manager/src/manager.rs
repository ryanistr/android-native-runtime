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

        let bundle = parse_app_bundle(apk_paths)?;
        let pkg = &bundle.base.package_name;

        let storage = AppStorageStore::new(db, layout);
        if storage.get_application(pkg)?.is_some() {
            return Err(PackageError::DependencyOrCollision(format!(
                "package '{pkg}' is already installed; use update_app instead"
            )));
        }

        let app_dirs = storage.ensure_app_dirs(pkg)?;
        let installed_apks = copy_apks_untouched(&app_dirs.apk, apk_paths)?;
        save_native_libs_manifest(&app_dirs.apk, &bundle.merged_native_libs)?;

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

        let bundle = parse_app_bundle(apk_paths)?;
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

        let storage = AppStorageStore::new(db, layout);
        let app_dirs = storage.ensure_app_dirs(pkg)?;

        let old_libs = load_native_libs_manifest(&app_dirs.apk)?;
        let native_libs_changed = native_libs_differ(&old_libs, &bundle.merged_native_libs);

        let cache_invalidated = if native_libs_changed {
            let cache = TranslationCacheStore::new(db, layout);
            let _removed = cache.invalidate_package(pkg)?;
            true
        } else {
            false
        };

        let installed_apks = copy_apks_untouched(&app_dirs.apk, apk_paths)?;
        save_native_libs_manifest(&app_dirs.apk, &bundle.merged_native_libs)?;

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
        package_name: &str,
    ) -> Result<bool, PackageError> {
        validate_safe_segment(package_name, "package_name")?;
        let cache = TranslationCacheStore::new(db, layout);
        let _ = cache.invalidate_package(package_name)?;
        let removed = AppStorageStore::new(db, layout).remove_application(package_name)?;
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
            Ok(all.into_iter().filter(|a| a.profile_id == pid).collect())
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

fn copy_apks_untouched(apk_dir: &Path, apk_paths: &[&Path]) -> Result<Vec<PathBuf>, PackageError> {
    fs::create_dir_all(apk_dir)?;
    let stage_dir = tempfile::Builder::new()
        .prefix(".apk_stage_")
        .tempdir_in(apk_dir)?;

    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(apk_paths.len());
    for (idx, src) in apk_paths.iter().enumerate() {
        let dest_name = if idx == 0 {
            let ext = src
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("apk");
            format!("base.{ext}")
        } else {
            let stem = src
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("split.apk");
            format!("split_{idx}_{stem}")
        };
        let stage_path = stage_dir.path().join(&dest_name);
        fs::copy(src, &stage_path)?;
        staged.push((stage_path, apk_dir.join(dest_name)));
    }

    // All copies succeeded; now remove old .apk files and move staged APKs into place
    if apk_dir.is_dir() {
        for entry in fs::read_dir(apk_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("apk"))
                    .unwrap_or(false)
            {
                let _ = fs::remove_file(path);
            }
        }
    }

    let mut installed = Vec::with_capacity(staged.len());
    for (stage_path, dest) in staged {
        fs::rename(&stage_path, &dest)?;
        installed.push(dest);
    }
    Ok(installed)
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
