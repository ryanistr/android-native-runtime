use crate::error::RootManagerError;
use crate::service::RootManagerService;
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

fn read_peer_uid(stream: &UnixStream) -> Result<u32, RootManagerError> {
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
        return Err(RootManagerError::Ipc(format!(
            "getsockopt(SO_PEERCRED) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(ucred.uid)
}

fn read_bounded_line<R: BufRead>(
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

/// Line-delimited JSON-RPC 2.0 Unix Domain Socket server with `0o600` permissions (F-21).
pub struct RootRpcServer {
    socket_path: PathBuf,
    listener: UnixListener,
    service: Arc<RootManagerService>,
    shutdown: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
}

impl RootRpcServer {
    /// Binds a Unix domain socket at `socket_path` with `0o600` permissions.
    pub fn bind(
        socket_path: impl Into<PathBuf>,
        service: Arc<RootManagerService>,
    ) -> Result<Self, RootManagerError> {
        let socket_path = socket_path.into();
        if let Some(parent) = socket_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    RootManagerError::Ipc(format!(
                        "failed to create socket dir {}: {e}",
                        parent.display()
                    ))
                })?;
                if parent != Path::new("/tmp") && parent != Path::new("/var/tmp") {
                    let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
                }
            }
        }
        if socket_path.exists() {
            let _ = fs::remove_file(&socket_path);
        }

        let listener = UnixListener::bind(&socket_path).map_err(|e| {
            RootManagerError::Ipc(format!(
                "failed to bind UDS {}: {e}",
                socket_path.display()
            ))
        })?;
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).map_err(|e| {
            RootManagerError::Ipc(format!(
                "failed to set 0o600 on {}: {e}",
                socket_path.display()
            ))
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|e| RootManagerError::Ipc(format!("failed to set nonblocking: {e}")))?;

        Ok(Self {
            socket_path,
            listener,
            service,
            shutdown: Arc::new(AtomicBool::new(false)),
            active_conns: Arc::new(AtomicUsize::new(0)),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn shutdown_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    /// Runs the accept loop until [`Self::stop`] is called.
    pub fn serve(&self) -> Result<(), RootManagerError> {
        while !self.shutdown.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _addr)) => {
                    let prev = self.active_conns.fetch_add(1, Ordering::SeqCst);
                    if prev >= MAX_CONCURRENT_CONNECTIONS {
                        self.active_conns.fetch_sub(1, Ordering::SeqCst);
                        drop(stream);
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
                    let service = Arc::clone(&self.service);
                    let guard = ActiveConnGuard(Arc::clone(&self.active_conns));
                    thread::spawn(move || {
                        let _guard = guard;
                        let _ = handle_connection(stream, &service);
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    return Err(RootManagerError::Ipc(format!("UDS accept error: {err}")));
                }
            }
        }
        Ok(())
    }

    /// Spawns the server accept loop in a background thread.
    pub fn spawn(self) -> (Arc<AtomicBool>, thread::JoinHandle<Result<(), RootManagerError>>) {
        let shutdown = Arc::clone(&self.shutdown);
        let handle = thread::spawn(move || self.serve());
        (shutdown, handle)
    }
}

impl Drop for RootRpcServer {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_file(&self.socket_path);
    }
}

fn handle_connection(
    mut stream: UnixStream,
    service: &RootManagerService,
) -> Result<(), RootManagerError> {
    let peer_uid = read_peer_uid(&stream)?;
    let host_euid = unsafe { libc::geteuid() };

    let reader_stream = stream
        .try_clone()
        .map_err(|e| RootManagerError::Ipc(format!("stream clone failed: {e}")))?;
    let mut reader = BufReader::new(reader_stream);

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
                if let Ok(encoded) = encode_line(&err_resp) {
                    let _ = stream.write_all(encoded.as_bytes());
                    let _ = stream.flush();
                }
                break;
            }
            Err(e) => return Err(RootManagerError::Ipc(format!("read_bounded_line failed: {e}"))),
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match decode_line::<JsonRpcRequest>(trimmed) {
            Ok(mut req) => {
                if matches!(req.parsed_method(), Ok(RpcMethod::SuAuthorize)) && peer_uid != host_euid
                {
                    if let Ok(mut auth_req) =
                        serde_json::from_value::<SuAuthorizeRequest>(req.params.clone())
                    {
                        auth_req.uid = peer_uid;
                        if let Ok(v) = serde_json::to_value(auth_req) {
                            req.params = v;
                        }
                    }
                }
                service.handle_rpc(&req)
            }
            Err(e) => JsonRpcResponse::err(
                RpcId::Number(0),
                -32700,
                format!("parse error: {e}"),
                None,
            ),
        };

        let encoded = encode_line(&response)?;
        stream
            .write_all(encoded.as_bytes())
            .map_err(|e| RootManagerError::Ipc(format!("write failed: {e}")))?;
        stream
            .flush()
            .map_err(|e| RootManagerError::Ipc(format!("flush failed: {e}")))?;
    }

    Ok(())
}
