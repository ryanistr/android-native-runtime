use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui,"Recovery","Manage safe mode and restore saved configuration. Snapshots exclude game data.");

    // Safe Mode Card
    theme::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new("Safe Mode")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.root_cfg.safe_mode {
                    if theme::primary_button(ui, "Clear Safe Mode").clicked() {
                        if let Err(e) = state.toggle_safe_mode(false) {
                            state.set_status(true, e.to_string());
                        }
                    }
                } else if theme::secondary_button(ui, "Enter Safe Mode").clicked() {
                    if let Err(e) = state.toggle_safe_mode(true) {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });
        ui.add_space(theme::XS);
        ui.label(
            egui::RichText::new(
                "In Safe Mode, module overlays, boot hooks, and controlled root are bypassed.",
            )
            .size(theme::SMALL)
            .color(TEXT_MUTED),
        );
    });

    ui.add_space(theme::LG);

    // Create Snapshot Card
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Create Manual Snapshot")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(theme::XS);
        ui.horizontal_wrapped(|ui| {
            ui.label("Notes:");
            ui.add(
                theme::input(&mut state.snapshot_notes_input)
                    .desired_width(theme::XXL * 9.)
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

    ui.add_space(theme::LG);

    // Snapshot List & One-Click Rollback
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Snapshots ({})", state.snapshots.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if state.snapshots.is_empty() {
            ui.add_space(theme::XS);
            ui.label(
                egui::RichText::new("No snapshots recorded for this profile.").color(TEXT_MUTED),
            );
            return;
        }
        let snaps = state.snapshots.clone();
        for s in snaps {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - theme::XL * 6.).max(theme::XL * 4.));
                    ui.label(
                        egui::RichText::new(format!("{} · [{}]", s.id, s.kind.as_str()))
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    let mut meta = vec![
                        format!("created: {}", s.created_at),
                        format!("root: {}", if s.manifest.root_enabled { "on" } else { "off" }),
                    ];
                    if s.manifest.active_modules.is_empty() {
                        meta.push("modules: none".to_string());
                    } else {
                        meta.push(format!("modules: {}", s.manifest.active_modules.join(", ")));
                    }
                    if let Some(notes) = s
                        .manifest
                        .notes
                        .as_deref()
                        .filter(|n| !n.trim().is_empty())
                    {
                        meta.push(format!("notes: {notes}"));
                    }
                    ui.label(
                        egui::RichText::new(meta.join(" · "))
                            .monospace()
                            .size(theme::META)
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
