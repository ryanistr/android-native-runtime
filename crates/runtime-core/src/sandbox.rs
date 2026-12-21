use serde::{Deserialize, Serialize};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use thiserror::Error;

/// Linux capabilities dropped at container boundary (F-18).
pub const DROP_CAPABILITIES: [i32; 5] = [
    16, // CAP_SYS_MODULE
    17, // CAP_SYS_RAWIO
    22, // CAP_SYS_BOOT
    33, // CAP_MAC_ADMIN
    12, // CAP_NET_ADMIN
];

/// x86_64 syscalls blocked via seccomp-bpf (F-19).
pub const BLOCKED_SYSCALLS_X86_64: [i64; 5] = [
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_kexec_load,
    libc::SYS_pivot_root,
    libc::SYS_bpf,
];

const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_ALU: u16 = 0x04;
const BPF_AND: u16 = 0x50;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error("syscall {op} failed: {source}")]
    Syscall {
        op: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("command execution failed: {0}")]
    Command(#[from] std::io::Error),
    #[error("too many blocked syscalls for BPF filter")]
    FilterTooLarge,
    #[error("invalid syscall number {0} for x86_64 seccomp filter")]
    InvalidSyscall(i64),
    #[error("sandboxed command timed out after {0:?}")]
    TimedOut(Duration),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxConfig {
    pub enable_userns: bool,
    pub enable_mountns: bool,
    pub no_new_privs: bool,
    pub drop_caps: Vec<i32>,
    pub blocked_syscalls: Vec<i64>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            enable_userns: true,
            enable_mountns: true,
            no_new_privs: true,
            drop_caps: DROP_CAPABILITIES.to_vec(),
            blocked_syscalls: BLOCKED_SYSCALLS_X86_64.to_vec(),
        }
    }
}

/// Enforces `PR_SET_NO_NEW_PRIVS` on the current process (F-17).
pub fn apply_no_new_privs() -> Result<(), SandboxError> {
    let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if rc != 0 {
        return Err(SandboxError::Syscall {
            op: "prctl(PR_SET_NO_NEW_PRIVS)",
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(())
}

/// Drops the specified capabilities from the bounding set via `PR_CAPBSET_DROP` (F-18).
/// Note: requires `CAP_SETPCAP` (automatically present inside a new user namespace).
pub fn drop_bounding_capabilities(caps: &[i32]) -> Result<(), SandboxError> {
    for &cap in caps {
        let present = unsafe { libc::prctl(libc::PR_CAPBSET_READ, cap as libc::c_ulong, 0, 0, 0) };
        if present < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINVAL) {
                continue;
            }
            return Err(SandboxError::Syscall {
                op: "prctl(PR_CAPBSET_READ)",
                source: err,
            });
        }
        if present == 1 {
            let rc = unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap as libc::c_ulong, 0, 0, 0) };
            if rc != 0 {
                return Err(SandboxError::Syscall {
                    op: "prctl(PR_CAPBSET_DROP)",
                    source: std::io::Error::last_os_error(),
                });
            }
        }
    }
    Ok(())
}

const fn bpf_stmt(code: u16, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

const fn bpf_jump(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

/// Builds a classic BPF seccomp filter blocking `blocked_syscalls` with `EPERM` on `x86_64`.
pub fn build_seccomp_bpf(blocked_syscalls: &[i64]) -> Result<Vec<libc::sock_filter>, SandboxError> {
    if blocked_syscalls.len() > 100 {
        return Err(SandboxError::FilterTooLarge);
    }

    let mut filter = Vec::with_capacity(6 + blocked_syscalls.len() * 2);
    // Load seccomp_data.arch (offset 4)
    filter.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 4));
    // Verify AUDIT_ARCH_X86_64
    filter.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH_X86_64, 1, 0));
    filter.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS));
    // Load seccomp_data.nr (offset 0) and mask off X32_SYSCALL_BIT (0x4000_0000)
    filter.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 0));
    filter.push(bpf_stmt(BPF_ALU | BPF_AND | BPF_K, !X32_SYSCALL_BIT));

    let deny_ret = SECCOMP_RET_ERRNO | (libc::EPERM as u32 & 0x0000_ffff);
    for &nr in blocked_syscalls {
        if nr < 0 || nr > i32::MAX as i64 {
            return Err(SandboxError::InvalidSyscall(nr));
        }
        filter.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr as u32, 0, 1));
        filter.push(bpf_stmt(BPF_RET | BPF_K, deny_ret));
    }

    filter.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    Ok(filter)
}

/// Installs a seccomp-bpf filter on the current process (`PR_SET_SECCOMP`, `SECCOMP_MODE_FILTER`).
/// Caller must ensure `PR_SET_NO_NEW_PRIVS` is already set.
pub fn install_seccomp_filter(blocked_syscalls: &[i64]) -> Result<(), SandboxError> {
    let mut filter = build_seccomp_bpf(blocked_syscalls)?;
    let prog = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    let rc = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &prog as *const libc::sock_fprog,
            0,
            0,
        )
    };
    if rc != 0 {
        return Err(SandboxError::Syscall {
            op: "prctl(PR_SET_SECCOMP)",
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(())
}

fn write_proc_file(path: &[u8], data: &[u8], ignore_enoent: bool) -> std::io::Result<()> {
    let fd = unsafe {
        libc::open(
            path.as_ptr() as *const libc::c_char,
            libc::O_WRONLY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        if ignore_enoent && err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(());
        }
        return Err(err);
    }
    let mut written = 0usize;
    while written < data.len() {
        let n = unsafe {
            libc::write(
                fd,
                data[written..].as_ptr() as *const libc::c_void,
                data.len() - written,
            )
        };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(err);
        }
        written += n as usize;
    }
    let rc = unsafe { libc::close(fd) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn map_current_user_namespace(uid: u32, gid: u32) -> Result<(), SandboxError> {
    let (uid_map, gid_map) = user_namespace_maps(uid, gid);

    write_proc_file(b"/proc/self/setgroups\0", b"deny", true).map_err(|source| {
        SandboxError::Syscall {
            op: "write /proc/self/setgroups",
            source,
        }
    })?;
    write_proc_file(b"/proc/self/uid_map\0", uid_map.as_bytes(), false).map_err(|source| {
        SandboxError::Syscall {
            op: "write /proc/self/uid_map",
            source,
        }
    })?;
    write_proc_file(b"/proc/self/gid_map\0", gid_map.as_bytes(), false).map_err(|source| {
        SandboxError::Syscall {
            op: "write /proc/self/gid_map",
            source,
        }
    })
}

fn user_namespace_maps(uid: u32, gid: u32) -> (String, String) {
    (format!("0 {uid} 1\n"), format!("0 {gid} 1\n"))
}

/// Runs a command inside an isolated user/mount namespace when enabled,
/// dropping `config.drop_caps` from `CapBnd`, enforcing `PR_SET_NO_NEW_PRIVS`,
/// and installing seccomp-bpf in the child before `exec`.
pub fn run_in_userns(
    program: &str,
    args: &[&str],
    config: &SandboxConfig,
) -> Result<Output, SandboxError> {
    run_in_userns_with_timeout(program, args, config, None)
}

/// Runs a command inside an isolated user/mount namespace with an optional execution timeout.
pub fn run_in_userns_with_timeout(
    program: &str,
    args: &[&str],
    config: &SandboxConfig,
    timeout: Option<Duration>,
) -> Result<Output, SandboxError> {
    let mut cmd = Command::new(program);
    cmd.args(args);

    let enable_userns = config.enable_userns;
    let enable_mountns = config.enable_mountns;
    let no_new_privs = config.no_new_privs;
    let drop_caps = config.drop_caps.clone();
    let blocked = config.blocked_syscalls.clone();

    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    let euid = unsafe { libc::geteuid() };

    unsafe {
        cmd.pre_exec(move || {
            if enable_userns || enable_mountns {
                let mut flags = 0;
                if enable_userns {
                    flags |= libc::CLONE_NEWUSER;
                }
                if enable_mountns {
                    flags |= libc::CLONE_NEWNS;
                }
                if libc::unshare(flags) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if enable_userns {
                    map_current_user_namespace(uid, gid).map_err(|error| match error {
                        SandboxError::Syscall { source, .. } => source,
                        _ => std::io::Error::other(error.to_string()),
                    })?;
                }
            }

            if !drop_caps.is_empty() && (enable_userns || euid == 0) {
                drop_bounding_capabilities(&drop_caps).map_err(|e| match e {
                    SandboxError::Syscall { source, .. } => source,
                    _ => std::io::Error::other(e.to_string()),
                })?;
            }

            if no_new_privs {
                apply_no_new_privs().map_err(|e| match e {
                    SandboxError::Syscall { source, .. } => source,
                    _ => std::io::Error::other(e.to_string()),
                })?;
            }
            if !blocked.is_empty() {
                install_seccomp_filter(&blocked).map_err(|e| match e {
                    SandboxError::Syscall { source, .. } => source,
                    _ => std::io::Error::other(e.to_string()),
                })?;
            }
            Ok(())
        });
    }

    let Some(limit) = timeout else {
        return Ok(cmd.output()?);
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut p) = stdout_pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut p) = stderr_pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(SandboxError::TimedOut(limit));
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Host kernel and device capabilities required for an ANR-owned local Android container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCapabilities {
    pub binderfs_listed: bool,
    pub binderfs_control_present: bool,
    pub overlayfs_listed: bool,
    pub binder_device: bool,
    pub ashmem_device: bool,
    pub memfd_available: bool,
    pub render_node: bool,
    pub kvm_device: bool,
    pub userns_available: bool,
}

impl HostCapabilities {
    /// Returns human-readable missing kernel prerequisites for local Android container boot.
    pub fn container_blockers(&self) -> Vec<&'static str> {
        let mut blockers = Vec::new();
        if !self.binderfs_listed {
            blockers.push("binderfs not listed in /proc/filesystems");
        }
        if !self.overlayfs_listed {
            blockers.push("overlayfs not listed in /proc/filesystems");
        }
        if !self.binder_device {
            blockers.push("/dev/binder device missing");
        }
        if !self.ashmem_device && !self.memfd_available {
            blockers.push("/dev/ashmem device missing");
        }
        if !self.render_node {
            blockers.push("/dev/dri/renderD* missing");
        }
        if !self.userns_available {
            blockers.push("unprivileged user namespaces unavailable");
        }
        blockers
    }

    pub fn can_boot_container(&self) -> bool {
        self.container_blockers().is_empty()
    }
}

fn probe_memfd_available() -> bool {
    let fd = unsafe {
        libc::memfd_create(
            b"anr-probe\0".as_ptr() as *const libc::c_char,
            libc::MFD_CLOEXEC,
        )
    };
    if fd >= 0 {
        unsafe { libc::close(fd) };
        true
    } else {
        false
    }
}

/// Probes the current Linux host for ANR local Android container prerequisites.
/// Never starts or attaches to an external runtime, emulator, or device.
pub fn probe_host_capabilities() -> HostCapabilities {
    let filesystems = std::fs::read_to_string("/proc/filesystems").ok();
    let has_fs = |name: &str| {
        filesystems
            .as_deref()
            .map(|list| list.split_whitespace().any(|s| s == name))
            .unwrap_or(false)
    };
    let binderfs_listed = has_fs("binder");
    let binderfs_control_present = Path::new("/dev/binderfs/binder-control").exists();
    let overlayfs_listed = has_fs("overlay");
    let binder_device = [
        "/dev/binder",
        "/dev/binderfs/binder",
        "/dev/binderfs/hwbinder",
        "/dev/binderfs/vndbinder",
    ]
    .iter()
    .any(|p| Path::new(p).exists());
    let ashmem_device = Path::new("/dev/ashmem").exists();
    let memfd_available = probe_memfd_available();
    let render_node = std::fs::read_dir("/dev/dri")
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().as_encoded_bytes().starts_with(b"renderD"))
        })
        .unwrap_or(false);
    let kvm_device = Path::new("/dev/kvm").exists();
    let userns_available = Command::new("unshare")
        .args(["-Ur", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    HostCapabilities {
        binderfs_listed,
        binderfs_control_present,
        overlayfs_listed,
        binder_device,
        ashmem_device,
        memfd_available,
        render_node,
        kvm_device,
        userns_available,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_namespace_maps_guest_root_to_the_callers_ids() {
        assert_eq!(
            user_namespace_maps(1000, 1001),
            ("0 1000 1\n".to_string(), "0 1001 1\n".to_string())
        );
    }

    #[test]
    fn host_capabilities_reports_missing_prerequisites() {
        let caps = HostCapabilities {
            binderfs_listed: false,
            binderfs_control_present: false,
            overlayfs_listed: true,
            binder_device: false,
            ashmem_device: false,
            memfd_available: false,
            render_node: false,
            kvm_device: false,
            userns_available: true,
        };
        assert!(!caps.can_boot_container());
        let blockers = caps.container_blockers();
        assert_eq!(blockers.len(), 4);
        assert!(blockers.contains(&"binderfs not listed in /proc/filesystems"));
        assert!(blockers.contains(&"/dev/binder device missing"));
        assert!(blockers.contains(&"/dev/ashmem device missing"));
        assert!(blockers.contains(&"/dev/dri/renderD* missing"));
    }

    #[test]
    fn host_capabilities_memfd_satisfies_ashmem_requirement() {
        let caps = HostCapabilities {
            binderfs_listed: true,
            binderfs_control_present: true,
            overlayfs_listed: true,
            binder_device: true,
            ashmem_device: false,
            memfd_available: true,
            render_node: true,
            kvm_device: false,
            userns_available: true,
        };
        assert!(caps.can_boot_container());
        assert!(caps.container_blockers().is_empty());
    }

    #[test]
    fn host_capabilities_binder_control_alone_does_not_satisfy_binder_device() {
        let caps = HostCapabilities {
            binderfs_listed: true,
            binderfs_control_present: true,
            overlayfs_listed: true,
            binder_device: false,
            ashmem_device: false,
            memfd_available: true,
            render_node: true,
            kvm_device: false,
            userns_available: true,
        };
        assert!(!caps.can_boot_container());
        assert_eq!(caps.container_blockers(), vec!["/dev/binder device missing"]);
    }

    #[test]
    fn host_capabilities_ready_when_all_container_reqs_present() {
        let caps = HostCapabilities {
            binderfs_listed: true,
            binderfs_control_present: true,
            overlayfs_listed: true,
            binder_device: true,
            ashmem_device: true,
            memfd_available: true,
            render_node: true,
            kvm_device: false,
            userns_available: true,
        };
        assert!(caps.can_boot_container());
        assert!(caps.container_blockers().is_empty());
    }

    #[test]
    fn probe_memfd_available_succeeds_on_linux() {
        assert!(probe_memfd_available());
    }
}
