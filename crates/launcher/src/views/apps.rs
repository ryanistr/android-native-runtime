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
    let mut text = pkg.rsplit('.').next().unwrap_or(pkg).replace('_', " ");
    if let Some(first) = text.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    text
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

fn tile(
    ui: &mut Ui,
    label: &str,
    icon: Option<NavTab>,
    artwork: Option<&TextureHandle>,
    selected: bool,
) -> Response {
    let size = if selected { 82. } else { 58. };
    let (r, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let p = ui.painter();
    p.rect_filled(
        r,
        14.,
        if selected {
            PRIMARY
        } else if response.hovered() {
            BG_ELEVATED
        } else {
            BG_CARD
        },
    );
    p.rect_stroke(
        r,
        14.,
        Stroke::new(
            LINE,
            if selected || response.has_focus() {
                ACCENT
            } else {
                BORDER_SUBTLE
            },
        ),
    );
    if let Some(tab) = icon {
        icons::navigation(p, r.center(), tab, TEXT_PRIMARY);
    } else {
        draw_icon(ui, r.shrink(4.), artwork);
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
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(48.), Sense::hover());
            draw_icon(ui, r, state.artwork.get(&app.package_name));
            ui.allocate_ui_with_layout(
                vec2((ui.available_width() - 205.).max(120.), 54.),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add(
                        Label::new(RichText::new(name(&app.package_name)).font(medium(BODY)))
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
            if ui
                .add_enabled(false, Button::new("Launch"))
                .on_disabled_hover_text(application_storage::images::BOOT_BLOCKER)
                .clicked()
            {
                if let Err(e) = state.launch_app(&app.package_name) {
                    state.set_status(true, e.to_string());
                }
            }
        });
        if state.app_stage == i + 1 {
            if ui
                .add_enabled(false, Button::new("Shortcut"))
                .on_disabled_hover_text(application_storage::images::BOOT_BLOCKER)
                .clicked()
            {
                if let Err(e) = state.generate_desktop_shortcut(&app.package_name) {
                    state.set_status(true, e.to_string());
                }
            }
            management(ui, state, app);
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
    if state.vertical_list {
        return vertical(ui, state);
    }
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
                    let response = tile(
                        ui,
                        &if icon.is_some() {
                            title.to_string()
                        } else {
                            name(title)
                        },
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
            for (index, app) in state.apps.iter().enumerate() {
                if !app.package_name.to_lowercase().contains(&query) {
                    continue;
                }
                count += 1;
                ui.allocate_ui_with_layout(
                    vec2(126., 96.),
                    Layout::top_down(Align::Center),
                    |ui| {
                        let title = name(&app.package_name);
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
    ui.allocate_new_ui(UiBuilder::new().max_rect(rect.shrink(XL)), |ui| {
        ui.set_max_width(width * 0.6);
        if let Some(app) = &current {
            ui.label(
                RichText::new(format!("{}   /   v{}", app.abi, app.version_name))
                    .size(SMALL)
                    .color(SECONDARY),
            );
            ui.add(
                Label::new(RichText::new(name(&app.package_name)).font(medium(DISPLAY))).truncate(),
            );
            ui.add(Label::new(RichText::new(&app.package_name).color(TEXT_MUTED)).truncate())
                .on_hover_text(&app.package_name);
            ui.add_space(SM);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(false, Button::new("Launch"))
                    .on_disabled_hover_text(application_storage::images::BOOT_BLOCKER)
                    .clicked()
                {
                    if let Err(err) = state.launch_app(&app.package_name) {
                        state.set_status(true, err.to_string());
                    }
                }
                if ui
                    .add_enabled(false, Button::new("Shortcut"))
                    .on_disabled_hover_text(application_storage::images::BOOT_BLOCKER)
                    .clicked()
                {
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
                let p = ui.painter();
                p.rect(
                    r,
                    12.,
                    if response.hovered() {
                        BG_ELEVATED
                    } else {
                        BG_CARD
                    },
                    Stroke::new(LINE, BORDER_SUBTLE),
                );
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
