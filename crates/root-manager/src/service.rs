use crate::audit::{AuditEntry, AuditLogger};
use crate::config::RootRuntimeConfig;
use crate::diagnostics::{DiagnosticsEngine, DiagnosticsReport};
use crate::error::RootManagerError;
use crate::policy_store::{RootDecision, RootPolicyStore};
use crate::prompt::PromptBroker;
use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use application_storage::profile::ProfileManager;
use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::{AntiCheatPolicyGate, PolicyAction};
use runtime_core::proto::{
    DiagReportRequest, JsonRpcRequest, JsonRpcResponse, ProfileListResponse, ProfileSummary,
    ProfileSwitchRequest, ProfileSwitchResponse, RpcMethod, RuntimeStatusRequest,
    RuntimeStatusResponse, SuAuthorizeRequest, SuAuthorizeResponse, JSONRPC_VERSION,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Extension hook allowing `RootManagerService` to forward `module.*`, `snapshot.*`,
/// or `app.*` RPC methods when composed with other subsystem crates.
pub trait RpcFallbackHandler: Send + Sync {
    fn handle(&self, method: RpcMethod, req: &JsonRpcRequest) -> Option<JsonRpcResponse>;
}

/// Host-side root management service coordinating policies, prompts, audit logs,
/// runtime config, profiles, and diagnostics (F-21..F-27, F-38, F-39, F-41..F-44, F-61, F-63, F-64).
pub struct RootManagerService {
    layout: StorageLayout,
    db: Arc<Mutex<StateDb>>,
    config: Arc<Mutex<RootRuntimeConfig>>,
    config_path: PathBuf,
    prompt_broker: Arc<PromptBroker>,
    audit_logger: AuditLogger,
    external_gms_dir: Option<PathBuf>,
    fallback_handler: Option<Arc<dyn RpcFallbackHandler>>,
}

impl RootManagerService {
    pub fn new(layout: StorageLayout, mut db: StateDb) -> Result<Self, RootManagerError> {
        layout.ensure_initialized()?;
        {
            let mut pm = ProfileManager::new(&mut db, &layout);
            pm.ensure_default_profile()?;
        }

        let config_path = RootRuntimeConfig::default_path(&layout);
        let mut config = RootRuntimeConfig::load_or_default(&config_path)?;
        {
            let pm = ProfileManager::new(&mut db, &layout);
            if let Some(active) = pm.get_active_profile()? {
                config.active_profile = active.id;
            }
        }
        config.save(&config_path)?;

        let audit_logger = AuditLogger::from_layout(&layout);

        Ok(Self {
            layout,
            db: Arc::new(Mutex::new(db)),
            config: Arc::new(Mutex::new(config)),
            config_path,
            prompt_broker: Arc::new(PromptBroker::new()),
            audit_logger,
            external_gms_dir: None,
            fallback_handler: None,
        })
    }

    pub fn with_external_gms_dir(mut self, dir: PathBuf) -> Self {
        self.external_gms_dir = Some(dir);
        self
    }

    pub fn with_fallback_handler(mut self, handler: Arc<dyn RpcFallbackHandler>) -> Self {
        self.fallback_handler = Some(handler);
        self
    }

    pub fn layout(&self) -> &StorageLayout {
        &self.layout
    }

    pub fn db(&self) -> &Arc<Mutex<StateDb>> {
        &self.db
    }

    pub fn prompt_broker(&self) -> &Arc<PromptBroker> {
        &self.prompt_broker
    }

    pub fn audit_logger(&self) -> &AuditLogger {
        &self.audit_logger
    }

    pub fn config(&self) -> Result<RootRuntimeConfig, RootManagerError> {
        let guard = self
            .config
            .lock()
            .map_err(|_| RootManagerError::Validation("config lock poisoned".into()))?;
        Ok(guard.clone())
    }

    pub fn update_config<F>(&self, f: F) -> Result<RootRuntimeConfig, RootManagerError>
    where
        F: FnOnce(&mut RootRuntimeConfig),
    {
        let mut guard = self
            .config
            .lock()
            .map_err(|_| RootManagerError::Validation("config lock poisoned".into()))?;
        f(&mut guard);
        guard.save(&self.config_path)?;
        Ok(guard.clone())
    }

    /// Evaluates a `su.authorize` request, pausing on `Prompt` if needed and recording an audit entry.
    pub fn authorize_su(
        &self,
        req: &SuAuthorizeRequest,
    ) -> Result<SuAuthorizeResponse, RootManagerError> {
        AntiCheatPolicyGate::evaluate(PolicyAction::AuthorizedRootOp)?;

        let cfg = self.config()?;
        if cfg.safe_mode {
            let reason = "safe mode is active; root access disabled".to_string();
            let db = self
                .db
                .lock()
                .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
            let entry = AuditEntry::now(
                &req.profile_id,
                &req.package_name,
                req.uid,
                &req.command,
                "deny",
                &reason,
            );
            self.audit_logger.record(&db, &entry)?;
            return Ok(SuAuthorizeResponse {
                allowed: false,
                decision: "deny".to_string(),
                reason,
            });
        }

        let initial_decision = {
            let db = self
                .db
                .lock()
                .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
            let store = RootPolicyStore::new(&db);
            if !store.is_root_enabled(&req.profile_id)? {
                let reason = format!("root is disabled on profile '{}'", req.profile_id);
                let entry = AuditEntry::now(
                    &req.profile_id,
                    &req.package_name,
                    req.uid,
                    &req.command,
                    "deny",
                    &reason,
                );
                self.audit_logger.record(&db, &entry)?;
                return Ok(SuAuthorizeResponse {
                    allowed: false,
                    decision: "deny".to_string(),
                    reason,
                });
            }
            if let Some(policy) = store.get_policy(&req.profile_id, &req.package_name)? {
                let host_euid = unsafe { libc::geteuid() };
                if policy.uid != req.uid && req.uid != 0 && req.uid != host_euid {
                    let reason = format!(
                        "UID {} does not match policy UID {} for package '{}'",
                        req.uid, policy.uid, req.package_name
                    );
                    let entry = AuditEntry::now(
                        &req.profile_id,
                        &req.package_name,
                        req.uid,
                        &req.command,
                        "deny",
                        &reason,
                    );
                    self.audit_logger.record(&db, &entry)?;
                    return Ok(SuAuthorizeResponse {
                        allowed: false,
                        decision: "deny".to_string(),
                        reason,
                    });
                }
            }
            store.evaluate_decision(&req.profile_id, &req.package_name, cfg.default_prompt_action)?
        };

        let (mut final_decision, mut remember, mut reason) = match initial_decision {
            RootDecision::Allow => (
                RootDecision::Allow,
                false,
                "allowed by stored per-app root policy".to_string(),
            ),
            RootDecision::Deny => (
                RootDecision::Deny,
                false,
                "denied by stored per-app root policy".to_string(),
            ),
            RootDecision::Prompt => {
                let timeout = Duration::from_secs(cfg.prompt_timeout_secs.max(1));
                let res = self.prompt_broker.request_and_wait(
                    &req.profile_id,
                    &req.package_name,
                    req.uid,
                    &req.command,
                    timeout,
                )?;
                (res.decision, res.remember, res.reason)
            }
        };

        let db = self
            .db
            .lock()
            .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
        if final_decision == RootDecision::Allow {
            let latest_cfg = self.config()?;
            let store = RootPolicyStore::new(&db);
            if latest_cfg.safe_mode {
                final_decision = RootDecision::Deny;
                remember = false;
                reason = "safe mode activated while prompt was pending".to_string();
            } else if !store.is_root_enabled(&req.profile_id)? {
                final_decision = RootDecision::Deny;
                remember = false;
                reason = format!(
                    "root was disabled on profile '{}' while prompt was pending",
                    req.profile_id
                );
            }
        }

        let allowed = final_decision == RootDecision::Allow;
        let decision_str = final_decision.as_str().to_string();

        if remember {
            let store = RootPolicyStore::new(&db);
            store.set_policy(&req.profile_id, &req.package_name, req.uid, final_decision)?;
        }

        let entry = AuditEntry::now(
            &req.profile_id,
            &req.package_name,
            req.uid,
            &req.command,
            &decision_str,
            &reason,
        );
        self.audit_logger.record(&db, &entry)?;

        Ok(SuAuthorizeResponse {
            allowed,
            decision: decision_str,
            reason,
        })
    }

    pub fn runtime_status(
        &self,
        profile_override: Option<&str>,
    ) -> Result<RuntimeStatusResponse, RootManagerError> {
        let cfg = self.config()?;
        let profile_id = profile_override.unwrap_or(&cfg.active_profile).to_string();
        let db = self
            .db
            .lock()
            .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
        let store = RootPolicyStore::new(&db);
        let root_enabled = if cfg.safe_mode {
            false
        } else {
            store.is_root_enabled(&profile_id)?
        };
        let state = if cfg.safe_mode {
            "SafeMode".to_string()
        } else {
            "Ready".to_string()
        };

        Ok(RuntimeStatusResponse {
            state,
            active_profile: profile_id,
            root_enabled,
            pending_restart: cfg.pending_restart,
            safe_mode: cfg.safe_mode,
        })
    }

    pub fn list_profiles(&self) -> Result<ProfileListResponse, RootManagerError> {
        let mut db = self
            .db
            .lock()
            .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
        let pm = ProfileManager::new(&mut db, &self.layout);
        let profiles = pm
            .list_profiles()?
            .into_iter()
            .map(|p| ProfileSummary {
                id: p.id,
                name: p.name,
                kind: p.kind.as_str().to_string(),
                root_enabled: p.root_enabled,
                active: p.active,
            })
            .collect();
        Ok(ProfileListResponse { profiles })
    }

    pub fn switch_profile(
        &self,
        profile_id: &str,
    ) -> Result<ProfileSwitchResponse, RootManagerError> {
        let mut db = self
            .db
            .lock()
            .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
        let mut cfg = self
            .config
            .lock()
            .map_err(|_| RootManagerError::Validation("config lock poisoned".into()))?;

        let mut pm = ProfileManager::new(&mut db, &self.layout);
        pm.switch_profile(profile_id)?;

        cfg.active_profile = profile_id.to_string();
        cfg.pending_restart = true;
        cfg.save(&self.config_path)?;

        Ok(ProfileSwitchResponse {
            active_profile: cfg.active_profile.clone(),
            pending_restart: cfg.pending_restart,
        })
    }

    pub fn generate_diagnostics(
        &self,
        profile_override: Option<&str>,
    ) -> Result<DiagnosticsReport, RootManagerError> {
        let cfg = self.config()?;
        let profile_id = profile_override.unwrap_or(&cfg.active_profile);
        let db = self
            .db
            .lock()
            .map_err(|_| RootManagerError::Validation("db lock poisoned".into()))?;
        let store = RootPolicyStore::new(&db);
        let root_enabled = if cfg.safe_mode {
            false
        } else {
            store.is_root_enabled(profile_id)?
        };

        DiagnosticsEngine::generate_report(
            profile_id,
            root_enabled,
            self.external_gms_dir.as_deref(),
        )
    }

    /// Dispatches a JSON-RPC 2.0 request to the appropriate handler.
    pub fn handle_rpc(&self, req: &JsonRpcRequest) -> JsonRpcResponse {
        if req.jsonrpc != JSONRPC_VERSION {
            return JsonRpcResponse::err(
                req.id.clone(),
                -32600,
                format!("unsupported jsonrpc version '{}'", req.jsonrpc),
                None,
            );
        }

        let method = match req.parsed_method() {
            Ok(m) => m,
            Err(e) => {
                return JsonRpcResponse::err(req.id.clone(), -32601, e.to_string(), None);
            }
        };

        match method {
            RpcMethod::SuAuthorize => {
                let parsed: SuAuthorizeRequest = match serde_json::from_value(req.params.clone()) {
                    Ok(p) => p,
                    Err(e) => {
                        return JsonRpcResponse::err(
                            req.id.clone(),
                            -32602,
                            format!("invalid params: {e}"),
                            Some(serde_json::json!({ "exit_code": ExitCode::ValidationError.as_i32() })),
                        );
                    }
                };
                match self.authorize_su(&parsed) {
                    Ok(res) => match JsonRpcResponse::ok_typed(req.id.clone(), &res) {
                        Ok(resp) => resp,
                        Err(e) => JsonRpcResponse::err(req.id.clone(), -32603, e.to_string(), None),
                    },
                    Err(e) => Self::error_response(req.id.clone(), e),
                }
            }
            RpcMethod::RuntimeStatus => {
                let parsed: RuntimeStatusRequest = if req.params.is_null() {
                    RuntimeStatusRequest::default()
                } else {
                    match serde_json::from_value(req.params.clone()) {
                        Ok(p) => p,
                        Err(e) => {
                            return JsonRpcResponse::err(
                                req.id.clone(),
                                -32602,
                                format!("invalid params: {e}"),
                                Some(serde_json::json!({ "exit_code": ExitCode::ValidationError.as_i32() })),
                            );
                        }
                    }
                };
                match self.runtime_status(parsed.profile_id.as_deref()) {
                    Ok(res) => match JsonRpcResponse::ok_typed(req.id.clone(), &res) {
                        Ok(resp) => resp,
                        Err(e) => JsonRpcResponse::err(req.id.clone(), -32603, e.to_string(), None),
                    },
                    Err(e) => Self::error_response(req.id.clone(), e),
                }
            }
            RpcMethod::ProfileList => match self.list_profiles() {
                Ok(res) => match JsonRpcResponse::ok_typed(req.id.clone(), &res) {
                    Ok(resp) => resp,
                    Err(e) => JsonRpcResponse::err(req.id.clone(), -32603, e.to_string(), None),
                },
                Err(e) => Self::error_response(req.id.clone(), e),
            },
            RpcMethod::ProfileSwitch => {
                let parsed: ProfileSwitchRequest = match serde_json::from_value(req.params.clone())
                {
                    Ok(p) => p,
                    Err(e) => {
                        return JsonRpcResponse::err(
                            req.id.clone(),
                            -32602,
                            format!("invalid params: {e}"),
                            Some(serde_json::json!({ "exit_code": ExitCode::ValidationError.as_i32() })),
                        );
                    }
                };
                match self.switch_profile(&parsed.profile_id) {
                    Ok(res) => match JsonRpcResponse::ok_typed(req.id.clone(), &res) {
                        Ok(resp) => resp,
                        Err(e) => JsonRpcResponse::err(req.id.clone(), -32603, e.to_string(), None),
                    },
                    Err(e) => Self::error_response(req.id.clone(), e),
                }
            }
            RpcMethod::DiagReport => {
                let parsed: DiagReportRequest = if req.params.is_null() {
                    DiagReportRequest::default()
                } else {
                    match serde_json::from_value(req.params.clone()) {
                        Ok(p) => p,
                        Err(e) => {
                            return JsonRpcResponse::err(
                                req.id.clone(),
                                -32602,
                                format!("invalid params: {e}"),
                                Some(serde_json::json!({ "exit_code": ExitCode::ValidationError.as_i32() })),
                            );
                        }
                    }
                };
                match self.generate_diagnostics(parsed.profile_id.as_deref()) {
                    Ok(report) => {
                        let rpc_res = report.to_rpc_response();
                        match JsonRpcResponse::ok_typed(req.id.clone(), &rpc_res) {
                            Ok(resp) => resp,
                            Err(e) => {
                                JsonRpcResponse::err(req.id.clone(), -32603, e.to_string(), None)
                            }
                        }
                    }
                    Err(e) => Self::error_response(req.id.clone(), e),
                }
            }
            other => {
                if let Some(handler) = &self.fallback_handler {
                    if let Some(resp) = handler.handle(other, req) {
                        return resp;
                    }
                }
                JsonRpcResponse::err(
                    req.id.clone(),
                    -32601,
                    format!("method '{}' is not handled by root-manager", other.as_str()),
                    None,
                )
            }
        }
    }

    fn error_response(id: runtime_core::proto::RpcId, err: RootManagerError) -> JsonRpcResponse {
        let exit_code = err.exit_code().as_i32();
        JsonRpcResponse::err(
            id,
            -32000 - exit_code,
            err.to_string(),
            Some(serde_json::json!({ "exit_code": exit_code })),
        )
    }
}
