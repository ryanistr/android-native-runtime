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
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2((ui.available_width() - 280.).max(80.), BUTTON),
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
                    if !p.active && theme::secondary_button(ui, "Switch").clicked() {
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
}
