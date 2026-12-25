use anr_su::daemon::RootSvcDaemon;
use anr_su::error::AnrSuError;
use runtime_core::exit_codes::ExitCode;
use runtime_core::proto::{host_socket_path, CONTAINER_SOCKET_PATH};
use std::path::PathBuf;
use std::process;

fn print_usage() {
    println!(
        "rootsvc {} — In-container UDS bridge daemon\n\n\
         USAGE:\n\
         \x20 rootsvc [--listen <PATH>] [--upstream <PATH>]\n\n\
         OPTIONS:\n\
         \x20 --listen <PATH>     Container UDS path (default: {CONTAINER_SOCKET_PATH})\n\
         \x20 --upstream <PATH>   Host rootsvc UDS path (default: host_socket_path())\n\
         \x20 -h, --help          Show this help\n\
         \x20 -V, --version       Show version",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_args() -> Result<Option<(PathBuf, PathBuf)>, AnrSuError> {
    let mut listen = PathBuf::from(CONTAINER_SOCKET_PATH);
    let mut upstream = host_socket_path();

    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("rootsvc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--listen" => {
                i += 1;
                let s = raw
                    .get(i)
                    .ok_or_else(|| AnrSuError::InvalidArgs("--listen requires a path".into()))?;
                listen = PathBuf::from(s);
            }
            "--upstream" => {
                i += 1;
                let s = raw
                    .get(i)
                    .ok_or_else(|| AnrSuError::InvalidArgs("--upstream requires a path".into()))?;
                upstream = PathBuf::from(s);
            }
            other => {
                return Err(AnrSuError::InvalidArgs(format!("unknown argument '{other}'")));
            }
        }
        i += 1;
    }

    Ok(Some((listen, upstream)))
}

fn main() {
    let (listen, upstream) = match parse_args() {
        Ok(Some(paths)) => paths,
        Ok(None) => process::exit(ExitCode::Success.as_i32()),
        Err(err) => {
            eprintln!("rootsvc: {err}");
            process::exit(err.exit_code().as_i32());
        }
    };

    let daemon = match RootSvcDaemon::bind(listen, upstream) {
        // Guest apps connect here; SO_PEERCRED still identifies them for policy.
        Ok(d) => d.with_allowed_uid(None),
        Err(err) => {
            eprintln!("rootsvc: {err}");
            process::exit(err.exit_code().as_i32());
        }
    };

    if let Err(err) = daemon.serve() {
        eprintln!("rootsvc: {err}");
        process::exit(err.exit_code().as_i32());
    }
}
