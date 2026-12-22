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
                    let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
                }
            }
        }
        if listen_path.exists() {
            let _ = fs::remove_file(&listen_path);
        }

        let listener = UnixListener::bind(&listen_path)?;
        fs::set_permissions(&listen_path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;

        let current_uid = unsafe { libc::geteuid() };

        Ok(Self {
            listen_path,
            upstream_path,
            listener,
            allowed_uid: Some(current_uid),
            shutdown: Arc::new(AtomicBool::new(false)),
            active_conns: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Overrides the allowed peer UID check (or `None` to allow any container UID `0..=65535`).
    pub fn with_allowed_uid(mut self, uid: Option<u32>) -> Self {
        self.allowed_uid = uid;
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
                    let guard = ActiveConnGuard(Arc::clone(&self.active_conns));
                    thread::spawn(move || {
                        let _guard = guard;
                        let _ = handle_daemon_connection(stream, &upstream, allowed_uid);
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
