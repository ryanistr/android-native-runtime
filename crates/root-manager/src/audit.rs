use crate::error::RootManagerError;
use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use chrono::Utc;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// Structured root access audit record (F-26).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub ts: String,
    pub profile_id: String,
    pub package_name: String,
    pub uid: u32,
    pub command: String,
    pub decision: String,
    pub reason: String,
}

impl AuditEntry {
    pub fn now(
        profile_id: impl Into<String>,
        package_name: impl Into<String>,
        uid: u32,
        command: impl Into<String>,
        decision: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            id: None,
            ts: Utc::now().to_rfc3339(),
            profile_id: profile_id.into(),
            package_name: package_name.into(),
            uid,
            command: command.into(),
            decision: decision.into(),
            reason: reason.into(),
        }
    }
}

/// Logs root authorization decisions to both `state.db` (`audit_logs`) and `root/logs/root-audit.jsonl` (F-26).
#[derive(Debug, Clone)]
pub struct AuditLogger {
    jsonl_path: PathBuf,
}

impl AuditLogger {
    pub fn new(jsonl_path: impl Into<PathBuf>) -> Self {
        Self {
            jsonl_path: jsonl_path.into(),
        }
    }

    pub fn from_layout(layout: &StorageLayout) -> Self {
        Self::new(layout.logs_dir().join("root-audit.jsonl"))
    }

    pub fn jsonl_path(&self) -> &Path {
        &self.jsonl_path
    }

    /// Inserts the audit entry into SQLite `audit_logs` and appends a JSON line to `root-audit.jsonl`.
    pub fn record(&self, db: &StateDb, entry: &AuditEntry) -> Result<i64, RootManagerError> {
        db.conn().execute(
            "INSERT INTO audit_logs (ts, profile_id, package_name, uid, command, decision, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.ts,
                entry.profile_id,
                entry.package_name,
                i64::from(entry.uid),
                entry.command,
                entry.decision,
                entry.reason
            ],
        )?;
        let row_id = db.conn().last_insert_rowid();

        let mut json_entry = entry.clone();
        json_entry.id = Some(row_id);

        if let Some(parent) = self.jsonl_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.jsonl_path)?;
        let line = serde_json::to_string(&json_entry)?;
        writeln!(file, "{line}")?;
        file.flush()?;

        Ok(row_id)
    }

    /// Queries recent audit entries from `state.db`, optionally filtered by `profile_id`.
    pub fn query_recent(
        &self,
        db: &StateDb,
        profile_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>, RootManagerError> {
        let limit_i64 = i64::try_from(limit.max(1)).unwrap_or(100);
        let mut out = Vec::new();

        if let Some(pid) = profile_id {
            let mut stmt = db.conn().prepare(
                "SELECT id, ts, profile_id, package_name, uid, command, decision, reason
                 FROM audit_logs
                 WHERE profile_id = ?1
                 ORDER BY id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pid, limit_i64], |r| {
                Ok(AuditEntry {
                    id: Some(r.get::<_, i64>(0)?),
                    ts: r.get(1)?,
                    profile_id: r.get(2)?,
                    package_name: r.get(3)?,
                    uid: u32::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                    command: r.get(5)?,
                    decision: r.get(6)?,
                    reason: r.get(7)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = db.conn().prepare(
                "SELECT id, ts, profile_id, package_name, uid, command, decision, reason
                 FROM audit_logs
                 ORDER BY id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit_i64], |r| {
                Ok(AuditEntry {
                    id: Some(r.get::<_, i64>(0)?),
                    ts: r.get(1)?,
                    profile_id: r.get(2)?,
                    package_name: r.get(3)?,
                    uid: u32::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                    command: r.get(5)?,
                    decision: r.get(6)?,
                    reason: r.get(7)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }

        Ok(out)
    }

    /// Reads all audit entries from `root-audit.jsonl`.
    pub fn read_jsonl(&self) -> Result<Vec<AuditEntry>, RootManagerError> {
        if !self.jsonl_path.exists() {
            return Ok(Vec::new());
        }
        let file = fs::File::open(&self.jsonl_path)?;
        let reader = BufReader::new(file);
        let mut entries = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            entries.push(serde_json::from_str(trimmed)?);
        }
        Ok(entries)
    }
}
