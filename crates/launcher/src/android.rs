use crate::{app::LauncherApp, state::LauncherState};
use runtime_core::guest::{self, Status};
use std::{
    path::PathBuf,
    process::Command,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Probe = JoinHandle<Result<Option<Status>, String>>;
type Starter = JoinHandle<Result<(), String>>;

struct Restart {
    from: String,
    worker: JoinHandle<Result<Option<Status>, String>>,
}

#[derive(Default)]
pub(crate) struct Monitor {
    pub(crate) last: Option<Status>,
    worker: Option<Probe>,
    starter: Option<Starter>,
    restart: Option<Restart>,
    start_attempted: bool,
    next: Option<Instant>,
}

impl Monitor {
    pub(crate) fn restarting(&self) -> bool {
        self.restart.is_some()
    }

    pub(crate) fn booting(&self) -> bool {
        self.starter.is_some()
            || self.restarting()
            || self.last.as_ref().is_some_and(|status| !status.ready)
    }
}

impl LauncherState {
    fn anr_binary() -> Result<PathBuf, String> {
        std::env::current_exe()
            .map_err(|e| e.to_string())
            .map(|exe| exe.with_file_name("anr"))
    }

    fn start_android(&mut self) -> Result<(), String> {
        self.android.start_attempted = true;
        let binary = Self::anr_binary()?;
        let data = self.layout.root_dir().to_owned();
        self.android.starter = Some(thread::spawn(move || {
            let output = Command::new(binary)
                .env("ANR_DATA_DIR", data)
                .args(["runtime", "start"])
                .output()
                .map_err(|e| e.to_string())?;
            if output.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            Err(stderr
                .trim()
                .lines()
                .last()
                .unwrap_or(stdout.trim())
                .to_owned())
        }));
        Ok(())
    }
    pub fn live_root_enabled(&self) -> bool {
        self.android
            .last
            .as_ref()
            .is_some_and(|s| s.ready && s.rooted && s.profile == self.active_profile_id())
    }

    pub fn request_root_restart(&mut self, enabled: bool) -> Result<(), String> {
        if self.task.is_some() {
            return Err("Wait for the current app operation to finish".into());
        }
        if self.android.restarting() {
            return Err("Android restart in progress".into());
        }
        let from = self.active_profile_id().to_owned();
        let profile = if enabled && from == "default" {
            "rooted".to_string()
        } else {
            from.clone()
        };
        let runtime = self.layout.runtime_dir();
        if !runtime.join("images/active.json").is_file() {
            return Err("No ANR image provisioned. Root state unchanged.".into());
        }
        let binary = Self::anr_binary()?;
        let data = self.layout.root_dir().to_owned();
        self.set_status(false, format!("Restarting Android for {profile}…"));
        self.android.last = None;
        self.android.restart = Some(Restart {
            from,
            worker: thread::spawn(move || {
            let result = Command::new(binary)
                .env("ANR_DATA_DIR", data)
                .args([
                    "runtime",
                    "restart",
                    &profile,
                    if enabled { "on" } else { "off" },
                ])
                .output()
                .map_err(|e| e.to_string())?;
            if !result.status.success() {
                return Err(String::from_utf8_lossy(&result.stderr).trim().to_owned());
            }
            let live = guest::request(&runtime, false).map_err(|e| e.to_string())?;
            if !live
                .as_ref()
                .is_some_and(|s| s.ready && s.profile == profile && s.rooted == enabled)
            {
                return Err("Android did not confirm the requested root service state".into());
            }
            Ok(live)
            }),
        });
        Ok(())
    }

    pub fn retry_android_start(&mut self) {
        if self.active_image.is_none() {
            self.set_status(true, "No active runtime image to boot");
            return;
        }
        self.android.start_attempted = false;
        self.android.next = Some(Instant::now());
        self.set_status(false, "Preparing Android runtime image…");
    }

    pub(crate) fn nudge_android_start(&mut self) {
        if self.android.last.is_some() || self.android.restarting() {
            return;
        }
        self.android.start_attempted = false;
        self.android.next = Some(Instant::now());
    }

    fn update_android(&mut self, auto_start: bool) -> Result<(), String> {
        if self
            .android
            .starter
            .as_ref()
            .is_some_and(|s| s.is_finished())
        {
            let starter = self.android.starter.take().unwrap();
            self.android.next = Some(Instant::now());
            starter.join().map_err(|_| "Android start worker stopped")??;
        }
        if self
            .android
            .restart
            .as_ref()
            .is_some_and(|r| r.worker.is_finished())
        {
            let Restart { from, worker } = self.android.restart.take().unwrap();
            self.android.next = Some(Instant::now());
            let result = worker.join().map_err(|_| "Android restart worker stopped")?;
            let live = result?.ok_or("Android stopped during restart")?;
            if self.active_profile_id() == from {
                self.switch_profile(&live.profile)
                    .map_err(|e| e.to_string())?;
                self.root_cfg.pending_restart = false;
                self.root_cfg
                    .save(&self.root_cfg_path)
                    .map_err(|e| e.to_string())?;
            }
            self.set_status(
                false,
                format!(
                    "Android root service: {}",
                    if live.rooted { "running" } else { "stopped" }
                ),
            );
            self.android.last = Some(live);
        }
        if self
            .android
            .worker
            .as_ref()
            .is_some_and(|w| w.is_finished())
        {
            let worker = self.android.worker.take().unwrap();
            self.android.next = Some(Instant::now() + Duration::from_secs(3));
            match worker.join().map_err(|_| "Android worker stopped")? {
                Ok(status) => {
                    let absent = status.is_none();
                    self.android.last = status;
                    if absent
                        && auto_start
                        && !self.android.start_attempted
                        && !self.android.restarting()
                        && self.active_image.is_some()
                    {
                        self.start_android()?;
                    }
                }
                Err(error) => self.set_status(true, format!("Android status failed: {error}")),
            }
        }
        if self.android.worker.is_none() && self.android.next.is_none_or(|t| Instant::now() >= t) {
            let runtime = self.layout.runtime_dir();
            self.android.worker = Some(thread::spawn(move || {
                guest::request(&runtime, false).map_err(|e| e.to_string())
            }));
        }
        Ok(())
    }
}

impl LauncherApp {
    pub(crate) fn poll_android(&mut self, ctx: &eframe::egui::Context) {
        if let Err(error) = self.state.update_android(!self.smoke.enabled) {
            self.state.set_status(true, error);
        }
        ctx.request_repaint_after(Duration::from_millis(
            if self.state.android.worker.is_some()
                || self.state.android.starter.is_some()
                || self.state.android.restarting()
            {
                250
            } else {
                3000
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(ready: bool) -> Status {
        Status {
            module_ids: Vec::new(),
            generation: String::new(),
            profile: "default".into(),
            rooted: false,
            init_pid: 0,
            ready,
            network_validated: false,
            window_open: false,
        }
    }

    #[test]
    fn booting_tracks_starter_restart_and_unready_guest() {
        let mut monitor = Monitor::default();
        assert!(!monitor.booting());
        monitor.starter = Some(thread::spawn(|| Ok(())));
        assert!(monitor.booting());
        monitor.starter.take().unwrap().join().unwrap().unwrap();
        monitor.last = Some(status(false));
        assert!(monitor.booting());
        monitor.last = Some(status(true));
        assert!(!monitor.booting());
        monitor.restart = Some(Restart {
            from: "default".into(),
            worker: thread::spawn(|| Ok(None)),
        });
        assert!(monitor.booting());
        assert!(monitor.restarting());
        monitor.restart.take().unwrap().worker.join().unwrap().unwrap();
        monitor.restart = None;
        assert!(!monitor.restarting());
        assert!(!monitor.booting());
    }
}
