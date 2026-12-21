use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;
use root_manager::policy_store::RootDecision;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Root & Modules",
        "Active profile root policy and modules.",
    );

    let is_default_profile = state.active_profile_id() == "default";

    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            let mut desired = state.root_enabled;
            let resp = theme::smooth_toggle(ui, &mut desired, !is_default_profile);
            if resp.changed() && !is_default_profile {
                if let Err(e) = state.set_root_enabled(desired) {
                    state.set_status(true, e.to_string());
                }
            }
            ui.label(
                egui::RichText::new("Root")
                    .strong()
                    .color(if is_default_profile {
                        TEXT_MUTED
                    } else {
                        TEXT_PRIMARY
                    }),
            );
            ui.label(
                egui::RichText::new(state.active_profile_id())
                    .size(theme::SMALL)
                    .color(TEXT_MUTED),
            );
            if is_default_profile {
                ui.label(
                    egui::RichText::new("· default stays unrooted")
                        .size(theme::SMALL)
                        .color(TEXT_MUTED),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(ui, "Refresh").clicked() {
                    if let Err(e) = state.refresh_all() {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });

        ui.add_space(theme::SM);

        ui.horizontal(|ui| {
            let mut default_action = state.root_cfg.default_prompt_action;
            ui.label("Default prompt action");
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let status_text = if state.rootsvc_reachable {
                    "Policy service reachable"
                } else {
                    "Policy service unreachable"
                };
                ui.label(
                    egui::RichText::new(status_text)
                        .size(theme::SMALL)
                        .color(if state.rootsvc_reachable {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        }),
                );
            });
        });
    });

    ui.add_space(theme::LG);

    crate::views::modules::render_modules_section(ui, state);
}
