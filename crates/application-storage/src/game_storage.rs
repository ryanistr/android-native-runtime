//! Per-game storage roots. Each package points at one host folder; the game's
//! data lives in a subfolder of it so several games can share a disk.
use crate::db::{DbError, StateDb};
use chrono::Utc;
use rusqlite::OptionalExtension;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GameStorageError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("invalid package name '{0}'")]
    InvalidPackage(String),
    #[error("invalid storage root '{path}': {reason}")]
    InvalidRoot { path: String, reason: &'static str },
    #[error("invalid game folder '{0}'")]
    InvalidFolder(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameStorageKind {
    /// `/storage/emulated/0/Android/data` and `obb`.
    External,
    /// App-private data under `/data/data`.
    Internal,
}

impl GameStorageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::External => "external",
            Self::Internal => "internal",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "external" => Some(Self::External),
            "internal" => Some(Self::Internal),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameStorageRecord {
    pub package_name: String,
    pub root: PathBuf,
    pub folder: String,
    pub kind: GameStorageKind,
    pub updated_at: String,
}

impl GameStorageRecord {
    /// The folder Android's data for this game is bound from.
    pub fn directory(&self) -> PathBuf {
        self.root.join(&self.folder)
    }
}

pub struct GameStorage<'a> {
    db: &'a StateDb,
}

impl<'a> GameStorage<'a> {
    pub fn new(db: &'a StateDb) -> Self {
        Self { db }
    }

    pub fn set(
        &self,
        package_name: &str,
        root: &Path,
        folder: &str,
        kind: GameStorageKind,
    ) -> Result<GameStorageRecord, GameStorageError> {
        check_package(package_name)?;
        check_root(root)?;
        check_folder(folder)?;
        let updated_at = Utc::now().to_rfc3339();
        let root = root
            .to_str()
            .ok_or_else(|| GameStorageError::InvalidRoot {
                path: root.display().to_string(),
                reason: "path is not valid UTF-8",
            })?;
        self.db.conn().execute(
            "INSERT INTO game_storage (package_name, root, folder, kind, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(package_name) DO UPDATE SET
               root = excluded.root,
               folder = excluded.folder,
               kind = excluded.kind,
               updated_at = excluded.updated_at",
            rusqlite::params![package_name, root, folder, kind.as_str(), updated_at],
        )?;
        Ok(GameStorageRecord {
            package_name: package_name.to_string(),
            root: PathBuf::from(root),
            folder: folder.to_string(),
            kind,
            updated_at,
        })
    }

    pub fn get(
        &self,
        package_name: &str,
    ) -> Result<Option<GameStorageRecord>, GameStorageError> {
        Ok(self
            .db
            .conn()
            .query_row(
                "SELECT package_name, root, folder, kind, updated_at
                 FROM game_storage WHERE package_name = ?1",
                [package_name],
                row,
            )
            .optional()?)
    }

    pub fn list(&self) -> Result<Vec<GameStorageRecord>, GameStorageError> {
        let mut statement = self.db.conn().prepare(
            "SELECT package_name, root, folder, kind, updated_at
             FROM game_storage ORDER BY package_name",
        )?;
        let rows = statement.query_map([], row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn remove(&self, package_name: &str) -> Result<bool, GameStorageError> {
        let changed = self
            .db
            .conn()
            .execute("DELETE FROM game_storage WHERE package_name = ?1", [package_name])?;
        Ok(changed > 0)
    }
}

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<GameStorageRecord> {
    let kind: String = row.get(3)?;
    Ok(GameStorageRecord {
        package_name: row.get(0)?,
        root: PathBuf::from(row.get::<_, String>(1)?),
        folder: row.get(2)?,
        kind: GameStorageKind::parse(&kind).unwrap_or(GameStorageKind::External),
        updated_at: row.get(4)?,
    })
}

fn check_package(package: &str) -> Result<(), GameStorageError> {
    let valid = !package.is_empty()
        && !package.starts_with('.')
        && !package.ends_with('.')
        && package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    if valid {
        Ok(())
    } else {
        Err(GameStorageError::InvalidPackage(package.to_string()))
    }
}

fn check_root(root: &Path) -> Result<(), GameStorageError> {
    let fail = |reason| GameStorageError::InvalidRoot {
        path: root.display().to_string(),
        reason,
    };
    if !root.is_absolute() {
        return Err(fail("path must be absolute"));
    }
    let mut named = false;
    for component in root.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(_) => named = true,
            _ => return Err(fail("path must not contain '.' or '..' components")),
        }
    }
    if !named {
        return Err(fail("path must not be the filesystem root"));
    }
    Ok(())
}

fn check_folder(folder: &str) -> Result<(), GameStorageError> {
    let invalid = folder.is_empty()
        || folder == "."
        || folder == ".."
        || folder.contains(['/', '\\', '\0']);
    if invalid {
        Err(GameStorageError::InvalidFolder(folder.to_string()))
    } else {
        Ok(())
    }
}
