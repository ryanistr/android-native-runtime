use crate::error::RootManagerError;
use crate::service::RootManagerService;
use runtime_core::proto::{decode_line, encode_line, JsonRpcRequest, JsonRpcResponse, RpcId};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Line-delimited JSON-RPC 2.0 Unix Domain Socket server with `0o600` permissions (F-21).
pub struct RootRpcServer {
    socket_path: PathBuf,
    listener: UnixListener,
    service: Arc<RootManagerService>,
    shutdown: Arc<AtomicBool>,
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
                    let _ = stream.set_nonblocking(false);
                    let service = Arc::clone(&self.service);
                    thread::spawn(move || {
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
    let reader_stream = stream
        .try_clone()
        .map_err(|e| RootManagerError::Ipc(format!("stream clone failed: {e}")))?;
    let mut reader = BufReader::new(reader_stream);
    let mut line = String::new();

    loop {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|e| RootManagerError::Ipc(format!("read_line failed: {e}")))?;
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match decode_line::<JsonRpcRequest>(trimmed) {
            Ok(req) => service.handle_rpc(&req),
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
