use crate::{
    state::{LauncherError, LauncherState},
    theme::{self, *},
};
use application_storage::profile::ProfileKind;
use eframe::egui::*;
fn generate_profile_id(state: &LauncherState) -> Result<String, LauncherError> {
    let id: String =
        state
            .db
            .conn()
            .query_row("SELECT 'profile-'||lower(hex(randomblob(8)))", [], |r| {
                r.get(0)
            })?;
    Ok(id)
}

fn unique_clone_name(state: &LauncherState, source_name: &str) -> String {
    let base = source_name.trim();
    let is_taken = |candidate: &str| {
        state.profiles.iter().any(|p| {
            p.name.eq_ignore_ascii_case(candidate) || p.id.eq_ignore_ascii_case(candidate)
        })
    };
    let make_candidate = |suffix: &str| {
        let max_base = 40usize.saturating_sub(suffix.chars().count());
        let trimmed: String = base.chars().take(max_base).collect();
        format!("{}{suffix}", trimmed.trim_end())
    };
    let first = make_candidate(" copy");
    if !is_taken(&first) {
        return first;
    }
    for n in 2..=999 {
        let candidate = make_candidate(&format!(" copy {n}"));
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    make_candidate(" copy")
}

fn clone_profile(
    state: &mut LauncherState,
    source_id: &str,
    source_name: &str,
) -> Result<(), LauncherError> {
    let id = generate_profile_id(state)?;
    let new_name = unique_clone_name(state, source_name);
    state.clone_profile(source_id, &id, &new_name)?;
    Ok(())
}

fn create(state: &mut LauncherState) -> Result<(), LauncherError> {
    let name = state.validate_profile_name(&state.new_profile_name, None)?;
    let id = generate_profile_id(state)?;
    state.create_profile(&id, &name, ProfileKind::Custom, false)?;
    state.switch_profile(&id)?;
    state.new_profile_name.clear();

    Ok(())
}

pub fn render(ui: &mut Ui, state: &mut LauncherState) {
    theme::heading(ui, "Profiles", "Switch or clone local libraries.");
    ui.horizontal(|ui| {
        let input = ui.add(
            theme::input(&mut state.new_profile_name)
                .desired_width((ui.available_width() - 165.).max(110.))
                .hint_text("New profile name")
                .char_limit(40),
        );
        if theme::primary_button(ui, "Create profile").clicked()
            || (input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            if let Err(e) = create(state) {
                state.set_status(true, e.to_string());
            }
        }
    });
    ui.add_space(MD);
    let mut profiles = state.profiles.clone();
    profiles.sort_by_key(|p| (!p.active, p.root_enabled));
    for p in profiles {
        let is_editing = state.editing_profile_id.as_deref() == Some(p.id.as_str());
        theme::card(ui, |ui| {
            if is_editing {
                let is_default = p.id == "default";
                ui.horizontal(|ui| {
                    let input_w = (ui.available_width() - 280.).max(110.);
                    let input = ui.add(
                        theme::input(&mut state.edit_profile_name)
                            .desired_width(input_w)
                            .hint_text("Profile name")
                            .char_limit(40),
                    );
                    let enter_pressed =
                        input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.label(RichText::new("Root").font(medium(LABEL)).color(if is_default {
                        TEXT_MUTED
                    } else {
                        TEXT_PRIMARY
                    }));
                    theme::smooth_toggle(ui, &mut state.edit_profile_root, !is_default);
                    let mut should_save = enter_pressed;
                    let mut should_cancel = false;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::secondary_button(ui, "Cancel").clicked() {
                            should_cancel = true;
                        }
                        if theme::primary_button(ui, "Save").clicked() {
                            should_save = true;
                        }
                    });
                    if should_cancel {
                        state.editing_profile_id = None;
                        state.edit_profile_name.clear();
                    } else if should_save {
                        let new_name = state.edit_profile_name.clone();
                        let new_root = if is_default {
                            false
                        } else {
                            state.edit_profile_root
                        };
                        if state.update_profile(&p.id, &new_name, new_root).is_ok() {
                            state.editing_profile_id = None;
                            state.edit_profile_name.clear();
                        }
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2((ui.available_width() - 360.).max(80.), BUTTON),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let name_color = if p.active { ACCENT } else { TEXT_PRIMARY };
                            ui.add(
                                Label::new(
                                    RichText::new(&p.name)
                                        .font(medium(HEADLINE))
                                        .color(name_color),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&p.name);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if p.id != "default"
                            && p.id != "rooted"
                            && theme::danger_button(ui, "Delete").clicked()
                        {
                            state.delete_candidate = Some(p.id.clone());
                        }
                        if theme::secondary_button(ui, "Clone").clicked() {
                            if let Err(e) = clone_profile(state, &p.id, &p.name) {
                                state.set_status(true, e.to_string());
                            }
                        }
                        if theme::secondary_button(ui, "Edit").clicked() {
                            state.editing_profile_id = Some(p.id.clone());
                            state.edit_profile_name = p.name.clone();
                            state.edit_profile_root = p.root_enabled;
                        }
                        if !p.active && theme::secondary_button(ui, "Switch").clicked() {
                            if let Err(e) = state.switch_profile(&p.id) {
                                state.set_status(true, e.to_string());
                            }
                        }
                    });
                });
            }
        });
        ui.add_space(SM);
    }
    if let Some(id) = state.delete_candidate.clone() {
        if let Some(p) = state.profiles.iter().find(|p| p.id == id).cloned() {
            Window::new("Delete profile?").collapsible(false).resizable(false).show(ui.ctx(),|ui|{
                ui.set_max_width(380.);
                ui.label(format!("Delete “{}” permanently?",p.name));
                ui.label("This removes its local settings and library shares. Remove owned apps first.");
                ui.horizontal(|ui|{
                    if theme::secondary_button(ui,"Cancel").clicked(){state.delete_candidate=None;}
                    if theme::danger_button(ui,"Delete permanently").clicked(){
                        state.delete_candidate=None;
                        if p.active{
                            if let Err(e)=state.switch_profile("default"){state.set_status(true,e.to_string());return;}
                        }
                        if let Err(err)=state.delete_profile(&id){state.set_status(true,err.to_string());}
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_names_are_validated_and_list_mode_is_persistent() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = LauncherState::open_with_layout(
            application_storage::layout::StorageLayout::new(dir.path()),
        )
        .unwrap();
        for bad in ["   ", "DEFAULT", "bad\nname"] {
            state.new_profile_name = bad.to_string();
            assert!(create(&mut state).is_err());
        }
        state.new_profile_name = "Second".into();
        create(&mut state).unwrap();
        let second = state.active_profile_id().to_owned();
        state.set_list_view(true).unwrap();
        state.switch_profile("default").unwrap();
        assert!(!state.vertical_list);
        state.switch_profile(&second).unwrap();
        assert!(state.vertical_list);
        state.switch_profile("default").unwrap();
        state.delete_profile(&second).unwrap();
    }

    #[test]
    fn clone_profile_generates_unique_names_and_respects_length_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = LauncherState::open_with_layout(
            application_storage::layout::StorageLayout::new(dir.path()),
        )
        .unwrap();
        state.new_profile_name = "A".repeat(40);
        create(&mut state).unwrap();
        let src_id = state.active_profile_id().to_owned();
        let src_name = "A".repeat(40);

        clone_profile(&mut state, &src_id, &src_name).unwrap();
        let first_clone = state
            .profiles
            .iter()
            .find(|p| p.id != "default" && p.id != "rooted" && p.id != src_id)
            .unwrap()
            .clone();
        assert!(first_clone.name.ends_with(" copy"));
        assert!(first_clone.name.chars().count() <= 40);

        clone_profile(&mut state, &src_id, &src_name).unwrap();
        let second_clone = state
            .profiles
            .iter()
            .find(|p| {
                p.id != "default"
                    && p.id != "rooted"
                    && p.id != src_id
                    && p.id != first_clone.id
            })
            .unwrap()
            .clone();
        assert!(second_clone.name.ends_with(" copy 2"));
        assert!(second_clone.name.chars().count() <= 40);
        assert_ne!(first_clone.id, second_clone.id);
    }

    #[test]
    fn update_profile_persists_validates_and_protects_default_root() {
        let dir = tempfile::tempdir().unwrap();
        let layout = application_storage::layout::StorageLayout::new(dir.path());
        let mut state = LauncherState::open_with_layout(layout.clone()).unwrap();

        // Cannot enable root on default
        assert!(state.update_profile("default", "Default (Unrooted)", true).is_err());
        assert!(matches!(state.status_banner, Some((true, _))));

        // Create a custom profile to edit
        state.new_profile_name = "Gaming".into();
        create(&mut state).unwrap();
        let custom_id = state.active_profile_id().to_owned();

        // Validation rejects empty, control chars, duplicate names, and >40 chars
        for bad in ["   ", "bad\nname", "Default (Unrooted)", "rooted"] {
            assert!(state.update_profile(&custom_id, bad, false).is_err());
            assert!(matches!(state.status_banner, Some((true, _))));
        }
        assert!(state.update_profile(&custom_id, &"X".repeat(41), false).is_err());

        // Rename + enable root persists
        state.update_profile(&custom_id, "Gaming Rooted", true).unwrap();
        assert!(matches!(state.status_banner, Some((false, _))));

        // Keeping own name while toggling root off succeeds
        state.update_profile(&custom_id, "Gaming Rooted", false).unwrap();

        // Reopen DB to verify persistence
        let reopened = LauncherState::open_with_layout(layout).unwrap();
        let custom = reopened
            .profiles
            .iter()
            .find(|p| p.id == custom_id)
            .unwrap();
        assert_eq!(custom.name, "Gaming Rooted");
        assert!(!custom.root_enabled);
    }
}
