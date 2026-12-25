use crate::state::LauncherState;
use crate::theme;
use eframe::egui;

const SLIDER_WIDTH: f32 = 240.0;

fn slider_row(ui: &mut egui::Ui, label: &str, slider: egui::Slider<'_>) {
    ui.label(label);
    ui.spacing_mut().slider_width = SLIDER_WIDTH;
    ui.add(slider);
    ui.end_row();
}

fn combo_row(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    value: &mut String,
    options: impl IntoIterator<Item = String>,
) {
    ui.label(label);
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.as_str())
        .width(SLIDER_WIDTH)
        .show_ui(ui, |ui| {
            for option in options {
                ui.selectable_value(value, option.clone(), option);
            }
        });
    ui.end_row();
}

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Performance",
        "The CPU limit applies on the next Android start; display settings apply to the Play Store tab.",
    );
    let host = state.host;

    theme::card(ui, |ui| {
        egui::Grid::new("runtime_cfg_grid")
            .num_columns(2)
            .min_col_width(theme::XL * 5.5)
            .spacing([theme::XL, theme::LG])
            .show(ui, |ui| {
                slider_row(
                    ui,
                    "CPU Cores",
                    egui::Slider::new(&mut state.hw_cfg.cpu_cores, 1..=host.cores),
                );
                slider_row(
                    ui,
                    "Memory (MB)",
                    egui::Slider::new(&mut state.hw_cfg.memory_mb, 512..=host.memory_mb)
                        .step_by(512.0),
                );
                combo_row(
                    ui,
                    "Display Resolution",
                    "res_combo",
                    &mut state.hw_cfg.resolution,
                    ["1280x720", "1920x1080", "2560x1440", "3840x2160"].map(String::from),
                );
                slider_row(
                    ui,
                    "Display DPI",
                    egui::Slider::new(&mut state.hw_cfg.dpi, 120..=640).step_by(20.0),
                );
                slider_row(
                    ui,
                    "FPS Limit",
                    egui::Slider::new(&mut state.hw_cfg.fps_limit, 15..=240),
                );
                combo_row(
                    ui,
                    "GPU Backend",
                    "gpu_backend_combo",
                    &mut state.hw_cfg.gpu_backend,
                    ["vulkan", "gles", "software_mesa"].map(String::from),
                );
                let mut nodes = vec!["auto".to_string()];
                nodes.extend(state.gpu_diag.render_nodes.iter().cloned());
                combo_row(
                    ui,
                    "GPU Device Selection",
                    "gpu_sel_combo",
                    &mut state.hw_cfg.gpu_selection,
                    nodes,
                );
                combo_row(
                    ui,
                    "Translator Backend",
                    "translator_combo",
                    &mut state.hw_cfg.translator_backend,
                    ["hybrid_aot", "dynamic_jit"].map(String::from),
                );
            });

        ui.add_space(theme::LG);
        if theme::primary_button(ui, "Save Configuration").clicked() {
            if let Err(e) = state.save_hardware_config() {
                state.set_status(true, e.to_string());
            }
        }
    });
}
