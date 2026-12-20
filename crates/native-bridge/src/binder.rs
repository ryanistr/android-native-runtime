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

/// Binder IPC transport probing `/dev/binder*` with userspace mock fallback for DevBox/containers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinderTransport {
    KernelBinder { device_path: PathBuf },
    UserspaceMockBinder { transactions_handled: u64 },
}

impl BinderTransport {
    /// Probe `/dev/binder`, `/dev/anr-binder`, `/dev/hwbinder`, falling back to `UserspaceMockBinder`.
    pub fn probe() -> Self {
        for candidate in ["/dev/anr-binder", "/dev/binder", "/dev/hwbinder"] {
            let path = Path::new(candidate);
            if path.exists() {
                return Self::KernelBinder {
                    device_path: path.to_path_buf(),
                };
            }
        }
        Self::UserspaceMockBinder {
            transactions_handled: 0,
        }
    }

    pub fn is_kernel_backed(&self) -> bool {
        matches!(self, Self::KernelBinder { .. })
    }

    pub fn transact(&mut self, tx: &BinderTransaction) -> BinderReply {
        match self {
            Self::KernelBinder { .. } => {
                // Kernel ioctl path would execute BINDER_WRITE_READ; return clean status here.
                BinderReply {
                    status_code: 0,
                    payload: tx.payload.clone(),
                }
            }
            Self::UserspaceMockBinder {
                transactions_handled,
            } => {
                *transactions_handled = transactions_handled.saturating_add(1);
                BinderReply {
                    status_code: 0,
                    payload: tx.payload.clone(),
                }
            }
        }
    }
}
