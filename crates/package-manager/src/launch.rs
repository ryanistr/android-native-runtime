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
        let serial = check_guest(layout,profile)?;
        let dir=layout.app_dir(package)?.join("apk");
        let mut local=Vec::new();
        for item in fs::read_dir(&dir)? {
            let path=item?.path();
            if !path.extension().is_some_and(|ext|ext=="apk"){continue;}
            let bytes=fs::read(path)?;
            let parsed=crate::parse_apk_bytes(&bytes)?;
            if parsed.package_name!=package || parsed.sig_sha256!=app.sig_sha256 || parsed.version_code!=app.version_code {
                return Err(PackageError::PolicyViolation("local APK identity changed".into()));
            }
            local.push(translation_cache::sha256_hex(&bytes));
        }
        if local.is_empty() || !dir.join("base.apk").is_file(){return Err(PackageError::Guest("import the base APK and installed splits individually before launch".into()));}
        let paths = shell(&serial,&["pm","path",package])?;
        let mut remote=Vec::new();
        for line in paths.lines(){
            let path=line.trim().strip_prefix("package:/").filter(|p|p.ends_with(".apk") && p.bytes().all(|b|b.is_ascii_alphanumeric() || b"/.-_~=+".contains(&b))).ok_or_else(||PackageError::Guest("invalid Android package path".into()))?;
            let hash=shell(&serial,&["sha256sum",&format!("/{path}")])?;
            remote.push(hash.split_whitespace().next().unwrap_or_default().to_ascii_lowercase());
        }
        local.sort();remote.sort();
        if local!=remote{return Err(PackageError::Guest("Android APKs differ from the signed local package. Check the installed version and splits.".into()));}
        let serial=serial.as_str();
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

fn shell(serial:&str,args:&[&str])->Result<String,PackageError>{
    let output=Command::new("timeout").args(["-k","1s","8s","adb","-s",serial,"shell"]).args(args).output().map_err(|e|PackageError::Guest(e.to_string()))?;
    if !output.status.success(){return Err(PackageError::Guest(format!("Android {} check failed ({})",args[0],output.status)));}
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Check the selected guest only. This is a point-in-time probe, not a boot request.
pub fn check_guest(layout:&StorageLayout,profile:&str)->Result<String,PackageError>{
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

    if shell(serial,&["getprop","sys.boot_completed"])?!="1" {return Err(PackageError::Guest("Android has not finished booting".into()));}
    for service in ["activity","package","window","SurfaceFlinger"]{
        if shell(serial,&["service","check",service])?!=format!("Service {service}: found"){
            return Err(PackageError::Guest(format!("{service} unavailable")));
        }
    }
    Ok(serial.to_owned())
}
