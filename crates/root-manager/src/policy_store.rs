use crate::error::RootManagerError;
use application_storage::db::StateDb;
use application_storage::layout::validate_safe_segment;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Per-app root authorization decision stored in `state.db` (F-24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RootDecision {
    Allow,
    Deny,
    Prompt,
}

impl RootDecision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Prompt => "prompt",
        }
    }

    pub fn from_db(s: &str) -> Result<Self, RootManagerError> {
        match s {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            "prompt" => Ok(Self::Prompt),
            other => Err(RootManagerError::Validation(format!(
                "invalid root decision '{other}'"
            ))),
        }
    }
}

impl fmt::Display for RootDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stored per-app root policy record in `root_policies` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootPolicyRecord {
    pub profile_id: String,
    pub package_name: String,
    pub uid: u32,
    pub decision: RootDecision,
    pub updated_at: String,
}

/// Manages `profiles.root_enabled` and per-app `root_policies` in `state.db` (F-22, F-24, F-38, F-39, F-63).
pub struct RootPolicyStore<'a> {
    db: &'a StateDb,
}

impl<'a> RootPolicyStore<'a> {
    pub fn new(db: &'a StateDb) -> Self {
        Self { db }
    }

    /// Returns whether root is enabled for `profile_id`.
    /// Returns [`RootManagerError::ProfileNotFound`] if the profile does not exist.
    pub fn is_root_enabled(&self, profile_id: &str) -> Result<bool, RootManagerError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let row: Option<(String, i64)> = self
            .db
            .conn()
            .query_row(
                "SELECT kind, root_enabled FROM profiles WHERE id = ?1",
                params![profile_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        match row {
            Some((kind, root_enabled)) => {
                if kind == "default" {
                    Ok(false)
                } else {
                    Ok(root_enabled != 0)
                }
            }
            None => Err(RootManagerError::ProfileNotFound(profile_id.to_string())),
        }
    }

    /// Toggles `profiles.root_enabled` for `rooted` and `custom` profiles.
    /// Enforces that the `default` profile can never have root enabled (`ExitCode::PolicyViolation`).
    pub fn set_profile_root_enabled(
        &self,
        profile_id: &str,
        enabled: bool,
    ) -> Result<(), RootManagerError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let kind: Option<String> = self
            .db
            .conn()
            .query_row(
                "SELECT kind FROM profiles WHERE id = ?1",
                params![profile_id],
                |r| r.get(0),
            )
            .optional()?;

        let kind = match kind {
            Some(k) => k,
            None => return Err(RootManagerError::ProfileNotFound(profile_id.to_string())),
        };

        if kind == "default" && enabled {
            return Err(RootManagerError::PolicyViolation(
                "default profile cannot have root enabled".to_string(),
            ));
        }

        self.db.conn().execute(
            "UPDATE profiles SET root_enabled = ?1 WHERE id = ?2",
            params![if enabled { 1i64 } else { 0i64 }, profile_id],
        )?;
        Ok(())
    }

    /// Fetches a per-app root policy for `(profile_id, package_name)`.
    pub fn get_policy(
        &self,
        profile_id: &str,
        package_name: &str,
    ) -> Result<Option<RootPolicyRecord>, RootManagerError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_safe_segment(package_name, "package_name")?;

        let row = self
            .db
            .conn()
            .query_row(
                "SELECT profile_id, package_name, uid, decision, updated_at
                 FROM root_policies
                 WHERE profile_id = ?1 AND package_name = ?2",
                params![profile_id, package_name],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;

        match row {
            Some((profile_id, package_name, uid, decision, updated_at)) => {
                Ok(Some(RootPolicyRecord {
                    profile_id,
                    package_name,
                    uid: u32::try_from(uid).unwrap_or(0),
                    decision: RootDecision::from_db(&decision)?,
                    updated_at,
                }))
            }
            None => Ok(None),
        }
    }

    /// Creates or updates a per-app root policy in `root_policies`.
    pub fn set_policy(
        &self,
        profile_id: &str,
        package_name: &str,
        uid: u32,
        decision: RootDecision,
    ) -> Result<RootPolicyRecord, RootManagerError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_safe_segment(package_name, "package_name")?;

        // Ensure profile exists
        let exists: Option<String> = self
            .db
            .conn()
            .query_row(
                "SELECT kind FROM profiles WHERE id = ?1",
                params![profile_id],
                |r| r.get(0),
            )
            .optional()?;
        match exists {
            None => return Err(RootManagerError::ProfileNotFound(profile_id.to_string())),
            Some(kind) if kind == "default" && decision != RootDecision::Deny => {
                return Err(RootManagerError::PolicyViolation(
                    "default profile cannot allow or prompt root access".to_string(),
                ));
            }
            _ => {}
        }

        let updated_at = Utc::now().to_rfc3339();
        self.db.conn().execute(
            "INSERT INTO root_policies (profile_id, package_name, uid, decision, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(profile_id, package_name) DO UPDATE SET
                uid = excluded.uid,
                decision = excluded.decision,
                updated_at = excluded.updated_at",
            params![
                profile_id,
                package_name,
                i64::from(uid),
                decision.as_str(),
                updated_at
            ],
        )?;

        Ok(RootPolicyRecord {
            profile_id: profile_id.to_string(),
            package_name: package_name.to_string(),
            uid,
            decision,
            updated_at,
        })
    }

    /// Removes a per-app root policy. Returns `true` if a row was deleted.
    pub fn remove_policy(
        &self,
        profile_id: &str,
        package_name: &str,
    ) -> Result<bool, RootManagerError> {
        validate_safe_segment(profile_id, "profile_id")?;
        validate_safe_segment(package_name, "package_name")?;
        let deleted = self.db.conn().execute(
            "DELETE FROM root_policies WHERE profile_id = ?1 AND package_name = ?2",
            params![profile_id, package_name],
        )?;
        Ok(deleted > 0)
    }

    /// Lists all per-app root policies for `profile_id`.
    pub fn list_policies(&self, profile_id: &str) -> Result<Vec<RootPolicyRecord>, RootManagerError> {
        validate_safe_segment(profile_id, "profile_id")?;
        let mut stmt = self.db.conn().prepare(
            "SELECT profile_id, package_name, uid, decision, updated_at
             FROM root_policies
             WHERE profile_id = ?1
             ORDER BY package_name ASC",
        )?;
        let rows = stmt.query_map(params![profile_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;

        let mut out = Vec::new();
        for item in rows {
            let (profile_id, package_name, uid, decision, updated_at) = item?;
            out.push(RootPolicyRecord {
                profile_id,
                package_name,
                uid: u32::try_from(uid).unwrap_or(0),
                decision: RootDecision::from_db(&decision)?,
                updated_at,
            });
        }
        Ok(out)
    }

    /// Evaluates the effective [`RootDecision`] for `(profile_id, package_name)`.
    /// If root is disabled on the profile (including `default`), returns [`RootDecision::Deny`].
    pub fn evaluate_decision(
        &self,
        profile_id: &str,
        package_name: &str,
        default_decision: RootDecision,
    ) -> Result<RootDecision, RootManagerError> {
        if !self.is_root_enabled(profile_id)? {
            return Ok(RootDecision::Deny);
        }
        if let Some(policy) = self.get_policy(profile_id, package_name)? {
            return Ok(policy.decision);
        }
        Ok(default_decision)
    }
}
