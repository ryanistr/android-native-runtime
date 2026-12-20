use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;
use std::path::PathBuf;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Installed Games & Apps").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-48 · Launch apps, install/update APKs & splits, sync PMS, and create desktop shortcuts.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    // Install / Update APK Card
    theme::card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Install or Update APK").strong().color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Sync PMS Library").clicked() {
                    if let Err(e) = state.sync_pms() {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Base APK:");
            ui.add(
                egui::TextEdit::singleline(&mut state.app_apk_input)
                    .desired_width(380.0)
                    .hint_text("/path/to/base.apk"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Split APKs:");
            ui.add(
                egui::TextEdit::singleline(&mut state.app_splits_input)
                    .desired_width(380.0)
                    .hint_text("optional comma-separated split APKs"),
            );
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let paths = parse_apk_inputs(&state.app_apk_input, &state.app_splits_input);
            if theme::primary_button(ui, "Install APK").clicked() {
                if let Err(e) = state.install_app(&paths) {
                    state.set_status(true, e.to_string());
                }
            }
            if ui.button("Update APK").clicked() {
                if let Err(e) = state.update_app(&paths) {
                    state.set_status(true, e.to_string());
                }
            }
        });
    });

    ui.add_space(10.0);

    // Installed Apps List
    theme::card_frame().show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Library ({} installed)", state.apps.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(6.0);
        if state.apps.is_empty() {
            ui.label(
                egui::RichText::new("No applications installed yet. Install an APK above or run PMS sync.")
                    .color(TEXT_MUTED),
            );
            return;
        }

        let apps = state.apps.clone();
        for app in apps {
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(&app.package_name).strong().color(TEXT_PRIMARY));
                    ui.label(
                        egui::RichText::new(format!(
                            "v{} (code {}) · ABI {} · profile '{}'",
                            app.version_name, app.version_code, app.abi, app.profile_id
                        ))
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::danger_button(ui, "Uninstall").clicked() {
                        if let Err(e) = state.remove_app(&app.package_name) {
                            state.set_status(true, e.to_string());
                        }
                    }
                    if ui.button(".desktop Shortcut").clicked() {
                        if let Err(e) = state.generate_desktop_shortcut(&app.package_name) {
                            state.set_status(true, e.to_string());
                        }
                    }
                    if theme::primary_button(ui, "Launch").clicked() {
                        if let Err(e) = state.launch_app(&app.package_name) {
                            state.set_status(true, e.to_string());
                        }
                    }
                });
            });
        }
    });
}

fn parse_apk_inputs(base: &str, splits: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let b = base.trim();
    if !b.is_empty() {
        out.push(PathBuf::from(b));
    }
    for s in splits.split(',') {
        let t = s.trim();
        if !t.is_empty() {
            out.push(PathBuf::from(t));
        }
    }
    out
}
