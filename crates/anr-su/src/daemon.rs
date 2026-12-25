use crate::client::SuClient;
use crate::error::AnrSuError;
use runtime_core::proto::{
    decode_line, encode_line, JsonRpcRequest, JsonRpcResponse, RpcId, RpcMethod, SuAuthorizeRequest,
};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_IPC_LINE_BYTES: usize = 256 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 64;
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(30);

struct ActiveConnGuard(Arc<AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let take = nl_pos + 1;
            if buf.len() + take > max_bytes {
                reader.consume(take);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "IPC line exceeds maximum allowed size",
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        } else {
            let len = available.len();
            if buf.len() + len > max_bytes {
                reader.consume(len);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "IPC line exceeds maximum allowed size",
                ));
            }
            buf.extend_from_slice(available);
            reader.consume(len);
        }
    }
    let s = String::from_utf8(buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(s))
}

/// Linux `SO_PEERCRED` peer process identity (`pid`, `uid`, `gid`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCredentials {
    pub pid: i32,
    pub uid: u32,
    pub gid: u32,
}

/// Reads `SO_PEERCRED` from a connected Linux Unix domain socket stream.
pub fn read_peer_credentials(stream: &UnixStream) -> Result<PeerCredentials, AnrSuError> {
    let mut ucred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut ucred as *mut libc::ucred).cast::<libc::c_void>(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(AnrSuError::Ipc(std::io::Error::last_os_error()));
    }
    Ok(PeerCredentials {
        pid: ucred.pid,
        uid: ucred.uid,
        gid: ucred.gid,
    })
}

/// Container-side `rootsvc` daemon validating `SO_PEERCRED` on incoming UDS connections
/// and bridging `su.authorize` / RPC requests to the host `rootsvc.sock` (F-21, F-23).
pub struct RootSvcDaemon {
    listen_path: PathBuf,
    upstream_path: PathBuf,
    listener: UnixListener,
    allowed_uid: Option<u32>,
    packages_list: PathBuf,
    shutdown: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
}

impl RootSvcDaemon {
    pub fn bind(
        listen_path: impl Into<PathBuf>,
        upstream_path: impl Into<PathBuf>,
    ) -> Result<Self, AnrSuError> {
        let listen_path = listen_path.into();
        let upstream_path = upstream_path.into();

        if let Some(parent) = listen_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
                if parent != Path::new("/tmp") && parent != Path::new("/var/tmp") {
                    let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o711));
                }
            }
        }
        if listen_path.exists() {
            let _ = fs::remove_file(&listen_path);
        }

        let listener = UnixListener::bind(&listen_path)?;
        fs::set_permissions(&listen_path, fs::Permissions::from_mode(0o666))?;
        listener.set_nonblocking(true)?;

        let current_uid = unsafe { libc::geteuid() };

        Ok(Self {
            listen_path,
            upstream_path,
            listener,
            allowed_uid: Some(current_uid),
            packages_list: PathBuf::from("/data/system/packages.list"),
            shutdown: Arc::new(AtomicBool::new(false)),
            active_conns: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Overrides the allowed peer UID check (or `None` to allow any container UID `0..=65535`).
    pub fn with_allowed_uid(mut self, uid: Option<u32>) -> Self {
        self.allowed_uid = uid;
        self
    }

    /// Overrides the Android package list used to bind a peer UID to its package.
    pub fn with_packages_list(mut self, path: impl Into<PathBuf>) -> Self {
        self.packages_list = path.into();
        self
    }

    pub fn listen_path(&self) -> &Path {
        &self.listen_path
    }

    pub fn upstream_path(&self) -> &Path {
        &self.upstream_path
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    pub fn serve(&self) -> Result<(), AnrSuError> {
        while !self.shutdown.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let prev = self.active_conns.fetch_add(1, Ordering::SeqCst);
                    if prev >= MAX_CONCURRENT_CONNECTIONS {
                        self.active_conns.fetch_sub(1, Ordering::SeqCst);
                        drop(stream);
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
                    let upstream = self.upstream_path.clone();
                    let allowed_uid = self.allowed_uid;
                    let packages_list = self.packages_list.clone();
                    let guard = ActiveConnGuard(Arc::clone(&self.active_conns));
                    thread::spawn(move || {
                        let _guard = guard;
                        let _ = handle_daemon_connection(
                            stream,
                            &upstream,
                            allowed_uid,
                            &packages_list,
                        );
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => return Err(AnrSuError::Ipc(err)),
            }
        }
        Ok(())
    }

    pub fn spawn(self) -> (Arc<AtomicBool>, thread::JoinHandle<Result<(), AnrSuError>>) {
        let shutdown = Arc::clone(&self.shutdown);
        let handle = thread::spawn(move || self.serve());
        (shutdown, handle)
    }
}

impl Drop for RootSvcDaemon {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_file(&self.listen_path);
    }
}

fn handle_daemon_connection(
    mut stream: UnixStream,
    upstream_path: &Path,
    allowed_uid: Option<u32>,
    packages_list: &Path,
) -> Result<(), AnrSuError> {
    let creds = read_peer_credentials(&stream)?;
    if let Some(expected_uid) = allowed_uid {
        if creds.uid != expected_uid {
            let err_resp = JsonRpcResponse::err(
                RpcId::Number(0),
                -32003,
                format!(
                    "SO_PEERCRED rejected: peer uid {} (pid {}) is not authorized",
                    creds.uid, creds.pid
                ),
                None,
            );
            let encoded = encode_line(&err_resp)?;
            stream.write_all(encoded.as_bytes())?;
            stream.flush()?;
            return Ok(());
        }
    }

    let reader_stream = stream.try_clone()?;
    let mut reader = BufReader::new(reader_stream);
    let client = SuClient::new(upstream_path);
    let host_euid = unsafe { libc::geteuid() };

    loop {
        let line = match read_bounded_line(&mut reader, MAX_IPC_LINE_BYTES) {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let err_resp = JsonRpcResponse::err(
                    RpcId::Number(0),
                    -32600,
                    format!("invalid or oversized request frame: {e}"),
                    None,
                );
                let encoded = encode_line(&err_resp)?;
                let _ = stream.write_all(encoded.as_bytes());
                let _ = stream.flush();
                break;
            }
            Err(e) => return Err(AnrSuError::Ipc(e)),
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match decode_line::<JsonRpcRequest>(trimmed) {
            Ok(req) if req.method == "su.exec" => {
                execute_request(&client, &req, creds, packages_list)
            }
            Ok(mut req) => {
                if matches!(req.parsed_method(), Ok(RpcMethod::SuAuthorize))
                    && (allowed_uid.is_none() || creds.uid != host_euid)
                {
                    if let Ok(mut auth_req) =
                        serde_json::from_value::<SuAuthorizeRequest>(req.params.clone())
                    {
                        auth_req.uid = creds.uid;
                        if let Ok(v) = serde_json::to_value(auth_req) {
                            req.params = v;
                        }
                    }
                }
                match client.call_raw(&req) {
                    Ok(resp) => resp,
                    Err(e)
                        if creds.uid == 0
                            && matches!(req.parsed_method(), Ok(RpcMethod::SuAuthorize)) =>
                    {
                        // Guest root callers are authoritative inside the container;
                        // no host upstream is required for them to run guest commands.
                        JsonRpcResponse::ok(
                            req.id,
                            serde_json::json!({
                                "allowed": true,
                                "decision": "allow",
                                "reason": format!("guest root caller (upstream unavailable: {e})"),
                            }),
                        )
                    }
                    Err(e) => JsonRpcResponse::err(
                        req.id,
                        -32006,
                        format!("upstream rootsvc unreachable: {e}"),
                        None,
                    ),
                }
            }
            Err(e) => JsonRpcResponse::err(
                RpcId::Number(0),
                -32700,
                format!("parse error: {e}"),
                None,
            ),
        };

        let encoded = encode_line(&response)?;
        stream.write_all(encoded.as_bytes())?;
        stream.flush()?;
    }

    Ok(())
}

/// Runs a command as the daemon's root user after the host policy allows the
/// peer UID's package. The package is resolved from `packages.list`, never from
/// the request, so an app cannot claim another package's policy.
fn execute_request(
    client: &SuClient,
    req: &JsonRpcRequest,
    creds: PeerCredentials,
    packages_list: &Path,
) -> JsonRpcResponse {
    let command = req
        .params
        .get("command")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let profile = req
        .params
        .get("profile_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("rooted");
    if command.is_empty() || command.len() > 64 * 1024 {
        return JsonRpcResponse::err(req.id.clone(), -32602, "invalid command", None);
    }
    let package = match package_for_uid(packages_list, creds.uid) {
        Some(package) => package,
        None if creds.uid == 0 => "com.android.shell".to_string(),
        None => {
            return JsonRpcResponse::ok(
                req.id.clone(),
                serde_json::json!({
                    "allowed": false,
                    "reason": format!("no package for uid {}", creds.uid),
                }),
            )
        }
    };
    let authorize = SuAuthorizeRequest {
        profile_id: profile.to_string(),
        package_name: package.clone(),
        uid: creds.uid,
        command: command.to_string(),
    };
    let allowed = match client.authorize(&authorize) {
        Ok(response) => response.allowed,
        Err(error) if creds.uid == 0 => {
            eprintln!("su.exec: guest root caller (upstream unavailable: {error})");
            true
        }
        Err(error) => {
            return JsonRpcResponse::err(
                req.id.clone(),
                -32006,
                format!("upstream rootsvc unreachable: {error}"),
                None,
            )
        }
    };
    if !allowed {
        return JsonRpcResponse::ok(
            req.id.clone(),
            serde_json::json!({"allowed": false, "reason": "root policy denied"}),
        );
    }
    match std::process::Command::new(shell())
        .args(["-c", command])
        .output()
    {
        Ok(output) => JsonRpcResponse::ok(
            req.id.clone(),
            serde_json::json!({
                "allowed": true,
                "code": output.status.code().unwrap_or(-1),
                "stdout": String::from_utf8_lossy(&output.stdout),
                "stderr": String::from_utf8_lossy(&output.stderr),
            }),
        ),
        Err(error) => JsonRpcResponse::ok(
            req.id.clone(),
            serde_json::json!({"allowed": true, "code": -1, "stdout": "", "stderr": error.to_string()}),
        ),
    }
}

fn shell() -> &'static Path {
    let android = Path::new("/system/bin/sh");
    if android.exists() {
        android
    } else {
        Path::new("/bin/sh")
    }
}

/// Maps an Android UID to its package using `/data/system/packages.list`.
fn package_for_uid(packages_list: &Path, uid: u32) -> Option<String> {
    let text = fs::read_to_string(packages_list).ok()?;
    text.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let package = fields.next()?;
        (fields.next()?.parse::<u32>().ok()? == uid).then(|| package.to_string())
    })
}
