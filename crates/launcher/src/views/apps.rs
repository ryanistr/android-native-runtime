//! App ribbon and focused stage inspired by AZenith ZXGameSpace (e574fdf).
use crate::{
    icons,
    state::{LauncherState, NavTab},
    theme::{self, *},
};
use eframe::egui::{self, *};
use package_manager::PackageManager;
use std::path::PathBuf;
fn importer(ui: &mut Ui, state: &mut LauncherState) {
    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::BUTTON);
            ui.label(
                egui::RichText::new("Import package")
                    .font(theme::medium(theme::HEADLINE))
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(ui, "Close").clicked() {
                    state.import_open = false;
                }
                if theme::secondary_button(ui, "Rescan files").clicked() {
                    if let Err(e) = state.sync_pms() {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });
        ui.add_space(theme::SM);
        ui.columns(2, |cols| {
            for (col, label, value, hint) in [
                (0, "Base APK", &mut state.app_apk_input, "/path/to/base.apk"),
                (
                    1,
                    "Split APKs",
                    &mut state.app_splits_input,
                    "Optional, separated by commas",
                ),
            ] {
                let ui = &mut cols[col];
                ui.label(egui::RichText::new(label).font(theme::medium(theme::SMALL)));
                ui.add(
                    theme::input(value)
                        .desired_width(f32::INFINITY)
                        .hint_text(hint),
                );
            }
        });
        ui.add_space(theme::SM);
        ui.horizontal(|ui| {
            let paths = parse_apk_inputs(&state.app_apk_input, &state.app_splits_input);
            if theme::secondary_button(ui, "Browse…").clicked() {
                if let Some(file) = super::installer::pick_file("*.apk") {
                    state.app_apk_input = file;
                } else {
                    state.set_status(
                        true,
                        "No file selected. Enter a path or use Zenity or KDialog.",
                    );
                }
            }
            ui.add_enabled_ui(!state.app_apk_input.trim().is_empty(), |ui| {
                if theme::primary_button(ui, "Import APK").clicked() {
                    if let Err(e) = state.install_app(&paths) {
                        state.set_status(true, e.to_string());
                    }
                }
                if theme::secondary_button(ui, "Update existing").clicked() {
                    if let Err(e) = state.update_app(&paths) {
                        state.set_status(true, e.to_string());
                    }
                }
            });
        });
    });

    ui.add_space(theme::LG);
}
fn remove_dialog(ui: &mut Ui, state: &mut LauncherState) {
    if let Some(package) = state.confirm_remove.clone() {
        egui::Window::new("Remove application?")
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label(format!("Delete {package} and its local saves?"));
                ui.horizontal(|ui| {
                    if theme::secondary_button(ui, "Cancel").clicked() {
                        state.confirm_remove = None;
                    }
                    if theme::danger_button(ui, "Delete files").clicked() {
                        state.confirm_remove = None;
                        if let Err(e) = state.remove_app(&package) {
                            state.set_status(true, e.to_string());
                        }
                    }
                });
            });
    }
}

fn parse_apk_inputs(base: &str, splits: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let b = base.trim();
    if !b.is_empty() {
        out.push(PathBuf::from(b));
    }
    for s in splits.split(',') {
        let t = s.trim();
        if !t.is_empty() {
            out.push(PathBuf::from(t));
        }
    }
    out
}

fn name(pkg: &str) -> String {
    match pkg {
        "com.android.vending" => return "Play Store".into(),
        "com.google.android.gms" => return "Google Play Services".into(),
        "io.github.vvb2060.keyattestation" => return "Key Attestation".into(),
        _ => {}
    }
    let mut text = pkg.rsplit('.').next().unwrap_or(pkg).replace('_', " ");
    if let Some(first) = text.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    text
}

fn display_name(state: &LauncherState, pkg: &str) -> String {
    if matches!(
        pkg,
        "com.android.vending"
            | "com.google.android.gms"
            | "io.github.vvb2060.keyattestation"
    ) {
        return name(pkg);
    }
    state
        .artwork
        .label(pkg)
        .map(str::to_string)
        .unwrap_or_else(|| name(pkg))
}

// Draw the backdrop in screen coordinates. No game artwork or assets are bundled.
fn waves(ui: &Ui, r: Rect) {
    let p = ui.painter().with_clip_rect(r.shrink(2.));
    for i in 0..62 {
        let t = i as f32 / 61.;
        let points = (0..=112)
            .map(|n| {
                let x = n as f32 / 112.;
                let y = 0.66
                    + 0.44 * (1.0 - x * 5.0).max(0.0).powi(2)
                    + 0.55 * t
                    + (x * 7.2 + t * 2.6).sin() * 0.24
                    + (x * 4.0 - t * 2.).cos() * 0.12
                    - x * t * 0.65;
                pos2(
                    r.left() + r.width() * (0.35 + 0.67 * x),
                    r.top() + r.height() * y,
                )
            })
            .collect();
        p.add(Shape::line(
            points,
            Stroke::new(
                1.15_f32,
                Color32::from_rgba_unmultiplied(
                    127,
                    139,
                    255,
                    (155. - (t - 0.48).abs() * 255.) as u8,
                ),
            ),
        ));
    }
}

fn transition_progress<T: Copy + Eq + Send + Sync + 'static>(
    ctx: &egui::Context,
    id: egui::Id,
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
    let elapsed = (now - start).max(0.0);
    let t = (elapsed / duration) as f32;
    if t < 1.0 {
        ctx.request_repaint();
    }
    theme::ease_out_cubic(t)
}

fn stage_transition(ctx: &egui::Context, stage: usize) -> (f32, f32) {
    const DURATION: f64 = 0.16;
    let now = ctx.input(|i| i.time);
    let (dir, start) = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(
            egui::Id::new("apps_stage_transition"),
            || (stage, 1.0_f32, now - DURATION),
        );
        if entry.0 != stage {
            let dir = if stage > entry.0 { 1.0_f32 } else { -1.0_f32 };
            *entry = (stage, dir, now);
        }
        (entry.1, entry.2)
    });
    let elapsed = (now - start).max(0.0);
    let t = (elapsed / DURATION) as f32;
    if t < 1.0 {
        ctx.request_repaint();
    }
    (theme::ease_out_cubic(t), dir)
}

fn tile(
    ui: &mut Ui,
    label: &str,
    icon: Option<NavTab>,
    artwork: Option<&TextureHandle>,
    selected: bool,
) -> Response {
    let size = if selected { 82. } else { 58. };
    let (r, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let icon_rect = r;
    let sel_t = ui.ctx().animate_bool(response.id.with("sel"), selected);
    let hover_t = ui
        .ctx()
        .animate_bool(response.id.with("hov"), response.hovered());
    if (sel_t > 0.0 && sel_t < 1.0) || (hover_t > 0.0 && hover_t < 1.0) {
        ui.ctx().request_repaint();
    }
    let fill = theme::lerp_color(
        theme::lerp_color(BG_CARD, BG_ELEVATED, hover_t),
        PRIMARY,
        sel_t,
    );
    let stroke_t = sel_t.max(if response.has_focus() { 1.0 } else { 0.0 });
    let stroke_color = theme::lerp_color(BORDER_SUBTLE, ACCENT, stroke_t);
    let p = ui.painter();
    p.rect_filled(r, 14., fill);
    p.rect_stroke(r, 14., Stroke::new(LINE, stroke_color));
    if let Some(tab) = icon {
        icons::navigation(p, icon_rect.center(), tab, TEXT_PRIMARY);
    } else {
        draw_icon(ui, icon_rect.shrink(4.), artwork);
    }
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, label));
    response.on_hover_text(label)
}

fn draw_icon(ui: &Ui, r: Rect, art: Option<&TextureHandle>) {
    if let Some(texture) = art {
        Image::new(texture).rounding(10.).paint_at(ui, r);
    } else {
        icons::navigation(ui.painter(), r.center(), NavTab::Apps, TEXT_MUTED);
    }
}

fn vertical(ui: &mut Ui, state: &mut LauncherState) {
    ui.add(
        theme::input(&mut state.app_search)
            .hint_text("Search apps")
            .desired_width(f32::INFINITY),
    );
    let query = state.app_search.to_lowercase();
    let mut count = 0;
    for (i, app) in state.apps.clone().into_iter().enumerate() {
        if !app.package_name.to_lowercase().contains(&query) {
            continue;
        }
        count += 1;
        ui.separator();
        let row_id = ui.make_persistent_id(("app_row", &app.package_name));
        let bg_slot = ui.painter().add(Shape::Noop);
        let row_resp = ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(48.), Sense::hover());
            draw_icon(ui, r, state.artwork.get(&app.package_name));
            ui.allocate_ui_with_layout(
                vec2((ui.available_width() - 205.).max(120.), 54.),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add(
                        Label::new(RichText::new(display_name(state, &app.package_name)).font(medium(BODY)))
                            .truncate(),
                    );
                    ui.add(
                        Label::new(
                            RichText::new(format!(
                                "{}  ·  v{}",
                                app.package_name, app.version_name
                            ))
                            .color(TEXT_MUTED)
                            .size(SMALL),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&app.package_name);
                },
            );
            if theme::secondary_button(
                ui,
                if state.app_stage == i + 1 {
                    "Close"
                } else {
                    "Manage"
                },
            )
            .clicked()
            {
                state.app_stage = if state.app_stage == i + 1 { 0 } else { i + 1 };
            }
            if theme::primary_button(ui, "Launch").clicked() {
                if let Err(e) = state.launch_app(&app.package_name) {
                    state.set_status(true, e.to_string());
                }
            }
        });
        let row_rect = row_resp.response.rect.expand2(vec2(XS, 2.));
        let is_selected = state.app_stage == i + 1;
        let is_hovered = ui.rect_contains_pointer(row_rect);
        let sel_t = ui.ctx().animate_bool(row_id.with("sel"), is_selected);
        let hover_t = ui.ctx().animate_bool(row_id.with("hov"), is_hovered);
        if (sel_t > 0.0 && sel_t < 1.0) || (hover_t > 0.0 && hover_t < 1.0) {
            ui.ctx().request_repaint();
        }
        let row_bg = theme::lerp_color(
            theme::lerp_color(Color32::TRANSPARENT, BG_CARD, hover_t),
            BG_ELEVATED,
            sel_t,
        );
        if row_bg.a() > 0 {
            ui.painter()
                .set(bg_slot, Shape::rect_filled(row_rect, RADIUS, row_bg));
        }
        if state.app_stage == i + 1 {
            let (stage_eased, _) = stage_transition(ui.ctx(), state.app_stage);
            ui.scope(|ui| {
                if stage_eased < 1.0 {
                    ui.add_space((1.0 - stage_eased) * 6.0);
                    ui.set_opacity(0.35 + 0.65 * stage_eased);
                }
                if theme::secondary_button(ui, "Shortcut").clicked() {
                    if let Err(e) = state.generate_desktop_shortcut(&app.package_name) {
                        state.set_status(true, e.to_string());
                    }
                }
                management(ui, state, app);
            });
        }
    }
    if count == 0 {
        ui.label(if state.apps.is_empty() {
            "Import a signed APK to add your first app."
        } else {
            "No matching apps."
        });
    }
    remove_dialog(ui, state);
}

pub fn render(ui: &mut Ui, state: &mut LauncherState) {
    state.artwork.poll(ui.ctx());
    let profile = state.active_profile_id().to_owned();
    ui.horizontal(|ui| {
        ui.heading("App list");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::primary_button(ui, "Import APK").clicked() {
                state.import_open = !state.import_open;
            }
            if theme::secondary_button(ui, "Profiles").clicked() {
                state.active_tab = NavTab::Profiles;
            }
            if theme::secondary_button(ui, if state.vertical_list { "Tiles" } else { "List" })
                .clicked()
            {
                if let Err(e) = state.set_list_view(!state.vertical_list) {
                    state.set_status(true, e.to_string());
                }
            }
            ComboBox::from_id_salt("quick_profile")
                .selected_text(
                    state
                        .profiles
                        .iter()
                        .find(|p| p.id == profile)
                        .map(|p| p.name.as_str())
                        .unwrap_or(&profile),
                )
                .show_ui(ui, |ui| {
                    for item in state.profiles.clone() {
                        if ui
                            .selectable_label(item.id == profile, &item.name)
                            .clicked()
                            && item.id != profile
                        {
                            if let Err(err) = state.switch_profile(&item.id) {
                                state.set_status(true, err.to_string());
                            }
                        }
                    }
                });
        });
    });
    ui.add_space(MD);
    if state.active_profile_id() != profile {
        return;
    }
    if state.import_open {
        importer(ui, state);
    }
    let mode_eased = transition_progress(
        ui.ctx(),
        egui::Id::new("apps_view_mode_transition"),
        state.vertical_list,
        0.18,
    );
    ui.scope(|ui| {
        if mode_eased < 1.0 {
            ui.add_space((1.0 - mode_eased) * 8.0);
            ui.set_opacity(0.35 + 0.65 * mode_eased);
        }
        if state.vertical_list {
            vertical(ui, state);
        } else {
            render_tiles(ui, state);
        }
    });
}

fn render_tiles(ui: &mut Ui, state: &mut LauncherState) {
    let grid = state.apps.len() + 1;
    state.app_stage = state.app_stage.min(grid);
    if state.active_tab == NavTab::Apps
        && !ui.ctx().wants_keyboard_input()
        && !state.import_open
        && state.confirm_remove.is_none()
    {
        if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
            state.app_stage = (state.app_stage + 1) % (grid + 1);
        }
        if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
            state.app_stage = (state.app_stage + grid) % (grid + 1);
        }
    }
    ScrollArea::horizontal()
        .id_salt("app_tiles")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(92.);
                ui.spacing_mut().item_spacing.x = MD;
                for i in 0..=grid {
                    let (title, icon) = if i == 0 {
                        ("Overview", Some(NavTab::Modules))
                    } else if i == grid {
                        ("All apps", Some(NavTab::Apps))
                    } else {
                        (state.apps[i - 1].package_name.as_str(), None)
                    };
                    let selected = state.app_stage == i;
                    let label = if icon.is_some() {
                        title.to_string()
                    } else {
                        display_name(state, title)
                    };
                    let response = tile(
                        ui,
                        &label,
                        icon,
                        state.artwork.get(title),
                        selected,
                    );
                    if selected
                        && ui.input(|i| {
                            i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowRight)
                        })
                    {
                        response.scroll_to_me(Some(Align::Center));
                    }
                    if response.clicked() {
                        state.app_stage = i;
                    }
                }
            });
        });
    ui.add_space(MD);
    if state.app_stage == grid {
        ui.add(
            theme::input(&mut state.app_search)
                .hint_text("Search by package name")
                .desired_width(f32::INFINITY),
        );
        let query = state.app_search.to_lowercase();
        let mut count = 0;
        ui.horizontal_wrapped(|ui| {
            for (index, app) in state.apps.clone().into_iter().enumerate() {
                if !app.package_name.to_lowercase().contains(&query) {
                    continue;
                }
                count += 1;
                ui.allocate_ui_with_layout(
                    vec2(126., 96.),
                    Layout::top_down(Align::Center),
                    |ui| {
                        let title = display_name(state, &app.package_name);
                        if tile(
                            ui,
                            &title,
                            None,
                            state.artwork.get(&app.package_name),
                            false,
                        )
                        .clicked()
                        {
                            state.app_stage = index + 1;
                        }
                        ui.add(Label::new(title).truncate())
                            .on_hover_text(&app.package_name);
                    },
                );
            }
        });
        if count == 0 {
            ui.label(RichText::new("No matching apps in this profile.").color(TEXT_MUTED));
        }
        return;
    }
    let (stage_eased, stage_dir) = stage_transition(ui.ctx(), state.app_stage);
    let current = state
        .app_stage
        .checked_sub(1)
        .and_then(|i| state.apps.get(i))
        .cloned();
    let width = ui.available_width();
    let rect = Rect::from_min_size(
        ui.cursor().min,
        vec2(width, if width < 800. { 176. } else { 214. }),
    );
    ui.painter()
        .rect(rect, 16., BG_CARD, Stroke::new(LINE, BORDER_SUBTLE));
    waves(ui, rect);
    let slide_x = stage_dir * (1.0 - stage_eased) * 14.0;
    let hero_rect = rect.shrink(XL).translate(vec2(slide_x, 0.0));
    ui.allocate_new_ui(UiBuilder::new().max_rect(hero_rect), |ui| {
        ui.set_clip_rect(rect.shrink(2.0));
        if stage_eased < 1.0 {
            ui.set_opacity(0.35 + 0.65 * stage_eased);
        }
        ui.set_max_width(width * 0.6);
        if let Some(app) = &current {
            ui.label(
                RichText::new(format!("{}   /   v{}", app.abi, app.version_name))
                    .size(SMALL)
                    .color(SECONDARY),
            );
            ui.add(
                Label::new(RichText::new(display_name(state, &app.package_name)).font(medium(DISPLAY))).truncate(),
            );
            ui.add(Label::new(RichText::new(&app.package_name).color(TEXT_MUTED)).truncate())
                .on_hover_text(&app.package_name);
            ui.add_space(SM);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Launch").clicked() {
                    if let Err(err) = state.launch_app(&app.package_name) {
                        state.set_status(true, err.to_string());
                    }
                }
                if theme::secondary_button(ui, "Shortcut").clicked() {
                    if let Err(err) = state.generate_desktop_shortcut(&app.package_name) {
                        state.set_status(true, err.to_string());
                    }
                }
            });
        } else {
            ui.label(
                RichText::new(format!(
                    "{}   /   {} apps",
                    state
                        .profiles
                        .iter()
                        .find(|p| p.active)
                        .map(|p| p.name.as_str())
                        .unwrap_or("Default"),
                    state.apps.len()
                ))
                .color(SECONDARY)
                .font(medium(SMALL)),
            );
            ui.label(
                RichText::new(if state.apps.is_empty() {
                    "Add your first app"
                } else {
                    "Your apps"
                })
                .font(medium(DISPLAY)),
            );
            ui.add_space(SM);
            if state.apps.is_empty() {
                if theme::primary_button(ui, "Choose APK").clicked() {
                    state.import_open = true;
                }
            } else if theme::primary_button(ui, "Browse all").clicked() {
                state.app_stage = grid;
            }
        }
    });
    ui.advance_cursor_after_rect(rect);
    ui.add_space(LG);
    ui.scope(|ui| {
        if stage_eased < 1.0 {
            ui.add_space((1.0 - stage_eased) * 6.0);
            ui.set_opacity(0.35 + 0.65 * stage_eased);
        }
        if let Some(app) = current {
            management(ui, state, app);
        } else {
            ui.columns(2, |cols| {
                for (col, tab, title, detail) in [
                    (
                        0,
                        NavTab::Profiles,
                        "Profiles",
                        format!("{} available", state.profiles.len()),
                    ),
                    (
                        1,
                        NavTab::Runtime,
                        "Display preferences",
                        format!(
                            "{}   ·   {} FPS",
                            state.hw_cfg.resolution, state.hw_cfg.fps_limit
                        ),
                    ),
                ] {
                    let ui = &mut cols[col];
                    let (r, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 78.), Sense::click());
                    let hover_t = ui
                        .ctx()
                        .animate_bool(response.id.with("hov"), response.hovered());
                    if hover_t > 0.0 && hover_t < 1.0 {
                        ui.ctx().request_repaint();
                    }
                    let fill = theme::lerp_color(BG_CARD, BG_ELEVATED, hover_t);
                    let p = ui.painter();
                    p.rect(r, 12., fill, Stroke::new(LINE, BORDER_SUBTLE));
                    icons::navigation(p, r.left_center() + vec2(30., 0.), tab, ACCENT);
                    p.text(
                        r.left_center() + vec2(56., -11.),
                        Align2::LEFT_CENTER,
                        title,
                        medium(BODY),
                        TEXT_PRIMARY,
                    );
                    p.text(
                        r.left_center() + vec2(56., 11.),
                        Align2::LEFT_CENTER,
                        detail,
                        FontId::proportional(SMALL),
                        TEXT_MUTED,
                    );
                    if response.clicked() {
                        state.active_tab = tab;
                    }
                }
            });
        }
    });
    remove_dialog(ui, state);
}

fn management(
    ui: &mut Ui,
    state: &mut LauncherState,
    app: application_storage::app_storage::AppRecord,
) {
    let profile = state.active_profile_id().to_owned();
    if app.profile_id == profile {
        ui.horizontal_wrapped(|ui| {
            ui.label("Share with");
            for other in state
                .profiles
                .clone()
                .into_iter()
                .filter(|v| v.id != profile)
            {
                let pm = PackageManager::new();
                match pm.is_shared(&state.db, &app.package_name, &other.id) {
                    Ok(mut grant) => {
                        if ui.checkbox(&mut grant, &other.name).changed() {
                            if let Err(err) = pm.share_app(
                                &state.db,
                                &profile,
                                &app.package_name,
                                &other.id,
                                grant,
                            ) {
                                state.set_status(true, err.to_string());
                            }
                        }
                    }
                    Err(err) => state.set_status(true, err.to_string()),
                }
            }
            if theme::danger_button(ui, "Remove").clicked() {
                state.confirm_remove = Some(app.package_name);
            }
        });
        ui.label(
            RichText::new("Share the local inventory entry only. Saves stay with the owner.")
                .size(SMALL)
                .color(TEXT_MUTED),
        );
    } else {
        ui.label(format!(
            "Shared by {}. Updates and removal stay with the owner.",
            state
                .profiles
                .iter()
                .find(|p| p.id == app.profile_id)
                .map(|p| p.name.as_str())
                .unwrap_or("another profile")
        ));
    }
}
