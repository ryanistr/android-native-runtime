use crate::error::ModuleError;
use runtime_core::sandbox::{run_in_userns, run_in_userns_with_timeout, SandboxConfig};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Configuration for sandboxed module script execution (`customize.sh` / `uninstall.sh`, F-31).
#[derive(Debug, Clone)]
pub struct CustomizeConfig {
    pub api_level: u32,
    pub sandbox: SandboxConfig,
    pub use_netns: bool,
    pub require_netns: bool,
    pub timeout: Option<Duration>,
}

impl Default for CustomizeConfig {
    fn default() -> Self {
        Self {
            api_level: 34,
            sandbox: SandboxConfig::default(),
            use_netns: true,
            require_netns: false,
            timeout: Some(Duration::from_secs(30)),
        }
    }
}

/// Captured output from a sandboxed module script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptOutput {
    pub status_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub network_isolated: bool,
}

/// Checks whether nested `unshare -n` is supported inside `run_in_userns` on this host.
pub fn supports_netns_in_userns(sandbox: &SandboxConfig) -> bool {
    match run_in_userns("/usr/bin/unshare", &["-n", "--", "/bin/true"], sandbox) {
        Ok(out) => out.status.success(),
        Err(_) => false,
    }
}

/// Executes `customize.sh` inside `module_dir` strictly via `runtime_core::sandbox::run_in_userns`.
pub fn run_customize_sh(
    module_dir: &Path,
    tmp_dir: &Path,
    config: &CustomizeConfig,
) -> Result<ScriptOutput, ModuleError> {
    let script = module_dir.join("customize.sh");
    if !script.is_file() {
        return Err(ModuleError::Validation(format!(
            "customize.sh not found in '{}'",
            module_dir.display()
        )));
    }
    run_sandboxed_module_script(&script, module_dir, tmp_dir, config)
}

/// Executes `uninstall.sh` inside `module_dir` strictly via `runtime_core::sandbox::run_in_userns`.
pub fn run_uninstall_sh(
    module_dir: &Path,
    tmp_dir: &Path,
    config: &CustomizeConfig,
) -> Result<ScriptOutput, ModuleError> {
    let script = module_dir.join("uninstall.sh");
    if !script.is_file() {
        return Err(ModuleError::Validation(format!(
            "uninstall.sh not found in '{}'",
            module_dir.display()
        )));
    }
    run_sandboxed_module_script(&script, module_dir, tmp_dir, config)
}

/// Runs a module shell script strictly inside `runtime_core::sandbox::run_in_userns`
/// with optional network namespace isolation (`unshare -n`), `PR_SET_NO_NEW_PRIVS`,
/// seccomp-bpf, and a completely cleared environment (`env -i`).
pub fn run_sandboxed_module_script(
    script_path: &Path,
    module_dir: &Path,
    tmp_dir: &Path,
    config: &CustomizeConfig,
) -> Result<ScriptOutput, ModuleError> {
    if !script_path.is_file() {
        return Err(ModuleError::Validation(format!(
            "module script '{}' does not exist",
            script_path.display()
        )));
    }
    std::fs::create_dir_all(tmp_dir)?;

    let netns_active = if config.use_netns {
        if supports_netns_in_userns(&config.sandbox) {
            true
        } else if config.require_netns {
            return Err(ModuleError::PolicyViolation(
                "network namespace isolation (unshare -n) is required but unsupported on host"
                    .to_string(),
            ));
        } else {
            false
        }
    } else {
        false
    };

    let out = if config.sandbox.enable_userns && config.sandbox.enable_mountns {
        let sandbox_root = tempfile::tempdir_in(tmp_dir)?;
        let script_rel = script_path.strip_prefix(module_dir).unwrap_or_else(|_| {
            script_path
                .file_name()
                .map(Path::new)
                .unwrap_or(script_path)
        });
        let sandbox_mnt = sandbox_root.path().to_string_lossy().into_owned();
        let mod_dir_str = module_dir.to_string_lossy().into_owned();
        let tmp_dir_str = tmp_dir.to_string_lossy().into_owned();
        let script_rel_str = script_rel.to_string_lossy().into_owned();
        let api_val = config.api_level.to_string();

        const CHROOT_SCRIPT: &str = r#"
set -eu
SANDBOX_MNT="$1"
MOD_DIR="$2"
TMP_DIR="$3"
SCRIPT_REL="$4"
API_VAL="$5"
mount -t tmpfs tmpfs "$SANDBOX_MNT"
mkdir -p "$SANDBOX_MNT/bin" "$SANDBOX_MNT/usr" "$SANDBOX_MNT/lib" "$SANDBOX_MNT/dev" "$SANDBOX_MNT/tmp" "$SANDBOX_MNT/modpath"
mount --rbind /bin "$SANDBOX_MNT/bin"
mount -o remount,ro,bind "$SANDBOX_MNT/bin" 2>/dev/null || true
mount --rbind /usr "$SANDBOX_MNT/usr"
mount -o remount,ro,bind "$SANDBOX_MNT/usr" 2>/dev/null || true
mount --rbind /lib "$SANDBOX_MNT/lib"
mount -o remount,ro,bind "$SANDBOX_MNT/lib" 2>/dev/null || true
if [ -e /lib64 ]; then
  mkdir -p "$SANDBOX_MNT/lib64"
  mount --rbind /lib64 "$SANDBOX_MNT/lib64"
  mount -o remount,ro,bind "$SANDBOX_MNT/lib64" 2>/dev/null || true
fi
: > "$SANDBOX_MNT/dev/null"
mount --bind /dev/null "$SANDBOX_MNT/dev/null"
mount --bind "$MOD_DIR" "$SANDBOX_MNT/modpath"
mount --bind "$TMP_DIR" "$SANDBOX_MNT/tmp"
exec /usr/sbin/chroot "$SANDBOX_MNT" /usr/bin/env -i \
  PATH=/usr/bin:/bin \
  MODPATH=/modpath \
  TMPDIR=/tmp \
  BOOTMODE=true \
  "API=$API_VAL" \
  ARCH=arm64 \
  IS64BIT=true \
  OUTFD=1 \
  /bin/sh "/modpath/$SCRIPT_REL"
"#;

        if netns_active {
            run_in_userns_with_timeout(
                "/usr/bin/unshare",
                &[
                    "-n",
                    "--",
                    "/bin/sh",
                    "-c",
                    CHROOT_SCRIPT,
                    "anr-sandbox",
                    &sandbox_mnt,
                    &mod_dir_str,
                    &tmp_dir_str,
                    &script_rel_str,
                    &api_val,
                ],
                &config.sandbox,
                config.timeout,
            )?
        } else {
            run_in_userns_with_timeout(
                "/bin/sh",
                &[
                    "-c",
                    CHROOT_SCRIPT,
                    "anr-sandbox",
                    &sandbox_mnt,
                    &mod_dir_str,
                    &tmp_dir_str,
                    &script_rel_str,
                    &api_val,
                ],
                &config.sandbox,
                config.timeout,
            )?
        }
    } else {
        let modpath_env = format!("MODPATH={}", module_dir.display());
        let tmpdir_env = format!("TMPDIR={}", tmp_dir.display());
        let api_env = format!("API={}", config.api_level);
        let script_str = script_path.to_string_lossy().into_owned();

        if netns_active {
            run_in_userns_with_timeout(
                "/usr/bin/unshare",
                &[
                    "-n",
                    "--",
                    "/usr/bin/env",
                    "-i",
                    "PATH=/usr/bin:/bin",
                    &modpath_env,
                    &tmpdir_env,
                    "BOOTMODE=true",
                    &api_env,
                    "ARCH=arm64",
                    "IS64BIT=true",
                    "OUTFD=1",
                    "/bin/sh",
                    &script_str,
                ],
                &config.sandbox,
                config.timeout,
            )?
        } else {
            run_in_userns_with_timeout(
                "/usr/bin/env",
                &[
                    "-i",
                    "PATH=/usr/bin:/bin",
                    &modpath_env,
                    &tmpdir_env,
                    "BOOTMODE=true",
                    &api_env,
                    "ARCH=arm64",
                    "IS64BIT=true",
                    "OUTFD=1",
                    "/bin/sh",
                    &script_str,
                ],
                &config.sandbox,
                config.timeout,
            )?
        }
    };

    let status_code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();

    if !out.status.success() {
        return Err(ModuleError::Validation(format!(
            "sandboxed script '{}' failed with exit code {}: {}",
            script_path.display(),
            status_code,
            stderr.trim()
        )));
    }

    Ok(ScriptOutput {
        status_code,
        stdout,
        stderr,
        network_isolated: netns_active,
    })
}
