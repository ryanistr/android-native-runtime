use crate::{app::LauncherApp, state::LauncherState};
use runtime_core::guest::{self, Status};
use std::{
    process::Command,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Probe = JoinHandle<Result<Option<Status>, String>>;

#[derive(Default)]
pub(crate) struct Monitor {
    pub(crate) last: Option<Status>,
    worker: Option<Probe>,
    restart_from: Option<String>,
    next: Option<Instant>,
}

impl Monitor {
    pub(crate) fn restarting(&self) -> bool {
        self.restart_from.is_some()
    }
}

impl LauncherState {
    pub fn live_root_enabled(&self) -> bool {
        self.android
            .last
            .as_ref()
            .is_some_and(|s| s.ready && s.rooted && s.profile == self.active_profile_id())
    }

    pub fn request_root_restart(&mut self, enabled: bool) -> Result<(), String> {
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
        let binary = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("anr");
        let data = self.layout.root_dir().to_owned();
        self.set_status(false, format!("Restarting Android for {profile}…"));
        self.android.restart_from = Some(from);
        self.android.last = None;
        self.android.worker = Some(thread::spawn(move || {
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
        }));
        Ok(())
    }

    fn update_android(&mut self) -> Result<(), String> {
        if self
            .android
            .worker
            .as_ref()
            .is_some_and(|w| w.is_finished())
        {
            let from = self.android.restart_from.take();
            let worker = self.android.worker.take().unwrap();
            self.android.next = Some(Instant::now() + Duration::from_secs(3));
            self.android.last = None;
            let result = worker.join().map_err(|_| "Android worker stopped")?;
            if let Some(from) = from {
                let live = result?.ok_or("Android stopped during restart")?;
                if self.active_profile_id() == from {
                    self.switch_profile(&live.profile)
                        .map_err(|e| e.to_string())?;
                    self.root_cfg.pending_restart = false;
                    self.root_cfg
                        .save(&self.root_cfg_path)
                        .map_err(|e| e.to_string())?;
                    self.set_status(
                        false,
                        format!(
                            "Android root service: {}",
                            if live.rooted { "running" } else { "stopped" }
                        ),
                    );
                }
                self.android.last = Some(live);
            } else {
                self.android.last = result.ok().flatten();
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
        if let Err(error) = self.state.update_android() {
            self.state.set_status(true, error);
        }
        ctx.request_repaint_after(Duration::from_millis(
            if self.state.android.worker.is_some() {
                250
            } else {
                3000
            },
        ));
    }
}
