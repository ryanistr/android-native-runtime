use crate::state::LauncherState;
use crate::theme::{
    self, DANGER, DANGER_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING,
};
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(ui, "Logs & Diagnostics", "F-55 · Audit logs, boot/hook status, GPU diagnostics, GMS & Play Integrity (zero spoofing).");

    // Boot / Hook & GPU Diagnostics
    ui.columns(2, |cols| {
        theme::card(&mut cols[0], |ui| {
            ui.label(
                egui::RichText::new("Boot & Hook Status")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(theme::XS);
            ui.label(format!("Daemon State: {:?}", state.daemon.state()));
            ui.label(format!("Hooks: {}", state.hook_status_summary));
            ui.label(format!("Safe Mode: {}", state.root_cfg.safe_mode));
            ui.label(format!(
                "Pending Restart: {}",
                state.root_cfg.pending_restart
            ));
        });

        theme::card(&mut cols[1], |ui| {
            ui.label(
                egui::RichText::new("GPU & Display (graphics-bridge)")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(theme::XS);
            let g = &state.gpu_diag;
            ui.label(format!("Recommended API: {:?}", g.recommended_api));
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
        });
    });

    ui.add_space(theme::LG);

    // GMS & Play Integrity Diagnostics (Zero Spoofing)
    if let Some(rep) = &state.diag_report {
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("Play Integrity, TEE/StrongBox & GMS Diagnostics")
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                theme::status_badge(ui, "POLICY GATE: ZERO SPOOFING", SUCCESS, SUCCESS_SOFT);
            });
            ui.add_space(theme::XS);
            ui.horizontal_wrapped(|ui| {
                badge_bool(ui, "MEETS_BASIC", rep.integrity.meets_basic_integrity);
                badge_bool(ui, "MEETS_DEVICE", rep.integrity.meets_device_integrity);
                badge_bool(ui, "MEETS_STRONG", rep.integrity.meets_strong_integrity);
                badge_bool(ui, "TEE", rep.integrity.tee_available);
                badge_bool(ui, "StrongBox", rep.integrity.strongbox_available);
            });
            ui.add_space(theme::XS);
            ui.label(
                egui::RichText::new(format!(
                    "GMS: Play Services={} · Play Store={} · GSF={} · WebView={} · Auth={}",
                    rep.gms.play_services_present,
                    rep.gms.play_store_present,
                    rep.gms.gsf_present,
                    rep.gms.webview_present,
                    rep.gms.auth_state
                ))
                .size(theme::SMALL)
                .color(TEXT_MUTED),
            );
            if !rep.anti_cheat_blockers.is_empty() {
                ui.add_space(theme::XS);
                ui.label(
                    egui::RichText::new(format!(
                        "Anti-cheat / attestation blockers: {}",
                        rep.anti_cheat_blockers.join("; ")
                    ))
                    .size(theme::SMALL)
                    .color(WARNING),
                );
            }
        });
    }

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
                    let _ = state.refresh_all();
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

fn badge_bool(ui: &mut egui::Ui, label: &str, ok: bool) {
    if ok {
        theme::status_badge(ui, &format!("{label}: YES"), SUCCESS, SUCCESS_SOFT);
    } else {
        theme::status_badge(ui, &format!("{label}: NO"), DANGER, DANGER_SOFT);
    }
}
