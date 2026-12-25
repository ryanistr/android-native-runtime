//! Package visibility is local metadata. An external device cannot satisfy a launch.
use crate::{PackageError, PackageManager};
use application_storage::{db::StateDb, layout::StorageLayout};
use runtime_core::guest::display::{
    spawn_presenter, start_display_for_window, DisplayError, DisplaySession, DEFAULT_HEIGHT,
    DEFAULT_WIDTH,
};

fn display_error(error: DisplayError) -> PackageError {
    match error {
        DisplayError::Io(error) => PackageError::Guest(error.to_string()),
        other => PackageError::Guest(other.to_string()),
    }
}

impl PackageManager {
    pub fn launch_app(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package: &str,
    ) -> Result<String, PackageError> {
        self.launch_app_window(db, layout, profile, package)
            .map(|session| session.activity)
    }

    pub fn launch_app_window(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package: &str,
    ) -> Result<DisplaySession, PackageError> {
        let record = self
            .get_app(db, layout, package)?
            .ok_or_else(|| PackageError::Validation("Package has not been imported.".into()))?;
        if record.profile_id != profile && !self.is_shared(db, package, profile)? {
            return Err(PackageError::PolicyViolation(
                "Package belongs to another profile.".into(),
            ));
        }
        let runtime = layout.runtime_dir();
        let status = runtime_core::guest::request(&runtime, false)
            .map_err(|error| PackageError::Guest(format!("Android guest status failed: {error}")))?
            .ok_or_else(|| PackageError::Guest("Android guest is unavailable.".into()))?;
        if !status.ready {
            return Err(PackageError::Guest("Android guest is not ready.".into()));
        }
        if status.profile != profile {
            return Err(PackageError::PolicyViolation(
                "Active Android guest belongs to another profile.".into(),
            ));
        }
        let session = start_display_for_window(&runtime, package, DEFAULT_WIDTH, DEFAULT_HEIGHT)
            .map_err(display_error)?;
        if let Err(error) = spawn_presenter(&runtime, &session, false) {
            if let Err(stop) = runtime_core::guest::display::stop_display(&runtime, &session.session) {
                eprintln!("failed to stop display session {}: {stop}", session.session);
            }
            return Err(PackageError::Io(error));
        }
        Ok(session)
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
            "SELECT EXISTS(SELECT 1 FROM library_shares WHERE package_name=?1 AND profile_id=?2)",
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
            tx.execute("INSERT INTO library_shares(package_name,profile_id) VALUES (?1,?2) ON CONFLICT DO NOTHING",[package,target])?;
        } else {
            tx.execute(
                "DELETE FROM library_shares WHERE package_name=?1 AND profile_id=?2",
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
    fn owner_controls_library_access_and_profile_deletion_revokes_it() {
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
        assert!(pm.list_apps(&db, &layout, Some("alt")).unwrap().is_empty());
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
        pm.share_app(&db, "default", "org.demo", "alt", false)
            .unwrap();
        assert!(pm.list_apps(&db, &layout, Some("alt")).unwrap().is_empty());
        pm.share_app(&db, "default", "org.demo", "alt", true)
            .unwrap();
        ProfileManager::new(&mut db, &layout)
            .delete_profile("alt")
            .unwrap();
        assert!(!pm.is_shared(&db, "org.demo", "alt").unwrap());
    }
}
