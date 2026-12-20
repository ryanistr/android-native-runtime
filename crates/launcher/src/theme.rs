use eframe::egui::{self, Color32, Margin, Rounding, Stroke, Visuals};

pub const BG_BASE: Color32 = Color32::from_rgb(11, 13, 16);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(17, 20, 26);
pub const BG_CARD: Color32 = Color32::from_rgb(22, 26, 34);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(29, 34, 45);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(38, 44, 58);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 244, 248);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(139, 148, 167);

pub const ACCENT: Color32 = Color32::from_rgb(94, 106, 210);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(42, 48, 86);
pub const SUCCESS: Color32 = Color32::from_rgb(34, 197, 94);
pub const SUCCESS_SOFT: Color32 = Color32::from_rgb(20, 62, 38);
pub const WARNING: Color32 = Color32::from_rgb(245, 158, 11);
pub const WARNING_SOFT: Color32 = Color32::from_rgb(66, 44, 14);
pub const DANGER: Color32 = Color32::from_rgb(239, 68, 68);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(69, 23, 27);

pub fn apply_linear_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_BASE;
    visuals.panel_fill = BG_BASE;
    visuals.faint_bg_color = BG_CARD;
    visuals.extreme_bg_color = BG_SIDEBAR;
    visuals.code_bg_color = BG_ELEVATED;

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.rounding = Rounding::same(6.0);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.rounding = Rounding::same(6.0);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 45, 59);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);

    visuals.widgets.active.bg_fill = ACCENT_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.active.rounding = Rounding::same(6.0);

    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.window_rounding = Rounding::same(8.0);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.window_margin = Margin::same(14.0);
    ctx.set_style(style);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::same(14.0))
}

pub fn banner_frame(bg: Color32, border: Color32) -> egui::Frame {
    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .rounding(Rounding::same(6.0))
        .inner_margin(Margin::symmetric(12.0, 8.0))
}

pub fn status_badge(ui: &mut egui::Ui, label: &str, fg: Color32, bg: Color32) {
    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg.linear_multiply(0.55)))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(label).size(11.5).strong().color(fg));
        });
}

pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(Color32::WHITE).strong())
            .fill(ACCENT)
            .stroke(Stroke::new(1.0_f32, ACCENT))
            .rounding(Rounding::same(6.0)),
    )
}

pub fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(DANGER).strong())
            .fill(DANGER_SOFT)
            .stroke(Stroke::new(1.0_f32, DANGER))
            .rounding(Rounding::same(6.0)),
    )
}
