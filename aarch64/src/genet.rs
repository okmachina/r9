//! BCM2711 GENET Ethernet, polled single-ring DMA transport. Register
//! layout/ring indexing comes from the Plan 9 GENET driver (Miller port
//! of 9front, ethergenet.c) and the QEMU 11.2 bcm2838_genet model.
//! r9's device memory/page APIs replace Plan 9 Block, Ether, and Rendez.
//! The QEMU model uses a 64-byte TX status prefix and a 64+2-byte RX
//! status/alignment prefix; enable those modes explicitly. Hardware
//! PHY/interrupt support and full /net are follow-ups.

use crate::{deviceutil, io, vm::PageSize};
use core::net::Ipv4Addr;
use core::ptr::{read_volatile, write_volatile};
use core::time::Duration;
use port::mcslock::{Lock, LockNode};
use port::mem::{PhysRange, VirtRange};
use port::netwire::{self, Endpoint, MAX_FRAME, Mac};

const GENET_PA: u64 = 0xfd58_0000;
const GENET_LEN: usize = 0x10000;
const SYS_REV: usize = 0;
const UMAC_CMD: usize = 0x808;
const UMAC_MAC0: usize = 0x80c;
const UMAC_MAC1: usize = 0x810;
const UMAC_MAX_FRAME: usize = 0x814;
const UMAC_TX_FLUSH: usize = 0xb34;
const RBUF_CTRL: usize = 0x300;
const TBUF_CTRL: usize = 0x600;
const INTRL0: usize = 0x200;
const INTRL1: usize = 0x240;
const INTR_CLEAR: usize = 0x08;
const INTR_MASK_SET: usize = 0x10;
const RDMA: usize = 0x2000;
const TDMA: usize = 0x4000;
const DESC_BYTES: usize = 12;
const TOTAL_DESCS: usize = 256;
const RING_BYTES: usize = 0x40;
const RING16: usize = 16;
const RX_RING: usize = RDMA + TOTAL_DESCS * DESC_BYTES + RING16 * RING_BYTES;
const TX_RING: usize = TDMA + TOTAL_DESCS * DESC_BYTES + RING16 * RING_BYTES;
const RING_CFG: usize = 0x40;
const DMA_CTRL: usize = 0x44;
const DMA_STATUS: usize = 0x48;
const DMA_BURST: usize = 0x4c;
const RING_ENABLE: u32 = 1 << RING16;
const DMA_ENABLE: u32 = (RING_ENABLE << 1) | 1;
const RX_PROD: usize = 0x08;
const RX_CONS: usize = 0x0c;
const TX_CONS: usize = 0x08;
const TX_PROD: usize = 0x0c;
const RING_SIZE: usize = 0x10;
const RING_START: usize = 0x14;
const RING_END: usize = 0x1c;
const RING_THRESH: usize = 0x24;
const RING_PTR2: usize = 0x2c;
const RING_N: usize = 8;
const DMA_BUF: usize = 2048;
const STATUS: usize = 64;
const RX_OFFSET: usize = STATUS + 2;
const DESC_SOP_EOP: u32 = (1 << 13) | (1 << 14);
const RX_ERRORS: u32 = 0x1f;
const LENGTH_MASK: u32 = 0xfff;
const WAIT: Duration = Duration::from_secs(3);
const OWN: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
const PEER: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

struct Link {
    nic: Genet,
    gateway: Mac,
}
static LINK: Lock<Option<Link>> = Lock::new("genet link", None);

/// The DMA page is mapped Device (uncached). It is intentionally
/// reserved for the lifetime of the controller, not reclaimed while
/// its address can reside in hardware descriptors.
struct DmaPage {
    va: VirtRange,
    pa: PhysRange,
}
impl DmaPage {
    fn new() -> Self {
        let (va, pa) =
            deviceutil::alloc_device_page("genet DMA", PageSize::Page4K).expect("GENET DMA page");
        Self { va, pa }
    }
    fn clear(&self, bytes: usize) {
        assert!(bytes <= self.va.size());
        for i in 0..bytes {
            // SAFETY: this DMA mapping is owned by the driver; the device
            // has not been handed the TX descriptor yet.
            unsafe { write_volatile((self.va.start + i) as *mut u8, 0) };
        }
    }
    fn write(&self, off: usize, bytes: &[u8]) {
        assert!(off + bytes.len() <= self.va.size());
        for (i, b) in bytes.iter().enumerate() {
            // SAFETY: bounds checked; TX page is free until publishing.
            unsafe { write_volatile((self.va.start + off + i) as *mut u8, *b) };
        }
    }
    fn read(&self, off: usize, bytes: &mut [u8]) {
        assert!(off + bytes.len() <= self.va.size());
        for (i, b) in bytes.iter_mut().enumerate() {
            // SAFETY: bounds checked, producer index published by DMA.
            *b = unsafe { read_volatile((self.va.start + off + i) as *const u8) };
        }
    }
}

/// Raw link controller, exclusive ownership; a single outstanding TX and
/// a bounded circular RX ring. Polling is sufficient for the initial
/// deterministic network lane and keeps IRQ scheduling out of this slice.
struct Genet {
    regs: VirtRange,
    rx: [DmaPage; RING_N],
    tx: DmaPage,
    rx_cons: u16,
    tx_prod: u16,
    mac: Mac,
}

fn barrier() {
    // SAFETY: memory barrier; orders descriptor, buffer, engine registers.
    unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
}

fn deadline() -> u64 {
    let now = port::clock::now().expect("GENET needs clock");
    let hz = port::clock::frequency().expect("GENET needs clock frequency");
    now.saturating_add(port::clock::to_counts(WAIT, hz))
}

fn until(mut ready: impl FnMut() -> bool) -> bool {
    let end = deadline();
    while !ready() {
        if port::clock::now().expect("clock") >= end {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

impl Genet {
    fn reg(&self, offset: usize) -> u32 {
        io::read_reg(&self.regs, offset)
    }
    fn set(&self, offset: usize, value: u32) {
        io::write_reg(&self.regs, offset, value)
    }

    fn init() -> Self {
        let regs = deviceutil::map_device_register(
            "GENET",
            PhysRange::with_len(GENET_PA, GENET_LEN),
            PageSize::Page4K,
        )
        .expect("map GENET registers");
        let rev = io::read_reg(&regs, SYS_REV);
        assert!((rev >> 24) & 15 >= 5, "GENET revision {rev:#x}; network smoke requires QEMU 11.2");
        let mut dev = Self {
            regs,
            rx: core::array::from_fn(|_| DmaPage::new()),
            tx: DmaPage::new(),
            rx_cons: 0,
            tx_prod: 0,
            mac: [0; 6],
        };
        dev.set(UMAC_CMD, 1 << 13); // reset before descriptors
        dev.set(UMAC_CMD, 0);
        for intr in [INTRL0, INTRL1] {
            dev.set(intr + INTR_MASK_SET, u32::MAX);
            dev.set(intr + INTR_CLEAR, u32::MAX);
        }
        let mac0 = dev.reg(UMAC_MAC0).to_be_bytes();
        let mac1 = dev.reg(UMAC_MAC1).to_be_bytes();
        dev.mac = [mac0[0], mac0[1], mac0[2], mac0[3], mac1[2], mac1[3]];
        assert!(dev.mac != [0; 6] && dev.mac[0] & 1 == 0, "bad GENET MAC");
        dev.set(UMAC_MAX_FRAME, 1536);
        dev.set(TBUF_CTRL, 1); // TX status block enabled
        dev.set(RBUF_CTRL, 3); // RX status block + two byte alignment
        for base in [RX_RING, TX_RING] {
            dev.set(base + DMA_CTRL, 0);
            dev.set(base + RING_CFG, 0);
            dev.set(base + DMA_BURST, 8);
            dev.set(base, 0);
            dev.set(base + 4, 0);
            dev.set(base + 8, 0);
            dev.set(base + 12, 0);
            dev.set(base + RING_START, 0);
            dev.set(base + RING_START + 4, 0);
            dev.set(base + RING_END, (RING_N * 3 - 1) as u32);
            dev.set(base + RING_END + 4, 0);
            dev.set(base + RING_PTR2, 0);
            dev.set(base + RING_PTR2 + 4, 0);
            dev.set(base + RING_SIZE, ((RING_N as u32) << 16) | DMA_BUF as u32);
            dev.set(base + RING_THRESH, 1);
        }
        assert!(
            until(|| [RX_RING, TX_RING].iter().all(|r| dev.reg(r + DMA_STATUS) & 1 != 0)),
            "GENET DMA didn't stop"
        );
        for i in 0..RING_N {
            dev.descriptor(RDMA, i, &dev.rx[i], 0);
            dev.descriptor(TDMA, i, &dev.tx, 0);
        }
        barrier();
        for base in [RX_RING, TX_RING] {
            dev.set(base + RING_CFG, RING_ENABLE);
            dev.set(base + DMA_CTRL, DMA_ENABLE);
        }
        // 1000 Mbps, promiscuous RX (software checks destination), RX/TX.
        dev.set(UMAC_CMD, (2 << 2) | (1 << 4) | 3);
        assert!(
            until(|| [RX_RING, TX_RING].iter().all(|r| dev.reg(r + DMA_STATUS) & 1 == 0)),
            "GENET DMA didn't start"
        );
        dev
    }

    fn descriptor(&self, ring: usize, index: usize, buffer: &DmaPage, status: u32) {
        let off = ring + index * DESC_BYTES;
        let pa = buffer.pa.start.addr();
        self.set(off + 4, pa as u32);
        self.set(off + 8, (pa >> 32) as u32);
        self.set(off, status);
    }

    fn send(&mut self, bytes: &[u8]) -> bool {
        if !(60..=MAX_FRAME).contains(&bytes.len()) {
            return false;
        }
        if !until(|| self.reg(TX_RING + TX_CONS) as u16 == self.tx_prod) {
            return false;
        }
        let slot = usize::from(self.tx_prod) % RING_N;
        self.tx.clear(STATUS);
        self.tx.write(STATUS, bytes);
        self.descriptor(
            TDMA,
            slot,
            &self.tx,
            (((STATUS + bytes.len()) as u32) << 16) | DESC_SOP_EOP | 0x1fc0,
        );
        barrier();
        self.tx_prod = self.tx_prod.wrapping_add(1);
        self.set(TX_RING + TX_PROD, u32::from(self.tx_prod));
        let done = until(|| self.reg(TX_RING + TX_CONS) as u16 == self.tx_prod);
        self.set(INTRL0 + INTR_CLEAR, 1 << 16);
        done
    }

    fn poll_receive(&mut self, buf: &mut [u8]) -> Option<usize> {
        let prod = self.reg(RX_RING + RX_PROD) as u16;
        if prod == self.rx_cons {
            return None;
        }
        barrier();
        let slot = usize::from(self.rx_cons) % RING_N;
        let status = self.reg(RDMA + slot * DESC_BYTES);
        let length = ((status >> 16) & LENGTH_MASK) as usize;
        let n = length.saturating_sub(RX_OFFSET);
        let valid = status & (DESC_SOP_EOP | RX_ERRORS) == DESC_SOP_EOP
            && (RX_OFFSET + 14..=DMA_BUF).contains(&length)
            && n <= buf.len();
        if valid {
            self.rx[slot].read(RX_OFFSET, &mut buf[..n]);
        }
        self.descriptor(RDMA, slot, &self.rx[slot], 0);
        barrier();
        self.rx_cons = self.rx_cons.wrapping_add(1);
        self.set(RX_RING + RX_CONS, u32::from(self.rx_cons));
        self.set(INTRL0 + INTR_CLEAR, 1 << 13);
        valid.then_some(n)
    }

    fn stop(&self) {
        self.set(UMAC_CMD, 0);
        for base in [RX_RING, TX_RING] {
            self.set(base + DMA_CTRL, 0);
        }
        self.set(UMAC_TX_FLUSH, 1);
        barrier();
        self.set(UMAC_TX_FLUSH, 0);
        assert!(
            until(|| [RX_RING, TX_RING].iter().all(|r| self.reg(r + DMA_STATUS) & 1 != 0)),
            "GENET DMA didn't stop"
        );
        // Keep boot-lifetime DMA buffers reserved; do not reuse physical
        // addresses until complete controller shutdown is implemented.
    }
}

/// The transport callbacks wrap already-encoded IP packets. Do not call
/// devip or sleep while holding the controller lock.
fn transmit(packet: &[u8]) -> port::Result<()> {
    let mut frame = [0; MAX_FRAME];
    let node = LockNode::new();
    let mut link = LINK.ilock(&node);
    let link = link.as_mut().ok_or(port::error::ENOROUTE)?;
    let n = netwire::ipv4_frame(link.nic.mac, link.gateway, packet, &mut frame)
        .map_err(|_| port::error::ETOOBIG)?;
    if link.nic.send(&frame[..n]) { Ok(()) } else { Err("network transmit timed out") }
}

fn receive(packet: &mut [u8]) -> Option<usize> {
    let mut frame = [0; MAX_FRAME];
    let node = LockNode::new();
    let mut link = LINK.ilock(&node);
    let link = link.as_mut()?;
    let n = link.nic.poll_receive(&mut frame)?;
    let ip = netwire::ipv4_payload(&frame[..n], link.nic.mac, link.gateway).ok()?;
    packet.get_mut(..ip.len())?.copy_from_slice(ip);
    Some(ip.len())
}

fn pause() {
    let r = port::dat::Rendez::new();
    port::proc::tsleep::<crate::proc::Aarch64>(&r, || false, Duration::from_millis(1));
}

/// Stop DMA only after the guest's user programs finish.
pub fn shutdown() {
    let node = LockNode::new();
    if let Some(link) = LINK.ilock(&node).take() {
        link.nic.stop();
    }
}

/// Exercise actual Ethernet packets through QEMU's NIC, not an in-guest
/// fake. ARP resolves SLIRP's gateway, then UDP sends/receives a fixture
/// payload on the external host peer. Repeat across ring wrap.
pub fn smoke() {
    let mut nic = Genet::init();
    let own = OWN;
    let peer = PEER;
    let mut tx = [0; MAX_FRAME];
    let mut rx = [0; MAX_FRAME];
    let mut request = [0; 60];
    netwire::arp_request(nic.mac, own, peer, &mut request);
    assert!(nic.send(&request), "GENET ARP TX timeout");
    let mut gateway = None;
    assert!(
        until(|| {
            if let Some(n) = nic.poll_receive(&mut rx) {
                gateway = netwire::arp_reply(&rx[..n], nic.mac, own, peer).ok();
            }
            gateway.is_some()
        }),
        "GENET ARP RX timeout"
    );
    let gateway = gateway.expect("ARP match");
    let src = Endpoint { mac: nic.mac, ip: own, port: 40000 };
    let dst = Endpoint { mac: gateway, ip: peer, port: 15353 };
    for seq in 0..(RING_N + 2) as u16 {
        let payload = [b'r', b'9', seq as u8];
        let n = netwire::udp_frame(src, dst, seq, &payload, &mut tx).expect("UDP encode");
        assert!(nic.send(&tx[..n]), "GENET UDP TX timeout");
        assert!(
            until(|| {
                nic.poll_receive(&mut rx).is_some_and(|n| {
                    netwire::parse_udp(&rx[..n]).is_ok_and(|d| {
                        d.source == dst && d.target == src && d.payload == [b'o', b'k', seq as u8]
                    })
                })
            }),
            "GENET UDP RX timeout seq {seq}"
        );
    }
    port::println!("genet udp peer smoke: ok");
    // Preserve the proven ARP mapping and controller for native /net.
    *LINK.ilock(&LockNode::new()) = Some(Link { nic, gateway });
    port::devip::install_external(port::devip::ExternalMedium {
        local: own,
        peer,
        transmit,
        receive,
        pause,
    });
}
