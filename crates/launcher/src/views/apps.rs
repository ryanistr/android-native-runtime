use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;
use std::path::PathBuf;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui,"Library","Manage signed APKs for this profile. Launch requires the same files on Android.");

    // Install / Update existing Card
    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::BUTTON);
            ui.label(
                egui::RichText::new("Import package")
                    .font(theme::medium(theme::HEADLINE))
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(ui, "Rescan files").clicked() {
                    if let Err(e) = state.sync_pms() {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });
        ui.add_space(theme::SM);
        ui.columns(2, |cols| {
            for (col, label, value, hint) in [
                (
                    0,
                    "Base APK",
                    &mut state.app_apk_input,
                    "/path/to/base.apk",
                ),
                (
                    1,
                    "Split APKs",
                    &mut state.app_splits_input,
                    "Optional, separated by commas",
                ),
            ] {
                let ui = &mut cols[col];
                ui.label(egui::RichText::new(label).font(theme::medium(theme::SMALL)));
                ui.add(
                    theme::input(value)
                        .desired_width(f32::INFINITY)
                        .hint_text(hint),
                );
            }
        });
        ui.add_space(theme::SM);
        ui.horizontal(|ui| {
            let paths = parse_apk_inputs(&state.app_apk_input, &state.app_splits_input);
            ui.add_enabled_ui(!state.app_apk_input.trim().is_empty(),|ui|{
            if theme::primary_button(ui, "Import APK").clicked() {
                if let Err(e) = state.install_app(&paths) {
                    state.set_status(true, e.to_string());
                }
            }
            if theme::secondary_button(ui, "Update existing").clicked() {
                if let Err(e) = state.update_app(&paths) {
                    state.set_status(true, e.to_string());
                }
            }
            });
        });
    });

    ui.add_space(theme::LG);

    // Installed Apps List
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Applications  ·  {}", state.apps.len()))
                .font(theme::medium(theme::HEADLINE))
                .color(TEXT_PRIMARY),
        );
        ui.add_space(theme::XS);
        if state.apps.is_empty() {
            ui.separator();
            ui.vertical_centered(|ui| {
                crate::icons::package(ui);
                ui.label(
                    egui::RichText::new(
                        "Your library is empty. Import a signed APK to get started.",
                    )
                    .color(TEXT_MUTED),
                );
            });
            return;
        }

        let apps = state.apps.clone();
        for app in apps {
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - theme::XL * 14.).max(theme::XL * 4.));
                    ui.label(
                        egui::RichText::new(&app.package_name)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "v{} (code {}) · ABI {} · profile '{}'",
                            app.version_name, app.version_code, app.abi, app.profile_id
                        ))
                        .size(theme::SMALL)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::danger_button(ui, "Remove").clicked() {
                        state.confirm_remove=Some(app.package_name.clone());
                    }
                    if theme::secondary_button(ui, "Shortcut").clicked() {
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
    if let Some(package)=state.confirm_remove.clone(){
        egui::Window::new("Remove application?").collapsible(false).resizable(false).show(ui.ctx(),|ui|{
            ui.label(format!("Delete {package} and its local saves?"));
            ui.horizontal(|ui|{
                if theme::secondary_button(ui,"Cancel").clicked(){state.confirm_remove=None;}
                if theme::danger_button(ui,"Delete files").clicked(){
                    state.confirm_remove=None;
                    if let Err(e)=state.remove_app(&package){state.set_status(true,e.to_string());}
                }
            });
        });
    }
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
