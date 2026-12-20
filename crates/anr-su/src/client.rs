use crate::error::AnrSuError;
use runtime_core::proto::{
    decode_line, encode_line, host_socket_path, JsonRpcRequest, JsonRpcResponse, RpcId, RpcMethod,
    SuAuthorizeRequest, SuAuthorizeResponse, CONTAINER_SOCKET_PATH,
};
use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// JSON-RPC 2.0 client communicating with `rootsvc` / `RootRpcServer` over UDS (F-21, F-23).
#[derive(Debug, Clone)]
pub struct SuClient {
    socket_path: PathBuf,
    timeout: Option<Duration>,
}

impl SuClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: Some(Duration::from_secs(60)),
        }
    }

    /// Resolves the default socket path:
    /// 1. `ANR_ROOTSVC_SOCK` if set and non-empty
    /// 2. `/dev/anr/rootsvc.sock` inside container if present
    /// 3. `$ANR_DATA_DIR/runtime/rootsvc.sock` if `ANR_DATA_DIR` is set and non-empty
    /// 4. Otherwise the host `rootsvc.sock` path.
    pub fn default_socket() -> Self {
        if let Ok(sock) = std::env::var("ANR_ROOTSVC_SOCK") {
            let trimmed = sock.trim();
            if !trimmed.is_empty() {
                return Self::new(trimmed);
            }
        }
        let container_sock = Path::new(CONTAINER_SOCKET_PATH);
        if container_sock.exists() {
            return Self::new(container_sock);
        }
        if let Ok(data_dir) = std::env::var("ANR_DATA_DIR") {
            let trimmed = data_dir.trim();
            if !trimmed.is_empty() {
                return Self::new(Path::new(trimmed).join("runtime").join("rootsvc.sock"));
            }
        }
        Self::new(host_socket_path())
    }

    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Sends a raw [`JsonRpcRequest`] over line-delimited JSON-RPC 2.0 UDS and returns the response.
    pub fn call_raw(&self, req: &JsonRpcRequest) -> Result<JsonRpcResponse, AnrSuError> {
        let mut stream = UnixStream::connect(&self.socket_path)?;
        stream.set_read_timeout(self.timeout)?;
        stream.set_write_timeout(self.timeout)?;

        let line = encode_line(req)?;
        stream.write_all(line.as_bytes())?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let resp_line = match crate::daemon::read_bounded_line(&mut reader, 256 * 1024)? {
            Some(l) => l,
            None => {
                return Err(AnrSuError::IpcMessage(
                    "EOF from rootsvc before receiving JSON-RPC response".to_string(),
                ));
            }
        };

        let resp: JsonRpcResponse = decode_line(&resp_line)?;
        Ok(resp)
    }

    /// Requests `su.authorize` from the host root-manager over UDS.
    pub fn authorize(&self, req: &SuAuthorizeRequest) -> Result<SuAuthorizeResponse, AnrSuError> {
        let rpc_req = JsonRpcRequest::from_typed(RpcId::Number(1), RpcMethod::SuAuthorize, req)?;
        let resp = self.call_raw(&rpc_req)?;

        if let Some(err) = resp.error {
            return Err(AnrSuError::RpcError {
                code: err.code,
                message: err.message,
            });
        }

        let result_val = resp.result.ok_or_else(|| {
            AnrSuError::IpcMessage("missing result field in JSON-RPC response".to_string())
        })?;
        let auth: SuAuthorizeResponse = serde_json::from_value(result_val)
            .map_err(|e| AnrSuError::IpcMessage(format!("invalid SuAuthorizeResponse: {e}")))?;

        Ok(auth)
    }
}
