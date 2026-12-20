use crate::error::ModuleError;
use crate::registry::ModuleRegistry;
use application_storage::db::StateDb;
use application_storage::layout::{validate_safe_segment, StorageLayout};
use application_storage::snapshot::{SnapshotKind, SnapshotManifest, SnapshotRecord, SnapshotStore};
use rusqlite::params;
use runtime_core::lifecycle::{BootState, LifecycleManager};
use std::collections::BTreeSet;
use std::fs;

/// Manages `PreModule` / `SafeMode` snapshots, boot-timeout Safe Mode transitions,
/// and atomic snapshot rollback (F-34).
pub struct RecoveryManager;

impl RecoveryManager {
    pub fn create_pre_module_snapshot(
        db: &StateDb,
        profile_id: &str,
        active_modules: Vec<String>,
        root_enabled: bool,
        notes: Option<String>,
    ) -> Result<SnapshotRecord, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let manifest = SnapshotManifest {
            active_modules,
            root_enabled,
            notes,
        };
        Ok(SnapshotStore::new(db).create_snapshot(
            profile_id,
            SnapshotKind::PreModule,
            &manifest,
        )?)
    }

    pub fn create_safe_mode_snapshot(
        db: &StateDb,
        profile_id: &str,
        active_modules: Vec<String>,
        root_enabled: bool,
        reason: impl Into<String>,
    ) -> Result<SnapshotRecord, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let manifest = SnapshotManifest {
            active_modules,
            root_enabled,
            notes: Some(reason.into()),
        };
        Ok(SnapshotStore::new(db).create_snapshot(
            profile_id,
            SnapshotKind::SafeMode,
            &manifest,
        )?)
    }

    /// Handles a `sys.boot_completed=1` timeout by advancing `LifecycleManager::record_boot_timeout()`.
    /// When `BootState::SafeMode` is entered, records a `SafeMode` snapshot in `state.db`.
    pub fn handle_boot_timeout(
        db: &StateDb,
        lifecycle: &mut LifecycleManager,
        profile_id: &str,
        active_modules: Vec<String>,
        root_enabled: bool,
    ) -> Result<BootState, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let state = lifecycle.record_boot_timeout();
        if matches!(state, BootState::SafeMode) {
            let reason = lifecycle
                .last_error()
                .unwrap_or("boot timeout triggered Safe Mode")
                .to_string();
            Self::create_safe_mode_snapshot(db, profile_id, active_modules, root_enabled, reason)?;
        }
        Ok(state)
    }

    /// Atomically rolls back `profile_id`'s module enabled states and `root_enabled` flag
    /// to match `snapshot_id`.
    pub fn rollback_to_snapshot(
        db: &mut StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        snapshot_id: &str,
    ) -> Result<SnapshotRecord, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;

        let record = SnapshotStore::new(db)
            .get_snapshot(snapshot_id)?
            .ok_or_else(|| ModuleError::Validation(format!("snapshot '{snapshot_id}' not found")))?;

        if record.profile_id != profile_id {
            return Err(ModuleError::PolicyViolation(format!(
                "snapshot '{snapshot_id}' belongs to profile '{}', not '{profile_id}'",
                record.profile_id
            )));
        }

        let target_enabled: BTreeSet<&str> = record
            .manifest
            .active_modules
            .iter()
            .map(|s| s.as_str())
            .collect();

        let module_ids: Vec<String> = {
            let mut stmt = db
                .conn()
                .prepare("SELECT id FROM modules WHERE profile_id = ?1")?;
            let rows = stmt.query_map(params![profile_id], |r| r.get::<_, String>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        };

        let tx = db.conn_mut().transaction()?;
        for id in &module_ids {
            let enabled = if target_enabled.contains(id.as_str()) {
                1i64
            } else {
                0i64
            };
            tx.execute(
                "UPDATE modules SET enabled = ?1 WHERE id = ?2 AND profile_id = ?3",
                params![enabled, id, profile_id],
            )?;
        }
        tx.execute(
            "UPDATE profiles SET root_enabled = ?1 WHERE id = ?2",
            params![
                if record.manifest.root_enabled { 1i64 } else { 0i64 },
                profile_id
            ],
        )?;
        tx.commit()?;

        for id in &module_ids {
            let mod_dir = ModuleRegistry::profile_module_dir(layout, profile_id, id)?;
            if mod_dir.is_dir() {
                let disable_marker = mod_dir.join("disable");
                if target_enabled.contains(id.as_str()) {
                    if disable_marker.exists() {
                        fs::remove_file(&disable_marker)?;
                    }
                } else {
                    fs::write(&disable_marker, b"")?;
                }
            }
        }

        Ok(record)
    }
}
