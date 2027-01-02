//! Initial opt-in native scanout witness. The framebuffer allocation layout
//! and legacy channel derive from Plan 9 bcm/vcore.c fbinit (C2Rust source
//! translation); bcm/screen.c selects RGB16 at 16 bpp. No globally named
//! device or service is exposed; the trusted presenter gets one private file.
use port::Result;
use port::mem::{PAGE_SIZE_4K, PhysRange};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

#[derive(Debug)]
struct Framebuffer {
    physical: PhysRange,
    pitch: usize,
}

fn validate(
    words: [u32; 10],
    vc: PhysRange,
    pixel_order: u32,
    mut ram: impl Iterator<Item = PhysRange>,
) -> Result<Framebuffer> {
    let [width, height, virtual_width, virtual_height, pitch, bpp, xoff, yoff, base, size] = words;
    if (width, height) != (WIDTH, HEIGHT)
        || virtual_width != width
        || virtual_height != height
        || bpp != 16
        || xoff != 0
        || yoff != 0
        || pixel_order != 1
        || !pitch.is_multiple_of(2)
        || pitch < width * 2
        || base == 0
        || !base.is_multiple_of(2)
    {
        return Err("unsupported framebuffer geometry or format");
    }
    let used = u64::from(pitch).checked_mul(u64::from(height)).ok_or("frame extent overflow")?;
    if used > u64::from(size) || size == 0 || size > 16 * 1024 * 1024 {
        return Err("invalid framebuffer extent");
    }
    // VideoCore's low RAM bus aliases occupy the top two address bits.
    // Only accept the resulting physical range within verified VC memory;
    // the whole rounded map must be outside every FDT ARM RAM region.
    let start = u64::from(base & 0x3fff_ffff);
    let end = start.checked_add(u64::from(size)).ok_or("frame address overflow")?;
    let physical = PhysRange::with_end(start, end);
    let rounded = physical.round(PAGE_SIZE_4K);
    if rounded.start < vc.start
        || rounded.end > vc.end
        || ram.any(|region| rounded.start < region.end && region.start < rounded.end)
    {
        return Err("framebuffer overlaps ARM RAM or exceeds reserved VideoCore memory");
    }
    Ok(Framebuffer { physical, pitch: pitch as usize })
}

/// Bounded, caller-owned completed frame. This is the kernel's device-side
/// data type, not a new IPC or wire format. The scoped reader must obtain
/// these fields and bytes from the frozen JetStream 9P projection.
#[derive(Clone, Copy)]
struct Frame<'a> {
    generation: u64,
    width: u32,
    height: u32,
    stride: u32,
    format: &'a str,
    pixels: &'a [u8],
}

struct Scanout {
    base: *mut u16,
    stride: usize,
    last_generation: u64,
}

impl Scanout {
    /// Present a complete immutable v1 frame over an opaque black matte.
    /// Physical RGB565 is a sink-specific format. Premultiplied RGB is
    /// already the source-over-black result; do not multiply alpha twice.
    fn present(&mut self, frame: Frame<'_>) -> Result<()> {
        if frame.generation <= self.last_generation {
            return Err("stale frame generation");
        }
        if (frame.width, frame.height) != (WIDTH, HEIGHT) || frame.format != "RGBA8888" {
            return Err("unsupported frame geometry or format");
        }
        let stride = frame.width.checked_mul(4).ok_or("frame stride overflow")?;
        let extent = stride.checked_mul(frame.height).ok_or("frame byte extent overflow")?;
        if frame.stride != stride || usize::try_from(extent).ok() != Some(frame.pixels.len()) {
            return Err("invalid frame stride or extent");
        }
        // Before ANY device write, validate even the last pixel. On error
        // the previous generation and its physical contents stay intact.
        if frame.pixels.as_chunks::<4>().0.iter().any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3])
        {
            return Err("invalid premultiplied frame pixel");
        }
        for (y, row) in frame.pixels.chunks_exact(stride as usize).enumerate() {
            for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
                let pixel = (u16::from(p[0] >> 3) << 11)
                    | (u16::from(p[1] >> 2) << 5)
                    | u16::from(p[2] >> 3);
                // SAFETY: private constructor, validated mapped device extent,
                // physical stride and full frame dimensions bound every store.
                unsafe { self.base.add(y * self.stride + x).write_volatile(pixel) };
            }
        }
        // SAFETY: ordered device stores reach the scanout before publication.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
        self.last_generation = frame.generation;
        Ok(())
    }
}

fn frame(generation: u64, pixels: &[u8]) -> Frame<'_> {
    Frame {
        generation,
        width: WIDTH,
        height: HEIGHT,
        stride: WIDTH * 4,
        format: "RGBA8888",
        pixels,
    }
}

#[cfg(all(feature = "framebuffer-smoke", not(test)))]
pub(crate) fn smoke(dt: &port::fdt::DeviceTree) -> Result<()> {
    verify_rejected_configurations();
    port::println!("native framebuffer rejected malformed geometry and RAM overlap: ok");
    let (words, vc, order) = crate::mailbox::allocate_framebuffer(WIDTH, HEIGHT)?;
    let ram = dt
        .find_device_type("memory")
        .flat_map(|memory| dt.property_translated_reg_iter(memory).flat_map(|r| r.regblock()))
        .map(|memory| PhysRange::from(&memory));
    let fb = validate(words, vc, order, ram)?;
    let range = crate::deviceutil::map_device_register(
        "framebuffer",
        fb.physical,
        crate::vm::PageSize::Page4K,
    )?;
    let mut sink =
        Scanout { base: range.start as *mut u16, stride: fb.pitch / 2, last_generation: 0 };
    let len = (WIDTH * HEIGHT * 4) as usize;
    let mut pixels = alloc::vec::Vec::new();
    pixels.try_reserve_exact(len).map_err(|_| "could not allocate frame fixture")?;
    pixels.resize(len, 0);
    for p in pixels.as_chunks_mut::<4>().0 {
        p.copy_from_slice(&[255, 0, 255, 255]);
    }
    sink.present(frame(1, &pixels))?;
    // SAFETY: the first pixel is within the checked private device mapping.
    assert_eq!(unsafe { sink.base.read_volatile() }, 0xf81f);
    for (i, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = i % WIDTH as usize;
        let y = i / WIDTH as usize;
        let rgba = if x < 4 || y < 4 || x >= WIDTH as usize - 4 || y >= HEIGHT as usize - 4 {
            [0, 0, 0, 255]
        } else if x < WIDTH as usize / 2 && y < HEIGHT as usize / 2 {
            // Four alpha bands: opaque, half-red, quarter-red, transparent.
            // Distinguishes premultiplied conversion from multiplying twice.
            match x / 40 {
                0 => [255, 0, 0, 255],
                1 => [128, 0, 0, 128],
                2 => [64, 0, 0, 64],
                _ => [0, 0, 0, 0],
            }
        } else {
            match (x < WIDTH as usize / 2, y < HEIGHT as usize / 2) {
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 255, 255, 255],
                (true, true) => unreachable!(),
            }
        };
        p.copy_from_slice(&rgba);
    }
    sink.present(frame(2, &pixels))?;
    // All invalid requests visibly would change pixel zero if any write
    // happened before validation. The malformed pixel is the last one.
    pixels[..4].copy_from_slice(&[255, 255, 255, 255]);
    assert!(sink.present(frame(2, &pixels)).is_err());
    assert!(sink.present(frame(0, &pixels)).is_err());
    assert!(sink.present(Frame { stride: WIDTH * 4 + 4, ..frame(3, &pixels) }).is_err());
    assert!(sink.present(Frame { width: u32::MAX, ..frame(3, &pixels) }).is_err());
    assert!(sink.present(Frame { format: "BGRA8888", ..frame(3, &pixels) }).is_err());
    assert!(sink.present(frame(3, &pixels[..len - 4])).is_err());
    pixels[len - 4..].copy_from_slice(&[255, 0, 0, 0]);
    assert_eq!(sink.present(frame(3, &pixels)), Err("invalid premultiplied frame pixel"));
    assert_eq!(sink.last_generation, 2);
    // SAFETY: the first pixel is within the checked private device mapping.
    assert_eq!(unsafe { sink.base.read_volatile() }, 0);
    port::println!("native framebuffer rejected stale and malformed completed frames: ok");
    // Register the scanout as the mouse device's screen (#486), so its
    // clamping and warp bounds are this display's until Rio registers
    // a screen of its own.
    port::devmouse::set_screen(port::devmouse::Rect::new(0, 0, WIDTH as i32, HEIGHT as i32));
    port::println!(
        "native framebuffer scanout ready: {}x{} RGB565 pitch {}",
        WIDTH,
        HEIGHT,
        fb.pitch
    );
    // The kernel-only validation above and the subsequently delegated
    // producer use distinct generation epochs. The early scene remains
    // visible until the private presenter commits a real frame.
    sink.last_generation = 0;
    let node = port::mcslock::LockNode::new();
    let mut granted = SCANOUT.lock(&node);
    assert!(granted.is_none());
    *granted = Some(sink);
    Ok(())
}

#[cfg(all(feature = "std-smoke", not(test)))]
static SINK: PrivateSink = PrivateSink;
#[cfg(all(feature = "framebuffer-smoke", not(test)))]
static SCANOUT: port::mcslock::Lock<Option<Scanout>> =
    port::mcslock::Lock::new("private scanout", None);

#[cfg(all(feature = "std-smoke", not(test)))]
struct PrivateSink;

#[cfg(all(feature = "std-smoke", not(test)))]
impl port::dev::Dev for PrivateSink {
    // Never registered in port's device table; no attach or walk can
    // create an additional writer. The character is descriptive only.
    fn dc(&self) -> char {
        'F'
    }
    fn attach(&self, _: &str) -> Result<alloc::sync::Arc<port::chan::Chan>> {
        Err("private framebuffer has no attach")
    }
    fn walk(
        &self,
        _: &alloc::sync::Arc<port::chan::Chan>,
        _: &[&str],
    ) -> Result<alloc::sync::Arc<port::chan::Chan>> {
        Err("private framebuffer has no walk")
    }
    fn open(
        &self,
        _: &alloc::sync::Arc<port::chan::Chan>,
        _: u32,
    ) -> Result<alloc::sync::Arc<port::chan::Chan>> {
        Err("private framebuffer has no open")
    }
    fn read(&self, _: &alloc::sync::Arc<port::chan::Chan>, _: &mut [u8], _: u64) -> Result<u64> {
        Err("private framebuffer is write-only")
    }
    fn write_unit(&self, _: &alloc::sync::Arc<port::chan::Chan>) -> Option<usize> {
        // syspwrite checks this bound before allocating or copying input,
        // and invokes the device exactly once for any admitted write.
        Some((WIDTH * HEIGHT * 4) as usize + 512)
    }
    fn write(
        &self,
        _: &alloc::sync::Arc<port::chan::Chan>,
        buf: &[u8],
        offset: u64,
    ) -> Result<u64> {
        if offset != 0 {
            return Err("private framebuffer requires offset zero");
        }
        let (info, pixels) = r9_surface::FrameInfo::split_device_write(buf)
            .map_err(|_| "invalid private framebuffer record")?;
        let node = port::mcslock::LockNode::new();
        let mut granted = SCANOUT.lock(&node);
        let scanout = granted.as_mut().ok_or("private framebuffer grant closed")?;
        scanout.present(Frame {
            generation: info.generation.get(),
            width: info.extent.width(),
            height: info.extent.height(),
            stride: info.extent.stride(),
            format: match info.format {
                r9_surface::PixelFormat::Rgba8888 => "RGBA8888",
            },
            pixels,
        })?;
        Ok(buf.len() as u64)
    }
    fn write_append(
        &self,
        c: &alloc::sync::Arc<port::chan::Chan>,
        buf: &[u8],
        offset: u64,
        append: bool,
    ) -> Result<u64> {
        if append {
            return Err("private framebuffer cannot append");
        }
        self.write(c, buf, offset)
    }
    fn close(&self, _: &port::chan::Chan) {
        // Last descriptor drops the sole grant. Device memory remains
        // mapped and the last complete frame remains on the screen.
        let node = port::mcslock::LockNode::new();
        SCANOUT.lock(&node).take();
    }
}

#[cfg(all(feature = "std-smoke", not(test)))]
pub(crate) fn private_writer() -> &'static dyn port::dev::Dev {
    &SINK
}

fn test_response() -> [u32; 10] {
    [WIDTH, HEIGHT, WIDTH, HEIGHT, WIDTH * 2, 16, 0, 0, 0x4c00_0000, WIDTH * HEIGHT * 2]
}

fn test_vc_range() -> PhysRange {
    PhysRange::with_end(0x0c00_0000, 0x0d00_0000)
}

fn verify_rejected_configurations() {
    let fb = validate(test_response(), test_vc_range(), 1, core::iter::empty()).unwrap();
    assert_eq!(fb.physical.start.addr(), 0x0c00_0000);
    assert_eq!(fb.pitch, WIDTH as usize * 2);
    for (index, value) in [(4, 1), (5, 32), (6, 1), (8, 0), (9, 20), (8, 0x4bff_ffff)] {
        let mut words = test_response();
        words[index] = value;
        assert!(validate(words, test_vc_range(), 1, core::iter::empty()).is_err());
    }
    assert!(validate(test_response(), test_vc_range(), 0, core::iter::empty()).is_err());
    assert!(
        validate(
            test_response(),
            test_vc_range(),
            1,
            [PhysRange::with_end(0, 0x0c00_1000)].into_iter()
        )
        .is_err()
    );
}
