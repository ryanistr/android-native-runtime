//! Supervisor-side per-app display sessions and frame relay.
use super::display::{
    frame_len, valid_component, valid_dimensions, valid_package, DisplaySession, DEFAULT_DPI,
    MAX_DIM, MAX_KEYCODE, MIN_DIM,
};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

struct SessionEntry {
    session: DisplaySession,
    stop: Arc<AtomicBool>,
}

struct Registry {
    next_id: u64,
    active: HashMap<String, SessionEntry>,
    pending: HashMap<String, Arc<AtomicBool>>,
}

pub struct Shared {
    pub pid: u32,
    pub runtime: std::path::PathBuf,
    registry: Mutex<Registry>,
    pub shutdown: AtomicBool,
}

impl Shared {
    pub fn new(pid: u32, runtime: std::path::PathBuf) -> Self {
        Self {
            pid,
            runtime,
            registry: Mutex::new(Registry {
                next_id: 0,
                active: HashMap::new(),
                pending: HashMap::new(),
            }),
            shutdown: AtomicBool::new(false),
        }
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn has_active_sessions(&self) -> bool {
        !self.registry().active.is_empty()
    }

    pub fn idle(&self) -> bool {
        let registry = self.registry();
        registry.active.is_empty() && registry.pending.is_empty()
    }

    pub fn cancel_all(&self) {
        for entry in self.registry().active.values() {
            entry.stop.store(true, Ordering::SeqCst);
        }
        for stop in self.registry().pending.values() {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

fn failure(message: impl Into<String>) -> Value {
    json!({"ok": false, "error": message.into()})
}

pub fn handle_request(shared: &Arc<Shared>, line: &str) -> Value {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => return failure("malformed display request"),
    };
    match request.get("cmd").and_then(Value::as_str).unwrap_or("") {
        "display.start" => start_request(shared, &request),
        "display.stop" => stop_request(shared, &request),
        "display.list" => list_request(shared),
        _ => failure("unknown guest request"),
    }
}

fn start_request(shared: &Arc<Shared>, request: &Value) -> Value {
    let package = request
        .get("package")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !valid_package(package) {
        return failure("invalid Android package name");
    }
    let width = match request.get("width") {
        None => super::display::DEFAULT_WIDTH as u64,
        Some(value) => match value.as_u64() {
            Some(width) => width,
            None => return failure("invalid display width"),
        },
    };
    let height = match request.get("height") {
        None => super::display::DEFAULT_HEIGHT as u64,
        Some(value) => match value.as_u64() {
            Some(height) => height,
            None => return failure("invalid display height"),
        },
    };
    if width > MAX_DIM as u64
        || height > MAX_DIM as u64
        || !valid_dimensions(width as u32, height as u32)
    {
        return failure("display dimensions must be 128..4096");
    }
    let stop = Arc::new(AtomicBool::new(false));
    let session_id = {
        let mut registry = shared.registry();
        if registry.pending.contains_key(package)
            || registry
                .active
                .values()
                .any(|entry| entry.session.package == package)
        {
            return failure(format!("package already has an active display: {package}"));
        }
        registry.pending.insert(package.to_string(), stop.clone());
        registry.next_id += 1;
        registry.next_id.to_string()
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let worker = shared.clone();
    let id = session_id.clone();
    let package = package.to_string();
    let worker_stop = stop.clone();
    thread::spawn(move || {
        if let Err(error) = run_session(
            &worker,
            &id,
            &package,
            width as u32,
            height as u32,
            &worker_stop,
            &tx,
        ) {
            eprintln!("display[{id}]: {error}");
            let _ = tx.try_send(Err(error.to_string()));
        }
    });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(Ok(session)) => json!({"ok": true, "display": session}),
        Ok(Err(error)) => failure(error),
        Err(_) => {
            stop.store(true, Ordering::SeqCst);
            failure("display session startup timed out")
        }
    }
}

fn stop_request(shared: &Arc<Shared>, request: &Value) -> Value {
    let session = request.get("session").and_then(Value::as_str).unwrap_or("");
    if session.is_empty() {
        return failure("missing display session");
    }
    let registry = shared.registry();
    if let Some(entry) = registry.active.get(session).or_else(|| {
        registry
            .active
            .values()
            .find(|entry| entry.session.package == session)
    }) {
        entry.stop.store(true, Ordering::SeqCst);
        json!({"ok": true})
    } else {
        failure("unknown display session")
    }
}

fn list_request(shared: &Arc<Shared>) -> Value {
    let sessions: Vec<DisplaySession> = shared
        .registry()
        .active
        .values()
        .map(|entry| entry.session.clone())
        .collect();
    json!({"ok": true, "displays": sessions})
}

fn nsenter_base(pid: u32) -> Vec<String> {
    [
        "-t",
        &pid.to_string(),
        "-U",
        "-m",
        "-p",
        "-n",
        "-i",
        "-u",
        "--root",
        "--wd=/",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn guest_command(
    pid: u32,
    uid: u32,
    gid: u32,
    script: &str,
    args: &[String],
    timeout_secs: u32,
) -> io::Result<std::process::Output> {
    let mut command = Command::new("timeout");
    command.args(["-k", "1", &timeout_secs.to_string(), "nsenter"]);
    command.args(nsenter_base(pid));
    command.args([
        &format!("-S{uid}"),
        &format!("-G{gid}"),
        "--",
        "/system/bin/sh",
        "-c",
        script,
        "anr-guest",
    ]);
    command.args(args);
    command.stdin(Stdio::null()).output()
}

fn resolve_activity(pid: u32, package: &str) -> Result<String, String> {
    let script = "export PATH=/system/bin:/vendor/bin; \
        exec cmd package resolve-activity --brief --user 0 \
        -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -p \"$1\"";
    let output = guest_command(pid, 2000, 2000, script, &[package.to_string()], 10)
        .map_err(|error| format!("resolve-activity failed: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let component = stdout.lines().last().unwrap_or("").trim();
    if !output.status.success() || !valid_component(package, component) {
        return Err(format!(
            "no launcher activity for {package} (status={}, output={:?})",
            output.status,
            stdout.trim()
        ));
    }
    Ok(component.to_string())
}

fn launch_activity(
    pid: u32,
    display: u32,
    package: &str,
    component: &str,
) -> Result<(), String> {
    let script = "export PATH=/system/bin:/vendor/bin; \
        exec am start -W --user 0 --display \"$1\" --windowingMode 1 \
        -a android.intent.action.MAIN -c android.intent.category.LAUNCHER \
        -p \"$2\" -n \"$3\"";
    let output = guest_command(
        pid,
        2000,
        2000,
        script,
        &[
            display.to_string(),
            package.to_string(),
            component.to_string(),
        ],
        25,
    )
    .map_err(|error| format!("am start failed: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !stdout.contains("Status: ok") {
        return Err(format!(
            "activity launch unconfirmed (status={}, output={:?})",
            output.status,
            stdout.trim()
        ));
    }
    Ok(())
}

struct PendingGuard {
    shared: Arc<Shared>,
    package: String,
    armed: bool,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if self.armed {
            self.shared.registry().pending.remove(&self.package);
        }
    }
}

struct Metrics {
    frames: AtomicU64,
    dropped: AtomicU64,
    bytes: AtomicU64,
}

fn frame_pump(
    mut stdout: ChildStdout,
    display_id: u32,
    presenter: Arc<Mutex<Option<UnixStream>>>,
    finished: Arc<AtomicBool>,
    metrics: Arc<Metrics>,
) {
    let mut payload = Vec::new();
    loop {
        let mut header = [0u8; 16];
        if stdout.read_exact(&mut header).is_err() {
            finished.store(true, Ordering::SeqCst);
            return;
        }
        let id = u32::from_be_bytes(header[0..4].try_into().unwrap());
        let width = u32::from_be_bytes(header[4..8].try_into().unwrap());
        let height = u32::from_be_bytes(header[8..12].try_into().unwrap());
        let pitch = u32::from_be_bytes(header[12..16].try_into().unwrap());
        if id != display_id {
            eprintln!("display[{display_id}]: frame id {id} does not match session");
            finished.store(true, Ordering::SeqCst);
            return;
        }
        let Some(len) = frame_len(width, height, pitch) else {
            eprintln!("display[{display_id}]: invalid frame geometry {width}x{height} pitch={pitch}");
            finished.store(true, Ordering::SeqCst);
            return;
        };
        payload.resize(len, 0);
        if stdout.read_exact(&mut payload).is_err() {
            finished.store(true, Ordering::SeqCst);
            return;
        }
        let mut guard = presenter.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            metrics.dropped.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let mut failed = false;
        if let Some(stream) = guard.as_mut() {
            if stream.write_all(&header).is_err() || stream.write_all(&payload).is_err() {
                failed = true;
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
        if failed {
            *guard = None;
            finished.store(true, Ordering::SeqCst);
        } else {
            metrics.frames.fetch_add(1, Ordering::Relaxed);
            metrics
                .bytes
                .fetch_add((payload.len() + 16) as u64, Ordering::Relaxed);
        }
    }
}

fn valid_command(bytes: &[u8]) -> Option<[u8; 9]> {
    let packet: [u8; 9] = bytes.try_into().ok()?;
    let op = packet[0];
    let a = i32::from_be_bytes(packet[1..5].try_into().ok()?);
    let b = i32::from_be_bytes(packet[5..9].try_into().ok()?);
    let valid = match op {
        0..=2 => (0..=MAX_DIM as i32).contains(&a) && (0..=MAX_DIM as i32).contains(&b),
        3 => {
            (MIN_DIM as i32..=MAX_DIM as i32).contains(&a)
                && (MIN_DIM as i32..=MAX_DIM as i32).contains(&b)
        }
        4 => (0..=1).contains(&a) && (1..=MAX_KEYCODE).contains(&b),
        _ => false,
    };
    valid.then_some(packet)
}

fn presenter_thread(
    shared: Arc<Shared>,
    listener: UnixListener,
    presenter: Arc<Mutex<Option<UnixStream>>>,
    helper_stdin: Arc<Mutex<Option<ChildStdin>>>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) {
    listener.set_nonblocking(true).ok();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut client: Option<UnixStream> = None;
    let mut buffer: Vec<u8> = Vec::with_capacity(64);
    loop {
        if stop.load(Ordering::SeqCst)
            || finished.load(Ordering::SeqCst)
            || shared.shutdown.load(Ordering::SeqCst)
        {
            break;
        }
        if client.is_none() {
            match listener.accept() {
                Ok((stream, _)) => {
                    if stream.set_nonblocking(false).is_err()
                        || stream
                            .set_read_timeout(Some(Duration::from_millis(100)))
                            .is_err()
                        || stream.set_write_timeout(Some(Duration::from_secs(5))).is_err()
                    {
                        finished.store(true, Ordering::SeqCst);
                        break;
                    }
                    let Ok(clone) = stream.try_clone() else {
                        finished.store(true, Ordering::SeqCst);
                        break;
                    };
                    let mut slot = presenter.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_some() {
                        continue;
                    }
                    *slot = Some(clone);
                    client = Some(stream);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        finished.store(true, Ordering::SeqCst);
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                    continue;
                }
                Err(_) => {
                    finished.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }
        let Some(stream) = client.as_mut() else {
            continue;
        };
        let mut chunk = [0u8; 64];
        match stream.read(&mut chunk) {
            Ok(0) => {
                finished.store(true, Ordering::SeqCst);
                break;
            }
            Ok(n) => {
                buffer.extend_from_slice(&chunk[..n]);
                while buffer.len() >= 9 {
                    let packet = &buffer[..9];
                    if let Some(valid) = valid_command(packet) {
                        let mut guard = helper_stdin.lock().unwrap_or_else(|e| e.into_inner());
                        let (ok, closed) = match guard.as_mut() {
                            Some(stdin) => (stdin.write_all(&valid).is_ok(), false),
                            None => (false, true),
                        };
                        drop(guard);
                        if closed || !ok {
                            finished.store(true, Ordering::SeqCst);
                            break;
                        }
                    }
                    buffer.drain(..9);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => {
                finished.store(true, Ordering::SeqCst);
                break;
            }
        }
    }
    if let Some(stream) = client.take() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    if let Ok(mut slot) = presenter.lock() {
        if let Some(stream) = slot.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn run_session(
    shared: &Arc<Shared>,
    session_id: &str,
    package: &str,
    width: u32,
    height: u32,
    stop: &Arc<AtomicBool>,
    ready: &SyncSender<Result<DisplaySession, String>>,
) -> io::Result<()> {
    let mut pending = PendingGuard {
        shared: shared.clone(),
        package: package.to_string(),
        armed: true,
    };
    let activity = match resolve_activity(shared.pid, package) {
        Ok(activity) => activity,
        Err(error) => {
            let _ = ready.try_send(Err(error));
            return Ok(());
        }
    };
    if stop.load(Ordering::SeqCst) || shared.shutdown.load(Ordering::SeqCst) {
        let _ = ready.try_send(Err("display session cancelled".to_string()));
        return Ok(());
    }
    let script = "export PATH=/system/bin:/vendor/bin\n\
        export ANDROID_ROOT=/system ANDROID_DATA=/data ANDROID_ART_ROOT=/apex/com.android.art\n\
        export ANDROID_I18N_ROOT=/apex/com.android.i18n ANDROID_TZDATA_ROOT=/apex/com.android.tzdata\n\
        export CLASSPATH=/dev/anr-display.jar\n\
        while read -r op key value; do\n\
          case \"$key\" in BOOTCLASSPATH|DEX2OATBOOTCLASSPATH) export \"$key=$value\";; esac\n\
        done < /data/system/environ/classpath\n\
        exec app_process /system/bin org.anr.DisplayHost \"$1\" \"$2\" \"$3\"";
    let mut command = Command::new("nsenter");
    command
        .args(nsenter_base(shared.pid))
        .args(["-S1000", "-G1000", "--", "/system/bin/sh", "-c", script, "anr-display"])
        .args([
            width.to_string(),
            height.to_string(),
            DEFAULT_DPI.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = ready.try_send(Err(format!("display helper spawn failed: {error}")));
            return Ok(());
        }
    };
    let helper_stdout = child.stdout.take().expect("piped stdout");
    let helper_stdin = Arc::new(Mutex::new(child.stdin.take()));
    let stderr = child.stderr.take().expect("piped stderr");
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let (id_tx, id_rx) = mpsc::channel::<u32>();
    let tail_reader = tail.clone();
    let log_id = session_id.to_string();
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let text = line.trim();
            if text.is_empty() {
                continue;
            }
            eprintln!("display[{log_id}]: {text}");
            if let Some(rest) = text.strip_prefix("ANR_DISPLAY=") {
                if let Ok(id) = rest.parse::<u32>() {
                    let _ = id_tx.send(id);
                }
            }
            let mut tail = tail_reader.lock().unwrap_or_else(|e| e.into_inner());
            if tail.len() == 8 {
                tail.pop_front();
            }
            tail.push_back(text.to_string());
        }
    });
    let display_id = match id_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(id) => id,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let detail = tail
                .lock()
                .map(|t| t.iter().cloned().collect::<Vec<_>>().join(" | "))
                .unwrap_or_default();
            let _ = ready.try_send(Err(format!(
                "virtual display startup failed: {detail}"
            )));
            return Ok(());
        }
    };
    let displays = shared.runtime.join("displays");
    let socket_path = displays.join(format!("{session_id}.sock"));
    let listener = match UnixListener::bind(&socket_path) {
        Ok(listener) => listener,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = ready.try_send(Err(format!("display socket bind failed: {error}")));
            return Ok(());
        }
    };
    let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));
    let presenter: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));
    let finished = Arc::new(AtomicBool::new(false));
    let metrics = Arc::new(Metrics {
        frames: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
    });
    let pump = {
        let presenter = presenter.clone();
        let finished = finished.clone();
        let metrics = metrics.clone();
        let stdout = helper_stdout;
        thread::spawn(move || frame_pump(stdout, display_id, presenter, finished, metrics))
    };
    let input = {
        let presenter = presenter.clone();
        let stdin = helper_stdin.clone();
        let stop = stop.clone();
        let finished = finished.clone();
        let shared = shared.clone();
        thread::spawn(move || presenter_thread(shared, listener, presenter, stdin, stop, finished))
    };
    let launch = if stop.load(Ordering::SeqCst) || shared.shutdown.load(Ordering::SeqCst) {
        Err("display session cancelled".to_string())
    } else {
        launch_activity(shared.pid, display_id, package, &activity)
    };
    if let Err(error) = launch {
        stop.store(true, Ordering::SeqCst);
        finished.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = helper_stdin.lock() {
            guard.take();
        }
        terminate_child(&mut child);
        let _ = pump.join();
        let _ = input.join();
        let _ = fs::remove_file(&socket_path);
        let _ = ready.try_send(Err(error));
        return Ok(());
    }
    let session = DisplaySession {
        session: session_id.to_string(),
        package: package.to_string(),
        display: display_id,
        socket: socket_path.to_string_lossy().into_owned(),
        activity,
    };
    {
        let mut registry = shared.registry();
        registry.pending.remove(package);
        pending.armed = false;
        if stop.load(Ordering::SeqCst) || shared.shutdown.load(Ordering::SeqCst) {
            drop(registry);
            stop.store(true, Ordering::SeqCst);
            finished.store(true, Ordering::SeqCst);
            if let Ok(mut guard) = helper_stdin.lock() {
                guard.take();
            }
            terminate_child(&mut child);
            let _ = pump.join();
            let _ = input.join();
            let _ = fs::remove_file(&socket_path);
            let _ = ready.try_send(Err("display session cancelled".to_string()));
            return Ok(());
        }
        registry.active.insert(
            session_id.to_string(),
            SessionEntry {
                session: session.clone(),
                stop: stop.clone(),
            },
        );
    }
    if ready.send(Ok(session)).is_err() {
        stop.store(true, Ordering::SeqCst);
    }
    loop {
        if stop.load(Ordering::SeqCst)
            || finished.load(Ordering::SeqCst)
            || shared.shutdown.load(Ordering::SeqCst)
        {
            break;
        }
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    stop.store(true, Ordering::SeqCst);
    finished.store(true, Ordering::SeqCst);
    if let Ok(mut guard) = helper_stdin.lock() {
        guard.take();
    }
    terminate_child(&mut child);
    let _ = pump.join();
    let _ = input.join();
    let _ = fs::remove_file(&socket_path);
    shared.registry().active.remove(session_id);
    eprintln!(
        "display[{session_id}] closed package={package} display={display_id} frames={} dropped={} bytes={}",
        metrics.frames.load(Ordering::Relaxed),
        metrics.dropped.load(Ordering::Relaxed),
        metrics.bytes.load(Ordering::Relaxed)
    );
    Ok(())
}

fn terminate_child(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}


#[cfg(test)]
mod tests {
    use super::*;

    fn command(op: u8, a: i32, b: i32) -> [u8; 9] {
        let mut packet = [0u8; 9];
        packet[0] = op;
        packet[1..5].copy_from_slice(&a.to_be_bytes());
        packet[5..9].copy_from_slice(&b.to_be_bytes());
        packet
    }

    #[test]
    fn presenter_commands_are_bounded() {
        assert_eq!(valid_command(&command(0, 0, 0)), Some(command(0, 0, 0)));
        assert_eq!(
            valid_command(&command(2, 4096, 4096)),
            Some(command(2, 4096, 4096))
        );
        assert_eq!(valid_command(&command(3, 128, 4096)), Some(command(3, 128, 4096)));
        assert_eq!(valid_command(&command(4, 1, 300)), Some(command(4, 1, 300)));
        assert_eq!(valid_command(&command(0, -1, 0)), None);
        assert_eq!(valid_command(&command(0, 4097, 0)), None);
        assert_eq!(valid_command(&command(3, 127, 600)), None);
        assert_eq!(valid_command(&command(4, 2, 4)), None);
        assert_eq!(valid_command(&command(4, 0, 0)), None);
        assert_eq!(valid_command(&command(4, 0, 301)), None);
        assert_eq!(valid_command(&command(5, 0, 0)), None);
        assert_eq!(valid_command(&[0u8; 8]), None);
    }

    #[test]
    fn supervisor_requests_validate_before_guest_access() {
        let shared = Arc::new(Shared::new(1, std::path::PathBuf::from("/nonexistent")));
        assert!(!shared.has_active_sessions());
        assert!(shared.idle());
        let list = handle_request(&shared, r#"{"cmd":"display.list"}"#);
        assert_eq!(list["ok"], true);
        assert_eq!(list["displays"].as_array().unwrap().len(), 0);
        for line in [
            "not json",
            r#"{"cmd":"unknown"}"#,
            r#"{"cmd":"display.start","package":"../x","width":640,"height":480}"#,
            r#"{"cmd":"display.start","package":"com.example","width":64,"height":480}"#,
            r#"{"cmd":"display.start","package":"com.example","width":8192,"height":480}"#,
            r#"{"cmd":"display.start","package":"com.example","width":"640","height":480}"#,
            r#"{"cmd":"display.stop","session":""}"#,
            r#"{"cmd":"display.stop","session":"missing"}"#,
        ] {
            let response = handle_request(&shared, line);
            assert_eq!(response["ok"], false, "{line}");
        }
    }
}
