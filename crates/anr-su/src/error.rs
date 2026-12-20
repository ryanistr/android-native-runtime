use runtime_core::exit_codes::ExitCode;
use runtime_core::policy::PolicyError;
use runtime_core::proto::ProtoError;
use runtime_core::sandbox::SandboxError;
use thiserror::Error;

/// Error type for `anr-su` and `rootsvc`, mapping failures to canonical [`ExitCode`] values.
#[derive(Debug, Error)]
pub enum AnrSuError {
    #[error("IPC / UDS unreachable: {0}")]
    Ipc(#[from] std::io::Error),

    #[error("IPC error: {0}")]
    IpcMessage(String),

    #[error("policy denied: {0}")]
    PolicyDenied(String),

    #[error("policy gate error: {0}")]
    Policy(#[from] PolicyError),

    #[error("invalid arguments: {0}")]
    InvalidArgs(String),

    #[error("protocol error: {0}")]
    Proto(#[from] ProtoError),

    #[error("JSON-RPC error ({code}): {message}")]
    RpcError { code: i32, message: String },

    #[error("sandbox error: {0}")]
    Sandbox(#[from] SandboxError),

    #[error("command execution failed: {0}")]
    ExecFailed(String),
}

impl AnrSuError {
    /// Maps this error to the canonical [`ExitCode`]:
    /// - UDS/IPC failures -> `ExitCode::IpcUnreachable` (6)
    /// - Policy denials -> `ExitCode::PolicyViolation` (3)
    /// - Argument / protocol errors -> `ExitCode::ValidationError` (2)
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Ipc(_) | Self::IpcMessage(_) => ExitCode::IpcUnreachable,
            Self::PolicyDenied(_) => ExitCode::PolicyViolation,
            Self::Policy(e) => e.exit_code(),
            Self::InvalidArgs(_) | Self::Proto(_) => ExitCode::ValidationError,
            Self::RpcError { code, .. } => {
                if *code == -32000 - ExitCode::PolicyViolation.as_i32() {
                    ExitCode::PolicyViolation
                } else {
                    ExitCode::ValidationError
                }
            }
            Self::Sandbox(_) | Self::ExecFailed(_) => ExitCode::BootFailure,
        }
    }
}
