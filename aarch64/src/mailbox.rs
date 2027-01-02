use core::ptr::NonNull;

use crate::deviceutil::{self, map_device_register};
use crate::io::{read_reg, write_reg};
use crate::vm;
use port::Result;
use port::fdt::DeviceTree;
use port::mcslock::{Lock, LockNode};
use port::mem::{PhysAddr, PhysRange, VirtRange};

#[cfg(not(test))]
use port::println;

const MBOX_READ: usize = 0x00;
const MBOX_STATUS: usize = 0x18;
const MBOX_WRITE: usize = 0x20;

const MBOX_FULL: u32 = 0x8000_0000;
const MBOX_EMPTY: u32 = 0x4000_0000;

/// Upper bound on polling iterations for any single mailbox wait.
const MBOX_MAX_SPINS: usize = 10_000_000;

static MAILBOX: Lock<Option<Mailbox>> = Lock::new("mailbox", None);

/// Mailbox init.  Mainly initialises a lock to ensure only one mailbox request
/// can be made at a time.
pub fn init(dt: &DeviceTree) {
    match Mailbox::new(dt) {
        Ok(mbox) => {
            let node = LockNode::new();
            let mut mailbox = MAILBOX.lock(&node);
            *mailbox = Some(mbox);
        }
        Err(msg) => {
            println!("can't initialise mailbox: {:?}", msg);
        }
    }
}

/// https://developer.arm.com/documentation/ddi0306/b/CHDGHAIG
/// https://github.com/raspberrypi/firmware/wiki/Mailbox-property-interface
struct Mailbox {
    mbox_virtrange: VirtRange,
    req_buf_virtrange: VirtRange,
    req_buf_physrange: PhysRange,
}

impl Mailbox {
    fn new(dt: &DeviceTree) -> Result<Self> {
        // Allocate a page of device memory for the mailbox request/response buffer
        // TODO Split this into multiple buffers to allow parallel requests.
        let (req_buf_virtrange, req_buf_physrange) =
            deviceutil::alloc_device_page("mailboxbuf", vm::PageSize::Page4K)?;

        let mbox_physrange = Self::find_mbox_physrange(dt)?;
        let mbox = match map_device_register("mailbox", mbox_physrange, vm::PageSize::Page4K) {
            Ok(mbox_virtrange) => {
                Ok(Mailbox { mbox_virtrange, req_buf_virtrange, req_buf_physrange })
            }
            Err(msg) => {
                println!("can't map mailbox {:?}", msg);
                Err("can't create mailbox")
            }
        }?;

        Ok(mbox)
    }

    /// Get the physical range required for this device
    fn find_mbox_physrange(dt: &DeviceTree) -> Result<PhysRange> {
        dt.find_compatible("brcm,bcm2835-mbox")
            .next()
            .and_then(|uart| dt.property_translated_reg_iter(uart).next())
            .and_then(|reg| reg.regblock())
            .map(|reg| PhysRange::from(&reg))
            .ok_or("can't find mbox")
    }

    /// Submit the request buffer and wait for the matching response.  Every
    /// wait is bounded so a dead or wedged VideoCore produces an error rather
    /// than a silent hang.
    fn request(&self) -> Result<()> {
        // Read status register until full flag not set
        spin_while(|| (read_reg(&self.mbox_virtrange, MBOX_STATUS) & MBOX_FULL) != 0)?;

        // Write the request address combined with the channel to the write register
        let channel = ChannelId::ArmToVc as u32;
        let uart_mbox_u32 = self.req_buf_physrange.start.addr() as u32;
        let r = (uart_mbox_u32 & !0xF) | channel;
        write_reg(&self.mbox_virtrange, MBOX_WRITE, r);

        // Wait for response; responses to other requests are discarded.
        for _ in 0..MBOX_MAX_SPINS {
            spin_while(|| (read_reg(&self.mbox_virtrange, MBOX_STATUS) & MBOX_EMPTY) != 0)?;
            if read_reg(&self.mbox_virtrange, MBOX_READ) == r {
                return Ok(());
            }
        }
        Err("mailbox response not received")
    }
}

/// Spin while `busy` holds, giving up after `MBOX_MAX_SPINS` iterations.
fn spin_while(mut busy: impl FnMut() -> bool) -> Result<()> {
    for _ in 0..MBOX_MAX_SPINS {
        if !busy() {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("mailbox request timed out")
}

#[repr(u8)]
enum ChannelId {
    ArmToVc = 8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Request<T> {
    size: u32, // size in bytes
    code: u32, // request code (0)
    tags: T,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Response<T> {
    size: u32, // size in bytes
    code: u32, // response code
    tags: T,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Tag<T> {
    tag_id0: TagId,
    tag_buffer_size0: u32,
    tag_code0: u32,
    body: T,
    end_tag: u32,
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
union Message<T: Copy, U: Copy> {
    request: Request<T>,
    response: Response<U>,
}

type MessageWithTags<T, U> = Message<Tag<T>, Tag<U>>;

fn request<T, U>(code: u32, tags: &Tag<T>) -> U
where
    T: Copy,
    U: Copy,
{
    let size = size_of::<Message<T, U>>() as u32;
    let node = LockNode::new();
    MAILBOX
        .lock(&node)
        .as_mut()
        .map(|mb| {
            let msg = unsafe {
                let page_va_ptr = mb.req_buf_virtrange.start as u64 as *mut MessageWithTags<T, U>;
                core::intrinsics::volatile_set_memory(page_va_ptr, 0, 1);
                let msg = NonNull::new_unchecked(page_va_ptr).as_mut();
                msg.request.size = size;
                msg.request.code = code;
                msg.request.tags = *tags;
                msg
            };

            mb.request().expect("mailbox request failed");
            unsafe { msg.response.tags.body }
        })
        .expect("mailbox not initialised")
}

// https://github.com/raspberrypi/firmware/wiki/Mailbox-property-interface#tags-arm-to-vc
#[repr(u32)]
#[derive(Debug, Clone, Copy)]
enum TagId {
    GetFirmwareRevision = 0x0000_0001,
    GetBoardModel = 0x0001_0001,
    GetBoardRevision = 0x0001_0002,
    GetBoardMacAddress = 0x0001_0003,
    GetBoardSerial = 0x0001_0004,
    GetArmMemory = 0x0001_0005,
    GetVcMemory = 0x0001_0006,
    SetClockRate = 0x0003_8002,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct SetClockRateRequest {
    clock_id: u32,
    rate_hz: u32,
    skip_setting_turbo: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct SetClockRateResponse {
    clock_id: u32,
    rate_hz: u32,
}

#[expect(dead_code)]
pub fn set_clock_rate(clock_id: u32, rate_hz: u32, skip_setting_turbo: u32) {
    let tags = Tag::<SetClockRateRequest> {
        tag_id0: TagId::SetClockRate,
        tag_buffer_size0: 12,
        tag_code0: 0,
        body: SetClockRateRequest { clock_id, rate_hz, skip_setting_turbo },
        end_tag: 0,
    };
    let _: SetClockRateResponse = request(0, &tags);
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct EmptyRequest {}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MemoryResponse {
    base_addr: u32,
    size: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[expect(dead_code)]
pub struct MemoryInfo {
    pub start: u32,
    pub size: u32,
    pub end: u32,
}

#[expect(dead_code)]
pub fn get_arm_memory() -> PhysRange {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetArmMemory,
        tag_buffer_size0: 12,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    let res: MemoryResponse = request(0, &tags);
    let start = res.base_addr;
    let size = res.size;
    let end = start + size;

    PhysRange::new(PhysAddr::new(start as u64), PhysAddr::new(end as u64))
}

#[expect(dead_code)]
pub fn get_vc_memory() -> PhysRange {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetVcMemory,
        tag_buffer_size0: 12,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    let res: MemoryResponse = request(0, &tags);
    let start = res.base_addr;
    let size = res.size;
    let end = start + size;

    PhysRange::new(PhysAddr::new(start as u64), PhysAddr::new(end as u64))
}

pub fn get_firmware_revision() -> u32 {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetFirmwareRevision,
        tag_buffer_size0: 4,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    request::<_, u32>(0, &tags)
}

pub fn get_board_model() -> u32 {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetBoardModel,
        tag_buffer_size0: 4,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    request::<_, u32>(0, &tags)
}

pub fn get_board_revision() -> u32 {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetBoardRevision,
        tag_buffer_size0: 4,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    request::<_, u32>(0, &tags)
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MacAddress {
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub f: u8,
}

pub fn get_board_macaddr() -> MacAddress {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetBoardMacAddress,
        tag_buffer_size0: 6,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    request::<_, MacAddress>(0, &tags)
}

pub fn get_board_serial() -> u64 {
    let tags = Tag::<EmptyRequest> {
        tag_id0: TagId::GetBoardSerial,
        tag_buffer_size0: 8,
        tag_code0: 0,
        body: EmptyRequest {},
        end_tag: 0,
    };
    // FIXME: Treating this a `u64` gets us a memory address. Pointer fun ahead.
    // Wrapping in a struct holding a single u64 doesn't work either.
    let res: [u32; 2] = request(0, &tags);
    ((res[0] as u64) << 32) | res[1] as u64
}

// The initial native display fixture adapts the pinned Plan 9 vcore.c
// legacy framebuffer channel. It shares the existing serialized DMA buffer
// and device mapping rather than introducing a new mailbox implementation.
#[cfg(all(feature = "framebuffer-smoke", not(test)))]
impl Mailbox {
    fn transfer_words<const N: usize>(
        &self,
        words: &mut [u32; N],
        framebuffer: bool,
    ) -> Result<()> {
        let size = N.checked_mul(size_of::<u32>()).ok_or("mailbox size overflow")?;
        if size > self.req_buf_virtrange.size() || size > self.req_buf_physrange.size() {
            return Err("mailbox request too large");
        }
        let pa = u32::try_from(self.req_buf_physrange.start.addr())
            .map_err(|_| "mailbox address too large")?;
        if pa & 15 != 0 || pa >= 0x4000_0000 {
            return Err("mailbox address outside low aligned DMA RAM");
        }
        let ptr = self.req_buf_virtrange.start as *mut u32;
        // SAFETY: MAILBOX's lock excludes other callers; N words are
        // entirely inside its mapped, uncached DMA page.
        for (i, word) in words.iter().enumerate() {
            unsafe { ptr.add(i).write_volatile(*word) };
        }
        // The translated legacy fbinit uses DMAADDR and channel 1.
        // Property queries use the already-proven physical address/channel 8.
        let (request, expected) = if framebuffer {
            (pa | 0x4000_0000 | 1, 1)
        } else {
            (pa | ChannelId::ArmToVc as u32, pa | ChannelId::ArmToVc as u32)
        };
        // SAFETY: complete device-memory writes before notifying VideoCore.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
        spin_while(|| (read_reg(&self.mbox_virtrange, MBOX_STATUS) & MBOX_FULL) != 0)?;
        write_reg(&self.mbox_virtrange, MBOX_WRITE, request);
        // Bound total polling (including unrelated responses).
        for _ in 0..MBOX_MAX_SPINS {
            if read_reg(&self.mbox_virtrange, MBOX_STATUS) & MBOX_EMPTY == 0
                && read_reg(&self.mbox_virtrange, MBOX_READ) == expected
            {
                // SAFETY: the reply arrived; complete device accesses before
                // reading the firmware-updated words in the same DMA page.
                unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
                for (i, word) in words.iter_mut().enumerate() {
                    *word = unsafe { ptr.add(i).read_volatile() };
                }
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("framebuffer mailbox response timed out")
    }

    fn read_display_property<const N: usize>(
        &self,
        words: &mut [u32; N],
        tag: u32,
        response_len: u32,
    ) -> Result<()> {
        self.transfer_words(words, false)?;
        if words[0] != (N * size_of::<u32>()) as u32
            || words[1] != 0x8000_0000
            || words[2] != tag
            || words[3] != response_len
            || words[4] != 0x8000_0000 | response_len
        {
            return Err("invalid display property response");
        }
        Ok(())
    }
}

/// Allocate the boot fixture's framebuffer with the real firmware. Returns
/// the legacy Fbinfo response, VideoCore's reserved extent, and pixel order.
#[cfg(all(feature = "framebuffer-smoke", not(test)))]
pub(crate) fn allocate_framebuffer(width: u32, height: u32) -> Result<([u32; 10], PhysRange, u32)> {
    let node = LockNode::new();
    let mut guard = MAILBOX.lock(&node);
    let mb = guard.as_mut().ok_or("mailbox not initialised")?;
    let mut vc = [32, 0, 0x0001_0006, 8, 0, 0, 0, 0];
    mb.read_display_property(&mut vc, 0x0001_0006, 8)?;
    let vc_base = u64::from(vc[5]);
    let vc_end = vc_base.checked_add(u64::from(vc[6])).ok_or("VC memory overflow")?;
    if vc[6] == 0 {
        return Err("empty VideoCore reserved memory");
    }
    // Plan 9 Fbinfo: physical/virtual extent equal, zero offsets, 16 bpp
    // (screen.c default RGB16); pitch/base/screensize returned by firmware.
    let mut fb = [width, height, width, height, 0, 16, 0, 0, 0, 0];
    mb.transfer_words(&mut fb, true)?;
    let mut order = [28, 0, 0x0004_0006, 4, 0, 0, 0];
    mb.read_display_property(&mut order, 0x0004_0006, 4)?;
    Ok((fb, PhysRange::with_end(vc_base, vc_end), order[5]))
}
