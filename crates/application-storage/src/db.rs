use rusqlite::Connection;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('default', 'rooted', 'custom')),
    root_enabled INTEGER NOT NULL,
    active INTEGER NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS modules (
    id TEXT NOT NULL,
    version TEXT NOT NULL,
    version_code INTEGER NOT NULL,
    name TEXT NOT NULL,
    author TEXT NOT NULL,
    description TEXT NOT NULL,
    dependencies_json TEXT NOT NULL,
    conflicts_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    profile_id TEXT NOT NULL,
    installed_at TEXT NOT NULL,
    PRIMARY KEY(id, profile_id)
);

CREATE TABLE IF NOT EXISTS root_policies (
    profile_id TEXT NOT NULL,
    package_name TEXT NOT NULL,
    uid INTEGER NOT NULL,
    decision TEXT NOT NULL CHECK(decision IN ('allow', 'deny', 'prompt')),
    updated_at TEXT NOT NULL,
    PRIMARY KEY(profile_id, package_name)
);

CREATE TABLE IF NOT EXISTS audit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    package_name TEXT NOT NULL,
    uid INTEGER NOT NULL,
    command TEXT NOT NULL,
    decision TEXT NOT NULL,
    reason TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS snapshots (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('manual', 'pre_module', 'pre_runtime_update', 'safe_mode')),
    manifest_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS applications (
    package_name TEXT PRIMARY KEY,
    version_name TEXT NOT NULL,
    version_code INTEGER NOT NULL,
    apk_path TEXT NOT NULL,
    sig_sha256 TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    abi TEXT NOT NULL,
    installed_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS library_shares (
    package_name TEXT NOT NULL REFERENCES applications(package_name) ON DELETE CASCADE,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    PRIMARY KEY(package_name, profile_id)
);

CREATE TABLE IF NOT EXISTS translation_cache (
    key TEXT PRIMARY KEY,
    package_name TEXT NOT NULL,
    abi TEXT NOT NULL,
    backend TEXT NOT NULL,
    artifact_path TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS game_storage (
    package_name TEXT PRIMARY KEY,
    root TEXT NOT NULL,
    folder TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('external', 'internal')),
    updated_at TEXT NOT NULL
);
"#;

/// SQLite `state.db` wrapper implementing Interface Contract #3.
pub struct StateDb {
    conn: Connection,
}

impl StateDb {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn update_profile(
        &self,
        id: &str,
        name: &str,
        root_enabled: bool,
    ) -> Result<usize, DbError> {
        let updated = self.conn.execute(
            "UPDATE profiles SET name = ?1, root_enabled = ?2 WHERE id = ?3",
            rusqlite::params![name, if root_enabled { 1i64 } else { 0i64 }, id],
        )?;
        Ok(updated)
    }
}
