use crate::state::LauncherState;
use crate::theme::{
    self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING,
    WARNING_SOFT,
};
use eframe::egui;
use root_manager::policy_store::RootDecision;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui,"Root access","Manage local policies. Android root status is unavailable until a local runtime is connected.");

    let is_default_profile = state.active_profile_id() == "default";

    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Profile: {}", state.active_profile_id()))
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            if state.root_enabled {
                theme::status_badge(ui, "Policy enabled", WARNING, WARNING_SOFT);
            } else {
                theme::status_badge(ui, "Policy off", SUCCESS, SUCCESS_SOFT);
            }
        });
        ui.add_space(theme::XS);

        if is_default_profile {
            ui.label(
                egui::RichText::new("The default profile stays unrooted. Use a development profile to change this policy.")
                    .color(TEXT_MUTED),
            );
        }

        ui.add_enabled_ui(!is_default_profile, |ui| {
            let mut desired = state.root_enabled;
            if ui
                .checkbox(
                    &mut desired,
                    "Allow requests in the host policy service",
                )
                .changed()
            {
                if let Err(e) = state.set_root_enabled(desired) {
                    state.set_status(true, e.to_string());
                }
            }
        });

        ui.add_space(theme::SM);
        ui.separator();
        ui.add_space(theme::XS);

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Policy service")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            if state.rootsvc_reachable {
                theme::status_badge(ui, "ONLINE", SUCCESS, SUCCESS_SOFT);
            } else {
                theme::status_badge(ui, "Offline", DANGER, DANGER_SOFT);
            }
        });

        ui.add_space(theme::SM);
        let mut default_action = state.root_cfg.default_prompt_action;
        ui.horizontal(|ui| {
            ui.label("Default Prompt Action:");
            egui::ComboBox::from_id_salt("default_prompt_combo")
                .selected_text(default_action.to_string())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut default_action, RootDecision::Deny, "deny");
                    ui.selectable_value(&mut default_action, RootDecision::Prompt, "prompt");
                    ui.selectable_value(&mut default_action, RootDecision::Allow, "allow");
                });
            if default_action != state.root_cfg.default_prompt_action {
                if let Err(e) = state.save_default_prompt_action(default_action) {
                    state.set_status(true, e.to_string());
                }
            }
        });

    });
}
