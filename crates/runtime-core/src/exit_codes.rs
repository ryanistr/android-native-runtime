use serde::{Deserialize, Serialize};
use std::fmt;

/// Canonical exit codes for `anr` CLI and runtime orchestrator operations.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExitCode {
    Success = 0,
    ValidationError = 2,
    PolicyViolation = 3,
    DependencyOrCollision = 4,
    BootFailure = 5,
    IpcUnreachable = 6,
}

impl ExitCode {
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Success => "Success",
            Self::ValidationError => "Validation or argument error",
            Self::PolicyViolation => "Policy or security violation",
            Self::DependencyOrCollision => "Dependency or file collision",
            Self::BootFailure => "Runtime boot failure (Safe Mode triggered)",
            Self::IpcUnreachable => "IPC / daemon unreachable",
        }
    }
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        std::process::ExitCode::from(code.as_i32() as u8)
    }
}

impl fmt::Display for ExitCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.as_i32(), self.description())
    }
}
