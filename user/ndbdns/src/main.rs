//! Publish a mountable 9P service at #s/dns. Mount it after /net
//! (mount -a '#s/dns' /net) so /net/dns works alongside TCP and UDP.
//! With no argument use /lib/ndb/local; for a deterministic fixture
//! pass a numeric recursive resolver address and optional port (default 53).
#![no_std]
#![no_main]
extern crate alloc;

use core::{ffi::CStr, net::IpAddr};
use jetstream_9p::core as p9;
use libc::{Errstr, ORDWR, OREAD, close, create, exits, fprint, open, read, write};
use ndbdns::{Config, Exchange, MAXRPC, Server, upstream_port};

struct Udp {
    port: u16,
}
impl Exchange for Udp {
    fn exchange(
        &mut self,
        upstream: core::net::Ipv4Addr,
        query: &[u8],
        response: &mut [u8],
    ) -> Result<usize, &'static str> {
        let mut conn = libc::net::dial_udp(IpAddr::V4(upstream), self.port)
            .map_err(|_| "DNS UDP dial failed")?;
        conn.send(query).map_err(|_| "DNS UDP write failed")?;
        conn.recv(response).map_err(|_| "DNS UDP read failed")
    }
}

fn fatal(message: &str) -> ! {
    fprint(2, format_args!("ndbdns: {message}: {Errstr}\n"));
    exits(message)
}

fn read_exact(fd: i32, mut bytes: &mut [u8]) -> bool {
    while !bytes.is_empty() {
        let n = read(fd, bytes);
        if n <= 0 || n as usize > bytes.len() {
            return false;
        }
        bytes = &mut bytes[n as usize..];
    }
    true
}

fn config(argc: usize, argv: *const *const u8) -> Config {
    if argc > 1 {
        // SAFETY: the kernel's argv contains argc NUL-terminated strings.
        let arg = unsafe { CStr::from_ptr((*argv.add(1)).cast()) };
        let text = arg.to_str().unwrap_or_else(|_| fatal("bad resolver address"));
        return Config::parse(&alloc::format!("dns={text}")).unwrap_or_else(|e| fatal(e));
    }
    let fd = open(c"/lib/ndb/local", OREAD);
    if fd < 0 {
        fatal("open /lib/ndb/local");
    }
    let mut buf = [0; 4097];
    let mut len = 0;
    while len < buf.len() {
        let n = read(fd, &mut buf[len..]);
        if n < 0 || n as usize > buf.len() - len {
            close(fd);
            fatal("read ndb");
        }
        if n == 0 {
            break;
        }
        len += n as usize;
    }
    close(fd);
    if len == buf.len() {
        fatal("ndb too large");
    }
    let text = core::str::from_utf8(&buf[..len]).unwrap_or_else(|_| fatal("bad ndb"));
    Config::parse(text).unwrap_or_else(|e| fatal(e))
}

#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) {
    if argc > 3 {
        fatal("usage: ndbdns [resolver [port]]");
    }
    let port = if argc > 2 {
        // SAFETY: argv has argc NUL-terminated strings.
        let arg = unsafe { CStr::from_ptr((*argv.add(2)).cast()) };
        Some(arg.to_str().unwrap_or_else(|_| fatal("bad resolver port")))
    } else {
        None
    };
    let port = upstream_port(port).unwrap_or_else(|e| fatal(e));
    let mut server = Server::new(config(argc, argv), Udp { port });
    let fd = create(c"#s/dns", ORDWR, 0o666);
    if fd < 0 {
        fatal("create #s/dns");
    }
    let mut buf = alloc::vec![0; MAXRPC];
    loop {
        if !read_exact(fd, &mut buf[..7]) {
            break;
        }
        let size = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if !(7..=MAXRPC).contains(&size) || !read_exact(fd, &mut buf[7..size]) {
            break;
        }
        let Ok((frame, _)) = p9::decode_tframe(&buf[..size]) else {
            break;
        };
        let reply = p9::Rframe { tag: frame.tag, msg: server.dispatch(frame.msg) };
        let Ok(n) = p9::encode_rframe(&reply, &mut buf) else {
            break;
        };
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            let n = write(fd, rest);
            if n <= 0 || n as usize > rest.len() {
                close(fd);
                exits("");
            }
            rest = &rest[n as usize..];
        }
    }
    close(fd);
    exits("");
}
