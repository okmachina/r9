//! Native browser-facing networking glue over Plan 9 files. This is not a
//! socket shim or a resolver: the mounted /net/dns service does DNS and
//! /net/tcp owns the transport. The shared query/file ABI follows ndb/dns's
//! rread/rwrite and dnsquery.c, not a newline-delimited socket protocol.

use core::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetError {
    /// Invalid host, address, port or query.
    BadArgument,
    /// A file operation failed.
    Io,
    /// A control write was not accepted in its entirety.
    ShortWrite,
    /// An invalid or overlong response from the mounted service.
    BadReply,
    /// The service returned no address.
    NoAddress,
}

/// Host queries are bounded ASCII DNS names. IDNA conversion belongs to the
/// caller; a trailing dot denotes an absolute name. Refuse whitespace and
/// NUL so the caller cannot inject another file-server command.
pub fn valid_dns_name(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Parse a single ndb/dns A record. ndb/dns returns one record per read
/// (when the read buffer is large enough), not necessarily ending in LF;
/// its %R format separates the fields with spaces and a tab.
pub fn parse_dns_ipv4_record(record: &[u8]) -> Result<Ipv4Addr, NetError> {
    let record = core::str::from_utf8(record).map_err(|_| NetError::BadReply)?;
    let mut words = record.split_ascii_whitespace();
    let owner = words.next().ok_or(NetError::BadReply)?;
    let kind = words.next().ok_or(NetError::BadReply)?;
    let address = words.next().ok_or(NetError::BadReply)?;
    if !valid_dns_name(owner) || kind != "ip" || words.next().is_some() {
        return Err(NetError::BadReply);
    }
    address.parse().map_err(|_| NetError::BadReply)
}

#[cfg(any(test, target_os = "none"))]
mod files {
    use super::*;
    use alloc::format;
    use core::net::IpAddr;

    /// Keep the host-tested protocol sequence identical to the guest path.
    /// A file handle owns its opened fid and closes it on drop.
    pub(super) trait File {
        fn pread(&mut self, buf: &mut [u8], off: i64) -> Result<usize, NetError>;
        fn pwrite(&mut self, buf: &[u8], off: i64) -> Result<usize, NetError>;
    }

    pub(super) trait Fs {
        type Handle: File;
        fn open(&mut self, path: &str) -> Result<Self::Handle, NetError>;
    }

    fn complete_write(file: &mut impl File, msg: &[u8]) -> Result<(), NetError> {
        if file.pwrite(msg, 0)? == msg.len() { Ok(()) } else { Err(NetError::ShortWrite) }
    }

    /// Query and read the response on one opened fid. Positional I/O keeps
    /// writes and reads at offset zero without depending on a shared cursor.
    pub(super) fn resolve(fs: &mut impl Fs, host: &str) -> Result<Ipv4Addr, NetError> {
        if let Ok(ip) = host.parse::<Ipv4Addr>() {
            return Ok(ip);
        }
        if !valid_dns_name(host) {
            return Err(NetError::BadArgument);
        }
        let mut file = fs.open("/net/dns")?;
        complete_write(&mut file, format!("{host} ip").as_bytes())?;
        // A maximum-length A record is well below 1024 bytes. The
        // server caps each read at a single record's end.
        let mut buf = [0u8; 1024];
        let mut off = 0i64;
        let mut first = None;
        loop {
            let n = file.pread(&mut buf, off)?;
            if n == 0 {
                return first.ok_or(NetError::NoAddress);
            }
            if n > buf.len() || off + n as i64 > 8192 {
                return Err(NetError::BadReply);
            }
            let ip = parse_dns_ipv4_record(&buf[..n])?;
            first.get_or_insert(ip);
            off += n as i64;
        }
    }

    /// Keep both open handles alive until the connection is dropped. The
    /// data file is closed before the ctl file (field drop order).
    pub(super) struct Connection<F> {
        pub(super) data: F,
        pub(super) _ctl: F,
    }

    pub(super) fn dial<F: Fs>(
        fs: &mut F,
        host: &str,
        port: u16,
    ) -> Result<Connection<F::Handle>, NetError> {
        if port == 0 {
            return Err(NetError::BadArgument);
        }
        let ip = match host.parse::<IpAddr>() {
            Ok(ip) => ip,
            Err(_) => IpAddr::V4(resolve(fs, host)?),
        };
        connect(fs, "tcp", ip, port)
    }

    /// A connected UDP conversation accepts a numeric resolver address only:
    /// the DNS server must never recursively resolve its own upstream.
    pub(super) fn dial_udp<F: Fs>(
        fs: &mut F,
        ip: IpAddr,
        port: u16,
    ) -> Result<Connection<F::Handle>, NetError> {
        connect(fs, "udp", ip, port)
    }

    fn connect<F: Fs>(
        fs: &mut F,
        protocol: &str,
        ip: IpAddr,
        port: u16,
    ) -> Result<Connection<F::Handle>, NetError> {
        if ip.is_unspecified() || port == 0 {
            return Err(NetError::BadArgument);
        }
        let mut ctl = fs.open(&format!("/net/{protocol}/clone"))?;
        let mut buf = [0; 32];
        let n = ctl.pread(&mut buf, 0)?;
        if n == 0 || n > buf.len() {
            return Err(NetError::BadReply);
        }
        let id = core::str::from_utf8(&buf[..n]).map_err(|_| NetError::BadReply)?.trim();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(NetError::BadReply);
        }
        let id = id.parse::<u32>().map_err(|_| NetError::BadReply)?;
        complete_write(&mut ctl, format!("connect {ip}!{port}").as_bytes())?;
        let data = fs.open(&format!("/net/{protocol}/{id}/data"))?;
        Ok(Connection { data, _ctl: ctl })
    }

    impl<F: File> Connection<F> {
        pub(super) fn read(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
            self.data.pread(buf, -1)
        }

        pub(super) fn write(&mut self, buf: &[u8]) -> Result<usize, NetError> {
            self.data.pwrite(buf, -1)
        }

        pub(super) fn send_datagram(&mut self, bytes: &[u8]) -> Result<(), NetError> {
            // A datagram is indivisible: retrying only its tail would send a
            // second packet. The /net device owns the message boundaries.
            if self.write(bytes)? == bytes.len() { Ok(()) } else { Err(NetError::ShortWrite) }
        }
    }
}

#[cfg(target_os = "none")]
mod guest {
    use super::files::{self, File, Fs};
    use super::*;
    use alloc::ffi::CString;
    use core::net::IpAddr;

    struct Fd(i32);

    impl Drop for Fd {
        fn drop(&mut self) {
            crate::close(self.0);
        }
    }

    impl File for Fd {
        fn pread(&mut self, buf: &mut [u8], off: i64) -> Result<usize, NetError> {
            usize::try_from(crate::pread(self.0, buf, off)).map_err(|_| NetError::Io)
        }

        fn pwrite(&mut self, buf: &[u8], off: i64) -> Result<usize, NetError> {
            usize::try_from(crate::pwrite(self.0, buf, off)).map_err(|_| NetError::Io)
        }
    }

    struct Net;
    impl Fs for Net {
        type Handle = Fd;
        fn open(&mut self, path: &str) -> Result<Fd, NetError> {
            let path = CString::new(path).map_err(|_| NetError::BadArgument)?;
            let fd = crate::open(&path, crate::ORDWR | crate::OCEXEC);
            if fd < 0 { Err(NetError::Io) } else { Ok(Fd(fd)) }
        }
    }

    /// Ask the DNS file server for an A record. Numeric IPv4 literals
    /// need no lookup. This function never talks UDP or sockets itself.
    pub fn resolve_ipv4(host: &str) -> Result<Ipv4Addr, NetError> {
        files::resolve(&mut Net, host)
    }

    /// An owned /net/tcp conversation; dropping it closes data then ctl.
    pub struct TcpConnection(files::Connection<Fd>);

    impl TcpConnection {
        /// Read the byte stream, returning zero on EOF.
        pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
            self.0.read(buf)
        }
        /// Write stream bytes, possibly partially. The caller loops on
        /// a short data write (unlike an indivisible ctl write).
        pub fn write(&mut self, buf: &[u8]) -> Result<usize, NetError> {
            self.0.write(buf)
        }
    }

    /// A connected /net/udp conversation for the DNS server and other
    /// datagram clients. It deliberately does not perform name resolution.
    pub struct UdpConnection(files::Connection<Fd>);

    impl UdpConnection {
        /// Receive one datagram (a read on the data file).
        pub fn recv(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
            self.0.read(buf)
        }

        /// Send exactly one datagram; a short write is an error.
        pub fn send(&mut self, bytes: &[u8]) -> Result<(), NetError> {
            self.0.send_datagram(bytes)
        }
    }

    pub fn dial_udp(ip: IpAddr, port: u16) -> Result<UdpConnection, NetError> {
        files::dial_udp(&mut Net, ip, port).map(UdpConnection)
    }

    /// Dial by numeric address or resolve through /net/dns first. The
    /// guest transport is /net/tcp/clone, ctl and data, exclusively.
    pub fn dial_tcp(host: &str, port: u16) -> Result<TcpConnection, NetError> {
        files::dial(&mut Net, host, port).map(TcpConnection)
    }
}

#[cfg(target_os = "none")]
pub use guest::{TcpConnection, UdpConnection, dial_tcp, dial_udp, resolve_ipv4};

#[cfg(test)]
mod tests {
    use super::files::{self, File, Fs};
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Debug, PartialEq)]
    enum Op {
        Open(&'static str),
        Read(&'static str, i64),
        Write(&'static str, i64, Vec<u8>),
        Close(&'static str),
    }

    #[derive(Default)]
    struct State {
        history: Vec<Op>,
        short_ctl: bool,
        fail_data: bool,
        short_datagram: bool,
    }

    #[derive(Default)]
    struct Fake(Rc<RefCell<State>>);

    struct Handle {
        path: &'static str,
        state: Rc<RefCell<State>>,
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            self.state.borrow_mut().history.push(Op::Close(self.path));
        }
    }

    impl File for Handle {
        fn pread(&mut self, buf: &mut [u8], off: i64) -> Result<usize, NetError> {
            self.state.borrow_mut().history.push(Op::Read(self.path, off));
            const FIRST: &[u8] = b"fixture.r9.test ip\t192.0.2.4";
            const SECOND: &[u8] = b"fixture.r9.test ip\t192.0.2.5";
            let response = match (self.path, off) {
                ("/net/dns", 0) => FIRST,
                ("/net/dns", n) if n == FIRST.len() as i64 => SECOND,
                ("/net/dns", n) if n == (FIRST.len() + SECOND.len()) as i64 => b"",
                ("/net/tcp/clone", 0) => b"17\n",
                ("/net/tcp/17/data", -1) => b"ok",
                ("/net/udp/clone", 0) => b"19",
                ("/net/udp/19/data", -1) => b"response",
                _ => return Err(NetError::Io),
            };
            buf[..response.len()].copy_from_slice(response);
            Ok(response.len())
        }

        fn pwrite(&mut self, buf: &[u8], off: i64) -> Result<usize, NetError> {
            let mut s = self.state.borrow_mut();
            s.history.push(Op::Write(self.path, off, buf.to_vec()));
            if (self.path == "/net/tcp/clone" && s.short_ctl)
                || (self.path == "/net/udp/19/data" && s.short_datagram)
            {
                Ok(buf.len() - 1)
            } else {
                Ok(buf.len())
            }
        }
    }

    impl Fs for Fake {
        type Handle = Handle;
        fn open(&mut self, path: &str) -> Result<Handle, NetError> {
            let path = match path {
                "/net/dns" => "/net/dns",
                "/net/tcp/clone" => "/net/tcp/clone",
                "/net/tcp/17/data" => "/net/tcp/17/data",
                "/net/udp/clone" => "/net/udp/clone",
                "/net/udp/19/data" => "/net/udp/19/data",
                _ => return Err(NetError::Io),
            };
            let mut s = self.0.borrow_mut();
            s.history.push(Op::Open(path));
            if s.fail_data && path.ends_with("/data") {
                return Err(NetError::Io);
            }
            Ok(Handle { path, state: self.0.clone() })
        }
    }

    #[test]
    fn request_names_and_record_boundary() {
        for bad in ["", ".", "a..b", "-a.example", "a-.", "a!b", "a\n ip", "a\0b", "é.test"] {
            assert!(!valid_dns_name(bad), "{bad:?}");
        }
        assert!(valid_dns_name("a-b.EXAMPLE."));
        let ip = Ipv4Addr::new(192, 0, 2, 4);
        assert_eq!(parse_dns_ipv4_record(b"host.test ip\t192.0.2.4"), Ok(ip));
        assert_eq!(parse_dns_ipv4_record(b"host.test ip 192.0.2.4\n"), Ok(ip));
        for bad in [
            b"host.test ip 999.1.2.3".as_slice(),
            b"host.test ipv6 ::1",
            b"host.test ip 1.2.3.4 1.2.3.5",
            b"host.test ip",
        ] {
            assert_eq!(parse_dns_ipv4_record(bad), Err(NetError::BadReply));
        }
    }

    #[test]
    fn named_dial_uses_dns_then_clone_and_data() {
        let mut fs = Fake::default();
        let mut c = files::dial(&mut fs, "fixture.r9.test", 80).unwrap();
        assert_eq!(c.write(b"GET"), Ok(3));
        let mut buf = [0; 8];
        assert_eq!(c.read(&mut buf), Ok(2));
        assert_eq!(&buf[..2], b"ok");
        drop(c);
        let first = b"fixture.r9.test ip\t192.0.2.4".len() as i64;
        assert_eq!(
            fs.0.borrow().history,
            [
                Op::Open("/net/dns"),
                Op::Write("/net/dns", 0, b"fixture.r9.test ip".to_vec()),
                Op::Read("/net/dns", 0),
                Op::Read("/net/dns", first),
                Op::Read("/net/dns", first * 2),
                Op::Close("/net/dns"),
                Op::Open("/net/tcp/clone"),
                Op::Read("/net/tcp/clone", 0),
                Op::Write("/net/tcp/clone", 0, b"connect 192.0.2.4!80".to_vec()),
                Op::Open("/net/tcp/17/data"),
                Op::Write("/net/tcp/17/data", -1, b"GET".to_vec()),
                Op::Read("/net/tcp/17/data", -1),
                Op::Close("/net/tcp/17/data"),
                Op::Close("/net/tcp/clone"),
            ]
        );
    }

    #[test]
    fn dns_upstream_uses_one_udp_datagram_and_no_resolver() {
        let mut fs = Fake::default();
        let mut udp = files::dial_udp(&mut fs, "192.0.2.53".parse().unwrap(), 53).unwrap();
        assert_eq!(udp.send_datagram(b"query"), Ok(()));
        let mut buf = [0; 32];
        assert_eq!(udp.read(&mut buf), Ok(8));
        assert_eq!(&buf[..8], b"response");
        fs.0.borrow_mut().short_datagram = true;
        assert_eq!(udp.send_datagram(b"second"), Err(NetError::ShortWrite));
        drop(udp);
        assert_eq!(
            fs.0.borrow().history,
            [
                Op::Open("/net/udp/clone"),
                Op::Read("/net/udp/clone", 0),
                Op::Write("/net/udp/clone", 0, b"connect 192.0.2.53!53".to_vec()),
                Op::Open("/net/udp/19/data"),
                Op::Write("/net/udp/19/data", -1, b"query".to_vec()),
                Op::Read("/net/udp/19/data", -1),
                Op::Write("/net/udp/19/data", -1, b"second".to_vec()),
                Op::Close("/net/udp/19/data"),
                Op::Close("/net/udp/clone"),
            ]
        );
    }

    #[test]
    fn numeric_and_failed_dials_release_fids() {
        let mut fs = Fake::default();
        fs.0.borrow_mut().short_ctl = true;
        assert_eq!(files::dial(&mut fs, "192.0.2.7", 80).err(), Some(NetError::ShortWrite));
        let history = &fs.0.borrow().history;
        assert_eq!(
            history,
            &[
                Op::Open("/net/tcp/clone"),
                Op::Read("/net/tcp/clone", 0),
                Op::Write("/net/tcp/clone", 0, b"connect 192.0.2.7!80".to_vec()),
                Op::Close("/net/tcp/clone"),
            ]
        );
        let mut fs = Fake::default();
        fs.0.borrow_mut().fail_data = true;
        assert_eq!(files::dial(&mut fs, "::1", 80).err(), Some(NetError::Io));
        assert_eq!(fs.0.borrow().history.last(), Some(&Op::Close("/net/tcp/clone")));
        let mut fs = Fake::default();
        assert_eq!(files::dial(&mut fs, "a.test", 0).err(), Some(NetError::BadArgument));
        assert_eq!(files::dial(&mut fs, "bad\nname", 80).err(), Some(NetError::BadArgument));
        assert!(fs.0.borrow().history.is_empty());
    }
}
