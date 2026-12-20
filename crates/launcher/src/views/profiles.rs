use crate::state::LauncherState;
use crate::theme::{
    self, ACCENT, ACCENT_SOFT, SUCCESS, SUCCESS_SOFT, TEXT_MUTED, TEXT_PRIMARY, WARNING,
    WARNING_SOFT,
};
use application_storage::profile::ProfileKind;
use eframe::egui;

pub fn render(ui: &mut egui::Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Profiles",
        "Switch between local libraries and keep their settings separate.",
    );

    let profile = state.active_profile_id().to_owned();
    let key = ui.make_persistent_id(("android_user", &profile));
    let saved = package_manager::AndroidUser::load(&state.db, &state.layout, &profile).ok();
    let (mut serial, mut id) = ui
        .data(|data| data.get_temp::<(String, String)>(key))
        .unwrap_or_else(|| {
            saved
                .as_ref()
                .map(|user| (user.serial.clone(), user.id.to_string()))
                .unwrap_or_else(|| (String::new(), "0".into()))
        });
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Android accounts  /  {profile}"))
                .font(theme::medium(theme::HEADLINE)),
        );
        ui.label(egui::RichText::new("Use a distinct Android user for each profile. Add one or more Google accounts in Android settings.").color(TEXT_MUTED));
        ui.add_space(theme::SM);
        ui.horizontal_wrapped(|ui| {
            ui.label("ADB serial");
            ui.add(
                theme::input(&mut serial)
                    .desired_width(172.)
                    .hint_text("Guest serial"),
            );
            ui.label("Android user");
            ui.add(theme::input(&mut id).desired_width(56.));
            if theme::secondary_button(ui, "Save target").clicked() {
                let result = id
                    .parse::<u32>()
                    .map_err(|_| "Enter a numeric user ID".to_string())
                    .and_then(|v| {
                        package_manager::AndroidUser::new(&serial, v)
                            .and_then(|target| target.bind(&state.db, &profile))
                            .map_err(|err| err.to_string())
                    });
                match result {
                    Ok(()) => {
                        if let Err(e) = state.refresh_all() {
                            state.set_status(true, e.to_string());
                        } else {
                            state.set_status(
                                false,
                                "Target saved. Check Android to verify the connection.",
                            );
                        }
                    }
                    Err(err) => state.set_status(true, err),
                }
            }
        });
        let ready = saved
            .as_ref()
            .is_some_and(|v| v.serial == serial.trim() && Some(v.id) == id.parse().ok());
        ui.add_enabled_ui(ready && state.account_job.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (title, action) in [
                    ("View accounts", package_manager::AccountAction::Manage),
                    (
                        "Add Google account",
                        package_manager::AccountAction::AddGoogle,
                    ),
                ] {
                    if theme::secondary_button(ui, title).clicked() {
                        if let Some(target) = saved.clone() {
                            state.account_job =
                                Some(std::thread::spawn(move || target.open_accounts(action)));
                        }
                    }
                }
            });
        });
        if state.account_job.is_some() {
            ui.spinner();
        }
        ui.label(egui::RichText::new("Changing the target clears app sharing for this profile. Android keeps its accounts and saves.").color(TEXT_MUTED).size(theme::SMALL));
    });
    ui.data_mut(|data| data.insert_temp(key, (serial, id)));
    ui.add_space(theme::LG);
    // Create / Clone Profile Card
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new("Create or Clone Profile")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(theme::XS);
        ui.horizontal_wrapped(|ui| {
            ui.label("ID:");
            ui.add(
                theme::input(&mut state.new_profile_id)
                    .desired_width(theme::XL * 4.)
                    .hint_text("custom-1"),
            );
            ui.label("Name:");
            ui.add(
                theme::input(&mut state.new_profile_name)
                    .desired_width(theme::XL * 5.)
                    .hint_text("Custom Gaming"),
            );
            ui.label("Kind:");
            egui::ComboBox::from_id_salt("new_profile_kind")
                .selected_text(state.new_profile_kind.as_str())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.new_profile_kind, ProfileKind::Custom, "custom");
                    ui.selectable_value(&mut state.new_profile_kind, ProfileKind::Rooted, "rooted");
                });
            ui.checkbox(&mut state.new_profile_root, "Root");
        });
        ui.add_space(theme::XS);
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "Create Profile").clicked() {
                let id = state.new_profile_id.trim().to_string();
                let name = if state.new_profile_name.trim().is_empty() {
                    id.clone()
                } else {
                    state.new_profile_name.trim().to_string()
                };
                let kind = state.new_profile_kind;
                let root = state.new_profile_root || kind == ProfileKind::Rooted;
                if let Err(e) = state.create_profile(&id, &name, kind, root) {
                    state.set_status(true, e.to_string());
                }
            }
            ui.separator();
            ui.label("Clone from:");
            egui::ComboBox::from_id_salt("clone_src_combo")
                .selected_text(&state.clone_source_id)
                .show_ui(ui, |ui| {
                    for p in &state.profiles {
                        ui.selectable_value(&mut state.clone_source_id, p.id.clone(), &p.id);
                    }
                });
            if theme::secondary_button(ui, "Clone Profile").clicked() {
                let src = state.clone_source_id.clone();
                let id = state.new_profile_id.trim().to_string();
                let name = if state.new_profile_name.trim().is_empty() {
                    id.clone()
                } else {
                    state.new_profile_name.trim().to_string()
                };
                if let Err(e) = state.clone_profile(&src, &id, &name) {
                    state.set_status(true, e.to_string());
                }
            }
        });
    });

    ui.add_space(theme::LG);

    // Profile List
    theme::card(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Profiles ({})", state.profiles.len()))
                .strong()
                .color(TEXT_PRIMARY),
        );
        let profiles = state.profiles.clone();
        for p in profiles {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - theme::XL * 9.).max(theme::XL * 4.));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&p.name).strong().color(TEXT_PRIMARY));
                        ui.label(egui::RichText::new(format!("({})", p.id)).color(TEXT_MUTED));
                        if p.active {
                            theme::status_badge(ui, "ACTIVE", ACCENT, ACCENT_SOFT);
                        }
                        if p.root_enabled {
                            theme::status_badge(ui, "ROOT", WARNING, WARNING_SOFT);
                        } else {
                            theme::status_badge(ui, "UNROOTED", SUCCESS, SUCCESS_SOFT);
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!(
                            "kind: {} · created: {}",
                            p.kind.as_str(),
                            p.created_at
                        ))
                        .monospace()
                        .size(theme::META)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_delete = p.id != "default" && p.id != "rooted" && !p.active;
                    ui.add_enabled_ui(can_delete, |ui| {
                        if theme::danger_button(ui, "Delete").clicked() {
                            if let Err(e) = state.delete_profile(&p.id) {
                                state.set_status(true, e.to_string());
                            }
                        }
                    });
                    if !p.active && theme::primary_button(ui, "Switch").clicked() {
                        if let Err(e) = state.switch_profile(&p.id) {
                            state.set_status(true, e.to_string());
                        }
                    }
                });
            });
        }
    });
}
