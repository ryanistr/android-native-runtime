use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;
use root_manager::policy_store::RootDecision;



pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui,"Permissions","Choose which apps may request root access in this profile.");

    // Add/Update Policy Card
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Add or Update Policy")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(theme::XS);
        ui.horizontal_wrapped(|ui| {
            ui.label("Package:");
            ui.add(
                theme::input(&mut state.perm_pkg_input)
                    .desired_width(theme::LG * 9.)
                    .hint_text("com.example.tool"),
            );
            ui.label("UID:");
            ui.add(theme::input(&mut state.perm_uid_input).desired_width(theme::LG * 4.));
            ui.label("Decision:");
            egui::ComboBox::from_id_salt("perm_decision_combo")
                .selected_text(state.perm_decision_input.to_string())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut state.perm_decision_input,
                        RootDecision::Allow,
                        "allow",
                    );
                    ui.selectable_value(&mut state.perm_decision_input, RootDecision::Deny, "deny");
                    ui.selectable_value(
                        &mut state.perm_decision_input,
                        RootDecision::Prompt,
                        "prompt",
                    );
                });
        });
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "Save Policy").clicked() {
                let pkg = state.perm_pkg_input.trim().to_string();
                let Ok(uid) = state.perm_uid_input.trim().parse::<u32>() else {state.set_status(true,"Enter a numeric Android UID.");return;};
                let dec = state.perm_decision_input;
                if let Err(e) = state.set_root_policy(&pkg, uid, dec) {
                    state.set_status(true, e.to_string());
                }
            }
        });
    });

    ui.add_space(theme::LG);

    // Per-App Policy Table
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Policies ({} rules)", state.policies.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if state.policies.is_empty() {
            ui.add_space(theme::XS);
            ui.label(
                egui::RichText::new("No per-app root policies configured yet.").color(TEXT_MUTED),
            );
            return;
        }

        let policies = state.policies.clone();
        for pol in policies {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(&pol.package_name)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    egui::RichText::new(format!("uid {}", pol.uid))
                        .size(theme::SMALL)
                        .color(TEXT_MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (decision, label) in [
                        (RootDecision::Prompt, "Prompt"),
                        (RootDecision::Deny, "Deny"),
                        (RootDecision::Allow, "Allow"),
                    ] {
                        let resp = if pol.decision == decision {
                            theme::primary_button(ui, label)
                        } else {
                            theme::secondary_button(ui, label)
                        };
                        if resp.clicked() {
                            if let Err(e) = state.set_root_policy(&pol.package_name, pol.uid, decision) {
                                state.set_status(true, e.to_string());
                            }
                        }
                    }
                });
            });
        }
    });
}
