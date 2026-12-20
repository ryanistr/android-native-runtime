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
        let (target, mut local) = self.checked_local(db, layout, profile, package)?;
        verify_guest_apks(&target, package, &mut local)?;
        let user = target.id.to_string();
        let serial = &target.serial;
        let serial = serial.as_str();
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
                "--user",
                &user,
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

fn shell(serial: &str, args: &[&str]) -> Result<String, PackageError> {
    let output = Command::new("timeout")
        .args(["-k", "1s", "8s", "adb", "-s", serial, "shell"])
        .args(args)
        .output()
        .map_err(|e| PackageError::Guest(e.to_string()))?;
    if !output.status.success() {
        return Err(PackageError::Guest(format!(
            "Android {} check failed ({})",
            args[0], output.status
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Check the selected guest only. This is a point-in-time probe, not a boot request.
pub fn check_guest(target: &AndroidUser) -> Result<String, PackageError> {
    let serial = target.serial.as_str();
    if shell(serial, &["getprop", "sys.boot_completed"])? != "1" {
        return Err(PackageError::Guest(
            "Android has not finished booting".into(),
        ));
    }
    for service in ["activity", "package", "window", "SurfaceFlinger"] {
        if shell(serial, &["service", "check", service])? != format!("Service {service}: found") {
            return Err(PackageError::Guest(format!("{service} unavailable")));
        }
    }
    if shell(
        serial,
        &["cmd", "user", "is-user-unlocked", &target.id.to_string()],
    )? != "true"
    {
        return Err(PackageError::Guest(
            "Android user unavailable or locked. Unlock it in Android first.".into(),
        ));
    }
    Ok(serial.to_owned())
}

/// A persistent Android user on a trusted, explicitly selected guest.
/// The launcher never reads the account database or switches the foreground user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidUser {
    pub serial: String,
    pub id: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum AccountAction {
    Manage,
    AddGoogle,
}

impl AndroidUser {
    pub fn new(serial: &str, id: u32) -> Result<Self, PackageError> {
        let serial = serial.trim();
        if serial.is_empty()
            || serial.starts_with('-')
            || serial.len() > 255
            || !serial
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-[]".contains(&b))
            || id > i32::MAX as u32
        {
            return Err(PackageError::Validation(
                "Enter an ADB serial and a nonnegative Android user ID".into(),
            ));
        }
        Ok(Self {
            serial: serial.into(),
            id,
        })
    }
    pub fn binding(db: &StateDb, profile: &str) -> Result<Option<Self>, PackageError> {
        use rusqlite::OptionalExtension;
        let pair = db
            .conn()
            .query_row(
                "SELECT serial,user_id FROM android_users WHERE profile_id=?1",
                [profile],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)),
            )
            .optional()?;
        pair.map(|(serial, id)| Self::new(&serial, id)).transpose()
    }
    pub fn load(db: &StateDb, layout: &StorageLayout, profile: &str) -> Result<Self, PackageError> {
        if let Some(user) = Self::binding(db, profile)? {
            return Ok(user);
        }
        // Legacy serial-only configuration was only safe for a single owner.
        if profile == "default"
            && !db
                .conn()
                .query_row("SELECT EXISTS(SELECT 1 FROM android_users)", [], |r| {
                    r.get::<_, bool>(0)
                })?
        {
            if let Ok(serial) = fs::read_to_string(layout.profile_dir(profile)?.join("adb-serial"))
            {
                return Self::new(&serial, 0);
            }
        }
        Err(PackageError::Guest(
            "Choose an Android user in Profiles first.".into(),
        ))
    }
    pub fn bind(&self, db: &StateDb, profile: &str) -> Result<(), PackageError> {
        Self::new(&self.serial, self.id)?;
        let tx = db.conn().unchecked_transaction()?;
        if let Some(previous) = Self::binding(db, profile)? {
            if previous == *self {
                return Ok(());
            }
            // A changed guest identity must never inherit another user's grants.
            tx.execute("DELETE FROM shared_apps WHERE profile_id=?1 OR package_name IN (SELECT package_name FROM applications WHERE profile_id=?1)",[profile])?;
        }
        tx.execute("INSERT INTO android_users(profile_id,serial,user_id) VALUES (?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET serial=excluded.serial,user_id=excluded.user_id",rusqlite::params![profile,self.serial,self.id]).map_err(|e|match e{
            rusqlite::Error::SqliteFailure(ref err,_) if err.extended_code==rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE=>PackageError::DependencyOrCollision("Android user already assigned to another profile".into()),
            _=>e.into()
        })?;
        tx.commit()?;
        Ok(())
    }
    pub fn open_accounts(&self, action: AccountAction) -> Result<(), PackageError> {
        let serial = check_guest(self)?;
        let user = self.id.to_string();
        let mut args = vec!["am", "start", "-W", "--user", &user, "-a"];
        match action {
            AccountAction::Manage => args.push("android.settings.SYNC_SETTINGS"),
            AccountAction::AddGoogle => args.extend([
                "android.settings.ADD_ACCOUNT_SETTINGS",
                "--esa",
                "account_types",
                "com.google",
            ]),
        }
        let result = shell(&serial, &args)?;
        if !result.lines().any(|s| s.trim() == "Status: ok")
            || result.lines().any(|s| s.trim_start().starts_with("Error:"))
        {
            return Err(PackageError::Guest(
                "Android did not confirm the account settings screen".into(),
            ));
        }
        Ok(())
    }
}

impl PackageManager {
    pub fn is_shared(
        &self,
        db: &StateDb,
        package: &str,
        profile: &str,
    ) -> Result<bool, PackageError> {
        Ok(db.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM shared_apps WHERE package_name=?1 AND profile_id=?2)",
            [package, profile],
            |r| r.get(0),
        )?)
    }
    pub fn share_app(
        &self,
        db: &StateDb,
        owner: &str,
        package: &str,
        target: &str,
        grant: bool,
    ) -> Result<(), PackageError> {
        let tx = db.conn().unchecked_transaction()?;
        if owner == target
            || !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM applications WHERE package_name=?1 AND profile_id=?2)",
                [package, owner],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(PackageError::PolicyViolation(
                "only the package owner can share it with another profile".into(),
            ));
        }
        if grant {
            if AndroidUser::binding(db, owner)?.is_none()
                || AndroidUser::binding(db, target)?.is_none()
            {
                return Err(PackageError::Validation(
                    "Bind both profiles to distinct Android users first.".into(),
                ));
            }
            tx.execute("INSERT INTO shared_apps(package_name,profile_id) VALUES (?1,?2) ON CONFLICT DO NOTHING",[package,target])?;
        } else {
            tx.execute(
                "DELETE FROM shared_apps WHERE package_name=?1 AND profile_id=?2",
                [package, target],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    #[test]
    fn shares_only_package_and_revokes_when_android_user_changes() {
        use application_storage::{
            app_storage::AppStorageStore,
            profile::{ProfileKind, ProfileManager},
        };
        let tmp = tempfile::tempdir().unwrap();
        let layout = StorageLayout::new(tmp.path());
        layout.ensure_initialized().unwrap();
        let mut db = StateDb::open_in_memory().unwrap();
        let mut profiles = ProfileManager::new(&mut db, &layout);
        profiles.ensure_default_profile().unwrap();
        profiles
            .create_profile("alt", "Second", ProfileKind::Custom, false)
            .unwrap();
        let pm = PackageManager::new();
        AppStorageStore::new(&db, &layout)
            .upsert_application("org.demo", "1", 1, "base.apk", "cert", "default", "unknown")
            .unwrap();
        let first = AndroidUser::new("guest", 0).unwrap();
        first.bind(&db, "default").unwrap();
        assert!(first.bind(&db, "alt").is_err());
        assert!(pm
            .share_app(&db, "default", "org.demo", "alt", true)
            .is_err());
        AndroidUser::new("guest", 10)
            .unwrap()
            .bind(&db, "alt")
            .unwrap();
        pm.share_app(&db, "default", "org.demo", "alt", true)
            .unwrap();
        assert_eq!(
            pm.list_apps(&db, &layout, Some("alt")).unwrap()[0].profile_id,
            "default"
        );
        assert!(pm.uninstall_app(&db, &layout, "alt", "org.demo").is_err());
        assert!(pm
            .share_app(&db, "alt", "org.demo", "default", true)
            .is_err());
        assert!(first.bind(&db, "alt").is_err());
        assert!(pm.is_shared(&db, "org.demo", "alt").unwrap());
        AndroidUser::new("guest", 11)
            .unwrap()
            .bind(&db, "alt")
            .unwrap();
        assert!(pm.list_apps(&db, &layout, Some("alt")).unwrap().is_empty());
        assert_eq!(
            pm.list_apps(&db, &layout, Some("default")).unwrap().len(),
            1
        );
    }
}

impl PackageManager {
    fn checked_local(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package: &str,
    ) -> Result<(AndroidUser, Vec<String>), PackageError> {
        let app = self.get_app(db, layout, package)?.ok_or_else(|| {
            PackageError::Validation(format!("package '{package}' is not installed"))
        })?;
        if app.profile_id != profile && !self.is_shared(db, package, profile)? {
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
        let target = AndroidUser::load(db, layout, profile)?;
        check_guest(&target)?;
        let dir = layout.app_dir(package)?.join("apk");
        let mut local = Vec::new();
        for item in fs::read_dir(&dir)? {
            let path = item?.path();
            if !path.extension().is_some_and(|ext| ext == "apk") {
                continue;
            }
            let bytes = fs::read(path)?;
            let parsed = crate::parse_apk_bytes(&bytes)?;
            if parsed.package_name != package
                || parsed.sig_sha256 != app.sig_sha256
                || parsed.version_code != app.version_code
            {
                return Err(PackageError::PolicyViolation(
                    "local APK identity changed".into(),
                ));
            }
            local.push(translation_cache::sha256_hex(&bytes));
        }
        if local.is_empty() || !dir.join("base.apk").is_file() {
            return Err(PackageError::Guest(
                "import the base APK and installed splits individually before launch".into(),
            ));
        }

        Ok((target, local))
    }

    /// Ask PMS to expose an existing guest package to a second user.
    /// Never copies user data or installs new code on the guest.
    pub fn enable_shared(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package: &str,
    ) -> Result<(), PackageError> {
        let tx = db.conn().unchecked_transaction()?;
        if !self.is_shared(db, package, profile)? {
            return Err(PackageError::PolicyViolation(
                "Choose a shared application first.".into(),
            ));
        }
        let app = self
            .get_app(db, layout, package)?
            .ok_or_else(|| PackageError::Validation("Missing package".into()))?;
        let owner = AndroidUser::load(db, layout, &app.profile_id)?;
        let (target, mut local) = self.checked_local(db, layout, profile, package)?;
        if owner.serial != target.serial || owner.id == target.id {
            return Err(PackageError::PolicyViolation(
                "Reusing installed code requires two users on the same guest.".into(),
            ));
        }
        verify_guest_apks(&owner, package, &mut local)?;
        let result = shell(
            &target.serial,
            &[
                "cmd",
                "package",
                "install-existing",
                "--user",
                &target.id.to_string(),
                package,
            ],
        )?;
        if result.contains("Error") || result.contains("Failure") {
            return Err(PackageError::Guest(
                "Android refused to enable this package".into(),
            ));
        }
        verify_guest_apks(&target, package, &mut local)?;
        tx.commit()?;
        Ok(())
    }
}

fn verify_guest_apks(
    target: &AndroidUser,
    package: &str,
    local: &mut [String],
) -> Result<(), PackageError> {
    let serial = &target.serial;
    let user = target.id.to_string();
    let paths = shell(serial, &["pm", "path", "--user", &user, package])?;
    let mut remote = Vec::new();
    for line in paths.lines() {
        let path = line
            .trim()
            .strip_prefix("package:/")
            .filter(|p| {
                p.ends_with(".apk")
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/.-_~=+".contains(&b))
            })
            .ok_or_else(|| PackageError::Guest("invalid Android package path".into()))?;
        let hash = shell(serial, &["sha256sum", &format!("/{path}")])?;
        remote.push(
            hash.split_whitespace()
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase(),
        );
    }
    local.sort();
    remote.sort();
    if local != remote.as_slice() {
        return Err(PackageError::Guest("Android APKs differ from the signed local package. Check the installed version and splits.".into()));
    }
    Ok(())
}
