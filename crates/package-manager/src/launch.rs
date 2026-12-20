//! Launch an existing package on an explicitly selected Android guest.
use crate::{PackageError, PackageManager};
use application_storage::{db::StateDb, layout::StorageLayout};
use std::{fs, process::Command};

impl PackageManager {
    pub fn launch_app(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package: &str,
    ) -> Result<String, PackageError> {
        let app = self.get_app(db, layout, package)?.ok_or_else(|| {
            PackageError::Validation(format!("package '{package}' is not installed"))
        })?;
        if app.profile_id != profile {
            return Err(PackageError::PolicyViolation(format!(
                "package '{package}' belongs to another profile"
            )));
        }
        // adb shell forwards arguments to a remote shell.
        if !package
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Err(PackageError::Validation(
                "invalid Android package name".into(),
            ));
        }
        let path = layout.profile_dir(profile)?.join("adb-serial");
        let config = fs::read_to_string(&path).map_err(|e| {
            PackageError::Guest(format!(
                "cannot read {} ({e}). Configure this profile with a trusted Android guest serial",
                path.display()
            ))
        })?;
        let serial = config.trim();
        if serial.is_empty() || serial.starts_with('-') || serial.chars().any(char::is_whitespace) {
            return Err(PackageError::Validation("expected one adb serial".into()));
        }

        let output = Command::new("timeout")
            .args([
                "-k",
                "2s",
                "30s",
                "adb",
                "-s",
                serial,
                "shell",
                "am",
                "start",
                "-W",
                "-a",
                "android.intent.action.MAIN",
                "-c",
                "android.intent.category.LAUNCHER",
                "-p",
                package,
            ])
            .output()
            .map_err(|e| PackageError::Guest(format!("cannot run timeout and adb: {e}")))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() {
            return Err(PackageError::Guest(format!(
                "adb failed ({}): {} {}",
                output.status,
                stderr.trim(),
                stdout.trim()
            )));
        }
        confirmed_activity(package, &stdout, &stderr)
    }
}

fn confirmed_activity(package: &str, stdout: &str, stderr: &str) -> Result<String, PackageError> {
    let mut status = stdout
        .lines()
        .filter_map(|s| s.trim().strip_prefix("Status: "));
    let mut activities = stdout
        .lines()
        .filter_map(|s| s.trim().strip_prefix("Activity: "));
    if status.next() == Some("ok")
        && status.next().is_none()
        && !stdout
            .lines()
            .chain(stderr.lines())
            .any(|s| s.trim_start().starts_with("Error:"))
    {
        if let Some(component) = activities.next() {
            if activities.next().is_none()
                && matches!(component.split_once('/'), Some((pkg, class)) if pkg == package && !class.is_empty())
            {
                return Ok(component.into());
            }
        }
    }
    Err(PackageError::Guest(format!(
        "Android did not confirm an activity for '{package}': {} {}",
        stdout.trim(),
        stderr.trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_success_and_exact_activity_owner() {
        let ok = "Status: ok\r\nActivity: org.example/.Main\r\n";
        assert_eq!(
            confirmed_activity("org.example", ok, "").unwrap(),
            "org.example/.Main"
        );
        for response in [
            "",
            "Status: ok",
            "Status: timeout\nActivity: org.example/.Main",
            "Status: ok\nActivity: org.example.other/.Main",
            "Status: ok\nActivity: org.example/",
        ] {
            assert!(confirmed_activity("org.example", response, "").is_err());
        }
        assert!(confirmed_activity("org.example", ok, "Error: denied").is_err());
    }
}
