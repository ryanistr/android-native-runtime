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
    /// Probe `/dev/anr-binder`, `/dev/binder`, `/dev/hwbinder`, and `/dev/binderfs/*`
    /// verifying `open()` readability without simulating a service.
    pub fn probe() -> Self {
        Self::probe_candidates(&[
            "/dev/anr-binder",
            "/dev/binder",
            "/dev/hwbinder",
            "/dev/binderfs/binder",
            "/dev/binderfs/hwbinder",
            "/dev/binderfs/vndbinder",
        ])
    }

    fn probe_candidates(candidates: &[&str]) -> Self {
        for candidate in candidates {
            let path = Path::new(candidate);
            if std::fs::File::open(path).is_ok() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_candidates_returns_unavailable_for_missing_paths() {
        let transport = BinderTransport::probe_candidates(&[
            "/dev/anr-nonexistent-binder-1",
            "/dev/anr-nonexistent-binder-2",
        ]);
        assert_eq!(transport, BinderTransport::Unavailable);
        assert!(!transport.is_kernel_backed());
    }

    #[test]
    fn probe_candidates_requires_readable_file() {
        let transport = BinderTransport::probe_candidates(&["/dev/null"]);
        assert_eq!(
            transport,
            BinderTransport::KernelBinder {
                device_path: PathBuf::from("/dev/null"),
            }
        );
        assert!(transport.is_kernel_backed());
    }

    #[test]
    fn mock_binder_handles_transactions_in_tests_only() {
        let mut transport = BinderTransport::UserspaceMockBinder {
            transactions_handled: 0,
        };
        assert!(!transport.is_kernel_backed());
        let reply = transport
            .transact(&BinderTransaction {
                handle: 1,
                code: 2,
                payload: vec![1, 2, 3],
            })
            .expect("mock binder should succeed");
        assert_eq!(reply.status_code, 0);
        assert_eq!(reply.payload, vec![1, 2, 3]);
    }
}
