//! Bounded Ethernet/ARP/IPv4/UDP framing for the native IP stack.
//! No host sockets or kernel name resolution. The borrowed packet
//! views are independent of NIC DMA, queues and the /net file layer.
//! IPv4 options and fragmentation are deliberately not accepted yet.

use core::net::Ipv4Addr;

pub type Mac = [u8; 6];
pub const BROADCAST: Mac = [0xff; 6];
pub const MTU: usize = 1500;
pub const ETHER_HEADER: usize = 14;
pub const MAX_FRAME: usize = ETHER_HEADER + MTU;
const ETH_ARP: u16 = 0x0806;
const ETH_IP: u16 = 0x0800;
const IP_HEADER: usize = 20;
const UDP_HEADER: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireError {
    Length,
    Type,
    Malformed,
    Checksum,
}

fn be16(b: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([b[offset], b[offset + 1]])
}

fn header(frame: &mut [u8], source: Mac, target: Mac, kind: u16) {
    frame[..6].copy_from_slice(&target);
    frame[6..12].copy_from_slice(&source);
    frame[12..14].copy_from_slice(&kind.to_be_bytes());
}

/// RFC 826 Ethernet/IPv4 ARP request, padded to the Ethernet minimum.
pub fn arp_request(source: Mac, own: Ipv4Addr, target: Ipv4Addr, frame: &mut [u8; 60]) {
    frame.fill(0);
    header(frame, source, BROADCAST, ETH_ARP);
    let a = &mut frame[ETHER_HEADER..];
    a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
    a[8..14].copy_from_slice(&source);
    a[14..18].copy_from_slice(&own.octets());
    a[24..28].copy_from_slice(&target.octets());
}

/// Accept only a matching solicited ARP reply, not gratuitous or
/// unrelated addresses. A real link peer remains unauthenticated.
pub fn arp_reply(
    frame: &[u8],
    own_mac: Mac,
    own_ip: Ipv4Addr,
    peer_ip: Ipv4Addr,
) -> Result<Mac, WireError> {
    if frame.len() < ETHER_HEADER + 28 {
        return Err(WireError::Length);
    }
    if be16(frame, 12) != ETH_ARP {
        return Err(WireError::Type);
    }
    let a = &frame[ETHER_HEADER..];
    if a[..8] != [0, 1, 8, 0, 6, 4, 0, 2]
        || a[14..18] != peer_ip.octets()
        || a[18..24] != own_mac
        || a[24..28] != own_ip.octets()
        || frame[..6] != own_mac
        || frame[6..12] != a[8..14]
    {
        return Err(WireError::Malformed);
    }
    let mac: Mac = a[8..14].try_into().expect("ARP header is checked");
    if mac == [0; 6] || mac[0] & 1 != 0 {
        return Err(WireError::Malformed);
    }
    Ok(mac)
}

/// Wrap an already-encoded IPv4 datagram in an Ethernet frame, including
/// minimum Ethernet padding. The network layer owns transport encoding.
pub fn ipv4_frame(
    source: Mac,
    target: Mac,
    packet: &[u8],
    out: &mut [u8],
) -> Result<usize, WireError> {
    let ip = checked_ipv4(packet)?;
    if ip.len() != packet.len() {
        return Err(WireError::Length);
    }
    let len = (ETHER_HEADER + ip.len()).max(60);
    if out.len() < len {
        return Err(WireError::Length);
    }
    out[..len].fill(0);
    header(out, source, target, ETH_IP);
    out[ETHER_HEADER..ETHER_HEADER + ip.len()].copy_from_slice(ip);
    Ok(len)
}

/// Unwrap a frame for this exact link peer. The caller verifies transport
/// checksums and demultiplexes the borrowed IPv4 datagram.
pub fn ipv4_payload(frame: &[u8], local: Mac, peer: Mac) -> Result<&[u8], WireError> {
    if frame.len() < ETHER_HEADER || frame.len() > MAX_FRAME {
        return Err(WireError::Length);
    }
    if be16(frame, 12) != ETH_IP {
        return Err(WireError::Type);
    }
    if frame[..6] != local || frame[6..12] != peer {
        return Err(WireError::Malformed);
    }
    checked_ipv4(&frame[ETHER_HEADER..])
}

fn checked_ipv4(packet: &[u8]) -> Result<&[u8], WireError> {
    if packet.len() < IP_HEADER {
        return Err(WireError::Length);
    }
    if packet[0] != 0x45 || packet[8] == 0 || be16(packet, 6) & 0xbfff != 0 {
        return Err(WireError::Malformed);
    }
    let n = usize::from(be16(packet, 2));
    if !(IP_HEADER..=MTU).contains(&n) || n > packet.len() {
        return Err(WireError::Length);
    }
    if checksum(&[&packet[..IP_HEADER]]) != 0 {
        return Err(WireError::Checksum);
    }
    Ok(&packet[..n])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Endpoint {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub port: u16,
}

/// 16-bit one's-complement sum (RFC 1071). Inputs before the last must
/// have even lengths; pseudo/IP headers always do.
fn checksum(chunks: &[&[u8]]) -> u16 {
    let mut sum = 0u32;
    for chunk in chunks {
        for bytes in chunk.chunks(2) {
            sum += u32::from(u16::from_be_bytes([bytes[0], *bytes.get(1).unwrap_or(&0)]));
        }
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn pseudo(source: Ipv4Addr, destination: Ipv4Addr, length: u16) -> [u8; 12] {
    let mut p = [0; 12];
    p[..4].copy_from_slice(&source.octets());
    p[4..8].copy_from_slice(&destination.octets());
    p[9] = 17;
    p[10..12].copy_from_slice(&length.to_be_bytes());
    p
}

/// Encode one complete IPv4 UDP frame; return actual Ethernet byte
/// count (excluding FCS). A too-large datagram is not fragmented.
pub fn udp_frame(
    source: Endpoint,
    target: Endpoint,
    id: u16,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, WireError> {
    let udp_len = UDP_HEADER.checked_add(payload.len()).ok_or(WireError::Length)?;
    let ip_len = IP_HEADER.checked_add(udp_len).ok_or(WireError::Length)?;
    let frame_len = (ETHER_HEADER + ip_len).max(60);
    if ip_len > MTU || out.len() < frame_len || source.port == 0 || target.port == 0 {
        return Err(WireError::Length);
    }
    out[..frame_len].fill(0);
    header(out, source.mac, target.mac, ETH_IP);
    let ip = &mut out[ETHER_HEADER..ETHER_HEADER + ip_len];
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[4..6].copy_from_slice(&id.to_be_bytes());
    ip[6] = 0x40; // don't fragment
    ip[8] = 64;
    ip[9] = 17;
    ip[12..16].copy_from_slice(&source.ip.octets());
    ip[16..20].copy_from_slice(&target.ip.octets());
    let sum = checksum(&[&ip[..IP_HEADER]]);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    let udp = &mut ip[IP_HEADER..];
    udp[..2].copy_from_slice(&source.port.to_be_bytes());
    udp[2..4].copy_from_slice(&target.port.to_be_bytes());
    udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    udp[8..].copy_from_slice(payload);
    let p = pseudo(source.ip, target.ip, udp_len as u16);
    let sum = checksum(&[&p, udp]);
    // A computed zero is transmitted as all ones; 0 means absent in IPv4.
    udp[6..8].copy_from_slice(&(if sum == 0 { 0xffff } else { sum }).to_be_bytes());
    Ok(frame_len)
}

#[derive(Debug, Eq, PartialEq)]
pub struct Datagram<'a> {
    pub source: Endpoint,
    pub target: Endpoint,
    pub payload: &'a [u8],
}

/// Validate lengths, no fragmentation, header checksum and UDP checksum
/// before exposing a borrowed payload. Ethernet padding is not UDP data.
pub fn parse_udp(frame: &[u8]) -> Result<Datagram<'_>, WireError> {
    if frame.len() < ETHER_HEADER + IP_HEADER + UDP_HEADER {
        return Err(WireError::Length);
    }
    if be16(frame, 12) != ETH_IP {
        return Err(WireError::Type);
    }
    let ip = &frame[ETHER_HEADER..];
    if ip[0] != 0x45 || ip[9] != 17 || ip[8] == 0 || be16(ip, 6) & 0xbfff != 0 {
        return Err(WireError::Malformed);
    }
    let size = usize::from(be16(ip, 2));
    if !(IP_HEADER + UDP_HEADER..=MTU).contains(&size) || size > ip.len() {
        return Err(WireError::Length);
    }
    if checksum(&[&ip[..IP_HEADER]]) != 0 {
        return Err(WireError::Checksum);
    }
    let udp = &ip[IP_HEADER..size];
    let udp_len = usize::from(be16(udp, 4));
    if udp_len != udp.len() || be16(udp, 0) == 0 || be16(udp, 2) == 0 {
        return Err(WireError::Malformed);
    }
    let source_ip = Ipv4Addr::new(ip[12], ip[13], ip[14], ip[15]);
    let target_ip = Ipv4Addr::new(ip[16], ip[17], ip[18], ip[19]);
    let p = pseudo(source_ip, target_ip, udp_len as u16);
    if be16(udp, 6) != 0 && checksum(&[&p, udp]) != 0 {
        return Err(WireError::Checksum);
    }
    Ok(Datagram {
        source: Endpoint {
            mac: frame[6..12].try_into().expect("ethernet header"),
            ip: source_ip,
            port: be16(udp, 0),
        },
        target: Endpoint {
            mac: frame[..6].try_into().expect("ethernet header"),
            ip: target_ip,
            port: be16(udp, 2),
        },
        payload: &udp[UDP_HEADER..],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const SRC: Endpoint =
        Endpoint { mac: [2, 0, 0, 0, 0, 1], ip: Ipv4Addr::new(10, 0, 2, 15), port: 40000 };
    const DST: Endpoint =
        Endpoint { mac: [2, 0, 0, 0, 0, 2], ip: Ipv4Addr::new(10, 0, 2, 2), port: 15353 };

    #[test]
    fn native_ipv4_frame_roundtrip_and_validation() {
        let mut raw = [0; MAX_FRAME];
        let n = udp_frame(SRC, DST, 1, b"native", &mut raw).unwrap();
        let packet = ipv4_payload(&raw[..n], DST.mac, SRC.mac).unwrap();
        let mut out = [0; MAX_FRAME];
        let m = ipv4_frame(SRC.mac, DST.mac, packet, &mut out).unwrap();
        assert_eq!(&out[..m], &raw[..n]);
        assert_eq!(parse_udp(&out[..m]).unwrap().payload, b"native");
        assert_eq!(ipv4_payload(&out[..m], SRC.mac, DST.mac), Err(WireError::Malformed));
        out[ETHER_HEADER + 8] ^= 1;
        assert_eq!(ipv4_payload(&out[..m], DST.mac, SRC.mac), Err(WireError::Checksum));
        assert!(ipv4_frame(SRC.mac, DST.mac, &packet[..packet.len() - 1], &mut out).is_err());
    }

    #[test]
    fn arp_solicitation_and_matching_reply() {
        let mut frame = [0; 60];
        arp_request(SRC.mac, SRC.ip, DST.ip, &mut frame);
        assert_eq!(&frame[..14], &[255, 255, 255, 255, 255, 255, 2, 0, 0, 0, 0, 1, 8, 6]);
        assert_eq!(&frame[14..22], &[0, 1, 8, 0, 6, 4, 0, 1]);
        header(&mut frame, DST.mac, SRC.mac, ETH_ARP);
        let arp = &mut frame[14..];
        arp[7] = 2;
        arp[8..14].copy_from_slice(&DST.mac);
        arp[14..18].copy_from_slice(&DST.ip.octets());
        arp[18..24].copy_from_slice(&SRC.mac);
        arp[24..28].copy_from_slice(&SRC.ip.octets());
        assert_eq!(arp_reply(&frame, SRC.mac, SRC.ip, DST.ip), Ok(DST.mac));
        frame[31] ^= 1;
        assert_eq!(arp_reply(&frame, SRC.mac, SRC.ip, DST.ip), Err(WireError::Malformed));
        assert!(arp_reply(&frame[..40], SRC.mac, SRC.ip, DST.ip).is_err());
    }

    #[test]
    fn udp_roundtrip_and_padding() {
        let mut frame = [0; MAX_FRAME];
        let n = udp_frame(SRC, DST, 3, b"odd", &mut frame).unwrap();
        assert_eq!(n, 60);
        assert_eq!(
            parse_udp(&frame[..n]).unwrap(),
            Datagram { source: SRC, target: DST, payload: b"odd" }
        );
        assert_eq!(be16(&frame, 16), 31);
        frame[42] ^= 1;
        assert_eq!(parse_udp(&frame[..n]), Err(WireError::Checksum));
        frame[42] ^= 1;
        frame[24] ^= 1;
        assert_eq!(parse_udp(&frame[..n]), Err(WireError::Checksum));
        assert_eq!(parse_udp(&frame[..41]), Err(WireError::Length));
    }

    #[test]
    fn rejects_fragments_and_oversize() {
        let mut frame = [0; MAX_FRAME];
        assert_eq!(udp_frame(SRC, DST, 0, &[0; MTU], &mut frame), Err(WireError::Length));
        let n = udp_frame(SRC, DST, 0, &[0; MTU - IP_HEADER - UDP_HEADER], &mut frame).unwrap();
        assert_eq!(n, MAX_FRAME);
        assert_eq!(parse_udp(&frame).unwrap().payload.len(), MTU - IP_HEADER - UDP_HEADER);
        frame[20] = 0x20;
        assert_eq!(parse_udp(&frame), Err(WireError::Malformed));
    }
}
