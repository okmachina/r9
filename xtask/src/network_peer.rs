//! Deterministic external UDP/TCP/DNS/HTTP test peers for QEMU's real NIC.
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

// Minimal authoritative test endpoint for precisely two names. It does
// not resolve on behalf of the guest: the mounted ndbdns process builds
// DNS queries and parses the wire replies via guest /net/udp.
const LOCAL_QUESTION: &[u8] = b"\x07fixture\x02r9\x04test\0\0\x01\0\x01";
const EXTERNAL_QUESTION: &[u8] = b"\x08external\x02r9\x04test\0\0\x01\0\x01";
const DNS_BOTH: usize = 3;

fn dns_answer(query: &[u8]) -> Option<(Vec<u8>, usize)> {
    if query.len() < 12 || query[2..12] != [1, 0, 0, 1, 0, 0, 0, 0, 0, 0] {
        return None;
    }
    let (ip, seen) = match &query[12..] {
        q if q == LOCAL_QUESTION => ([127, 0, 0, 1], 1),
        q if q == EXTERNAL_QUESTION => ([10, 0, 2, 2], 2),
        _ => return None,
    };
    let mut response = query.to_vec();
    response[2..4].copy_from_slice(&[0x81, 0x80]);
    response[6..8].copy_from_slice(&1u16.to_be_bytes());
    response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
    response.extend_from_slice(&ip);
    Some((response, seen))
}

const HTTP_RESPONSE: &[u8] = b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n\
    <html><head><title>External fixture</title></head>\
    <body><h1>external r9 fixture</h1><p>Fetched from QEMU peer.</p></body></html>";

fn expected_http(request: &[u8]) -> bool {
    let Ok(text) = core::str::from_utf8(request) else { return false };
    text.starts_with("GET / HTTP/1.0\r\n")
        && text.ends_with("\r\n\r\n")
        && text
            .split("\r\n")
            .any(|line| line == "Host: external.r9.test" || line == "Host: external.r9.test:18081")
}

pub(crate) struct Peer {
    stop: Arc<AtomicBool>,
    replies: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
    tcp_thread: Option<JoinHandle<()>>,
    tcp_done: Arc<AtomicBool>,
    dns_thread: Option<JoinHandle<()>>,
    dns_seen: Arc<AtomicUsize>,
    http_thread: Option<JoinHandle<()>>,
    http_done: Arc<AtomicBool>,
}

impl Peer {
    pub(crate) fn start() -> io::Result<Self> {
        let sock = UdpSocket::bind("127.0.0.1:15353")?;
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let listener = TcpListener::bind("127.0.0.1:18080")?;
        listener.set_nonblocking(true)?;
        let dns = UdpSocket::bind("127.0.0.1:15354")?;
        dns.set_read_timeout(Some(Duration::from_millis(100)))?;
        let http = TcpListener::bind("127.0.0.1:18081")?;
        http.set_nonblocking(true)?;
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
                        // First native userspace reply arrives only after
                        // the guest has entered a timed readiness wait.
                        if &buf[..2] == b"n9" && seq == 0 {
                            thread::sleep(Duration::from_millis(500));
                        }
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
                            // A delayed server greeting is independent of
                            // ACK handling for guest writes. The guest must
                            // wait for real TCP receive progress first.
                            thread::sleep(Duration::from_millis(500));
                            conn.write_all(b"!")?;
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
        let dns_seen = Arc::new(AtomicUsize::new(0));
        let seen = dns_seen.clone();
        let stopping = stop.clone();
        let dns_thread = thread::spawn(move || {
            let mut buf = [0u8; 512];
            while !stopping.load(Ordering::Relaxed) {
                match dns.recv_from(&mut buf) {
                    Ok((n, addr)) => {
                        if let Some((answer, bit)) = dns_answer(&buf[..n])
                            && dns.send_to(&answer, addr).is_ok_and(|n| n == answer.len())
                        {
                            seen.fetch_or(bit, Ordering::Release);
                        }
                    }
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
        let http_done = Arc::new(AtomicBool::new(false));
        let done = http_done.clone();
        let stopping = stop.clone();
        let http_thread = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match http.accept() {
                    Ok((mut conn, _)) => {
                        let result = (|| -> io::Result<()> {
                            conn.set_read_timeout(Some(Duration::from_secs(4)))?;
                            conn.set_write_timeout(Some(Duration::from_secs(4)))?;
                            let mut request = Vec::new();
                            let mut buf = [0u8; 512];
                            while !request.ends_with(b"\r\n\r\n") && request.len() < 4096 {
                                let n = conn.read(&mut buf)?;
                                if n == 0 {
                                    break;
                                }
                                request.extend_from_slice(&buf[..n]);
                            }
                            if request.len() > 4096 || !expected_http(&request) {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "external HTTP request",
                                ));
                            }
                            conn.write_all(HTTP_RESPONSE)?;
                            conn.shutdown(Shutdown::Write)?;
                            let mut tail = [0; 1];
                            if conn.read(&mut tail)? != 0 {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "external HTTP trailing data",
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
        Ok(Self {
            stop,
            replies,
            thread: Some(thread),
            tcp_thread: Some(tcp_thread),
            tcp_done,
            dns_thread: Some(dns_thread),
            dns_seen,
            http_thread: Some(http_thread),
            http_done,
        })
    }

    pub(crate) fn status(&self) -> String {
        format!(
            "UDP replies {}/{}, TCP {}, DNS local={}, external={}, HTTP {}",
            self.replies.load(Ordering::Acquire),
            2 * COUNT,
            self.tcp_done.load(Ordering::Acquire),
            self.dns_seen.load(Ordering::Acquire) & 1 != 0,
            self.dns_seen.load(Ordering::Acquire) & 2 != 0,
            self.http_done.load(Ordering::Acquire)
        )
    }

    pub(crate) fn complete(&self) -> bool {
        self.replies.load(Ordering::Acquire) == 2 * COUNT
            && self.tcp_done.load(Ordering::Acquire)
            && self.dns_seen.load(Ordering::Acquire) == DNS_BOTH
            && self.http_done.load(Ordering::Acquire)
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
        if let Some(t) = self.dns_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.http_thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authoritative_fixture_queries_and_http_request() {
        for (question, expected, bit) in
            [(LOCAL_QUESTION, [127, 0, 0, 1], 1), (EXTERNAL_QUESTION, [10, 0, 2, 2], 2)]
        {
            let mut q = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
            q.extend_from_slice(question);
            let (a, seen) = dns_answer(&q).unwrap();
            assert_eq!(seen, bit);
            assert_eq!(&a[..2], &q[..2]);
            assert_eq!(&a[2..8], &[0x81, 0x80, 0, 1, 0, 1]);
            assert_eq!(&a[12..q.len()], question);
            assert_eq!(&a[a.len() - 4..], &expected);
            assert!(dns_answer(&q[..q.len() - 1]).is_none());
            q[2] = 0x80;
            assert!(dns_answer(&q).is_none());
        }
        assert!(expected_http(b"GET / HTTP/1.0\r\nHost: external.r9.test\r\n\r\n"));
        assert!(expected_http(b"GET / HTTP/1.0\r\nHost: external.r9.test:18081\r\n\r\n"));
        assert!(!expected_http(b"GET / HTTP/1.0\r\nHost: fixture.r9.test\r\n\r\n"));
        assert!(!expected_http(b"GET /other HTTP/1.0\r\nHost: external.r9.test\r\n\r\n"));
    }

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
