use crate::db::{DbError, StateDb};
use crate::layout::{LayoutError, StorageLayout};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileKind {
    Default,
    Rooted,
    Custom,
}

impl ProfileKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Rooted => "rooted",
            Self::Custom => "custom",
        }
    }

    pub fn from_db(s: &str) -> Result<Self, ProfileError> {
        match s {
            "default" => Ok(Self::Default),
            "rooted" => Ok(Self::Rooted),
            "custom" => Ok(Self::Custom),
            other => Err(ProfileError::InvalidKind(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRecord {
    pub id: String,
    pub name: String,
    pub kind: ProfileKind,
    pub root_enabled: bool,
    pub active: bool,
    pub created_at: String,
}

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid profile kind: {0}")]
    InvalidKind(String),
    #[error("profile not found: {0}")]
    NotFound(String),
    #[error("cannot delete default profile")]
    CannotDeleteDefault,
    #[error("remove applications before deleting this profile")]
    HasApplications,
}

pub struct ProfileManager<'a> {
    db: &'a mut StateDb,
    layout: &'a StorageLayout,
}

impl<'a> ProfileManager<'a> {
    pub fn new(db: &'a mut StateDb, layout: &'a StorageLayout) -> Self {
        Self { db, layout }
    }

    fn ensure_profile_dirs(&self, id: &str) -> Result<(), ProfileError> {
        let base = self.layout.profile_dir(id)?;
        for sub in ["upperdir", "workdir", "data"] {
            fs::create_dir_all(base.join(sub))?;
        }
        Ok(())
    }

    /// Ensures the unrooted `default` profile exists (`kind='default'`, `root_enabled=false`),
    /// setting it active if no active profile exists yet (F-37).
    pub fn ensure_default_profile(&mut self) -> Result<ProfileRecord, ProfileError> {
        self.ensure_profile_dirs("default")?;

        let existing = self.get_profile("default")?;
        if let Some(p) = existing {
            return Ok(p);
        }

        let has_active: i64 = self.db.conn().query_row(
            "SELECT COUNT(*) FROM profiles WHERE active = 1",
            [],
            |row| row.get(0),
        )?;

        let now = Utc::now().to_rfc3339();
        let active = has_active == 0;
        self.db.conn().execute(
            "INSERT INTO profiles (id, name, kind, root_enabled, active, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                "default",
                "Default (Unrooted)",
                ProfileKind::Default.as_str(),
                0i64,
                if active { 1i64 } else { 0i64 },
                now
            ],
        )?;

        self.get_profile("default")?
            .ok_or_else(|| ProfileError::NotFound("default".to_string()))
    }

    pub fn create_profile(
        &mut self,
        id: &str,
        name: &str,
        kind: ProfileKind,
        root_enabled: bool,
    ) -> Result<ProfileRecord, ProfileError> {
        self.ensure_profile_dirs(id)?;
        let effective_root = match kind {
            ProfileKind::Default => false,
            _ => root_enabled,
        };
        let now = Utc::now().to_rfc3339();
        self.db.conn().execute(
            "INSERT INTO profiles (id, name, kind, root_enabled, active, created_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            params![
                id,
                name,
                kind.as_str(),
                if effective_root { 1i64 } else { 0i64 },
                now
            ],
        )?;
        self.get_profile(id)?
            .ok_or_else(|| ProfileError::NotFound(id.to_string()))
    }

    pub fn get_profile(&self, id: &str) -> Result<Option<ProfileRecord>, ProfileError> {
        let row = self
            .db
            .conn()
            .query_row(
                "SELECT id, name, kind, root_enabled, active, created_at FROM profiles WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;

        match row {
            Some((id, name, kind, root_enabled, active, created_at)) => Ok(Some(ProfileRecord {
                id,
                name,
                kind: ProfileKind::from_db(&kind)?,
                root_enabled: root_enabled != 0,
                active: active != 0,
                created_at,
            })),
            None => Ok(None),
        }
    }

    pub fn list_profiles(&self) -> Result<Vec<ProfileRecord>, ProfileError> {
        let mut stmt = self.db.conn().prepare(
            "SELECT id, name, kind, root_enabled, active, created_at FROM profiles ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;

        let mut out = Vec::new();
        for item in rows {
            let (id, name, kind, root_enabled, active, created_at) = item?;
            out.push(ProfileRecord {
                id,
                name,
                kind: ProfileKind::from_db(&kind)?,
                root_enabled: root_enabled != 0,
                active: active != 0,
                created_at,
            });
        }
        Ok(out)
    }

    pub fn get_active_profile(&self) -> Result<Option<ProfileRecord>, ProfileError> {
        let row = self
            .db
            .conn()
            .query_row(
                "SELECT id, name, kind, root_enabled, active, created_at FROM profiles WHERE active = 1 LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;

        match row {
            Some((id, name, kind, root_enabled, active, created_at)) => Ok(Some(ProfileRecord {
                id,
                name,
                kind: ProfileKind::from_db(&kind)?,
                root_enabled: root_enabled != 0,
                active: active != 0,
                created_at,
            })),
            None => Ok(None),
        }
    }

    pub fn switch_profile(&mut self, id: &str) -> Result<ProfileRecord, ProfileError> {
        if self.get_profile(id)?.is_none() {
            return Err(ProfileError::NotFound(id.to_string()));
        }
        let tx = self.db.conn_mut().transaction()?;
        tx.execute("UPDATE profiles SET active = 0", [])?;
        tx.execute("UPDATE profiles SET active = 1 WHERE id = ?1", params![id])?;
        tx.commit()?;
        self.get_profile(id)?
            .ok_or_else(|| ProfileError::NotFound(id.to_string()))
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<(), ProfileError> {
        if id == "default" {
            return Err(ProfileError::CannotDeleteDefault);
        }
        let existing = self
            .get_profile(id)?
            .ok_or_else(|| ProfileError::NotFound(id.to_string()))?;

        let tx = self.db.conn_mut().transaction()?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM applications WHERE profile_id=?1)",params![id], |r|r.get::<_,bool>(0))? {return Err(ProfileError::HasApplications);}
        tx.execute("DELETE FROM modules WHERE profile_id = ?1", params![id])?;
        tx.execute("DELETE FROM root_policies WHERE profile_id = ?1", params![id])?;
        tx.execute("DELETE FROM audit_logs WHERE profile_id = ?1", params![id])?;
        tx.execute("DELETE FROM snapshots WHERE profile_id = ?1", params![id])?;
        tx.execute(
            "DELETE FROM translation_cache WHERE package_name IN (SELECT package_name FROM applications WHERE profile_id = ?1)",
            params![id],
        )?;
        tx.execute("DELETE FROM applications WHERE profile_id = ?1", params![id])?;
        tx.execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        if existing.active {
            let updated = tx.execute("UPDATE profiles SET active = 1 WHERE id = 'default'", [])?;
            if updated == 0 {
                tx.execute(
                    "UPDATE profiles SET active = 1 WHERE id = (SELECT id FROM profiles ORDER BY created_at ASC LIMIT 1)",
                    [],
                )?;
            }
        }
        tx.commit()?;

        let prof_dir = self.layout.profile_dir(id)?;
        if prof_dir.exists() {
            fs::remove_dir_all(&prof_dir)?;
        }
        Ok(())
    }
}
