use crate::state::LauncherState;
use crate::theme::{
    self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING,
    WARNING_SOFT,
};
use eframe::egui;
use root_manager::policy_store::RootDecision;
use std::thread;
use std::time::Duration;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Root Permissions & Live Prompt",
        "F-53 · Per-app Allow/Deny/Prompt policies in state.db and live su authorization modal.",
    );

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
                let uid = state.perm_uid_input.trim().parse::<u32>().unwrap_or(10000);
                let dec = state.perm_decision_input;
                if let Err(e) = state.set_root_policy(&pkg, uid, dec) {
                    state.set_status(true, e.to_string());
                }
            }
            if theme::secondary_button(ui, "Simulate Live su Prompt").clicked() {
                let broker = state.prompt_broker.clone();
                let profile_id = state.active_profile_id().to_string();
                let pkg = if state.perm_pkg_input.trim().is_empty() {
                    "com.anr.demo.shell".to_string()
                } else {
                    state.perm_pkg_input.trim().to_string()
                };
                let uid = state.perm_uid_input.trim().parse::<u32>().unwrap_or(10042);
                thread::spawn(move || {
                    let _ = broker.request_and_wait(
                        &profile_id,
                        &pkg,
                        uid,
                        "id && ls /data/local/tmp",
                        Duration::from_secs(30),
                    );
                });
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
                match pol.decision {
                    RootDecision::Allow => theme::status_badge(ui, "ALLOW", SUCCESS, SUCCESS_SOFT),
                    RootDecision::Deny => theme::status_badge(ui, "DENY", DANGER, DANGER_SOFT),
                    RootDecision::Prompt => {
                        theme::status_badge(ui, "PROMPT", WARNING, WARNING_SOFT)
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Prompt").clicked() {
                        let _ =
                            state.set_root_policy(&pol.package_name, pol.uid, RootDecision::Prompt);
                    }
                    if theme::secondary_button(ui, "Deny").clicked() {
                        let _ =
                            state.set_root_policy(&pol.package_name, pol.uid, RootDecision::Deny);
                    }
                    if theme::secondary_button(ui, "Allow").clicked() {
                        let _ =
                            state.set_root_policy(&pol.package_name, pol.uid, RootDecision::Allow);
                    }
                });
            });
        }
    });
}
