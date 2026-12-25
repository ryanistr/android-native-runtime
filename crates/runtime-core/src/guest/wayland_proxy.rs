//! Relay socket for the guest's Wayland connection.
//!
//! The guest binds the host compositor socket at `/run/user/1000/wayland-0`.
//! Inside the guest that socket appears owned by guest root (the host user maps
//! to uid 0), so hwcomposer running as `system` cannot connect. This proxy is
//! owned by ANR and world-accessible, and forwards to the real socket.
//!
//! Wayland passes file descriptors as SCM_RIGHTS ancillary data, so the relay
//! uses recvmsg/sendmsg instead of a plain byte copy.
use std::{
    fs,
    io::{self},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

pub struct WaylandProxy {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl WaylandProxy {
    pub fn start(target: &Path, runtime: &Path) -> io::Result<Self> {
        let dir = runtime.join("wayland");
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_dir() => fs::remove_dir_all(&dir)?,
            Ok(_) => return Err(io::Error::other("invalid Wayland proxy directory")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let path = dir.join("proxy.sock");
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777))?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let target = target.to_owned();
        thread::spawn(move || {
            listener.set_nonblocking(true).ok();
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((client, _)) => {
                        if let Ok(server) = UnixStream::connect(&target) {
                            relay(client, server);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { path, stop })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WaylandProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_file(&self.path);
    }
}

fn relay(client: UnixStream, server: UnixStream) {
    let (Ok(client_read), Ok(client_write), Ok(server_read), Ok(server_write)) = (
        client.try_clone(),
        client.try_clone(),
        server.try_clone(),
        server.try_clone(),
    ) else {
        return;
    };
    let forward = thread::spawn(move || pump(server_read, client_write));
    pump(client_read, server_write);
    let _ = forward.join();
}

/// Copies bytes and SCM_RIGHTS file descriptors from one stream to the other.
fn pump(from: UnixStream, to: UnixStream) {
    let mut data = [0u8; 16 * 1024];
    let mut control = [0u8; 256];
    loop {
        let (len, control_len) = match receive(&from, &mut data, &mut control) {
            Ok(received) => received,
            Err(_) => break,
        };
        if len == 0 {
            break;
        }
        let mut sent = 0;
        while sent < len {
            // Ancillary data travels only with the first successful send.
            let cmsg = if sent == 0 {
                &control[..control_len]
            } else {
                &[]
            };
            match send(&to, &data[sent..len], cmsg) {
                Ok(0) | Err(_) => {
                    let _ = to.shutdown(std::net::Shutdown::Both);
                    return;
                }
                Ok(n) => sent += n,
            }
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}

fn receive(from: &UnixStream, data: &mut [u8], control: &mut [u8]) -> io::Result<(usize, usize)> {
    let mut iov = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    // SAFETY: msghdr is a plain C struct, zeroed before the kernel fills it, and
    // the iovec/control buffers outlive the recvmsg call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = control.len();
    let len = unsafe { libc::recvmsg(from.as_raw_fd(), &mut msg, 0) };
    if len < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((len as usize, msg.msg_controllen))
}

fn send(to: &UnixStream, data: &[u8], control: &[u8]) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    // SAFETY: same invariants as `receive`; control points at kernel-written cmsg data.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_ptr().cast_mut().cast();
    msg.msg_controllen = control.len();
    let len = unsafe { libc::sendmsg(to.as_raw_fd(), &msg, 0) };
    if len < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(len as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::fd::RawFd,
    };

    #[test]
    fn forwards_bytes_in_both_directions() {
        let runtime = tempfile::tempdir().unwrap();
        let server = UnixListener::bind(runtime.path().join("real.sock")).unwrap();
        let proxy = WaylandProxy::start(&runtime.path().join("real.sock"), runtime.path()).unwrap();
        let peer = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut buffer = [0u8; 4];
            stream.read_exact(&mut buffer).unwrap();
            stream.write_all(b"pong").unwrap();
            buffer
        });
        for _ in 0..50 {
            if let Ok(mut client) = UnixStream::connect(proxy.path()) {
                client.write_all(b"ping").unwrap();
                let mut reply = [0u8; 4];
                client.read_exact(&mut reply).unwrap();
                assert_eq!(&reply, b"pong");
                assert_eq!(&peer.join().unwrap(), b"ping");
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("proxy never accepted a connection");
    }

    #[test]
    fn forwards_file_descriptors() {
        let runtime = tempfile::tempdir().unwrap();
        let server = UnixListener::bind(runtime.path().join("real.sock")).unwrap();
        let _proxy =
            WaylandProxy::start(&runtime.path().join("real.sock"), runtime.path()).unwrap();
        let peer = thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            let mut data = [0u8; 4];
            let mut control = [0u8; 64];
            let (len, control_len) = receive(&stream, &mut data, &mut control).unwrap();
            assert_eq!(&data[..len], b"ping");
            let received = collect_fds(&control[..control_len]);
            assert_eq!(received.len(), 1);
            received
        });
        let client = loop {
            match UnixStream::connect(_proxy.path()) {
                Ok(client) => break client,
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        };
        let file = fs::File::open("/dev/null").unwrap();
        let fd = file.as_raw_fd();
        let mut control = fd_message(&[fd]);
        let iov = libc::iovec {
            iov_base: b"ping".as_ptr().cast_mut().cast(),
            iov_len: 4,
        };
        // SAFETY: the control buffer encodes one SCM_RIGHTS fd and outlives sendmsg.
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut { iov } as *mut libc::iovec;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = control.len();
            assert_eq!(libc::sendmsg(client.as_raw_fd(), &msg, 0), 4);
        }
        let received = peer.join().unwrap();
        for fd in received {
            // SAFETY: the fd was just received over the socket and is closed once.
            unsafe { libc::close(fd) };
        }
    }

    fn fd_message(fds: &[RawFd]) -> Vec<u8> {
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) } as usize;
        let mut control = vec![0u8; space];
        // SAFETY: the buffer is sized with CMSG_SPACE for the fd payload.
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = control.len();
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as usize;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr().cast(),
                libc::CMSG_DATA(cmsg),
                std::mem::size_of_val(fds),
            );
        }
        control
    }

    fn collect_fds(control: &[u8]) -> Vec<RawFd> {
        // SAFETY: reading the cmsg list written by the kernel into a recvmsg buffer.
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_control = control.as_ptr().cast_mut().cast();
            msg.msg_controllen = control.len();
            let mut fds = Vec::new();
            let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*cmsg).cmsg_len - libc::CMSG_LEN(0) as usize)
                        / std::mem::size_of::<RawFd>();
                    let data = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                    fds.extend(std::slice::from_raw_parts(data, count));
                }
                cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
            }
            fds
        }
    }
}
