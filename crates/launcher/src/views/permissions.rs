use crate::state::LauncherState;
use crate::theme::{self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING, WARNING_SOFT};
use eframe::egui;
use root_manager::policy_store::RootDecision;
use std::thread;
use std::time::Duration;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Root Permissions & Live Prompt").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-53 · Per-app Allow/Deny/Prompt policies in state.db and live su authorization modal.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    // Add/Update Policy Card
    theme::card_frame().show(ui, |ui| {
        ui.label(egui::RichText::new("Add or Update Policy").strong().color(TEXT_PRIMARY));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Package:");
            ui.add(
                egui::TextEdit::singleline(&mut state.perm_pkg_input)
                    .desired_width(220.0)
                    .hint_text("com.example.tool"),
            );
            ui.label("UID:");
            ui.add(egui::TextEdit::singleline(&mut state.perm_uid_input).desired_width(70.0));
            ui.label("Decision:");
            egui::ComboBox::from_id_salt("perm_decision_combo")
                .selected_text(state.perm_decision_input.to_string())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.perm_decision_input, RootDecision::Allow, "allow");
                    ui.selectable_value(&mut state.perm_decision_input, RootDecision::Deny, "deny");
                    ui.selectable_value(&mut state.perm_decision_input, RootDecision::Prompt, "prompt");
                });
            if theme::primary_button(ui, "Save Policy").clicked() {
                let pkg = state.perm_pkg_input.trim().to_string();
                let uid = state.perm_uid_input.trim().parse::<u32>().unwrap_or(10000);
                let dec = state.perm_decision_input;
                if let Err(e) = state.set_root_policy(&pkg, uid, dec) {
                    state.set_status(true, e.to_string());
                }
            }
            if ui.button("Simulate Live su Prompt").clicked() {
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

    ui.add_space(10.0);

    // Per-App Policy Table
    theme::card_frame().show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Policies ({} rules)", state.policies.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if state.policies.is_empty() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("No per-app root policies configured yet.").color(TEXT_MUTED));
            return;
        }

        let policies = state.policies.clone();
        for pol in policies {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&pol.package_name).strong().color(TEXT_PRIMARY));
                ui.label(
                    egui::RichText::new(format!("uid {}", pol.uid))
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                match pol.decision {
                    RootDecision::Allow => theme::status_badge(ui, "ALLOW", SUCCESS, SUCCESS_SOFT),
                    RootDecision::Deny => theme::status_badge(ui, "DENY", DANGER, DANGER_SOFT),
                    RootDecision::Prompt => theme::status_badge(ui, "PROMPT", WARNING, WARNING_SOFT),
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Prompt").clicked() {
                        let _ = state.set_root_policy(&pol.package_name, pol.uid, RootDecision::Prompt);
                    }
                    if ui.button("Deny").clicked() {
                        let _ = state.set_root_policy(&pol.package_name, pol.uid, RootDecision::Deny);
                    }
                    if ui.button("Allow").clicked() {
                        let _ = state.set_root_policy(&pol.package_name, pol.uid, RootDecision::Allow);
                    }
                });
            });
        }
    });
}
