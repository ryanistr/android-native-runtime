use application_storage::layout::StorageLayout;
use application_storage::profile::ProfileKind;
use launcher::{LauncherState, NavTab};
use module_engine::zip_extract::crc32;
use root_manager::policy_store::RootDecision;
use runtime_core::lifecycle::DaemonState;
use std::fs;
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

#[path = "../../../tests/common/sign.rs"]
mod sign;

fn demo_apk(dir: &std::path::Path, package: &str) -> std::path::PathBuf {
    let apk_path = dir.join(format!("{package}.apk"));
    fs::write(
        &apk_path,
        build_stored_zip(&[
            (
                "AndroidManifest.xml",
                format!(
                    r#"<manifest package="{package}" android:versionCode="1" android:versionName="1.0"/>"#
                )
                .as_bytes(),
            ),
            ("lib/arm64-v8a/libdemo.so", b"ELF-DEMO"),
            ("META-INF/CERT.RSA", b"DEMO-CERT"),
        ]),
    )
    .unwrap();
    sign::sign(&apk_path, false);
    apk_path
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for (name, data) in entries {
        let local_off = out.len() as u32;
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&0x031Eu16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
        cd.extend_from_slice(&local_off.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_off = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn setup_state() -> (TempDir, LauncherState) {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path().join("anr-data"));
    let state = LauncherState::open_with_layout(layout).unwrap();
    (tmp, state)
}

#[test]
fn quick_click_animates_after_release_without_moving_target() {
    use eframe::egui::*;
    let ctx = Context::default();
    launcher::theme::apply_linear_theme(&ctx);
    let mut rect = Rect::NOTHING;
    let mut frame = |time, pressed: Option<bool>| {
        let pos = pos2(25., 22.);
        let mut events = vec![Event::PointerMoved(pos)];
        if let Some(pressed) = pressed {
            events.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        let output = ctx.run(
            RawInput {
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let response = launcher::theme::primary_button(ui, "Launch");
                    rect = response.rect;
                });
            },
        );
        let fills: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r) if r.rect.contains(pos) && r.rect.width() < 200. => Some(r.fill),
                _ => None,
            })
            .collect();
        (rect, fills)
    };
    frame(0., None);
    frame(0.3, None);
    frame(0.6, Some(true));
    frame(0.62, Some(false));
    let releasing = frame(0.66, None);
    let settled = frame(1., None);
    assert_eq!(releasing.0, settled.0);
    assert_ne!(releasing.1, settled.1);
    assert_eq!(settled, frame(2., None));
}

#[test]
fn game_storage_mapping_is_saved_opened_and_cleared() {
    use application_storage::game_storage::GameStorageKind;
    let (tmp, mut state) = setup_state();
    let root = tmp.path().join("games");
    state
        .set_game_storage(
            "com.example.game",
            &root,
            "Example Game",
            GameStorageKind::External,
        )
        .unwrap();
    assert!(root.join("Example Game").is_dir());
    let record = state.game_storage("com.example.game").unwrap().unwrap();
    assert_eq!(record.directory(), root.join("Example Game"));
    assert_eq!(state.game_storages().unwrap().len(), 1);

    state.clear_game_storage("com.example.game").unwrap();
    assert!(state.game_storage("com.example.game").unwrap().is_none());
}

#[test]
fn dropped_apk_files_are_offered_to_the_import_zone() {
    use eframe::egui::*;
    let ctx = Context::default();
    launcher::theme::apply_linear_theme(&ctx);
    let apk = std::path::PathBuf::from("/tmp/game.apk");
    let ignored = std::path::PathBuf::from("/tmp/notes.txt");
    let mut offered = Vec::new();
    let _ = ctx.run(
        RawInput {
            dropped_files: [apk.clone(), ignored]
                .into_iter()
                .map(|path| DroppedFile { path: Some(path), ..Default::default() })
                .collect(),
            ..Default::default()
        },
        |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                offered = launcher::theme::drop_zone(ui, &["apk"]).unwrap_or_default();
            });
        },
    );
    assert_eq!(offered, vec![apk]);
}

#[test]
fn seeds_profiles_and_covers_all_tabs() {
    let (_tmp, state) = setup_state();
    assert_eq!(NavTab::ALL.len(), 9);
    assert_eq!(state.active_profile_id(), "default");
    assert!(!state.root_enabled);
    assert!(state.profiles.iter().any(|p| p.id == "default"));
    assert!(state.profiles.iter().any(|p| p.id == "rooted"));
    assert_eq!(state.daemon.state(), &DaemonState::Stopped);
}

#[test]
fn play_store_is_hidden_from_the_app_list() {
    let (tmp, mut state) = setup_state();
    state
        .install_app(&[demo_apk(tmp.path(), "com.android.vending")])
        .unwrap();
    assert!(state.apps.is_empty());

    state
        .install_app(&[demo_apk(tmp.path(), "com.example.game")])
        .unwrap();
    assert_eq!(state.apps.len(), 1);
    assert_eq!(state.apps[0].package_name, "com.example.game");
}

#[test]
fn imports_but_refuses_launch_without_runtime_then_creates_shortcut_and_removes() {
    let (tmp, mut state) = setup_state();
    let apk_path = demo_apk(tmp.path(), "com.anr.launcher.test");
    state.install_app(&[apk_path]).unwrap();
    assert_eq!(state.apps.len(), 1);
    assert_eq!(state.apps[0].package_name, "com.anr.launcher.test");

    let error = state.launch_app("com.anr.launcher.test").unwrap_err();
    assert!(
        matches!(error,launcher::LauncherError::Package(package_manager::PackageError::Guest(ref msg)) if msg.contains("Android guest is unavailable"))
    );
    assert!(state.daemon.active_sessions().is_empty());

    // Shortcut generation into temp XDG_DATA_HOME
    let prev_xdg = std::env::var_os("XDG_DATA_HOME");
    std::env::set_var("XDG_DATA_HOME", tmp.path().join("xdg"));
    let desktop = state
        .generate_desktop_shortcut("com.anr.launcher.test")
        .unwrap();
    assert!(desktop.is_file());
    if let Some(v) = prev_xdg {
        std::env::set_var("XDG_DATA_HOME", v);
    } else {
        std::env::remove_var("XDG_DATA_HOME");
    }

    state.remove_app("com.anr.launcher.test").unwrap();
    assert!(state.apps.is_empty());
}

#[test]
fn runtime_config_root_profiles_modules_and_recovery() {
    let (tmp, mut state) = setup_state();

    // F-49: save hardware config triggers pending_restart
    state.hw_cfg.fps_limit = 120;
    state.hw_cfg.cpu_cores = 6;
    state.save_hardware_config().unwrap();
    assert!(state.root_cfg.pending_restart);

    // F-50: default profile rejects enabling root
    assert!(state.set_root_enabled(true).is_err());

    // F-54: switch to rooted, create/clone/delete custom profile
    state.switch_profile("rooted").unwrap();
    assert_eq!(state.active_profile_id(), "rooted");
    assert!(state.root_enabled);

    state
        .create_profile("custom-test", "Custom Test", ProfileKind::Custom, true)
        .unwrap();
    state
        .clone_profile("custom-test", "custom-clone", "Custom Clone")
        .unwrap();
    state.delete_profile("custom-clone").unwrap();

    // F-52 & F-51: install module ZIP, edit system.prop, toggle, remove
    let mod_zip = tmp.path().join("mod.zip");
    fs::write(
        &mod_zip,
        build_stored_zip(&[
            (
                "module.prop",
                b"id=demo_mod\nname=Demo Module\nversion=1.0\nversionCode=1\nauthor=ANR\ndescription=Test\n",
            ),
            ("system.prop", b"ro.anr.test=1\n"),
            ("system/etc/demo.conf", b"ok=true\n"),
        ]),
    )
    .unwrap();
    let rec = state.install_module_zip(&mod_zip).unwrap();
    assert_eq!(rec.id, "demo_mod");
    assert!(state.module_resolution_order.is_ok());

    state.load_module_system_prop("demo_mod").unwrap();
    state.system_prop_editor.push_str("ro.anr.extra=2\n");
    state.save_module_system_prop().unwrap();

    state.set_root_enabled(false).unwrap();
    assert!(!state.root_enabled);
    assert!(state.modules[0].enabled);
    state.switch_profile("custom-test").unwrap();
    assert!(state.selected_module_id.is_none());
    assert!(state.system_prop_editor.is_empty());
    assert!(state.module_install_log.is_empty());
    assert!(state.root_enabled);
    assert!(state.modules.is_empty());
    state.switch_profile("rooted").unwrap();
    assert!(!state.root_enabled);
    state.set_root_enabled(true).unwrap();
    state.load_module_system_prop("demo_mod").unwrap();
    assert!(state.system_prop_editor.contains("ro.anr.extra=2"));
    // F-56: snapshot & rollback
    let snap = state
        .create_manual_snapshot(Some("before disable".into()))
        .unwrap();
    state.toggle_module("demo_mod", false).unwrap();
    assert!(
        !state
            .modules
            .iter()
            .find(|m| m.id == "demo_mod")
            .unwrap()
            .enabled
    );

    state.rollback_snapshot(&snap.id).unwrap();
    assert!(
        state
            .modules
            .iter()
            .find(|m| m.id == "demo_mod")
            .unwrap()
            .enabled
    );

    // F-53: root policy & live prompt resolution
    state
        .set_root_policy("com.anr.tool", 10042, RootDecision::Prompt)
        .unwrap();
    let broker = state.prompt_broker.clone();
    let handle = thread::spawn(move || {
        broker
            .request_and_wait(
                "rooted",
                "com.anr.tool",
                10042,
                "id",
                Duration::from_secs(5),
            )
            .unwrap()
    });
    // Wait briefly for pending prompt
    for _ in 0..50 {
        if !state.pending_prompts().is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let pending = state.pending_prompts();
    assert_eq!(pending.len(), 1);
    state
        .resolve_prompt(&pending[0], RootDecision::Allow, true)
        .unwrap();
    let res = handle.join().unwrap();
    assert_eq!(res.decision, RootDecision::Allow);
    assert!(!state.audit_logs.is_empty());

    // F-55: diagnostics report permits guest integrity compatibility modules
    let diag = state.diag_report.as_ref().unwrap();
    assert!(diag.integrity_fixes_allowed);
}

#[test]
fn adv_lnch_01_corrupt_files_validation_and_shortcut_safety() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path().to_path_buf());
    layout.ensure_initialized().unwrap();

    // Corrupt state.db -> open_with_layout returns clean Err (no panic)
    fs::write(layout.state_db_path(), b"not-sqlite").unwrap();
    assert!(LauncherState::open_with_layout(layout.clone()).is_err());

    // Valid layout, invalid dpi = 50 -> save_hardware_config rejects
    let tmp2 = TempDir::new().unwrap();
    let layout2 = StorageLayout::new(tmp2.path().to_path_buf());
    let mut state = LauncherState::open_with_layout(layout2.clone()).unwrap();
    state.hw_cfg.dpi = 50;
    assert!(state.save_hardware_config().is_err());

    // Corrupt runtime_config.json -> open_with_layout returns clean Err
    fs::write(
        layout2.runtime_dir().join("runtime_config.json"),
        b"{bad-json",
    )
    .unwrap();
    assert!(LauncherState::open_with_layout(layout2).is_err());

    // LNCH-02: generate_desktop_shortcut rejects traversal pkg
    assert!(state.generate_desktop_shortcut("../evil").is_err());
}

#[test]
fn one_tap_root_toggle_and_selection_contrast() {
    let (_tmp, mut state) = setup_state();

    // Theme selection text must be crisp white and distinct from bg_fill.
    let ctx = eframe::egui::Context::default();
    launcher::theme::apply_linear_theme(&ctx);
    let sel = ctx.style().visuals.selection;
    assert_eq!(sel.stroke.color, eframe::egui::Color32::WHITE);
    assert_ne!(sel.bg_fill, sel.stroke.color);

    // Starting on default: one-tap ON switches to rooted while keeping default unrooted.
    assert_eq!(state.active_profile_id(), "default");
    assert!(!state.root_enabled);
    state.toggle_root_one_tap(true).unwrap();
    assert_eq!(state.active_profile_id(), "rooted");
    assert!(state.root_enabled);
    assert!(
        !state
            .profiles
            .iter()
            .find(|p| p.id == "default")
            .unwrap()
            .root_enabled
    );

    // One-tap OFF on rooted disables root on rooted.
    state.toggle_root_one_tap(false).unwrap();
    assert_eq!(state.active_profile_id(), "rooted");
    assert!(!state.root_enabled);

    // From default when rooted exists with root_enabled=false: one-tap ON switches & enables.
    state.switch_profile("default").unwrap();
    state.toggle_root_one_tap(true).unwrap();
    assert_eq!(state.active_profile_id(), "rooted");
    assert!(state.root_enabled);

    // When rooted profile is deleted: one-tap ON from default creates it and switches.
    state.switch_profile("default").unwrap();
    state.delete_profile("rooted").unwrap();
    state.toggle_root_one_tap(true).unwrap();
    assert_eq!(state.active_profile_id(), "rooted");
    assert!(state.root_enabled);
}

#[test]
fn offline_root_request_does_not_switch_profiles_or_imply_activation() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path().to_path_buf());
    let mut state = LauncherState::open_with_layout(layout).unwrap();
    state.set_global_root_enabled(true).unwrap();
    assert!(!state.live_root_enabled());
    assert!(state.request_root_restart(true).is_err());
    assert_eq!(state.active_profile_id(), "default");
    assert!(!state.root_enabled);
}

#[test]
fn global_root_enabled_persists_and_sets_pending_restart() {
    let tmp = TempDir::new().unwrap();
    let layout = StorageLayout::new(tmp.path().to_path_buf());
    let mut state = LauncherState::open_with_layout(layout.clone()).unwrap();

    assert!(!state.global_root_enabled);
    assert!(!state.root_cfg.pending_restart);

    state.set_global_root_enabled(true).unwrap();
    assert!(state.global_root_enabled);
    assert!(state.root_cfg.pending_restart);
    assert_eq!(
        state.status_banner.as_ref().map(|(_, m)| m.as_str()),
        Some("Root enabled — restart Android instance to mount modules and apply root access.")
    );

    let reloaded = LauncherState::open_with_layout(layout.clone()).unwrap();
    assert!(reloaded.global_root_enabled);
    assert!(reloaded.root_cfg.pending_restart);

    state.root_cfg.pending_restart = false;
    state.root_cfg.save(&state.root_cfg_path).unwrap();

    state.set_global_root_enabled(false).unwrap();
    assert!(!state.global_root_enabled);
    assert!(state.root_cfg.pending_restart);
    assert_eq!(
        state.status_banner.as_ref().map(|(_, m)| m.as_str()),
        Some("Root disabled — restart Android instance to unmount modules and boot without root.")
    );

    let reloaded_off = LauncherState::open_with_layout(layout).unwrap();
    assert!(!reloaded_off.global_root_enabled);
}
