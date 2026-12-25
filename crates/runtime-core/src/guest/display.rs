//! Per-app VirtualDisplay protocol shared by supervisor, CLI, launcher and presenter.
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

pub const DEFAULT_WIDTH: u32 = 800;
pub const DEFAULT_HEIGHT: u32 = 600;
pub const DEFAULT_DPI: u32 = 160;
/// Set in the first header word when a file descriptor accompanies the frame.
pub const FRAME_FD_FLAG: u32 = 1 << 31;
pub const MIN_DIM: u32 = 128;
pub const MAX_DIM: u32 = 4096;
pub const MAX_PITCH: u32 = 16384;
pub const MAX_FRAME_BYTES: usize = 72 * 1024 * 1024;
pub const MAX_KEYCODE: i32 = 300;

/// Compiled DisplayHost dex jar staged into the guest `/dev` tmpfs by mount.sh.
pub const DISPLAY_JAR: &[u8] = include_bytes!("../../../graphics-bridge/display/display.jar");

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct DisplaySession {
    pub session: String,
    pub package: String,
    pub display: u32,
    pub socket: String,
    pub activity: String,
}

#[derive(Debug)]
pub enum DisplayError {
    Unavailable,
    Rejected(String),
    Io(io::Error),
}

impl fmt::Display for DisplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => write!(f, "Android guest is unavailable"),
            Self::Rejected(message) => write!(f, "{message}"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DisplayError {}

impl From<io::Error> for DisplayError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn valid_package(package: &str) -> bool {
    if package.is_empty() || package.len() > 128 {
        return false;
    }
    let mut segments = package.split('.');
    if segments.clone().count() < 2 {
        return false;
    }
    let Some(first) = segments.next() else {
        return false;
    };
    if !first.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
        return false;
    }
    segments.all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
    }) && first
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn valid_component(package: &str, component: &str) -> bool {
    let Some(class) = component.strip_prefix(&format!("{package}/")) else {
        return false;
    };
    !class.is_empty()
        && class.len() <= 256
        && class
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'$'))
}

pub fn valid_dimensions(width: u32, height: u32) -> bool {
    (MIN_DIM..=MAX_DIM).contains(&width) && (MIN_DIM..=MAX_DIM).contains(&height)
}

pub fn frame_len(width: u32, height: u32, pitch: u32) -> Option<usize> {
    if !valid_dimensions(width, height) || pitch < width.checked_mul(4)? || pitch > MAX_PITCH {
        return None;
    }
    let len = (height as usize - 1)
        .checked_mul(pitch as usize)?
        .checked_add(width as usize * 4)?;
    (len <= MAX_FRAME_BYTES).then_some(len)
}

fn exchange(runtime: &Path, request: &serde_json::Value) -> Result<Option<serde_json::Value>, DisplayError> {
    let mut stream = match UnixStream::connect(runtime.join("guest.sock")) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(error.into()),
    };
    stream.set_read_timeout(Some(Duration::from_secs(70)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut bytes = Vec::new();
    stream.take(64 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 64 * 1024 {
        return Err(DisplayError::Rejected("invalid guest display response".into()));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

impl From<serde_json::Error> for DisplayError {
    fn from(error: serde_json::Error) -> Self {
        Self::Io(io::Error::new(io::ErrorKind::InvalidData, error))
    }
}

fn response_error(response: &serde_json::Value) -> DisplayError {
    DisplayError::Rejected(
        response
            .get("error")
            .and_then(|value| value.as_str())
            .unwrap_or("guest rejected display request")
            .to_string(),
    )
}

pub fn start_display(
    runtime: &Path,
    package: &str,
    width: u32,
    height: u32,
) -> Result<DisplaySession, DisplayError> {
    start_display_with(runtime, package, width, height, DEFAULT_DPI, &[])
}

pub fn start_display_with_dpi(
    runtime: &Path,
    package: &str,
    width: u32,
    height: u32,
    dpi: u32,
) -> Result<DisplaySession, DisplayError> {
    start_display_with(runtime, package, width, height, dpi, &[])
}

/// Starts a display and passes `extras` as `--es key value` intent extras to the activity.
pub fn start_display_with(
    runtime: &Path,
    package: &str,
    width: u32,
    height: u32,
    dpi: u32,
    extras: &[(&str, &str)],
) -> Result<DisplaySession, DisplayError> {
    start_display_inner(runtime, package, width, height, dpi, extras, false)
}

/// Starts a display for the external SDL presenter (`anr-window`), which
/// consumes CPU frames. Embedded launcher displays keep the dmabuf path.
pub fn start_display_for_window(
    runtime: &Path,
    package: &str,
    width: u32,
    height: u32,
) -> Result<DisplaySession, DisplayError> {
    start_display_inner(runtime, package, width, height, DEFAULT_DPI, &[], true)
}

fn start_display_inner(
    runtime: &Path,
    package: &str,
    width: u32,
    height: u32,
    dpi: u32,
    extras: &[(&str, &str)],
    cpu: bool,
) -> Result<DisplaySession, DisplayError> {
    if !valid_package(package) {
        return Err(DisplayError::Rejected("invalid Android package name".into()));
    }
    if !valid_dimensions(width, height) {
        return Err(DisplayError::Rejected(
            "display dimensions must be 128..4096".into(),
        ));
    }
    if !(120..=640).contains(&dpi) {
        return Err(DisplayError::Rejected("display dpi must be 120..640".into()));
    }
    let extras: serde_json::Map<String, serde_json::Value> = extras
        .iter()
        .map(|(key, value)| ((*key).to_string(), serde_json::Value::String((*value).to_string())))
        .collect();
    let mut request = serde_json::json!({
        "cmd": "display.start",
        "package": package,
        "width": width,
        "height": height,
        "dpi": dpi,
        "extras": extras,
    });
    if cpu {
        request["cpu"] = serde_json::Value::Bool(true);
    }
    let response = exchange(runtime, &request)?.ok_or(DisplayError::Unavailable)?;
    if response.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(response_error(&response));
    }
    let serialized = response.get("display").cloned().ok_or_else(|| {
        DisplayError::Rejected("invalid guest display response".into())
    })?;
    let session: DisplaySession = serde_json::from_value(serialized)?;
    Ok(session)
}

pub fn stop_display(runtime: &Path, session: &str) -> Result<bool, DisplayError> {
    let request = serde_json::json!({"cmd": "display.stop", "session": session});
    let Some(response) = exchange(runtime, &request)? else {
        return Ok(false);
    };
    if response.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(response_error(&response));
    }
    Ok(true)
}

pub fn list_displays(runtime: &Path) -> Result<Vec<DisplaySession>, DisplayError> {
    let request = serde_json::json!({"cmd": "display.list"});
    let Some(response) = exchange(runtime, &request)? else {
        return Ok(Vec::new());
    };
    if response.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(response_error(&response));
    }
    let sessions = response.get("displays").cloned().unwrap_or_default();
    Ok(serde_json::from_value(sessions)?)
}

pub fn presenter_path() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("ANR_WINDOW_BIN") {
        return Ok(PathBuf::from(path));
    }
    let exe = std::env::current_exe()?;
    let sibling = exe
        .parent()
        .ok_or_else(|| io::Error::other("binary has no parent directory"))?
        .join("anr-window");
    if sibling.is_file() {
        return Ok(sibling);
    }
    Ok(PathBuf::from("anr-window"))
}

/// Graphical session variables a GUI presenter (`anr-window`) child needs to
/// reach the compositor. `anr app launch` and the in-launcher app menu run in
/// the desktop session; the supervised guest daemon is headless and must not
/// own a Wayland socket. Only these known keys are ever forwarded to the
/// presenter, so a sanitized or sparse daemon environment cannot drop the
/// compositor target and no arbitrary daemon variable leaks to the child.
pub const PRESENTER_ENV_ALLOW: &[&str] = &[
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "XAUTHORITY",
];

fn apply_presenter_env(command: &mut Command) {
    for &key in PRESENTER_ENV_ALLOW {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

#[cfg(test)]
mod presenter_env_allow_tests {
    use super::*;

    #[test]
    fn allow_list_is_exactly_the_graphical_session_vars() {
        assert_eq!(
            PRESENTER_ENV_ALLOW,
            ["WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DISPLAY", "XAUTHORITY"]
        );
    }

    #[test]
    fn apply_forwards_each_graphical_var_present_in_the_caller() {
        let mut command = Command::new("true");
        apply_presenter_env(&mut command);
        let queued: std::collections::HashSet<std::ffi::OsString> = command
            .get_envs()
            .filter_map(|(key, value)| value.map(|_| key.to_os_string()))
            .collect();
        for &key in PRESENTER_ENV_ALLOW {
            if std::env::var_os(key).is_some() {
                assert!(
                    queued.contains(std::ffi::OsStr::new(key)),
                    "{key} must be queued for the presenter child"
                );
            }
        }
    }
}

/// Foreground transition emitted by the guest `DisplayHost` when the top task
/// on its display changes: `ANR_FG=<package> task=<taskId>`. The supervisor
/// uses the task id to move a Play-Store-launched task onto its own display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundEvent {
    pub package: String,
    pub task_id: u32,
}

pub fn parse_foreground_event(line: &str) -> Option<ForegroundEvent> {
    let line = line.trim();
    let rest = line.strip_prefix("ANR_FG=")?.trim();
    let mut fields = rest.split_whitespace();
    let pkg = fields.next()?;
    if pkg.is_empty() || !pkg.contains('.') {
        return None;
    }
    let mut task_id = 0u32;
    for field in fields {
        let value = field.strip_prefix("task=")?;
        task_id = value.parse().ok()?;
    }
    Some(ForegroundEvent {
        package: pkg.to_string(),
        task_id,
    })
}

/// Package that owns the permanent embedded launcher display.
pub const VENDING_PACKAGE: &str = "com.android.vending";

/// Supervisor routing decision for a guest foreground change. The guest
/// emits `ANR_FG` only when the foreground package actually changes, so a
/// non-vending package arriving on the vending display is itself the
/// debounced launch signal; the policy is stateless and cannot self-loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForegroundRoute {
    /// No window action: vending itself, an empty/invalid event, or a
    /// non-embedded (already per-app) display session.
    Ignore,
    /// Hand this newly foregrounded app to its own presenter/window. The
    /// executor starts a dedicated display + `anr-window` and re-pins vending.
    OpenExternalWindow { package: String },
}

pub fn route_foreground(session_package: &str, foreground_package: &str) -> ForegroundRoute {
    let pkg = foreground_package.trim();
    if session_package == VENDING_PACKAGE
        && !pkg.is_empty()
        && pkg != VENDING_PACKAGE
        && pkg.contains('.')
    {
        ForegroundRoute::OpenExternalWindow {
            package: pkg.to_string(),
        }
    } else {
        ForegroundRoute::Ignore
    }
}

#[cfg(test)]
mod routing_policy_tests {
    use super::*;

    #[test]
    fn vending_display_foreground_app_opens_an_external_window() {
        assert_eq!(
            route_foreground(VENDING_PACKAGE, "com.HoYoverse.hkrpgoversea"),
            ForegroundRoute::OpenExternalWindow {
                package: "com.HoYoverse.hkrpgoversea".to_string()
            }
        );
    }

    #[test]
    fn ignores_vending_itself_empty_invalid_and_other_sessions() {
        assert_eq!(
            route_foreground(VENDING_PACKAGE, VENDING_PACKAGE),
            ForegroundRoute::Ignore
        );
        assert_eq!(route_foreground(VENDING_PACKAGE, ""), ForegroundRoute::Ignore);
        assert_eq!(
            route_foreground(VENDING_PACKAGE, "bad pkg"),
            ForegroundRoute::Ignore
        );
        assert_eq!(
            route_foreground(VENDING_PACKAGE, "nosuchdot"),
            ForegroundRoute::Ignore
        );
        // A per-app game display session never triggers another window.
        assert_eq!(
            route_foreground("com.HoYoverse.hkrpgoversea", "com.other.Game"),
            ForegroundRoute::Ignore
        );
    }

    #[test]
    fn change_only_events_keep_policy_stateless_and_loop_free() {
        // Returning to Play Store is ignored; the next distinct foreground
        // app is a fresh change-only event and routes without stored state.
        assert_eq!(
            route_foreground(VENDING_PACKAGE, VENDING_PACKAGE),
            ForegroundRoute::Ignore
        );
        assert_eq!(
            route_foreground(VENDING_PACKAGE, "com.miHoYo.GenshinImpact"),
            ForegroundRoute::OpenExternalWindow {
                package: "com.miHoYo.GenshinImpact".to_string()
            }
        );
    }
}

#[cfg(test)]
mod foreground_event_tests {
    use super::*;

    #[test]
    fn parses_foreground_package_event() {
        assert_eq!(
            parse_foreground_event("ANR_FG=com.android.vending"),
            Some(ForegroundEvent {
                package: "com.android.vending".to_string(),
                task_id: 0,
            })
        );
        assert_eq!(
            parse_foreground_event("  ANR_FG=com.HoYoverse.hkrpgoversea task=100  \n"),
            Some(ForegroundEvent {
                package: "com.HoYoverse.hkrpgoversea".to_string(),
                task_id: 100,
            })
        );
    }

    #[test]
    fn rejects_non_events_and_malformed_packages() {
        assert_eq!(parse_foreground_event("ANR_DISPLAY=2"), None);
        assert_eq!(parse_foreground_event("ANR_FG="), None);
        assert_eq!(parse_foreground_event("ANR_FG=bad pkg"), None);
        assert_eq!(parse_foreground_event("ANR_FG=nosuchdot"), None);
        assert_eq!(parse_foreground_event("ANR_FG=com.ok task=bad"), None);
        assert_eq!(parse_foreground_event("ANR_FG=com.ok extra=1"), None);
        assert_eq!(parse_foreground_event("random log line"), None);
    }
}

pub fn spawn_presenter(
    runtime: &Path,
    session: &DisplaySession,
    wait: bool,
) -> io::Result<Option<ExitStatus>> {
    let presenter = presenter_path()?;
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("display.log"))?;
    log.write_all(format!("launch {} session={}\n", session.package, session.session).as_bytes())?;
    let mut command = Command::new(presenter);
    command
        .args([&session.package, &session.socket])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    apply_presenter_env(&mut command);
    if wait {
        let status = command.status()?;
        return Ok(Some(status));
    }
    command.process_group(0);
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(None)
}

pub fn write_display_jar(runtime: &Path) -> io::Result<PathBuf> {
    let jar = runtime.join("display.jar");
    let tmp = runtime.join("display.jar.tmp");
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    file.write_all(DISPLAY_JAR)?;
    drop(file);
    fs::rename(tmp, &jar)?;
    Ok(jar)
}
