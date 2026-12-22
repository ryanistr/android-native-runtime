use crate::state::LauncherState;
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    let runtime = state.layout.runtime_dir();
    let profile = state.active_profile_id().to_owned();
    state.play.ui(ui, runtime, &profile);
}
