//! Initial opt-in native scanout witness. The framebuffer allocation layout
//! and legacy channel derive from Plan 9 bcm/vcore.c fbinit (C2Rust source
//! translation); bcm/screen.c selects RGB16 at 16 bpp. No userspace device
//! or global service is exposed yet.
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
    let base = range.start as *mut u16;
    let stride = fb.pitch / 2;
    for y in 0..HEIGHT as usize {
        for x in 0..WIDTH as usize {
            let pixel = if x < 4 || y < 4 || x >= WIDTH as usize - 4 || y >= HEIGHT as usize - 4 {
                0
            } else {
                match (x < WIDTH as usize / 2, y < HEIGHT as usize / 2) {
                    (true, true) => 0xf800,
                    (false, true) => 0x07e0,
                    (true, false) => 0x001f,
                    (false, false) => 0xffff,
                }
            };
            // SAFETY: validated device extent and pitch contain every
            // visible pixel; the mapping is exclusive to this boot fixture.
            unsafe { base.add(y * stride + x).write_volatile(pixel) };
        }
    }
    // SAFETY: finish ordered device stores before announcing real scanout.
    // Ensure the writes reached the actual scanout backing before announcing
    // to the QEMU test harness. The scanout remains live for the rest of boot.
    unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
    port::println!(
        "native framebuffer scanout ready: {}x{} RGB565 pitch {}",
        WIDTH,
        HEIGHT,
        fb.pitch
    );
    Ok(())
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
