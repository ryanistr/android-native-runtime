use crate::customize::{declares_skipunzip, run_customize_sh, run_uninstall_sh, CustomizeConfig};
use crate::error::ModuleError;
use crate::module_prop::{validate_module_id, ModuleProp, ModuleStructure};
use crate::resolver::{resolve_modules, ModuleNode};
use crate::zip_extract::{extract_zip_safe, ZipLimits};
use application_storage::db::StateDb;
use application_storage::layout::{validate_safe_segment, StorageLayout};
use application_storage::profile::ProfileManager;
use application_storage::snapshot::{SnapshotKind, SnapshotManifest, SnapshotStore};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Persistent record for a module installed in a specific profile (`modules` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRecord {
    pub id: String,
    pub version: String,
    pub version_code: i64,
    pub name: String,
    pub author: String,
    pub description: String,
    pub dependencies: Vec<String>,
    pub conflicts: Vec<String>,
    pub enabled: bool,
    pub profile_id: String,
    pub installed_at: String,
}

/// Manages per-profile module installation, updates, enable/disable, removal,
/// `PreModule` snapshots, and `pending_restart` state (F-33, F-63).
#[derive(Debug, Default)]
pub struct ModuleRegistry {
    pending_restart: bool,
}

impl ModuleRegistry {
    pub fn new() -> Self {
        Self {
            pending_restart: false,
        }
    }

    pub fn is_pending_restart(&self) -> bool {
        self.pending_restart
    }

    pub fn clear_pending_restart(&mut self) {
        self.pending_restart = false;
    }

    /// Returns `root/modules/<profile_id>/<module_id>`.
    pub fn profile_module_dir(
        layout: &StorageLayout,
        profile_id: &str,
        module_id: &str,
    ) -> Result<PathBuf, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_module_id(module_id)?;
        Ok(layout.modules_dir().join(profile_id).join(module_id))
    }

    pub fn list_modules(
        &self,
        db: &StateDb,
        profile_id: &str,
    ) -> Result<Vec<ModuleRecord>, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let mut stmt = db.conn().prepare(
            "SELECT id, version, version_code, name, author, description,
                    dependencies_json, conflicts_json, enabled, profile_id, installed_at
             FROM modules
             WHERE profile_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![profile_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
            ))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                version,
                version_code,
                name,
                author,
                description,
                deps_json,
                conflicts_json,
                enabled,
                profile_id,
                installed_at,
            ) = row?;
            out.push(ModuleRecord {
                id,
                version,
                version_code,
                name,
                author,
                description,
                dependencies: serde_json::from_str(&deps_json)?,
                conflicts: serde_json::from_str(&conflicts_json)?,
                enabled: enabled != 0,
                profile_id,
                installed_at,
            });
        }
        Ok(out)
    }

    pub fn get_module(
        &self,
        db: &StateDb,
        profile_id: &str,
        module_id: &str,
    ) -> Result<Option<ModuleRecord>, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_module_id(module_id)?;
        let row = db
            .conn()
            .query_row(
                "SELECT id, version, version_code, name, author, description,
                        dependencies_json, conflicts_json, enabled, profile_id, installed_at
                 FROM modules
                 WHERE id = ?1 AND profile_id = ?2",
                params![module_id, profile_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, String>(10)?,
                    ))
                },
            )
            .optional()?;

        match row {
            Some((
                id,
                version,
                version_code,
                name,
                author,
                description,
                deps_json,
                conflicts_json,
                enabled,
                profile_id,
                installed_at,
            )) => Ok(Some(ModuleRecord {
                id,
                version,
                version_code,
                name,
                author,
                description,
                dependencies: serde_json::from_str(&deps_json)?,
                conflicts: serde_json::from_str(&conflicts_json)?,
                enabled: enabled != 0,
                profile_id,
                installed_at,
            })),
            None => Ok(None),
        }
    }

    /// Installs or updates a module from a local ZIP archive into `profile_id`.
    /// Creates a `PreModule` snapshot before modifying state, validates dependencies/collisions,
    /// executes `customize.sh` strictly in `run_in_userns`, and sets `pending_restart = true`.
    pub fn install_from_zip(
        &mut self,
        db: &mut StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        zip_path: &Path,
        limits: &ZipLimits,
        customize_cfg: &CustomizeConfig,
    ) -> Result<ModuleRecord, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;

        let profile_root_enabled = {
            let pm = ProfileManager::new(db, layout);
            pm.get_profile(profile_id)?
                .map(|p| p.root_enabled)
                .unwrap_or(false)
        };

        // 1. Safe ZIP extraction into a staging directory.
        let stage_parent = layout.modules_dir().join(".staging");
        fs::create_dir_all(&stage_parent)?;
        let staging_dir = TempDir::new_in(&stage_parent)?;
        extract_zip_safe(zip_path, staging_dir.path(), limits)?;

        // 2. Parse module.prop and inspect structure.
        let prop = ModuleProp::from_file(&staging_dir.path().join("module.prop"))?;
        let structure = ModuleStructure::inspect(staging_dir.path())?;
        if structure.has_customize_sh && (customize_cfg.block_lifecycle_scripts || profile_id=="default" || !profile_root_enabled) {
            return Err(ModuleError::PolicyViolation("Installation scripts require enabled profile policy outside safe mode".into()));
        }
        let enabled = !structure.is_disabled && !structure.is_removed;

        // 3. Check dependency/conflict/file-collision graph against existing modules in profile.
        let existing_records = self.list_modules(db, profile_id)?;
        let mut nodes = Vec::new();
        for rec in &existing_records {
            if rec.id == prop.id {
                continue;
            }
            let mod_dir = Self::profile_module_dir(layout, profile_id, &rec.id)?;
            let sys_files = if mod_dir.join("module.prop").is_file() {
                ModuleStructure::inspect(&mod_dir)?.system_files
            } else {
                Vec::new()
            };
            nodes.push(ModuleNode {
                id: rec.id.clone(),
                dependencies: rec.dependencies.clone(),
                conflicts: rec.conflicts.clone(),
                enabled: rec.enabled,
                system_files: sys_files,
            });
        }
        nodes.push(ModuleNode {
            id: prop.id.clone(),
            dependencies: prop.dependencies.clone(),
            conflicts: prop.conflicts.clone(),
            enabled,
            system_files: structure.system_files.clone(),
        });
        let _order = resolve_modules(&nodes)?;

        // 4. Create PreModule snapshot BEFORE mutating profile module directory or DB.
        let active_modules: Vec<String> = existing_records
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.id.clone())
            .collect();
        let manifest = SnapshotManifest {
            active_modules,
            root_enabled: profile_root_enabled,
            notes: Some(format!("Pre-install snapshot before '{}' v{}", prop.id, prop.version)),
        };
        SnapshotStore::new(db).create_snapshot(profile_id, SnapshotKind::PreModule, &manifest)?;

        // 5. Populate target directory root/modules/<profile_id>/<module_id>,
        //    preserving any previous working version in backup_dir until install succeeds.
        let target_dir = Self::profile_module_dir(layout, profile_id, &prop.id)?;
        let backup_dir = TempDir::new_in(&stage_parent)?;
        let backup_path = backup_dir.path().join("prev");
        let had_existing = target_dir.exists();
        if had_existing {
            fs::rename(&target_dir, &backup_path)?;
        }
        let restore_backup = |target: &Path| {
            let _ = fs::remove_dir_all(target);
            if had_existing && backup_path.exists() {
                let _ = fs::rename(&backup_path, target);
            }
        };

        if let Err(err) = copy_dir_recursive(staging_dir.path(), &target_dir) {
            restore_backup(&target_dir);
            return Err(err);
        }

        // 6. Execute customize.sh inside sandbox if present, then re-validate structure & collisions.
        if structure.has_customize_sh {
            let tmp_dir = TempDir::new_in(&stage_parent)?;
            // Magisk semantics: SKIPUNZIP=1 leaves only module.prop and customize.sh
            // in $MODPATH; the script extracts whatever else it needs from $ZIPFILE.
            if declares_skipunzip(&target_dir) {
                for entry in fs::read_dir(&target_dir)? {
                    let entry = entry?;
                    let name = entry.file_name();
                    if name != "module.prop" && name != "customize.sh" {
                        let path = entry.path();
                        if path.is_dir() {
                            fs::remove_dir_all(&path)?;
                        } else {
                            fs::remove_file(&path)?;
                        }
                    }
                }
            }
            if target_dir.join("module.prop").is_file() {
                fs::copy(target_dir.join("module.prop"), tmp_dir.path().join("module.prop"))?;
            }
            let mut cfg = customize_cfg.clone();
            cfg.zipfile = Some(zip_path.to_path_buf());
            cfg.guest_data_dir = Some(layout.profile_dir(profile_id)?.join("android-rooted"));
            let guest_data = cfg.guest_data_dir.as_ref().unwrap();
            for rel in [
                "adb/modules",
                "adb/modules_update",
                "adb/post-fs-data.d",
                "adb/post-mount.d",
                "adb/service.d",
                "adb/magisk",
                "adb/tricky_store",
            ] {
                fs::create_dir_all(guest_data.join(rel))?;
            }
            if let Err(err) = run_customize_sh(&target_dir, tmp_dir.path(), &cfg) {
                restore_backup(&target_dir);
                return Err(err);
            }

            let post_prop = match ModuleProp::from_file(&target_dir.join("module.prop")) {
                Ok(p) if p.id == prop.id => p,
                Ok(p) => {
                    restore_backup(&target_dir);
                    return Err(ModuleError::PolicyViolation(format!(
                        "customize.sh tampered with module.prop id ('{}' -> '{}')",
                        prop.id, p.id
                    )));
                }
                Err(err) => {
                    restore_backup(&target_dir);
                    return Err(err);
                }
            };
            let post_structure = match ModuleStructure::inspect(&target_dir) {
                Ok(s) => s,
                Err(err) => {
                    restore_backup(&target_dir);
                    return Err(err);
                }
            };
            let mut post_nodes: Vec<ModuleNode> = nodes
                .into_iter()
                .filter(|n| n.id != prop.id)
                .collect();
            post_nodes.push(ModuleNode {
                id: post_prop.id.clone(),
                dependencies: post_prop.dependencies.clone(),
                conflicts: post_prop.conflicts.clone(),
                enabled: !post_structure.is_disabled && !post_structure.is_removed,
                system_files: post_structure.system_files,
            });
            if let Err(err) = resolve_modules(&post_nodes) {
                restore_backup(&target_dir);
                return Err(err);
            }
        }

        // 7. Upsert into SQLite modules table (preserve original installed_at on upgrade).
        let now = Utc::now().to_rfc3339();
        let deps_json = serde_json::to_string(&prop.dependencies)?;
        let conflicts_json = serde_json::to_string(&prop.conflicts)?;
        db.conn().execute(
            "INSERT INTO modules (
                id, version, version_code, name, author, description,
                dependencies_json, conflicts_json, enabled, profile_id, installed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id, profile_id) DO UPDATE SET
                version = excluded.version,
                version_code = excluded.version_code,
                name = excluded.name,
                author = excluded.author,
                description = excluded.description,
                dependencies_json = excluded.dependencies_json,
                conflicts_json = excluded.conflicts_json,
                enabled = excluded.enabled",
            params![
                prop.id,
                prop.version,
                prop.version_code,
                prop.name,
                prop.author,
                prop.description,
                deps_json,
                conflicts_json,
                if enabled { 1i64 } else { 0i64 },
                profile_id,
                now
            ],
        )?;

        self.pending_restart = true;

        self.get_module(db, profile_id, &prop.id)?
            .ok_or_else(|| ModuleError::Validation("failed to reload installed module".into()))
    }

    pub fn set_module_enabled(
        &mut self,
        db: &StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        module_id: &str,
        enabled: bool,
    ) -> Result<ModuleRecord, ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_module_id(module_id)?;

        let existing = self.list_modules(db, profile_id)?;
        if !existing.iter().any(|m| m.id == module_id) {
            return Err(ModuleError::Validation(format!(
                "module '{module_id}' is not installed in profile '{profile_id}'"
            )));
        }

        if enabled {
            let mut nodes = Vec::with_capacity(existing.len());
            for rec in &existing {
                let mod_dir = Self::profile_module_dir(layout, profile_id, &rec.id)?;
                let sys_files = if mod_dir.join("module.prop").is_file() {
                    ModuleStructure::inspect(&mod_dir)?.system_files
                } else {
                    Vec::new()
                };
                nodes.push(ModuleNode {
                    id: rec.id.clone(),
                    dependencies: rec.dependencies.clone(),
                    conflicts: rec.conflicts.clone(),
                    enabled: if rec.id == module_id { true } else { rec.enabled },
                    system_files: sys_files,
                });
            }
            let _ = resolve_modules(&nodes)?;
        } else {
            for rec in &existing {
                if rec.id != module_id && rec.enabled && rec.dependencies.iter().any(|d| d == module_id) {
                    return Err(ModuleError::DependencyOrCollision(format!(
                        "cannot disable '{module_id}': required by enabled module '{}'",
                        rec.id
                    )));
                }
            }
        }

        let mod_dir = Self::profile_module_dir(layout, profile_id, module_id)?;
        let disable_marker = mod_dir.join("disable");
        if enabled {
            if disable_marker.exists() {
                fs::remove_file(&disable_marker)?;
            }
        } else if mod_dir.is_dir() {
            fs::write(&disable_marker, b"")?;
        }

        db.conn().execute(
            "UPDATE modules SET enabled = ?1 WHERE id = ?2 AND profile_id = ?3",
            params![if enabled { 1i64 } else { 0i64 }, module_id, profile_id],
        )?;

        self.pending_restart = true;

        self.get_module(db, profile_id, module_id)?
            .ok_or_else(|| ModuleError::Validation("module disappeared after update".into()))
    }

    pub fn remove_module(
        &mut self,
        db: &StateDb,
        layout: &StorageLayout,
        profile_id: &str,
        module_id: &str,
        customize_cfg: &CustomizeConfig,
    ) -> Result<(), ModuleError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_module_id(module_id)?;

        if self.get_module(db, profile_id, module_id)?.is_none() {
            return Err(ModuleError::Validation(format!(
                "module '{module_id}' is not installed in profile '{profile_id}'"
            )));
        }

        for rec in self.list_modules(db, profile_id)? {
            if rec.id != module_id && rec.dependencies.iter().any(|d| d == module_id) {
                return Err(ModuleError::DependencyOrCollision(format!(
                    "cannot remove '{module_id}': required by module '{}'",
                    rec.id
                )));
            }
        }

        let mod_dir = Self::profile_module_dir(layout, profile_id, module_id)?;
        if mod_dir.join("uninstall.sh").is_file() {
            let allowed:bool=db.conn().query_row("SELECT root_enabled FROM profiles WHERE id=?1",[profile_id],|row|row.get(0))?;
            if profile_id=="default" || !allowed || customize_cfg.block_lifecycle_scripts {
                return Err(ModuleError::PolicyViolation("Uninstall script blocked by profile policy or safe mode. Module retained.".into()));
            }
            let stage_parent = layout.modules_dir().join(".staging");
            fs::create_dir_all(&stage_parent)?;
            let tmp_dir = TempDir::new_in(&stage_parent)?;
            run_uninstall_sh(&mod_dir, tmp_dir.path(), customize_cfg)?;
        }

        db.conn().execute(
            "DELETE FROM modules WHERE id = ?1 AND profile_id = ?2",
            params![module_id, profile_id],
        )?;

        if mod_dir.exists() {
            fs::remove_dir_all(&mod_dir)?;
        }

        self.pending_restart = true;
        Ok(())
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), ModuleError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            return Err(ModuleError::PolicyViolation(format!(
                "symlink forbidden in module tree: '{}'",
                entry.path().display()
            )));
        }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if meta.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
