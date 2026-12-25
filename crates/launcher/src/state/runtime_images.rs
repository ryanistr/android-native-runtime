use super::LauncherState;
use application_storage::images;
use application_storage::layout::StorageLayout;
use eframe::egui::Context;
use runtime_core::guest::Provision;
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

pub const DEFAULT_RELEASE_URL: &str =
    "https://github.com/ryanistr/android-native-runtime/releases/latest/download";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageGeneration {
    pub id: String,
    pub last_good: bool,
    pub has_system: bool,
    pub has_vendor: bool,
    pub size_bytes: u64,
}

pub(crate) struct ImageJob {
    pub label: String,
    pub progress: Arc<Mutex<String>>,
    worker: JoinHandle<Result<String, String>>,
}

fn short_id(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

fn prefs_path(layout: &StorageLayout) -> PathBuf {
    layout.runtime_dir().join("image_prefs.json")
}

fn read_prefs(layout: &StorageLayout) -> bool {
    let Ok(raw) = fs::read(prefs_path(layout)) else {
        return true;
    };
    serde_json::from_slice::<serde_json::Value>(&raw)
        .ok()
        .and_then(|value| value.get("auto_load").and_then(|v| v.as_bool()))
        .unwrap_or(true)
}

impl LauncherState {
    pub(crate) fn poll_image_job(&mut self, ctx: &Context) {
        let Some(job) = &self.image_job else {
            return;
        };
        if !job.worker.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(150));
            return;
        }
        let Some(job) = self.image_job.take() else {
            return;
        };
        let result = job
            .worker
            .join()
            .unwrap_or_else(|_| Err("Image worker stopped".into()));
        self.refresh_images();
        match result {
            Ok(message) => {
                self.set_status(false, message);
                if self.active_image.is_some() {
                    self.nudge_android_start();
                }
            }
            Err(error) => self.set_status(true, error),
        }
    }

    pub fn image_job_label(&self) -> Option<String> {
        self.image_job.as_ref().map(|job| job.label.clone())
    }

    pub fn image_progress(&self) -> Option<String> {
        self.image_job.as_ref().map(|job| {
            job.progress
                .lock()
                .map(|text| text.clone())
                .unwrap_or_default()
        })
    }

    pub fn refresh_images(&mut self) {
        let runtime = self.layout.runtime_dir();
        let root = runtime.join("images");
        let active = images::read_active(&root)
            .ok()
            .flatten()
            .filter(|pointer| root.join(&pointer.id).join("manifest.json").is_file());
        let last_good = images::read_last_good(&root).ok().flatten();
        let mut ids = images::generations(&root).unwrap_or_default();
        ids.sort_by_key(|id| {
            std::cmp::Reverse(
                fs::metadata(root.join(id))
                    .and_then(|meta| meta.modified())
                    .ok(),
            )
        });
        self.images = ids
            .into_iter()
            .map(|id| {
                let dir = root.join(&id);
                let size_bytes = fs::metadata(dir.join("system.img"))
                    .map(|meta| meta.len())
                    .unwrap_or(0)
                    .saturating_add(
                        fs::metadata(dir.join("vendor.img"))
                            .map(|meta| meta.len())
                            .unwrap_or(0),
                    );
                ImageGeneration {
                    last_good: last_good.as_ref().is_some_and(|p| p.id == id),
                    has_system: dir.join("system.img").is_file(),
                    has_vendor: dir.join("vendor.img").is_file(),
                    id,
                    size_bytes,
                }
            })
            .collect();
        self.active_image_healthy = active.as_ref().is_some_and(|p| p.activated);
        self.active_image = active.map(|p| p.id);
        self.active_image_mounted = self.active_image.as_ref().is_some_and(|id| {
            fs::read(runtime.join("provision.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Provision>(&bytes).ok())
                .is_some_and(|provision| provision.validate(&root.join(id)).is_ok())
        });
        self.last_good_image = last_good.map(|p| p.id);
    }

    pub fn load_image_prefs(&mut self) {
        self.image_auto_load = read_prefs(&self.layout);
    }

    pub fn save_image_auto_load(&mut self) {
        let path = prefs_path(&self.layout);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let data = serde_json::json!({ "auto_load": self.image_auto_load });
        if let Err(error) = fs::write(&path, data.to_string()) {
            self.set_status(true, format!("image preferences: {error}"));
        }
    }

    /// Activates the newest verifiable staged generation when no active pointer
    /// exists and automatic image loading is enabled.
    pub fn auto_select_image(&mut self) {
        if !self.image_auto_load || self.active_image.is_some() {
            return;
        }
        let root = self.layout.runtime_dir().join("images");
        let mut ids = images::generations(&root).unwrap_or_default();
        ids.sort_by_key(|id| {
            std::cmp::Reverse(
                fs::metadata(root.join(id))
                    .and_then(|meta| meta.modified())
                    .ok(),
            )
        });
        for id in ids {
            if let Ok(pointer) = images::set_active(&root, &id) {
                self.refresh_images();
                self.set_status(false, format!("Activated runtime image {}", short_id(&pointer.id)));
                return;
            }
        }
    }

    pub fn image_activate(&mut self, id: &str) {
        let root = self.layout.runtime_dir().join("images");
        match images::set_active(&root, id) {
            Ok(pointer) => {
                self.refresh_images();
                let suffix = if self.android.last.is_some() {
                    " (applies on next Android start)"
                } else {
                    ""
                };
                self.set_status(
                    false,
                    format!("Activated runtime image {}{suffix}", short_id(&pointer.id)),
                );
                if self.android.last.is_none() {
                    self.nudge_android_start();
                }
            }
            Err(error) => self.set_status(true, format!("Activate failed: {error}")),
        }
    }

    pub fn image_deactivate(&mut self) {
        let root = self.layout.runtime_dir().join("images");
        match images::deactivate(&root) {
            Ok(()) => {
                self.refresh_images();
                self.set_status(false, "Unloaded the active runtime image");
            }
            Err(error) => self.set_status(true, format!("Unload failed: {error}")),
        }
    }

    pub fn image_delete(&mut self, id: &str) {
        let root = self.layout.runtime_dir().join("images");
        if self.active_image.as_deref() == Some(id)
            || self.last_good_image.as_deref() == Some(id)
        {
            self.set_status(true, "Unload the active/last-good image before deleting it");
            return;
        }
        if self
            .android
            .last
            .as_ref()
            .is_some_and(|status| status.generation == id)
        {
            self.set_status(true, "Stop Android before deleting a running image");
            return;
        }
        let dir = root.join(id);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_dir() => {}
            _ => {
                self.set_status(true, "Image directory is missing or invalid");
                return;
            }
        }
        match fs::remove_dir_all(&dir) {
            Ok(()) => {
                self.confirm_image_delete = None;
                self.refresh_images();
                self.set_status(false, format!("Deleted runtime image {}", short_id(id)));
            }
            Err(error) => self.set_status(true, format!("Delete failed: {error}")),
        }
    }

    pub fn start_fetch_release_images(&mut self) {
        let base = self.image_release_url.trim().to_string();
        if base.is_empty() {
            self.set_status(true, "Enter the GitHub release asset URL first");
            return;
        }
        self.start_image_job("Downloading runtime images…", move |layout, progress| {
            let root = layout.runtime_dir().join("images");
            let id = images::fetch_release(&root, &base, |name, bytes| {
                if let Ok(mut text) = progress.lock() {
                    *text = format!("{name}: {:.1} MiB", bytes as f64 / (1024.0 * 1024.0));
                }
            })
            .map_err(|error| format!("Download failed: {error}"))?;
            images::set_active(&root, &id)
                .map_err(|error| format!("Activate failed: {error}"))?;
            Ok(format!("Downloaded and activated runtime image {}", short_id(&id)))
        });
    }

    pub fn start_import_images(&mut self) {
        let source = self.image_import_path.trim().to_string();
        if source.is_empty() {
            self.set_status(true, "Choose or enter an image directory first");
            return;
        }
        self.start_image_job("Importing image directory…", move |layout, progress| {
            if let Ok(mut text) = progress.lock() {
                *text = "Verifying manifest and image hashes…".into();
            }
            let root = layout.runtime_dir().join("images");
            let id = images::import_local(&root, std::path::Path::new(&source))
                .map_err(|error| format!("Import failed: {error}"))?;
            images::set_active(&root, &id)
                .map_err(|error| format!("Activate failed: {error}"))?;
            Ok(format!("Imported and activated runtime image {}", short_id(&id)))
        });
    }

    fn start_image_job(
        &mut self,
        label: &str,
        job: impl FnOnce(StorageLayout, Arc<Mutex<String>>) -> Result<String, String> + Send + 'static,
    ) {
        if self.image_job.is_some() {
            return;
        }
        let layout = self.layout.clone();
        let progress = Arc::new(Mutex::new("Starting…".to_string()));
        let progress_worker = progress.clone();
        self.status_banner = None;
        self.image_job = Some(ImageJob {
            label: label.to_string(),
            progress,
            worker: thread::spawn(move || job(layout, progress_worker)),
        });
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::NavTab;
    use std::sync::atomic::{AtomicU8, Ordering};

    static SALT: AtomicU8 = AtomicU8::new(1);

    fn make_image_source(src: &std::path::Path) {
        let salt = SALT.fetch_add(1, Ordering::SeqCst);
        let mut buf = vec![salt; 4096];
        buf[1028..1032].copy_from_slice(&1u32.to_le_bytes());
        buf[1048..1052].copy_from_slice(&0u32.to_le_bytes());
        buf[1080..1082].copy_from_slice(&[0x53, 0xef]);
        fs::write(src.join("system.img"), &buf).unwrap();
        let sys = sha256(&buf);
        buf[0] = salt.wrapping_add(9);
        fs::write(src.join("vendor.img"), &buf).unwrap();
        let ven = sha256(&buf);
        let manifest = serde_json::to_vec(&serde_json::json!({
            "format": 1,
            "arch": "x86_64",
            "system_sha256": sys,
            "vendor_sha256": ven,
        }))
        .unwrap();
        fs::write(src.join("manifest.json"), manifest).unwrap();
    }

    fn sha256(data: &[u8]) -> String {
        // Reuse the translation cache's SHA-256 helper to avoid a new dev dependency.
        translation_cache::sha256_hex(data)
    }

    #[test]
    fn empty_layout_opens_on_images_tab_and_staged_pair_auto_activates() {
        let dir = tempfile::tempdir().unwrap();
        let layout = StorageLayout::new(dir.path().join("data"));
        let state = LauncherState::open_with_layout(layout.clone()).unwrap();
        assert_eq!(state.active_tab, NavTab::Images);
        assert!(state.active_image.is_none());

        let src = dir.path().join("source");
        fs::create_dir_all(&src).unwrap();
        make_image_source(&src);
        let root = layout.runtime_dir().join("images");
        let id = images::import_local(&root, &src).unwrap();

        let state = LauncherState::open_with_layout(layout).unwrap();
        assert_eq!(state.active_image.as_deref(), Some(id.as_str()));
        assert_eq!(state.active_tab, NavTab::Apps);
        assert_eq!(state.images.len(), 1);
        assert_eq!(state.images[0].id, id);
    }

    #[test]
    fn auto_load_preference_and_unload_control_activation() {
        let dir = tempfile::tempdir().unwrap();
        let layout = StorageLayout::new(dir.path().join("data"));
        let src = dir.path().join("source");
        fs::create_dir_all(&src).unwrap();
        make_image_source(&src);
        let root = layout.runtime_dir().join("images");
        let id = images::import_local(&root, &src).unwrap();
        let mut state = LauncherState::open_with_layout(layout.clone()).unwrap();
        assert_eq!(state.active_image.as_deref(), Some(id.as_str()));
        state.image_deactivate();
        assert!(state.active_image.is_none());
        state.image_auto_load = false;
        state.save_image_auto_load();
        let state = LauncherState::open_with_layout(layout).unwrap();
        assert!(state.active_image.is_none());
        assert_eq!(state.active_tab, NavTab::Images);
    }
}
