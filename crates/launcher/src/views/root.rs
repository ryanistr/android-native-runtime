use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;
use root_manager::policy_store::RootDecision;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Root & Modules",
        "Control root access and modules for the local Android instance.",
    );

    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Root").strong().color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut desired = state.live_root_enabled();
                let resp = theme::smooth_toggle(ui, &mut desired, !state.android.restarting());
                if resp.changed() {
                    if let Err(e) = state.request_root_restart(desired) {
                        state.set_status(true, e);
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
                if theme::secondary_button(ui, "Refresh").clicked() {
                    if let Err(e) = state.refresh_all() {
                        state.set_status(true, e.to_string());
                    }
                }
                ui.add_space(theme::SM);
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

    if state.live_root_enabled() {
        let app_rows: Vec<(String, u32, bool)> = state
            .apps
            .iter()
            .filter_map(|app| {
                let pol = state
                    .policies
                    .iter()
                    .find(|p| p.package_name == app.package_name);
                let uid = pol?.uid;
                let allowed = pol
                    .map(|p| p.decision == RootDecision::Allow)
                    .unwrap_or(false);
                Some((app.package_name.clone(), uid, allowed))
            })
            .collect();

        let mut toggle_action: Option<(String, u32, RootDecision)> = None;
        theme::card(ui, |ui| {
            ui.label(
                egui::RichText::new("App root access")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(theme::SM);
            if app_rows.is_empty() {
                ui.label(
                    egui::RichText::new("No app root requests yet.")
                        .size(theme::SMALL)
                        .color(TEXT_MUTED),
                );
            } else {
                for (pkg, uid, allowed) in app_rows {
                    ui.horizontal(|ui| {
                        let mut desired = allowed;
                        let resp = theme::smooth_toggle(ui, &mut desired, true);
                        if resp.changed() {
                            let decision = if desired {
                                RootDecision::Allow
                            } else {
                                RootDecision::Deny
                            };
                            toggle_action = Some((pkg.clone(), uid, decision));
                        }
                        ui.label(egui::RichText::new(&pkg).color(TEXT_PRIMARY));
                    });
                }
            }
        });
        if let Some((pkg, uid, decision)) = toggle_action {
            if let Err(e) = state.set_root_policy(&pkg, uid, decision) {
                state.set_status(true, e.to_string());
            }
        }
        ui.add_space(theme::LG);
    } else {
        ui.label(
            egui::RichText::new("Modules unmounted when root is off.")
                .size(theme::SMALL)
                .color(TEXT_MUTED),
        );
        ui.add_space(theme::SM);
    }

    crate::views::modules::render_modules_section(ui, state);
    ui.add_space(theme::LG);
    crate::views::installer::render(ui, state);
}
