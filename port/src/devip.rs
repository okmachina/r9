//! The IP device, #I, as Plan 9's ip/devip.c and ip(3): a /net tree
//! of protocol directories (tcp, udp, ipifc), each conversation a
//! directory holding ctl, data, status, local and remote files (tcp
//! also listen).  Opening clone allocates a conversation and the
//! clone fd is its ctl file: reading it at offset zero gives the
//! decimal conversation id, and writing a complete control message
//! (`connect ip!port`, `announce ip!port`, `hangup`, and for udp
//! `headers`) drives it, as Dot's #94 contract and netctl specify.
//! After announce, reading the conversation's listen file blocks
//! until a call arrives and gives the new conversation's id, as
//! Plan 9's listen does.  UDP data preserves datagram boundaries;
//! with `headers` written to ctl, each datagram carries Plan 9's
//! 52-byte Udpheader (raddr, laddr, ifcaddr as 16-byte addresses,
//! then rport and lport big-endian) so a server can reply to the
//! sender.  TCP data is a byte stream, EOF on orderly peer close.
//!
//! Underneath is a minimal IPv4 stack: real IP datagrams with
//! correct checksums, UDP, and a TCP state machine (SYN/SYN-ACK/ACK,
//! sequenced data with ACKs, FIN both ways, RST on refused/hangup).
//! Packets leave through a Medium; loopback (127.0.0.0/8,
//! interface ipifc/0 at 127.0.0.1) is the default, which
//! delivers synchronously to ip_input.  Dot's GENET driver (#94)
//! plugs in as another medium without changing /net: it transmits
//! the same datagrams (with ethernet framing of its own) and feeds
//! received ones to ip_input.  The opt-in external medium (Dot's
//! GENET, #122/#126) supports connected IPv4 UDP and TCP clients
//! to a statically configured peer through the same datagram
//! layer; headers-mode UDP is loopback only, and its header
//! source must be the conversation's own bound endpoint. Native
//! WAITREAD integration (#167) is new r9 glue on the existing port,
//! not a translation of a Plan 9 readiness syscall. It publishes
//! queued data and terminal state without consuming either.
//!
//! Provenance (AGENTS.md/C2RUST.md): the Plan 9 originals are
//! sys/src/9/ip/{devip,ip,udp,tcp,loopbackmedium,ptclbsum}.c with
//! ip.h (plan9foundation/plan9 ed1a9c2; devip 1457 lines, tcp
//! 3440, udp 620, ip 707, ipifc 1669, iproute 892).  They were
//! fetched with the real header chain (amd64/include/u.h, pc
//! dat.h/mem.h/fns.h, port lib.h/portdat.h/portfns.h/error.h,
//! sys/include/fcall.h) and put through c2rust 0.22.1 in scratch.
//! ptclbsum.c translated cleanly; the checksum below is that
//! translation cleaned up (see ptclbsum).  devip/udp/tcp/
//! loopbackmedium also emitted Rust (3795/2259/5894/1185 lines),
//! but not usable Rust: Plan 9's anonymous members (Conv's and
//! Proto's `QLock;`, Ipifc's and Fs's `RWlock;`, Route's
//! `RouteTree;` in ip.h, and more in portdat.h) are dropped from
//! the translated structs, so e.g. devip's qlock(conv) becomes a
//! cast to a QLock that is not in Conv's layout at all, and ip.c
//! and iproute.c do not parse (r->ifc/r->type have no such member
//! once RouteTree is dropped).  The documented remedy,
//! tools/libclang-fix, cannot run in this VM: its Python bindings
//! need ctypes and the installed python3.12-minimal has none.
//! Even layout-fixed, the translation is written against kernel
//! services r9 does not have: Fs/Proto/Conv with Block queues
//! (allocb/freeb/qread/qwrite), qlock/sleep/wakeup on those
//! structs, error/waserror longjmp, kproc timer and ack processes
//! (tcp.c's tcptimer/tcpackproc), the routing table (iproute.c),
//! ipifc/medium binding (ipifc.c, ethermedium.c), and ip.c's
//! fragmentation, ICMP and IPv6 paths.  So the supported subset's
//! semantics were taken from the originals -- the qid/file layout
//! and clone/ctl/listen/hangup behaviour from devip.c, the
//! Udpheader layout and headers mode from udp.c/ip.h, the TCP
//! state names and transitions from tcp.c, synchronous loopback
//! delivery from loopbackmedium.c -- and reimplemented against
//! r9's Chan/Rendez/Lock, with the one self-contained piece,
//! ptclbsum, carried over from its translation.  Growing this
//! towards ip.c (routing, ICMP, IPv6, fragmentation, timers for
//! a lossy medium) changes no /net client.  Limits: no
//! retransmission timer (loopback delivery is synchronous and
//! reliable; a lossy medium needs one), no out-of-order
//! reassembly, no ICMP, one blocked reader per conversation (a
//! Rendez holds one sleeper).

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::net::{IpAddr, Ipv4Addr};

use sys::DMDIR;

use crate::chan::{Chan, OREAD, QTDIR, QTFILE, Qid, openmode};
use crate::dat::Rendez;
use crate::dev::{self, Dev, perm_ok};
use crate::error::{
    EBADCTL, EBADSHARP, ECONNREFUSED, ECONNRESET, EHUNGUP, EINUSE, ENONEXIST, ENOROUTE, ENOTDIR,
    ENOTSUP, EPERM, ETOOBIG,
};
use crate::fcall::Stat;
use crate::mcslock::{Lock, LockNode};
use crate::netctl::{Control, parse_control};
use crate::tcpflow::{self, Reassembly};

/// The IP device, reached as #I and bound at /net by devroot.
pub struct IpDev;

pub static IP: IpDev = IpDev;

/// The loopback interface's address, as Plan 9's ipifc loopback.
const LOOPBACK: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 1);

/// IP protocol numbers.
const PROTO_TCP: u8 = 6;
const PROTO_UDP: u8 = 17;

/// TCP flags.
const FIN: u8 = 0x01;
const SYN: u8 = 0x02;
const RST: u8 = 0x04;
const PSH: u8 = 0x08;
const ACK: u8 = 0x10;

/// The largest TCP segment a write sends at once, and the receive
/// queue past which a writer blocks: loopback's window, in effect.
const SEGMENT: usize = 8192;
const RCV_CAP: usize = 256 * 1024;
/// Datagrams queued for a UDP conversation before drops.
const UDP_QUEUE: usize = 64;
/// Plan 9's Udpheader size: three 16-byte addresses and two ports.
pub const UDP_HEADER: usize = 52;

// Qid layout: file in the low 5 bits, protocol above it, the
// conversation id above that, as Plan 9's NETQID packs them.
const QDIR: u64 = 0;
const QCLONE: u64 = 1;
const QCTL: u64 = 2;
const QDATA: u64 = 3;
const QSTATUS: u64 = 4;
const QLOCAL: u64 = 5;
const QREMOTE: u64 = 6;
const QLISTEN: u64 = 7;

const P_ROOT: u64 = 0;
const P_TCP: u64 = 1;
const P_UDP: u64 = 2;
const P_IPIFC: u64 = 3;

fn qid_path(proto: u64, id: u32, file: u64) -> u64 {
    ((id as u64) << 8) | (proto << 5) | file
}

fn proto_of(path: u64) -> u64 {
    (path >> 5) & 0x7
}

fn id_of(path: u64) -> u32 {
    (path >> 8) as u32
}

fn file_of(path: u64) -> u64 {
    path & 0x1f
}

fn proto_name(proto: u64) -> &'static str {
    match proto {
        P_TCP => "tcp",
        P_UDP => "udp",
        _ => "ipifc",
    }
}

const DIR_MODE: u32 = DMDIR | 0o555;
const FILE_MODE: u32 = 0o660;
const READ_MODE: u32 = 0o440;

/// A numeric IPv4 endpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Ep {
    ip: Ipv4Addr,
    port: u16,
}

impl Ep {
    fn text(self) -> String {
        format!("{}!{}", self.ip, self.port)
    }
}

/// A conversation's state, named as Plan 9's tcp status names them,
/// with Idle/Announced/Connected for udp and unconnected tcp.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Idle,
    Announced,
    Listen,
    SynSent,
    SynReceived,
    Established,
    CloseWait,
    FinWait,
    LastAck,
    Closed,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Idle => "Idle",
            State::Announced => "Announced",
            State::Listen => "Listen",
            State::SynSent => "SynSent",
            State::SynReceived => "SynReceived",
            State::Established => "Established",
            State::CloseWait => "CloseWait",
            State::FinWait => "FinWait",
            State::LastAck => "LastAck",
            State::Closed => "Closed",
        }
    }
}

struct Inner {
    state: State,
    local: Option<Ep>,
    remote: Option<Ep>,
    /// The listening conversation that spawned this one, if any.
    listener: Option<u32>,
    /// Accepted conversation ids waiting for a listen read.
    pending: VecDeque<u32>,
    /// TCP receive stream.
    rcv: VecDeque<u8>,
    /// UDP datagrams: sender, the address they were sent to
    /// (a 127/8 alias is preserved for headers and replies), and
    /// payload, boundaries kept.
    dgrams: VecDeque<(Ep, Ep, Vec<u8>)>,
    /// Orderly peer close seen: reads EOF once rcv drains.
    eof: bool,
    /// A reset or refusal to report to a reader or connector.
    err: Option<&'static str>,
    snd_una: u32,
    snd_nxt: u32,
    rcv_nxt: u32,
    fin_sent: bool,
    /// External TCP: peer's unscaled advertised window and bounded reassembly.
    peer_window: usize,
    reassembly: Reassembly,
    /// UDP headers mode, from a `headers` ctl write.
    headers: bool,
    /// Channels referring to this conversation.
    refs: usize,
    ctl_open: usize,
    data_open: usize,
}

struct Conv {
    id: u32,
    proto: u64,
    inner: Lock<Inner>,
    /// Woken when data, EOF, an accept or a state change lands.
    rendez: Rendez,
}

impl Conv {
    /// Publish conversation changes to both ordinary blocking readers
    /// and native readiness waiters. Call after dropping the state lock.
    fn wake_readers(&self) {
        self.rendez.wakeup();
        crate::readiness::notify();
    }

    fn new(id: u32, proto: u64) -> Arc<Conv> {
        Arc::new(Conv {
            id,
            proto,
            inner: Lock::new(
                "conv",
                Inner {
                    state: State::Idle,
                    local: None,
                    remote: None,
                    listener: None,
                    pending: VecDeque::new(),
                    rcv: VecDeque::new(),
                    dgrams: VecDeque::new(),
                    eof: false,
                    err: None,
                    snd_una: 0,
                    snd_nxt: 0,
                    rcv_nxt: 0,
                    fin_sent: false,
                    peer_window: 0,
                    reassembly: Reassembly::default(),
                    headers: false,
                    refs: 0,
                    ctl_open: 0,
                    data_open: 0,
                },
            ),
            rendez: Rendez::new(),
        })
    }
}

struct Stack {
    convs: Vec<Arc<Conv>>,
    next_id: u32,
    next_ephemeral: u16,
    next_isn: u32,
}

/// The stack: every conversation, by id.  Locks are never held
/// across a transmit or a wakeup, as delivery recurses into
/// ip_input and a woken reader takes the conversation lock.
static STACK: Lock<Stack> =
    Lock::new("ip", Stack { convs: Vec::new(), next_id: 1, next_ephemeral: 49152, next_isn: 1 });

fn conv_by_id(proto: u64, id: u32) -> Option<Arc<Conv>> {
    let node = LockNode::new();
    STACK.ilock(&node).convs.iter().find(|c| c.proto == proto && c.id == id).cloned()
}

fn alloc_conv(proto: u64) -> Arc<Conv> {
    let node = LockNode::new();
    let mut stack = STACK.ilock(&node);
    let id = stack.next_id;
    stack.next_id += 1;
    let conv = Conv::new(id, proto);
    stack.convs.push(conv.clone());
    conv
}

/// An unused ephemeral port for `proto`, as Plan 9 picks from its
/// reserved range.
fn ephemeral(proto: u64) -> u16 {
    let node = LockNode::new();
    let mut stack = STACK.ilock(&node);
    loop {
        let port = stack.next_ephemeral;
        stack.next_ephemeral = if port == u16::MAX { 49152 } else { port + 1 };
        let used = stack.convs.iter().any(|c| {
            c.proto == proto && {
                let node = LockNode::new();
                let inner = c.inner.ilock(&node);
                inner.state != State::Closed && inner.local.is_some_and(|l| l.port == port)
            }
        });
        if !used {
            return port;
        }
    }
}

fn next_isn() -> u32 {
    let node = LockNode::new();
    let mut stack = STACK.ilock(&node);
    let isn = stack.next_isn.wrapping_mul(0x0101_0101);
    stack.next_isn = stack.next_isn.wrapping_add(1);
    isn
}

/// Loopback remains the synchronous packet transport. The optional
/// external medium below uses the same IPv4 datagram layer.
trait Medium {
    fn transmit(&self, packet: &[u8]);
}

struct Loopback;

impl Medium for Loopback {
    fn transmit(&self, packet: &[u8]) {
        ip_input(packet);
    }
}

static MEDIUM: Loopback = Loopback;

/// Optional polled, point-to-point external IPv4 medium installed by an
/// architecture after link setup. For now only connected UDP to the resolved
/// peer is enabled; retain loopback for all normal guest services.
/// Callbacks never run with the stack or conversation locks held.
#[derive(Clone, Copy)]
pub struct ExternalMedium {
    pub local: Ipv4Addr,
    pub peer: Ipv4Addr,
    pub transmit: fn(&[u8]) -> crate::Result<()>,
    pub receive: fn(&mut [u8]) -> Option<usize>,
    /// Yield/sleep while waiting for polling rather than spinning in a syscall.
    pub pause: fn(),
}

#[cfg(not(test))]
static EXTERNAL: Lock<Option<ExternalMedium>> = Lock::new("external ip", None);

// Host tests run in parallel; a fixture medium must not change the routing
// behavior of unrelated loopback tests.
#[cfg(test)]
std::thread_local! {
    static EXTERNAL: core::cell::Cell<Option<ExternalMedium>> = const { core::cell::Cell::new(None) };
}

pub fn install_external(medium: ExternalMedium) {
    assert!(!medium.local.is_loopback() && !medium.peer.is_loopback());
    #[cfg(not(test))]
    {
        let node = LockNode::new();
        let mut slot = EXTERNAL.ilock(&node);
        assert!(slot.is_none(), "external medium already installed");
        *slot = Some(medium);
    }
    #[cfg(test)]
    EXTERNAL.with(|slot| {
        assert!(slot.replace(Some(medium)).is_none());
    });
}

fn external() -> Option<ExternalMedium> {
    #[cfg(not(test))]
    {
        *EXTERNAL.ilock(&LockNode::new())
    }
    #[cfg(test)]
    {
        EXTERNAL.with(|slot| slot.get())
    }
}

fn route_source(remote: Ipv4Addr) -> crate::Result<Ipv4Addr> {
    if remote.is_loopback() {
        Ok(LOOPBACK)
    } else {
        external().filter(|m| remote == m.peer).map(|m| m.local).ok_or(ENOROUTE)
    }
}

/// Only an explicitly connected conversation on this interface can receive
/// external TCP/UDP. The loopback listeners are not exposed on the NIC.
fn external_target(proto: u64, dst: Ep, src: Ep) -> Option<Arc<Conv>> {
    let node = LockNode::new();
    let stack = STACK.ilock(&node);
    stack
        .convs
        .iter()
        .find(|c| {
            if c.proto != proto {
                return false;
            }
            let node = LockNode::new();
            let inner = c.inner.ilock(&node);
            let active = if proto == P_UDP {
                inner.state == State::Announced
            } else {
                matches!(
                    inner.state,
                    State::SynSent
                        | State::Established
                        | State::CloseWait
                        | State::FinWait
                        | State::LastAck
                )
            };
            active && inner.local == Some(dst) && inner.remote == Some(src)
        })
        .cloned()
}

/// The folded ones-complement sum of `bytes` as big-endian
/// 16-bit words, an odd trailing byte counting as the high byte:
/// Plan 9's ptclbsum (sys/src/9/ip/ptclbsum.c), from its c2rust
/// translation cleaned up -- the original's native-endian word
/// loads and losum/hisum split are the same sum with the byte
/// order folded in, and ipaux.c's ptclcsum complements it, as
/// checksum does here.
fn ptclbsum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let (chunks, remainder) = bytes.as_chunks::<2>();
    for c in chunks {
        sum += u32::from(u16::from_be_bytes(*c));
    }
    if let [last] = remainder {
        sum += u32::from(*last) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

/// The Internet checksum, as RFC 1071: the complement of ptclbsum.
fn checksum(bytes: &[u8]) -> u16 {
    !ptclbsum(bytes)
}

/// Checksum over the pseudo-header and a transport segment.
fn segment_checksum(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, segment: &[u8]) -> u16 {
    let mut buf = Vec::with_capacity(12 + segment.len());
    buf.extend_from_slice(&src.octets());
    buf.extend_from_slice(&dst.octets());
    buf.extend_from_slice(&[0, proto]);
    buf.extend_from_slice(&(segment.len() as u16).to_be_bytes());
    buf.extend_from_slice(segment);
    checksum(&buf)
}

/// An IPv4 datagram carrying `segment`, header checksum filled in.
fn ip_packet(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, segment: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(20 + segment.len());
    pkt.push(0x45); // version 4, 20-byte header
    pkt.push(0); // tos
    pkt.extend_from_slice(&((20 + segment.len()) as u16).to_be_bytes());
    pkt.extend_from_slice(&[0, 0]); // id
    pkt.extend_from_slice(&[0x40, 0]); // don't fragment
    pkt.push(64); // ttl
    pkt.push(proto);
    pkt.extend_from_slice(&[0, 0]); // header checksum, below
    pkt.extend_from_slice(&src.octets());
    pkt.extend_from_slice(&dst.octets());
    let sum = checksum(&pkt);
    pkt[10..12].copy_from_slice(&sum.to_be_bytes());
    pkt.extend_from_slice(segment);
    pkt
}

fn udp_packet(src: Ep, dst: Ep, payload: &[u8]) -> Vec<u8> {
    let mut seg = Vec::with_capacity(8 + payload.len());
    seg.extend_from_slice(&src.port.to_be_bytes());
    seg.extend_from_slice(&dst.port.to_be_bytes());
    seg.extend_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
    seg.extend_from_slice(&[0, 0]);
    seg.extend_from_slice(payload);
    let sum = segment_checksum(src.ip, dst.ip, PROTO_UDP, &seg);
    // A computed zero is sent as all ones, as RFC 768 requires.
    seg[6..8].copy_from_slice(&(if sum == 0 { 0xffff } else { sum }).to_be_bytes());
    ip_packet(src.ip, dst.ip, PROTO_UDP, &seg)
}

#[allow(clippy::too_many_arguments)]
fn tcp_packet(src: Ep, dst: Ep, seq: u32, ack: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
    tcp_packet_window(src, dst, seq, ack, flags, u16::MAX, payload)
}

#[allow(clippy::too_many_arguments)]
fn tcp_packet_window(
    src: Ep,
    dst: Ep,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    payload: &[u8],
) -> Vec<u8> {
    let mut seg = Vec::with_capacity(20 + payload.len());
    seg.extend_from_slice(&src.port.to_be_bytes());
    seg.extend_from_slice(&dst.port.to_be_bytes());
    seg.extend_from_slice(&seq.to_be_bytes());
    seg.extend_from_slice(&ack.to_be_bytes());
    seg.push(0x50); // 20-byte header
    seg.push(flags);
    seg.extend_from_slice(&window.to_be_bytes());
    seg.extend_from_slice(&[0, 0]); // checksum, below
    seg.extend_from_slice(&[0, 0]); // urgent pointer
    seg.extend_from_slice(payload);
    let sum = segment_checksum(src.ip, dst.ip, PROTO_TCP, &seg);
    seg[16..18].copy_from_slice(&sum.to_be_bytes());
    ip_packet(src.ip, dst.ip, PROTO_TCP, &seg)
}

/// A parsed IPv4 datagram.
struct Packet<'a> {
    src: Ipv4Addr,
    dst: Ipv4Addr,
    proto: u8,
    segment: &'a [u8],
}

fn parse_ip(pkt: &[u8]) -> Option<Packet<'_>> {
    if pkt.len() < 20 || pkt[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(pkt[0] & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([pkt[2], pkt[3]]));
    if ihl < 20 || total < ihl || total > pkt.len() {
        return None;
    }
    if checksum(&pkt[..ihl]) != 0 {
        return None;
    }
    Some(Packet {
        src: Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]),
        dst: Ipv4Addr::new(pkt[16], pkt[17], pkt[18], pkt[19]),
        proto: pkt[9],
        segment: &pkt[ihl..total],
    })
}

/// The conversation a packet is for: an exact local/remote match
/// first (accepted calls share their listener's port), then an
/// announced/listening one.  The local address must match the
/// packet's destination, so a conversation announced on a 127/8
/// alias only takes that alias's packets; an unspecified local
/// address (announce 0.0.0.0) takes any.  A Closed conversation
/// never matches: hangup ends delivery even while its channels
/// remain open.
fn demux(proto: u64, dst: Ep, src: Ep) -> Option<Arc<Conv>> {
    let node = LockNode::new();
    let stack = STACK.ilock(&node);
    let mut fallback = None;
    for c in stack.convs.iter().filter(|c| c.proto == proto) {
        let node = LockNode::new();
        let inner = c.inner.ilock(&node);
        let local_matches = inner
            .local
            .is_some_and(|l| l.port == dst.port && (l.ip.is_unspecified() || l.ip == dst.ip));
        if local_matches {
            if inner.remote == Some(src) && inner.state != State::Closed {
                return Some(c.clone());
            }
            if inner.remote.is_none()
                && matches!(inner.state, State::Listen | State::Announced)
                && fallback.is_none()
            {
                fallback = Some(c.clone());
            }
        }
    }
    fallback
}

/// A packet arrived from the medium: verify and deliver it.
fn ip_input(pkt: &[u8]) {
    let Some(p) = parse_ip(pkt) else { return };
    if !p.dst.is_loopback()
        && !external().is_some_and(|m| {
            p.dst == m.local && p.src == m.peer && matches!(p.proto, PROTO_UDP | PROTO_TCP)
        })
    {
        return;
    }
    match p.proto {
        PROTO_UDP => udp_input(&p),
        PROTO_TCP => tcp_input(&p),
        _ => {}
    }
}

fn udp_input(p: &Packet) {
    let seg = p.segment;
    if seg.len() < 8 {
        return;
    }
    let src = Ep { ip: p.src, port: u16::from_be_bytes([seg[0], seg[1]]) };
    let dst_port = u16::from_be_bytes([seg[2], seg[3]]);
    let len = usize::from(u16::from_be_bytes([seg[4], seg[5]]));
    if len < 8 || len > seg.len() {
        return;
    }
    if seg[6..8] != [0, 0] && segment_checksum(p.src, p.dst, PROTO_UDP, &seg[..len]) != 0 {
        return;
    }
    let dst = Ep { ip: p.dst, port: dst_port };
    let target =
        if p.dst.is_loopback() { demux(P_UDP, dst, src) } else { external_target(P_UDP, dst, src) };
    let Some(conv) = target else { return };
    {
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        if inner.state != State::Closed && inner.dgrams.len() < UDP_QUEUE {
            inner.dgrams.push_back((src, dst, seg[8..len].to_vec()));
        }
    }
    conv.wake_readers();
}

fn tcp_input(p: &Packet) {
    let seg = p.segment;
    if seg.len() < 20 {
        return;
    }
    let src = Ep { ip: p.src, port: u16::from_be_bytes([seg[0], seg[1]]) };
    let dst_port = u16::from_be_bytes([seg[2], seg[3]]);
    let seq = u32::from_be_bytes([seg[4], seg[5], seg[6], seg[7]]);
    let ack = u32::from_be_bytes([seg[8], seg[9], seg[10], seg[11]]);
    let hlen = usize::from(seg[12] >> 4) * 4;
    let flags = seg[13];
    if hlen < 20 || hlen > seg.len() {
        return;
    }
    if segment_checksum(p.src, p.dst, PROTO_TCP, seg) != 0 {
        return;
    }
    let payload = &seg[hlen..];
    let dst = Ep { ip: p.dst, port: dst_port };
    if !p.dst.is_loopback() {
        if let Some(conv) = external_target(P_TCP, dst, src) {
            external_tcp_input(
                &conv,
                seq,
                ack,
                flags,
                u16::from_be_bytes([seg[14], seg[15]]) as usize,
                payload,
            );
        }
        return;
    }
    let Some(conv) = demux(P_TCP, dst, src) else {
        // Nothing listening: refuse, as a RST, unless it was one.
        if flags & RST == 0 {
            let rst = tcp_packet(dst, src, 0, seq.wrapping_add(1), RST | ACK, &[]);
            MEDIUM.transmit(&rst);
        }
        return;
    };
    // A SYN to a listener spawns the accepted conversation and
    // answers SYN-ACK; the call completes when its ACK lands.
    let is_listener = {
        let node = LockNode::new();
        let inner = conv.inner.ilock(&node);
        inner.state == State::Listen && inner.remote.is_none()
    };
    if is_listener {
        if flags & SYN == 0 {
            return;
        }
        let accepted = alloc_conv(P_TCP);
        let isn = next_isn();
        {
            let node = LockNode::new();
            let mut inner = accepted.inner.ilock(&node);
            inner.state = State::SynReceived;
            // The accepted call's local address is the address the
            // SYN was sent to, so a 127/8 alias answers as itself.
            inner.local = Some(dst);
            inner.remote = Some(src);
            inner.listener = Some(conv.id);
            inner.snd_una = isn;
            inner.snd_nxt = isn.wrapping_add(1);
            inner.rcv_nxt = seq.wrapping_add(1);
        }
        let synack = tcp_packet(dst, src, isn, seq.wrapping_add(1), SYN | ACK, &[]);
        MEDIUM.transmit(&synack);
        return;
    }
    let mut reply: Option<Vec<u8>> = None;
    let mut established_listener: Option<u32> = None;
    {
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        let (Some(local), Some(remote)) = (inner.local, inner.remote) else { return };
        if flags & RST != 0 {
            inner.err = Some(if inner.state == State::SynSent { ECONNREFUSED } else { ECONNRESET });
            inner.state = State::Closed;
            inner.eof = true;
        } else {
            match inner.state {
                State::SynSent if flags & (SYN | ACK) == SYN | ACK && ack == inner.snd_nxt => {
                    inner.snd_una = ack;
                    inner.rcv_nxt = seq.wrapping_add(1);
                    inner.state = State::Established;
                    reply = Some(tcp_packet(local, remote, inner.snd_nxt, inner.rcv_nxt, ACK, &[]));
                }
                State::SynReceived if flags & ACK != 0 && ack == inner.snd_nxt => {
                    inner.snd_una = ack;
                    inner.state = State::Established;
                    // Queue on the listener after this lock drops:
                    // lock order is stack, then conversation.
                    established_listener = inner.listener;
                }
                State::SynReceived if flags & SYN != 0 => {
                    // A retransmitted SYN: answer SYN-ACK again.
                    reply = Some(tcp_packet(
                        local,
                        remote,
                        inner.snd_nxt.wrapping_sub(1),
                        inner.rcv_nxt,
                        SYN | ACK,
                        &[],
                    ));
                }
                State::Established | State::CloseWait | State::FinWait | State::LastAck => {
                    if flags & ACK != 0 {
                        inner.snd_una = ack;
                    }
                    let mut consumed = false;
                    if !payload.is_empty() && seq == inner.rcv_nxt {
                        inner.rcv.extend(payload.iter().copied());
                        inner.rcv_nxt = inner.rcv_nxt.wrapping_add(payload.len() as u32);
                        consumed = true;
                    }
                    let fin_seq = seq.wrapping_add(payload.len() as u32);
                    if flags & FIN != 0 && fin_seq == inner.rcv_nxt {
                        inner.rcv_nxt = inner.rcv_nxt.wrapping_add(1);
                        inner.eof = true;
                        inner.state = match inner.state {
                            State::Established => State::CloseWait,
                            State::FinWait => State::Closed,
                            other => other,
                        };
                        consumed = true;
                    }
                    if consumed {
                        reply =
                            Some(tcp_packet(local, remote, inner.snd_nxt, inner.rcv_nxt, ACK, &[]));
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(listener_id) = established_listener {
        // The listener may be gone entirely, not just hung up: its
        // final channel closing reaps it while the call completes.
        // A missing listener queues nothing, exactly as a closed
        // one does.
        let listener = conv_by_id(P_TCP, listener_id);
        let queued = listener.as_ref().is_some_and(|listener| {
            let node = LockNode::new();
            let mut inner = listener.inner.ilock(&node);
            if inner.state == State::Listen {
                inner.pending.push_back(conv.id);
                true
            } else {
                false
            }
        });
        if queued {
            listener.expect("queued on a listener").wake_readers();
        } else {
            // The listener hung up or closed while the call was
            // completing: refuse the accepted call rather than
            // queue it nowhere, and reap it: it was never handed
            // out (refs == 0) and is in no pending queue, so
            // nothing else ever would.
            send_close(&conv, true);
            if conv.inner.ilock(&LockNode::new()).refs == 0 {
                remove(&conv);
            }
        }
    }
    if let Some(pkt) = reply {
        MEDIUM.transmit(&pkt);
    }
    conv.wake_readers();
}

// External client TCP is a deliberately bounded stop-and-wait stack. It
// uses the translated Plan 9 seq and reassembly logic without changing
// the synchronous loopback implementation while #118 hardens it.
const EXTERNAL_MSS: usize = 536; // conservative default without MSS option negotiation
const EXTERNAL_TIMEOUT: core::time::Duration = core::time::Duration::from_secs(4);

fn external_window(inner: &Inner) -> u16 {
    inner.reassembly.available(inner.rcv.len(), RCV_CAP).min(u16::MAX as usize) as u16
}

fn send_ip(packet: &[u8]) -> crate::Result<()> {
    let p = parse_ip(packet).ok_or(EBADCTL)?;
    if p.dst.is_loopback() {
        MEDIUM.transmit(packet);
        Ok(())
    } else {
        let m = external().filter(|m| p.src == m.local && p.dst == m.peer).ok_or(ENOROUTE)?;
        (m.transmit)(packet)
    }
}

/// Handle at most one NIC packet without sleeping, including protocol
/// processing and ACKs. Application data stays in the conversation queue.
fn poll_external_once(m: ExternalMedium) -> bool {
    let mut packet = [0u8; crate::netwire::MTU];
    if let Some(n) = (m.receive)(&mut packet) {
        if let Some(packet) = packet.get(..n)
            && parse_ip(packet).is_some_and(|p| {
                p.src == m.peer && p.dst == m.local && matches!(p.proto, PROTO_UDP | PROTO_TCP)
            })
        {
            ip_input(packet);
        }
        true
    } else {
        false
    }
}

fn poll_external(m: ExternalMedium) {
    if !poll_external_once(m) {
        (m.pause)();
    }
}

/// A WAITREAD scan pumps a bounded batch from the genuinely polled
/// medium (no pause or application read); the syscall waits again on
/// the original deadline or its next poll tick. Other devices never
/// need this hook, and no permanent helper keeps the guest alive.
pub(crate) fn progress_readiness() {
    if let Some(m) = external() {
        for _ in 0..8 {
            if !poll_external_once(m) {
                break;
            }
        }
    }
}

/// Wait for a state/ACK while polling. Retransmit at snd.una (tcprxmit)
/// with bounded backoff (tcptimeout); callers reset or fail on expiry.
fn external_wait(
    medium: ExternalMedium,
    mut done: impl FnMut() -> bool,
    mut retry: impl FnMut() -> crate::Result<()>,
) -> crate::Result<()> {
    let hz = crate::clock::frequency().ok_or(ENOTSUP)?;
    let start = crate::clock::now().ok_or(ENOTSUP)?;
    let deadline = start.saturating_add(crate::clock::to_counts(EXTERNAL_TIMEOUT, hz));
    let mut delay = crate::clock::to_counts(core::time::Duration::from_millis(250), hz);
    let mut retry_at = start.saturating_add(delay);
    while !done() {
        let now = crate::clock::now().ok_or(ENOTSUP)?;
        if now >= deadline {
            return Err("TCP acknowledgement timed out");
        }
        if now >= retry_at {
            retry()?;
            delay = delay.saturating_mul(2);
            retry_at = now.saturating_add(delay);
        }
        poll_external(medium);
    }
    Ok(())
}

fn external_tcp_input(
    conv: &Arc<Conv>,
    seq: u32,
    ack: u32,
    flags: u8,
    window: usize,
    payload: &[u8],
) {
    let reply = {
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        let (Some(local), Some(remote)) = (inner.local, inner.remote) else { return };
        if inner.state == State::SynSent {
            if flags & ACK == 0 || ack != inner.snd_nxt {
                return;
            }
            if flags & RST != 0 {
                inner.err = Some(ECONNREFUSED);
                inner.state = State::Closed;
                None
            } else if flags & SYN != 0 {
                inner.snd_una = ack;
                inner.rcv_nxt = seq.wrapping_add(1);
                inner.peer_window = window;
                inner.state = State::Established;
                Some(tcp_packet_window(
                    local,
                    remote,
                    inner.snd_nxt,
                    inner.rcv_nxt,
                    ACK,
                    external_window(&inner),
                    &[],
                ))
            } else {
                None
            }
        } else if flags & RST != 0 {
            // Ignore a reset outside our current receive sequence.
            if seq == inner.rcv_nxt {
                inner.err = Some(ECONNRESET);
                inner.state = State::Closed;
            }
            None
        } else {
            if flags & ACK != 0 && tcpflow::acknowledged(inner.snd_una, inner.snd_nxt, ack) {
                inner.snd_una = ack;
                inner.peer_window = window;
                if inner.state == State::LastAck && ack == inner.snd_nxt {
                    inner.state = State::Closed;
                }
            }
            if flags & SYN != 0 || !payload.is_empty() || flags & FIN != 0 {
                // Re-ACK retransmitted SYN-ACK and duplicates, but only
                // deliver actual in-window stream bytes in sequence.
                if flags & SYN == 0 && !inner.eof {
                    let Inner { reassembly, rcv_nxt, rcv, .. } = &mut *inner;
                    if reassembly.receive(rcv_nxt, rcv, RCV_CAP, seq, payload, flags & FIN != 0) {
                        inner.eof = true;
                        inner.state = match inner.state {
                            State::Established => State::CloseWait,
                            State::FinWait => State::Closed,
                            other => other,
                        };
                    }
                }
                Some(tcp_packet_window(
                    local,
                    remote,
                    inner.snd_nxt,
                    inner.rcv_nxt,
                    ACK,
                    external_window(&inner),
                    &[],
                ))
            } else {
                None
            }
        }
    };
    if let Some(pkt) = reply {
        let _ = send_ip(&pkt);
    }
    conv.wake_readers();
}

fn external_tcp_write(conv: &Arc<Conv>, data: &[u8], medium: ExternalMedium) -> crate::Result<u64> {
    let mut written = 0usize;
    let result = (|| -> crate::Result<()> {
        while written < data.len() {
            // Respect the advertised receive window; never have more than
            // one conservative MSS outstanding. No persist probe yet.
            external_wait(
                medium,
                || {
                    let node = LockNode::new();
                    let inner = conv.inner.ilock(&node);
                    !matches!(inner.state, State::Established | State::CloseWait)
                        || inner.peer_window != 0
                },
                || Ok(()),
            )?;
            let (local, remote, start, n) = {
                let node = LockNode::new();
                let mut inner = conv.inner.ilock(&node);
                if !matches!(inner.state, State::Established | State::CloseWait) {
                    return Err(inner.err.unwrap_or(ECONNRESET));
                }
                let n = (data.len() - written).min(EXTERNAL_MSS).min(inner.peer_window);
                let start = inner.snd_nxt;
                inner.snd_nxt = start.wrapping_add(n as u32);
                (inner.local.ok_or(EBADCTL)?, inner.remote.ok_or(EBADCTL)?, start, n)
            };
            let end = start.wrapping_add(n as u32);
            let payload = &data[written..written + n];
            let transmit_remaining = || -> crate::Result<()> {
                let packet = {
                    let node = LockNode::new();
                    let inner = conv.inner.ilock(&node);
                    tcpflow::remaining(start, inner.snd_una, payload).map(|(seq, bytes)| {
                        tcp_packet_window(
                            local,
                            remote,
                            seq,
                            inner.rcv_nxt,
                            ACK | PSH,
                            external_window(&inner),
                            bytes,
                        )
                    })
                };
                if let Some(packet) = packet {
                    send_ip(&packet)?;
                }
                Ok(())
            };
            transmit_remaining()?;
            external_wait(
                medium,
                || {
                    let node = LockNode::new();
                    let inner = conv.inner.ilock(&node);
                    inner.state == State::Closed || inner.snd_una == end
                },
                transmit_remaining,
            )?;
            {
                let node = LockNode::new();
                let inner = conv.inner.ilock(&node);
                if inner.snd_una != end {
                    return Err(inner.err.unwrap_or(ECONNRESET));
                }
            }
            written += n;
        }
        Ok(())
    })();
    if let Err(err) = result {
        // A timed-out write must not leave a later writer reusing sequence
        // state whose in-flight bytes may or may not have reached the peer.
        send_close(conv, true);
        if written == 0 {
            return Err(err);
        }
    }
    Ok(written as u64)
}

/// Send a FIN (data closed) or RST (hangup) for a conversation,
/// updating its state.  The packet is built under the lock and
/// transmitted after it drops.
fn send_close(conv: &Arc<Conv>, reset: bool) {
    let mut pending: Vec<u32> = Vec::new();
    let pkt = {
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        if reset {
            // Hangup closes the conversation whether or not it has
            // a remote endpoint: a listener stops listening, wakes
            // a blocked listen read, and drops queued calls.  Only
            // the RST itself needs a remote endpoint.
            inner.state = State::Closed;
            inner.eof = true;
            pending = inner.pending.drain(..).collect();
            match (inner.local, inner.remote) {
                (Some(local), Some(remote)) => {
                    Some(tcp_packet(local, remote, inner.snd_nxt, inner.rcv_nxt, RST | ACK, &[]))
                }
                _ => None,
            }
        } else if !inner.fin_sent && matches!(inner.state, State::Established | State::CloseWait) {
            let (Some(local), Some(remote)) = (inner.local, inner.remote) else {
                return;
            };
            inner.fin_sent = true;
            let seq = inner.snd_nxt;
            inner.snd_nxt = inner.snd_nxt.wrapping_add(1);
            inner.state =
                if inner.state == State::CloseWait { State::LastAck } else { State::FinWait };
            Some(tcp_packet(local, remote, seq, inner.rcv_nxt, FIN | ACK, &[]))
        } else {
            None
        }
    };
    if let Some(pkt) = pkt {
        let _ = send_ip(&pkt);
    }
    conv.wake_readers();
    for id in pending {
        if let Some(accepted) = conv_by_id(conv.proto, id)
            && accepted.inner.ilock(&LockNode::new()).refs == 0
        {
            send_close(&accepted, true);
            remove(&accepted);
        }
    }
}

/// Remove a conversation whose last channel closed, hanging up any
/// calls it was still listening for.
fn reap(conv: &Arc<Conv>) {
    let pending: Vec<u32> = {
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        // End the conversation under the same lock that drains
        // pending: a late ACK holding a stale Arc must see Closed
        // and refuse its child, never queue into a listener that
        // is being removed.  (Final close need not hang up first:
        // ctl can close while data stays open, and the last data
        // or directory close triggers no hangup.)
        inner.state = State::Closed;
        inner.eof = true;
        inner.pending.drain(..).collect()
    };
    for id in pending {
        if let Some(accepted) = conv_by_id(conv.proto, id) {
            let refs = accepted.inner.ilock(&LockNode::new()).refs;
            if refs == 0 {
                send_close(&accepted, true);
                remove(&accepted);
            }
        }
    }
    remove(conv);
}

fn remove(conv: &Arc<Conv>) {
    let node = LockNode::new();
    let mut stack = STACK.ilock(&node);
    if let Some(pos) = stack.convs.iter().position(|c| c.proto == conv.proto && c.id == conv.id) {
        stack.convs.remove(pos);
    }
}

/// The endpoint a ctl endpoint names, if this stack can reach it:
/// IPv4 loopback, or unspecified for announce.
fn endpoint(ep: &crate::netctl::Endpoint, announce: bool) -> crate::Result<Ep> {
    match ep.ip {
        IpAddr::V4(ip) if ip.is_loopback() || (announce && ip.is_unspecified()) => {
            Ok(Ep { ip, port: ep.port })
        }
        IpAddr::V4(_) => Err(ENOROUTE),
        IpAddr::V6(_) => Err(ENOTSUP),
    }
}

/// Apply a ctl write to a conversation.
fn ctl_write(conv: &Arc<Conv>, buf: &[u8]) -> crate::Result<u64> {
    let text = core::str::from_utf8(buf).map_err(|_| EBADCTL)?;
    if text.trim() == "headers" {
        if conv.proto != P_UDP {
            return Err(EBADCTL);
        }
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        // This first external slice is a connected UDP client, not an
        // externally announced or headers-mode server.
        if inner.local.is_some_and(|l| !l.ip.is_loopback() && !l.ip.is_unspecified()) {
            return Err(ENOTSUP);
        }
        inner.headers = true;
        return Ok(buf.len() as u64);
    }
    match parse_control(text).map_err(|_| EBADCTL)? {
        Control::Hangup => {
            if conv.proto == P_TCP {
                send_close(conv, true);
            } else {
                let node = LockNode::new();
                let mut inner = conv.inner.ilock(&node);
                inner.state = State::Closed;
                inner.eof = true;
                drop(inner);
                conv.wake_readers();
            }
        }
        Control::Announce(ep) => announce(conv, endpoint(&ep, true)?)?,
        Control::Connect(ep) => {
            let remote = match ep.ip {
                IpAddr::V4(ip) if matches!(conv.proto, P_UDP | P_TCP) && !ip.is_loopback() => {
                    route_source(ip)?;
                    Ep { ip, port: ep.port }
                }
                _ => endpoint(&ep, false)?,
            };
            connect(conv, remote)?;
        }
    }
    Ok(buf.len() as u64)
}

fn announce(conv: &Arc<Conv>, ep: Ep) -> crate::Result<()> {
    {
        let node = LockNode::new();
        let inner = conv.inner.ilock(&node);
        if inner.state != State::Idle {
            return Err(EINUSE);
        }
    }
    let port = if ep.port == 0 { ephemeral(conv.proto) } else { ep.port };
    // One listener (tcp) or bound conversation (udp) per port.
    {
        let node = LockNode::new();
        let stack = STACK.ilock(&node);
        for c in stack.convs.iter().filter(|c| c.proto == conv.proto && c.id != conv.id) {
            let node = LockNode::new();
            let inner = c.inner.ilock(&node);
            let bound = inner.state != State::Closed
                && inner.local.is_some_and(|l| {
                    l.port == port
                        && (l.ip.is_unspecified() || ep.ip.is_unspecified() || l.ip == ep.ip)
                })
                && (inner.remote.is_none()
                    || matches!(inner.state, State::Listen | State::Announced));
            if bound {
                return Err(EINUSE);
            }
        }
    }
    let node = LockNode::new();
    let mut inner = conv.inner.ilock(&node);
    // Revalidate under the lock that binds: a hangup or connect
    // racing the scan above must not be overwritten back to
    // Listen/Announced with this endpoint.
    if inner.state != State::Idle {
        return Err(EINUSE);
    }
    // Keep the announced address: unspecified takes every local
    // address, a 127/8 alias takes only its own packets.
    inner.local = Some(Ep { ip: ep.ip, port });
    inner.state = if conv.proto == P_TCP { State::Listen } else { State::Announced };
    drop(inner);
    conv.wake_readers();
    Ok(())
}

fn connect(conv: &Arc<Conv>, remote: Ep) -> crate::Result<()> {
    if conv.proto == P_UDP {
        let source = route_source(remote.ip)?;
        let needs_port = conv.inner.ilock(&LockNode::new()).local.is_none();
        let port = if needs_port { Some(ephemeral(P_UDP)) } else { None };
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        // Hangup is terminal for a conversation: a fresh clone
        // is required, as in Plan 9.  Announce and ephemeral
        // allocation ignore Closed bindings, so the port may
        // already belong to another conversation; reactivating
        // this one with its retained endpoint would make two
        // owners of the port, and demux's exact-remote match
        // would steal the new owner's datagrams.
        if inner.state == State::Closed {
            return Err(EHUNGUP);
        }
        if !source.is_loopback()
            && (inner.headers || !matches!(inner.state, State::Idle | State::Announced))
        {
            return Err(ENOTSUP);
        }
        if let Some(port) = port {
            inner.local = Some(Ep { ip: source, port });
        } else if let Some(local) = inner.local {
            if local.ip.is_unspecified() {
                // Announced on every address; connecting picks one.
                inner.local = Some(Ep { ip: source, port: local.port });
            } else if local.ip != source && !(local.ip.is_loopback() && source.is_loopback()) {
                return Err(ENOROUTE);
            }
        }
        inner.remote = Some(remote);
        if inner.state == State::Idle {
            inner.state = State::Announced;
        }
        inner.eof = false;
        inner.err = None;
        // A previously idle watched fd may now need polled NIC progress.
        drop(inner);
        conv.wake_readers();
        return Ok(());
    }
    let source = route_source(remote.ip)?;
    let isn = next_isn();
    // Before the conversation lock: ephemeral scans every
    // conversation under the stack lock.
    let port = ephemeral(P_TCP);
    let local = {
        let node = LockNode::new();
        let mut inner = conv.inner.ilock(&node);
        if inner.state != State::Idle {
            return Err(EINUSE);
        }
        let local = Ep { ip: source, port };
        inner.local = Some(local);
        inner.remote = Some(remote);
        inner.state = State::SynSent;
        inner.err = None;
        inner.eof = false;
        inner.snd_una = isn;
        inner.snd_nxt = isn.wrapping_add(1);
        local
    };
    conv.wake_readers();
    let syn = tcp_packet(local, remote, isn, 0, SYN, &[]);
    let c = conv.clone();
    let done = || c.inner.ilock(&LockNode::new()).state != State::SynSent;
    let result = if source.is_loopback() {
        MEDIUM.transmit(&syn);
        conv.rendez.sleep(done);
        Ok(())
    } else {
        let medium = external().filter(|m| m.peer == remote.ip).ok_or(ENOROUTE)?;
        send_ip(&syn).and_then(|_| external_wait(medium, done, || send_ip(&syn)))
    };
    let node = LockNode::new();
    let mut inner = conv.inner.ilock(&node);
    let result = if inner.state == State::Established {
        Ok(())
    } else {
        let err = result.err().or(inner.err).unwrap_or(ECONNREFUSED);
        inner.state = State::Idle;
        inner.local = None;
        inner.remote = None;
        Err(err)
    };
    drop(inner);
    conv.wake_readers();
    result
}

/// Read a conversation's data file, blocking as Plan 9's does.
fn data_read(conv: &Arc<Conv>, buf: &mut [u8]) -> crate::Result<u64> {
    // Polled external reads have a bounded deadline; loopback retains its
    // original blocking Rendez behavior. No packet input runs under a NIC lock.
    let mut deadline = None;
    loop {
        {
            let node = LockNode::new();
            let mut inner = conv.inner.ilock(&node);
            if conv.proto == P_UDP {
                if let Some((src, dst, payload)) = inner.dgrams.pop_front() {
                    drop(inner);
                    return Ok(write_datagram(buf, src, dst, &payload, conv));
                }
            } else if !inner.rcv.is_empty() {
                let n = buf.len().min(inner.rcv.len());
                for slot in &mut buf[..n] {
                    *slot = inner.rcv.pop_front().expect("rcv checked non-empty");
                }
                let window_update = match (inner.local, inner.remote) {
                    (Some(local), Some(remote)) if !local.ip.is_loopback() => {
                        Some(tcp_packet_window(
                            local,
                            remote,
                            inner.snd_nxt,
                            inner.rcv_nxt,
                            ACK,
                            external_window(&inner),
                            &[],
                        ))
                    }
                    _ => None,
                };
                drop(inner);
                if let Some(packet) = window_update {
                    let _ = send_ip(&packet);
                } else {
                    // A loopback writer blocked on a full queue may proceed.
                    wake_peer(conv);
                }
                return Ok(n as u64);
            }
            // A reset is reported once queued bytes drain, before
            // EOF: a truncated stream must not read as an orderly
            // close, on loopback as on the external path.
            if let Some(err) = inner.err {
                return Err(err);
            }
            if inner.eof {
                return Ok(0);
            }
            if inner.state == State::Closed {
                return Ok(0);
            }
        }
        let remote = conv.inner.ilock(&LockNode::new()).remote;
        if let Some(m) = external().filter(|m| remote.is_some_and(|r| r.ip == m.peer)) {
            let now = crate::clock::now().ok_or(ENOTSUP)?;
            let hz = crate::clock::frequency().ok_or(ENOTSUP)?;
            let end = *deadline.get_or_insert_with(|| {
                now.saturating_add(crate::clock::to_counts(core::time::Duration::from_secs(3), hz))
            });
            if now >= end {
                return Err("network receive timed out");
            }
            poll_external(m);
            continue;
        }
        let c = conv.clone();
        conv.rendez.sleep(|| {
            let node = LockNode::new();
            let inner = c.inner.ilock(&node);
            !inner.rcv.is_empty()
                || !inner.dgrams.is_empty()
                || inner.eof
                || inner.err.is_some()
                || inner.state == State::Closed
        });
    }
}

/// Copy a datagram into a read buffer, with its Udpheader first in
/// headers mode.  An overlong datagram is truncated, its tail lost,
/// as a Plan 9 udp read drops what doesn't fit.
fn write_datagram(buf: &mut [u8], src: Ep, local: Ep, payload: &[u8], conv: &Arc<Conv>) -> u64 {
    let headers = conv.inner.ilock(&LockNode::new()).headers;
    let mut n = 0;
    if headers {
        let mut header = [0u8; UDP_HEADER];
        header[10] = 0xff;
        header[11] = 0xff;
        header[12..16].copy_from_slice(&src.ip.octets());
        header[26] = 0xff;
        header[27] = 0xff;
        header[28..32].copy_from_slice(&local.ip.octets());
        header[42] = 0xff;
        header[43] = 0xff;
        header[44..48].copy_from_slice(&local.ip.octets());
        header[48..50].copy_from_slice(&src.port.to_be_bytes());
        header[50..52].copy_from_slice(&local.port.to_be_bytes());
        n = buf.len().min(UDP_HEADER);
        buf[..n].copy_from_slice(&header[..n]);
        if n < UDP_HEADER {
            return n as u64;
        }
    }
    let m = (buf.len() - n).min(payload.len());
    buf[n..n + m].copy_from_slice(&payload[..m]);
    (n + m) as u64
}

/// Wake the peer conversation, whose writer may be blocked on this
/// conversation's full receive queue.
fn wake_peer(conv: &Arc<Conv>) {
    let remote = conv.inner.ilock(&LockNode::new()).remote;
    if let Some(remote) = remote
        && let Some(peer) = demux(conv.proto, remote, conv_local(conv))
    {
        peer.rendez.wakeup();
    }
}

fn conv_local(conv: &Arc<Conv>) -> Ep {
    conv.inner.ilock(&LockNode::new()).local.unwrap_or(Ep { ip: LOOPBACK, port: 0 })
}

/// Write a conversation's data file.
fn data_write(conv: &Arc<Conv>, buf: &[u8]) -> crate::Result<u64> {
    if conv.proto == P_UDP {
        return udp_write(conv, buf);
    }
    let remote = conv.inner.ilock(&LockNode::new()).remote;
    if let Some(medium) = external().filter(|m| remote.is_some_and(|r| r.ip == m.peer)) {
        return external_tcp_write(conv, buf, medium);
    }
    let mut written = 0;
    while written < buf.len() {
        // Flow control: block while the peer's queue is full.
        let (local, remote, seq, ack) = {
            let node = LockNode::new();
            let inner = conv.inner.ilock(&node);
            if inner.state != State::Established && inner.state != State::CloseWait {
                return if written > 0 { Ok(written as u64) } else { Err(EBADCTL) };
            }
            (inner.local, inner.remote, inner.snd_nxt, inner.rcv_nxt)
        };
        let (Some(local), Some(remote)) = (local, remote) else { return Err(EBADCTL) };
        if let Some(peer) = demux(P_TCP, remote, local)
            && peer.inner.ilock(&LockNode::new()).rcv.len() >= RCV_CAP
        {
            let c = conv.clone();
            conv.rendez.sleep(|| {
                // Read our state and drop the guard before demux:
                // demux takes STACK then each conversation's lock,
                // including our own, so holding it here would
                // self-deadlock and invert the lock order.
                let closed = {
                    let node = LockNode::new();
                    c.inner.ilock(&node).state == State::Closed
                };
                closed
                    || demux(P_TCP, remote, local)
                        .is_none_or(|p| p.inner.ilock(&LockNode::new()).rcv.len() < RCV_CAP)
            });
            continue;
        }
        let chunk = (buf.len() - written).min(SEGMENT);
        {
            let node = LockNode::new();
            let mut inner = conv.inner.ilock(&node);
            inner.snd_nxt = inner.snd_nxt.wrapping_add(chunk as u32);
        }
        MEDIUM.transmit(&tcp_packet(
            local,
            remote,
            seq,
            ack,
            ACK | PSH,
            &buf[written..written + chunk],
        ));
        written += chunk;
    }
    Ok(written as u64)
}

fn udp_write(conv: &Arc<Conv>, buf: &[u8]) -> crate::Result<u64> {
    let (local, headers, connected, state) = {
        let node = LockNode::new();
        let inner = conv.inner.ilock(&node);
        if inner.state == State::Closed {
            return Err(EBADCTL);
        }
        (inner.local, inner.headers, inner.remote, inner.state)
    };
    let Some(local) = local else { return Err(EBADCTL) };
    let (src, remote, payload) = if headers {
        if buf.len() < UDP_HEADER {
            return Err(EBADCTL);
        }
        let ip = Ipv4Addr::new(buf[12], buf[13], buf[14], buf[15]);
        let port = u16::from_be_bytes([buf[48], buf[49]]);
        // Headers mode is a loopback server mode: it must not
        // transmit externally, bypassing the connected-only policy
        // for the external medium.
        if port == 0 || !ip.is_loopback() {
            return Err(ENOROUTE);
        }
        // The header's laddr/lport name the source only within
        // what this conversation is bound to: lport zero or the
        // bound port, never another conversation's; laddr zero or
        // the bound address, or, for a wildcard announce, any
        // loopback alias -- the address the datagram was sent to,
        // so a 127/8 alias answers as itself and the sender's
        // exact demux matches.
        let laddr = Ipv4Addr::new(buf[28], buf[29], buf[30], buf[31]);
        let lport = u16::from_be_bytes([buf[50], buf[51]]);
        if lport != 0 && lport != local.port {
            return Err(EPERM);
        }
        let src_ip = if laddr.is_unspecified() {
            if local.ip.is_unspecified() { LOOPBACK } else { local.ip }
        } else if local.ip.is_unspecified() {
            if !laddr.is_loopback() {
                return Err(EPERM);
            }
            laddr
        } else if laddr == local.ip {
            laddr
        } else {
            return Err(EPERM);
        };
        let src = Ep { ip: src_ip, port: local.port };
        (src, Ep { ip, port }, &buf[UDP_HEADER..])
    } else {
        let Some(remote) = connected else { return Err(EBADCTL) };
        let src = Ep {
            ip: if local.ip.is_unspecified() { LOOPBACK } else { local.ip },
            port: local.port,
        };
        (src, remote, buf)
    };
    if remote.ip.is_loopback() && src.ip.is_loopback() {
        if payload.len() > 65507 {
            return Err(ETOOBIG);
        }
        MEDIUM.transmit(&udp_packet(src, remote, payload));
    } else {
        if state != State::Announced {
            return Err(EBADCTL);
        }
        let medium =
            external().filter(|m| m.peer == remote.ip && m.local == src.ip).ok_or(ENOROUTE)?;
        if payload.len() > crate::netwire::MTU - 28 {
            return Err(ETOOBIG);
        }
        (medium.transmit)(&udp_packet(src, remote, payload))?;
    }
    Ok(buf.len() as u64)
}

/// Read a listen file: block for a call, give its conversation id.
fn listen_read(conv: &Arc<Conv>, buf: &mut [u8]) -> crate::Result<u64> {
    loop {
        {
            let node = LockNode::new();
            let mut inner = conv.inner.ilock(&node);
            if inner.state != State::Listen {
                return Err(EBADCTL);
            }
            if let Some(id) = inner.pending.pop_front() {
                let text = format!("{id}\n");
                let n = buf.len().min(text.len());
                buf[..n].copy_from_slice(&text.as_bytes()[..n]);
                return Ok(n as u64);
            }
        }
        let c = conv.clone();
        conv.rendez.sleep(|| {
            let node = LockNode::new();
            let inner = c.inner.ilock(&node);
            !inner.pending.is_empty() || inner.state != State::Listen
        });
    }
}

/// The text of a conversation's status, local or remote file.
fn conv_text(conv: &Arc<Conv>, file: u64) -> String {
    let node = LockNode::new();
    let inner = conv.inner.ilock(&node);
    match file {
        QSTATUS => format!(
            "{} {} {}\n",
            inner.state.name(),
            inner.local.map_or_else(|| "*!0".into(), Ep::text),
            inner.remote.map_or_else(|| "*!0".into(), Ep::text)
        ),
        QLOCAL => format!("{}\n", inner.local.map_or_else(|| "*!0".into(), Ep::text)),
        QREMOTE => format!("{}\n", inner.remote.map_or_else(|| "*!0".into(), Ep::text)),
        _ => format!("{}\n", conv.id),
    }
}

/// A channel on a node, counting a conversation reference.
fn chan(proto: u64, id: u32, file: u64) -> crate::Result<Arc<Chan>> {
    if id != 0 && proto != P_IPIFC {
        let conv = conv_by_id(proto, id).ok_or(ENONEXIST)?;
        conv.inner.ilock(&LockNode::new()).refs += 1;
    }
    let kind = if file == QDIR { QTDIR } else { QTFILE };
    Ok(Chan::new(&IP, Qid { path: qid_path(proto, id, file), kind }))
}

/// The name and mode of a node, for stat and directory reads.
fn node_stat(proto: u64, id: u32, file: u64) -> Stat {
    let (name, mode): (String, u32) = match (proto, id, file) {
        (P_ROOT, _, _) => ("net".into(), DIR_MODE),
        (_, 0, QDIR) => (proto_name(proto).into(), DIR_MODE),
        (_, _, QDIR) if proto == P_IPIFC => ("0".into(), DIR_MODE),
        (_, _, QDIR) => (format!("{id}"), DIR_MODE),
        (_, _, QCLONE) => ("clone".into(), FILE_MODE),
        (_, _, QCTL) => ("ctl".into(), FILE_MODE),
        (_, _, QDATA) => ("data".into(), FILE_MODE),
        (_, _, QSTATUS) => ("status".into(), READ_MODE),
        (_, _, QLOCAL) => ("local".into(), READ_MODE),
        (_, _, QREMOTE) => ("remote".into(), READ_MODE),
        (_, _, QLISTEN) => ("listen".into(), FILE_MODE),
        _ => ("?".into(), FILE_MODE),
    };
    Stat {
        qid: Qid {
            path: qid_path(proto, id, file),
            kind: if file == QDIR { QTDIR } else { QTFILE },
        },
        vers: 0,
        mode,
        atime: 0,
        mtime: 0,
        length: 0,
        name,
        uid: "eve".into(),
        gid: "eve".into(),
        muid: "eve".into(),
    }
}

/// The children of a directory node, as (proto, id, file).
fn children(proto: u64, id: u32) -> Vec<(u64, u32, u64)> {
    match (proto, id) {
        (P_ROOT, _) => vec![(P_TCP, 0, QDIR), (P_UDP, 0, QDIR), (P_IPIFC, 0, QDIR)],
        (P_IPIFC, 0) => vec![(P_IPIFC, 0, QCLONE), (P_IPIFC, 1, QDIR)],
        (P_IPIFC, _) => vec![
            (P_IPIFC, 1, QCTL),
            (P_IPIFC, 1, QSTATUS),
            (P_IPIFC, 1, QLOCAL),
            (P_IPIFC, 1, QREMOTE),
        ],
        (_, 0) => {
            let mut kids = vec![(proto, 0, QCLONE)];
            let node = LockNode::new();
            let stack = STACK.ilock(&node);
            let mut ids: Vec<u32> =
                stack.convs.iter().filter(|c| c.proto == proto).map(|c| c.id).collect();
            ids.sort_unstable();
            kids.extend(ids.into_iter().map(|id| (proto, id, QDIR)));
            kids
        }
        (_, _) => {
            let mut files = vec![
                (proto, id, QCTL),
                (proto, id, QDATA),
                (proto, id, QSTATUS),
                (proto, id, QLOCAL),
                (proto, id, QREMOTE),
            ];
            if proto == P_TCP {
                files.push((proto, id, QLISTEN));
            }
            files
        }
    }
}

fn read_dir(proto: u64, id: u32, buf: &mut [u8], offset: u64) -> u64 {
    let mut bytes = Vec::new();
    for (p, i, f) in children(proto, id) {
        bytes.extend_from_slice(&node_stat(p, i, f).encode('I'));
    }
    dev::readstr(offset, buf, &bytes)
}

/// The ipifc/0 files' text: the loopback interface.
fn ipifc_text(file: u64) -> &'static str {
    match file {
        QSTATUS => "loopback 127.0.0.1 255.0.0.0\n",
        QLOCAL => "127.0.0.1 255.0.0.0\n",
        QREMOTE => "127.0.0.0 255.0.0.0\n",
        _ => "0\n",
    }
}

impl Dev for IpDev {
    fn dc(&self) -> char {
        'I'
    }

    fn attach(&self, spec: &str) -> crate::Result<Arc<Chan>> {
        if !spec.is_empty() {
            return Err(EBADSHARP);
        }
        Ok(Chan::new(&IP, Qid { path: qid_path(P_ROOT, 0, QDIR), kind: QTDIR }))
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            let path = c.qid().path;
            let (proto, id, file) = (proto_of(path), id_of(path), file_of(path));
            if *elem == ".." {
                c = match (proto, id, file) {
                    (P_ROOT, _, _) => chan(P_ROOT, 0, QDIR)?,
                    (_, _, QDIR) if id != 0 => chan(proto, 0, QDIR)?,
                    (_, _, QDIR) => chan(P_ROOT, 0, QDIR)?,
                    (_, 0, _) => chan(proto, 0, QDIR)?,
                    _ => chan(proto, id, QDIR)?,
                };
                continue;
            }
            if file != QDIR {
                return Err(ENOTDIR);
            }
            c = match (proto, id, *elem) {
                (P_ROOT, _, "tcp") => chan(P_TCP, 0, QDIR)?,
                (P_ROOT, _, "udp") => chan(P_UDP, 0, QDIR)?,
                (P_ROOT, _, "ipifc") => chan(P_IPIFC, 0, QDIR)?,
                (P_IPIFC, 0, "clone") => chan(P_IPIFC, 0, QCLONE)?,
                (P_IPIFC, 0, "0") => chan(P_IPIFC, 1, QDIR)?,
                (P_IPIFC, 1, "ctl") => chan(P_IPIFC, 1, QCTL)?,
                (P_IPIFC, 1, "status") => chan(P_IPIFC, 1, QSTATUS)?,
                (P_IPIFC, 1, "local") => chan(P_IPIFC, 1, QLOCAL)?,
                (P_IPIFC, 1, "remote") => chan(P_IPIFC, 1, QREMOTE)?,
                (P_TCP | P_UDP, 0, "clone") => chan(proto, 0, QCLONE)?,
                (P_TCP | P_UDP, 0, name) => {
                    let id: u32 = name.parse().map_err(|_| ENONEXIST)?;
                    if id == 0 {
                        return Err(ENONEXIST);
                    }
                    chan(proto, id, QDIR)?
                }
                (P_TCP | P_UDP, _, "ctl") => chan(proto, id, QCTL)?,
                (P_TCP | P_UDP, _, "data") => chan(proto, id, QDATA)?,
                (P_TCP | P_UDP, _, "status") => chan(proto, id, QSTATUS)?,
                (P_TCP | P_UDP, _, "local") => chan(proto, id, QLOCAL)?,
                (P_TCP | P_UDP, _, "remote") => chan(proto, id, QREMOTE)?,
                (P_TCP, _, "listen") => chan(proto, id, QLISTEN)?,
                _ => return Err(ENONEXIST),
            };
        }
        Ok(c)
    }

    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        let path = c.qid().path;
        let (proto, id, file) = (proto_of(path), id_of(path), file_of(path));
        let mode = node_stat(proto, id, file).mode;
        if !perm_ok(mode, omode) {
            return Err(EPERM);
        }
        if file == QDIR {
            if omode != OREAD {
                return Err(EPERM);
            }
            // An opened conversation directory holds a reference,
            // as its close releases one; without this, opening and
            // closing /net/tcp/<id> would reap a live conversation.
            if proto != P_IPIFC && id != 0 {
                let conv = conv_by_id(proto, id).ok_or(ENONEXIST)?;
                conv.inner.ilock(&LockNode::new()).refs += 1;
            }
            return Ok(Chan::opened(&IP, *c.qid(), openmode(omode)?, 0));
        }
        // Opening clone allocates the conversation; the fd is its
        // ctl file, as Plan 9's clone open gives.
        if file == QCLONE {
            if proto == P_IPIFC {
                return Ok(Chan::opened(
                    &IP,
                    Qid { path: qid_path(P_IPIFC, 1, QCTL), kind: QTFILE },
                    openmode(omode)?,
                    0,
                ));
            }
            let conv = alloc_conv(proto);
            conv.inner.ilock(&LockNode::new()).refs += 1;
            conv.inner.ilock(&LockNode::new()).ctl_open += 1;
            return Ok(Chan::opened(
                &IP,
                Qid { path: qid_path(proto, conv.id, QCTL), kind: QTFILE },
                openmode(omode)?,
                0,
            ));
        }
        if proto != P_IPIFC {
            let conv = conv_by_id(proto, id).ok_or(ENONEXIST)?;
            let node = LockNode::new();
            let mut inner = conv.inner.ilock(&node);
            inner.refs += 1;
            match file {
                QCTL => inner.ctl_open += 1,
                QDATA => inner.data_open += 1,
                _ => {}
            }
        }
        Ok(Chan::opened(&IP, *c.qid(), openmode(omode)?, 0))
    }

    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        let path = c.qid().path;
        Ok(('I', node_stat(proto_of(path), id_of(path), file_of(path))))
    }

    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        let path = c.qid().path;
        let (proto, id, file) = (proto_of(path), id_of(path), file_of(path));
        if file == QDIR {
            return Ok(read_dir(proto, id, buf, offset));
        }
        if proto == P_IPIFC {
            return Ok(dev::readstr(offset, buf, ipifc_text(file).as_bytes()));
        }
        let conv = conv_by_id(proto, id).ok_or(ENONEXIST)?;
        match file {
            QDATA => data_read(&conv, buf),
            QLISTEN => listen_read(&conv, buf),
            _ => Ok(dev::readstr(offset, buf, conv_text(&conv, file).as_bytes())),
        }
    }

    fn read_ready(&self, c: &Arc<Chan>) -> crate::Result<dev::ReadReady> {
        let path = c.qid().path;
        let (proto, id, file) = (proto_of(path), id_of(path), file_of(path));
        if !matches!(proto, P_TCP | P_UDP)
            || (file != QDATA && !(proto == P_TCP && file == QLISTEN))
        {
            return Err(ENOTSUP);
        }
        let conv = conv_by_id(proto, id).ok_or(ENONEXIST)?;
        let (ready, remote, closed) = {
            let node = LockNode::new();
            let inner = conv.inner.ilock(&node);
            if file == QLISTEN {
                // listen_read reports a non-listening conversation as
                // an immediate error rather than sleeping.
                return Ok(dev::ReadReady::notification(
                    !inner.pending.is_empty() || inner.state != State::Listen,
                ));
            }
            (
                !inner.rcv.is_empty()
                    || !inner.dgrams.is_empty()
                    || inner.eof
                    || inner.err.is_some()
                    || inner.state == State::Closed,
                inner.remote,
                inner.state == State::Closed || inner.eof,
            )
        };
        let polled = !closed && external().is_some_and(|m| remote.is_some_and(|r| r.ip == m.peer));
        Ok(dev::ReadReady { ready, polled })
    }

    fn write_unit(&self, c: &Arc<Chan>) -> Option<usize> {
        // One guest write to a udp data file is one datagram: the
        // syscall layer must hand it over whole, never split it,
        // up to the largest IPv4 UDP payload plus its Udpheader.
        let path = c.qid().path;
        (proto_of(path) == P_UDP && file_of(path) == QDATA).then_some(UDP_HEADER + 65507)
    }

    fn write(&self, c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
        let path = c.qid().path;
        let (proto, id, file) = (proto_of(path), id_of(path), file_of(path));
        if proto == P_IPIFC {
            // The loopback interface is already configured; accept
            // an add of its own address, refuse the rest.
            let text = core::str::from_utf8(buf).map_err(|_| EBADCTL)?;
            let mut words = text.split_ascii_whitespace();
            return match (words.next(), words.next()) {
                (Some("add"), Some("127.0.0.1")) => Ok(buf.len() as u64),
                _ => Err(EBADCTL),
            };
        }
        let conv = conv_by_id(proto, id).ok_or(ENONEXIST)?;
        match file {
            QCTL => ctl_write(&conv, buf),
            QDATA => data_write(&conv, buf),
            _ => Err(EPERM),
        }
    }

    fn close(&self, c: &Chan) {
        let path = c.qid().path;
        let (proto, id, file) = (proto_of(path), id_of(path), file_of(path));
        if proto == P_ROOT || proto == P_IPIFC || id == 0 {
            return;
        }
        let Some(conv) = conv_by_id(proto, id) else { return };
        let (refs, hangup, fin) = {
            let node = LockNode::new();
            let mut inner = conv.inner.ilock(&node);
            inner.refs = inner.refs.saturating_sub(1);
            let mut hangup = false;
            let mut fin = false;
            if c.is_open() {
                match file {
                    QDATA => {
                        inner.data_open = inner.data_open.saturating_sub(1);
                        fin = inner.data_open == 0 && proto == P_TCP;
                    }
                    QCTL => {
                        inner.ctl_open = inner.ctl_open.saturating_sub(1);
                        // Closing a listener's ctl stops it; closing
                        // an established call's ctl alone leaves the
                        // data file carrying the call.
                        hangup = inner.ctl_open == 0
                            && inner.data_open == 0
                            && matches!(inner.state, State::Listen | State::Announced);
                    }
                    _ => {}
                }
            }
            (inner.refs, hangup, fin)
        };
        if fin {
            send_close(&conv, false);
        }
        if hangup {
            if proto == P_TCP {
                send_close(&conv, true);
            } else {
                let node = LockNode::new();
                let mut inner = conv.inner.ilock(&node);
                inner.state = State::Closed;
                inner.eof = true;
                drop(inner);
                conv.wake_readers();
            }
        }
        if refs == 0 {
            reap(&conv);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORDWR, OWRITE};
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::fake::TEST_CURRENT;
    use crate::pgrp::Pgrp;
    use crate::proc::init_current;

    fn open(path: &str) -> Arc<Chan> {
        init_current(&TEST_CURRENT);
        open_name(path, ORDWR, &Pgrp::new(), &crate::dev::root()).expect(path)
    }

    fn read(c: &Arc<Chan>, buf: &mut [u8]) -> crate::Result<u64> {
        c.dev().read(c, buf, 0)
    }

    fn write(c: &Arc<Chan>, bytes: &[u8]) -> crate::Result<u64> {
        c.dev().write(c, bytes, 0)
    }

    /// Open clone for `proto`, returning its ctl channel and id.
    fn clone(proto: &str) -> (Arc<Chan>, u32) {
        let ctl = open(&format!("#I/{proto}/clone"));
        let mut buf = [0u8; 32];
        let n = read(&ctl, &mut buf).expect("clone id") as usize;
        let id = core::str::from_utf8(&buf[..n]).unwrap().trim().parse().expect("decimal id");
        (ctl, id)
    }

    fn data(proto: &str, id: u32) -> Arc<Chan> {
        open(&format!("#I/{proto}/{id}/data"))
    }

    #[test]
    fn readiness_udp_data_and_hangup_without_consuming() {
        let (server_ctl, sid) = clone("udp");
        write(&server_ctl, b"announce 127.0.0.1!41901").unwrap();
        let server = data("udp", sid);
        let (client_ctl, cid) = clone("udp");
        write(&client_ctl, b"connect 127.0.0.1!41901").unwrap();
        let client = data("udp", cid);
        assert_eq!(server.dev().read_ready(&server), Ok(dev::ReadReady::notification(false)));
        assert_eq!(server_ctl.dev().read_ready(&server_ctl), Err(ENOTSUP));
        let watch = crate::readiness::Watch::new().unwrap();
        watch.begin_scan();
        write(&client, b"one").unwrap();
        assert!(watch.changed());
        write(&client, b"two").unwrap();
        for _ in 0..2 {
            assert_eq!(server.dev().read_ready(&server), Ok(dev::ReadReady::notification(true)));
        }
        let mut buf = [0; 8];
        assert_eq!(read(&server, &mut buf), Ok(3));
        assert_eq!(&buf[..3], b"one");
        assert_eq!(server.dev().read_ready(&server), Ok(dev::ReadReady::notification(true)));
        assert_eq!(read(&server, &mut buf), Ok(3));
        assert_eq!(&buf[..3], b"two");
        assert_eq!(server.dev().read_ready(&server), Ok(dev::ReadReady::notification(false)));
        watch.begin_scan();
        write(&server_ctl, b"hangup").unwrap();
        assert!(watch.changed());
        assert_eq!(server.dev().read_ready(&server), Ok(dev::ReadReady::notification(true)));
        assert_eq!(read(&server, &mut buf), Ok(0));
    }

    #[test]
    fn readiness_tcp_listener_stream_and_reset() {
        let (listener_ctl, lid) = clone("tcp");
        write(&listener_ctl, b"announce 127.0.0.1!41902").unwrap();
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        assert_eq!(listen.dev().read_ready(&listen), Ok(dev::ReadReady::notification(false)));
        let watch = crate::readiness::Watch::new().unwrap();
        let (client_ctl, cid) = clone("tcp");
        watch.begin_scan();
        write(&client_ctl, b"connect 127.0.0.1!41902").unwrap();
        assert!(watch.changed());
        for _ in 0..2 {
            assert_eq!(listen.dev().read_ready(&listen), Ok(dev::ReadReady::notification(true)));
        }
        let mut buf = [0; 32];
        let n = read(&listen, &mut buf).unwrap() as usize;
        let aid = core::str::from_utf8(&buf[..n]).unwrap().trim().parse::<u32>().unwrap();
        assert_eq!(listen.dev().read_ready(&listen), Ok(dev::ReadReady::notification(false)));
        let accepted_ctl = open(&format!("#I/tcp/{aid}/ctl"));
        let accepted = data("tcp", aid);
        let client = data("tcp", cid);
        assert_eq!(client.dev().read_ready(&client), Ok(dev::ReadReady::notification(false)));
        watch.begin_scan();
        write(&accepted, b"abc").unwrap();
        assert!(watch.changed());
        assert_eq!(client.dev().read_ready(&client), Ok(dev::ReadReady::notification(true)));
        assert_eq!(read(&client, &mut buf[..1]), Ok(1));
        assert_eq!(buf[0], b'a');
        assert_eq!(client.dev().read_ready(&client), Ok(dev::ReadReady::notification(true)));
        watch.begin_scan();
        write(&accepted_ctl, b"hangup").unwrap();
        assert!(watch.changed());
        assert_eq!(read(&client, &mut buf), Ok(2));
        assert_eq!(&buf[..2], b"bc");
        assert_eq!(client.dev().read_ready(&client), Ok(dev::ReadReady::notification(true)));
        assert_eq!(read(&client, &mut buf), Err(ECONNRESET));
        write(&listener_ctl, b"hangup").unwrap();
        assert_eq!(listen.dev().read_ready(&listen), Ok(dev::ReadReady::notification(true)));
        assert_eq!(read(&listen, &mut buf), Err(EBADCTL));
    }

    #[test]
    fn tree_and_ipifc() {
        init_current(&TEST_CURRENT);
        let root = open_name("#I", OREAD, &Pgrp::new(), &crate::dev::root()).expect("#I");
        let mut buf = [0u8; 4096];
        let n = root.dev().read(&root, &mut buf, 0).expect("dir read") as usize;
        let mut names = Vec::new();
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize + 2;
            names.push(Stat::decode(&rest[..size]).expect("record").1.name);
            rest = &rest[size..];
        }
        assert_eq!(names, ["tcp", "udp", "ipifc"]);
        let local = open_name("#I/ipifc/0/local", OREAD, &Pgrp::new(), &crate::dev::root())
            .expect("ipifc local");
        let mut buf = [0u8; 64];
        let n = read(&local, &mut buf).expect("read local") as usize;
        assert_eq!(&buf[..n], b"127.0.0.1 255.0.0.0\n");
        assert_eq!(
            open_name("#I/tcp/999999/data", ORDWR, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("#I/tcp/999999".into(), ENONEXIST))
        );
        assert_eq!(
            open_name("#I/nope", OREAD, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("#I/nope".into(), ENONEXIST))
        );
        // Clone ids are distinct conversations.
        let (_a, a) = clone("tcp");
        let (_b, b) = clone("tcp");
        assert_ne!(a, b);
        // A directory opens OREAD only.
        assert!(open_name("#I/tcp", OWRITE, &Pgrp::new(), &crate::dev::root()).is_err());
    }

    #[test]
    fn udp_exchange_with_headers() {
        let (server_ctl, sid) = clone("udp");
        write(&server_ctl, b"announce 0.0.0.0!41001").expect("announce");
        write(&server_ctl, b"headers").expect("headers");
        let server = data("udp", sid);
        let (client_ctl, cid) = clone("udp");
        write(&client_ctl, b"connect 127.0.0.1!41001").expect("connect");
        let client = data("udp", cid);
        write(&client, b"query").expect("send");
        write(&client, b"second").expect("send again");
        // Boundaries kept, sender in the header.
        let mut buf = [0u8; 256];
        let n = read(&server, &mut buf).expect("recv") as usize;
        assert_eq!(&buf[UDP_HEADER..n], b"query");
        let client_port = u16::from_be_bytes([buf[48], buf[49]]);
        assert!(client_port >= 49152, "ephemeral source port {client_port}");
        assert_eq!(&buf[12..16], &[127, 0, 0, 1]);
        let n = read(&server, &mut buf).expect("recv second") as usize;
        assert_eq!(&buf[UDP_HEADER..n], b"second");
        // Reply to the header's sender.
        let mut reply = [0u8; UDP_HEADER + 6];
        reply[..UDP_HEADER].copy_from_slice(&buf[..UDP_HEADER]);
        reply[UDP_HEADER..].copy_from_slice(b"answer");
        write(&server, &reply).expect("reply");
        let n = read(&client, &mut buf).expect("client recv") as usize;
        assert_eq!(&buf[..n], b"answer");
        // Status, local and remote report the conversation.
        let status =
            open_name(&format!("#I/udp/{cid}/status"), OREAD, &Pgrp::new(), &crate::dev::root())
                .expect("status");
        let n = read(&status, &mut buf).expect("status") as usize;
        let text = core::str::from_utf8(&buf[..n]).unwrap();
        assert!(text.starts_with("Announced 127.0.0.1!"), "{text}");
        assert!(text.trim_end().ends_with("127.0.0.1!41001"), "{text}");
        // A second announce on the port is refused.
        let (other_ctl, _oid) = clone("udp");
        assert_eq!(write(&other_ctl, b"announce 0.0.0.0!41001"), Err(EINUSE));
        // Bad ctl and unroutable connects are refused.
        assert_eq!(write(&other_ctl, b"frobnicate"), Err(EBADCTL));
        assert_eq!(write(&other_ctl, b"connect 192.0.2.1!53"), Err(ENOROUTE));
        assert_eq!(write(&other_ctl, b"connect ::1!53"), Err(ENOTSUP));
    }

    #[test]
    fn udp_hangup_is_terminal_and_port_reuse_is_not_stolen() {
        // A announces a port and hangs up with its ctl still
        // open; B may then announce the same port (announce
        // ignores Closed bindings).  A must not reconnect with
        // its retained endpoint: two owners of the port would
        // let demux's exact-remote match divert B's datagrams
        // to A.  Hangup requires a fresh clone.
        let (a_ctl, a_id) = clone("udp");
        write(&a_ctl, b"announce 0.0.0.0!41022").expect("A announce");
        write(&a_ctl, b"hangup").expect("A hangup");
        let (b_ctl, b_id) = clone("udp");
        write(&b_ctl, b"announce 0.0.0.0!41022").expect("B re-announces the freed port");
        let b_data = data("udp", b_id);
        // The sender B expects traffic from, at a known endpoint.
        let (sender_ctl, sender_id) = clone("udp");
        write(&sender_ctl, b"announce 127.0.0.1!41023").expect("sender announce");
        write(&sender_ctl, b"connect 127.0.0.1!41022").expect("sender connect");
        let sender = data("udp", sender_id);
        // A's reconnect to that exact sender is refused, and A
        // stays Closed; re-announcing A is refused too.
        assert_eq!(write(&a_ctl, b"connect 127.0.0.1!41023"), Err(EHUNGUP));
        assert_eq!(write(&a_ctl, b"announce 0.0.0.0!41024"), Err(EINUSE));
        let a_conv = conv_by_id(P_UDP, a_id).expect("A still exists while ctl open");
        assert_eq!(a_conv.inner.ilock(&LockNode::new()).state, State::Closed);
        // The sender's datagram reaches B, the port's owner.
        write(&sender, b"for-b").expect("sender send");
        let mut buf = [0u8; 64];
        let n = read(&b_data, &mut buf).expect("B recv") as usize;
        assert_eq!(&buf[..n], b"for-b");
        // The same refusal without port reuse: a connected
        // conversation that hangs up cannot reconnect either.
        let (c_ctl, _c_id) = clone("udp");
        write(&c_ctl, b"connect 127.0.0.1!41022").expect("C connect");
        write(&c_ctl, b"hangup").expect("C hangup");
        assert_eq!(write(&c_ctl, b"connect 127.0.0.1!41022"), Err(EHUNGUP));
    }

    #[test]
    fn connected_external_udp_uses_registered_medium_and_exact_endpoint() {
        const LOCAL: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
        const PEER: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
        std::thread_local! {
            static SENT: core::cell::RefCell<Vec<u8>> = const { core::cell::RefCell::new(Vec::new()) };
            static RX: core::cell::RefCell<VecDeque<Vec<u8>>> = const { core::cell::RefCell::new(VecDeque::new()) };
        }
        static CLOCK: crate::clock::Ops =
            crate::clock::Ops { now: || 0, frequency: || 1_000, set_timer: |_| {} };
        crate::clock::init(&CLOCK);
        install_external(ExternalMedium {
            local: LOCAL,
            peer: PEER,
            transmit: |packet| {
                SENT.with(|s| *s.borrow_mut() = packet.to_vec());
                Ok(())
            },
            receive: |out| {
                RX.with(|q| {
                    let packet = q.borrow_mut().pop_front()?;
                    out[..packet.len()].copy_from_slice(&packet);
                    Some(packet.len())
                })
            },
            pause: || panic!("unexpected empty external queue"),
        });
        let (ctl, id) = clone("udp");
        assert_eq!(write(&ctl, b"connect 192.0.2.1!53"), Err(ENOROUTE));
        write(&ctl, b"connect 10.0.2.2!15353").unwrap();
        let channel = data("udp", id);
        assert_eq!(write(&ctl, b"headers"), Err(ENOTSUP));
        assert_eq!(write(&channel, b"one"), Ok(3));
        let client = SENT.with(|s| {
            let s = s.borrow();
            let p = parse_ip(&s).expect("IP packet");
            assert_eq!((p.src, p.dst, p.proto), (LOCAL, PEER, PROTO_UDP));
            assert_eq!(&p.segment[8..], b"one");
            assert_eq!(segment_checksum(p.src, p.dst, PROTO_UDP, p.segment), 0);
            Ep { ip: LOCAL, port: u16::from_be_bytes([p.segment[0], p.segment[1]]) }
        });
        assert_eq!(write(&channel, &[0; crate::netwire::MTU - 27]), Err(ETOOBIG));
        let peer = Ep { ip: PEER, port: 15353 };
        RX.with(|q| {
            let mut q = q.borrow_mut();
            q.push_back(udp_packet(Ep { ip: PEER, port: 15354 }, client, b"wrong port"));
            q.push_back(udp_packet(
                peer,
                Ep { ip: Ipv4Addr::new(10, 0, 2, 16), port: client.port },
                b"wrong address",
            ));
            q.push_back(udp_packet(
                peer,
                Ep { ip: LOOPBACK, port: client.port },
                b"loopback injection",
            ));
            q.push_back(udp_packet(peer, client, b"reply"));
        });
        assert_eq!(
            channel.dev().read_ready(&channel),
            Ok(dev::ReadReady { ready: false, polled: true })
        );
        let watch = crate::readiness::Watch::new().unwrap();
        watch.begin_scan();
        // Progress consumes wire packets, not the application's datagram.
        // The fake pause panics, proving this also returns on an empty NIC.
        progress_readiness();
        assert!(watch.changed());
        for _ in 0..2 {
            assert_eq!(
                channel.dev().read_ready(&channel),
                Ok(dev::ReadReady { ready: true, polled: true })
            );
        }
        let mut buf = [0; 64];
        let n = read(&channel, &mut buf).unwrap() as usize;
        assert_eq!(&buf[..n], b"reply");
        progress_readiness();
        assert_eq!(
            channel.dev().read_ready(&channel),
            Ok(dev::ReadReady { ready: false, polled: true })
        );
        assert!(RX.with(|q| q.borrow().is_empty()));
        // Even a perpetually readable NIC cannot monopolize a scan.
        RX.with(|q| {
            for seq in 0..9u8 {
                q.borrow_mut().push_back(udp_packet(peer, client, &[seq]));
            }
        });
        progress_readiness();
        assert_eq!(RX.with(|q| q.borrow().len()), 1);
        for seq in 0..8u8 {
            assert_eq!(read(&channel, &mut buf), Ok(1));
            assert_eq!(buf[0], seq);
        }
        assert_eq!(
            channel.dev().read_ready(&channel),
            Ok(dev::ReadReady { ready: false, polled: true })
        );
        progress_readiness();
        assert_eq!(read(&channel, &mut buf), Ok(1));
        assert_eq!(buf[0], 8);
        write(&ctl, b"hangup").unwrap();
        assert_eq!(write(&channel, b"after hangup"), Err(EBADCTL));
        // The static peer route must not enable arbitrary off-link TCP.
        let (tcp, _) = clone("tcp");
        assert_eq!(write(&tcp, b"connect 192.0.2.1!15353"), Err(ENOROUTE));
        EXTERNAL.with(|slot| slot.set(None));
    }

    #[test]
    fn external_tcp_retries_lost_syn_and_data_and_reassembles_out_of_order() {
        const LOCAL: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
        const PEER: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
        std::thread_local! {
            static NOW: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
            static SYN_TX: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
            static DATA_TX: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
            static FIRST: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
            static RX: core::cell::RefCell<VecDeque<Vec<u8>>> = const { core::cell::RefCell::new(VecDeque::new()) };
        }
        static CLOCK: crate::clock::Ops = crate::clock::Ops {
            now: || {
                NOW.with(|n| {
                    let t = n.get();
                    n.set(t + 100);
                    t
                })
            },
            frequency: || 1000,
            set_timer: |_| {},
        };
        crate::clock::init(&CLOCK);
        install_external(ExternalMedium {
            local: LOCAL,
            peer: PEER,
            transmit: |packet| {
                let p = parse_ip(packet).expect("IPv4");
                assert_eq!((p.src, p.dst, p.proto), (LOCAL, PEER, PROTO_TCP));
                assert_eq!(segment_checksum(p.src, p.dst, PROTO_TCP, p.segment), 0);
                let seg = p.segment;
                let local = Ep { ip: LOCAL, port: u16::from_be_bytes([seg[0], seg[1]]) };
                let peer = Ep { ip: PEER, port: u16::from_be_bytes([seg[2], seg[3]]) };
                let seq = u32::from_be_bytes(seg[4..8].try_into().unwrap());
                let flags = seg[13];
                if flags & SYN != 0 {
                    let n = SYN_TX.with(|n| {
                        n.set(n.get() + 1);
                        n.get()
                    });
                    if n == 1 {
                        FIRST.with(|s| s.set(seq));
                    }
                    if n == 2 {
                        assert_eq!(seq, FIRST.with(|s| s.get()));
                        RX.with(|q| {
                            q.borrow_mut().push_back(tcp_packet(
                                peer,
                                local,
                                1000,
                                seq.wrapping_add(1),
                                SYN | ACK,
                                &[],
                            ))
                        });
                    }
                } else if !seg[20..].is_empty() {
                    let n = DATA_TX.with(|n| {
                        n.set(n.get() + 1);
                        n.get()
                    });
                    assert_eq!(&seg[20..], b"request");
                    assert_eq!(seq, FIRST.with(|s| s.get().wrapping_add(1)));
                    if n == 2 {
                        let ack = seq.wrapping_add(7);
                        RX.with(|q| {
                            let mut q = q.borrow_mut();
                            q.push_back(tcp_packet(peer, local, 1001, ack, ACK, &[]));
                            q.push_back(tcp_packet(peer, local, 1003, ack, ACK | FIN, b"cd"));
                            q.push_back(tcp_packet(peer, local, 1003, ack, ACK | FIN, b"cd"));
                            q.push_back(tcp_packet(peer, local, 1001, ack, ACK, b"ab"));
                        });
                    }
                }
                Ok(())
            },
            receive: |out| {
                RX.with(|q| {
                    let packet = q.borrow_mut().pop_front()?;
                    out[..packet.len()].copy_from_slice(&packet);
                    Some(packet.len())
                })
            },
            pause: || {},
        });
        let (ctl, id) = clone("tcp");
        let cmd = b"connect 10.0.2.2!18080";
        assert_eq!(write(&ctl, cmd), Ok(cmd.len() as u64));
        assert_eq!(SYN_TX.with(|n| n.get()), 2);
        let channel = data("tcp", id);
        assert_eq!(write(&channel, b"request"), Ok(7));
        assert_eq!(DATA_TX.with(|n| n.get()), 2);
        let mut buf = [0; 8];
        let n = read(&channel, &mut buf).unwrap() as usize;
        assert_eq!(&buf[..n], b"abcd");
        assert_eq!(read(&channel, &mut buf), Ok(0));
        drop(channel);
        drop(ctl);
        EXTERNAL.with(|slot| slot.set(None));
    }

    #[test]
    fn tcp_connect_accept_data_eof() {
        let (listen_ctl, lid) = clone("tcp");
        write(&listen_ctl, b"announce 0.0.0.0!41002").expect("announce");
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        let (client_ctl, cid) = clone("tcp");
        write(&client_ctl, b"connect 127.0.0.1!41002").expect("connect");
        let client = data("tcp", cid);
        // The call is waiting on the listen file.
        let mut buf = [0u8; 256];
        let n = read(&listen, &mut buf).expect("accept") as usize;
        let aid: u32 =
            core::str::from_utf8(&buf[..n]).unwrap().trim().parse().expect("accepted id");
        let _accepted_ctl = open(&format!("#I/tcp/{aid}/ctl"));
        let accepted = data("tcp", aid);
        write(&client, b"GET / HTTP/1.0\r\n\r\n").expect("request");
        let n = read(&accepted, &mut buf).expect("server read") as usize;
        assert_eq!(&buf[..n], b"GET / HTTP/1.0\r\n\r\n");
        write(&accepted, b"HTTP/1.0 200 OK\r\n\r\nbody").expect("response");
        let n = read(&client, &mut buf).expect("client read") as usize;
        assert_eq!(&buf[..n], b"HTTP/1.0 200 OK\r\n\r\nbody");
        // Server closes data: client reads EOF after the body.
        drop(accepted);
        assert_eq!(read(&client, &mut buf), Ok(0), "EOF on peer close");
        // Client closes: the accepted side is gone with its ctl.
        drop(client);
        drop(client_ctl);
        drop(_accepted_ctl);
        // Refused: nothing listens on 41003.
        let (refused_ctl, _rid) = clone("tcp");
        assert_eq!(write(&refused_ctl, b"connect 127.0.0.1!41003"), Err(ECONNREFUSED));
    }

    #[test]
    fn tcp_blocking_read_wakes() {
        use crate::fake::wait_parked;
        let (listen_ctl, lid) = clone("tcp");
        write(&listen_ctl, b"announce 0.0.0.0!41004").expect("announce");
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        let (client_ctl, cid) = clone("tcp");
        write(&client_ctl, b"connect 127.0.0.1!41004").expect("connect");
        let client = data("tcp", cid);
        let mut buf = [0u8; 64];
        let n = read(&listen, &mut buf).expect("accept") as usize;
        let aid: u32 = core::str::from_utf8(&buf[..n]).unwrap().trim().parse().unwrap();
        let _accepted_ctl = open(&format!("#I/tcp/{aid}/ctl"));
        let accepted = data("tcp", aid);
        let conv = conv_by_id(P_TCP, aid).expect("accepted conv");
        let reader = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            let mut buf = [0u8; 64];
            let n = accepted.dev().read(&accepted, &mut buf, 0).expect("blocked read") as usize;
            assert_eq!(&buf[..n], b"wake");
        });
        wait_parked(&conv.rendez);
        write(&client, b"wake").expect("write");
        reader.join().unwrap();
        drop(client);
        drop(client_ctl);
    }

    #[test]
    fn checksums_and_bad_packets() {
        // RFC 1071's worked example, through ptclbsum/checksum.
        let example = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
        assert_eq!(ptclbsum(&example), 0xddf2);
        assert_eq!(checksum(&example), 0x220d);
        assert_eq!(checksum(&[0x01]), 0xfeff, "odd byte is the high byte");
        let src = Ep { ip: LOOPBACK, port: 1234 };
        let dst = Ep { ip: LOOPBACK, port: 41005 };
        let pkt = udp_packet(src, dst, b"payload");
        let parsed = parse_ip(&pkt).expect("parse");
        assert_eq!(parsed.proto, PROTO_UDP);
        assert_eq!(segment_checksum(parsed.src, parsed.dst, PROTO_UDP, parsed.segment), 0);
        // A corrupted packet is dropped, not delivered.
        let (ctl, id) = clone("udp");
        write(&ctl, b"announce 0.0.0.0!41005").expect("announce");
        let mut bad = pkt.clone();
        bad[28] ^= 0xff;
        ip_input(&bad);
        let conv = conv_by_id(P_UDP, id).expect("conv");
        assert!(conv.inner.ilock(&LockNode::new()).dgrams.is_empty(), "bad checksum dropped");
        ip_input(&pkt);
        assert_eq!(conv.inner.ilock(&LockNode::new()).dgrams.len(), 1, "good packet delivered");
        // TCP header checksum likewise.
        let pkt = tcp_packet(src, dst, 7, 9, ACK | PSH, b"data");
        let parsed = parse_ip(&pkt).expect("parse tcp");
        assert_eq!(segment_checksum(parsed.src, parsed.dst, PROTO_TCP, parsed.segment), 0);
    }
    #[test]
    fn tcp_writer_blocks_on_full_queue_and_resumes() {
        use crate::fake::wait_parked;
        let (listen_ctl, lid) = clone("tcp");
        write(&listen_ctl, b"announce 0.0.0.0!41010").expect("announce");
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        let (client_ctl, cid) = clone("tcp");
        write(&client_ctl, b"connect 127.0.0.1!41010").expect("connect");
        let client = data("tcp", cid);
        let mut buf = [0u8; 64];
        let n = read(&listen, &mut buf).expect("accept") as usize;
        let aid: u32 = core::str::from_utf8(&buf[..n]).unwrap().trim().parse().unwrap();
        let _accepted_ctl = open(&format!("#I/tcp/{aid}/ctl"));
        let accepted = data("tcp", aid);
        // More than the receive queue holds: the writer must block
        // (not self-deadlock on its own conversation lock), then
        // resume as the reader drains.
        let total = RCV_CAP + 65536;
        let payload: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let conv = conv_by_id(P_TCP, cid).expect("client conv");
        let writer_payload = payload.clone();
        let writer = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            write(&client, &writer_payload).expect("blocked write completes")
        });
        wait_parked(&conv.rendez);
        let mut got = Vec::new();
        let mut chunk = [0u8; 16384];
        while got.len() < total {
            let n = read(&accepted, &mut chunk).expect("drain") as usize;
            assert!(n > 0, "EOF before all data drained");
            got.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(writer.join().unwrap(), total as u64);
        assert_eq!(got, payload);
        drop(client_ctl);
    }

    #[test]
    fn tcp_listener_hangup_wakes_listen_and_frees_port() {
        use crate::fake::wait_parked;
        let (listen_ctl, lid) = clone("tcp");
        write(&listen_ctl, b"announce 0.0.0.0!41011").expect("announce");
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        let _data = data("tcp", lid);
        let conv = conv_by_id(P_TCP, lid).expect("listener conv");
        let waiter = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            let mut buf = [0u8; 64];
            read(&listen, &mut buf)
        });
        wait_parked(&conv.rendez);
        write(&listen_ctl, b"hangup").expect("hangup");
        assert_eq!(waiter.join().unwrap(), Err(EBADCTL), "blocked listen wakes on hangup");
        assert_eq!(conv.inner.ilock(&LockNode::new()).state, State::Closed);
        // No longer accepting, and the port can be announced again.
        let (refused_ctl, _rid) = clone("tcp");
        assert_eq!(write(&refused_ctl, b"connect 127.0.0.1!41011"), Err(ECONNREFUSED));
        let (again_ctl, _aid) = clone("tcp");
        write(&again_ctl, b"announce 0.0.0.0!41011").expect("re-announce after hangup");
    }

    #[test]
    fn udp_hangup_rejects_writes_and_delivery() {
        let (server_ctl, sid) = clone("udp");
        write(&server_ctl, b"announce 0.0.0.0!41012").expect("announce");
        let server = data("udp", sid);
        let (client_ctl, cid) = clone("udp");
        write(&client_ctl, b"connect 127.0.0.1!41012").expect("connect");
        let client = data("udp", cid);
        write(&client, b"before").expect("send before hangup");
        let mut buf = [0u8; 64];
        let n = read(&server, &mut buf).expect("recv") as usize;
        assert_eq!(&buf[..n], b"before");
        // Hang up the server: later datagrams are not delivered,
        // even though its ctl and data channels remain open.
        write(&server_ctl, b"hangup").expect("server hangup");
        write(&client, b"after").expect("send after peer hangup");
        let conv = conv_by_id(P_UDP, sid).expect("server conv");
        assert!(conv.inner.ilock(&LockNode::new()).dgrams.is_empty(), "closed conv takes nothing");
        assert_eq!(write(&server, b"reply"), Err(EBADCTL), "closed conv cannot send");
        // Hang up the client: its own writes are refused too.
        write(&client_ctl, b"hangup").expect("client hangup");
        assert_eq!(write(&client, b"more"), Err(EBADCTL));
    }

    #[test]
    fn conversation_dir_open_close_keeps_conversation() {
        let (ctl, id) = clone("tcp");
        for _ in 0..3 {
            let dir = open_name(&format!("#I/tcp/{id}"), OREAD, &Pgrp::new(), &crate::dev::root())
                .expect("open conversation dir");
            let mut buf = [0u8; 4096];
            let n = dir.dev().read(&dir, &mut buf, 0).expect("list conversation") as usize;
            assert!(n > 0);
            drop(dir);
        }
        // The ctl that allocated the conversation is still usable.
        let mut buf = [0u8; 64];
        let n = read(&ctl, &mut buf).expect("ctl id after dir open/close") as usize;
        assert_eq!(core::str::from_utf8(&buf[..n]).unwrap().trim(), format!("{id}"));
        write(&ctl, b"announce 0.0.0.0!41013").expect("announce after dir open/close");
    }

    #[test]
    fn loopback_alias_round_trip() {
        // TCP: connect to 127.0.0.2; the accepted call's local
        // address and the SYN-ACK source are the alias.
        let (listen_ctl, lid) = clone("tcp");
        write(&listen_ctl, b"announce 0.0.0.0!41014").expect("announce");
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        let (client_ctl, cid) = clone("tcp");
        write(&client_ctl, b"connect 127.0.0.2!41014").expect("connect alias");
        let client = data("tcp", cid);
        let mut buf = [0u8; 256];
        let n = read(&listen, &mut buf).expect("accept") as usize;
        let aid: u32 = core::str::from_utf8(&buf[..n]).unwrap().trim().parse().unwrap();
        let _accepted_ctl = open(&format!("#I/tcp/{aid}/ctl"));
        let accepted = data("tcp", aid);
        let local =
            open_name(&format!("#I/tcp/{aid}/local"), OREAD, &Pgrp::new(), &crate::dev::root())
                .expect("accepted local");
        let n = read(&local, &mut buf).expect("read local") as usize;
        assert_eq!(
            &buf[..n],
            b"127.0.0.2!41014
"
        );
        write(&client, b"ping").expect("client write");
        let n = read(&accepted, &mut buf).expect("server read") as usize;
        assert_eq!(&buf[..n], b"ping");
        write(&accepted, b"pong").expect("server write");
        let n = read(&client, &mut buf).expect("client read") as usize;
        assert_eq!(&buf[..n], b"pong");
        drop(client);
        drop(client_ctl);

        // UDP: headers carry the alias as laddr, and the reply
        // comes from the alias so the connected client accepts it.
        let (server_ctl, sid) = clone("udp");
        write(&server_ctl, b"announce 0.0.0.0!41015").expect("announce udp");
        write(&server_ctl, b"headers").expect("headers");
        let server = data("udp", sid);
        let (uclient_ctl, ucid) = clone("udp");
        write(&uclient_ctl, b"connect 127.0.0.2!41015").expect("connect udp alias");
        let uclient = data("udp", ucid);
        write(&uclient, b"query").expect("send");
        let n = read(&server, &mut buf).expect("recv") as usize;
        assert_eq!(&buf[UDP_HEADER..n], b"query");
        assert_eq!(&buf[28..32], &[127, 0, 0, 2], "laddr is the alias");
        assert_eq!(&buf[44..48], &[127, 0, 0, 2], "ifcaddr is the alias");
        let mut reply = [0u8; UDP_HEADER + 6];
        reply[..UDP_HEADER].copy_from_slice(&buf[..UDP_HEADER]);
        reply[UDP_HEADER..].copy_from_slice(b"answer");
        write(&server, &reply).expect("reply from alias");
        let n = read(&uclient, &mut buf).expect("client recv") as usize;
        assert_eq!(&buf[..n], b"answer");
    }

    #[test]
    fn udp_headers_forged_source_refused() {
        // Wildcard announce: a reply may source from any loopback
        // alias (the one it was sent to), but not from a forged
        // port, a non-loopback laddr, or to an external raddr.
        let (server_ctl, sid) = clone("udp");
        write(&server_ctl, b"announce 0.0.0.0!41016").expect("announce");
        write(&server_ctl, b"headers").expect("headers");
        let server = data("udp", sid);
        assert_eq!(IP.write_unit(&server), Some(UDP_HEADER + 65507));
        let (client_ctl, cid) = clone("udp");
        write(&client_ctl, b"connect 127.0.0.2!41016").expect("connect alias");
        let client = data("udp", cid);
        write(&client, b"query").expect("send");
        let mut buf = [0u8; 256];
        let n = read(&server, &mut buf).expect("recv") as usize;
        assert_eq!(&buf[UDP_HEADER..n], b"query");
        let header = buf[..UDP_HEADER].to_vec();
        assert_eq!(&header[28..32], &[127, 0, 0, 2], "laddr is the alias");
        let reply = |header: &[u8]| {
            let mut datagram = header.to_vec();
            datagram.extend_from_slice(b"answer");
            write(&server, &datagram)
        };
        // Forged lport: another conversation's source port.
        let mut forged = header.clone();
        forged[50..52].copy_from_slice(&41099u16.to_be_bytes());
        assert_eq!(reply(&forged), Err(EPERM), "forged lport");
        // Forged laddr: the external interface's address.
        let mut forged = header.clone();
        forged[28..32].copy_from_slice(&[10, 0, 2, 15]);
        assert_eq!(reply(&forged), Err(EPERM), "external laddr on wildcard");
        // External raddr: headers mode never transmits externally,
        // even to the configured peer's address.
        let mut forged = header.clone();
        forged[12..16].copy_from_slice(&[10, 0, 2, 2]);
        assert_eq!(reply(&forged), Err(ENOROUTE), "external raddr in headers mode");
        // The honest alias reply still round-trips, and nothing
        // forged was delivered ahead of it.
        assert_eq!(reply(&header).expect("alias reply"), (UDP_HEADER + 6) as u64);
        let n = read(&client, &mut buf).expect("client recv") as usize;
        assert_eq!(&buf[..n], b"answer");
        // Zero laddr/lport fall back to the bound endpoint.
        let mut zeroed = header.clone();
        zeroed[28..32].copy_from_slice(&[0, 0, 0, 0]);
        zeroed[50..52].copy_from_slice(&[0, 0]);
        // Source is then 127.0.0.1!41016, which the alias-connected
        // client does not accept; the write itself is permitted.
        assert!(reply(&zeroed).is_ok(), "zero laddr/lport permitted");
        drop(client);
        drop(client_ctl);

        // Explicit alias announce: laddr must be zero or that alias.
        let (server_ctl, sid) = clone("udp");
        write(&server_ctl, b"announce 127.0.0.2!41017").expect("announce alias");
        write(&server_ctl, b"headers").expect("headers");
        let server = data("udp", sid);
        let (client_ctl, cid) = clone("udp");
        write(&client_ctl, b"connect 127.0.0.2!41017").expect("connect alias");
        let client = data("udp", cid);
        write(&client, b"query").expect("send");
        let n = read(&server, &mut buf).expect("recv") as usize;
        assert_eq!(&buf[UDP_HEADER..n], b"query");
        let header = buf[..UDP_HEADER].to_vec();
        let reply = |header: &[u8]| {
            let mut datagram = header.to_vec();
            datagram.extend_from_slice(b"answer");
            write(&server, &datagram)
        };
        let mut forged = header.clone();
        forged[28..32].copy_from_slice(&[127, 0, 0, 3]);
        assert_eq!(reply(&forged), Err(EPERM), "other alias laddr on explicit announce");
        let mut forged = header.clone();
        forged[28..32].copy_from_slice(&[10, 0, 2, 15]);
        assert_eq!(reply(&forged), Err(EPERM), "external laddr on explicit announce");
        assert!(reply(&header).is_ok(), "own alias reply");
        let n = read(&client, &mut buf).expect("client recv") as usize;
        assert_eq!(&buf[..n], b"answer");
    }

    #[test]
    fn tcp_reset_after_data_is_error_not_eof() {
        let (listen_ctl, lid) = clone("tcp");
        write(&listen_ctl, b"announce 0.0.0.0!41018").expect("announce");
        let listen = open(&format!("#I/tcp/{lid}/listen"));
        let (client_ctl, cid) = clone("tcp");
        write(&client_ctl, b"connect 127.0.0.1!41018").expect("connect");
        let client = data("tcp", cid);
        let mut buf = [0u8; 256];
        let n = read(&listen, &mut buf).expect("accept") as usize;
        let aid: u32 = core::str::from_utf8(&buf[..n]).unwrap().trim().parse().unwrap();
        let accepted_ctl = open(&format!("#I/tcp/{aid}/ctl"));
        let accepted = data("tcp", aid);
        // A truncated response, then hangup (RST): the queued bytes
        // drain, then the read errors -- it must not return the
        // orderly EOF a complete HTTP response would end with.
        write(&accepted, b"partial").expect("partial response");
        write(&accepted_ctl, b"hangup").expect("hangup");
        let n = read(&client, &mut buf).expect("drain queued bytes") as usize;
        assert_eq!(&buf[..n], b"partial");
        assert_eq!(read(&client, &mut buf), Err(ECONNRESET), "reset before EOF");
        drop(client);
        drop(client_ctl);
    }

    #[test]
    fn late_accepted_child_reaped_after_listener_hangup() {
        // Both ways a listener can vanish mid-handshake: hangup
        // with its ctl still open, and its final channel closing
        // so reap removes it entirely.  Either way the late ACK
        // must refuse and remove the child, not orphan it.
        // Mode 2 is the data-fd variant: ctl closes while data
        // stays open (no hangup), then the final data close reaps
        // a listener still in Listen.
        for (port, mode) in [(41019u16, 0), (41020, 1), (41021, 2)] {
            let (listen_ctl, lid) = clone("tcp");
            write(&listen_ctl, format!("announce 0.0.0.0!{port}").as_bytes()).expect("announce");
            let listen_data = (mode == 2).then(|| data("tcp", lid));
            // A SYN spawns the accepted child in SynReceived; it is
            // in no pending queue until the handshake ACK lands.
            let client = Ep { ip: LOOPBACK, port: port + 1000 };
            let listener = Ep { ip: LOOPBACK, port };
            // A client conversation that takes the SYN-ACK but
            // never ACKs it (its snd_nxt does not match), so the
            // child stays in SynReceived instead of the SYN-ACK
            // drawing a RST from nowhere and closing it on the spot.
            let client_conv = alloc_conv(P_TCP);
            {
                let node = LockNode::new();
                let mut inner = client_conv.inner.ilock(&node);
                inner.state = State::SynSent;
                inner.local = Some(client);
                inner.remote = Some(listener);
                inner.snd_nxt = 999;
            }
            ip_input(&tcp_packet(client, listener, 100, 0, SYN, &[]));
            let child = {
                let node = LockNode::new();
                let stack = STACK.ilock(&node);
                stack
                    .convs
                    .iter()
                    .find(|c| {
                        c.proto == P_TCP && c.inner.ilock(&LockNode::new()).remote == Some(client)
                    })
                    .cloned()
                    .expect("accepted child")
            };
            let ack = child.inner.ilock(&LockNode::new()).snd_nxt;
            assert_eq!(child.inner.ilock(&LockNode::new()).refs, 0);
            assert_eq!(child.inner.ilock(&LockNode::new()).state, State::SynReceived);
            match mode {
                0 => {
                    write(&listen_ctl, b"hangup").expect("listener hangup");
                }
                1 => {
                    drop(listen_ctl);
                    assert!(conv_by_id(P_TCP, lid).is_none(), "listener reaped on final close");
                }
                _ => {
                    let listener_conv = conv_by_id(P_TCP, lid).expect("listener conv");
                    drop(listen_ctl);
                    assert_eq!(
                        listener_conv.inner.ilock(&LockNode::new()).state,
                        State::Listen,
                        "ctl close with data open does not hang up"
                    );
                    drop(listen_data);
                    assert!(conv_by_id(P_TCP, lid).is_none(), "listener reaped on data close");
                    assert_eq!(
                        listener_conv.inner.ilock(&LockNode::new()).state,
                        State::Closed,
                        "reap ends Listen atomically with the pending drain"
                    );
                }
            }
            ip_input(&tcp_packet(client, listener, 101, ack, ACK, &[]));
            // STACK first, then the child guard: never hold the
            // conversation lock while taking the stack lock.
            let removed = conv_by_id(P_TCP, child.id).is_none();
            let node = LockNode::new();
            let inner = child.inner.ilock(&node);
            assert!(
                removed,
                "orphan child removed (mode={mode}): state {:?} refs {} listener {:?}",
                inner.state, inner.refs, inner.listener
            );
            drop(inner);
            remove(&client_conv);
        }
    }
}
