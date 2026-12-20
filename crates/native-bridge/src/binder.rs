use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Linux kernel Binder `BINDER_VERSION` ioctl request (`_IOWR('b', 9, struct binder_version)`).
pub const BINDER_VERSION: u64 = 0xC004_6209;

/// Linux kernel binderfs `BINDER_CTL_ADD` ioctl request (`_IOWR('b', 1, struct binderfs_device)`).
/// `struct binderfs_device` holds `char name[256]`, `u32 major`, `u32 minor` (264 bytes).
pub const BINDER_CTL_ADD: u64 = 0xC108_6201;

/// ABI-compatible payload for `ioctl(fd, BINDER_VERSION, &mut ver)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BinderVersion {
    pub protocol_version: i32,
}

/// Diagnostic result of probing a Linux kernel Binder character device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinderProbeReport {
    pub device_path: PathBuf,
    pub readable: bool,
    pub writable: bool,
    pub protocol_version: Option<i32>,
    pub error: Option<String>,
}

/// Open a Binder device node and perform the `BINDER_VERSION` ioctl handshake.
///
/// Opens with `O_RDWR | O_CLOEXEC`. On `EACCES`, falls back to `O_RDONLY | O_CLOEXEC`
/// so the report distinguishes read-only permissions from missing devices or
/// unsupported ioctl targets.
pub fn probe_kernel_binder(path: &Path) -> BinderProbeReport {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::io::{AsRawFd, FromRawFd};

        let c_path = match CString::new(path.as_os_str().as_bytes()) {
            Ok(p) => p,
            Err(e) => {
                return BinderProbeReport {
                    device_path: path.to_path_buf(),
                    readable: false,
                    writable: false,
                    protocol_version: None,
                    error: Some(format!("invalid device path: {e}")),
                };
            }
        };

        let (file, readable, writable) = {
            let rw_fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
            if rw_fd >= 0 {
                let file = unsafe { std::fs::File::from_raw_fd(rw_fd) };
                (file, true, true)
            } else {
                let rw_err = std::io::Error::last_os_error();
                if rw_err.raw_os_error() == Some(libc::EACCES) {
                    let ro_fd =
                        unsafe { libc::open(c_path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
                    if ro_fd >= 0 {
                        let file = unsafe { std::fs::File::from_raw_fd(ro_fd) };
                        (file, true, false)
                    } else {
                        let ro_err = std::io::Error::last_os_error();
                        return BinderProbeReport {
                            device_path: path.to_path_buf(),
                            readable: false,
                            writable: false,
                            protocol_version: None,
                            error: Some(format!("open failed (O_RDWR: {rw_err}; O_RDONLY: {ro_err})")),
                        };
                    }
                } else {
                    return BinderProbeReport {
                        device_path: path.to_path_buf(),
                        readable: false,
                        writable: false,
                        protocol_version: None,
                        error: Some(format!("open failed: {rw_err}")),
                    };
                }
            }
        };

        let mut version = BinderVersion::default();
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), BINDER_VERSION as _, &mut version) };
        if rc == 0 {
            BinderProbeReport {
                device_path: path.to_path_buf(),
                readable,
                writable,
                protocol_version: Some(version.protocol_version),
                error: None,
            }
        } else {
            let ioctl_err = std::io::Error::last_os_error();
            BinderProbeReport {
                device_path: path.to_path_buf(),
                readable,
                writable,
                protocol_version: None,
                error: Some(format!("BINDER_VERSION ioctl failed: {ioctl_err}")),
            }
        }
    }

    #[cfg(not(unix))]
    {
        BinderProbeReport {
            device_path: path.to_path_buf(),
            readable: false,
            writable: false,
            protocol_version: None,
            error: Some("kernel Binder probing requires Unix/Linux".to_string()),
        }
    }
}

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
    KernelBinder {
        device_path: PathBuf,
    },
    KernelBinderReady {
        device_path: PathBuf,
        protocol_version: i32,
    },
    UserspaceMockBinder {
        transactions_handled: u64,
    },
}

impl BinderTransport {
    /// Probe `/dev/anr-binder`, `/dev/binder`, `/dev/hwbinder`, and `/dev/binderfs/*`
    /// using `open()` and `BINDER_VERSION` ioctl without simulating a service.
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
            let report = probe_kernel_binder(Path::new(candidate));
            if let Some(protocol_version) = report.protocol_version {
                return Self::KernelBinderReady {
                    device_path: report.device_path,
                    protocol_version,
                };
            }
            if report.readable {
                return Self::KernelBinder {
                    device_path: report.device_path,
                };
            }
        }
        Self::Unavailable
    }

    pub fn is_kernel_backed(&self) -> bool {
        matches!(
            self,
            Self::KernelBinder { .. } | Self::KernelBinderReady { .. }
        )
    }

    pub fn transact(&mut self, tx: &BinderTransaction) -> std::io::Result<BinderReply> {
        match self {
            Self::Unavailable | Self::KernelBinder { .. } | Self::KernelBinderReady { .. } => Err(
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "kernel Binder transport unavailable",
                ),
            ),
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
    fn binder_version_struct_layout() {
        assert_eq!(std::mem::size_of::<BinderVersion>(), 4);
        assert_eq!(std::mem::align_of::<BinderVersion>(), 4);
    }

    #[test]
    fn binder_ioctl_constants_match_linux_x86_64_abi() {
        const IOC_NRBITS: u32 = 8;
        const IOC_TYPEBITS: u32 = 8;
        const IOC_SIZEBITS: u32 = 14;
        const IOC_NRSHIFT: u32 = 0;
        const IOC_TYPESHIFT: u32 = IOC_NRSHIFT + IOC_NRBITS;
        const IOC_SIZESHIFT: u32 = IOC_TYPESHIFT + IOC_TYPEBITS;
        const IOC_DIRSHIFT: u32 = IOC_SIZESHIFT + IOC_SIZEBITS;
        const IOC_WRITE: u64 = 1;
        const IOC_READ: u64 = 2;

        let iowr = |ty: u8, nr: u8, size: usize| -> u64 {
            ((IOC_READ | IOC_WRITE) << IOC_DIRSHIFT)
                | ((size as u64) << IOC_SIZESHIFT)
                | ((ty as u64) << IOC_TYPESHIFT)
                | ((nr as u64) << IOC_NRSHIFT)
        };

        assert_eq!(BINDER_VERSION, iowr(b'b', 9, std::mem::size_of::<i32>()));
        assert_eq!(BINDER_VERSION, 0xC004_6209);
        assert_eq!(BINDER_CTL_ADD, iowr(b'b', 1, 256 + 4 + 4));
        assert_eq!(BINDER_CTL_ADD, 0xC108_6201);
    }

    #[test]
    fn probe_kernel_binder_reports_missing_device_honestly() {
        let missing = Path::new("/dev/anr-definitely-missing-binder");
        let report = probe_kernel_binder(missing);
        assert_eq!(report.device_path, missing);
        assert!(!report.readable);
        assert!(!report.writable);
        assert_eq!(report.protocol_version, None);
        assert!(report.error.as_deref().is_some_and(|e| !e.is_empty()));
    }

    #[test]
    fn probe_kernel_binder_reports_ioctl_failure_on_regular_file() {
        let unique = format!(
            "anr-binder-probe-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::write(&path, b"not a binder device").expect("write temp file");

        let report = probe_kernel_binder(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(report.device_path, path);
        assert!(report.readable);
        assert!(report.writable);
        assert_eq!(report.protocol_version, None);
        assert!(
            report
                .error
                .as_deref()
                .is_some_and(|e| e.contains("BINDER_VERSION ioctl failed")),
            "unexpected error: {:?}",
            report.error
        );
    }

    #[test]
    fn probe_kernel_binder_reports_ioctl_failure_on_dev_null() {
        let report = probe_kernel_binder(Path::new("/dev/null"));
        assert!(report.readable);
        assert!(report.writable);
        assert_eq!(report.protocol_version, None);
        assert!(
            report
                .error
                .as_deref()
                .is_some_and(|e| e.contains("BINDER_VERSION ioctl failed")),
            "unexpected error: {:?}",
            report.error
        );
    }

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
    fn kernel_binder_ready_is_kernel_backed_and_transact_returns_unsupported() {
        let mut transport = BinderTransport::KernelBinderReady {
            device_path: PathBuf::from("/dev/binderfs/binder"),
            protocol_version: 8,
        };
        assert!(transport.is_kernel_backed());
        let err = transport
            .transact(&BinderTransaction {
                handle: 0,
                code: 1,
                payload: vec![],
            })
            .expect_err("transact not implemented yet");
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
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
