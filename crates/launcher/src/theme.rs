use eframe::egui::{self, *};

// Linear design.md tokens. Keep metadata readable on both surface levels.
pub const BG_BASE: Color32 = Color32::from_rgb(15, 16, 17);
pub const BG_CARD: Color32 = Color32::from_rgb(22, 23, 24);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(27, 28, 29);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(35, 37, 42);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(247, 248, 248);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(138, 143, 152);
pub const INK: Color32 = Color32::from_rgb(8, 9, 10);
pub const PRIMARY: Color32 = Color32::from_rgb(94, 106, 210);
pub const ACCENT: Color32 = Color32::from_rgb(130, 143, 255);
pub const SECONDARY: Color32 = Color32::from_rgb(230, 238, 255);
pub const DANGER: Color32 = Color32::from_rgb(255, 77, 77);
pub const SUCCESS: Color32 = SECONDARY;
pub const WARNING: Color32 = SECONDARY;
pub const SUCCESS_SOFT: Color32 = BG_ELEVATED;
pub const ACCENT_SOFT: Color32 = BG_ELEVATED;
pub const WARNING_SOFT: Color32 = BG_ELEVATED;
pub const DANGER_SOFT: Color32 = BG_ELEVATED;
pub const XS: f32 = 4.;
pub const SM: f32 = 8.;
pub const MD: f32 = 12.;
pub const LG: f32 = 16.;
pub const XL: f32 = 24.;
pub const XXL: f32 = 32.;
pub const LABEL: f32 = 12.;
pub const META: f32 = 11.;
pub const SMALL: f32 = 13.;
pub const BODY: f32 = 15.;
pub const HEADLINE: f32 = 19.;
pub const DISPLAY: f32 = 32.;
pub const RADIUS: f32 = 8.;
pub const OUTER: f32 = 20.;
pub const BUTTON: f32 = 40.;
pub const TARGET: f32 = 44.;
pub const INPUT: f32 = 36.;
pub const LINE: f32 = 1.;
pub const MAX_WIDTH: f32 = 1436.;

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Inter Medium".into()))
}
pub fn apply_linear_theme(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes, family) in [
        (
            "Inter",
            include_bytes!("../assets/Inter-400.ttf").as_slice(),
            FontFamily::Proportional,
        ),
        (
            "Inter Medium",
            include_bytes!("../assets/Inter-590.ttf").as_slice(),
            medium(BODY).family,
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes));
        let fallback = fonts.families[&FontFamily::Proportional].clone();
        fonts
            .families
            .entry(family)
            .or_insert(fallback)
            .insert(0, name.into());
    }
    ctx.set_fonts(fonts);
    let mut v = Visuals::dark();
    v.window_fill = BG_CARD;
    v.panel_fill = BG_BASE;
    v.extreme_bg_color = BG_BASE;
    v.faint_bg_color = BG_CARD;
    v.code_bg_color = BG_BASE;
    v.window_rounding = Rounding::same(OUTER);
    v.window_stroke = Stroke::new(LINE, BORDER_SUBTLE);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = DANGER;
    v.text_cursor.stroke.color = ACCENT;
    v.selection.bg_fill = PRIMARY;
    v.selection.stroke = Stroke::new(LINE, Color32::WHITE);
    for (widget, fill, border) in [
        (&mut v.widgets.noninteractive, BG_CARD, BORDER_SUBTLE),
        (&mut v.widgets.inactive, BG_ELEVATED, BORDER_SUBTLE),
        (&mut v.widgets.hovered, BG_CARD, TEXT_MUTED),
        (&mut v.widgets.active, BG_ELEVATED, PRIMARY),
        (&mut v.widgets.open, BG_ELEVATED, PRIMARY),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(LINE, border);
        widget.fg_stroke = Stroke::new(LINE, TEXT_PRIMARY);
        widget.rounding = Rounding::same(RADIUS);
        widget.expansion = 0.;
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(BODY));
        s.text_styles.insert(TextStyle::Button, medium(LABEL));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(SMALL));
        s.text_styles.insert(TextStyle::Heading, medium(DISPLAY));
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(META));
        s.spacing.item_spacing = vec2(MD, SM);
        s.spacing.button_padding = vec2(LG, SM);
        s.spacing.window_margin = Margin::same(XL);
        s.spacing.interact_size.y = XL;
        s.animation_time = 0.15;
    });
}
pub fn heading(ui: &mut Ui, title: &str, description: &str) {
    ui.heading(title);
    ui.label(RichText::new(description).color(TEXT_MUTED).size(SMALL));
    ui.add_space(LG);
}
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_premultiplied(
        ch(a.r(), b.r()),
        ch(a.g(), b.g()),
        ch(a.b(), b.b()),
        ch(a.a(), b.a()),
    )
}

pub(crate) fn transition_progress<T: Copy + Eq + Send + Sync + 'static>(
    ctx: &Context,
    id: Id,
    key: T,
    duration: f64,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let start = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(id, || (key, now - duration));
        if entry.0 != key {
            *entry = (key, now);
        }
        entry.1
    });
    let t = ((now - start) / duration) as f32;
    if t < 1.0 {
        ctx.request_repaint();
    }
    ease_out_cubic(t)
}

/// Sweeping bar for work whose duration is unknown, such as an Android boot.
pub fn indeterminate_bar(ui: &Ui, rect: Rect, color: Color32) {
    ui.ctx().request_repaint();
    let painter = ui.painter();
    painter.rect_filled(rect, rect.height() / 2.0, color.linear_multiply(0.16));
    let cycle = 1.6;
    let t = (ui.input(|i| i.time) % cycle) / cycle;
    let tri = (t * 2.0).min(2.0 - t * 2.0).clamp(0.0, 1.0) as f32;
    let width = rect.width() * 0.3;
    let x = rect.left() + (rect.width() - width) * tri;
    painter.rect_filled(
        Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height())),
        rect.height() / 2.0,
        color,
    );
}

/// Drag-and-drop target. Returns the dropped files that match `extensions`.
pub fn drop_zone(ui: &mut Ui, extensions: &[&str]) -> Option<Vec<std::path::PathBuf>> {
    let matches = |path: &std::path::Path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| extensions.iter().any(|want| ext.eq_ignore_ascii_case(want)))
    };
    let hovered: Vec<std::path::PathBuf> = ui
        .ctx()
        .input(|i| i.raw.hovered_files.iter().filter_map(|f| f.path.clone()).collect());
    let active = !hovered.is_empty() && hovered.iter().all(|path| matches(path));
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "Drop files"));
    let painter = ui.painter();
    painter.rect(
        rect,
        RADIUS,
        if active { PRIMARY } else { BG_CARD },
        Stroke::new(if active { 1.5 } else { LINE }, if active { PRIMARY } else { BORDER_SUBTLE }),
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        if active { "Drop to install" } else { "Drag and drop files here" },
        FontId::proportional(SMALL),
        if active { INK } else { TEXT_MUTED },
    );
    let dropped: Vec<std::path::PathBuf> = ui
        .ctx()
        .input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect::<Vec<_>>()
        })
        .into_iter()
        .filter(|path| matches(path))
        .collect();
    (!dropped.is_empty()).then_some(dropped)
}

pub(crate) fn press(response: &Response) -> f32 {
    let ctx = &response.ctx;
    let id = response.id.with("release");
    let now = ctx.input(|i| i.time);
    if response.enabled() && (response.is_pointer_button_down_on() || response.clicked()) {
        ctx.data_mut(|d| d.insert_temp(id, now));
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        return 1.;
    }
    let Some(start) = ctx.data(|d| d.get_temp::<f64>(id)) else {
        return 0.;
    };
    let t = ((now - start) / 0.18) as f32;
    if t < 1. {
        ctx.request_repaint();
    }
    1. - ease_out_cubic(t)
}

pub fn smooth_toggle(ui: &mut egui::Ui, value: &mut bool, enabled: bool) -> egui::Response {
    let size = vec2(52.0, 28.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(size, sense);
    if enabled && response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, *value, ""));

    let anim_t = ui.ctx().animate_bool(response.id, *value);
    let hover_t = ui
        .ctx()
        .animate_bool(response.id.with("hover"), enabled && response.hovered());
    if (anim_t > 0.0 && anim_t < 1.0) || (hover_t > 0.0 && hover_t < 1.0) {
        ui.ctx().request_repaint();
    }

    if ui.is_rect_visible(rect) {
        let radius = rect.height() / 2.0;
        let off_base = Color32::from_rgb(0x3A, 0x3F, 0x4B);
        let off_rim = Color32::from_rgb(0x5A, 0x62, 0x72);
        let off_bg = lerp_color(off_base, off_rim, hover_t * 0.35);
        let on_bg = lerp_color(ACCENT, SECONDARY, hover_t * 0.25);
        let mut track_color = lerp_color(off_bg, on_bg, anim_t);
        let mut rim_color = lerp_color(off_rim, on_bg, anim_t);
        let mut thumb_color = Color32::WHITE;
        if !enabled {
            track_color = lerp_color(track_color, BG_CARD, 0.55);
            rim_color = lerp_color(rim_color, BG_CARD, 0.55);
            thumb_color = lerp_color(TEXT_MUTED, BG_ELEVATED, 0.35);
        }

        let painter = ui.painter();
        painter.rect_filled(rect, radius, track_color);
        painter.rect_stroke(rect, radius, Stroke::new(1.0_f32, rim_color));
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(2.0),
                radius + 2.0,
                Stroke::new(2.0_f32, PRIMARY),
            );
        }
        let thumb_radius = (rect.height() - 8.0) / 2.0 + press(&response) * 1.5;
        let min_x = rect.left() + radius;
        let max_x = rect.right() - radius;
        let thumb_x = min_x + (max_x - min_x) * anim_t;
        let thumb_center = pos2(thumb_x, rect.center().y);
        if enabled {
            painter.circle_filled(
                thumb_center + vec2(0.0, 1.5),
                thumb_radius,
                Color32::from_black_alpha(70),
            );
        }
        painter.circle_filled(thumb_center, thumb_radius, thumb_color);
    }

    response
}

pub fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::none()
        .fill(BG_CARD)
        .rounding(RADIUS)
        .inner_margin(XL)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        });
}
pub fn banner_frame(bg: Color32, _border: Color32) -> Frame {
    Frame::none()
        .fill(bg)
        .stroke(Stroke::new(LINE, BORDER_SUBTLE))
        .rounding(RADIUS)
        .inner_margin(Margin::symmetric(MD, SM))
}
pub fn status_badge(ui: &mut Ui, label: &str, fg: Color32, bg: Color32) {
    let (fg, bg) = if fg == DANGER {
        (DANGER, BG_BASE)
    } else if fg == ACCENT {
        (INK, SECONDARY)
    } else {
        (TEXT_MUTED, bg)
    };
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::monospace(META), fg);
    let (rect, response) = ui.allocate_exact_size(vec2(text.size().x + LG, XL), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, label));
    ui.painter().rect_filled(rect, XL / 2., bg);
    ui.painter()
        .galley(rect.center() - text.size() / 2., text, fg);
}
fn action(ui: &mut Ui, label: &str, color: Color32, primary: bool, busy: bool) -> Response {
    let bg = if primary {
        TEXT_PRIMARY
    } else {
        Color32::TRANSPARENT
    };
    let text = if busy { Color32::TRANSPARENT } else { color };
    let button = Button::new(RichText::new(label).font(medium(LABEL)).color(text))
        .wrap_mode(TextWrapMode::Extend)
        .min_size(vec2(TARGET, BUTTON))
        .rounding(BUTTON / 2.);
    let surface = ui.painter().add(Shape::Noop);
    let response = ui
        .scope(|ui| {
            let v = ui.visuals_mut();
            v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.active.weak_bg_fill = Color32::TRANSPARENT;
            if primary {
                v.widgets.inactive.bg_stroke = Stroke::NONE;
            }
            ui.add_enabled(!busy, button)
        })
        .inner;
    let pressure = press(&response);
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
        0.12,
    );
    let hovered = if primary { SECONDARY } else { BG_ELEVATED };
    let tint = if primary { INK } else { TEXT_PRIMARY };
    let fill = lerp_color(lerp_color(bg, hovered, hover), tint, pressure * 0.24);
    ui.painter().set(
        surface,
        Shape::rect_filled(response.rect.shrink(pressure * 1.5), BUTTON / 2., fill),
    );
    if busy {
        Spinner::new().color(color).paint_at(
            ui,
            Rect::from_center_size(response.rect.center(), Vec2::splat(20.)),
        );
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, false, format!("{label} in progress"))
        });
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            BUTTON,
            Stroke::new(2_f32, PRIMARY),
        );
    }
    response
}
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    action(ui, label, INK, true, false)
}
pub(crate) fn loading_button(ui: &mut Ui, label: &str, busy: bool, primary: bool) -> Response {
    action(
        ui,
        label,
        if primary { INK } else { TEXT_PRIMARY },
        primary,
        busy,
    )
}
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    action(ui, label, TEXT_PRIMARY, false, false)
}
pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    action(ui, label, DANGER, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_action_keeps_size_and_rotates_until_enabled() {
        let ctx = Context::default();
        apply_linear_theme(&ctx);
        let frame = |time, busy| {
            let mut bounds = Rect::NOTHING;
            let input = RawInput { time: Some(time), ..Default::default() };
            let output = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let response = loading_button(ui, "Import APK", busy, true);
                    assert_eq!(response.enabled(), !busy);
                    bounds = response.rect;
                });
            });
            let arc = output.shapes.into_iter().find_map(|shape| match shape.shape {
                Shape::Path(path) => Some(path.points),
                _ => None,
            });
            (bounds, arc)
        };
        let idle = frame(0., false);
        let starting = frame(0.1, true);
        let waiting = frame(0.3, true);
        assert_eq!(idle.0, starting.0);
        assert_ne!(starting.1.unwrap(), waiting.1.unwrap());
        assert_eq!(idle, frame(0.6, false));
    }
}
pub fn input(text: &mut String) -> egui::TextEdit<'_> {
    TextEdit::singleline(text)
        .margin(Margin::symmetric(MD, SM))
        .min_size(vec2(0., INPUT))
}
