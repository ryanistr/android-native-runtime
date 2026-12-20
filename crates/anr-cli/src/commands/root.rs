use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::{resolve_socket_path, CliContext};
use crate::error::CliError;
use anr_su::client::SuClient;
use anr_su::exec::{execute_controlled, SuExecConfig};
use root_manager::audit::AuditLogger;
use root_manager::policy_store::{RootDecision, RootPolicyStore};
use runtime_core::proto::SuAuthorizeRequest;
use serde_json::json;

pub fn handle(args: &[String], raw_after_dash_dash: &[String], json_mode: bool) -> Result<(), CliError> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "status" => cmd_status(&args[1..], json_mode),
        "enable" => cmd_set_enabled(&args[1..], true, json_mode),
        "disable" => cmd_set_enabled(&args[1..], false, json_mode),
        "policy" => cmd_policy(&args[1..], json_mode),
        "exec" => cmd_exec(&args[1..], raw_after_dash_dash, json_mode),
        "audit" => cmd_audit(&args[1..], json_mode),
        "" => Err(CliError::Validation(
            "missing root subcommand (status|enable|disable|policy|exec|audit)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown root subcommand '{other}'"
        ))),
    }
}

fn cmd_status(args: &[String], json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr root status"
        )));
    }
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let root_enabled = RootPolicyStore::new(&ctx.db).is_root_enabled(&profile_id)?;
    let payload = json!({
        "profile_id": profile_id,
        "root_enabled": root_enabled,
        "safe_mode": ctx.root_cfg.safe_mode,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!("profile={profile_id} root_enabled={root_enabled}"),
    );
    Ok(())
}

fn cmd_set_enabled(args: &[String], enabled: bool, json_mode: bool) -> Result<(), CliError> {
    if let Some(extra) = args.first() {
        let verb = if enabled { "enable" } else { "disable" };
        return Err(CliError::Validation(format!(
            "unexpected argument '{extra}' in anr root {verb}"
        )));
    }
    let mut ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    RootPolicyStore::new(&ctx.db).set_profile_root_enabled(&profile_id, enabled)?;
    ctx.root_cfg.pending_restart = true;
    ctx.save_root_cfg()?;

    let payload = json!({
        "profile_id": profile_id,
        "root_enabled": enabled,
        "pending_restart": ctx.root_cfg.pending_restart,
    });
    print_output(
        json_mode,
        &payload,
        &format!("profile={profile_id} root_enabled={enabled}"),
    );
    Ok(())
}

fn cmd_policy(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let ctx = CliContext::open()?;
    let profile_id = ctx.active_profile_id().to_string();
    let store = RootPolicyStore::new(&ctx.db);
    let action = args.first().map(|s| s.as_str()).unwrap_or("");

    match action {
        "set" => {
            if args.len() < 3 {
                return Err(CliError::Validation(
                    "usage: anr root policy set <pkg> <allow|deny|prompt> [--uid <N>]".to_string(),
                ));
            }
            let pkg = &args[1];
            let dec_str = &args[2];
            let decision = RootDecision::from_db(dec_str)?;
            let mut uid = 10000u32;
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--uid" {
                    let val = require_flag_value(args, &mut i, "--uid")?;
                    uid = val
                        .parse::<u32>()
                        .map_err(|_| CliError::Validation(format!("invalid --uid '{val}'")))?;
                } else {
                    return Err(CliError::Validation(format!(
                        "unknown flag '{}' in root policy set",
                        args[i]
                    )));
                }
                i += 1;
            }
            let record = store.set_policy(&profile_id, pkg, uid, decision)?;
            print_output(
                json_mode,
                &record,
                &format!(
                    "policy set: profile={profile_id} package={pkg} uid={uid} decision={decision}"
                ),
            );
            Ok(())
        }
        "get" => {
            let pkg = args.get(1).ok_or_else(|| {
                CliError::Validation("usage: anr root policy get <pkg>".to_string())
            })?;
            let record = store.get_policy(&profile_id, pkg)?;
            print_output(
                json_mode,
                &record,
                &format!("{:?}", record),
            );
            Ok(())
        }
        "list" => {
            let records = store.list_policies(&profile_id)?;
            let payload = json!({
                "profile_id": profile_id,
                "policies": records,
            });
            print_output(
                json_mode,
                &payload,
                &format!("{} policies in profile '{profile_id}'", records.len()),
            );
            Ok(())
        }
        "" => Err(CliError::Validation(
            "missing policy subcommand (set|get|list)".to_string(),
        )),
        other => Err(CliError::Validation(format!(
            "unknown policy subcommand '{other}'"
        ))),
    }
}

fn cmd_exec(
    args: &[String],
    raw_after_dash_dash: &[String],
    json_mode: bool,
) -> Result<(), CliError> {
    let ctx = CliContext::open()?;
    let mut package_name: Option<String> = None;
    let mut profile_override: Option<String> = None;
    let mut uid = 10000u32;
    let mut cmd_parts: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--package" => {
                package_name = Some(require_flag_value(args, &mut i, "--package")?);
            }
            "--profile" => {
                profile_override = Some(require_flag_value(args, &mut i, "--profile")?);
            }
            "--uid" => {
                let val = require_flag_value(args, &mut i, "--uid")?;
                uid = val
                    .parse::<u32>()
                    .map_err(|_| CliError::Validation(format!("invalid --uid '{val}'")))?;
            }
            other => {
                cmd_parts.push(other.to_string());
            }
        }
        i += 1;
    }

    cmd_parts.extend(raw_after_dash_dash.iter().cloned());

    let pkg = package_name.ok_or_else(|| {
        CliError::Validation("missing --package <pkg> for 'anr root exec'".to_string())
    })?;
    if cmd_parts.is_empty() {
        return Err(CliError::Validation(
            "missing command to execute in 'anr root exec'".to_string(),
        ));
    }

    let profile_id = profile_override.unwrap_or_else(|| ctx.active_profile_id().to_string());
    let command_str = cmd_parts.join(" ");

    let sock_path = resolve_socket_path(&ctx.layout);
    if !sock_path.exists() {
        return Err(CliError::IpcUnreachable(format!(
            "daemon socket not found at {}",
            sock_path.display()
        )));
    }

    let client = SuClient::new(&sock_path);
    let auth = client.authorize(&SuAuthorizeRequest {
        profile_id: profile_id.clone(),
        package_name: pkg.clone(),
        uid,
        command: command_str,
    })?;

    if !auth.allowed {
        return Err(CliError::PolicyViolation(format!(
            "root authorization denied for '{pkg}' in profile '{profile_id}': {}",
            auth.reason
        )));
    }

    let mut exec_cfg = SuExecConfig::new(&cmd_parts[0], cmd_parts[1..].to_vec());
    if unsafe { libc::geteuid() } != 0 {
        exec_cfg.sandbox.drop_caps.clear();
    }
    let output = execute_controlled(&exec_cfg)?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let code = output.status.code().unwrap_or(1);

    if json_mode {
        if code == 0 {
            let payload = json!({
                "allowed": true,
                "profile_id": profile_id,
                "package_name": pkg,
                "exit_code": code,
                "stdout": stdout,
                "stderr": stderr,
            });
            print_output(true, &payload, "");
        }
    } else {
        if !stdout.is_empty() {
            print!("{stdout}");
        }
        if !stderr.is_empty() {
            eprint!("{stderr}");
        }
    }

    if code != 0 {
        return Err(CliError::Validation(format!(
            "controlled command exited with status {code}"
        )));
    }
    Ok(())
}

fn cmd_audit(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let ctx = CliContext::open()?;
    let mut limit = 50usize;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--limit" {
            let val = require_flag_value(args, &mut i, "--limit")?;
            limit = val
                .parse::<usize>()
                .map_err(|_| CliError::Validation(format!("invalid --limit '{val}'")))?;
        } else {
            return Err(CliError::Validation(format!(
                "unknown flag '{}' in root audit",
                args[i]
            )));
        }
        i += 1;
    }

    let logger = AuditLogger::from_layout(&ctx.layout);
    let entries = logger.query_recent(&ctx.db, None, limit)?;
    let payload = json!({
        "entries": entries,
    });
    print_output(
        json_mode,
        &payload,
        &format!("{} audit entries", entries.len()),
    );
    Ok(())
}
