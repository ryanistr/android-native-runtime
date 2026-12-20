use crate::state::LauncherState;
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    ui.heading(egui::RichText::new("Runtime & Performance Config").color(TEXT_PRIMARY).size(19.0));
    ui.label(
        egui::RichText::new("F-49 · Configure CPU, memory, display, FPS cap, GPU backend, and ARM64 translator.")
            .color(TEXT_MUTED)
            .size(12.5),
    );
    ui.add_space(8.0);

    theme::card_frame().show(ui, |ui| {
        egui::Grid::new("runtime_cfg_grid")
            .num_columns(2)
            .spacing([20.0, 10.0])
            .show(ui, |ui| {
                ui.label("CPU Cores");
                ui.add(egui::Slider::new(&mut state.hw_cfg.cpu_cores, 1..=32));
                ui.end_row();

                ui.label("Memory (MB)");
                ui.add(egui::Slider::new(&mut state.hw_cfg.memory_mb, 1024..=65536).step_by(512.0));
                ui.end_row();

                ui.label("Display Resolution");
                egui::ComboBox::from_id_salt("res_combo")
                    .selected_text(&state.hw_cfg.resolution)
                    .show_ui(ui, |ui| {
                        for res in ["1280x720", "1920x1080", "2560x1440", "3840x2160"] {
                            ui.selectable_value(&mut state.hw_cfg.resolution, res.to_string(), res);
                        }
                    });
                ui.end_row();

                ui.label("Display DPI");
                ui.add(egui::Slider::new(&mut state.hw_cfg.dpi, 120..=640).step_by(20.0));
                ui.end_row();

                ui.label("FPS Limit (input-bridge)");
                ui.add(egui::Slider::new(&mut state.hw_cfg.fps_limit, 15..=240));
                ui.end_row();

                ui.label("GPU Backend (graphics-bridge)");
                egui::ComboBox::from_id_salt("gpu_backend_combo")
                    .selected_text(&state.hw_cfg.gpu_backend)
                    .show_ui(ui, |ui| {
                        for b in ["vulkan", "gles", "software_mesa"] {
                            ui.selectable_value(&mut state.hw_cfg.gpu_backend, b.to_string(), b);
                        }
                    });
                ui.end_row();

                ui.label("GPU Device Selection");
                egui::ComboBox::from_id_salt("gpu_sel_combo")
                    .selected_text(&state.hw_cfg.gpu_selection)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut state.hw_cfg.gpu_selection, "auto".to_string(), "auto");
                        for node in &state.gpu_diag.render_nodes {
                            ui.selectable_value(&mut state.hw_cfg.gpu_selection, node.clone(), node);
                        }
                    });
                ui.end_row();

                ui.label("Translator Backend (binary-translator)");
                egui::ComboBox::from_id_salt("translator_combo")
                    .selected_text(&state.hw_cfg.translator_backend)
                    .show_ui(ui, |ui| {
                        for tb in ["hybrid_aot", "dynamic_jit", "qemu_user"] {
                            ui.selectable_value(&mut state.hw_cfg.translator_backend, tb.to_string(), tb);
                        }
                    });
                ui.end_row();
            });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "Save Configuration").clicked() {
                if let Err(e) = state.save_hardware_config() {
                    state.set_status(true, e.to_string());
                }
            }
            ui.label(
                egui::RichText::new(format!("Persists to {}", state.hw_cfg_path.display()))
                    .size(11.5)
                    .color(TEXT_MUTED),
            );
        });
    });
}
