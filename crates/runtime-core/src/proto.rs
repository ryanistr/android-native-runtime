use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use thiserror::Error;

pub const JSONRPC_VERSION: &str = "2.0";
pub const SOCKET_FILENAME: &str = "rootsvc.sock";
pub const CONTAINER_SOCKET_PATH: &str = "/dev/anr/rootsvc.sock";

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("JSON serialization/deserialization failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unknown RPC method: {0}")]
    UnknownMethod(String),
    #[error("invalid JSON-RPC version: {0}")]
    InvalidVersion(String),
}

/// Resolves host Unix domain socket path:
/// `$XDG_RUNTIME_DIR/android-native-runtime/rootsvc.sock` or `/tmp/android-native-runtime-$UID/rootsvc.sock`.
pub fn host_socket_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg)
                .join("android-native-runtime")
                .join(SOCKET_FILENAME);
        }
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/android-native-runtime-{uid}")).join(SOCKET_FILENAME)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    String(String),
    Number(i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: RpcId,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

impl JsonRpcRequest {
    pub fn new(id: RpcId, method: RpcMethod, params: serde_json::Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            method: method.as_str().to_string(),
            params,
        }
    }

    pub fn from_typed<T: Serialize>(
        id: RpcId,
        method: RpcMethod,
        params: &T,
    ) -> Result<Self, ProtoError> {
        Ok(Self::new(id, method, serde_json::to_value(params)?))
    }

    pub fn parsed_method(&self) -> Result<RpcMethod, ProtoError> {
        self.method.parse()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: RpcId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn ok(id: RpcId, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn ok_typed<T: Serialize>(id: RpcId, result: &T) -> Result<Self, ProtoError> {
        Ok(Self::ok(id, serde_json::to_value(result)?))
    }

    pub fn err(id: RpcId, code: i32, message: impl Into<String>, data: Option<serde_json::Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

pub fn encode_line<T: Serialize>(msg: &T) -> Result<String, ProtoError> {
    let mut s = serde_json::to_string(msg)?;
    s.push('\n');
    Ok(s)
}

pub fn decode_line<T: DeserializeOwned>(line: &str) -> Result<T, ProtoError> {
    let trimmed = line.trim();
    Ok(serde_json::from_str(trimmed)?)
}

/// All 15 IPC methods defined in Interface Contract #2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RpcMethod {
    SuAuthorize,
    RuntimeStatus,
    ModuleList,
    ModuleInstall,
    ModuleToggle,
    ModuleRemove,
    ProfileList,
    ProfileSwitch,
    SnapshotCreate,
    SnapshotRollback,
    AppInstall,
    AppUpdate,
    AppLaunch,
    AppList,
    DiagReport,
}

impl RpcMethod {
    pub const ALL: [RpcMethod; 15] = [
        Self::SuAuthorize,
        Self::RuntimeStatus,
        Self::ModuleList,
        Self::ModuleInstall,
        Self::ModuleToggle,
        Self::ModuleRemove,
        Self::ProfileList,
        Self::ProfileSwitch,
        Self::SnapshotCreate,
        Self::SnapshotRollback,
        Self::AppInstall,
        Self::AppUpdate,
        Self::AppLaunch,
        Self::AppList,
        Self::DiagReport,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SuAuthorize => "su.authorize",
            Self::RuntimeStatus => "runtime.status",
            Self::ModuleList => "module.list",
            Self::ModuleInstall => "module.install",
            Self::ModuleToggle => "module.toggle",
            Self::ModuleRemove => "module.remove",
            Self::ProfileList => "profile.list",
            Self::ProfileSwitch => "profile.switch",
            Self::SnapshotCreate => "snapshot.create",
            Self::SnapshotRollback => "snapshot.rollback",
            Self::AppInstall => "app.install",
            Self::AppUpdate => "app.update",
            Self::AppLaunch => "app.launch",
            Self::AppList => "app.list",
            Self::DiagReport => "diag.report",
        }
    }
}

impl fmt::Display for RpcMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RpcMethod {
    type Err = ProtoError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "su.authorize" => Ok(Self::SuAuthorize),
            "runtime.status" => Ok(Self::RuntimeStatus),
            "module.list" => Ok(Self::ModuleList),
            "module.install" => Ok(Self::ModuleInstall),
            "module.toggle" => Ok(Self::ModuleToggle),
            "module.remove" => Ok(Self::ModuleRemove),
            "profile.list" => Ok(Self::ProfileList),
            "profile.switch" => Ok(Self::ProfileSwitch),
            "snapshot.create" => Ok(Self::SnapshotCreate),
            "snapshot.rollback" => Ok(Self::SnapshotRollback),
            "app.install" => Ok(Self::AppInstall),
            "app.update" => Ok(Self::AppUpdate),
            "app.launch" => Ok(Self::AppLaunch),
            "app.list" => Ok(Self::AppList),
            "diag.report" => Ok(Self::DiagReport),
            other => Err(ProtoError::UnknownMethod(other.to_string())),
        }
    }
}

// --- Typed Request & Response Payloads for all 15 methods ---

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuAuthorizeRequest {
    pub profile_id: String,
    pub package_name: String,
    pub uid: u32,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuAuthorizeResponse {
    pub allowed: bool,
    pub decision: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RuntimeStatusRequest {
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeStatusResponse {
    pub state: String,
    pub active_profile: String,
    pub root_enabled: bool,
    pub pending_restart: bool,
    pub safe_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleListRequest {
    pub profile_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleListResponse {
    pub modules: Vec<ModuleSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleInstallRequest {
    pub profile_id: String,
    pub zip_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleInstallResponse {
    pub module_id: String,
    pub pending_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleToggleRequest {
    pub profile_id: String,
    pub module_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleToggleResponse {
    pub module_id: String,
    pub enabled: bool,
    pub pending_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRemoveRequest {
    pub profile_id: String,
    pub module_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRemoveResponse {
    pub removed: bool,
    pub pending_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProfileListRequest {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub root_enabled: bool,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileListResponse {
    pub profiles: Vec<ProfileSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSwitchRequest {
    pub profile_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSwitchResponse {
    pub active_profile: String,
    pub pending_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotCreateRequest {
    pub profile_id: String,
    pub kind: String,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotCreateResponse {
    pub snapshot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRollbackRequest {
    pub snapshot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRollbackResponse {
    pub restored: bool,
    pub profile_id: String,
    pub pending_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInstallRequest {
    pub profile_id: String,
    pub apk_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInstallResponse {
    pub package_name: String,
    pub version_code: i64,
    pub sig_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateRequest {
    pub profile_id: String,
    pub apk_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateResponse {
    pub package_name: String,
    pub version_code: i64,
    pub cache_invalidated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLaunchRequest {
    pub profile_id: String,
    pub package_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLaunchResponse {
    pub launched: bool,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppListRequest {
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSummary {
    pub package_name: String,
    pub version_name: String,
    pub version_code: i64,
    pub abi: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppListResponse {
    pub apps: Vec<AppSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DiagReportRequest {
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagReportResponse {
    pub play_services_present: bool,
    pub tee_available: bool,
    pub basic_integrity_possible: bool,
    pub device_integrity_possible: bool,
    pub strong_integrity_possible: bool,
    pub root_enabled: bool,
    pub notes: Vec<String>,
}
