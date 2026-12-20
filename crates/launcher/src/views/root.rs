use crate::state::LauncherState;
use crate::theme::{self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING, WARNING_SOFT};
use eframe::egui;
use root_manager::policy_store::RootDecision;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Root Management").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-50 · Clean-room per-profile Android root control, rootsvc status, and default prompt policy.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    let is_default_profile = state.active_profile_id() == "default";

    theme::card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Profile: {}", state.active_profile_id()))
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            if state.root_enabled {
                theme::status_badge(ui, "ROOT ENABLED", WARNING, WARNING_SOFT);
            } else {
                theme::status_badge(ui, "UNROOTED", SUCCESS, SUCCESS_SOFT);
            }
        });
        ui.add_space(6.0);

        if is_default_profile {
            ui.label(
                egui::RichText::new("Root is permanently disabled on the 'default' unrooted profile. Switch to 'rooted' or a custom profile to enable root.")
                    .color(TEXT_MUTED),
            );
        }

        ui.add_enabled_ui(!is_default_profile, |ui| {
            let mut desired = state.root_enabled;
            if ui.checkbox(&mut desired, "Enable controlled Android root (anr-su / rootsvc) for this profile").changed() {
                if let Err(e) = state.set_root_enabled(desired) {
                    state.set_status(true, e.to_string());
                }
            }
        });

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("rootsvc UDS Daemon:").strong().color(TEXT_PRIMARY));
            if state.rootsvc_reachable {
                theme::status_badge(ui, "ONLINE", SUCCESS, SUCCESS_SOFT);
            } else {
                theme::status_badge(ui, "OFFLINE (not listening)", DANGER, DANGER_SOFT);
            }
        });

        ui.add_space(8.0);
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

        if state.root_cfg.pending_restart {
            ui.add_space(8.0);
            if theme::primary_button(ui, "Restart Runtime to Apply Root Changes").clicked() {
                if let Err(e) = state.restart_runtime() {
                    state.set_status(true, e.to_string());
                }
            }
        }
    });
}
