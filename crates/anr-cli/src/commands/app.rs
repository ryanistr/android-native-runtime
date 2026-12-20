use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::CliContext;
use crate::error::CliError;
use package_manager::PackageManager;
use serde_json::json;
use std::path::{Path, PathBuf};

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "install" => cmd_install(&args[1..], json_mode),
        "update" => cmd_update(&args[1..], json_mode),
        "share" | "unshare" if args.len() == 3 => {
            let ctx = CliContext::open()?;
            PackageManager::new().share_app(
                &ctx.db,
                ctx.active_profile_id(),
                &args[1],
                &args[2],
                sub == "share",
            )?;
            print_output(
                json_mode,
                &json!({"shared":sub=="share","package":args[1],"profile":args[2]}),
                "App sharing updated",
            );
            Ok(())
        }
        "enable-shared" if args.len()==2=>{
            let ctx=CliContext::open()?;
            PackageManager::new().enable_shared(&ctx.db,&ctx.layout,ctx.active_profile_id(),&args[1])?;
            print_output(json_mode,&json!({"enabled":true,"package":args[1]}),"Verified package for the selected Android user");
            Ok(())
        }
        "launch" => cmd_launch(&args[1..], json_mode),
        "list" => cmd_list(&args[1..], json_mode),
        "remove" => cmd_remove(&args[1..], json_mode),
        "" => Err(CliError::Validation(
            "missing app subcommand (install|update|launch|list|remove|share|unshare|enable-shared)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown app subcommand '{other}'"
        ))),
    }
}

fn parse_apk_and_splits(args: &[String], usage: &str) -> Result<Vec<PathBuf>, CliError> {
    let mut paths = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--split" {
            let val = require_flag_value(args, &mut i, "--split")?;
            paths.push(PathBuf::from(val));
        } else if args[i].starts_with("--") {
            return Err(CliError::Validation(format!(
                "unknown flag '{}' in {usage}",
                args[i]
            )));
        } else {
            paths.push(PathBuf::from(&args[i]));
        }
        i += 1;
    }
    if paths.is_empty() {
        return Err(CliError::Validation(format!("usage: {usage}")));
    }
    Ok(paths)
}

fn cmd_install(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let paths = parse_apk_and_splits(args, "anr app install <apk> [--split <apk>]...")?;
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();

    let res = PackageManager::new().install_app(&ctx.db, &ctx.layout, &profile_id, &refs)?;
    print_output(
        json_mode,
        &res,
        &format!(
            "Installed '{}' v{} (version_code={}, abi={})",
            res.record.package_name,
            res.record.version_name,
            res.record.version_code,
            res.record.abi
        ),
    );
    Ok(())
}

fn cmd_update(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let usage = "anr app update <apk> [--split <apk>]... [--incremental-cache]";
    let mut paths = Vec::new();

    let mut i = 0;
    while i < args.len() {
        if args[i] == "--split" {
            let val = require_flag_value(args, &mut i, "--split")?;
            paths.push(PathBuf::from(val));
        } else if args[i] == "--incremental-cache" {
            // Incremental invalidation is now the default.
        } else if args[i].starts_with("--") {
            return Err(CliError::Validation(format!(
                "unknown flag '{}' in {usage}",
                args[i]
            )));
        } else {
            paths.push(PathBuf::from(&args[i]));
        }
        i += 1;
    }
    if paths.is_empty() {
        return Err(CliError::Validation(format!("usage: {usage}")));
    }

    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();

    let res = PackageManager::new().update_app(&mut ctx.db, &ctx.layout, &profile_id, &refs)?;
    print_output(
        json_mode,
        &res,
        &format!(
            "Updated '{}' ({} -> {}, cache_invalidated={})",
            res.record.package_name,
            res.previous_version_code,
            res.record.version_code,
            res.cache_invalidated
        ),
    );
    Ok(())
}

fn cmd_launch(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if args.len() > 1 {
        return Err(CliError::Validation(format!(
            "unexpected argument '{}' in anr app launch <pkg>",
            args[1]
        )));
    }
    let pkg = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr app launch <pkg>".to_string()))?;
    let ctx = CliContext::open()?;
    let profile = ctx.active_profile_id();
    let activity = PackageManager::new().launch_app(&ctx.db, &ctx.layout, profile, pkg)?;
    print_output(
        json_mode,
        &json!({
            "launched": true,
            "package_name": pkg,
            "profile_id": profile,
            "backend": "adb",
            "activity": activity,
        }),
        &format!("Android confirmed activity '{activity}'"),
    );
    Ok(())
}

fn cmd_list(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr app list"
        )));
    }
    let ctx = CliContext::open()?;
    let apps =
        PackageManager::new().list_apps(&ctx.db, &ctx.layout, Some(ctx.active_profile_id()))?;
    let payload = json!({
        "apps": apps,
    });
    print_output(
        json_mode,
        &payload,
        &format!("{} installed applications", apps.len()),
    );
    Ok(())
}

fn cmd_remove(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if args.len() > 1 {
        return Err(CliError::Validation(format!(
            "unexpected argument '{}' in anr app remove <pkg>",
            args[1]
        )));
    }
    let pkg = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr app remove <pkg>".to_string()))?;
    let ctx = CliContext::open()?;
    let removed =
        PackageManager::new().uninstall_app(&ctx.db, &ctx.layout, ctx.active_profile_id(), pkg)?;
    let payload = json!({
        "removed": removed,
        "package_name": pkg,
    });
    print_output(
        json_mode,
        &payload,
        &format!("Removed '{pkg}' (existed={removed})"),
    );
    Ok(())
}
