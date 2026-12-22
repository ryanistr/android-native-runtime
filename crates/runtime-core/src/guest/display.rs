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
    if !valid_package(package) {
        return Err(DisplayError::Rejected("invalid Android package name".into()));
    }
    if !valid_dimensions(width, height) {
        return Err(DisplayError::Rejected(
            "display dimensions must be 128..4096".into(),
        ));
    }
    let request = serde_json::json!({
        "cmd": "display.start",
        "package": package,
        "width": width,
        "height": height,
    });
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
