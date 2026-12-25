use crate::state::{LauncherState, NavTab};
use crate::views;
use crate::{
    icons,
    theme::{self, *},
};
use eframe::egui::{self, *};
use root_manager::policy_store::RootDecision;

use std::collections::BTreeSet;

#[derive(Debug, Clone, Default)]
pub struct SmokeTestConfig {
    pub enabled: bool,
    pub verify_views: bool,
}

pub struct LauncherApp {
    pub state: LauncherState,
    pub smoke: SmokeTestConfig,
    pub frame_count: usize,
    pub view_step: usize,
    pub rendered_views: BTreeSet<NavTab>,
    pub webui_rendered: bool,
    pub theme_applied: bool,
}

impl LauncherApp {
    pub fn new(state: LauncherState, smoke: SmokeTestConfig) -> Self {
        Self {
            state,
            smoke,
            frame_count: 0,
            view_step: 0,
            rendered_views: BTreeSet::new(),
            webui_rendered: false,
            theme_applied: false,
        }
    }

    fn render_top_header(&mut self, ctx: &egui::Context) {
        self.state.poll_notifications();
        egui::TopBottomPanel::top("top_header")
            .frame(
                Frame::none()
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(XL, MD)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(BUTTON);
                    let (logo, _) = ui.allocate_exact_size(Vec2::splat(XXL), Sense::hover());
                    icons::mark(ui.painter(), logo.center());
                    ui.label(RichText::new("Android Native Runtime").font(medium(BODY)));
                    ui.add_space(MD);
                    ui.separator();
                    ui.add_space(SM);
                    let (label, tip) = if self.state.android.restarting() {
                        (
                            "Restarting Android…".into(),
                            "Waiting for Android to confirm the new configuration".into(),
                        )
                    } else if self.state.android.booting() {
                        (
                            "Starting Android…".into(),
                            "Waiting for the local Android container to become ready".into(),
                        )
                    } else {
                        match self.state.android.last.as_ref() {
                            Some(status) => (
                                format!("Local Android ready · {}", status.profile),
                                format!(
                                    "Generation {} · profile {} · {}",
                                    status.generation,
                                    status.profile,
                                    if status.rooted { "rooted" } else { "unrooted" }
                                ),
                            ),
                            None => (
                                "Local Android unavailable".to_string(),
                                "Android could not be started; see the status message".to_string(),
                            ),
                        }
                    };
                    if self.state.android.booting() {
                        ui.add(Spinner::new().size(16.).color(ACCENT));
                    }
                    ui.label(RichText::new(label).color(TEXT_MUTED).size(SMALL))
                        .on_hover_text(tip);
                    if let Some(notification) = self.state.notifications.first() {
                        ui.separator();
                        let text = if notification.text.is_empty() {
                            notification.title.clone()
                        } else {
                            format!("{}: {}", notification.title, notification.text)
                        };
                        ui.add(
                            egui::Label::new(RichText::new(text).size(SMALL).color(TEXT_MUTED))
                                .truncate(),
                        )
                        .on_hover_text(format!(
                            "{}\n{}",
                            notification.package, notification.text
                        ));
                    }
                    if self.state.root_cfg.safe_mode {
                        theme::status_badge(ui, "Safe mode", WARNING, WARNING_SOFT);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.state.active_tab == NavTab::PlayStore
                            && theme::secondary_button(ui, "Refresh").clicked()
                        {
                            self.state.play.refresh();
                            ctx.request_repaint();
                        }
                        if self.state.root_cfg.pending_restart {
                            ui.label(RichText::new("Changes pending").size(SMALL).color(WARNING));
                        }
                    });
                });
                if self.state.android.booting() {
                    let bounds = ui.max_rect();
                    theme::indeterminate_bar(
                        ui,
                        Rect::from_min_size(
                            pos2(bounds.left(), bounds.bottom() - 2.),
                            vec2(bounds.width(), 2.),
                        ),
                        ACCENT,
                    );
                }
            });
    }

    fn render_webui(&mut self, ctx: &egui::Context) {
        let Some(module) = self.state.webui_module.clone() else {
            return;
        };
        let mut open = true;
        egui::Window::new(format!("WebUI · {module}"))
            .id(Id::new("module_webui"))
            .open(&mut open)
            .default_size(vec2(880., 620.))
            .resizable(true)
            .show(ctx, |ui| {
                let (ready, init_pid) = match self.state.android.last.as_ref() {
                    Some(status) => (status.ready, status.init_pid),
                    None => (false, 0),
                };
                self.state
                    .webui
                    .configure("com.anr.webui", &[("module", &module)]);
                self.state.webui.note_android(ready, init_pid);
                let runtime = self.state.layout.runtime_dir();
                let profile = self.state.active_profile_id().to_owned();
                self.state
                    .webui
                    .ui(ui, runtime, &profile, ready, (1920, 1080), 160, 60);
            });
        self.webui_rendered = true;
        if !open {
            self.state.close_webui();
        }
    }

    fn render_status_toast(&mut self, ctx: &egui::Context) {
        let id = Id::new("toast_entrance");
        let key = self.state.status_banner.as_ref().map(Id::new);
        let enter = transition_progress(ctx, id, key, 0.16);
        let Some((is_err, msg)) = self.state.status_banner.clone() else {
            return;
        };
        let fg = if is_err { DANGER } else { TEXT_PRIMARY };
        let border = if is_err { DANGER } else { BORDER_SUBTLE };
        egui::Area::new(Id::new("status_toast"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, [-18.0, -18.0 + 8. * (1. - enter)])
            .show(ctx, |ui| {
                ui.set_opacity(0.5 + 0.5 * enter);
                Frame::none()
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::new(LINE, border))
                    .rounding(RADIUS)
                    .shadow(Shadow {
                        offset: vec2(0.0, 6.0),
                        blur: 16.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(110),
                    })
                    .inner_margin(Margin::symmetric(LG, MD))
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::secondary_button(ui, "Dismiss").clicked() {
                                self.state.status_banner = None;
                            }
                            ui.add_space(SM);
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&msg).size(SMALL).color(fg),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                    });
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar_nav")
            .resizable(false)
            .exact_width(XL * 9.)
            .frame(
                Frame::none()
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(MD, LG)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = XS;
                ui.horizontal(|ui| {
                    ui.add_space(MD);
                    ui.label(
                        RichText::new("WORKSPACE")
                            .monospace()
                            .size(META)
                            .color(TEXT_MUTED),
                    );
                });
                ui.add_space(SM);
                ScrollArea::vertical()
                    .id_salt("navigation")
                    .max_height((ui.available_height() - XXL).max(TARGET))
                    .show(ui, |ui| {
                        let mut active_pill: Option<(f32, f32)> = None;
                        for tab in NavTab::ALL {
                            if tab == NavTab::Modules {
                                continue;
                            }
                            let selected = self.state.active_tab == tab
                                || (tab == NavTab::Root
                                    && self.state.active_tab == NavTab::Modules);
                            let label = if tab == NavTab::Root {
                                "Root & Modules"
                            } else {
                                tab.label()
                            };
                            let (r, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), TARGET),
                                Sense::click(),
                            );
                            response.widget_info(|| {
                                WidgetInfo::selected(
                                    WidgetType::SelectableLabel,
                                    true,
                                    selected,
                                    label,
                                )
                            });
                            let p = ui.painter();
                            let hover = ui.ctx().animate_bool_with_time(
                                response.id.with("hover"),
                                response.hovered(),
                                0.12,
                            );
                            let active = ui.ctx().animate_bool_with_time(
                                response.id.with("active"),
                                selected,
                                0.16,
                            );
                            let pressure = press(&response);
                            let bg =
                                lerp_color(BG_CARD.linear_multiply(hover), BG_ELEVATED, active);
                            p.rect_filled(
                                r.shrink(pressure * 1.5),
                                RADIUS,
                                lerp_color(bg, SECONDARY, pressure * 0.18),
                            );
                            if response.has_focus() {
                                p.rect_stroke(r, RADIUS, Stroke::new(LINE, PRIMARY));
                            }
                            if selected {
                                active_pill = Some((r.left() + XS, r.center().y));
                            }
                            let fg = lerp_color(TEXT_MUTED, TEXT_PRIMARY, active.max(hover));
                            icons::navigation(
                                p,
                                r.left_center() + vec2(XL, 0.),
                                tab,
                                lerp_color(fg, ACCENT, active),
                            );
                            p.text(
                                r.left_center() + vec2(TARGET, 0.),
                                Align2::LEFT_CENTER,
                                label,
                                if selected {
                                    medium(SMALL)
                                } else {
                                    FontId::proportional(SMALL)
                                },
                                fg,
                            );
                            if response.clicked() {
                                self.state.active_tab = tab;
                            }
                        }
                        if let Some((pill_x, target_y)) = active_pill {
                            let anim_y = ui.ctx().animate_value_with_time(
                                Id::new("sidebar_active_pill_y"),
                                target_y,
                                0.18,
                            );
                            if (anim_y - target_y).abs() > 0.25 {
                                ui.ctx().request_repaint();
                            }
                            ui.painter().rect_filled(
                                Rect::from_center_size(pos2(pill_x, anim_y), vec2(2.5, LG)),
                                XS,
                                PRIMARY,
                            );
                        }
                    });
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(MD);
                        let active = self
                            .state
                            .profiles
                            .iter()
                            .find(|p| p.active)
                            .map(|p| p.name.as_str())
                            .unwrap_or("Default");
                        ui.add(
                            Label::new(RichText::new(active).size(SMALL).color(TEXT_MUTED))
                                .truncate(),
                        )
                        .on_hover_text(format!("Active profile: {active}"));
                    });
                });
            });
    }

    fn render_live_su_modal(&mut self, ctx: &egui::Context) {
        let pending = self.state.pending_prompts();
        let Some(req) = pending.first().cloned() else {
            return;
        };

        egui::Window::new("Root access request")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Package '{}' is requesting root access",
                        req.package_name
                    ))
                    .strong()
                    .color(TEXT_PRIMARY),
                );
                ui.add_space(4.0);
                ui.label(format!("Profile: {}", req.profile_id));
                ui.label(format!("UID: {}", req.uid));
                ui.label(egui::RichText::new(format!("Command: {}", req.command)).monospace());
                ui.add_space(6.0);
                ui.checkbox(
                    &mut self.state.prompt_remember,
                    "Remember this decision for this package",
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let remember = self.state.prompt_remember;
                    if theme::primary_button(ui, "Allow").clicked() {
                        if let Err(e) =
                            self.state
                                .resolve_prompt(&req, RootDecision::Allow, remember)
                        {
                            self.state.set_status(true, e.to_string());
                        }
                    }
                    if theme::danger_button(ui, "Deny").clicked() {
                        if let Err(e) =
                            self.state
                                .resolve_prompt(&req, RootDecision::Deny, remember)
                        {
                            self.state.set_status(true, e.to_string());
                        }
                    }
                });
            });
    }

    fn render_active_view(&mut self, ui: &mut egui::Ui) {
        let tab = self.state.active_tab;
        self.rendered_views.insert(tab);
        match tab {
            NavTab::Apps => views::apps::render(ui, &mut self.state),
            NavTab::PlayStore => views::playstore::render(ui, &mut self.state),
            NavTab::Images => views::images::render(ui, &mut self.state),
            NavTab::Runtime => views::runtime::render(ui, &mut self.state),
            NavTab::Root | NavTab::Modules => views::root::render(ui, &mut self.state),
            NavTab::Profiles => views::profiles::render(ui, &mut self.state),
            NavTab::Diagnostics => views::diagnostics::render(ui, &mut self.state),
            NavTab::Recovery => views::recovery::render(ui, &mut self.state),
        }
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_android(ctx);
        self.state.poll_package(ctx);
        self.state.poll_pms_sync(ctx);
        self.state.poll_image_job(ctx);
        if !self.theme_applied {
            theme::apply_linear_theme(ctx);
            self.theme_applied = true;
            ctx.request_repaint();
            return;
        }

        if self.smoke.enabled && self.smoke.verify_views {
            if self.view_step < NavTab::ALL.len() {
                self.state.active_tab = NavTab::ALL[self.view_step];
            }
            if self.view_step == 1 {
                self.state.open_webui("smoke");
            }
        }

        self.render_top_header(ctx);
        self.render_sidebar(ctx);

        let tab = self.state.active_tab;
        CentralPanel::default()
            .frame(Frame::none().fill(BG_BASE).inner_margin(if tab == NavTab::PlayStore {
                Margin::ZERO
            } else {
                Margin {
                    right: MD,
                    bottom: MD,
                    ..Default::default()
                }
            }))
            .show(ctx, |ui| {
                let panel = ui.max_rect();
                ui.painter().rect_filled(panel, OUTER, BG_BASE);
                let margin = if panel.width() > XL * 32. { XXL } else { LG };
                let transition_id = Id::new("active_tab_transition");
                let eased = if self.smoke.enabled {
                    1.0
                } else {
                    transition_progress(ctx, transition_id, tab, 0.18)
                };
                if tab == NavTab::PlayStore {
                    // The embedded display owns the whole panel, edge to edge.
                    self.render_active_view(ui);
                    return;
                }
                Frame::none().inner_margin(margin).show(ui, |ui| {
                    ScrollArea::vertical()
                        .id_salt(tab.label())
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(MAX_WIDTH));
                            if eased < 1.0 {
                                ui.add_space((1.0 - eased) * 10.0);
                                ui.set_opacity(0.35 + 0.65 * eased);
                            }
                            self.render_active_view(ui);
                        });
                });
            });

        self.render_webui(ctx);
        self.render_live_su_modal(ctx);
        self.render_status_toast(ctx);

        self.frame_count += 1;

        if self.smoke.enabled {
            if self.smoke.verify_views {
                self.view_step += 1;
                if self.view_step >= NavTab::ALL.len()
                    && self.rendered_views.len() == NavTab::ALL.len()
                    && self.webui_rendered
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    ctx.request_repaint();
                }
            } else if self.frame_count >= 2 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use application_storage::layout::StorageLayout;

    #[test]
    fn all_views_fit_the_minimum_window_content_width() {
        let home = tempfile::tempdir().unwrap();
        let state =
            LauncherState::open_with_layout(StorageLayout::new(home.path().join("anr"))).unwrap();
        let mut app = LauncherApp::new(state, SmokeTestConfig::default());
        let ctx = Context::default();
        theme::apply_linear_theme(&ctx);
        for tab in NavTab::ALL {
            app.state.active_tab = tab;
            // Allow two passes for egui grids to measure labels before layout.
            let mut width = 0.0;
            let available = 960.0 - XL * 9.0 - MD - LG * 2.0;
            for _ in 0..2 {
                let _ = ctx.run(RawInput::default(), |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.scope(|ui| {
                            ui.set_max_width(available);
                            app.render_active_view(ui);
                            width = ui.min_rect().width();
                        });
                    });
                });
            }
            assert!(
                width <= available + LINE,
                "{tab:?} used {width} of {available}"
            );
        }
    }
}
