use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinderTransaction {
    pub handle: u32,
    pub code: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinderReply {
    pub status_code: i32,
    pub payload: Vec<u8>,
}

/// Binder IPC transport probing `/dev/binder*` with explicit mock selection for tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinderTransport {
    Unavailable,
    KernelBinder { device_path: PathBuf },
    UserspaceMockBinder { transactions_handled: u64 },
}

impl BinderTransport {
    /// Probe `/dev/binder`, `/dev/anr-binder`, `/dev/hwbinder`, without simulating a service.
    pub fn probe() -> Self {
        for candidate in ["/dev/anr-binder", "/dev/binder", "/dev/hwbinder"] {
            let path = Path::new(candidate);
            if path.exists() {
                return Self::KernelBinder {
                    device_path: path.to_path_buf(),
                };
            }
        }
        Self::Unavailable
    }

    pub fn is_kernel_backed(&self) -> bool {
        matches!(self, Self::KernelBinder { .. })
    }

    pub fn transact(&mut self, tx: &BinderTransaction) -> std::io::Result<BinderReply> {
        match self {
            Self::Unavailable | Self::KernelBinder { .. } => Err(std::io::Error::new(std::io::ErrorKind::Unsupported,"kernel Binder transport unavailable")),
            Self::UserspaceMockBinder {
                transactions_handled,
            } => {
                *transactions_handled = transactions_handled.saturating_add(1);
                Ok(BinderReply {
                    status_code: 0,
                    payload: tx.payload.clone(),
                })
            }
        }
    }
}
