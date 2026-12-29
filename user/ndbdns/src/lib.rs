//! Native ndb/dns-style 9P service. The file interface follows Plan 9
//! sys/src/cmd/ndb/dns.c: write "name ip" at offset zero, read one
//! resource record (possibly a partial record) at a time on the same fid.
//! The resolver uses DNS packets over a connected numeric /net/udp
//! conversation. No kernel resolver or host-side service is involved.
//! This initial implementation supports IPv4 A and in-answer CNAMEs,
//! a configured recursive resolver, and single-label dnsdomain suffixes.
//! No EDNS, TCP fallback, cache, DNSSEC or IPv6 yet.
#![no_std]

extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::net::Ipv4Addr;
use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};

pub const MAXRPC: usize = 8192 + 24;
const IOHDRSZ: u32 = 24;
const MAX_REQUEST: usize = 1024;
const MAX_REPLY: usize = 8192;
const MAX_FIDS: usize = 64;
const DNS_MAX: usize = 512;

/// Optional numeric resolver port, defaulting to the standard DNS port.
/// Explicitly reject zero, signs, whitespace and overflow.
pub fn upstream_port(port: Option<&str>) -> Result<u16, &'static str> {
    let Some(port) = port else { return Ok(53) };
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err("bad resolver port");
    }
    port.parse::<u16>().ok().filter(|p| *p != 0).ok_or("bad resolver port")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pub upstream: Ipv4Addr,
    pub search: Option<String>,
}

impl Config {
    /// A narrow subset of the ndb attr=value format. Use the first dns=
    /// and dnsdomain= attributes, skipping comments. An invalid configured
    /// address is an error, not an implicit fallback to public DNS.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let mut upstream = None;
        let mut search = None;
        for token in text
            .lines()
            .flat_map(|line| line.split('#').next().unwrap_or("").split_ascii_whitespace())
        {
            if let Some(value) = token.strip_prefix("dns=") {
                if upstream.is_none() {
                    let ip: Ipv4Addr = value.parse().map_err(|_| "bad dns= address")?;
                    if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
                        return Err("bad dns= address");
                    }
                    upstream = Some(ip);
                }
            } else if let Some(value) = token.strip_prefix("dnsdomain=")
                && search.is_none()
            {
                if !libc::net::valid_dns_name(value) {
                    return Err("bad dnsdomain=");
                }
                search = Some(value.trim_end_matches('.').to_ascii_lowercase());
            }
        }
        Ok(Self { upstream: upstream.ok_or("no dns= in ndb")?, search })
    }

    fn qualify(&self, name: &str) -> Result<String, &'static str> {
        if !libc::net::valid_dns_name(name) {
            return Err("bad DNS name");
        }
        let result = match (&self.search, name.contains('.')) {
            (Some(domain), false) => format!("{name}.{domain}"),
            _ => name.trim_end_matches('.').to_string(),
        };
        if !libc::net::valid_dns_name(&result) {
            return Err("bad qualified DNS name");
        }
        Ok(result.to_ascii_lowercase())
    }
}

/// Guest transport sends one UDP message and returns one reply; host tests
/// use the same packet exchange with deterministic in-process peers.
pub trait Exchange {
    fn exchange(
        &mut self,
        upstream: Ipv4Addr,
        query: &[u8],
        response: &mut [u8],
    ) -> Result<usize, &'static str>;
}

fn put_query(name: &str, id: u16, out: &mut [u8; DNS_MAX]) -> usize {
    out.fill(0);
    out[..2].copy_from_slice(&id.to_be_bytes());
    out[2] = 1; // recursion desired
    out[5] = 1; // one question
    let mut pos = 12;
    for label in name.split('.') {
        out[pos] = label.len() as u8;
        pos += 1;
        out[pos..pos + label.len()].copy_from_slice(label.as_bytes());
        pos += label.len();
    }
    out[pos..pos + 5].copy_from_slice(&[0, 0, 1, 0, 1]); // root, A, IN
    pos + 5
}

fn read_u16(packet: &[u8], pos: usize) -> Result<u16, &'static str> {
    let b = packet.get(pos..pos + 2).ok_or("short DNS packet")?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

/// Parse a compressed DNS name, consuming only the original representation.
/// Compression pointers must point backwards; a hop bound also limits work.
/// All accepted owners are ASCII host names, not arbitrary DNS label bytes.
fn read_name(packet: &[u8], pos: &mut usize) -> Result<String, &'static str> {
    let mut cursor = *pos;
    let mut jumped = false;
    let mut hops = 0;
    let mut name = String::new();
    loop {
        let len = *packet.get(cursor).ok_or("short DNS name")?;
        if len & 0xc0 == 0xc0 {
            let low = *packet.get(cursor + 1).ok_or("short DNS pointer")?;
            let target = (usize::from(len & 0x3f) << 8) | usize::from(low);
            if target < 12 || target >= cursor || hops >= 32 {
                return Err("bad DNS pointer");
            }
            if !jumped {
                *pos = cursor + 2;
                jumped = true;
            }
            cursor = target;
            hops += 1;
        } else if len == 0 {
            if !jumped {
                *pos = cursor + 1;
            }
            return Ok(name);
        } else {
            if len > 63 {
                return Err("bad DNS label");
            }
            let end = cursor + 1 + usize::from(len);
            let label = packet.get(cursor + 1..end).ok_or("short DNS label")?;
            let label = core::str::from_utf8(label).map_err(|_| "bad DNS label")?;
            if label.contains('.') || !libc::net::valid_dns_name(label) {
                return Err("bad DNS label");
            }
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(label);
            if name.len() > 253 {
                return Err("DNS name too long");
            }
            cursor = end;
        }
    }
}

enum Answer {
    A(String, Ipv4Addr),
    Cname(String, String),
}

/// Validate transaction, response flags and question. Only A records for
/// the requested owner or a CNAME chain starting there can be returned;
/// unrelated answers, authority and additional-section glue are ignored.
fn reply_records(packet: &[u8], id: u16, name: &str) -> Result<Vec<String>, &'static str> {
    if packet.len() < 12 || packet.len() > DNS_MAX || read_u16(packet, 0)? != id {
        return Err("bad DNS reply");
    }
    let flags = read_u16(packet, 2)?;
    // QR must be set, opcode zero, and TC clear. AA (0x0400) is
    // independent: both recursive and authoritative peers are valid.
    if flags & 0x8000 == 0 || flags & 0x7800 != 0 || flags & 0x0200 != 0 {
        return Err("bad or truncated DNS reply");
    }
    match flags & 15 {
        0 => {}
        3 => return Err("DNS name does not exist"),
        _ => return Err("DNS upstream error"),
    }
    if read_u16(packet, 4)? != 1 {
        return Err("bad DNS question count");
    }
    let count = read_u16(packet, 6)?;
    let mut pos = 12;
    let question = read_name(packet, &mut pos)?;
    if !question.eq_ignore_ascii_case(name)
        || read_u16(packet, pos)? != 1
        || read_u16(packet, pos + 2)? != 1
    {
        return Err("DNS question mismatch");
    }
    pos += 4;
    let mut answers = Vec::new();
    for _ in 0..count {
        let owner = read_name(packet, &mut pos)?.to_ascii_lowercase();
        let kind = read_u16(packet, pos)?;
        let class = read_u16(packet, pos + 2)?;
        let size = usize::from(read_u16(packet, pos + 8)?);
        pos += 10;
        let end = pos + size;
        let rdata = packet.get(pos..end).ok_or("short DNS record")?;
        if class == 1 {
            match kind {
                1 if size == 4 => answers
                    .push(Answer::A(owner, Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]))),
                1 => return Err("bad A record length"),
                5 => {
                    let mut at = pos;
                    let alias = read_name(packet, &mut at)?.to_ascii_lowercase();
                    if at != end || alias.is_empty() {
                        return Err("bad CNAME record");
                    }
                    answers.push(Answer::Cname(owner, alias));
                }
                _ => {}
            }
        }
        pos = end;
    }
    let mut owner = name;
    for _ in 0..=answers.len() {
        let mut records = Vec::new();
        let mut bytes = 0;
        let mut cname = None;
        for answer in &answers {
            match answer {
                Answer::A(subject, ip) if subject == owner => {
                    let record = format!("{subject} ip\t{ip}");
                    if !records.contains(&record) {
                        bytes += record.len();
                        if bytes > MAX_REPLY {
                            return Err("DNS reply too large");
                        }
                        records.push(record);
                    }
                }
                Answer::Cname(subject, target) if subject == owner => {
                    if cname.is_some_and(|old| old != target) {
                        return Err("conflicting CNAMEs");
                    }
                    cname = Some(target);
                }
                _ => {}
            }
        }
        match (cname, records.is_empty()) {
            (None, false) => return Ok(records),
            (Some(target), true) => owner = target,
            (Some(_), false) => return Err("CNAME and A conflict"),
            (None, true) => return Err("no DNS A record"),
        }
    }
    Err("DNS CNAME loop")
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Node {
    Root,
    Dns,
}
impl Node {
    fn qid(self) -> p9::Qid {
        let (ty, path) = match self {
            Self::Root => (p9::P9_QTDIR, 0),
            Self::Dns => (p9::P9_QTFILE, 1),
        };
        p9::Qid { ty, version: 0, path }
    }
    fn stat(self) -> p9::Stat {
        p9::Stat {
            ty: 'd' as u16,
            dev: 0,
            qid: self.qid(),
            mode: if self == Self::Root { p9::P9_DMDIR | 0o555 } else { 0o666 },
            atime: 0,
            mtime: 0,
            length: 0,
            name: if self == Self::Root { "/" } else { "dns" }.into(),
            uid: "dns".into(),
            gid: "dns".into(),
            muid: "dns".into(),
        }
    }
}

struct Fid {
    id: u32,
    node: Node,
    access: Option<u8>,
    reply: Vec<String>,
}

impl Fid {
    fn new(id: u32, node: Node) -> Self {
        Self { id, node, access: None, reply: Vec::new() }
    }
}

pub struct Server<E> {
    config: Config,
    exchange: E,
    msize: u32,
    next_id: u16,
    fids: Vec<Fid>,
}

fn err(msg: &str) -> p9::Rmessage {
    p9::Rmessage::Error { ename: msg.into() }
}
fn data(bytes: &[u8]) -> p9::Rmessage {
    p9::Rmessage::Read { data: Data(bytes.to_vec()) }
}

impl<E: Exchange> Server<E> {
    pub fn new(config: Config, exchange: E) -> Self {
        Self { config, exchange, msize: MAXRPC as u32, next_id: 0, fids: Vec::new() }
    }
    fn find(&self, id: u32) -> Option<usize> {
        self.fids.iter().position(|f| f.id == id)
    }
    fn add(&mut self, id: u32, node: Node) -> Result<(), &'static str> {
        if self.find(id).is_some() {
            return Err("fid already in use");
        }
        if self.fids.len() == MAX_FIDS {
            return Err("too many fids");
        }
        self.fids.push(Fid::new(id, node));
        Ok(())
    }
    pub fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        match msg {
            p9::Tmessage::Version { msize, version } => {
                if version != p9::VERSION_9P2000 || msize < 256 {
                    return err("bad version or msize");
                }
                self.fids.clear();
                self.msize = msize.min(MAXRPC as u32);
                p9::Rmessage::Version { msize: self.msize, version }
            }
            p9::Tmessage::Attach { fid, aname, .. } => {
                if !aname.is_empty() {
                    return err("bad attach name");
                }
                match self.add(fid, Node::Root) {
                    Ok(()) => p9::Rmessage::Attach { qid: Node::Root.qid() },
                    Err(e) => err(e),
                }
            }
            p9::Tmessage::Walk { fid, newfid, wname } => self.walk(fid, newfid, &wname),
            p9::Tmessage::Open { fid, mode } => {
                let Some(i) = self.find(fid) else {
                    return err("bad fid");
                };
                let f = &mut self.fids[i];
                let access = mode & 3;
                if f.access.is_some() || access == 3 || (f.node == Node::Root && access != 0) {
                    return err("bad open mode");
                }
                f.access = Some(access);
                p9::Rmessage::Open { qid: f.node.qid(), iounit: self.msize - IOHDRSZ }
            }
            p9::Tmessage::Read { fid, offset, count } => self.read(fid, offset, count),
            p9::Tmessage::Write { fid, offset, data } => self.write(fid, offset, &data.0),
            p9::Tmessage::Clunk { fid } => {
                let Some(i) = self.find(fid) else {
                    return err("bad fid");
                };
                self.fids.swap_remove(i);
                p9::Rmessage::Clunk
            }
            p9::Tmessage::Stat { fid } => match self.find(fid) {
                Some(i) => p9::Rmessage::Stat { stat: self.fids[i].node.stat() },
                None => err("bad fid"),
            },
            p9::Tmessage::Flush { .. } => p9::Rmessage::Flush,
            _ => err("not supported"),
        }
    }

    fn walk(&mut self, fid: u32, newfid: u32, names: &[String]) -> p9::Rmessage {
        let Some(i) = self.find(fid) else {
            return err("bad fid");
        };
        if self.fids[i].access.is_some()
            || (newfid != fid && self.find(newfid).is_some())
            || names.len() > 16
        {
            return err("bad walk");
        }
        let mut node = self.fids[i].node;
        let mut qids = Vec::new();
        for name in names {
            node = match (node, name.as_str()) {
                (_, "..") => Node::Root,
                (Node::Root, "dns") => Node::Dns,
                _ if qids.is_empty() => return err("file does not exist"),
                _ => return p9::Rmessage::Walk { qid: qids },
            };
            qids.push(node.qid());
        }
        if newfid == fid {
            self.fids[i] = Fid::new(fid, node);
        } else if let Err(e) = self.add(newfid, node) {
            return err(e);
        }
        p9::Rmessage::Walk { qid: qids }
    }

    fn read(&self, fid: u32, offset: u64, count: u32) -> p9::Rmessage {
        let Some(i) = self.find(fid) else {
            return err("bad fid");
        };
        let f = &self.fids[i];
        if !matches!(f.access, Some(0 | 2)) {
            return err("fid not readable");
        }
        let count = count.min(self.msize - IOHDRSZ) as usize;
        if f.node == Node::Root {
            let stat = Node::Dns.stat();
            if offset == u64::from(stat.byte_size()) || count == 0 {
                return data(&[]);
            }
            if offset != 0 || count < stat.byte_size() as usize {
                return err("bad directory read");
            }
            let mut buf = alloc::vec![0; stat.byte_size() as usize];
            if stat.encode(&mut &mut buf[..]).is_err() {
                return err("stat encode");
            }
            return data(&buf);
        }
        let Ok(mut off) = usize::try_from(offset) else {
            return data(&[]);
        };
        for record in &f.reply {
            if off < record.len() {
                let end = (off + count).min(record.len());
                return data(&record.as_bytes()[off..end]);
            }
            off -= record.len();
        }
        data(&[])
    }

    fn write(&mut self, fid: u32, offset: u64, bytes: &[u8]) -> p9::Rmessage {
        let Some(i) = self.find(fid) else {
            return err("bad fid");
        };
        let f = &mut self.fids[i];
        if f.node != Node::Dns || !matches!(f.access, Some(1 | 2)) {
            return err("fid not writable");
        }
        f.reply.clear(); // even a failed new query must hide the old reply
        if offset != 0 || bytes.len() > MAX_REQUEST {
            return err("bad query size or offset");
        }
        let Ok(query) = core::str::from_utf8(bytes) else {
            return err("bad DNS query");
        };
        let mut words = query.split_ascii_whitespace();
        let (Some(name), Some("ip"), None) = (words.next(), words.next(), words.next()) else {
            return err("want name ip");
        };
        let name = match self.config.qualify(name) {
            Ok(n) => n,
            Err(e) => return err(e),
        };
        self.next_id = self.next_id.wrapping_add(1);
        let mut query = [0; DNS_MAX];
        let n = put_query(&name, self.next_id, &mut query);
        // One extra byte detects oversize packets from a datagram transport
        // that returns truncated data when the read buffer is too small.
        let mut reply = [0; DNS_MAX + 1];
        let n = match self.exchange.exchange(self.config.upstream, &query[..n], &mut reply) {
            Ok(n) if n <= DNS_MAX => n,
            Ok(_) => return err("DNS reply too large"),
            Err(e) => return err(e),
        };
        match reply_records(&reply[..n], self.next_id, &name) {
            Ok(records) => {
                self.fids[i].reply = records;
                p9::Rmessage::Write { count: bytes.len() as u32 }
            }
            Err(e) => err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolver_port_default_and_validation() {
        assert_eq!(upstream_port(None), Ok(53));
        assert_eq!(upstream_port(Some("15354")), Ok(15354));
        assert_eq!(upstream_port(Some("65535")), Ok(65535));
        for invalid in ["", "0", "65536", "+53", "-1", "53 ", "abc"] {
            assert_eq!(upstream_port(Some(invalid)), Err("bad resolver port"));
        }
    }

    fn query(name: &str, id: u16) -> Vec<u8> {
        let mut bytes = [0; DNS_MAX];
        let n = put_query(name, id, &mut bytes);
        bytes[..n].to_vec()
    }

    fn rr(out: &mut Vec<u8>, owner: &[u8], kind: u16, bytes: &[u8]) {
        out.extend_from_slice(owner);
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&[0, 1, 0, 0, 0, 30]);
        out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        out.extend_from_slice(bytes);
    }

    fn answer(query: &[u8], count: u16) -> Vec<u8> {
        let mut result = query.to_vec();
        result[2..4].copy_from_slice(&[0x81, 0x80]);
        result[6..8].copy_from_slice(&count.to_be_bytes());
        result
    }

    #[test]
    fn wire_query_and_records() {
        let q = query("fixture.r9.test", 0x1234);
        assert_eq!(&q, b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07fixture\x02r9\x04test\x00\x00\x01\x00\x01");
        let mut r = answer(&q, 3);
        rr(&mut r, b"\xc0\x0c", 1, &[192, 0, 2, 1]);
        rr(&mut r, b"\x05other\x00", 1, &[1, 2, 3, 4]);
        rr(&mut r, b"\xc0\x0c", 1, &[192, 0, 2, 2]);
        assert_eq!(
            reply_records(&r, 0x1234, "fixture.r9.test").unwrap(),
            ["fixture.r9.test ip\t192.0.2.1", "fixture.r9.test ip\t192.0.2.2"]
        );
        assert!(reply_records(&r, 1, "fixture.r9.test").is_err());
        assert!(reply_records(&r, 0x1234, "different.test").is_err());
        let last = r.pop().unwrap();
        assert!(reply_records(&r, 0x1234, "fixture.r9.test").is_err());
        r.push(last);
        r[2] |= 2;
        assert!(reply_records(&r, 0x1234, "fixture.r9.test").is_err());
    }

    #[test]
    fn authoritative_and_recursive_answers_are_valid() {
        let q = query("fixture.r9.test", 7);
        let mut r = answer(&q, 1);
        rr(&mut r, b"\xc0\x0c", 1, &[192, 0, 2, 1]);
        for flags in [0x8180u16, 0x8580, 0x8500] {
            r[2..4].copy_from_slice(&flags.to_be_bytes());
            assert_eq!(
                reply_records(&r, 7, "fixture.r9.test").unwrap(),
                ["fixture.r9.test ip\t192.0.2.1"]
            );
        }
        // QR=0, nonzero opcode, and TC=1 remain invalid even with AA set.
        for flags in [0x0580u16, 0x8d80, 0x8780] {
            r[2..4].copy_from_slice(&flags.to_be_bytes());
            assert!(reply_records(&r, 7, "fixture.r9.test").is_err());
        }
    }

    #[test]
    fn cname_only_trusts_reachable_answer() {
        let q = query("alias.test", 5);
        let mut r = answer(&q, 3);
        rr(&mut r, b"\xc0\x0c", 5, b"\x04real\x04test\x00");
        rr(&mut r, b"\x05other\x00", 1, &[1, 2, 3, 4]);
        rr(&mut r, b"\x04real\x04test\x00", 1, &[192, 0, 2, 8]);
        assert_eq!(reply_records(&r, 5, "alias.test").unwrap(), ["real.test ip\t192.0.2.8"]);
        let mut bad = answer(&q, 1);
        let loc = bad.len() as u8;
        rr(&mut bad, &[0xc0, loc], 1, &[192, 0, 2, 8]);
        assert!(reply_records(&bad, 5, "alias.test").is_err());
        let mut looped = answer(&q, 1);
        rr(&mut looped, b"\xc0\x0c", 5, b"\xc0\x0c");
        assert!(reply_records(&looped, 5, "alias.test").is_err());
        let mut unrelated = answer(&q, 1);
        rr(&mut unrelated, b"\x05other\x00", 1, &[1, 2, 3, 4]);
        assert!(reply_records(&unrelated, 5, "alias.test").is_err());
    }

    #[test]
    fn ndb_and_absolute_name() {
        let cfg = Config::parse("# dns=1.2.3.4\nip=10.0.2.15 dns=10.0.2.3\n dnsdomain=r9.test\n")
            .unwrap();
        assert_eq!(cfg.upstream, Ipv4Addr::new(10, 0, 2, 3));
        assert_eq!(cfg.qualify("FiXtUrE").unwrap(), "fixture.r9.test");
        assert_eq!(cfg.qualify("fixture.").unwrap(), "fixture");
        assert_eq!(cfg.qualify("example.test").unwrap(), "example.test");
        assert!(cfg.qualify("foo\nbar").is_err());
        assert!(Config::parse("dns=0.0.0.0").is_err());
        assert!(Config::parse("dns=10.0.2.3 dnsdomain=..").is_err());
    }

    struct Peer {
        calls: usize,
    }
    impl Exchange for Peer {
        fn exchange(
            &mut self,
            upstream: Ipv4Addr,
            q: &[u8],
            response: &mut [u8],
        ) -> Result<usize, &'static str> {
            assert_eq!(upstream, Ipv4Addr::new(10, 0, 2, 3));
            self.calls += 1;
            let mut pos = 12;
            let name = read_name(q, &mut pos)?;
            assert_eq!(&q[pos..], &[0, 1, 0, 1]);
            let mut r = answer(q, 2);
            let ip = match name.as_str() {
                "fixture.r9.test" => 1,
                "second.r9.test" => 2,
                _ => return Err("upstream failure"),
            };
            rr(&mut r, b"\xc0\x0c", 1, &[192, 0, 2, ip]);
            rr(&mut r, b"\xc0\x0c", 1, &[192, 0, 2, ip + 10]);
            response[..r.len()].copy_from_slice(&r);
            Ok(r.len())
        }
    }

    fn server() -> Server<Peer> {
        let mut s = Server::new(
            Config::parse("dns=10.0.2.3 dnsdomain=r9.test").unwrap(),
            Peer { calls: 0 },
        );
        assert!(matches!(
            s.dispatch(p9::Tmessage::Version { msize: 8192, version: p9::VERSION_9P2000.into() }),
            p9::Rmessage::Version { .. }
        ));
        assert!(matches!(
            s.dispatch(p9::Tmessage::Attach {
                fid: 0,
                afid: u32::MAX,
                uname: "test".into(),
                aname: "".into()
            }),
            p9::Rmessage::Attach { .. }
        ));
        s
    }
    fn open(s: &mut Server<Peer>, id: u32, mode: u8) {
        assert!(matches!(
            s.dispatch(p9::Tmessage::Walk { fid: 0, newfid: id, wname: alloc::vec!["dns".into()] }),
            p9::Rmessage::Walk { .. }
        ));
        assert!(matches!(
            s.dispatch(p9::Tmessage::Open { fid: id, mode }),
            p9::Rmessage::Open { .. }
        ));
    }
    fn write(s: &mut Server<Peer>, id: u32, off: u64, text: &str) -> p9::Rmessage {
        s.dispatch(p9::Tmessage::Write {
            fid: id,
            offset: off,
            data: Data(text.as_bytes().to_vec()),
        })
    }
    fn read(s: &mut Server<Peer>, id: u32, off: u64, count: u32) -> Vec<u8> {
        match s.dispatch(p9::Tmessage::Read { fid: id, offset: off, count }) {
            p9::Rmessage::Read { data } => data.0,
            _ => panic!("expected read"),
        }
    }
    #[test]
    fn independent_fids_record_offsets_and_errors() {
        let mut s = server();
        open(&mut s, 1, 2);
        open(&mut s, 2, 2);
        assert!(matches!(write(&mut s, 1, 0, "fixture ip\n"), p9::Rmessage::Write { count: 11 }));
        assert!(matches!(write(&mut s, 2, 0, "second ip"), p9::Rmessage::Write { count: 9 }));
        let first = b"fixture.r9.test ip\t192.0.2.1";
        let second = b"fixture.r9.test ip\t192.0.2.11";
        assert_eq!(read(&mut s, 1, 0, 3), &first[..3]);
        assert_eq!(read(&mut s, 1, 3, 1024), &first[3..]);
        assert_eq!(read(&mut s, 1, first.len() as u64, 1024), second);
        assert!(read(&mut s, 1, (first.len() + second.len()) as u64, 1024).is_empty());
        assert_eq!(read(&mut s, 2, 0, 1024), b"second.r9.test ip\t192.0.2.2");
        assert!(matches!(write(&mut s, 1, 0, "missing ip"), p9::Rmessage::Error { .. }));
        assert!(read(&mut s, 1, 0, 1024).is_empty());
        assert!(matches!(write(&mut s, 2, 1, "fixture ip"), p9::Rmessage::Error { .. }));
        assert!(read(&mut s, 2, 0, 1024).is_empty());
        assert_eq!(s.exchange.calls, 3);
        assert!(matches!(s.dispatch(p9::Tmessage::Clunk { fid: 1 }), p9::Rmessage::Clunk));
        assert!(matches!(
            s.dispatch(p9::Tmessage::Read { fid: 1, offset: 0, count: 1024 }),
            p9::Rmessage::Error { .. }
        ));
        open(&mut s, 3, 0);
        assert!(matches!(write(&mut s, 3, 0, "fixture ip"), p9::Rmessage::Error { .. }));
    }

    #[test]
    fn jetstream_frame_dispatch() {
        let mut s = server();
        open(&mut s, 1, 2);
        let frame = p9::Tframe {
            tag: 42,
            msg: p9::Tmessage::Write { fid: 1, offset: 0, data: Data(b"fixture ip".to_vec()) },
        };
        let mut buf = [0; MAXRPC];
        let n = p9::encode_tframe(&frame, &mut buf).unwrap();
        let (decoded, _) = p9::decode_tframe(&buf[..n]).unwrap();
        let reply = p9::Rframe { tag: decoded.tag, msg: s.dispatch(decoded.msg) };
        let n = p9::encode_rframe(&reply, &mut buf).unwrap();
        let (decoded, _) = p9::decode_rframe(&buf[..n]).unwrap();
        assert_eq!(decoded.tag, 42);
        assert!(matches!(decoded.msg, p9::Rmessage::Write { count: 10 }));
        assert_eq!(read(&mut s, 1, 0, 1024), b"fixture.r9.test ip\t192.0.2.1");
    }
}
