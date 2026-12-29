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

/// Plan 9's Udpheader, 52 bytes: raddr, laddr and ifcaddr as
/// 16-byte addresses (IPv4 in the last four, ::ffff: mapped), then
/// rport and lport big-endian.  A UDP conversation with `headers`
/// written to its ctl carries one on every datagram, so a server
/// learns each sender and can reply to it.
pub const UDP_HEADER: usize = 52;

pub fn udp_header(remote: Ipv4Addr, port: u16) -> [u8; UDP_HEADER] {
    let mut header = [0u8; UDP_HEADER];
    header[10] = 0xff;
    header[11] = 0xff;
    header[12..16].copy_from_slice(&remote.octets());
    header[48..50].copy_from_slice(&port.to_be_bytes());
    header
}

/// The sender a received datagram's Udpheader names.
pub fn parse_udp_header(header: &[u8]) -> Option<(Ipv4Addr, u16)> {
    if header.len() < UDP_HEADER {
        return None;
    }
    let ip = Ipv4Addr::new(header[12], header[13], header[14], header[15]);
    let port = u16::from_be_bytes([header[48], header[49]]);
    (port != 0).then_some((ip, port))
}

#[cfg(any(test, target_os = "none", target_os = "r9"))]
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

    /// Open clone and read the new conversation's id from it, as
    /// every conversation starts.  The clone fd is the ctl file.
    fn clone<F: Fs>(fs: &mut F, protocol: &str) -> Result<(F::Handle, u32), NetError> {
        let mut ctl = fs.open(&format!("/net/{protocol}/clone"))?;
        let mut buf = [0; 32];
        let n = ctl.pread(&mut buf, 0)?;
        Ok((ctl, parse_id(&buf[..n])?))
    }

    fn parse_id(bytes: &[u8]) -> Result<u32, NetError> {
        if bytes.is_empty() || bytes.len() > 32 {
            return Err(NetError::BadReply);
        }
        let id = core::str::from_utf8(bytes).map_err(|_| NetError::BadReply)?.trim();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(NetError::BadReply);
        }
        id.parse::<u32>().map_err(|_| NetError::BadReply)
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
        let (mut ctl, id) = clone(fs, protocol)?;
        complete_write(&mut ctl, format!("connect {ip}!{port}").as_bytes())?;
        let data = fs.open(&format!("/net/{protocol}/{id}/data"))?;
        Ok(Connection { data, _ctl: ctl })
    }

    /// An announced conversation: its ctl, held open so the
    /// announcement stands, and for tcp its listen file.
    pub(super) struct Listener<F> {
        // Field order is drop order: listen closes before ctl, so
        // the announcement stands until the listener is gone.
        pub(super) listen: Option<F>,
        pub(super) _ctl: F,
        pub(super) id: u32,
    }

    pub(super) fn announce<F: Fs>(
        fs: &mut F,
        protocol: &'static str,
        ip: IpAddr,
        port: u16,
    ) -> Result<Listener<F::Handle>, NetError> {
        let (mut ctl, id) = clone(fs, protocol)?;
        complete_write(&mut ctl, format!("announce {ip}!{port}").as_bytes())?;
        let listen =
            if protocol == "tcp" { Some(fs.open(&format!("/net/tcp/{id}/listen"))?) } else { None };
        Ok(Listener { _ctl: ctl, listen, id })
    }

    /// Wait for a call on an announced tcp conversation: reading
    /// its listen file blocks and gives the new conversation's id,
    /// whose ctl and data are then opened, as Plan 9's listen does.
    pub(super) fn accept<F: Fs>(
        fs: &mut F,
        listener: &mut Listener<F::Handle>,
    ) -> Result<Connection<F::Handle>, NetError> {
        let listen = listener.listen.as_mut().ok_or(NetError::BadArgument)?;
        let mut buf = [0; 32];
        let n = listen.pread(&mut buf, 0)?;
        let id = parse_id(&buf[..n])?;
        let ctl = fs.open(&format!("/net/tcp/{id}/ctl"))?;
        let data = fs.open(&format!("/net/tcp/{id}/data"))?;
        Ok(Connection { data, _ctl: ctl })
    }

    /// An announced udp conversation in headers mode: datagrams
    /// arrive with their sender, and replies name their destination.
    pub(super) struct UdpServer<F> {
        pub(super) data: F,
        pub(super) _ctl: F,
        pub(super) scratch: alloc::vec::Vec<u8>,
    }

    pub(super) fn announce_udp<F: Fs>(
        fs: &mut F,
        ip: IpAddr,
        port: u16,
    ) -> Result<UdpServer<F::Handle>, NetError> {
        let (mut ctl, id) = clone(fs, "udp")?;
        complete_write(&mut ctl, format!("announce {ip}!{port}").as_bytes())?;
        complete_write(&mut ctl, b"headers")?;
        let data = fs.open(&format!("/net/udp/{id}/data"))?;
        Ok(UdpServer { data, _ctl: ctl, scratch: alloc::vec![0; UDP_HEADER + 65535] })
    }

    impl<F: File> UdpServer<F> {
        pub(super) fn recv_from(
            &mut self,
            buf: &mut [u8],
        ) -> Result<(usize, Ipv4Addr, u16), NetError> {
            let n = self.data.pread(&mut self.scratch, -1)?;
            let (ip, port) =
                parse_udp_header(&self.scratch[..n.min(UDP_HEADER)]).ok_or(NetError::BadReply)?;
            let payload = &self.scratch[UDP_HEADER..n];
            let m = buf.len().min(payload.len());
            buf[..m].copy_from_slice(&payload[..m]);
            Ok((m, ip, port))
        }

        pub(super) fn send_to(
            &mut self,
            ip: Ipv4Addr,
            port: u16,
            bytes: &[u8],
        ) -> Result<(), NetError> {
            let mut datagram = alloc::vec::Vec::with_capacity(UDP_HEADER + bytes.len());
            datagram.extend_from_slice(&udp_header(ip, port));
            datagram.extend_from_slice(bytes);
            if self.data.pwrite(&datagram, -1)? == datagram.len() {
                Ok(())
            } else {
                Err(NetError::ShortWrite)
            }
        }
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

#[cfg(any(target_os = "none", target_os = "r9"))]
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
        /// Borrow the owned data fd for native WAITREAD. It is valid only
        /// while this connection lives; do not close or retain it afterwards.
        pub fn data_fd(&self) -> i32 {
            self.0.data.0
        }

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
        /// Borrow the owned data fd for native WAITREAD. It is valid only
        /// while this connection lives; do not close or retain it afterwards.
        pub fn data_fd(&self) -> i32 {
            self.0.data.0
        }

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

    /// An announced /net/tcp conversation, waiting for calls.
    pub struct TcpListener(files::Listener<Fd>);

    impl TcpListener {
        /// The listening conversation's id, /net/tcp/<id>.
        pub fn id(&self) -> u32 {
            self.0.id
        }
        /// Block until a call arrives, then give its connection.
        pub fn accept(&mut self) -> Result<TcpConnection, NetError> {
            files::accept(&mut Net, &mut self.0).map(TcpConnection)
        }
    }

    pub fn announce_tcp(ip: IpAddr, port: u16) -> Result<TcpListener, NetError> {
        files::announce(&mut Net, "tcp", ip, port).map(TcpListener)
    }

    /// An announced /net/udp conversation in headers mode, for a
    /// datagram server that replies to each sender.
    pub struct UdpServer(files::UdpServer<Fd>);

    impl UdpServer {
        /// Borrow the owned data fd for native WAITREAD. It is valid only
        /// while this connection lives; do not close or retain it afterwards.
        pub fn data_fd(&self) -> i32 {
            self.0.data.0
        }

        pub fn recv_from(&mut self, buf: &mut [u8]) -> Result<(usize, Ipv4Addr, u16), NetError> {
            self.0.recv_from(buf)
        }
        pub fn send_to(&mut self, ip: Ipv4Addr, port: u16, bytes: &[u8]) -> Result<(), NetError> {
            self.0.send_to(ip, port, bytes)
        }
    }

    pub fn announce_udp(ip: IpAddr, port: u16) -> Result<UdpServer, NetError> {
        files::announce_udp(&mut Net, ip, port).map(UdpServer)
    }

    /// Dial by numeric address or resolve through /net/dns first. The
    /// guest transport is /net/tcp/clone, ctl and data, exclusively.
    pub fn dial_tcp(host: &str, port: u16) -> Result<TcpConnection, NetError> {
        files::dial(&mut Net, host, port).map(TcpConnection)
    }
}

#[cfg(any(target_os = "none", target_os = "r9"))]
pub use guest::{
    TcpConnection, TcpListener, UdpConnection, UdpServer, announce_tcp, announce_udp, dial_tcp,
    dial_udp, resolve_ipv4,
};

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
        udp_headers: bool,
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
            if self.path == "/net/udp/19/data" && off == -1 && self.state.borrow().udp_headers {
                let header = udp_header(Ipv4Addr::new(127, 0, 0, 2), 49152);
                buf[..UDP_HEADER].copy_from_slice(&header);
                buf[UDP_HEADER..UDP_HEADER + 8].copy_from_slice(b"response");
                return Ok(UDP_HEADER + 8);
            }
            const FIRST: &[u8] = b"a.test ip\t192.0.2.4";
            const SECOND: &[u8] = b"a.test ip\t192.0.2.5";
            let response = match (self.path, off) {
                ("/net/dns", 0) => FIRST,
                ("/net/dns", n) if n == FIRST.len() as i64 => SECOND,
                ("/net/dns", n) if n == (FIRST.len() + SECOND.len()) as i64 => b"",
                ("/net/tcp/clone", 0) => b"17\n",
                ("/net/tcp/17/listen", 0) => b"23\n",
                ("/net/tcp/23/data", -1) => b"ok",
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
                "/net/tcp/17/listen" => "/net/tcp/17/listen",
                "/net/tcp/23/ctl" => "/net/tcp/23/ctl",
                "/net/tcp/23/data" => "/net/tcp/23/data",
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
            b"host.test ip 01.2.3.4",
            b"host.test ip 1..2.3.4",
            b"host.test ip 1.2.3.4.",
            b"host..test ip 1.2.3.4",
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
        let first = b"a.test ip\t192.0.2.4".len() as i64;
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

    #[test]
    fn announce_accept_and_udp_headers() {
        let mut fs = Fake::default();
        let mut listener = files::announce(&mut fs, "tcp", "0.0.0.0".parse().unwrap(), 80).unwrap();
        assert_eq!(listener.id, 17);
        let mut conn = files::accept(&mut fs, &mut listener).unwrap();
        let mut buf = [0; 8];
        assert_eq!(conn.read(&mut buf), Ok(2));
        assert_eq!(&buf[..2], b"ok");
        drop(conn);
        drop(listener);
        let history = &fs.0.borrow().history;
        assert_eq!(
            history,
            &[
                Op::Open("/net/tcp/clone"),
                Op::Read("/net/tcp/clone", 0),
                Op::Write("/net/tcp/clone", 0, b"announce 0.0.0.0!80".to_vec()),
                Op::Open("/net/tcp/17/listen"),
                Op::Read("/net/tcp/17/listen", 0),
                Op::Open("/net/tcp/23/ctl"),
                Op::Open("/net/tcp/23/data"),
                Op::Read("/net/tcp/23/data", -1),
                Op::Close("/net/tcp/23/data"),
                Op::Close("/net/tcp/23/ctl"),
                Op::Close("/net/tcp/17/listen"),
                Op::Close("/net/tcp/clone"),
            ]
        );
        let header = udp_header(Ipv4Addr::new(127, 0, 0, 1), 49152);
        assert_eq!(parse_udp_header(&header), Some((Ipv4Addr::new(127, 0, 0, 1), 49152)));
        assert_eq!(parse_udp_header(&header[..20]), None);
    }

    #[test]
    fn headers_server_replies_with_one_datagram() {
        let mut fs = Fake::default();
        fs.0.borrow_mut().udp_headers = true;
        let mut server = files::announce_udp(&mut fs, "0.0.0.0".parse().unwrap(), 53).unwrap();
        let mut buf = [0; 8];
        let (n, ip, port) = server.recv_from(&mut buf).unwrap();
        assert_eq!((n, ip, port), (8, Ipv4Addr::new(127, 0, 0, 2), 49152));
        assert_eq!(&buf, b"response");
        server.send_to(ip, port, b"answer").unwrap();
        let mut expected = udp_header(ip, port).to_vec();
        expected.extend_from_slice(b"answer");
        assert_eq!(
            fs.0.borrow().history.last(),
            Some(&Op::Write("/net/udp/19/data", -1, expected))
        );
        fs.0.borrow_mut().short_datagram = true;
        assert_eq!(server.send_to(ip, port, b"answer"), Err(NetError::ShortWrite));
    }
}
