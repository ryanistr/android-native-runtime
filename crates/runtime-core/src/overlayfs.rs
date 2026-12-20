use crate::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayBackend {
    UserNsTmpfsOverlay,
    LoopExt4Overlay,
    FuseOverlayFs,
}

#[derive(Debug, Error)]
pub enum OverlayError {
    #[error("overlay validation error ({exit_code}): {message}")]
    Validation {
        message: String,
        exit_code: ExitCode,
    },
    #[error("overlay I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("overlay command failed: {0}")]
    CommandFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlaySpec {
    pub lowerdirs: Vec<PathBuf>,
    pub upperdir: PathBuf,
    pub workdir: PathBuf,
    pub merged: PathBuf,
    pub backend: OverlayBackend,
}

impl OverlaySpec {
    pub fn validate(&self) -> Result<(), OverlayError> {
        if self.lowerdirs.is_empty() {
            return Err(OverlayError::Validation {
                message: "lowerdirs cannot be empty".to_string(),
                exit_code: ExitCode::ValidationError,
            });
        }

        for p in self
            .lowerdirs
            .iter()
            .chain([&self.upperdir, &self.workdir, &self.merged])
        {
            validate_overlay_path(p)?;
        }
        Ok(())
    }

    pub fn mount_options_string(&self) -> Result<String, OverlayError> {
        self.validate()?;
        let lowers: Vec<String> = self
            .lowerdirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        Ok(format!(
            "lowerdir={},upperdir={},workdir={}",
            lowers.join(":"),
            self.upperdir.display(),
            self.workdir.display()
        ))
    }

    pub fn mount_in_userns_script(&self) -> Result<String, OverlayError> {
        let opts = self.mount_options_string()?;
        Ok(format!(
            "mount -t overlay overlay -o '{opts}' '{}'",
            self.merged.display()
        ))
    }
}

fn validate_overlay_path(path: &Path) -> Result<(), OverlayError> {
    if path.as_os_str().is_empty() {
        return Err(OverlayError::Validation {
            message: "overlay path cannot be empty".to_string(),
            exit_code: ExitCode::ValidationError,
        });
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(OverlayError::Validation {
                message: format!("path '{}' contains forbidden '..' component", path.display()),
                exit_code: ExitCode::ValidationError,
            });
        }
    }
    let s = path.to_string_lossy();
    if s.contains(',')
        || s.contains(':')
        || s.chars().any(|c| {
            matches!(
                c,
                '\'' | '"' | '$' | '`' | '\\' | '\n' | '\r' | '\0'
            )
        })
    {
        return Err(OverlayError::Validation {
            message: format!(
                "path '{}' contains forbidden overlay or shell metacharacter",
                path.display()
            ),
            exit_code: ExitCode::ValidationError,
        });
    }
    Ok(())
}

fn validate_overlay_filename(name: &str) -> Result<(), OverlayError> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\0')
    {
        return Err(OverlayError::Validation {
            message: format!("invalid overlay filename '{name}'"),
            exit_code: ExitCode::ValidationError,
        });
    }
    Ok(())
}

fn find_mke2fs() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("/sbin/mke2fs"),
        PathBuf::from("/usr/sbin/mke2fs"),
        PathBuf::from("/opt/android-sdk/platform-tools/mke2fs"),
    ];
    for c in candidates {
        if c.exists() {
            return Some(c);
        }
    }
    if let Ok(out) = Command::new("which").arg("mke2fs").output() {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
    }
    None
}

fn has_fuse_overlayfs() -> bool {
    Command::new("which")
        .arg("fuse-overlayfs")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Probes host capabilities and returns the best available OverlayFS backend.
pub fn detect_best_backend() -> OverlayBackend {
    if Path::new("/usr/bin/unshare").exists() {
        return OverlayBackend::UserNsTmpfsOverlay;
    }
    if has_fuse_overlayfs() {
        return OverlayBackend::FuseOverlayFs;
    }
    if find_mke2fs().is_some() {
        return OverlayBackend::LoopExt4Overlay;
    }
    OverlayBackend::UserNsTmpfsOverlay
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralOverlayResult {
    pub lower_read_content: String,
    pub upper_written_content: String,
    pub lower_untouched: bool,
}

/// Executes a real `unshare -Umr` + `tmpfs` + `mount -t overlay` cycle inside `base_dir`,
/// verifying lowerdir read, upperdir copy-up/write isolation, and clean unmount.
pub fn execute_ephemeral_userns_overlay_test(
    base_dir: &Path,
    lower_file: &str,
    lower_content: &str,
    upper_file: &str,
    upper_content: &str,
) -> Result<EphemeralOverlayResult, OverlayError> {
    validate_overlay_path(base_dir)?;
    validate_overlay_filename(lower_file)?;
    validate_overlay_filename(upper_file)?;

    let script = "\
set -eu
BASE=\"$1\"
LOWER_FILE=\"$2\"
LOWER_CONTENT=\"$3\"
UPPER_FILE=\"$4\"
UPPER_CONTENT=\"$5\"
mount -t tmpfs tmpfs \"$BASE\"
mkdir -p \"$BASE/lower\" \"$BASE/upper\" \"$BASE/work\" \"$BASE/merged\"
printf '%s' \"$LOWER_CONTENT\" > \"$BASE/lower/$LOWER_FILE\"
mount -t overlay overlay -o \"lowerdir=$BASE/lower,upperdir=$BASE/upper,workdir=$BASE/work\" \"$BASE/merged\"
LOWER_READ=$(cat \"$BASE/merged/$LOWER_FILE\")
printf '%s' \"$UPPER_CONTENT\" > \"$BASE/merged/$UPPER_FILE\"
UPPER_READ=$(cat \"$BASE/upper/$UPPER_FILE\")
LOWER_STILL=$(cat \"$BASE/lower/$LOWER_FILE\")
if [ -e \"$BASE/lower/$UPPER_FILE\" ]; then echo 'LOWER_MUTATED' >&2; exit 1; fi
umount \"$BASE/merged\"
umount \"$BASE\"
printf '%s\\n%s\\n%s\\n' \"$LOWER_READ\" \"$UPPER_READ\" \"$LOWER_STILL\"
";

    let out = Command::new("/usr/bin/unshare")
        .args(["-Umr", "sh", "-c", script, "anr-overlay"])
        .arg(base_dir)
        .arg(lower_file)
        .arg(lower_content)
        .arg(upper_file)
        .arg(upper_content)
        .output()?;

    if !out.status.success() {
        return Err(OverlayError::CommandFailed(format!(
            "unshare overlay failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines();
    let lower_read_content = lines.next().unwrap_or_default().to_string();
    let upper_written_content = lines.next().unwrap_or_default().to_string();
    let lower_still = lines.next().unwrap_or_default();

    Ok(EphemeralOverlayResult {
        lower_untouched: lower_still == lower_content,
        lower_read_content,
        upper_written_content,
    })
}

/// Creates a sparse `ext4` image file using `mke2fs` for persistent disk-backed overlays.
pub fn create_sparse_ext4(
    image_path: &Path,
    size_mb: u64,
    source_dir: Option<&Path>,
) -> Result<(), OverlayError> {
    let size_bytes = size_mb
        .checked_mul(1024)
        .and_then(|v| v.checked_mul(1024))
        .ok_or_else(|| OverlayError::Validation {
            message: format!("ext4 image size {} MiB overflows u64", size_mb),
            exit_code: ExitCode::ValidationError,
        })?;

    let mke2fs = find_mke2fs().ok_or_else(|| {
        OverlayError::CommandFailed("mke2fs binary not found on host".to_string())
    })?;

    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(image_path)?;
    file.set_len(size_bytes)?;
    drop(file);

    let mut cmd = Command::new(mke2fs);
    cmd.arg("-t").arg("ext4").arg("-F");
    if let Some(dir) = source_dir {
        cmd.arg("-d").arg(dir);
    }
    cmd.arg(image_path);

    let out = cmd.output()?;
    if !out.status.success() {
        return Err(OverlayError::CommandFailed(format!(
            "mke2fs failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}
