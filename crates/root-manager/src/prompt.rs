use crate::error::RootManagerError;
use crate::policy_store::RootDecision;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Pending interactive root prompt metadata exposed to Launcher / CLI (F-25).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptRequest {
    pub request_id: String,
    pub profile_id: String,
    pub package_name: String,
    pub uid: u32,
    pub command: String,
    pub created_at: String,
}

/// Resolution returned when an interactive prompt is answered or times out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptResolution {
    pub decision: RootDecision,
    pub remember: bool,
    pub reason: String,
}

struct PendingEntry {
    request: PromptRequest,
    resolution: Option<PromptResolution>,
}

struct BrokerState {
    pending: HashMap<String, PendingEntry>,
}

/// Thread-safe broker that pauses `su.authorize` calls in `Prompt` state until
/// resolved by Launcher/CLI or timed out (defaulting to `Deny`) (F-25).
#[derive(Clone)]
pub struct PromptBroker {
    state: Arc<Mutex<BrokerState>>,
    cv: Arc<Condvar>,
}

impl Default for PromptBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptBroker {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(BrokerState {
                pending: HashMap::new(),
            })),
            cv: Arc::new(Condvar::new()),
        }
    }

    /// Enqueues a prompt request and blocks the calling thread until resolved or `timeout` elapses.
    /// On timeout, defaults to [`RootDecision::Deny`].
    pub fn request_and_wait(
        &self,
        profile_id: &str,
        package_name: &str,
        uid: u32,
        command: &str,
        timeout: Duration,
    ) -> Result<PromptResolution, RootManagerError> {
        let request_id = format!("prompt-{}", Uuid::new_v4());
        let request = PromptRequest {
            request_id: request_id.clone(),
            profile_id: profile_id.to_string(),
            package_name: package_name.to_string(),
            uid,
            command: command.to_string(),
            created_at: Utc::now().to_rfc3339(),
        };

        const MAX_PENDING_PROMPTS: usize = 64;
        const MAX_PROMPT_TIMEOUT: Duration = Duration::from_secs(3600);

        let mut guard = self
            .state
            .lock()
            .map_err(|_| RootManagerError::Prompt("prompt broker lock poisoned".into()))?;

        if guard.pending.len() >= MAX_PENDING_PROMPTS {
            return Err(RootManagerError::Prompt(
                "too many pending root prompts".to_string(),
            ));
        }

        guard.pending.insert(
            request_id.clone(),
            PendingEntry {
                request,
                resolution: None,
            },
        );

        let effective_timeout = timeout.min(MAX_PROMPT_TIMEOUT);
        let deadline = Instant::now()
            .checked_add(effective_timeout)
            .unwrap_or_else(Instant::now);
        loop {
            if let Some(entry) = guard.pending.get(&request_id) {
                if let Some(res) = entry.resolution.clone() {
                    guard.pending.remove(&request_id);
                    return Ok(res);
                }
            } else {
                return Ok(PromptResolution {
                    decision: RootDecision::Deny,
                    remember: false,
                    reason: "prompt cancelled".to_string(),
                });
            }

            let now = Instant::now();
            if now >= deadline {
                guard.pending.remove(&request_id);
                return Ok(PromptResolution {
                    decision: RootDecision::Deny,
                    remember: false,
                    reason: "prompt timed out (default deny)".to_string(),
                });
            }

            let remaining = deadline.saturating_duration_since(now);
            let (new_guard, wait_res) = self
                .cv
                .wait_timeout(guard, remaining)
                .map_err(|_| RootManagerError::Prompt("prompt broker lock poisoned".into()))?;
            guard = new_guard;

            if wait_res.timed_out() {
                if let Some(entry) = guard.pending.get(&request_id) {
                    if let Some(res) = entry.resolution.clone() {
                        guard.pending.remove(&request_id);
                        return Ok(res);
                    }
                }
                guard.pending.remove(&request_id);
                return Ok(PromptResolution {
                    decision: RootDecision::Deny,
                    remember: false,
                    reason: "prompt timed out (default deny)".to_string(),
                });
            }
        }
    }

    /// Lists all currently pending interactive root prompts.
    pub fn list_pending(&self) -> Result<Vec<PromptRequest>, RootManagerError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| RootManagerError::Prompt("prompt broker lock poisoned".into()))?;
        let mut items: Vec<PromptRequest> = guard
            .pending
            .values()
            .filter(|e| e.resolution.is_none())
            .map(|e| e.request.clone())
            .collect();
        items.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(items)
    }

    /// Resolves a pending prompt with `Allow` or `Deny` and wakes the waiting `su.authorize` call.
    /// Returns `true` if the `request_id` was found and resolved.
    pub fn resolve(
        &self,
        request_id: &str,
        decision: RootDecision,
        remember: bool,
        reason: Option<String>,
    ) -> Result<bool, RootManagerError> {
        if decision == RootDecision::Prompt {
            return Err(RootManagerError::Validation(
                "prompt resolution must be 'allow' or 'deny'".to_string(),
            ));
        }

        let mut guard = self
            .state
            .lock()
            .map_err(|_| RootManagerError::Prompt("prompt broker lock poisoned".into()))?;

        if let Some(entry) = guard.pending.get_mut(request_id) {
            let default_reason = match decision {
                RootDecision::Allow => "approved by user prompt",
                RootDecision::Deny => "denied by user prompt",
                RootDecision::Prompt => unreachable!(),
            };
            entry.resolution = Some(PromptResolution {
                decision,
                remember,
                reason: reason.unwrap_or_else(|| default_reason.to_string()),
            });
            self.cv.notify_all();
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
