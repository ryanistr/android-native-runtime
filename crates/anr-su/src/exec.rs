use crate::error::AnrSuError;
use runtime_core::policy::RUNTIME_SU_SELINUX_CONTEXT;
use runtime_core::sandbox::{
    apply_no_new_privs, drop_bounding_capabilities, install_seccomp_filter, SandboxConfig,
    SandboxError,
};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output};

/// Configuration for controlled `anr-su` command execution (F-20, F-23).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuExecConfig {
    pub command: String,
    pub args: Vec<String>,
    pub selinux_context: String,
    pub sandbox: SandboxConfig,
}

impl SuExecConfig {
    pub fn new(command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            command: command.into(),
            args,
            selinux_context: RUNTIME_SU_SELINUX_CONTEXT.to_string(),
            sandbox: SandboxConfig {
                enable_userns: false,
                enable_mountns: false,
                ..SandboxConfig::default()
            },
        }
    }
}

/// Applies container security restrictions in the exact required order inside `userns`
/// (where `CAP_SETPCAP` is held):
/// 1. `drop_bounding_capabilities(&config.drop_caps)` FIRST
/// 2. `apply_no_new_privs()`
/// 3. `install_seccomp_filter(&config.blocked_syscalls)`
pub fn apply_container_restrictions(config: &SandboxConfig) -> Result<(), SandboxError> {
    if !config.drop_caps.is_empty() {
        drop_bounding_capabilities(&config.drop_caps)?;
    }
    if config.no_new_privs {
        apply_no_new_privs()?;
    }
    if !config.blocked_syscalls.is_empty() {
        install_seccomp_filter(&config.blocked_syscalls)?;
    }
    Ok(())
}

/// Executes the authorized command in a child process, applying
/// `drop_bounding_capabilities` -> `apply_no_new_privs` -> `install_seccomp_filter`
/// in `pre_exec` right before `exec`, and attaching `RUNTIME_SU_SELINUX_CONTEXT` metadata.
pub fn execute_controlled(config: &SuExecConfig) -> Result<Output, AnrSuError> {
    if config.command.trim().is_empty() {
        return Err(AnrSuError::InvalidArgs("command must not be empty".into()));
    }

    let mut cmd = Command::new(&config.command);
    cmd.args(&config.args);
    cmd.env("ANR_SELINUX_CONTEXT", &config.selinux_context);

    let sandbox = config.sandbox.clone();
    unsafe {
        cmd.pre_exec(move || {
            apply_container_restrictions(&sandbox).map_err(|e| match e {
                SandboxError::Syscall { source, .. } => source,
                other => std::io::Error::other(other.to_string()),
            })
        });
    }

    cmd.output()
        .map_err(|e| AnrSuError::ExecFailed(format!("failed to execute '{}': {e}", config.command)))
}

/// Replaces the current process image with `config.command` after applying
/// `drop_bounding_capabilities` -> `apply_no_new_privs` -> `install_seccomp_filter`.
/// Intended for use inside a freshly entered `userns` (`unshare -Ur`).
pub fn exec_replace_controlled(config: &SuExecConfig) -> Result<(), AnrSuError> {
    if config.command.trim().is_empty() {
        return Err(AnrSuError::InvalidArgs("command must not be empty".into()));
    }

    apply_container_restrictions(&config.sandbox)?;

    let mut cmd = Command::new(&config.command);
    cmd.args(&config.args);
    cmd.env("ANR_SELINUX_CONTEXT", &config.selinux_context);
    let err = cmd.exec();
    Err(AnrSuError::ExecFailed(format!(
        "exec('{}') failed: {err}",
        config.command
    )))
}
