use crate::exit_codes::ExitCode;
use crate::sandbox::HostCapabilities;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

pub const DEFAULT_BINDER_NODE: &str = "/dev/binderfs/binder";
pub const DEFAULT_HWBINDER_NODE: &str = "/dev/binderfs/hwbinder";
pub const DEFAULT_VNDBINDER_NODE: &str = "/dev/binderfs/vndbinder";
pub const DEFAULT_RENDER_NODE: &str = "/dev/dri/renderD128";

/// Clean-room filesystem layout for an ANR-owned local Android container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerLayout {
    /// Root of ANR's managed workspace; all container mount targets must stay inside it.
    pub workspace_root: PathBuf,
    /// Host rootfs lowerdir for the Android `system` image/directory.
    pub system_lowerdir: PathBuf,
    /// Host rootfs lowerdir for the Android `vendor` image/directory.
    pub vendor_lowerdir: PathBuf,
    /// Per-profile overlay upperdir root (hosts `system` and `vendor` upperdirs).
    pub profile_upperdir: PathBuf,
    /// Per-profile overlay workdir root (hosts `system` and `vendor` workdirs).
    pub profile_workdir: PathBuf,
    /// Per-profile writable Android `/data` directory.
    pub profile_data_dir: PathBuf,
    /// Per-profile runtime directory (IPC socket, ephemeral state).
    pub runtime_dir: PathBuf,
    /// Host binderfs node paths.
    pub binder_node: PathBuf,
    pub hwbinder_node: PathBuf,
    pub vndbinder_node: PathBuf,
    /// Host DRM render node path for GPU presentation.
    pub render_node: PathBuf,
}

impl ContainerLayout {
    /// Constructs a layout using standard binderfs and DRM render node paths.
    pub fn new(
        workspace_root: PathBuf,
        system_lowerdir: PathBuf,
        vendor_lowerdir: PathBuf,
        profile_upperdir: PathBuf,
        profile_workdir: PathBuf,
        profile_data_dir: PathBuf,
        runtime_dir: PathBuf,
    ) -> Self {
        Self {
            workspace_root,
            system_lowerdir,
            vendor_lowerdir,
            profile_upperdir,
            profile_workdir,
            profile_data_dir,
            runtime_dir,
            binder_node: PathBuf::from(DEFAULT_BINDER_NODE),
            hwbinder_node: PathBuf::from(DEFAULT_HWBINDER_NODE),
            vndbinder_node: PathBuf::from(DEFAULT_VNDBINDER_NODE),
            render_node: PathBuf::from(DEFAULT_RENDER_NODE),
        }
    }

    /// Rootfs target directory inside the managed workspace.
    pub fn rootfs_dir(&self) -> PathBuf {
        self.workspace_root.join("rootfs")
    }
}

/// Errors produced during container specification validation or mount planning.
#[derive(Debug, Error)]
pub enum ContainerError {
    #[error("container prerequisite check failed: {blockers:?}")]
    MissingPrerequisites { blockers: Vec<&'static str> },
    #[error("required image/directory missing ({label}): {path}")]
    MissingImage { label: &'static str, path: PathBuf },
    #[error("path traversal rejected for {label}: {path}")]
    PathTraversal { label: &'static str, path: PathBuf },
    #[error("target mount path escapes managed workspace ({workspace}): {path}")]
    OutsideWorkspace { workspace: PathBuf, path: PathBuf },
    #[error("invalid container path for {label}: {message}")]
    InvalidPath {
        label: &'static str,
        message: &'static str,
    },
    #[error("mount step failed ({command}): {message}")]
    MountFailed { command: String, message: String },
    #[error("failed to spawn container init ({path}): {message}")]
    SpawnFailed { path: PathBuf, message: String },
    #[error("container I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl ContainerError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            ContainerError::MissingPrerequisites { .. }
            | ContainerError::MissingImage { .. }
            | ContainerError::MountFailed { .. }
            | ContainerError::SpawnFailed { .. }
            | ContainerError::Io(_) => ExitCode::BootFailure,
            ContainerError::PathTraversal { .. }
            | ContainerError::OutsideWorkspace { .. }
            | ContainerError::InvalidPath { .. } => ExitCode::ValidationError,
        }
    }
}

/// Type of mount entry in a container mount plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MountKind {
    Overlay,
    Bind,
    Tmpfs,
    Proc,
    Sysfs,
}

/// Structured, testable mount entry for container bring-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountEntry {
    pub kind: MountKind,
    pub source: Option<PathBuf>,
    pub target: PathBuf,
    pub options: Vec<String>,
}

/// Readiness probe entry for a core Android userspace process (F-60).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestProcessProbe {
    pub name: String,
    pub path: PathBuf,
}

impl GuestProcessProbe {
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
        }
    }
}

/// Returns the core F-60 Android guest process probes required for readiness.
pub fn core_process_probes() -> Vec<GuestProcessProbe> {
    vec![
        GuestProcessProbe::new("servicemanager", "/system/bin/servicemanager"),
        GuestProcessProbe::new("zygote64", "/system/bin/app_process64"),
        GuestProcessProbe::new("system_server", "/system/bin/system_server"),
        GuestProcessProbe::new("surfaceflinger", "/system/bin/surfaceflinger"),
    ]
}

/// Clean-room readiness probe definition for an ANR-owned Android container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessProbe {
    pub processes: Vec<GuestProcessProbe>,
}

impl ReadinessProbe {
    pub fn core() -> Self {
        Self {
            processes: core_process_probes(),
        }
    }
}

/// Auditable, dry-run boot plan pairing exact mount commands with readiness probes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootPlan {
    pub profile_id: String,
    pub mount_commands: Vec<String>,
    pub readiness_probe: ReadinessProbe,
}

/// Validated specification for an ANR-owned local Android container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub profile_id: String,
    pub layout: ContainerLayout,
}

impl ContainerSpec {
    pub fn new(profile_id: impl Into<String>, layout: ContainerLayout) -> Self {
        Self {
            profile_id: profile_id.into(),
            layout,
        }
    }

    /// Validates host capabilities, image existence, and workspace containment.
    /// Never fakes readiness: returns an explicit error on any missing prerequisite.
    pub fn validate(&self, caps: &HostCapabilities) -> Result<(), ContainerError> {
        if !caps.can_boot_container() {
            return Err(ContainerError::MissingPrerequisites {
                blockers: caps.container_blockers(),
            });
        }

        validate_no_traversal("workspace_root", &self.layout.workspace_root)?;
        validate_no_traversal("system_lowerdir", &self.layout.system_lowerdir)?;
        validate_no_traversal("vendor_lowerdir", &self.layout.vendor_lowerdir)?;
        validate_no_traversal("profile_upperdir", &self.layout.profile_upperdir)?;
        validate_no_traversal("profile_workdir", &self.layout.profile_workdir)?;
        validate_no_traversal("profile_data_dir", &self.layout.profile_data_dir)?;
        validate_no_traversal("runtime_dir", &self.layout.runtime_dir)?;
        validate_no_traversal("binder_node", &self.layout.binder_node)?;
        validate_no_traversal("hwbinder_node", &self.layout.hwbinder_node)?;
        validate_no_traversal("vndbinder_node", &self.layout.vndbinder_node)?;
        validate_no_traversal("render_node", &self.layout.render_node)?;

        if !self.layout.system_lowerdir.exists() {
            return Err(ContainerError::MissingImage {
                label: "system",
                path: self.layout.system_lowerdir.clone(),
            });
        }
        if !self.layout.vendor_lowerdir.exists() {
            return Err(ContainerError::MissingImage {
                label: "vendor",
                path: self.layout.vendor_lowerdir.clone(),
            });
        }

        let workspace = &self.layout.workspace_root;
        validate_inside_workspace(workspace, &self.layout.profile_upperdir)?;
        validate_inside_workspace(workspace, &self.layout.profile_workdir)?;
        validate_inside_workspace(workspace, &self.layout.profile_data_dir)?;
        validate_inside_workspace(workspace, &self.layout.runtime_dir)?;

        let plan = self.build_mount_plan()?;
        for entry in &plan {
            validate_no_traversal("mount_target", &entry.target)?;
            validate_inside_workspace(workspace, &entry.target)?;
        }

        Ok(())
    }

    /// Builds a structured, testable list of mounts for the container.
    pub fn build_mount_plan(&self) -> Result<Vec<MountEntry>, ContainerError> {
        validate_no_traversal("workspace_root", &self.layout.workspace_root)?;
        let rootfs = self.layout.rootfs_dir();

        let sys_upper = self.layout.profile_upperdir.join("system");
        let sys_work = self.layout.profile_workdir.join("system");
        let vendor_upper = self.layout.profile_upperdir.join("vendor");
        let vendor_work = self.layout.profile_workdir.join("vendor");

        let plan = vec![
            // OverlayFS mounts for system and vendor.
            MountEntry {
                kind: MountKind::Overlay,
                source: Some(PathBuf::from("overlay")),
                target: rootfs.join("system"),
                options: vec![
                    format!("lowerdir={}", self.layout.system_lowerdir.display()),
                    format!("upperdir={}", sys_upper.display()),
                    format!("workdir={}", sys_work.display()),
                ],
            },
            MountEntry {
                kind: MountKind::Overlay,
                source: Some(PathBuf::from("overlay")),
                target: rootfs.join("vendor"),
                options: vec![
                    format!("lowerdir={}", self.layout.vendor_lowerdir.display()),
                    format!("upperdir={}", vendor_upper.display()),
                    format!("workdir={}", vendor_work.display()),
                ],
            },
            // Writable per-profile /data bind mount.
            MountEntry {
                kind: MountKind::Bind,
                source: Some(self.layout.profile_data_dir.clone()),
                target: rootfs.join("data"),
                options: vec!["rbind".to_string(), "rw".to_string()],
            },
            // Ephemeral tmpfs mounts for /dev and /tmp.
            MountEntry {
                kind: MountKind::Tmpfs,
                source: Some(PathBuf::from("tmpfs")),
                target: rootfs.join("dev"),
                options: vec!["mode=0755".to_string(), "nosuid".to_string()],
            },
            MountEntry {
                kind: MountKind::Tmpfs,
                source: Some(PathBuf::from("tmpfs")),
                target: rootfs.join("tmp"),
                options: vec!["mode=1777".to_string(), "nosuid".to_string()],
            },
            // Kernel virtual filesystems.
            MountEntry {
                kind: MountKind::Proc,
                source: Some(PathBuf::from("proc")),
                target: rootfs.join("proc"),
                options: vec!["nosuid".to_string(), "nodev".to_string(), "noexec".to_string()],
            },
            MountEntry {
                kind: MountKind::Sysfs,
                source: Some(PathBuf::from("sysfs")),
                target: rootfs.join("sys"),
                options: vec![
                    "ro".to_string(),
                    "nosuid".to_string(),
                    "noexec".to_string(),
                    "nodev".to_string(),
                ],
            },
            // Bind mounts for binderfs nodes and GPU render node.
            MountEntry {
                kind: MountKind::Bind,
                source: Some(self.layout.binder_node.clone()),
                target: rootfs.join("dev/binder"),
                options: vec!["bind".to_string()],
            },
            MountEntry {
                kind: MountKind::Bind,
                source: Some(self.layout.hwbinder_node.clone()),
                target: rootfs.join("dev/hwbinder"),
                options: vec!["bind".to_string()],
            },
            MountEntry {
                kind: MountKind::Bind,
                source: Some(self.layout.vndbinder_node.clone()),
                target: rootfs.join("dev/vndbinder"),
                options: vec!["bind".to_string()],
            },
            MountEntry {
                kind: MountKind::Bind,
                source: Some(self.layout.render_node.clone()),
                target: rootfs.join("dev/dri/renderD128"),
                options: vec!["bind".to_string()],
            },
        ];

        for entry in &plan {
            validate_no_traversal("mount_target", &entry.target)?;
            validate_inside_workspace(&self.layout.workspace_root, &entry.target)?;
        }

        Ok(plan)
    }

    /// Renders the structured mount plan into exact `mount` command strings
    /// for auditability and dry-run verification.
    pub fn render_mount_commands(&self) -> Result<Vec<String>, ContainerError> {
        let plan = self.build_mount_plan()?;
        let mut commands = Vec::with_capacity(plan.len());

        for entry in plan {
            let source = entry
                .source
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none".to_string());
            let target = entry.target.display().to_string();
            let opts = entry.options.join(",");

            let cmd = match entry.kind {
                MountKind::Overlay => {
                    format!("mount -t overlay {source} -o {opts} {target}")
                }
                MountKind::Bind => {
                    if entry.options.iter().any(|o| o == "rbind") {
                        let extra: Vec<&str> = entry
                            .options
                            .iter()
                            .filter(|o| o.as_str() != "rbind")
                            .map(String::as_str)
                            .collect();
                        if extra.is_empty() {
                            format!("mount --rbind {source} {target}")
                        } else {
                            format!("mount --rbind -o {} {source} {target}", extra.join(","))
                        }
                    } else {
                        format!("mount --bind {source} {target}")
                    }
                }
                MountKind::Tmpfs => {
                    format!("mount -t tmpfs {source} -o {opts} {target}")
                }
                MountKind::Proc => {
                    format!("mount -t proc {source} -o {opts} {target}")
                }
                MountKind::Sysfs => {
                    // Always enforce read-only hardening so guest ueventd cannot write host /sys.
                    let mut hardened = vec!["ro", "nosuid", "noexec", "nodev"];
                    for opt in &entry.options {
                        let s = opt.as_str();
                        if s != "rw" && !hardened.contains(&s) {
                            hardened.push(s);
                        }
                    }
                    format!("mount -t sysfs {source} -o {} {target}", hardened.join(","))
                }
            };
            commands.push(cmd);
        }

        Ok(commands)
    }

    /// Builds a dry-run `BootPlan` with rendered mount commands and core F-60 probes.
    pub fn build_boot_plan(&self) -> Result<BootPlan, ContainerError> {
        Ok(BootPlan {
            profile_id: self.profile_id.clone(),
            mount_commands: self.render_mount_commands()?,
            readiness_probe: ReadinessProbe::core(),
        })
    }
}

fn validate_no_traversal(label: &'static str, path: &Path) -> Result<(), ContainerError> {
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

fn validate_inside_workspace(workspace: &Path, target: &Path) -> Result<(), ContainerError> {
    if !target.starts_with(workspace) {
        return Err(ContainerError::OutsideWorkspace {
            workspace: workspace.to_path_buf(),
            path: target.to_path_buf(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn ready_caps() -> HostCapabilities {
        HostCapabilities {
            binderfs_listed: true,
            binderfs_control_present: true,
            overlayfs_listed: true,
            binder_device: true,
            ashmem_device: true,
            memfd_available: true,
            render_node: true,
            kvm_device: true,
            userns_available: true,
        }
    }

    fn make_valid_spec(base: &Path) -> ContainerSpec {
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
    }

    #[test]
    fn valid_layout_passes_validation_and_builds_mount_plan() {
        let tmp = TempDir::new().expect("tempdir");
        let spec = make_valid_spec(tmp.path());
        spec.validate(&ready_caps()).expect("valid spec should pass");

        let plan = spec.build_mount_plan().expect("mount plan");
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Overlay
                && m.target.ends_with("rootfs/system")
                && m.options.iter().any(|o| o.starts_with("lowerdir="))
                && m.options.iter().any(|o| o.starts_with("upperdir="))
                && m.options.iter().any(|o| o.starts_with("workdir="))
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Overlay && m.target.ends_with("rootfs/vendor")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Bind && m.target.ends_with("rootfs/dev/binder")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Bind && m.target.ends_with("rootfs/dev/hwbinder")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Bind && m.target.ends_with("rootfs/dev/vndbinder")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Bind && m.target.ends_with("rootfs/dev/dri/renderD128")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Tmpfs && m.target.ends_with("rootfs/dev")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Tmpfs && m.target.ends_with("rootfs/tmp")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Proc && m.target.ends_with("rootfs/proc")
        }));
        assert!(plan.iter().any(|m| {
            m.kind == MountKind::Sysfs
                && m.target.ends_with("rootfs/sys")
                && m.options
                    == vec![
                        "ro".to_string(),
                        "nosuid".to_string(),
                        "noexec".to_string(),
                        "nodev".to_string(),
                    ]
        }));
    }

    #[test]
    fn missing_images_are_rejected() {
        let tmp = TempDir::new().expect("tempdir");
        let mut spec = make_valid_spec(tmp.path());
        spec.layout.system_lowerdir = tmp.path().join("images/does-not-exist-system");

        let err = spec.validate(&ready_caps()).unwrap_err();
        assert!(matches!(
            err,
            ContainerError::MissingImage {
                label: "system",
                ..
            }
        ));
        assert_eq!(err.exit_code(), ExitCode::BootFailure);
    }

    #[test]
    fn path_traversal_is_rejected() {
        let tmp = TempDir::new().expect("tempdir");
        let mut spec = make_valid_spec(tmp.path());
        spec.layout.profile_data_dir = spec
            .layout
            .workspace_root
            .join("profiles/default/../../escape");

        let err = spec.validate(&ready_caps()).unwrap_err();
        assert!(matches!(
            err,
            ContainerError::PathTraversal {
                label: "profile_data_dir",
                ..
            }
        ));
        assert_eq!(err.exit_code(), ExitCode::ValidationError);
    }

    #[test]
    fn missing_binder_prerequisite_is_rejected() {
        let tmp = TempDir::new().expect("tempdir");
        let spec = make_valid_spec(tmp.path());
        let mut caps = ready_caps();
        caps.binder_device = false;

        let err = spec.validate(&caps).unwrap_err();
        match &err {
            ContainerError::MissingPrerequisites { blockers } => {
                assert!(blockers.iter().any(|b| b.contains("binder")));
            }
            other => panic!("expected MissingPrerequisites, got {other:?}"),
        }
        assert_eq!(err.exit_code(), ExitCode::BootFailure);
    }

    #[test]
    fn core_process_probes_cover_f60_services() {
        let probes = core_process_probes();
        let names: Vec<&str> = probes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["servicemanager", "zygote64", "system_server", "surfaceflinger"]
        );
        assert!(probes.iter().all(|p| p.path.starts_with("/system/bin/")));

        let readiness = ReadinessProbe::core();
        assert_eq!(readiness.processes, probes);
    }

    #[test]
    fn render_mount_commands_produces_auditable_commands() {
        let tmp = TempDir::new().expect("tempdir");
        let spec = make_valid_spec(tmp.path());
        let cmds = spec.render_mount_commands().expect("render mount commands");

        assert!(cmds.iter().any(|c| {
            c.starts_with("mount -t overlay overlay -o lowerdir=")
                && c.contains("upperdir=")
                && c.contains("workdir=")
                && c.ends_with("rootfs/system")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount -t overlay overlay -o lowerdir=")
                && c.ends_with("rootfs/vendor")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount --rbind -o rw ") && c.ends_with("rootfs/data")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount --bind /dev/binderfs/binder ")
                && c.ends_with("rootfs/dev/binder")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount --bind /dev/binderfs/hwbinder ")
                && c.ends_with("rootfs/dev/hwbinder")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount --bind /dev/binderfs/vndbinder ")
                && c.ends_with("rootfs/dev/vndbinder")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount --bind /dev/dri/renderD128 ")
                && c.ends_with("rootfs/dev/dri/renderD128")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount -t tmpfs tmpfs -o mode=0755,nosuid ")
                && c.ends_with("rootfs/dev")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount -t tmpfs tmpfs -o mode=1777,nosuid ")
                && c.ends_with("rootfs/tmp")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount -t proc proc -o nosuid,nodev,noexec ")
                && c.ends_with("rootfs/proc")
        }));
        assert!(cmds.iter().any(|c| {
            c.starts_with("mount -t sysfs sysfs -o ro,nosuid,noexec,nodev ")
                && c.ends_with("rootfs/sys")
        }));

        let boot_plan = spec.build_boot_plan().expect("build boot plan");
        assert_eq!(boot_plan.profile_id, "default");
        assert_eq!(boot_plan.mount_commands, cmds);
        assert_eq!(boot_plan.readiness_probe.processes.len(), 4);
    }
}
