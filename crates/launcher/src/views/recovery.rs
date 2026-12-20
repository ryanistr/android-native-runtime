use crate::state::LauncherState;
use crate::theme::{self, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING, WARNING_SOFT};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Recovery & Safe Mode").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-56 · Toggle/reset Safe Mode, create manual snapshots, and one-click rollback.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    // Safe Mode Card
    theme::card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Safe Mode Status:").strong().color(TEXT_PRIMARY));
            if state.root_cfg.safe_mode {
                theme::status_badge(ui, "SAFE MODE ACTIVE", WARNING, WARNING_SOFT);
            } else {
                theme::status_badge(ui, "NORMAL", SUCCESS, SUCCESS_SOFT);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.root_cfg.safe_mode {
                    if theme::primary_button(ui, "Clear Safe Mode").clicked() {
                        if let Err(e) = state.toggle_safe_mode(false) {
                            state.set_status(true, e.to_string());
                        }
                    }
                } else if ui.button("Enter Safe Mode").clicked() {
                    if let Err(e) = state.toggle_safe_mode(true) {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("In Safe Mode, module overlays, boot hooks, and controlled root are bypassed.")
                .size(12.0)
                .color(TEXT_MUTED),
        );
    });

    ui.add_space(10.0);

    // Create Snapshot Card
    theme::card_frame().show(ui, |ui| {
        ui.label(egui::RichText::new("Create Manual Snapshot").strong().color(TEXT_PRIMARY));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Notes:");
            ui.add(
                egui::TextEdit::singleline(&mut state.snapshot_notes_input)
                    .desired_width(340.0)
                    .hint_text("pre-experiment backup"),
            );
            if theme::primary_button(ui, "Create Snapshot").clicked() {
                let notes = if state.snapshot_notes_input.trim().is_empty() {
                    None
                } else {
                    Some(state.snapshot_notes_input.trim().to_string())
                };
                if let Err(e) = state.create_manual_snapshot(notes) {
                    state.set_status(true, e.to_string());
                }
            }
        });
    });

    ui.add_space(10.0);

    // Snapshot List & One-Click Rollback
    theme::card_frame().show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Snapshots ({})", state.snapshots.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if state.snapshots.is_empty() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("No snapshots recorded for this profile.").color(TEXT_MUTED));
            return;
        }
        let snaps = state.snapshots.clone();
        for s in snaps {
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{} · [{}]", s.id, s.kind.as_str()))
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "created: {} · root={} · modules={:?} · notes={}",
                            s.created_at,
                            s.manifest.root_enabled,
                            s.manifest.active_modules,
                            s.manifest.notes.as_deref().unwrap_or("-")
                        ))
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary_button(ui, "Rollback").clicked() {
                        if let Err(e) = state.rollback_snapshot(&s.id) {
                            state.set_status(true, e.to_string());
                        }
                    }
                });
            });
        }
    });
}
