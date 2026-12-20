use crate::error::PackageError;
use crate::manager::PackageManager;
use application_storage::db::StateDb;
use application_storage::layout::{validate_safe_segment, StorageLayout};
use application_storage::profile::ProfileManager;
use application_storage::snapshot::{SnapshotKind, SnapshotManifest, SnapshotRecord, SnapshotStore};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use translation_cache::{TranslationBackend, TranslationCacheStore};

/// Independent update domains separated by `DecoupledUpdateEngine` (`F-40`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateDomain {
    GameApk,
    GameAssets,
    AndroidFramework,
    RootSubsystem,
    Module,
    TranslationBackend,
}

impl UpdateDomain {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GameApk => "game_apk",
            Self::GameAssets => "game_assets",
            Self::AndroidFramework => "android_framework",
            Self::RootSubsystem => "root_subsystem",
            Self::Module => "module",
            Self::TranslationBackend => "translation_backend",
        }
    }
}

/// Specification of an update operation for a single [`UpdateDomain`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdatePayload {
    GameApk {
        apk_paths: Vec<PathBuf>,
    },
    GameAssets {
        package_name: String,
        asset_version: String,
    },
    AndroidFramework {
        version: String,
    },
    RootSubsystem {
        version: String,
    },
    Module {
        module_id: String,
        version: String,
    },
    TranslationBackend {
        backend: TranslationBackend,
        version: String,
    },
}

/// Receipt returned after applying a decoupled domain update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReceipt {
    pub domain: UpdateDomain,
    pub snapshot_id: String,
    pub cache_invalidated: bool,
    pub invalidated_entries: usize,
    pub notes: String,
}

/// Coordinates decoupled updates across `GameApk`, `GameAssets`, `AndroidFramework`,
/// `RootSubsystem`, `Module`, and `TranslationBackend` with pre-update snapshots and rollback (`F-40`).
#[derive(Debug, Default)]
pub struct DecoupledUpdateEngine;

impl DecoupledUpdateEngine {
    pub fn new() -> Self {
        Self
    }

    pub fn apply_update(
        &self,
        db: &mut StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        payload: UpdatePayload,
    ) -> Result<UpdateReceipt, PackageError> {
        validate_safe_segment(profile_id, "profile_id")?;

        let root_enabled = {
            let pm = ProfileManager::new(db, layout);
            pm.get_profile(profile_id)?
                .map(|p| p.root_enabled)
                .unwrap_or(false)
        };

        match payload {
            UpdatePayload::GameApk { apk_paths } => {
                let path_refs: Vec<&std::path::Path> =
                    apk_paths.iter().map(|p| p.as_path()).collect();
                let res = PackageManager::new().update_app(db, layout, profile_id, &path_refs)?;
                Ok(UpdateReceipt {
                    domain: UpdateDomain::GameApk,
                    snapshot_id: res.snapshot_id,
                    cache_invalidated: res.cache_invalidated,
                    invalidated_entries: usize::from(res.cache_invalidated),
                    notes: format!(
                        "Updated '{}' to version_code={} (native_libs_changed={})",
                        res.record.package_name, res.record.version_code, res.native_libs_changed
                    ),
                })
            }
            UpdatePayload::GameAssets {
                package_name,
                asset_version,
            } => {
                validate_safe_segment(&package_name, "package_name")?;
                let snap = SnapshotStore::new(db).create_snapshot(
                    profile_id,
                    SnapshotKind::PreRuntimeUpdate,
                    &SnapshotManifest {
                        active_modules: Vec::new(),
                        root_enabled,
                        notes: Some(format!(
                            "Pre-asset-update snapshot for '{package_name}' -> {asset_version}"
                        )),
                    },
                )?;
                // Game asset updates never invalidate native translation cache.
                Ok(UpdateReceipt {
                    domain: UpdateDomain::GameAssets,
                    snapshot_id: snap.id,
                    cache_invalidated: false,
                    invalidated_entries: 0,
                    notes: format!(
                        "Updated game assets for '{package_name}' to {asset_version} (translation cache preserved)"
                    ),
                })
            }
            UpdatePayload::AndroidFramework { version } => {
                let snap = SnapshotStore::new(db).create_snapshot(
                    profile_id,
                    SnapshotKind::PreRuntimeUpdate,
                    &SnapshotManifest {
                        active_modules: Vec::new(),
                        root_enabled,
                        notes: Some(format!("Pre-framework-update snapshot -> {version}")),
                    },
                )?;
                Ok(UpdateReceipt {
                    domain: UpdateDomain::AndroidFramework,
                    snapshot_id: snap.id,
                    cache_invalidated: false,
                    invalidated_entries: 0,
                    notes: format!("Recorded Android framework update to {version}"),
                })
            }
            UpdatePayload::RootSubsystem { version } => {
                let snap = SnapshotStore::new(db).create_snapshot(
                    profile_id,
                    SnapshotKind::PreRuntimeUpdate,
                    &SnapshotManifest {
                        active_modules: Vec::new(),
                        root_enabled,
                        notes: Some(format!("Pre-root-subsystem-update snapshot -> {version}")),
                    },
                )?;
                Ok(UpdateReceipt {
                    domain: UpdateDomain::RootSubsystem,
                    snapshot_id: snap.id,
                    cache_invalidated: false,
                    invalidated_entries: 0,
                    notes: format!("Recorded root subsystem update to {version}"),
                })
            }
            UpdatePayload::Module { module_id, version } => {
                let snap = SnapshotStore::new(db).create_snapshot(
                    profile_id,
                    SnapshotKind::PreModule,
                    &SnapshotManifest {
                        active_modules: vec![module_id.clone()],
                        root_enabled,
                        notes: Some(format!("Pre-module-update snapshot for '{module_id}' -> {version}")),
                    },
                )?;
                Ok(UpdateReceipt {
                    domain: UpdateDomain::Module,
                    snapshot_id: snap.id,
                    cache_invalidated: false,
                    invalidated_entries: 0,
                    notes: format!("Recorded module '{module_id}' update to {version}"),
                })
            }
            UpdatePayload::TranslationBackend { backend, version } => {
                let snap = SnapshotStore::new(db).create_snapshot(
                    profile_id,
                    SnapshotKind::PreRuntimeUpdate,
                    &SnapshotManifest {
                        active_modules: Vec::new(),
                        root_enabled,
                        notes: Some(format!(
                            "Pre-translator-update snapshot for '{}' -> {version}",
                            backend.as_str()
                        )),
                    },
                )?;
                let cache = TranslationCacheStore::new(db, layout);
                let removed = cache.invalidate_backend(backend)?;
                Ok(UpdateReceipt {
                    domain: UpdateDomain::TranslationBackend,
                    snapshot_id: snap.id,
                    cache_invalidated: removed > 0,
                    invalidated_entries: removed,
                    notes: format!(
                        "Updated translation backend '{}' to {version}; invalidated {removed} cached artifacts",
                        backend.as_str()
                    ),
                })
            }
        }
    }

    /// Retrieves a pre-update snapshot record for rollback verification.
    pub fn rollback_snapshot(
        &self,
        db: &StateDb,
        snapshot_id: &str,
    ) -> Result<SnapshotRecord, PackageError> {
        SnapshotStore::new(db)
            .get_snapshot(snapshot_id)?
            .ok_or_else(|| PackageError::Validation(format!("snapshot '{snapshot_id}' not found")))
    }
}
