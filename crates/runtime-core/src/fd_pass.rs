//! Sends and receives a single file descriptor alongside stream bytes.
//!
//! The display path uses this to carry dmabuf fds (and later fences) from the
//! guest helper to the launcher over the existing Unix sockets.
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    os::unix::net::UnixStream,
};

/// Maximum ancillary payload accepted for one message (a few fds).
const CONTROL_LEN: usize = 64;

/// Writes all of `data`, attaching `fd` (if any) to the first byte.
pub fn send_with_fd(stream: &UnixStream, data: &[u8], fd: Option<RawFd>) -> io::Result<()> {
    let mut sent = 0;
    while sent < data.len() {
        let attach = if sent == 0 { fd } else { None };
        let written = send_chunk(stream, &data[sent..], attach)?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        sent += written;
    }
    Ok(())
}

fn send_chunk(stream: &UnixStream, data: &[u8], fd: Option<RawFd>) -> io::Result<usize> {
    let mut control = [0u8; CONTROL_LEN];
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    // SAFETY: msghdr is plain C data, zeroed before the kernel reads it; the
    // iovec and control buffer outlive the sendmsg call.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        if let Some(fd) = fd {
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) as usize;
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as usize;
            std::ptr::copy_nonoverlapping(
                (&fd as *const RawFd).cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                std::mem::size_of::<RawFd>(),
            );
        }
        let written = libc::sendmsg(stream.as_raw_fd(), &msg, libc::MSG_NOSIGNAL);
        if written < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(written as usize)
    }
}

/// Receives one message worth of bytes plus any attached descriptors.
pub fn recv_with_fd(stream: &UnixStream, data: &mut [u8]) -> io::Result<(usize, Vec<OwnedFd>)> {
    let mut control = [0u8; CONTROL_LEN];
    let mut iov = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    // SAFETY: same invariants as `send_chunk`; received fds are adopted below.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = control.len();
        let len = libc::recvmsg(stream.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC);
        if len < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut fds = Vec::new();
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let payload = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let count = payload / std::mem::size_of::<RawFd>();
                let received = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                for index in 0..count {
                    fds.push(OwnedFd::from_raw_fd(*received.add(index)));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
        Ok((len as usize, fds))
    }
}

/// Relays one message unchanged, including all descriptors and the int payload
/// that Android's hardware-buffer handle format carries alongside them.
pub fn relay_message(from: &UnixStream, to: &UnixStream) -> io::Result<usize> {
    let mut data = [0u8; 512];
    let mut control = [0u8; CONTROL_LEN * 4];
    let mut iov = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    // SAFETY: msghdr is plain C data; the buffers outlive the calls.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = control.len();
        let len = libc::recvmsg(from.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC);
        if len < 0 {
            return Err(io::Error::last_os_error());
        }
        let len = len as usize;
        let control_len = msg.msg_controllen;
        let mut sent = 0;
        while sent < len {
            let mut out_iov = libc::iovec {
                iov_base: data.as_mut_ptr().add(sent).cast(),
                iov_len: len - sent,
            };
            let mut out: libc::msghdr = std::mem::zeroed();
            out.msg_iov = &mut out_iov;
            out.msg_iovlen = 1;
            if sent == 0 && control_len > 0 {
                out.msg_control = control.as_mut_ptr().cast();
                out.msg_controllen = control_len;
            }
            let written = libc::sendmsg(to.as_raw_fd(), &out, libc::MSG_NOSIGNAL);
            if written < 0 {
                return Err(io::Error::last_os_error());
            }
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            sent += written as usize;
        }
        Ok(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom, Write};

    #[test]
    fn round_trips_bytes_without_a_fd() {
        let (a, b) = UnixStream::pair().unwrap();
        send_with_fd(&a, b"hello", None).unwrap();
        let mut buffer = [0u8; 8];
        let (len, fds) = recv_with_fd(&b, &mut buffer).unwrap();
        assert_eq!(&buffer[..len], b"hello");
        assert!(fds.is_empty());
    }

    #[test]
    fn round_trips_a_file_descriptor() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"payload").unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        send_with_fd(&a, b"header", Some(file.as_raw_fd())).unwrap();
        let mut buffer = [0u8; 16];
        let (len, fds) = recv_with_fd(&b, &mut buffer).unwrap();
        assert_eq!(&buffer[..len], b"header");
        assert_eq!(fds.len(), 1);
        let mut received = std::fs::File::from(fds.into_iter().next().unwrap());
        let mut text = String::new();
        received.read_to_string(&mut text).unwrap();
        assert_eq!(text, "payload");
    }

    #[test]
    fn relays_multiple_descriptors_with_their_int_payload() {
        let (helper, supervisor) = UnixStream::pair().unwrap();
        let (presenter, launcher) = UnixStream::pair().unwrap();
        let mut first = tempfile::tempfile().unwrap();
        let mut second = tempfile::tempfile().unwrap();
        first.write_all(b"one").unwrap();
        second.write_all(b"two").unwrap();
        // A hardware-buffer handle message: ints in the data, fds in the control.
        let payload = [1u32.to_ne_bytes(), 2u32.to_ne_bytes(), 9u32.to_ne_bytes()].concat();
        let fds = [first.as_raw_fd(), second.as_raw_fd()];
        // SAFETY: the control buffer is sized for two descriptors and outlives sendmsg.
        let sent = unsafe {
            let space = libc::CMSG_SPACE((fds.len() * 4) as u32) as usize;
            let mut control = vec![0u8; space];
            let mut iov = libc::iovec {
                iov_base: payload.as_ptr().cast_mut().cast(),
                iov_len: payload.len(),
            };
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = control.len();
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN((fds.len() * 4) as u32) as usize;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr().cast(),
                libc::CMSG_DATA(cmsg),
                fds.len() * 4,
            );
            libc::sendmsg(helper.as_raw_fd(), &msg, libc::MSG_NOSIGNAL)
        };
        assert_eq!(sent as usize, payload.len());

        relay_message(&supervisor, &presenter).unwrap();

        let mut buffer = [0u8; 64];
        let (len, received) = recv_with_fd(&launcher, &mut buffer).unwrap();
        assert_eq!(&buffer[..len], &payload[..]);
        assert_eq!(received.len(), 2);
        for (fd, want) in received.into_iter().zip(["one", "two"]) {
            let mut file = std::fs::File::from(fd);
            file.seek(SeekFrom::Start(0)).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            assert_eq!(text, want);
        }
    }

    #[test]
    fn sends_long_payloads_completely() {
        let (a, b) = UnixStream::pair().unwrap();
        let data = vec![7u8; 512 * 1024];
        let writer = std::thread::spawn(move || send_with_fd(&a, &data, None).unwrap());
        let mut received = Vec::new();
        let mut buffer = [0u8; 8192];
        while received.len() < 512 * 1024 {
            let (len, _) = recv_with_fd(&b, &mut buffer).unwrap();
            assert!(len > 0);
            received.extend_from_slice(&buffer[..len]);
        }
        writer.join().unwrap();
        assert_eq!(received.len(), 512 * 1024);
        assert!(received.iter().all(|byte| *byte == 7));
    }
}
