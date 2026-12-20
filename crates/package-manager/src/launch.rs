//! Package visibility is local metadata. An external device cannot satisfy a launch.
use crate::{PackageError, PackageManager};
use application_storage::{db::StateDb, layout::StorageLayout};

impl PackageManager {
    pub fn launch_app(
        &self,
        db: &StateDb,
        layout: &StorageLayout,
        profile: &str,
        package: &str,
    ) -> Result<String, PackageError> {
        let record = self
            .get_app(db, layout, package)?
            .ok_or_else(|| PackageError::Validation("Package has not been imported.".into()))?;
        if record.profile_id != profile && !self.is_shared(db, package, profile)? {
            return Err(PackageError::PolicyViolation(
                "Package belongs to another profile.".into(),
            ));
        }
        Err(PackageError::Guest(
            application_storage::images::BOOT_BLOCKER.into(),
        ))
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
