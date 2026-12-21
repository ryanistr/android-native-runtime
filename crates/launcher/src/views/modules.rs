use crate::state::{LauncherState, NavTab};
use crate::theme::{self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Modules",
        "Manage local module settings. Android activation is unavailable.",
    );
    render_modules_section(ui, state);
}

pub fn render_modules_section(ui: &mut egui::Ui, state: &mut LauncherState) {
    // Dependency / Conflict / Collision Resolution Banner
    match &state.module_resolution_order {
        Ok(order) if order.is_empty() => {}
        Ok(order) => {
            theme::banner_frame(SUCCESS_SOFT, SUCCESS).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Module graph valid · {} configured module(s) in dependency order: {}",
                        order.len(),
                        order.join(" -> ")
                    ))
                    .color(SUCCESS),
                );
            });
            ui.add_space(theme::SM);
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
            ui.add_space(theme::SM);
        }
    }

    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Modules ({} installed)", state.modules.len()))
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(ui, "Install module").clicked() {
                    state.active_tab = NavTab::Installer;
                }
            });
        });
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
                    if theme::smooth_toggle(ui, &mut enabled, true).changed() {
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
                        let mut meta = Vec::new();
                        if !m.author.trim().is_empty() {
                            meta.push(format!("author: {}", m.author));
                        }
                        if !m.dependencies.is_empty() {
                            meta.push(format!("deps: {}", m.dependencies.join(", ")));
                        }
                        if !m.conflicts.is_empty() {
                            meta.push(format!("conflicts: {}", m.conflicts.join(", ")));
                        }
                        if !meta.is_empty() {
                            ui.label(
                                egui::RichText::new(meta.join(" · "))
                                    .monospace()
                                    .size(theme::META)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::danger_button(ui, "Remove").clicked() {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new("modules_confirm_remove"),
                                    Some(m.id.clone()),
                                );
                            });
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

    let confirm_id = egui::Id::new("modules_confirm_remove");
    let pending_remove: Option<String> = ui
        .ctx()
        .data(|d| d.get_temp::<Option<String>>(confirm_id))
        .flatten();
    if let Some(module_id) = pending_remove {
        egui::Window::new("Remove module?")
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label(format!("Remove module “{module_id}” from this profile?"));
                ui.horizontal(|ui| {
                    if theme::secondary_button(ui, "Cancel").clicked() {
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(confirm_id, Option::<String>::None);
                        });
                    }
                    if theme::danger_button(ui, "Remove").clicked() {
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(confirm_id, Option::<String>::None);
                        });
                        if let Err(e) = state.remove_module(&module_id) {
                            state.set_status(true, e.to_string());
                        }
                    }
                });
            });
    }
}
