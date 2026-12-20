use crate::commands::print_output;
use crate::context::CliContext;
use crate::error::CliError;
use module_engine::customize::CustomizeConfig;
use module_engine::registry::ModuleRegistry;
use module_engine::zip_extract::ZipLimits;
use serde_json::json;
use std::path::Path;

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "install" => cmd_install(&args[1..], json_mode),
        "list" => cmd_list(&args[1..], json_mode),
        "enable" => cmd_toggle(&args[1..], true, json_mode),
        "disable" => cmd_toggle(&args[1..], false, json_mode),
        "remove" => cmd_remove(&args[1..], json_mode),
        "" => Err(CliError::Validation(
            "missing module subcommand (install|list|enable|disable|remove)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown module subcommand '{other}'"
        ))),
    }
}

fn cmd_install(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if args.len() > 1 {
        return Err(CliError::Validation(format!(
            "unexpected argument '{}' in anr module install <zip>",
            args[1]
        )));
    }
    let zip_arg = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr module install <zip>".to_string()))?;
    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let mut registry = ModuleRegistry::new();
    let rec = registry.install_from_zip(
        &mut ctx.db,
        &ctx.layout,
        &profile_id,
        Path::new(zip_arg),
        &ZipLimits::default(),
        &CustomizeConfig {
            block_lifecycle_scripts: ctx.root_cfg.safe_mode,
            ..Default::default()
        },
    )?;

    ctx.root_cfg.pending_restart = true;
    ctx.save_root_cfg()?;

    let payload = json!({
        "module": rec,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!(
            "Installed module '{}' v{} (pending_restart=true)",
            rec.id, rec.version
        ),
    );
    Ok(())
}

fn cmd_list(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr module list"
        )));
    }
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let registry = ModuleRegistry::new();
    let modules = registry.list_modules(&ctx.db, &profile_id)?;
    let payload = json!({
        "profile_id": profile_id,
        "modules": modules,
    });
    print_output(
        json_mode,
        &payload,
        &format!("{} modules in profile '{profile_id}'", modules.len()),
    );
    Ok(())
}

fn cmd_toggle(args: &[String], enabled: bool, json_mode: bool) -> Result<(), CliError> {
    let verb = if enabled { "enable" } else { "disable" };
    if args.len() > 1 {
        return Err(CliError::Validation(format!(
            "unexpected argument '{}' in anr module {verb} <id>",
            args[1]
        )));
    }
    let id = args
        .first()
        .ok_or_else(|| CliError::Validation(format!("usage: anr module {verb} <id>")))?;
    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let mut registry = ModuleRegistry::new();
    let rec = registry.set_module_enabled(&ctx.db, &ctx.layout, &profile_id, id, enabled)?;

    ctx.root_cfg.pending_restart = true;
    ctx.save_root_cfg()?;

    let payload = json!({
        "module": rec,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!(
            "Module '{}' enabled={enabled} (pending_restart=true)",
            rec.id
        ),
    );
    Ok(())
}

fn cmd_remove(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let id = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr module remove <id>".to_string()))?;
    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let mut registry = ModuleRegistry::new();
    registry.remove_module(
        &ctx.db,
        &ctx.layout,
        &profile_id,
        id,
        &CustomizeConfig {
            block_lifecycle_scripts: ctx.root_cfg.safe_mode,
            ..Default::default()
        },
    )?;

    ctx.root_cfg.pending_restart = true;
    ctx.save_root_cfg()?;

    let payload = json!({
        "removed": true,
        "module_id": id,
        "profile_id": profile_id,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!("Removed module '{id}' (pending_restart=true)"),
    );
    Ok(())
}
