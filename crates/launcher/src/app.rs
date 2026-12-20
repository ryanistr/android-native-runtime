use crate::state::{LauncherState, NavTab};
use crate::views;
use crate::{
    icons,
    theme::{self, *},
};
use eframe::egui::{self, *};
use root_manager::policy_store::RootDecision;
use runtime_core::lifecycle::DaemonState;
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
            theme_applied: false,
        }
    }

    fn render_top_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_header")
            .frame(Frame::none().fill(BG_BASE).inner_margin(Margin::symmetric(XL,MD)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(BUTTON);
                    let (logo,_) = ui.allocate_exact_size(Vec2::splat(XXL),Sense::hover());
                    icons::mark(ui.painter(),logo.center());
                    ui.label(RichText::new("Android Native Runtime").font(medium(BODY)));
                    ui.add_space(MD);
                    ui.separator();
                    ui.add_space(SM);
                    // DaemonState badge
                    let d_state = self.state.daemon.state().clone();
                    let (d_label, d_fg, d_bg) = match d_state {
                        DaemonState::Stopped => ("Daemon: Stopped", TEXT_MUTED, theme::BG_ELEVATED),
                        DaemonState::Initializing => ("Daemon: Initializing", WARNING, WARNING_SOFT),
                        DaemonState::Ready => ("Daemon: Ready", SUCCESS, SUCCESS_SOFT),
                        DaemonState::Active => ("Daemon: Active", ACCENT, ACCENT_SOFT),
                        DaemonState::Idle => ("Daemon: Idle", TEXT_MUTED, theme::BG_ELEVATED),
                        DaemonState::Stopping => ("Daemon: Stopping", WARNING, WARNING_SOFT),
                        DaemonState::SafeMode => ("Daemon: SafeMode", DANGER, DANGER_SOFT),
                    };
                    theme::status_badge(ui, d_label, d_fg, d_bg);

                    // Active profile badge
                    let prof_label = format!(
                        "Profile: {} ({})",
                        self.state.active_profile_id(),
                        if self.state.root_enabled { "rooted" } else { "unrooted" }
                    );
                    theme::status_badge(ui, &prof_label, ACCENT, ACCENT_SOFT);

                    // SafeMode badge
                    if self.state.root_cfg.safe_mode {
                        theme::status_badge(ui, "SAFE MODE", DANGER, DANGER_SOFT);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if matches!(
                            self.state.daemon.state(),
                            DaemonState::Stopped | DaemonState::SafeMode
                        ) {
                            if theme::primary_button(ui, "Start Runtime").clicked() {
                                if let Err(e) = self.state.start_runtime() {
                                    self.state.set_status(true, e.to_string());
                                }
                            }
                        } else {
                            if theme::secondary_button(ui, "Stop").clicked() {
                                if let Err(e) = self.state.stop_runtime() {
                                    self.state.set_status(true, e.to_string());
                                }
                            }
                            if theme::secondary_button(ui, "Restart").clicked() {
                                if let Err(e) = self.state.restart_runtime() {
                                    self.state.set_status(true, e.to_string());
                                }
                            }
                        }
                    });
                });

                // pending_restart banner
                if self.state.root_cfg.pending_restart {
                    ui.add_space(6.0);
                    theme::banner_frame(WARNING_SOFT, WARNING).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    "Configuration, root, or module changes require a runtime restart.",
                                )
                                .color(WARNING)
                                .strong(),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if theme::primary_button(ui, "Restart Runtime").clicked() {
                                    if let Err(e) = self.state.restart_runtime() {
                                        self.state.set_status(true, e.to_string());
                                    }
                                }
                            });
                        });
                    });
                }

                // Status / error banner
                if let Some((is_err, msg)) = self.state.status_banner.clone() {
                    ui.add_space(6.0);
                    let (fg, bg) = if is_err {
                        (DANGER, DANGER_SOFT)
                    } else {
                        (SUCCESS, SUCCESS_SOFT)
                    };
                    theme::banner_frame(bg, fg).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.allocate_ui(vec2(ui.available_width()-XL*5.,BUTTON),|ui|{ui.add(egui::Label::new(egui::RichText::new(&msg).color(fg)).truncate()).on_hover_text(msg);});
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if theme::secondary_button(ui, "Dismiss").clicked() {
                                    self.state.status_banner = None;
                                }
                            });
                        });
                    });
                }
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar_nav")
            .resizable(false)
            .exact_width(XL * 11.)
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
                        RichText::new("NAVIGATION")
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
                        for tab in NavTab::ALL {
                            let selected = self.state.active_tab == tab;
                            let (r, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), TARGET),
                                Sense::click(),
                            );
                            response.widget_info(|| {
                                WidgetInfo::selected(
                                    WidgetType::SelectableLabel,
                                    true,
                                    selected,
                                    tab.label(),
                                )
                            });
                            let p = ui.painter();
                            if selected || response.hovered() {
                                p.rect_filled(
                                    r,
                                    RADIUS,
                                    if selected { BG_ELEVATED } else { BG_CARD },
                                );
                            }
                            if response.has_focus() {
                                p.rect_stroke(r, RADIUS, Stroke::new(LINE, PRIMARY));
                            }
                            if selected {
                                p.rect_filled(
                                    Rect::from_center_size(
                                        r.left_center() + vec2(XS, 0.),
                                        vec2(2., LG),
                                    ),
                                    XS,
                                    PRIMARY,
                                );
                            }
                            let fg = if selected || response.hovered() {
                                TEXT_PRIMARY
                            } else {
                                TEXT_MUTED
                            };
                            icons::navigation(
                                p,
                                r.left_center() + vec2(XL, 0.),
                                tab,
                                if selected { ACCENT } else { fg },
                            );
                            p.text(
                                r.left_center() + vec2(TARGET, 0.),
                                Align2::LEFT_CENTER,
                                tab.label(),
                                if selected {
                                    medium(SMALL)
                                } else {
                                    FontId::proportional(SMALL)
                                },
                                fg,
                            );
                            p.text(
                                r.right_center() - vec2(MD, 0.),
                                Align2::RIGHT_CENTER,
                                tab.feature_tag(),
                                FontId::monospace(META),
                                TEXT_MUTED,
                            );
                            if response.clicked() {
                                self.state.active_tab = tab;
                            }
                        }
                    });
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(MD);
                        ui.label(
                            RichText::new("v0.1.0 · Clean-Room Runtime")
                                .monospace()
                                .size(META)
                                .color(TEXT_MUTED),
                        );
                    });
                });
            });
    }

    fn render_live_su_modal(&mut self, ctx: &egui::Context) {
        let pending = self.state.pending_prompts();
        let Some(req) = pending.first().cloned() else {
            return;
        };

        egui::Window::new("Superuser Authorization Request (F-53)")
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
            NavTab::Runtime => views::runtime::render(ui, &mut self.state),
            NavTab::Root => views::root::render(ui, &mut self.state),
            NavTab::Modules => views::modules::render(ui, &mut self.state),
            NavTab::Installer => views::installer::render(ui, &mut self.state),
            NavTab::Permissions => views::permissions::render(ui, &mut self.state),
            NavTab::Profiles => views::profiles::render(ui, &mut self.state),
            NavTab::Diagnostics => views::diagnostics::render(ui, &mut self.state),
            NavTab::Recovery => views::recovery::render(ui, &mut self.state),
        }
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.theme_applied {
            theme::apply_linear_theme(ctx);
            self.theme_applied = true;
            ctx.request_repaint();
            return;
        }

        if self.smoke.enabled && self.smoke.verify_views && self.view_step < NavTab::ALL.len() {
            self.state.active_tab = NavTab::ALL[self.view_step];
        }

        self.render_top_header(ctx);
        self.render_sidebar(ctx);

        CentralPanel::default()
            .frame(Frame::none().fill(BG_BASE).inner_margin(Margin {
                right: MD,
                bottom: MD,
                ..Default::default()
            }))
            .show(ctx, |ui| {
                let panel = ui.max_rect();
                ui.painter()
                    .rect(panel, OUTER, BG_BASE, Stroke::new(LINE, BORDER_SUBTLE));
                let margin = if panel.width() > XL * 32. { XXL } else { LG };
                Frame::none().inner_margin(margin).show(ui, |ui| {
                    ScrollArea::vertical()
                        .id_salt(self.state.active_tab.label())
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(MAX_WIDTH));
                            self.render_active_view(ui);
                        });
                });
            });

        self.render_live_su_modal(ctx);

        self.frame_count += 1;

        if self.smoke.enabled {
            if self.smoke.verify_views {
                self.view_step += 1;
                if self.view_step >= NavTab::ALL.len()
                    && self.rendered_views.len() == NavTab::ALL.len()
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
            let available = 960.0 - XL * 11.0 - MD - LG * 2.0;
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
