use crate::state::LauncherState;
use crate::theme::{self, *};
use eframe::egui::{self, Ui};

fn short_id(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

fn size_gib(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

pub fn render(ui: &mut Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Runtime images",
        "Verified system.img/vendor.img generations. The active image is mounted read-only and booted automatically.",
    );

    if let Some(label) = state.image_job_label() {
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Spinner::new().size(16.).color(ACCENT));
                ui.label(egui::RichText::new(label).strong().color(TEXT_PRIMARY));
            });
            if let Some(progress) = state.image_progress() {
                ui.add_space(XS);
                ui.label(egui::RichText::new(progress).size(SMALL).color(TEXT_MUTED));
            }
        });
        ui.add_space(LG);
    }

    // Active generation and load controls.
    let active = state.active_image.clone();
    let mounted = state.active_image_mounted;
    let healthy = state.active_image_healthy;
    theme::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new("Active image")
                    .font(theme::medium(HEADLINE))
                    .color(TEXT_PRIMARY),
            );
            if active.is_some() {
                theme::status_badge(
                    ui,
                    if healthy { "healthy" } else { "pending health" },
                    SECONDARY,
                    BG_ELEVATED,
                );
                theme::status_badge(
                    ui,
                    if mounted { "mounted" } else { "mount on start" },
                    if mounted { SECONDARY } else { WARNING },
                    BG_ELEVATED,
                );
            }
        });
        ui.add_space(SM);
        if let Some(id) = &active {
            ui.label(
                egui::RichText::new(id)
                    .monospace()
                    .size(META)
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(XS);
            ui.label(
                egui::RichText::new(
                    state
                        .layout
                        .runtime_dir()
                        .join("images")
                        .join(id)
                        .display()
                        .to_string(),
                )
                .size(META)
                .color(TEXT_MUTED),
            );
            if !mounted {
                ui.add_space(XS);
                ui.label(
                    egui::RichText::new(
                        "The next Android start prepares the idmapped read-only mounts automatically (first time may show one administrator prompt).",
                    )
                    .size(SMALL)
                    .color(TEXT_MUTED),
                );
            }
            ui.add_space(MD);
            ui.horizontal_wrapped(|ui| {
                if state.android.last.is_none()
                    && theme::primary_button(ui, "Start Android").clicked()
                {
                    state.retry_android_start();
                }
                if theme::secondary_button(ui, "Unload active image").clicked() {
                    state.image_deactivate();
                }
                if theme::secondary_button(ui, "Refresh").clicked() {
                    state.refresh_images();
                }
            });
        } else {
            ui.label(
                egui::RichText::new(
                    "No active runtime image. Download the prepared image from GitHub Releases or import a local folder below; Android will start automatically after it is activated.",
                )
                .size(SMALL)
                .color(TEXT_PRIMARY),
            );
        }
        ui.add_space(MD);
        let mut auto_load = state.image_auto_load;
        if ui
            .checkbox(
                &mut auto_load,
                "Automatically load the newest staged image when no image is active",
            )
            .changed()
        {
            state.image_auto_load = auto_load;
            state.save_image_auto_load();
            if auto_load {
                state.auto_select_image();
            }
        }
    });

    ui.add_space(LG);

    // Staged generations.
    let generations = state.images.clone();
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Staged images ({})", generations.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        if generations.is_empty() {
            ui.add_space(XS);
            ui.label(
                egui::RichText::new("No image generations are stored yet.").color(TEXT_MUTED),
            );
            return;
        }
        for generation in generations {
            ui.separator();
            let id = generation.id.clone();
            let is_active = state.active_image.as_deref() == Some(id.as_str());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(short_id(&id))
                        .monospace()
                        .size(SMALL)
                        .color(TEXT_PRIMARY),
                )
                .on_hover_text(&id);
                ui.label(
                    egui::RichText::new(size_gib(generation.size_bytes))
                        .size(META)
                        .color(TEXT_MUTED),
                );
                if is_active {
                    theme::status_badge(ui, "active", SECONDARY, BG_ELEVATED);
                }
                if generation.last_good {
                    theme::status_badge(ui, "last good", TEXT_MUTED, BG_ELEVATED);
                }
                if !generation.has_system || !generation.has_vendor {
                    theme::status_badge(ui, "incomplete", DANGER, BG_ELEVATED);
                }
                if !is_active
                    && theme::secondary_button(ui, "Activate").clicked()
                    && state.image_job.is_none()
                {
                    state.image_activate(&id);
                }
                if state.confirm_image_delete.as_deref() == Some(id.as_str()) {
                    if theme::danger_button(ui, "Confirm delete").clicked() {
                        state.image_delete(&id);
                    }
                    if theme::secondary_button(ui, "Cancel").clicked() {
                        state.confirm_image_delete = None;
                    }
                } else if !is_active
                    && theme::secondary_button(ui, "Delete").clicked()
                {
                    state.confirm_image_delete = Some(id.clone());
                }
            });
        }
    });

    ui.add_space(LG);

    // Download from GitHub Releases.
    let busy = state.image_job.is_some();
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Download from GitHub Releases")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(XS);
        ui.label(
            egui::RichText::new(
                "Fetches manifest.json, system.img and vendor.img from the release asset directory and activates the generation after verifying every hash.",
            )
            .size(SMALL)
            .color(TEXT_MUTED),
        );
        ui.add_space(SM);
        ui.horizontal_wrapped(|ui| {
            ui.label("Release asset URL:");
            ui.add(
                theme::input(&mut state.image_release_url)
                    .desired_width(theme::XXL * 8.)
                    .hint_text("https://github.com/<owner>/<repo>/releases/latest/download"),
            );
            ui.add_enabled_ui(!busy, |ui| {
                if theme::primary_button(ui, "Download & activate").clicked() {
                    state.start_fetch_release_images();
                }
            });
        });
    });

    ui.add_space(LG);

    // Import local pair directory.
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Import local images")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(XS);
        ui.label(
            egui::RichText::new("Folder containing system.img, vendor.img and manifest.json.")
                .size(SMALL)
                .color(TEXT_MUTED),
        );
        ui.add_space(SM);
        ui.horizontal_wrapped(|ui| {
            ui.label("Image folder:");
            ui.add(
                theme::input(&mut state.image_import_path)
                    .desired_width(theme::XXL * 8.)
                    .hint_text("/path/to/image-generation"),
            );
            if theme::secondary_button(ui, "Browse…").clicked() {
                if let Some(path) = super::installer::pick_directory() {
                    state.image_import_path = path;
                }
            }
            ui.add_enabled_ui(!busy, |ui| {
                if theme::secondary_button(ui, "Import & activate").clicked() {
                    state.start_import_images();
                }
            });
        });
    });
}
