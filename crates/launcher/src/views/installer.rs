use crate::state::LauncherState;
use crate::theme::{self, TEXT_PRIMARY};
use eframe::egui;
use std::path::PathBuf;
use std::process::Command;

fn install_module(state: &mut LauncherState) {
    let path = PathBuf::from(state.module_zip_input.trim());
    if let Err(e) = state.install_module_zip(&path) {
        state.module_install_log = format!("[error] {e}\n");
        state.set_status(true, e.to_string());
    }
}

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Install module",
        "Choose a trusted ZIP. Installation scripts require Linux namespace isolation.",
    );

    theme::card(ui, |ui| {
        if let Some(files) = theme::drop_zone(ui, &["zip"]) {
            if let Some(path) = files.first() {
                state.module_zip_input = path.display().to_string();
                install_module(state);
            }
        }
        ui.add_space(theme::XS);
        ui.horizontal(|ui| {
            ui.label("Module ZIP:");
            ui.add(
                theme::input(&mut state.module_zip_input)
                    .desired_width((ui.available_width()-theme::XL*6.).max(theme::XL*6.))
                    .hint_text("Drop a ZIP or browse"),
            );
            if theme::secondary_button(ui, "Browse...").clicked() {
                if let Some(picked) = pick_file("*.zip") {
                    state.module_zip_input = picked;
                } else {
                    state.set_status(
                        true,
                        "No desktop file picker (zenity/kdialog) available; drop the ZIP here.",
                    );
                }
            }
        });
        ui.add_space(theme::XS);
        if theme::primary_button(ui, "Validate and install").clicked() {
            install_module(state);
        }
    });

    ui.add_space(theme::LG);

    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Installation log")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(theme::XS);
        let mut log_view = if state.module_install_log.is_empty() {
            "No installation activity yet.".to_string()
        } else {
            state.module_install_log.clone()
        };
        ui.add(
            egui::TextEdit::multiline(&mut log_view)
                .desired_rows(8)
                .desired_width(f32::INFINITY)
                .code_editor()
                .interactive(false),
        );
    });
}

pub(super) fn pick_directory() -> Option<String> {
    if let Ok(out) = Command::new("zenity")
        .args(["--file-selection", "--directory"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    if let Ok(out) = Command::new("kdialog")
        .args(["--getexistingdirectory", "."])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

pub(super) fn pick_file(filter: &str) -> Option<String> {
    if let Ok(out) = Command::new("zenity")
        .args(["--file-selection", &format!("--file-filter={filter}")])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    if let Ok(out) = Command::new("kdialog")
        .args(["--getopenfilename", ".", filter])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}
