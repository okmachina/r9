//! Deterministic external UDP test peer for QEMU's real NIC.
//! Bind loopback only; guest traffic reaches it via QEMU's SLIRP
//! gateway. This is never used to implement guest /net or DNS.
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, UdpSocket};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const COUNT: usize = 10;

// Require both paths, in order, with distinct payloads; a raw kernel smoke
// cannot satisfy the native userspace /net assertion.
fn expected(payload: &[u8], count: usize) -> bool {
    if count >= 2 * COUNT {
        return false;
    }
    let prefix = if count < COUNT { b"r9" } else { b"n9" };
    payload.len() == 3 && &payload[..2] == prefix && usize::from(payload[2]) == count % COUNT
}

pub(crate) struct Peer {
    stop: Arc<AtomicBool>,
    replies: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
    tcp_thread: Option<JoinHandle<()>>,
    tcp_done: Arc<AtomicBool>,
}

impl Peer {
    pub(crate) fn start() -> io::Result<Self> {
        let sock = UdpSocket::bind("127.0.0.1:15353")?;
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let listener = TcpListener::bind("127.0.0.1:18080")?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let replies = Arc::new(AtomicUsize::new(0));
        let stopping = stop.clone();
        let count = replies.clone();
        let thread = thread::spawn(move || {
            let mut buf = [0; 64];
            while !stopping.load(Ordering::Relaxed) {
                match sock.recv_from(&mut buf) {
                    Ok((3, addr)) if expected(&buf[..3], count.load(Ordering::Relaxed)) => {
                        let seq = buf[2];
                        if sock.send_to(&[b'o', b'k', seq], addr).is_ok_and(|n| n == 3) {
                            count.fetch_add(1, Ordering::Release);
                        }
                    }
                    Ok(_) => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => break,
                }
            }
        });
        let tcp_done = Arc::new(AtomicBool::new(false));
        let done = tcp_done.clone();
        let stopping = stop.clone();
        let tcp_thread = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut conn, _)) => {
                        let result = (|| -> io::Result<()> {
                            conn.set_read_timeout(Some(Duration::from_secs(4)))?;
                            conn.set_write_timeout(Some(Duration::from_secs(4)))?;
                            let mut request = [0u8; 1600];
                            conn.read_exact(&mut request)?;
                            if !request.iter().enumerate().all(|(i, b)| *b == (i % 251) as u8) {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "guest TCP payload",
                                ));
                            }
                            for b in &mut request {
                                *b ^= 0x5a;
                            }
                            // Distinct writes plus a FIN, not an in-guest fake.
                            for chunk in request.chunks(311) {
                                conn.write_all(chunk)?;
                            }
                            conn.shutdown(Shutdown::Write)?;
                            let mut tail = [0u8; 1];
                            if conn.read(&mut tail)? != 0 {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "guest TCP trailing data",
                                ));
                            }
                            Ok(())
                        })();
                        if result.is_ok() {
                            done.store(true, Ordering::Release);
                        }
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { stop, replies, thread: Some(thread), tcp_thread: Some(tcp_thread), tcp_done })
    }

    pub(crate) fn complete(&self) -> bool {
        self.replies.load(Ordering::Acquire) == 2 * COUNT && self.tcp_done.load(Ordering::Acquire)
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.tcp_thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_independent_peer_sequences() {
        for i in 0..COUNT {
            assert!(expected(&[b'r', b'9', i as u8], i));
            assert!(!expected(&[b'n', b'9', i as u8], i));
            assert!(expected(&[b'n', b'9', i as u8], COUNT + i));
            assert!(!expected(&[b'r', b'9', i as u8], COUNT + i));
        }
        assert!(!expected(b"n9", COUNT));
        assert!(!expected(b"n9\0", 2 * COUNT));
    }
}
