use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::CliContext;
use crate::error::CliError;
use application_storage::snapshot::{SnapshotKind, SnapshotManifest, SnapshotStore};
use module_engine::recovery::RecoveryManager;
use module_engine::registry::ModuleRegistry;
use root_manager::policy_store::RootPolicyStore;
use serde_json::json;

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "create" => cmd_create(&args[1..], json_mode),
        "list" => cmd_list(&args[1..], json_mode),
        "rollback" => cmd_rollback(&args[1..], json_mode),
        "" => Err(CliError::Validation(
            "missing snapshot subcommand (create|list|rollback)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown snapshot subcommand '{other}'"
        ))),
    }
}

fn cmd_create(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let mut kind_str = "manual".to_string();
    let mut notes: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--kind" => {
                kind_str = require_flag_value(args, &mut i, "--kind")?;
            }
            "--notes" => {
                notes = Some(require_flag_value(args, &mut i, "--notes")?);
            }
            other => {
                return Err(CliError::Validation(format!(
                    "unknown flag '{other}' in snapshot create"
                )));
            }
        }
        i += 1;
    }

    let kind = SnapshotKind::from_db(&kind_str)?;
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let root_enabled = RootPolicyStore::new(&ctx.db)
        .is_root_enabled(&profile_id)
        .unwrap_or(false);
    let active_modules: Vec<String> = ModuleRegistry::new()
        .list_modules(&ctx.db, &profile_id)?
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| m.id)
        .collect();

    let rec = SnapshotStore::new(&ctx.db).create_snapshot(
        &profile_id,
        kind,
        &SnapshotManifest {
            active_modules,
            root_enabled,
            notes,
        },
    )?;

    let payload = json!({
        "id": rec.id,
        "snapshot_id": rec.id,
        "profile_id": rec.profile_id,
        "kind": rec.kind.as_str(),
        "manifest": rec.manifest,
        "created_at": rec.created_at,
    });
    print_output(
        json_mode,
        &payload,
        &format!("Created snapshot '{}' (kind={})", rec.id, rec.kind.as_str()),
    );
    Ok(())
}

fn cmd_list(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr snapshot list"
        )));
    }
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let snapshots = SnapshotStore::new(&ctx.db).list_snapshots(&profile_id)?;
    let payload = json!({
        "profile_id": profile_id,
        "snapshots": snapshots,
    });
    print_output(
        json_mode,
        &payload,
        &format!("{} snapshots in profile '{profile_id}'", snapshots.len()),
    );
    Ok(())
}

fn cmd_rollback(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let id = args
        .first()
        .ok_or_else(|| CliError::Validation("usage: anr snapshot rollback <id>".to_string()))?;
    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();

    let rec = RecoveryManager::rollback_to_snapshot(&mut ctx.db, &ctx.layout, &profile_id, id)?;
    ctx.root_cfg.safe_mode = false;
    ctx.root_cfg.pending_restart = true;
    ctx.save_root_cfg()?;

    let payload = json!({
        "restored": true,
        "snapshot_id": rec.id,
        "profile_id": rec.profile_id,
        "active_modules": rec.manifest.active_modules,
        "root_enabled": rec.manifest.root_enabled,
        "safe_mode": ctx.root_cfg.safe_mode,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!("Rolled back profile '{profile_id}' to snapshot '{}'", rec.id),
    );
    Ok(())
}
