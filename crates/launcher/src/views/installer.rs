use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;
use std::path::PathBuf;
use std::process::Command;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Local ZIP Module Installer").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-52 · Safely validate ZIP paths, stage module.prop/system/, and execute sandboxed customize.sh.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    theme::card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Module ZIP:");
            ui.add(
                egui::TextEdit::singleline(&mut state.module_zip_input)
                    .desired_width(400.0)
                    .hint_text("/path/to/module.zip"),
            );
            if ui.button("Browse...").clicked() {
                if let Some(picked) = try_pick_zip_file() {
                    state.module_zip_input = picked;
                } else {
                    state.set_status(
                        false,
                        "No desktop file picker (zenity/kdialog) available; enter ZIP path directly.",
                    );
                }
            }
        });
        ui.add_space(6.0);
        if theme::primary_button(ui, "Validate & Install Module ZIP").clicked() {
            let path = PathBuf::from(state.module_zip_input.trim());
            if let Err(e) = state.install_module_zip(&path) {
                state.module_install_log = format!("[error] {e}\n");
                state.set_status(true, e.to_string());
            }
        }
    });

    ui.add_space(10.0);

    theme::card_frame().show(ui, |ui| {
        ui.label(
            egui::RichText::new("Sandboxed customize.sh Output")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(4.0);
        let mut log_view = if state.module_install_log.is_empty() {
            "No module installation run yet.".to_string()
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

fn try_pick_zip_file() -> Option<String> {
    if let Ok(out) = Command::new("zenity")
        .args(["--file-selection", "--file-filter=*.zip"])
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
        .args(["--getopenfilename", ".", "*.zip"])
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
