use crate::apk::parse_apk_file;
use crate::error::PackageError;
use crate::signature::verify_matching_signature;
use application_storage::app_storage::AppStorageStore;
use application_storage::db::StateDb;
use application_storage::layout::{validate_safe_segment, StorageLayout};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Entry reported by Android Package Manager Service (PMS) inside the runtime container (`F-62`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PmsPackageEntry {
    pub package_name: String,
    pub version_name: String,
    pub version_code: i64,
    pub apk_path: String,
    pub sig_sha256: String,
    pub abi: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PmsSyncSource {
    AndroidPms,
    LocalApkFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PmsSyncReport {
    pub source: PmsSyncSource,
    pub synced_count: usize,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub skipped: Vec<String>,
}

/// Reconciles Android PMS package entries into `StateDb` (`applications` table).
/// When `pms_entries` is `None` (e.g., Play Store / PMS unavailable), falls back to scanning
/// local APKs under `applications/*/apk/*.apk` (`F-62`).
pub fn sync_pms_library(
    db: &StateDb,
    layout: &StorageLayout,
    profile_id: &str,
    pms_entries: Option<&[PmsPackageEntry]>,
) -> Result<PmsSyncReport, PackageError> {
    validate_safe_segment(profile_id, "profile_id")?;
    let storage = AppStorageStore::new(db, layout);

    match pms_entries {
        Some(entries) => {
            let mut added = Vec::new();
            let mut updated = Vec::new();
            let mut skipped = Vec::new();

            for entry in entries {
                validate_safe_segment(&entry.package_name, "package_name")?;
                match storage.get_application(&entry.package_name)? {
                    None => {
                        storage.upsert_application(
                            &entry.package_name,
                            &entry.version_name,
                            entry.version_code,
                            &entry.apk_path,
                            &entry.sig_sha256,
                            profile_id,
                            &entry.abi,
                        )?;
                        added.push(entry.package_name.clone());
                    }
                    Some(existing) if existing.profile_id != profile_id => continue,
                    Some(existing) => {
                        verify_matching_signature(
                            &existing.sig_sha256,
                            &entry.sig_sha256,
                            &format!("PMS sync for '{}'", entry.package_name),
                        )?;
                        if existing.version_code != entry.version_code {
                            storage.upsert_application(
                                &entry.package_name,
                                &entry.version_name,
                                entry.version_code,
                                &entry.apk_path,
                                &entry.sig_sha256,
                                profile_id,
                                &entry.abi,
                            )?;
                            updated.push(entry.package_name.clone());
                        } else {
                            skipped.push(entry.package_name.clone());
                        }
                    }
                }
            }

            Ok(PmsSyncReport {
                source: PmsSyncSource::AndroidPms,
                synced_count: added.len() + updated.len(),
                added,
                updated,
                skipped,
            })
        }
        None => sync_from_local_apks(&storage, layout, profile_id),
    }
}

fn sync_from_local_apks(
    storage: &AppStorageStore<'_>,
    layout: &StorageLayout,
    profile_id: &str,
) -> Result<PmsSyncReport, PackageError> {
    let apps_dir = layout.applications_dir();
    let mut added = Vec::new();
    let mut updated = Vec::new();
    let mut skipped = Vec::new();

    if !apps_dir.is_dir() {
        return Ok(PmsSyncReport {
            source: PmsSyncSource::LocalApkFallback,
            synced_count: 0,
            added,
            updated,
            skipped,
        });
    }

    let mut pkg_dirs: Vec<PathBuf> = fs::read_dir(&apps_dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_dir())
        .collect();
    pkg_dirs.sort();

    for pkg_dir in pkg_dirs {
        let Some(name)=pkg_dir.file_name().and_then(|n|n.to_str()) else {continue;};
        if name.starts_with('.') || pkg_dir.is_symlink() || pkg_dir.join("apk.previous").try_exists()? {continue;}
        match storage.get_application(name)? {
            Some(record) if record.profile_id!=profile_id=>continue,
            None if profile_id!="default" || pkg_dir.join("data").try_exists()?=>continue,
            _=>{}
        }
        let apk_dir = pkg_dir.join("apk");
        if !apk_dir.is_dir() {
            continue;
        }
        let base_apk = apk_dir.join("base.apk");
        let candidate = if base_apk.is_file() {
            Some(base_apk)
        } else {
            fs::read_dir(&apk_dir)?
                .filter_map(|e| e.ok().map(|x| x.path()))
                .find(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.eq_ignore_ascii_case("apk"))
                            .unwrap_or(false)
                })
        };

        let Some(apk_path) = candidate else {
            continue;
        };
        let parsed = parse_apk_file(&apk_path)?;
        if parsed.is_split {return Err(PackageError::Validation("missing base APK".into()));}
        if pkg_dir.file_name() != Some(parsed.package_name.as_ref()) {return Err(PackageError::PolicyViolation("package directory mismatch".into()));}
        let apk_path_str = apk_path.to_string_lossy().to_string();

        match storage.get_application(&parsed.package_name)? {
            None => {
                storage.upsert_application(
                    &parsed.package_name,
                    &parsed.version_name,
                    parsed.version_code,
                    &apk_path_str,
                    &parsed.sig_sha256,
                    profile_id,
                    &parsed.primary_abi,
                )?;
                added.push(parsed.package_name);
            }
            Some(existing) if existing.profile_id != profile_id => continue,
                    Some(existing) => {
                verify_matching_signature(
                    &existing.sig_sha256,
                    &parsed.sig_sha256,
                    &format!("local APK rescan for '{}'", parsed.package_name),
                )?;
                if existing.version_code>parsed.version_code{return Err(PackageError::PolicyViolation("local downgrade rejected".into()));}
                if existing.version_code != parsed.version_code {
                    storage.upsert_application(
                        &parsed.package_name,
                        &parsed.version_name,
                        parsed.version_code,
                        &apk_path_str,
                        &parsed.sig_sha256,
                        profile_id,
                        &parsed.primary_abi,
                    )?;
                    updated.push(parsed.package_name);
                } else {
                    skipped.push(parsed.package_name);
                }
            }
        }
    }

    Ok(PmsSyncReport {
        source: PmsSyncSource::LocalApkFallback,
        synced_count: added.len() + updated.len(),
        added,
        updated,
        skipped,
    })
}
