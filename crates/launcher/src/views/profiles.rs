use crate::{
    state::{LauncherError, LauncherState},
    theme::{self, *},
};
use application_storage::profile::ProfileKind;
use eframe::egui::*;
fn create(state: &mut LauncherState) -> Result<(), LauncherError> {
    let name = state.new_profile_name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(LauncherError::Validation(
            "Enter a profile name of up to 40 characters.".into(),
        ));
    }
    if state
        .profiles
        .iter()
        .any(|p| p.name.to_lowercase() == name.to_lowercase() || p.id.eq_ignore_ascii_case(&name))
    {
        return Err(LauncherError::Validation(
            "Choose a different profile name.".into(),
        ));
    }
    let id: String =
        state
            .db
            .conn()
            .query_row("SELECT 'profile-'||lower(hex(randomblob(8)))", [], |r| {
                r.get(0)
            })?;
    state.create_profile(&id, &name, ProfileKind::Custom, false)?;
    state.switch_profile(&id)?;
    state.new_profile_name.clear();

    Ok(())
}

pub fn render(ui: &mut Ui, state: &mut LauncherState) {
    theme::heading(
        ui,
        "Profiles",
        "Switch local libraries. Android accounts require a working local runtime.",
    );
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
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2((ui.available_width() - 235.).max(80.), BUTTON),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            Label::new(RichText::new(&p.name).font(medium(HEADLINE))).truncate(),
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
                    if p.active {
                        theme::status_badge(ui, "Active", ACCENT, ACCENT_SOFT);
                    } else if theme::secondary_button(ui, "Switch").clicked() {
                        if let Err(e) = state.switch_profile(&p.id) {
                            state.set_status(true, e.to_string());
                        }
                    }
                });
            });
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
}
