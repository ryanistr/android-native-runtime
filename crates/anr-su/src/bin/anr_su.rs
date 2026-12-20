use anr_su::client::SuClient;
use anr_su::error::AnrSuError;
use anr_su::exec::{execute_controlled, SuExecConfig};
use runtime_core::exit_codes::ExitCode;
use runtime_core::proto::SuAuthorizeRequest;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

struct CliArgs {
    profile_id: String,
    package_name: String,
    uid: u32,
    socket_path: Option<PathBuf>,
    command: String,
    args: Vec<String>,
}

fn print_usage() {
    println!(
        "anr-su {} — Controlled Android superuser entrypoint\n\n\
         USAGE:\n\
         \x20 anr-su [OPTIONS] -- <COMMAND> [ARGS...]\n\
         \x20 anr-su [OPTIONS] -c <SHELL_CMD>\n\n\
         OPTIONS:\n\
         \x20 --profile <ID>      Runtime profile ID (default: \"rooted\")\n\
         \x20 --package <PKG>     Calling Android package name (default: \"com.android.shell\")\n\
         \x20 --uid <UID>         Calling UID (default: current euid)\n\
         \x20 --socket <PATH>     Override rootsvc UDS path\n\
         \x20 -c <CMD>            Execute command via /bin/sh -c\n\
         \x20 -h, --help          Show this help\n\
         \x20 -V, --version       Show version",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_args() -> Result<Option<CliArgs>, AnrSuError> {
    let mut profile_id = "rooted".to_string();
    let mut package_name = "com.android.shell".to_string();
    let mut uid = unsafe { libc::geteuid() };
    let mut socket_path: Option<PathBuf> = None;
    let mut shell_cmd: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();

    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("anr-su {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--profile" => {
                i += 1;
                profile_id = raw
                    .get(i)
                    .ok_or_else(|| AnrSuError::InvalidArgs("--profile requires a value".into()))?
                    .clone();
            }
            "--package" => {
                i += 1;
                package_name = raw
                    .get(i)
                    .ok_or_else(|| AnrSuError::InvalidArgs("--package requires a value".into()))?
                    .clone();
            }
            "--uid" => {
                i += 1;
                let s = raw
                    .get(i)
                    .ok_or_else(|| AnrSuError::InvalidArgs("--uid requires a value".into()))?;
                uid = s
                    .parse::<u32>()
                    .map_err(|_| AnrSuError::InvalidArgs(format!("invalid --uid '{s}'")))?;
            }
            "--socket" => {
                i += 1;
                let s = raw
                    .get(i)
                    .ok_or_else(|| AnrSuError::InvalidArgs("--socket requires a value".into()))?;
                socket_path = Some(PathBuf::from(s));
            }
            "--no-sandbox" => {
                return Err(AnrSuError::PolicyDenied(
                    "--no-sandbox is disabled by security policy".into(),
                ));
            }
            "-c" => {
                i += 1;
                shell_cmd = Some(
                    raw.get(i)
                        .ok_or_else(|| AnrSuError::InvalidArgs("-c requires a command".into()))?
                        .clone(),
                );
            }
            "--" => {
                positional.extend(raw[i + 1..].iter().cloned());
                break;
            }
            other if other.starts_with('-') => {
                return Err(AnrSuError::InvalidArgs(format!("unknown flag '{other}'")));
            }
            _ => {
                positional.extend(raw[i..].iter().cloned());
                break;
            }
        }
        i += 1;
    }

    let (command, args) = if let Some(cmd) = shell_cmd {
        ("/bin/sh".to_string(), vec!["-c".to_string(), cmd])
    } else if !positional.is_empty() {
        let cmd = positional[0].clone();
        let rest = positional[1..].to_vec();
        (cmd, rest)
    } else {
        return Err(AnrSuError::InvalidArgs(
            "no command specified; pass -c <cmd> or -- <command>".into(),
        ));
    };

    Ok(Some(CliArgs {
        profile_id,
        package_name,
        uid,
        socket_path,
        command,
        args,
    }))
}

fn run() -> Result<i32, AnrSuError> {
    let Some(cli) = parse_args()? else {
        return Ok(ExitCode::Success.as_i32());
    };

    let client = match cli.socket_path {
        Some(p) => SuClient::new(p),
        None => SuClient::default_socket(),
    };

    let full_cmd = if cli.args.is_empty() {
        cli.command.clone()
    } else {
        format!("{} {}", cli.command, cli.args.join(" "))
    };

    let caller_euid = unsafe { libc::geteuid() };
    if caller_euid != 0 && cli.uid != caller_euid {
        return Err(AnrSuError::PolicyDenied(format!(
            "unprivileged caller (uid {caller_euid}) cannot spoof --uid {}",
            cli.uid
        )));
    }

    let auth_req = SuAuthorizeRequest {
        profile_id: cli.profile_id,
        package_name: cli.package_name,
        uid: cli.uid,
        command: full_cmd,
    };

    let auth = client.authorize(&auth_req)?;
    if !auth.allowed {
        return Err(AnrSuError::PolicyDenied(auth.reason));
    }

    let mut exec_cfg = SuExecConfig::new(cli.command, cli.args);
    if caller_euid != 0 {
        exec_cfg.sandbox.drop_caps.clear();
    }

    let output = execute_controlled(&exec_cfg)?;
    let _ = io::stdout().write_all(&output.stdout);
    let _ = io::stderr().write_all(&output.stderr);
    Ok(output.status.code().unwrap_or(1))
}

fn main() {
    match run() {
        Ok(code) => process::exit(code),
        Err(err) => {
            eprintln!("anr-su: {err}");
            process::exit(err.exit_code().as_i32());
        }
    }
}
