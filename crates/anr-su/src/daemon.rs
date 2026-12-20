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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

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
                    let _ = stream.set_nonblocking(false);
                    let upstream = self.upstream_path.clone();
                    let allowed_uid = self.allowed_uid;
                    thread::spawn(move || {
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
        if creds.uid != expected_uid && creds.uid != 0 {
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
    let mut line = String::new();

    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match decode_line::<JsonRpcRequest>(trimmed) {
            Ok(mut req) => {
                // For su.authorize, if uid in params was 0/unspecified or doesn't match non-root peer,
                // preserve peer UID integrity when peer is non-root.
                if matches!(req.parsed_method(), Ok(RpcMethod::SuAuthorize)) && creds.uid != 0 {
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
