// Native 9P stream runner for an explicitly delegated r9 file descriptor.
// No fallback sockets, host process, ambient global path or second IPC.
// Caller is responsible for publishing/mounting that transport in the
// intended namespace, and transferring fd ownership into serve_fd.
extern crate alloc;
use crate::fontsrv_classic_server::{MAXRPC, Server};
use crate::fontsrv_native_face::Face;
use alloc::vec;
use jetstream_9p::core as p9;
use r9_native::{close, read, write};

struct OwnedFd(i32);
impl Drop for OwnedFd {
    fn drop(&mut self) {
        close(self.0);
    }
}

fn read_exact(fd: i32, mut bytes: &mut [u8]) -> Result<(), &'static str> {
    while !bytes.is_empty() {
        let n = read(fd, bytes);
        if n <= 0 || n as usize > bytes.len() {
            return Err("truncated or unreadable 9P frame");
        }
        bytes = &mut bytes[n as usize..];
    }
    Ok(())
}

fn write_exact(fd: i32, mut bytes: &[u8]) -> Result<(), &'static str> {
    while !bytes.is_empty() {
        let n = write(fd, bytes);
        if n <= 0 || n as usize > bytes.len() {
            return Err("9P reply write failed");
        }
        bytes = &bytes[n as usize..];
    }
    Ok(())
}

/// Runs one installed read-only font server over a native 9P stream.
/// EOF tears down every fid and its immutable snapshot before closing.
/// The fd must be an owned descriptor intentionally delegated by its caller.
pub fn serve_fd(fd: i32, face: &Face<'_>) -> Result<(), &'static str> {
    if fd < 0 {
        return Err("bad service fd");
    }
    let fd = OwnedFd(fd);
    let mut server = Server::new(face);
    let mut buf = vec![0u8; MAXRPC];
    loop {
        // Distinguish clean peer close at the frame boundary from a
        // truncated header. Bound frames by negotiated msize.
        let n = read(fd.0, &mut buf[..1]);
        match n {
            0 => return Ok(()),
            1 => {}
            _ => return Err("9P header read failed"),
        }
        read_exact(fd.0, &mut buf[1..7])?;
        let size = u32::from_le_bytes(buf[..4].try_into().expect("four bytes")) as usize;
        if size < 7 || size > server.frame_limit() {
            return Err("invalid 9P frame size");
        }
        read_exact(fd.0, &mut buf[7..size])?;
        let (frame, used) = p9::decode_tframe(&buf[..size]).map_err(|_| "invalid 9P frame")?;
        if used != size {
            return Err("partial 9P frame");
        }
        let reply = p9::Rframe { tag: frame.tag, msg: server.dispatch(frame.msg) };
        let n = p9::encode_rframe(&reply, &mut buf).map_err(|_| "9P encode failed")?;
        if n > server.frame_limit() {
            return Err("9P reply exceeds negotiated msize");
        }
        write_exact(fd.0, &buf[..n])?;
    }
}
