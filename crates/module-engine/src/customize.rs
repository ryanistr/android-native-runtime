use crate::error::ModuleError;
use runtime_core::sandbox::{run_in_userns, run_in_userns_with_timeout, SandboxConfig};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Configuration for sandboxed module script execution (`customize.sh` / `uninstall.sh`, F-31).
#[derive(Debug, Clone)]
pub struct CustomizeConfig {
    pub block_lifecycle_scripts: bool,
    pub api_level: u32,
    pub sandbox: SandboxConfig,
    pub use_netns: bool,
    pub require_netns: bool,
    pub timeout: Option<Duration>,
    /// Original module ZIP, exposed to `customize.sh` as `$ZIPFILE`.
    pub zipfile: Option<PathBuf>,
    /// Guest `/data` staging directory, bind-mounted at `/data` during install.
    pub guest_data_dir: Option<PathBuf>,
    /// Magisk-compatible architecture name (`x64`, `arm64`, ...).
    pub arch: String,
    /// Device primary ABI (`x86_64`, `arm64-v8a`, ...).
    pub device_abi: String,
}

impl Default for CustomizeConfig {
    fn default() -> Self {
        Self {
            block_lifecycle_scripts: false,
            api_level: 33,
            sandbox: SandboxConfig::default(),
            use_netns: true,
            require_netns: true,
            timeout: Some(Duration::from_secs(60)),
            zipfile: None,
            guest_data_dir: None,
            arch: "x64".into(),
            device_abi: "x86_64".into(),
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

const SANDBOX_FUNCTIONS: &str = r#"
ui_print() { echo "$@"; }
abort() { ui_print "$@"; exit 1; }
grep_prop() {
  REGEX="s/^$1=//p"; shift
  FILES="$*"; [ -z "$FILES" ] && FILES="$TMPDIR/module.prop"
  sed -n "$REGEX" $FILES 2>/dev/null | head -n 1
}
set_perm() {
  chown "$2:$3" "$1" 2>/dev/null || true
  chmod "$4" "$1" 2>/dev/null || true
}
set_perm_recursive() {
  find "$1" -type d 2>/dev/null | while read -r d; do chown "$2:$3" "$d" 2>/dev/null || true; chmod "$4" "$d" 2>/dev/null || true; done
  find "$1" -type f 2>/dev/null | while read -r f; do chown "$2:$3" "$f" 2>/dev/null || true; chmod "$5" "$f" 2>/dev/null || true; done
}
"#;

const SANDBOX_HELPERS: &str = r#"
HELPERS="$SANDBOX_MNT/helpers"
mkdir -p "$HELPERS/bin"
cat > "$HELPERS/bin/getprop" <<'EOF'
#!/bin/sh
case "$1" in
  ro.product.cpu.abi) echo x86_64 ;;
  ro.product.cpu.abi2) echo x86 ;;
  ro.product.cpu.abilist|ro.system.product.cpu.abilist) echo "x86_64,arm64-v8a,x86" ;;
  ro.product.cpu.abilist64|ro.system.product.cpu.abilist64) echo "x86_64,arm64-v8a" ;;
  ro.product.cpu.abilist32|ro.system.product.cpu.abilist32) echo "x86,armeabi-v7a,armeabi" ;;
  ro.build.version.sdk) echo "$API" ;;
  ro.build.version.release) echo 13 ;;
  ro.magisk.version) echo 27.0 ;;
  sys.boot_completed) echo 1 ;;
  *) echo "" ;;
esac
EOF
cat > "$HELPERS/bin/magisk" <<'EOF'
#!/bin/sh
case "$1" in
  --path) echo /data/adb/magisk ;;
  --version|-v) echo "27.0:MAGISK" ;;
  -V) echo 27000 ;;
  *) exit 0 ;;
esac
EOF
cat > "$HELPERS/bin/resetprop" <<'EOF'
#!/bin/sh
case "$1" in
  --delete) shift ;;
  -n|-p) shift ;;
esac
[ $# -eq 0 ] && exit 0
[ $# -eq 1 ] && { getprop "$1"; exit 0; }
exit 0
EOF
cat > "$HELPERS/bin/sha256sum" <<'EOF'
#!/bin/sh
if [ "$1" = "-c" ] && [ "$2" = "-s" ]; then
  shift 2
  exec /usr/bin/sha256sum -c --status "$@"
fi
exec /usr/bin/sha256sum "$@"
EOF
cat > "$HELPERS/bin/chcon" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$HELPERS/bin/busybox" <<'EOF'
#!/bin/sh
cmd=$1; shift
case "$cmd" in
  --install) exit 0 ;;
  ash|sh) exec /bin/sh "$@" ;;
  *) exec "/usr/bin/$cmd" "$@" ;;
esac
EOF
chmod 755 "$HELPERS"/bin/*
"#;

/// Runs a module shell script strictly inside `runtime_core::sandbox::run_in_userns`
/// with optional network namespace isolation (`unshare -n`), `PR_SET_NO_NEW_PRIVS`,
/// seccomp-bpf, a cleared environment and a Magisk-compatible install environment.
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

    if !config.sandbox.enable_userns
        || !config.sandbox.enable_mountns
        || !config.use_netns
        || !supports_netns_in_userns(&config.sandbox)
    {
        return Err(ModuleError::PolicyViolation(
            "module scripts require user, mount and network namespaces".into(),
        ));
    }

    let zipfile = config.zipfile.as_deref().filter(|p| p.is_file());
    if config.zipfile.is_some() && zipfile.is_none() {
        return Err(ModuleError::Validation("module ZIPFILE is missing".into()));
    }
    let data_dir = config
        .guest_data_dir
        .as_deref()
        .filter(|p| p.is_dir());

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
    let arch = config.arch.clone();
    let abi = config.device_abi.clone();
    let zip_str = zipfile
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let data_str = data_dir
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    const CHROOT_SCRIPT: &str = r#"
set -eu
SANDBOX_MNT="$1"
MOD_DIR="$2"
TMP_DIR="$3"
SCRIPT_REL="$4"
API_VAL="$5"
HOST_ZIPFILE="$6"
HOST_DATA_DIR="$7"
ARCH_VAL="$8"
ABI_VAL="$9"
mount -t tmpfs tmpfs "$SANDBOX_MNT"
mkdir -p "$SANDBOX_MNT/bin" "$SANDBOX_MNT/usr" "$SANDBOX_MNT/lib" "$SANDBOX_MNT/dev" \
         "$SANDBOX_MNT/tmp" "$SANDBOX_MNT/modpath"
mount --rbind /bin "$SANDBOX_MNT/bin"
mount -o remount,ro,bind "$SANDBOX_MNT/bin"
mount --rbind /usr "$SANDBOX_MNT/usr"
mount -o remount,ro,bind "$SANDBOX_MNT/usr"
mount --rbind /lib "$SANDBOX_MNT/lib"
mount -o remount,ro,bind "$SANDBOX_MNT/lib"
if [ -e /lib64 ]; then
  mkdir -p "$SANDBOX_MNT/lib64"
  mount --rbind /lib64 "$SANDBOX_MNT/lib64"
  mount -o remount,ro,bind "$SANDBOX_MNT/lib64"
fi
: > "$SANDBOX_MNT/dev/null"
mount --bind /dev/null "$SANDBOX_MNT/dev/null"
mount --bind "$MOD_DIR" "$SANDBOX_MNT/modpath"
mount --bind "$TMP_DIR" "$SANDBOX_MNT/tmp"
if [ -n "$HOST_ZIPFILE" ]; then
  : > "$SANDBOX_MNT/module.zip"
  mount --bind "$HOST_ZIPFILE" "$SANDBOX_MNT/module.zip"
fi
if [ -n "$HOST_DATA_DIR" ]; then
  mkdir -p "$SANDBOX_MNT/data"
  mount --bind "$HOST_DATA_DIR" "$SANDBOX_MNT/data"
fi
"#;

    let script = format!(
        "{CHROOT_SCRIPT}\nexport SANDBOX_MNT\n{SANDBOX_HELPERS}\ncat > \"$SANDBOX_MNT/helpers/functions.sh\" <<'ANR_EOF'\n{SANDBOX_FUNCTIONS}\nANR_EOF\ncat > \"$SANDBOX_MNT/helpers/run.sh\" <<'ANR_EOF'\n#!/bin/sh\n. /helpers/functions.sh\n. \"/modpath/$SCRIPT_REL\"\nANR_EOF\nexec /usr/sbin/chroot \"$SANDBOX_MNT\" /usr/bin/env -i \\\n  PATH=/helpers/bin:/usr/bin:/bin \\\n  MODPATH=/modpath \\\n  TMPDIR=/tmp \\\n  BOOTMODE=true \\\n  MAGISK_VER=27.0 \\\n  MAGISK_VER_CODE=27000 \\\n  \"API=$API_VAL\" \\\n  \"ARCH=$ARCH_VAL\" \\\n  \"ABI=$ABI_VAL\" \\\n  IS64BIT=true \\\n  OUTFD=1 \\\n  \"ZIPFILE=/module.zip\" \\\n  \"SCRIPT_REL=$SCRIPT_REL\" \\\n  /bin/sh /helpers/run.sh\n"
    );
    let args: Vec<&str> = vec![
        "-n",
        "--",
        "/bin/sh",
        "-c",
        &script,
        "anr-sandbox",
        &sandbox_mnt,
        &mod_dir_str,
        &tmp_dir_str,
        &script_rel_str,
        &api_val,
        &zip_str,
        &data_str,
        &arch,
        &abi,
    ];
    let out = run_in_userns_with_timeout(
        "/usr/bin/unshare",
        &args,
        &config.sandbox,
        config.timeout,
    )?;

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
        network_isolated: true,
    })
}

/// Returns true when a module's `customize.sh` opts out of automatic ZIP extraction.
pub fn declares_skipunzip(module_dir: &Path) -> bool {
    let script = module_dir.join("customize.sh");
    match std::fs::read_to_string(script) {
        Ok(text) => text.lines().any(|line| {
            let line = line.trim();
            line == "SKIPUNZIP=1" || line == "SKIPUNZIP=true" || line == "export SKIPUNZIP=1"
        }),
        Err(_) => false,
    }
}
