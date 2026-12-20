use crate::args::require_flag_value;
use crate::commands::print_output;
use crate::context::CliContext;
use crate::error::CliError;
use binary_translator::run_deterministic_benchmarks;

pub fn handle(args: &[String], json_mode: bool) -> Result<(), CliError> {
    let mut profile_override: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--profile" {
            profile_override = Some(require_flag_value(args, &mut i, "--profile")?);
        } else {
            return Err(CliError::Validation(format!(
                "unknown flag '{}' in bench",
                args[i]
            )));
        }
        i += 1;
    }

    let ctx = CliContext::open()?;
    let profile_id = profile_override.unwrap_or_else(|| ctx.active_profile_id().to_string());

    let report = run_deterministic_benchmarks(&profile_id).map_err(CliError::Validation)?;
    let md = report.to_markdown();
    print_output(json_mode, &report, &md);
    Ok(())
}
