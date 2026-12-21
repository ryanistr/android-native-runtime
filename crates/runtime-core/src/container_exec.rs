use crate::container::{BootPlan, ContainerError, GuestProcessProbe};
use crate::sandbox::{apply_no_new_privs, map_current_user_namespace};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

/// Execution mode for container mount plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Validate and return rendered mount commands without touching host mounts.
    DryRun,
    /// Create required directories and execute mounts with rollback on failure.
    Real,
}

/// Handle describing a spawned container init process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerProcess {
    pub pid: u32,
    pub rootfs_dir: PathBuf,
    pub log_path: PathBuf,
    pub started_at: u64,
}

/// Observed status of a single Android guest process probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeStatus {
    pub name: String,
    pub expected_path: PathBuf,
    pub running: bool,
    pub pid: Option<u32>,
    pub matched_via: Option<String>,
}

/// Parsed, validated representation of a single mount step from `BootPlan::mount_commands`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedMount {
    raw: String,
    fstype: String,
    source: PathBuf,
    target: PathBuf,
    options: Vec<String>,
    bind: bool,
    rbind: bool,
    loop_dev: bool,
}

/// Executes a `BootPlan`'s mount commands in either `DryRun` or `Real` mode.
///
/// Never runs shell commands or untrusted guest scripts on the host.
/// In `Real` mode, any failure triggers best-effort reverse-order rollback unmounts.
pub fn execute_mount_plan(
    plan: &BootPlan,
    mode: ExecutionMode,
) -> Result<Vec<String>, ContainerError> {
    let mut parsed_steps = Vec::with_capacity(plan.mount_commands.len());
    for raw in &plan.mount_commands {
        parsed_steps.push(parse_mount_command(raw)?);
    }

    match mode {
        ExecutionMode::DryRun => Ok(parsed_steps.into_iter().map(|s| s.raw).collect()),
        ExecutionMode::Real => {
            let mut executed = Vec::with_capacity(parsed_steps.len());
            let mut mounted_targets: Vec<PathBuf> = Vec::with_capacity(parsed_steps.len());

            for step in &parsed_steps {
                if let Err(err) = apply_mount_step(step) {
                    rollback_mounts(&mounted_targets);
                    return Err(err);
                }
                mounted_targets.push(step.target.clone());
                executed.push(step.raw.clone());
            }

            Ok(executed)
        }
    }
}

/// Probes a procfs directory (or container rootfs containing `proc/`) to detect live
/// Android guest processes matching `probes`. Never fakes readiness.
pub fn probe_guest_processes(
    rootfs_pid_or_proc: &Path,
    probes: &[GuestProcessProbe],
) -> Vec<ProbeStatus> {
    let proc_dir = resolve_proc_dir(rootfs_pid_or_proc);
    let pids = collect_numeric_pids(&proc_dir);

    let mut statuses: Vec<ProbeStatus> = probes
        .iter()
        .map(|probe| ProbeStatus {
            name: probe.name.clone(),
            expected_path: probe.path.clone(),
            running: false,
            pid: None,
            matched_via: None,
        })
        .collect();

    if pids.is_empty() {
        return statuses;
    }

    for pid in pids {
        if statuses.iter().all(|s| s.running) {
            break;
        }
        let pid_dir = proc_dir.join(pid.to_string());
        let cmdline_argv0 = read_cmdline_argv0(&pid_dir.join("cmdline"));
        let exe_target = read_exe_target(&pid_dir.join("exe"));

        for (probe, status) in probes.iter().zip(statuses.iter_mut()) {
            if status.running {
                continue;
            }
            let expected = probe.path.to_string_lossy();
            let expected_basename = probe
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();

            if let Some(ref argv0) = cmdline_argv0 {
                let argv0_base = Path::new(argv0)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if argv0 == expected.as_ref()
                    || argv0 == &probe.name
                    || (!expected_basename.is_empty() && argv0_base == expected_basename)
                {
                    status.running = true;
                    status.pid = Some(pid);
                    status.matched_via = Some("cmdline".to_string());
                    continue;
                }
            }

            if let Some(ref exe) = exe_target {
                let clean_exe = exe.strip_suffix(" (deleted)").unwrap_or(exe);
                if clean_exe == expected.as_ref() {
                    status.running = true;
                    status.pid = Some(pid);
                    status.matched_via = Some("exe".to_string());
                }
            }
        }
    }

    statuses
}

/// Mandatory Linux namespace isolation flags for spawned Android containers.
/// Includes `CLONE_NEWNET` so guest daemons (`netd`/`wificond`) cannot mutate the host network stack.
pub const CONTAINER_NAMESPACE_FLAGS: libc::c_int = libc::CLONE_NEWNS
    | libc::CLONE_NEWPID
    | libc::CLONE_NEWIPC
    | libc::CLONE_NEWUTS
    | libc::CLONE_NEWUSER
    | libc::CLONE_NEWNET;

/// Ordered guest paths probed for `linkerconfig` after `apexd` activates runtime APEXes.
pub const LINKERCONFIG_CANDIDATES: &[&str] = &[
    "/apex/com.android.runtime/bin/linkerconfig",
    "/system/bin/bootstrap/linkerconfig",
    "/system/bin/linkerconfig",
];

/// Verified Android 13 boot properties written into the container's runtime prop file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidBootProps {
    pub gralloc: String,
    pub egl: String,
    pub vulkan: String,
    pub opengles_version: u32,
    pub hwui_use_vulkan: bool,
    pub stagefright_ccodec: u32,
    pub sf_lcd_density: u32,
    pub use_memfd: bool,
    pub sf_default_composition_pixel_format: u32,
    pub berberis_mode: String,
    pub stub_sensors_hal: bool,
}

impl AndroidBootProps {
    /// Returns the verified Android 13 graphics/media profile for AMD Mesa Radeon hosts.
    pub fn default_amd_mesa_radeon() -> Self {
        Self {
            gralloc: "minigbm_gbm_mesa".to_string(),
            egl: "mesa".to_string(),
            vulkan: "radeon".to_string(),
            opengles_version: 196610,
            hwui_use_vulkan: false,
            stagefright_ccodec: 0,
            sf_lcd_density: 320,
            use_memfd: true,
            sf_default_composition_pixel_format: 5,
            berberis_mode: "heavy-optimize".to_string(),
            stub_sensors_hal: true,
        }
    }

    /// Renders properties as newline-delimited `key=value` entries.
    pub fn render(&self) -> String {
        format!(
            "ro.hardware.gralloc={}\n\
             ro.hardware.egl={}\n\
             ro.hardware.vulkan={}\n\
             ro.opengles.version={}\n\
             ro.hwui.use_vulkan={}\n\
             debug.stagefright.ccodec={}\n\
             ro.sf.lcd_density={}\n\
             sys.use_memfd={}\n\
             ro.surface_flinger.default_composition_pixel_format={}\n\
             berberis.mode={}\n\
             waydroid.stub_sensors_hal={}\n",
            self.gralloc,
            self.egl,
            self.vulkan,
            self.opengles_version,
            self.hwui_use_vulkan,
            self.stagefright_ccodec,
            self.sf_lcd_density,
            self.use_memfd,
            self.sf_default_composition_pixel_format,
            self.berberis_mode,
            if self.stub_sensors_hal { 1 } else { 0 }
        )
    }
}

/// Documents the verified post-`apexd` `pivot_root` and `linkerconfig` ordering for Android 13.
pub fn build_pivot_root_note() -> &'static str {
    "After pivot_root into the private-mounted Android 13 rootfs and apexd activation, \
     run the first available binary from LINKERCONFIG_CANDIDATES with \
     `linkerconfig --target /linkerconfig` before restarting surfaceflinger and zygote."
}

/// Builds argv arguments for invoking `linkerconfig` against `target` (e.g. `/linkerconfig`).
pub fn linkerconfig_target_args(target: &Path) -> Vec<String> {
    vec!["--target".to_string(), target.to_string_lossy().into_owned()]
}

/// Spawns `/system/bin/init` inside isolated Linux namespaces
/// (`CLONE_NEWNS | CLONE_NEWPID | CLONE_NEWIPC | CLONE_NEWUTS | CLONE_NEWNET`) with
/// `PR_SET_NO_NEW_PRIVS` and `chroot` into the merged rootfs, redirecting
/// stdout and stderr to `log_path`.
pub fn spawn_android_init(
    plan: &BootPlan,
    log_path: &Path,
) -> Result<ContainerProcess, ContainerError> {
    let rootfs_dir = infer_rootfs_dir(plan)?;
    validate_clean_path("rootfs_dir", &rootfs_dir)?;
    validate_clean_path("log_path", log_path)?;

    let init_host_path = rootfs_dir.join("system/bin/init");
    if !init_host_path.exists() {
        return Err(ContainerError::MissingImage {
            label: "init",
            path: init_host_path,
        });
    }

    if let Some(parent) = log_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let log_fd = log_file.as_raw_fd();

    let c_rootfs = path_to_cstring(&rootfs_dir, "rootfs_dir")?;
    let c_root = CString::new("/").expect("static slash");
    let c_init = CString::new("/system/bin/init").expect("static init path");
    let c_argv: [*const libc::c_char; 2] = [c_init.as_ptr(), ptr::null()];
    let c_envp: [*const libc::c_char; 1] = [ptr::null()];

    let mut pipe_fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(ContainerError::Io(std::io::Error::last_os_error()));
    }
    let (read_fd, write_fd) = (pipe_fds[0], pipe_fds[1]);

    let child_pid = unsafe { libc::fork() };
    if child_pid < 0 {
        let err = std::io::Error::last_os_error();
        unsafe {
            libc::close(read_fd);
            libc::close(write_fd);
        }
        return Err(ContainerError::SpawnFailed {
            path: init_host_path,
            message: format!("fork failed: {err}"),
        });
    }

    if child_pid == 0 {
        // Child: redirect stdio, drop new privs, unshare namespaces, fork PID 1 grandchild.
        unsafe {
            libc::close(read_fd);
            if libc::dup2(log_fd, libc::STDOUT_FILENO) < 0
                || libc::dup2(log_fd, libc::STDERR_FILENO) < 0
            {
                let msg = format!("dup2:{}", std::io::Error::last_os_error());
                write_pipe_and_exit(write_fd, msg.as_bytes(), 126);
            }
            if log_fd > libc::STDERR_FILENO {
                libc::close(log_fd);
            }
        }

        let uid = unsafe { libc::getuid() };
        let gid = unsafe { libc::getgid() };

        if unsafe { libc::unshare(CONTAINER_NAMESPACE_FLAGS) } != 0 {
            let msg = format!("unshare:{}", std::io::Error::last_os_error());
            unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 126) };
        }

        if let Err(err) = map_current_user_namespace(uid, gid) {
            let msg = format!("user_namespace_map:{err}");
            unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 126) };
        }

        if let Err(err) = apply_no_new_privs() {
            let msg = format!("no_new_privs:{err}");
            unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 126) };
        }

        // Isolate mount propagation before entering rootfs.
        let _ = unsafe {
            libc::mount(
                ptr::null(),
                c_root.as_ptr(),
                ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                ptr::null(),
            )
        };

        let init_pid = unsafe { libc::fork() };
        if init_pid < 0 {
            let msg = format!("fork_pid1:{}", std::io::Error::last_os_error());
            unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 126) };
        }

        if init_pid == 0 {
            // Grandchild: PID 1 in the new PID namespace.
            if unsafe { libc::chroot(c_rootfs.as_ptr()) } != 0 {
                let msg = format!("chroot:{}", std::io::Error::last_os_error());
                unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 126) };
            }
            if unsafe { libc::chdir(c_root.as_ptr()) } != 0 {
                let msg = format!("chdir:{}", std::io::Error::last_os_error());
                unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 126) };
            }
            unsafe {
                libc::execve(c_init.as_ptr(), c_argv.as_ptr(), c_envp.as_ptr());
                let msg = format!("execve:{}", std::io::Error::last_os_error());
                write_pipe_and_exit(write_fd, msg.as_bytes(), 127);
            }
        }

        // Intermediate child reports the grandchild PID and exits cleanly.
        let msg = format!("OK:{init_pid}");
        unsafe { write_pipe_and_exit(write_fd, msg.as_bytes(), 0) };
    }

    // Parent reads status from pipe and reaps the intermediate child.
    drop(log_file);
    unsafe { libc::close(write_fd) };

    let mut status_buf = String::new();
    {
        let mut reader = unsafe { fs::File::from_raw_fd(read_fd) };
        let _ = reader.read_to_string(&mut status_buf);
    }

    let mut wait_status = 0 as libc::c_int;
    unsafe {
        libc::waitpid(child_pid, &mut wait_status, 0);
    }

    if let Some(pid_str) = status_buf.strip_prefix("OK:") {
        let pid = pid_str.trim().parse::<u32>().map_err(|_| ContainerError::SpawnFailed {
            path: init_host_path.clone(),
            message: format!("invalid spawned pid '{pid_str}'"),
        })?;
        let started_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Ok(ContainerProcess {
            pid,
            rootfs_dir,
            log_path: log_path.to_path_buf(),
            started_at,
        })
    } else {
        let message = if status_buf.is_empty() {
            format!("child exited unexpectedly (wait_status={wait_status})")
        } else {
            status_buf
        };
        Err(ContainerError::SpawnFailed {
            path: init_host_path,
            message,
        })
    }
}

unsafe fn write_pipe_and_exit(fd: libc::c_int, msg: &[u8], code: libc::c_int) -> ! {
    let mut f = fs::File::from_raw_fd(fd);
    let _ = f.write_all(msg);
    drop(f);
    libc::_exit(code);
}

fn parse_mount_command(raw: &str) -> Result<ParsedMount, ContainerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ContainerError::InvalidPath {
            label: "mount_command",
            message: "mount command cannot be empty",
        });
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '\n' | '\r' | '\0'))
    {
        return Err(ContainerError::InvalidPath {
            label: "mount_command",
            message: "mount command contains forbidden shell metacharacter",
        });
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.first().copied() != Some("mount") {
        return Err(ContainerError::InvalidPath {
            label: "mount_command",
            message: "command must start with 'mount'",
        });
    }

    let mut fstype = String::new();
    let mut options: Vec<String> = Vec::new();
    let mut bind = false;
    let mut rbind = false;
    let mut loop_dev = false;
    let mut positionals: Vec<&str> = Vec::new();

    let mut i = 1;
    while i < tokens.len() {
        match tokens[i] {
            "-t" => {
                i += 1;
                let ft = tokens.get(i).ok_or(ContainerError::InvalidPath {
                    label: "mount_command",
                    message: "missing argument after -t",
                })?;
                fstype = (*ft).to_string();
            }
            "-o" => {
                i += 1;
                let opts = tokens.get(i).ok_or(ContainerError::InvalidPath {
                    label: "mount_command",
                    message: "missing argument after -o",
                })?;
                for opt in opts.split(',').filter(|o| !o.is_empty()) {
                    if opt == "loop" || opt.starts_with("loop=") {
                        loop_dev = true;
                    } else if opt == "bind" {
                        bind = true;
                    } else if opt == "rbind" {
                        rbind = true;
                    }
                    options.push(opt.to_string());
                }
            }
            "--bind" => {
                bind = true;
            }
            "--rbind" => {
                rbind = true;
            }
            other if other.starts_with('-') => {
                return Err(ContainerError::InvalidPath {
                    label: "mount_command",
                    message: "unsupported mount flag",
                });
            }
            pos => positionals.push(pos),
        }
        i += 1;
    }

    if positionals.len() != 2 {
        return Err(ContainerError::InvalidPath {
            label: "mount_command",
            message: "mount command must specify exactly source and target",
        });
    }

    let source = PathBuf::from(positionals[0]);
    let target = PathBuf::from(positionals[1]);

    validate_clean_path("mount_source", &source)?;
    validate_clean_path("mount_target", &target)?;

    if fstype == "sysfs" && options.iter().any(|o| o == "rw") {
        return Err(ContainerError::InvalidPath {
            label: "mount_command",
            message: "sysfs mount must be read-only (rw is forbidden)",
        });
    }

    if fstype == "overlay" {
        for opt in &options {
            if let Some(val) = opt.strip_prefix("lowerdir=") {
                for lower in val.split(':') {
                    validate_clean_path("overlay_lowerdir", Path::new(lower))?;
                }
            } else if let Some(val) = opt.strip_prefix("upperdir=") {
                validate_clean_path("overlay_upperdir", Path::new(val))?;
            } else if let Some(val) = opt.strip_prefix("workdir=") {
                validate_clean_path("overlay_workdir", Path::new(val))?;
            }
        }
    }

    Ok(ParsedMount {
        raw: trimmed.to_string(),
        fstype,
        source,
        target,
        options,
        bind,
        rbind,
        loop_dev,
    })
}

fn apply_mount_step(step: &ParsedMount) -> Result<(), ContainerError> {
    if step.fstype == "overlay" {
        for opt in &step.options {
            if let Some(val) = opt.strip_prefix("upperdir=").or_else(|| opt.strip_prefix("workdir=")) {
                fs::create_dir_all(val).map_err(|e| ContainerError::MountFailed {
                    command: step.raw.clone(),
                    message: format!("failed to create overlay dir '{val}': {e}"),
                })?;
            }
        }
    }

    let is_file_bind = (step.bind || step.rbind) && step.source.exists() && !step.source.is_dir();
    if is_file_bind {
        if let Some(parent) = step.target.parent() {
            fs::create_dir_all(parent).map_err(|e| ContainerError::MountFailed {
                command: step.raw.clone(),
                message: format!("failed to create mount target parent: {e}"),
            })?;
        }
        if !step.target.exists() {
            OpenOptions::new()
                .create(true)
                .write(true)
                .open(&step.target)
                .map_err(|e| ContainerError::MountFailed {
                    command: step.raw.clone(),
                    message: format!("failed to create bind target file: {e}"),
                })?;
        }
    } else {
        fs::create_dir_all(&step.target).map_err(|e| ContainerError::MountFailed {
            command: step.raw.clone(),
            message: format!("failed to create mount target dir: {e}"),
        })?;
    }

    if step.loop_dev {
        let mut cmd = Command::new("mount");
        if !step.fstype.is_empty() {
            cmd.arg("-t").arg(&step.fstype);
        }
        if !step.options.is_empty() {
            cmd.arg("-o").arg(step.options.join(","));
        }
        cmd.arg(&step.source).arg(&step.target);
        let out = cmd.output().map_err(|e| ContainerError::MountFailed {
            command: step.raw.clone(),
            message: e.to_string(),
        })?;
        if !out.status.success() {
            return Err(ContainerError::MountFailed {
                command: step.raw.clone(),
                message: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            });
        }
        return Ok(());
    }

    let (flags, data_opts) = compute_mount_flags(step);

    let c_source = path_to_cstring(&step.source, "mount_source")?;
    let c_target = path_to_cstring(&step.target, "mount_target")?;
    let c_fstype = if step.fstype.is_empty() || step.bind || step.rbind {
        None
    } else {
        Some(CString::new(step.fstype.as_str()).map_err(|_| ContainerError::InvalidPath {
            label: "mount_fstype",
            message: "filesystem type contains interior NUL byte",
        })?)
    };
    let c_data = if data_opts.is_empty() || step.bind || step.rbind {
        None
    } else {
        Some(CString::new(data_opts.join(",")).map_err(|_| ContainerError::InvalidPath {
            label: "mount_options",
            message: "mount options contain interior NUL byte",
        })?)
    };

    let rc = unsafe {
        libc::mount(
            c_source.as_ptr(),
            c_target.as_ptr(),
            c_fstype.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            flags,
            c_data
                .as_ref()
                .map_or(ptr::null(), |s| s.as_ptr() as *const libc::c_void),
        )
    };
    if rc != 0 {
        return Err(ContainerError::MountFailed {
            command: step.raw.clone(),
            message: std::io::Error::last_os_error().to_string(),
        });
    }

    Ok(())
}

fn compute_mount_flags(step: &ParsedMount) -> (libc::c_ulong, Vec<&str>) {
    let mut flags: libc::c_ulong = 0;
    let mut data_opts: Vec<&str> = Vec::new();
    if step.bind {
        flags |= libc::MS_BIND;
    }
    if step.rbind {
        flags |= libc::MS_BIND | libc::MS_REC;
    }

    for opt in &step.options {
        match opt.as_str() {
            "ro" => flags |= libc::MS_RDONLY,
            "rw" => {}
            "nosuid" => flags |= libc::MS_NOSUID,
            "nodev" => flags |= libc::MS_NODEV,
            "noexec" => flags |= libc::MS_NOEXEC,
            "relatime" => flags |= libc::MS_RELATIME,
            "bind" | "rbind" => {}
            other => data_opts.push(other),
        }
    }

    // Hardening: sysfs must never be mounted writable (prevents guest ueventd writes to host /sys).
    if step.fstype == "sysfs" {
        flags |= libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV;
    }

    (flags, data_opts)
}

fn rollback_mounts(mounted: &[PathBuf]) {
    for target in mounted.iter().rev() {
        if let Ok(c_target) = path_to_cstring(target, "rollback_target") {
            unsafe {
                libc::umount2(c_target.as_ptr(), libc::MNT_DETACH);
            }
        }
    }
}

fn infer_rootfs_dir(plan: &BootPlan) -> Result<PathBuf, ContainerError> {
    for raw in &plan.mount_commands {
        if let Ok(parsed) = parse_mount_command(raw) {
            let file_name = parsed
                .target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if matches!(file_name, "system" | "vendor" | "data" | "dev" | "tmp" | "proc" | "sys") {
                if let Some(parent) = parsed.target.parent() {
                    if !parent.as_os_str().is_empty() {
                        return Ok(parent.to_path_buf());
                    }
                }
            }
        }
    }
    Err(ContainerError::InvalidPath {
        label: "rootfs_dir",
        message: "unable to infer merged rootfs directory from mount plan",
    })
}

fn validate_clean_path(label: &'static str, path: &Path) -> Result<(), ContainerError> {
    if path.as_os_str().is_empty() {
        return Err(ContainerError::InvalidPath {
            label,
            message: "path cannot be empty",
        });
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(ContainerError::PathTraversal {
                label,
                path: path.to_path_buf(),
            });
        }
    }
    Ok(())
}

fn path_to_cstring(path: &Path, label: &'static str) -> Result<CString, ContainerError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| ContainerError::InvalidPath {
        label,
        message: "path contains interior NUL byte",
    })
}

fn resolve_proc_dir(rootfs_pid_or_proc: &Path) -> PathBuf {
    let nested_proc = rootfs_pid_or_proc.join("proc");
    if nested_proc.is_dir() && collect_numeric_pids(rootfs_pid_or_proc).is_empty() {
        nested_proc
    } else {
        rootfs_pid_or_proc.to_path_buf()
    }
}

fn collect_numeric_pids(proc_dir: &Path) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(proc_dir) else {
        return Vec::new();
    };
    let mut pids: Vec<u32> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let s = name.to_str()?;
            if entry.path().is_dir() {
                s.parse::<u32>().ok()
            } else {
                None
            }
        })
        .collect();
    pids.sort_unstable();
    pids
}

fn read_cmdline_argv0(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let first = bytes.split(|&b| b == 0).next()?;
    if first.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(first).trim().to_string())
}

fn read_exe_target(path: &Path) -> Option<String> {
    let target = fs::read_link(path).ok()?;
    Some(target.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{core_process_probes, ContainerLayout, ContainerSpec, ReadinessProbe};
    use crate::exit_codes::ExitCode;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    fn make_boot_plan(base: &Path) -> BootPlan {
        let workspace = base.join("anr-workspace");
        let system = base.join("images/system");
        let vendor = base.join("images/vendor");
        fs::create_dir_all(&system).expect("create system lowerdir");
        fs::create_dir_all(&vendor).expect("create vendor lowerdir");

        let layout = ContainerLayout::new(
            workspace.clone(),
            system,
            vendor,
            workspace.join("profiles/default/upper"),
            workspace.join("profiles/default/work"),
            workspace.join("profiles/default/data"),
            workspace.join("profiles/default/run"),
        );
        ContainerSpec::new("default", layout)
            .build_boot_plan()
            .expect("build boot plan")
    }

    #[test]
    fn dry_run_returns_mount_steps_without_creating_directories() {
        let tmp = TempDir::new().expect("tempdir");
        let plan = make_boot_plan(tmp.path());
        let rootfs = tmp.path().join("anr-workspace/rootfs");

        let steps = execute_mount_plan(&plan, ExecutionMode::DryRun).expect("dry run succeeds");
        assert_eq!(steps, plan.mount_commands);
        assert!(!rootfs.exists(), "DryRun must not create rootfs directory");
    }

    #[test]
    fn dry_run_rejects_shell_metacharacters_and_traversal() {
        let bad_shell = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: vec![
                "mount -t tmpfs tmpfs /tmp/anr/dev; id".to_string(),
            ],
            readiness_probe: ReadinessProbe::core(),
        };
        let err = execute_mount_plan(&bad_shell, ExecutionMode::DryRun).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::ValidationError);

        let bad_traversal = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: vec![
                "mount -t tmpfs tmpfs /tmp/anr/../../escape".to_string(),
            ],
            readiness_probe: ReadinessProbe::core(),
        };
        let err = execute_mount_plan(&bad_traversal, ExecutionMode::DryRun).unwrap_err();
        assert!(matches!(err, ContainerError::PathTraversal { .. }));
        assert_eq!(err.exit_code(), ExitCode::ValidationError);

        let bad_overlay_traversal = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: vec![
                "mount -t overlay overlay -o lowerdir=/a/../b,upperdir=/u,workdir=/w /m".to_string(),
            ],
            readiness_probe: ReadinessProbe::core(),
        };
        let err = execute_mount_plan(&bad_overlay_traversal, ExecutionMode::DryRun).unwrap_err();
        assert!(matches!(err, ContainerError::PathTraversal { .. }));
    }

    #[test]
    fn dry_run_rejects_non_mount_and_unsupported_flags() {
        let non_mount = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: vec!["sh -c whoami".to_string()],
            readiness_probe: ReadinessProbe::core(),
        };
        assert_eq!(
            execute_mount_plan(&non_mount, ExecutionMode::DryRun)
                .unwrap_err()
                .exit_code(),
            ExitCode::ValidationError
        );

        let bad_flag = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: vec!["mount --unknown /src /dst".to_string()],
            readiness_probe: ReadinessProbe::core(),
        };
        assert_eq!(
            execute_mount_plan(&bad_flag, ExecutionMode::DryRun)
                .unwrap_err()
                .exit_code(),
            ExitCode::ValidationError
        );
    }

    #[test]
    fn probe_guest_processes_detects_live_services_in_mock_procfs() {
        let tmp = TempDir::new().expect("tempdir");
        let proc_dir = tmp.path().join("proc");
        fs::create_dir_all(proc_dir.join("12")).expect("pid 12");
        fs::write(
            proc_dir.join("12/cmdline"),
            b"/system/bin/servicemanager\0",
        )
        .expect("cmdline 12");

        fs::create_dir_all(proc_dir.join("45")).expect("pid 45");
        fs::write(proc_dir.join("45/cmdline"), b"zygote64\0").expect("cmdline 45");
        symlink(
            "/system/bin/app_process64",
            proc_dir.join("45/exe"),
        )
        .expect("exe 45");

        fs::create_dir_all(proc_dir.join("101")).expect("pid 101");
        fs::write(proc_dir.join("101/cmdline"), b"system_server\0").expect("cmdline 101");

        fs::create_dir_all(proc_dir.join("202")).expect("pid 202");
        fs::write(
            proc_dir.join("202/cmdline"),
            b"/system/bin/surfaceflinger\0",
        )
        .expect("cmdline 202");

        // Non-matching process and non-numeric entry should be ignored.
        fs::create_dir_all(proc_dir.join("999")).expect("pid 999");
        fs::write(proc_dir.join("999/cmdline"), b"/system/bin/logd\0").expect("cmdline 999");
        fs::create_dir_all(proc_dir.join("self")).expect("self dir");

        let probes = core_process_probes();
        let statuses = probe_guest_processes(&proc_dir, &probes);
        assert_eq!(statuses.len(), 4);

        assert!(statuses[0].running);
        assert_eq!(statuses[0].name, "servicemanager");
        assert_eq!(statuses[0].pid, Some(12));
        assert_eq!(statuses[0].matched_via.as_deref(), Some("cmdline"));

        assert!(statuses[1].running);
        assert_eq!(statuses[1].name, "zygote64");
        assert_eq!(statuses[1].pid, Some(45));

        assert!(statuses[2].running);
        assert_eq!(statuses[2].name, "system_server");
        assert_eq!(statuses[2].pid, Some(101));

        assert!(statuses[3].running);
        assert_eq!(statuses[3].name, "surfaceflinger");
        assert_eq!(statuses[3].pid, Some(202));

        // Passing the container rootfs (parent of `proc/`) should also work.
        let via_rootfs = probe_guest_processes(tmp.path(), &probes);
        assert_eq!(via_rootfs, statuses);
    }

    #[test]
    fn probe_guest_processes_matches_exe_symlink_and_never_fakes_missing() {
        let tmp = TempDir::new().expect("tempdir");
        let proc_dir = tmp.path().join("proc");
        fs::create_dir_all(proc_dir.join("77")).expect("pid 77");
        fs::write(proc_dir.join("77/cmdline"), b"custom_proc_title\0").expect("cmdline 77");
        symlink(
            "/system/bin/app_process64 (deleted)",
            proc_dir.join("77/exe"),
        )
        .expect("exe 77");

        let probes = core_process_probes();
        let statuses = probe_guest_processes(&proc_dir, &probes);

        assert!(!statuses[0].running, "servicemanager is not running");
        assert_eq!(statuses[0].pid, None);

        assert!(statuses[1].running, "zygote64 matched via exe symlink");
        assert_eq!(statuses[1].pid, Some(77));
        assert_eq!(statuses[1].matched_via.as_deref(), Some("exe"));

        assert!(!statuses[2].running, "system_server is not running");
        assert!(!statuses[3].running, "surfaceflinger is not running");

        let missing = probe_guest_processes(&tmp.path().join("nonexistent"), &probes);
        assert!(missing.iter().all(|s| !s.running && s.pid.is_none()));
    }

    #[test]
    fn sysfs_mount_is_always_hardened_read_only() {
        let parsed = parse_mount_command("mount -t sysfs sysfs /tmp/anr/sys")
            .expect("parse bare sysfs mount");
        let (flags, _) = compute_mount_flags(&parsed);
        let required = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV;
        assert_eq!(flags & required, required);

        let rw_sysfs = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: vec!["mount -t sysfs sysfs -o rw /tmp/anr/sys".to_string()],
            readiness_probe: ReadinessProbe::core(),
        };
        let err = execute_mount_plan(&rw_sysfs, ExecutionMode::DryRun).unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::ValidationError);
    }

    #[test]
    fn container_namespace_flags_include_mandatory_net_isolation() {
        assert_ne!(CONTAINER_NAMESPACE_FLAGS & libc::CLONE_NEWUSER, 0);
        assert_ne!(CONTAINER_NAMESPACE_FLAGS & libc::CLONE_NEWNS, 0);
        assert_ne!(CONTAINER_NAMESPACE_FLAGS & libc::CLONE_NEWPID, 0);
        assert_ne!(CONTAINER_NAMESPACE_FLAGS & libc::CLONE_NEWIPC, 0);
        assert_ne!(CONTAINER_NAMESPACE_FLAGS & libc::CLONE_NEWUTS, 0);
        assert_ne!(CONTAINER_NAMESPACE_FLAGS & libc::CLONE_NEWNET, 0);
    }

    #[test]
    fn spawn_android_init_rejects_missing_init_and_bad_log_path() {
        let tmp = TempDir::new().expect("tempdir");
        let plan = make_boot_plan(tmp.path());
        let log_path = tmp.path().join("logs/init.log");

        let err = spawn_android_init(&plan, &log_path).unwrap_err();
        assert!(matches!(err, ContainerError::MissingImage { label: "init", .. }));
        assert_eq!(err.exit_code(), ExitCode::BootFailure);

        let bad_log = tmp.path().join("logs/../escape.log");
        let err = spawn_android_init(&plan, &bad_log).unwrap_err();
        assert!(matches!(err, ContainerError::PathTraversal { label: "log_path", .. }));
        assert_eq!(err.exit_code(), ExitCode::ValidationError);

        let empty_plan = BootPlan {
            profile_id: "default".to_string(),
            mount_commands: Vec::new(),
            readiness_probe: ReadinessProbe::core(),
        };
        let err = spawn_android_init(&empty_plan, &log_path).unwrap_err();
        assert!(matches!(err, ContainerError::InvalidPath { label: "rootfs_dir", .. }));
    }

    #[test]
    fn android_boot_props_default_amd_mesa_radeon_renders_verified_lines() {
        let rendered = AndroidBootProps::default_amd_mesa_radeon().render();
        let expected = "\
ro.hardware.gralloc=minigbm_gbm_mesa
ro.hardware.egl=mesa
ro.hardware.vulkan=radeon
ro.opengles.version=196610
ro.hwui.use_vulkan=false
debug.stagefright.ccodec=0
ro.sf.lcd_density=320
sys.use_memfd=true
ro.surface_flinger.default_composition_pixel_format=5
berberis.mode=heavy-optimize
waydroid.stub_sensors_hal=1
";
        assert_eq!(rendered, expected);
    }

    #[test]
    fn linkerconfig_target_args_and_candidates_match_android_13_recipe() {
        assert_eq!(
            LINKERCONFIG_CANDIDATES,
            &[
                "/apex/com.android.runtime/bin/linkerconfig",
                "/system/bin/bootstrap/linkerconfig",
                "/system/bin/linkerconfig",
            ]
        );
        assert_eq!(
            linkerconfig_target_args(Path::new("/linkerconfig")),
            vec!["--target".to_string(), "/linkerconfig".to_string()]
        );
        let note = build_pivot_root_note();
        assert!(note.contains("apexd"));
        assert!(note.contains("linkerconfig --target /linkerconfig"));
        assert!(note.contains("surfaceflinger"));
        assert!(note.contains("zygote"));
    }
}
