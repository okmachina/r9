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

/// The serial native runner is shared by the trusted single-channel
/// fixtures. Serial services reply immediately; services with pending
/// reads can dispatch tagged frames and return zero or several replies.
pub(crate) trait StreamService {
    fn frame_limit(&self) -> usize;
    fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage;
    fn dispatch_frame(&mut self, frame: p9::Tframe) -> Result<Vec<p9::Rframe>, &'static str> {
        Ok(vec![p9::Rframe {
            tag: frame.tag,
            msg: self.dispatch(frame.msg),
        }])
    }
}

impl StreamService for Server<'_> {
    fn frame_limit(&self) -> usize {
        Server::frame_limit(self)
    }
    fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        Server::dispatch(self, msg)
    }
}

pub fn serve_fd(fd: i32, face: &Face<'_>) -> Result<(), &'static str> {
    serve_stream(fd, Server::new(face))
}

/// Own the deliberately delegated native descriptor; EOF drops each
/// service's per-session fids and backing before closing the channel.
pub(crate) fn serve_stream(fd: i32, mut server: impl StreamService) -> Result<(), &'static str> {
    if fd < 0 {
        return Err("bad service fd");
    }
    let fd = OwnedFd(fd);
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
        for reply in server.dispatch_frame(frame)? {
            let n = p9::encode_rframe(&reply, &mut buf).map_err(|_| "9P encode failed")?;
            if n > server.frame_limit() {
                return Err("9P reply exceeds negotiated msize");
            }
            write_exact(fd.0, &buf[..n])?;
        }
    }
}
