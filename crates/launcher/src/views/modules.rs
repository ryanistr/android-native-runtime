use crate::state::LauncherState;
use crate::theme::{self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui, "Installed Modules & Config", "F-51 · Enable/disable systemless modules, inspect dependency/conflict warnings, and edit system.prop.");

    // Dependency / Conflict / Collision Resolution Banner
    match &state.module_resolution_order {
        Ok(order) => {
            theme::banner_frame(SUCCESS_SOFT, SUCCESS).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Module graph valid · {} active module(s) in load order: {}",
                        order.len(),
                        if order.is_empty() {
                            "none".to_string()
                        } else {
                            order.join(" -> ")
                        }
                    ))
                    .color(SUCCESS),
                );
            });
        }
        Err(err) => {
            theme::banner_frame(DANGER_SOFT, DANGER).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Dependency / Conflict / Collision Warning: {err}"
                    ))
                    .color(DANGER)
                    .strong(),
                );
            });
        }
    }

    ui.add_space(theme::SM);

    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Modules ({} installed)", state.modules.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if state.modules.is_empty() {
            ui.add_space(theme::XS);
            ui.label(
                egui::RichText::new("No modules installed in this profile.").color(TEXT_MUTED),
            );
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
                        ui.set_max_width(
                            (ui.available_width() - theme::XL * 10.).max(theme::XL * 4.),
                        );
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
                            .monospace()
                            .size(theme::META)
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::danger_button(ui, "Remove").clicked() {
                            if let Err(e) = state.remove_module(&m.id) {
                                state.set_status(true, e.to_string());
                            }
                        }
                        if theme::secondary_button(ui, "system.prop").clicked() {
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
        ui.add_space(theme::LG);
        theme::card(ui, |ui| {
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
                if theme::secondary_button(ui, "Close Editor").clicked() {
                    state.selected_module_id = None;
                }
            });
        });
    }
}
