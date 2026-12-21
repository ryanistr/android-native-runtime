mod args;
mod commands;
mod context;
mod error;

use args::preprocess_args;
use error::CliError;
use runtime_core::exit_codes::ExitCode;
use serde_json::json;

fn run() -> Result<(), CliError> {
    let parsed = preprocess_args(std::env::args().skip(1));
    let args = &parsed.positionals;

    if args.is_empty() {
        if !parsed.json {
            print_help();
        }
        return Err(CliError::Validation("missing subcommand".to_string()));
    }

    match args[0].as_str() {
        "--help" | "-h" | "help" => {
            print_help();
            Ok(())
        }
        "--version" | "-V" | "version" => {
            let v = env!("CARGO_PKG_VERSION");
            if parsed.json {
                println!("{}", json!({"name": "anr", "version": v}));
            } else {
                println!("anr {v}");
            }
            Ok(())
        }
        "runtime" => commands::runtime::handle(&args[1..], parsed.json),
        "policy-service" => commands::runtime::policy_service(&args[1..], parsed.json),
        "root" => commands::root::handle(&args[1..], &parsed.raw_after_dash_dash, parsed.json),
        "module" => commands::module::handle(&args[1..], parsed.json),
        "profile" => commands::profile::handle(&args[1..], parsed.json),
        "app" => commands::app::handle(&args[1..], parsed.json),
        "snapshot" => commands::snapshot::handle(&args[1..], parsed.json),
        "diag" => commands::diag::handle(&args[1..], parsed.json),
        "bench" => commands::bench::handle(&args[1..], parsed.json),
        other => Err(CliError::Validation(format!(
            "unknown subcommand '{other}'"
        ))),
    }
}

fn print_help() {
    eprintln!(
        "anr — Android Native Runtime CLI\n\n\
         USAGE:\n  anr [--json] <SUBCOMMAND> [ARGS]\n\n\
         SUBCOMMANDS:\n  \
           runtime   stage DIR SHA256 | fetch HTTPS_DIR SHA256 | verify SHA256 | activate SHA256 | plan | start | restart | stop | status | config\n  policy-service   start | stop | status\n  \
           root      status | enable | disable | policy | exec | audit\n  \
           module    install | list | enable | disable | remove\n  \
           profile   list | switch | create | delete\n  \
           app       install | update | launch | list | remove | share | unshare\n  \
           snapshot  create | list | rollback\n  \
           diag      [--profile <id>]\n  \
           bench     [--profile <id>]\n"
    );
}

fn main() -> std::process::ExitCode {
    let parsed_json = preprocess_args(std::env::args().skip(1)).json;
    match run() {
        Ok(()) => ExitCode::Success.into(),
        Err(err) => {
            let code = err.exit_code();
            if parsed_json {
                let obj = json!({
                    "error": err.to_string(),
                    "exit_code": code.as_i32(),
                });
                eprintln!("{obj}");
            } else {
                eprintln!("error ({}): {err}", code.as_i32());
            }
            code.into()
        }
    }
}
