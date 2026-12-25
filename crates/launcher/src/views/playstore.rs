use crate::state::LauncherState;
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    let runtime = state.layout.runtime_dir();
    let profile = state.active_profile_id().to_owned();
    let (ready, init_pid) = match state.android.last.as_ref() {
        Some(status) => (status.ready, status.init_pid),
        None => (false, 0),
    };
    state.play.configure(crate::state::PLAY_STORE_PACKAGE, &[]);
    state.play.note_android(ready, init_pid);
    let (width, height) = state.hw_cfg.display_size();
    let dpi = state.hw_cfg.dpi;
    let fps = state.hw_cfg.fps_limit;
    state
        .play
        .ui(ui, runtime, &profile, ready, (width, height), dpi, fps);
}
