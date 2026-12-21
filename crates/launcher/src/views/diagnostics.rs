use crate::state::LauncherState;
use crate::theme::{
    self, DANGER,  SUCCESS,  TEXT_MUTED, TEXT_PRIMARY, WARNING,
};
use eframe::egui;
use graphics_bridge::GraphicsApi;

fn graphics_api_label(api: GraphicsApi) -> &'static str {
    match api {
        GraphicsApi::Vulkan => "Vulkan",
        GraphicsApi::OpenGlEs3 => "OpenGL ES 3",
        GraphicsApi::VulkanViaZink => "Vulkan (Zink)",
        GraphicsApi::SoftwareMesa => "Software (Mesa)",
    }
}

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui,"Diagnostics","Inspect the host, review policy decisions and check for pending changes.");

    // Boot / Hook & GPU Diagnostics
    ui.columns(2, |cols| {
        theme::card(&mut cols[0], |ui| {
            ui.label(
                egui::RichText::new("Local policy service")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(theme::XS);
            ui.label(if state.rootsvc_reachable {"Socket reachable"} else {"Socket offline"});
            ui.label(format!("Hooks: {}", state.hook_status_summary));
            ui.label(format!("Safe Mode: {}", state.root_cfg.safe_mode));
            ui.label(format!(
                "Pending Restart: {}",
                state.root_cfg.pending_restart
            ));
        });

        theme::card(&mut cols[1], |ui| {
            ui.label(
                egui::RichText::new("Host graphics")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(theme::XS);
            let g = &state.gpu_diag;
            ui.label(format!(
                "Recommended API: {}",
                graphics_api_label(g.recommended_api)
            ));
            ui.label(format!(
                "Vulkan: {} · GL: {} · EGL: {} · GLESv2: {}",
                g.libvulkan_present, g.libgl_present, g.libegl_present, g.libglesv2_present
            ));
            ui.label(format!(
                "Mesa swrast: {} · Zink: {} · Xvfb: {}",
                g.mesa_swrast_available, g.mesa_zink_available, g.xvfb_available
            ));
            ui.label(format!(
                "DRM nodes: {}",
                if g.render_nodes.is_empty() {
                    "none (/dev/dri absent)".to_string()
                } else {
                    g.render_nodes.join(", ")
                }
            ));
            let wl = &state.wayland_report;
            ui.label(format!(
                "Wayland: connected={} · display={}",
                wl.connected,
                wl.display_name.as_deref().unwrap_or("none")
            ));
        });
    });

    ui.add_space(theme::LG);

    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Host capabilities")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(theme::XS);
        let c = &state.host_caps;
        ui.label(format!(
            "binder_device: {} · binderfs_control_present: {} · overlayfs_listed: {}",
            c.binder_device, c.binderfs_control_present, c.overlayfs_listed
        ));
        ui.label(format!(
            "memfd_available: {} · render_node: {} · kvm_device: {} · userns_available: {}",
            c.memfd_available, c.render_node, c.kvm_device, c.userns_available
        ));
    });

    ui.add_space(theme::LG);

    theme::card(ui,|ui|{
        ui.label(egui::RichText::new("Android services").font(theme::medium(theme::BODY)));
        ui.label(egui::RichText::new("Play Integrity and certification are unknown. Sign-in and WebView have not been tested.").color(TEXT_MUTED));
    });
    ui.add_space(theme::LG);
    // Searchable Audit Logs
    theme::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("Root Audit Logs ({})", state.audit_logs.len()))
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(ui, "Refresh").clicked() {
                    if let Err(e) = state.refresh_all() {
                        state.set_status(true, e.to_string());
                    }
                }
                ui.add(
                    theme::input(&mut state.audit_search)
                        .desired_width(220.0)
                        .hint_text("Filter package, command, decision..."),
                );
            });
        });

        let q = state.audit_search.trim().to_lowercase();
        let filtered: Vec<_> = state
            .audit_logs
            .iter()
            .filter(|e| {
                q.is_empty()
                    || e.package_name.to_lowercase().contains(&q)
                    || e.command.to_lowercase().contains(&q)
                    || e.decision.to_lowercase().contains(&q)
                    || e.reason.to_lowercase().contains(&q)
            })
            .take(50)
            .collect();

        if filtered.is_empty() {
            ui.add_space(theme::XS);
            ui.label(egui::RichText::new("No matching audit log entries.").color(TEXT_MUTED));
        } else {
            for entry in filtered {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(&entry.ts)
                            .monospace()
                            .size(theme::META)
                            .color(TEXT_MUTED),
                    );
                    ui.label(egui::RichText::new(&entry.package_name).strong());
                    ui.label(format!("uid={}", entry.uid));
                    ui.label(egui::RichText::new(&entry.decision).color(
                        if entry.decision == "allow" {
                            SUCCESS
                        } else if entry.decision == "deny" {
                            DANGER
                        } else {
                            WARNING
                        },
                    ));
                    ui.label(
                        egui::RichText::new(&entry.command)
                            .monospace()
                            .size(theme::META),
                    );
                });
            }
        }
    });
}
