use crate::state::LauncherState;
use crate::theme::{self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Installed Modules & Config").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-51 · Enable/disable systemless modules, inspect dependency/conflict warnings, and edit system.prop.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    // Dependency / Conflict / Collision Resolution Banner
    match &state.module_resolution_order {
        Ok(order) => {
            theme::banner_frame(SUCCESS_SOFT, SUCCESS).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Module graph valid · {} active module(s) in load order: {}",
                        order.len(),
                        if order.is_empty() { "none".to_string() } else { order.join(" -> ") }
                    ))
                    .color(SUCCESS),
                );
            });
        }
        Err(err) => {
            theme::banner_frame(DANGER_SOFT, DANGER).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("Dependency / Conflict / Collision Warning: {err}"))
                        .color(DANGER)
                        .strong(),
                );
            });
        }
    }

    ui.add_space(8.0);

    theme::card_frame().show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Modules ({} installed)", state.modules.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if state.modules.is_empty() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("No modules installed in this profile.").color(TEXT_MUTED));
        } else {
            let modules = state.modules.clone();
            for m in modules {
                ui.separator();
                ui.horizontal(|ui| {
                    let mut enabled = m.enabled;
                    if ui.checkbox(&mut enabled, "").changed() {
                        if let Err(e) = state.toggle_module(&m.id, enabled) {
                            state.set_status(true, e.to_string());
                        }
                    }
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{} ({} v{})", m.name, m.id, m.version))
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "author: {} · deps: {:?} · conflicts: {:?}",
                                m.author, m.dependencies, m.conflicts
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::danger_button(ui, "Remove").clicked() {
                            if let Err(e) = state.remove_module(&m.id) {
                                state.set_status(true, e.to_string());
                            }
                        }
                        if ui.button("system.prop").clicked() {
                            if let Err(e) = state.load_module_system_prop(&m.id) {
                                state.set_status(true, e.to_string());
                            }
                        }
                    });
                });
            }
        }
    });

    if let Some(sel) = state.selected_module_id.clone() {
        ui.add_space(10.0);
        theme::card_frame().show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("system.prop Editor — {sel}"))
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add(
                egui::TextEdit::multiline(&mut state.system_prop_editor)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .code_editor(),
            );
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Save system.prop").clicked() {
                    if let Err(e) = state.save_module_system_prop() {
                        state.set_status(true, e.to_string());
                    }
                }
                if ui.button("Close Editor").clicked() {
                    state.selected_module_id = None;
                }
            });
        });
    }
}
