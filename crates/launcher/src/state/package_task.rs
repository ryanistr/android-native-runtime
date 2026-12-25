use super::{LauncherError, LauncherState, PackageManager, StateDb, StorageLayout};
use application_storage::app_storage::AppStorageStore;
use eframe::egui::Context;
use package_manager::{sync_pms_library, PmsSyncReport, PmsSyncSource};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    thread,
    time::Duration,
};

fn warn_skip_once(package: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if seen.insert(package.to_string()) {
        eprintln!(
            "pms sync skipped {package}: host record has a different signing certificate"
        );
    }
}

#[derive(Clone, PartialEq)]
pub(crate) enum PackageAction {
    Import,
    Update,
    Scan,
    Refresh,
    Launch(String),
}

/// Queries the running guest's Package Manager when it matches the profile;
/// falls back to the local APK inventory when Android is unavailable.
pub(crate) fn sync_pms_live(
    db: &StateDb,
    layout: &StorageLayout,
    profile: &str,
) -> Result<PmsSyncReport, LauncherError> {
    let status = runtime_core::guest::request(&layout.runtime_dir(), false)
        .ok()
        .flatten();
    if let Some(status) = status.filter(|s| s.ready && s.profile == profile) {
        let entries = crate::guest_packages::query(status.init_pid)
            .map_err(LauncherError::Validation)?;
        let storage = AppStorageStore::new(db, layout);
        let mut compatible = Vec::with_capacity(entries.len());
        for entry in entries {
            match storage.get_application(&entry.package_name)? {
                Some(existing)
                    if existing.profile_id == profile
                        && existing.sig_sha256 != entry.sig_sha256 =>
                {
                    warn_skip_once(&entry.package_name);
                }
                _ => compatible.push(entry),
            }
        }
        return Ok(sync_pms_library(db, layout, profile, Some(&compatible))?);
    }
    Ok(sync_pms_library(db, layout, profile, None)?)
}

pub(super) fn sync_message(report: &PmsSyncReport) -> String {
    let prefix = match report.source {
        PmsSyncSource::AndroidPms => "Android packages synced",
        PmsSyncSource::LocalApkFallback => "Local scan complete",
    };
    format!(
        "{prefix} · +{} added, {} updated, {} total",
        report.added.len(),
        report.updated.len(),
        report.synced_count
    )
}

impl PackageAction {
    pub(super) fn run(
        &self,
        db: &mut StateDb,
        layout: &StorageLayout,
        profile: &str,
        paths: &[PathBuf],
    ) -> Result<String, LauncherError> {
        let pm = PackageManager::new();
        if matches!(self, Self::Import | Self::Update) && paths.is_empty() {
            return Err(LauncherError::Validation("no APK path provided".into()));
        }
        let refs: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
        Ok(match self {
            Self::Launch(pkg) => {
                let session = pm.launch_app_window(db, layout, profile, pkg)?;
                format!(
                    "Android confirmed activity '{}' on display {}",
                    session.activity, session.display
                )
            }
            Self::Import => {
                let app = pm.install_app(db, layout, profile, &refs)?.record;
                format!(
                    "Imported '{}' v{} ({})",
                    app.package_name, app.version_name, app.abi
                )
            }
            Self::Update => {
                let res = pm.update_app(db, layout, profile, &refs)?;
                format!(
                    "Updated '{}' ({} -> {}, cache_invalidated={})",
                    res.record.package_name,
                    res.previous_version_code,
                    res.record.version_code,
                    res.cache_invalidated
                )
            }
            Self::Scan => {
                let report = sync_pms_library(db, layout, profile, None)?;
                sync_message(&report)
            }
            Self::Refresh => {
                let report = sync_pms_live(db, layout, profile)?;
                sync_message(&report)
            }
        })
    }
}

pub(crate) struct PackageTask {
    pub action: PackageAction,
    profile: String,
    worker: thread::JoinHandle<Result<String, String>>,
}

impl LauncherState {
    pub(crate) fn start_package(&mut self, action: PackageAction, paths: Vec<PathBuf>) {
        if self.task.is_some() {
            return;
        }
        let layout = self.layout.clone();
        let profile = self.active_profile_id().to_owned();
        let job = action.clone();
        let owner = profile.clone();
        self.status_banner = None;
        self.task = Some(PackageTask {
            action,
            profile,
            worker: thread::spawn(move || {
                let mut db = StateDb::open(&layout.state_db_path()).map_err(|e| e.to_string())?;
                job.run(&mut db, &layout, &owner, &paths)
                    .map_err(|e| e.to_string())
            }),
        });
    }

    /// Polls the Android Package Manager periodically while the active guest is
    /// ready so Play Store installs appear in the app list without a manual scan.
    pub(crate) fn poll_pms_sync(&mut self, ctx: &Context) {
        if self
            .pms_worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            let worker = self.pms_worker.take().unwrap();
            let profile = std::mem::take(&mut self.pms_worker_profile);
            match worker.join() {
                Ok(Ok(report)) => {
                    if (!report.added.is_empty() || !report.updated.is_empty())
                        && self.active_profile_id() == profile
                    {
                        match self.refresh_all() {
                            Ok(()) => ctx.request_repaint(),
                            Err(error) => eprintln!("app list refresh: {error}"),
                        }
                    }
                }
                Ok(Err(error)) => eprintln!("Android package sync: {error}"),
                Err(_) => eprintln!("Android package sync worker stopped"),
            }
            self.pms_next = std::time::Instant::now() + Duration::from_secs(2);
        }
        if self.pms_worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        let active_pid = self
            .android
            .last
            .as_ref()
            .filter(|status| status.ready && status.profile == self.active_profile_id())
            .map(|status| status.init_pid);
        if active_pid != self.artwork_guest_pid {
            self.artwork_guest_pid = active_pid;
            if let Some(pid) = active_pid {
                if !self.apps.is_empty() {
                    let root = Some(PathBuf::from(format!("/proc/{pid}/root")));
                    self.artwork.refresh(&self.apps, root);
                }
            }
        }
        let ready = active_pid.is_some();
        if ready
            && self.task.is_none()
            && std::time::Instant::now() >= self.pms_next
        {
            let layout = self.layout.clone();
            let profile = self.active_profile_id().to_owned();
            let worker_profile = profile.clone();
            self.pms_worker_profile = profile;
            self.pms_worker = Some(thread::spawn(move || {
                let db = StateDb::open(&layout.state_db_path()).map_err(|e| e.to_string())?;
                sync_pms_live(&db, &layout, &worker_profile).map_err(|e| e.to_string())
            }));
            self.pms_next = std::time::Instant::now() + Duration::from_secs(2);
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    pub(crate) fn poll_package(&mut self, ctx: &Context) {
        let Some(task) = &self.task else { return };
        if !task.worker.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(40));
            return;
        }
        let Some(task) = self.task.take() else { return };
        let result = task
            .worker
            .join()
            .unwrap_or_else(|_| Err("Package worker stopped".into()));
        if task.profile != self.active_profile_id() {
            return;
        }
        if !matches!(task.action, PackageAction::Launch(_)) && result.is_ok() {
            if let Err(error) = self.refresh_all() {
                self.set_status(true, error.to_string());
                return;
            }
        }
        match result {
            Ok(message) => self.set_status(false, message),
            Err(error) => self.set_status(true, error),
        }
    }
}

impl Drop for LauncherState {
    fn drop(&mut self) {
        // Let inventory writes finish before the launcher exits.
        if let Some(task) = self.task.take() {
            if !matches!(task.action, PackageAction::Launch(_)) {
                let _ = task.worker.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_package_finishes_with_error_and_releases_controls() {
        let dir = tempfile::tempdir().unwrap();
        let mut state =
            LauncherState::open_with_layout(StorageLayout::new(dir.path().join("data"))).unwrap();
        state.start_package(PackageAction::Launch("org.example.absent".into()), vec![]);
        state.start_package(PackageAction::Scan, vec![]);
        assert!(state.switch_profile("rooted").is_err());
        let ctx = Context::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while state.task.is_some() {
            assert!(std::time::Instant::now() < deadline);
            state.poll_package(&ctx);
            thread::yield_now();
        }
        assert!(
            matches!(state.status_banner.as_ref(), Some((true, msg)) if msg.contains("not been imported"))
        );
        state.switch_profile("rooted").unwrap();
    }
}
