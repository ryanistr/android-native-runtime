use crate::db::{DbError, StateDb};
use crate::layout::{LayoutError, StorageLayout};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRecord {
    pub package_name: String,
    pub version_name: String,
    pub version_code: i64,
    pub apk_path: String,
    pub sig_sha256: String,
    pub profile_id: String,
    pub abi: String,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub root: PathBuf,
    pub apk: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub translated: PathBuf,
}

#[derive(Debug, Error)]
pub enum AppStorageError {
    #[error("application belongs to another profile")]
    ForeignProfile,
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct AppStorageStore<'a> {
    db: &'a StateDb,
    layout: &'a StorageLayout,
}

impl<'a> AppStorageStore<'a> {
    pub fn new(db: &'a StateDb, layout: &'a StorageLayout) -> Self {
        Self { db, layout }
    }

    pub fn ensure_app_dirs(&self, package_name: &str) -> Result<AppDirs, AppStorageError> {
        let root = self.layout.app_dir(package_name)?;
        let apk = root.join("apk");
        let data = root.join("data");
        let cache = root.join("cache");
        let translated = root.join("translated");
        for dir in [&apk, &data, &cache, &translated] {
            fs::create_dir_all(dir)?;
        }
        Ok(AppDirs {
            root,
            apk,
            data,
            cache,
            translated,
        })
    }

    pub fn upsert_application(
        &self,
        package_name: &str,
        version_name: &str,
        version_code: i64,
        apk_path: &str,
        sig_sha256: &str,
        profile_id: &str,
        abi: &str,
    ) -> Result<AppRecord, AppStorageError> {
        self.ensure_app_dirs(package_name)?;
        let now = Utc::now().to_rfc3339();
        let existing = self.get_application(package_name)?;
        let installed_at = existing
            .map(|e| e.installed_at)
            .unwrap_or_else(|| now.clone());

        let changed = self.db.conn().execute(
            "INSERT INTO applications (package_name, version_name, version_code, apk_path, sig_sha256, profile_id, abi, installed_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(package_name) DO UPDATE SET
               version_name = excluded.version_name,
               version_code = excluded.version_code,
               apk_path = excluded.apk_path,
               sig_sha256 = excluded.sig_sha256,
               profile_id = excluded.profile_id,
               abi = excluded.abi,
               updated_at = excluded.updated_at WHERE applications.profile_id = excluded.profile_id",
            params![
                package_name,
                version_name,
                version_code,
                apk_path,
                sig_sha256,
                profile_id,
                abi,
                installed_at,
                now
            ],
        )?;
        if changed == 0 {return Err(AppStorageError::ForeignProfile);}

        Ok(AppRecord {
            package_name: package_name.to_string(),
            version_name: version_name.to_string(),
            version_code,
            apk_path: apk_path.to_string(),
            sig_sha256: sig_sha256.to_string(),
            profile_id: profile_id.to_string(),
            abi: abi.to_string(),
            installed_at,
            updated_at: now,
        })
    }

    pub fn get_application(&self, package_name: &str) -> Result<Option<AppRecord>, AppStorageError> {
        let row = self
            .db
            .conn()
            .query_row(
                "SELECT package_name, version_name, version_code, apk_path, sig_sha256, profile_id, abi, installed_at, updated_at
                 FROM applications WHERE package_name = ?1",
                params![package_name],
                |r| {
                    Ok(AppRecord {
                        package_name: r.get(0)?,
                        version_name: r.get(1)?,
                        version_code: r.get(2)?,
                        apk_path: r.get(3)?,
                        sig_sha256: r.get(4)?,
                        profile_id: r.get(5)?,
                        abi: r.get(6)?,
                        installed_at: r.get(7)?,
                        updated_at: r.get(8)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_applications(&self) -> Result<Vec<AppRecord>, AppStorageError> {
        let mut stmt = self.db.conn().prepare(
            "SELECT package_name, version_name, version_code, apk_path, sig_sha256, profile_id, abi, installed_at, updated_at
             FROM applications ORDER BY package_name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AppRecord {
                package_name: r.get(0)?,
                version_name: r.get(1)?,
                version_code: r.get(2)?,
                apk_path: r.get(3)?,
                sig_sha256: r.get(4)?,
                profile_id: r.get(5)?,
                abi: r.get(6)?,
                installed_at: r.get(7)?,
                updated_at: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn remove_application(&self, profile: &str, package_name: &str) -> Result<bool, AppStorageError> {
        let app_dir = self.layout.app_dir(package_name)?;
        let count = self.db.conn().execute(
            "DELETE FROM applications WHERE package_name = ?1 AND profile_id = ?2",
            params![package_name, profile],
        )?;
        if count == 0 { return Ok(false); }
        if app_dir.exists() {
            fs::remove_dir_all(app_dir)?;
        }
        Ok(count > 0)
    }
}
