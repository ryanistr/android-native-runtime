use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::CliContext;
use crate::error::CliError;
use application_storage::profile::{ProfileKind, ProfileManager};
use serde_json::json;

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "bind" if args.len() == 3 => {
            let ctx = CliContext::open()?;
            let user = args[2]
                .parse::<u32>()
                .map_err(|_| CliError::Validation("expected numeric Android user ID".into()))?;
            package_manager::AndroidUser::new(&args[1], user)?
                .bind(&ctx.db, ctx.active_profile_id())?;
            print_output(
                json_mode,
                &json!({"profile":ctx.active_profile_id(),"user_id":user}),
                "Android target saved",
            );
            Ok(())
        }
        "accounts" if args.len() == 2 => {
            let action = match args[1].as_str() {
                "show" => package_manager::AccountAction::Manage,
                "add-google" => package_manager::AccountAction::AddGoogle,
                _ => return Err(CliError::Validation("expected show or add-google".into())),
            };
            let ctx = CliContext::open()?;
            package_manager::AndroidUser::load(&ctx.db, &ctx.layout, ctx.active_profile_id())?
                .open_accounts(action)?;
            print_output(
                json_mode,
                &json!({"settings_opened":true}),
                "Continue in Android settings",
            );
            Ok(())
        }
        "list" => cmd_list(&args[1..], json_mode),
        "switch" => cmd_switch(&args[1..], json_mode),
        "create" => cmd_create(&args[1..], json_mode),
        "delete" => cmd_delete(&args[1..], json_mode),
        "" => Err(CliError::Validation(
            "missing profile subcommand (list|switch|create|delete|bind|accounts)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown profile subcommand '{other}'"
        ))),
    }
}

fn cmd_list(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr profile list"
        )));
    }
    let mut ctx = CliContext::open()?;
    let pm = ProfileManager::new(&mut ctx.db, &ctx.layout);
    let profiles = pm.list_profiles()?;
    let payload = json!({
        "profiles": profiles,
    });
    print_output(json_mode, &payload, &format!("{} profiles", profiles.len()));
    Ok(())
}

fn cmd_switch(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if args.len() > 1 {
        return Err(CliError::Validation(format!(
            "unexpected argument '{}' in anr profile switch <id>",
            args[1]
        )));
    }
    let id = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr profile switch <id>".to_string()))?;
    let mut ctx = CliContext::open()?;
    let record = {
        let mut pm = ProfileManager::new(&mut ctx.db, &ctx.layout);
        pm.switch_profile(id)?
    };
    ctx.root_cfg.active_profile = record.id.clone();
    ctx.root_cfg.pending_restart = true;
    ctx.save_root_cfg()?;

    let payload = json!({
        "active_profile": record.id,
        "root_enabled": record.root_enabled,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!("Switched active profile to '{}'", record.id),
    );
    Ok(())
}

fn cmd_create(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let id = args.first().ok_or_else(|| {
        CliError::Validation(
            "usage: anr profile create <id> [--name <name>] [--kind <custom|rooted>] [--root]"
                .to_string(),
        )
    })?;
    if id.starts_with("--") {
        return Err(CliError::Validation(format!(
            "missing profile <id> before flag '{id}' (usage: anr profile create <id> [--name <name>] [--kind <custom|rooted>] [--root])"
        )));
    }

    let mut name: Option<String> = None;
    let mut kind = ProfileKind::Custom;
    let mut root_enabled = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                name = Some(require_flag_value(args, &mut i, "--name")?);
            }
            "--kind" => {
                let k = require_flag_value(args, &mut i, "--kind")?;
                kind = match k.as_str() {
                    "custom" => ProfileKind::Custom,
                    "rooted" => {
                        root_enabled = true;
                        ProfileKind::Rooted
                    }
                    "default" => ProfileKind::Default,
                    other => {
                        return Err(CliError::Validation(format!(
                            "invalid profile kind '{other}'"
                        )));
                    }
                };
            }
            "--root" => {
                root_enabled = true;
            }
            other => {
                return Err(CliError::Validation(format!(
                    "unknown flag '{other}' in profile create"
                )));
            }
        }
        i += 1;
    }

    let display_name = name.unwrap_or_else(|| id.clone());
    let mut ctx = CliContext::open()?;
    let record = {
        let mut pm = ProfileManager::new(&mut ctx.db, &ctx.layout);
        pm.create_profile(id, &display_name, kind, root_enabled)?
    };
    print_output(
        json_mode,
        &record,
        &format!(
            "Created profile '{}' (kind={}, root_enabled={})",
            record.id,
            record.kind.as_str(),
            record.root_enabled
        ),
    );
    Ok(())
}

fn cmd_delete(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let id = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr profile delete <id>".to_string()))?;
    let mut ctx = CliContext::open()?;
    {
        let mut pm = ProfileManager::new(&mut ctx.db, &ctx.layout);
        pm.delete_profile(id)?;
        if let Some(active) = pm.get_active_profile()? {
            ctx.root_cfg.active_profile = active.id;
        }
    }
    ctx.save_root_cfg()?;

    let payload = json!({
        "deleted": true,
        "id": id,
        "active_profile": ctx.root_cfg.active_profile,
    });
    print_output(json_mode, &payload, &format!("Deleted profile '{id}'"));
    Ok(())
}
