//! Deterministic external UDP test peer for QEMU's real NIC.
//! Bind loopback only; guest traffic reaches it via QEMU's SLIRP
//! gateway. This is never used to implement guest /net or DNS.
use std::io;
use std::net::UdpSocket;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const COUNT: usize = 10;

pub(crate) struct Peer {
    stop: Arc<AtomicBool>,
    replies: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl Peer {
    pub(crate) fn start() -> io::Result<Self> {
        let sock = UdpSocket::bind("127.0.0.1:15353")?;
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let replies = Arc::new(AtomicUsize::new(0));
        let stopping = stop.clone();
        let count = replies.clone();
        let thread = thread::spawn(move || {
            let mut buf = [0; 64];
            while !stopping.load(Ordering::Relaxed) {
                match sock.recv_from(&mut buf) {
                    Ok((3, addr))
                        if &buf[..2] == b"r9"
                            && usize::from(buf[2]) == count.load(Ordering::Relaxed) =>
                    {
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
        Ok(Self { stop, replies, thread: Some(thread) })
    }

    pub(crate) fn complete(&self) -> bool {
        self.replies.load(Ordering::Acquire) == COUNT
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
