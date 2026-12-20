use crate::db::{DbError, StateDb};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    Manual,
    PreModule,
    PreRuntimeUpdate,
    SafeMode,
}

impl SnapshotKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::PreModule => "pre_module",
            Self::PreRuntimeUpdate => "pre_runtime_update",
            Self::SafeMode => "safe_mode",
        }
    }

    pub fn from_db(s: &str) -> Result<Self, SnapshotError> {
        match s {
            "manual" => Ok(Self::Manual),
            "pre_module" => Ok(Self::PreModule),
            "pre_runtime_update" => Ok(Self::PreRuntimeUpdate),
            "safe_mode" => Ok(Self::SafeMode),
            other => Err(SnapshotError::InvalidKind(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub active_modules: Vec<String>,
    pub root_enabled: bool,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub id: String,
    pub profile_id: String,
    pub kind: SnapshotKind,
    pub manifest: SnapshotManifest,
    pub created_at: String,
}

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid snapshot kind: {0}")]
    InvalidKind(String),
}

pub struct SnapshotStore<'a> {
    db: &'a StateDb,
}

impl<'a> SnapshotStore<'a> {
    pub fn new(db: &'a StateDb) -> Self {
        Self { db }
    }

    pub fn create_snapshot(
        &self,
        profile_id: &str,
        kind: SnapshotKind,
        manifest: &SnapshotManifest,
    ) -> Result<SnapshotRecord, SnapshotError> {
        let id = format!("snap-{}", Uuid::new_v4());
        let manifest_json = serde_json::to_string(manifest)?;
        let created_at = Utc::now().to_rfc3339();

        self.db.conn().execute(
            "INSERT INTO snapshots (id, profile_id, kind, manifest_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, profile_id, kind.as_str(), manifest_json, created_at],
        )?;

        Ok(SnapshotRecord {
            id,
            profile_id: profile_id.to_string(),
            kind,
            manifest: manifest.clone(),
            created_at,
        })
    }

    pub fn get_snapshot(&self, id: &str) -> Result<Option<SnapshotRecord>, SnapshotError> {
        let row = self
            .db
            .conn()
            .query_row(
                "SELECT id, profile_id, kind, manifest_json, created_at FROM snapshots WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;

        match row {
            Some((id, profile_id, kind, manifest_json, created_at)) => Ok(Some(SnapshotRecord {
                id,
                profile_id,
                kind: SnapshotKind::from_db(&kind)?,
                manifest: serde_json::from_str(&manifest_json)?,
                created_at,
            })),
            None => Ok(None),
        }
    }

    pub fn list_snapshots(&self, profile_id: &str) -> Result<Vec<SnapshotRecord>, SnapshotError> {
        let mut stmt = self.db.conn().prepare(
            "SELECT id, profile_id, kind, manifest_json, created_at
             FROM snapshots WHERE profile_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![profile_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;

        let mut out = Vec::new();
        for item in rows {
            let (id, profile_id, kind, manifest_json, created_at) = item?;
            out.push(SnapshotRecord {
                id,
                profile_id,
                kind: SnapshotKind::from_db(&kind)?,
                manifest: serde_json::from_str(&manifest_json)?,
                created_at,
            });
        }
        Ok(out)
    }
}
