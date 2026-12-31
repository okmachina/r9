// Trusted installed-font service and separate guest client acceptance.
// Both sides communicate exclusively through actual mounted JetStream 9P.
// No client-side SFNT or HarfBuzz handles.
use crate::font_unpack_probe::{FIRA, OUTPUT_CAP, own_sfnt};
use crate::fontsrv_client;
use crate::fontsrv_native_face::Face;
use crate::fontsrv_runner::serve_fd;
use core::ffi::{CStr, c_char, c_int};
use r9_native::{
    Errstr, MREPL, ORDWR, OREAD, RFNAMEG, close, create, exec, exits, fork, fprint, mount, open,
    remove, rfork, sleep, unmount, wait,
};

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_fontsrv_main(argc: c_int, argv: *const *const c_char) -> c_int {
    if argc != 2 || argv.is_null() {
        return 1;
    }
    // SAFETY: C ABI supplies argc live C strings.
    let path = unsafe { CStr::from_ptr(*argv.add(1)) };
    // Explicit caller-selected export of the read-only installed face;
    // no hardcoded service path in server and no webfont admission.
    let Some(name) = path.to_bytes().strip_prefix(b"#s/") else { return 1 };
    if name.is_empty()
        || name.len() > 64
        || !name.iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_'))
    {
        return 1;
    }
    crate::font_cascade_probe::run();
    let Ok(bytes) = own_sfnt(FIRA, OUTPUT_CAP) else { return 1 };
    let Some(face) = Face::installed(&bytes) else {
        fprint(2, format_args!("fontsrv: installed face metadata failed\n"));
        return 1;
    };
    // r9 currently evaluates group permission bits (no user model).
    // Explicitly export this trusted read-only fixture to its client.
    let fd = create(path, ORDWR, 0o660);
    if fd < 0 {
        fprint(2, format_args!("fontsrv: create: {Errstr}\n"));
        return 1;
    }
    fprint(
        2,
        format_args!(
            "fontsrv: service ready, {} installed, {} ranges\n",
            face.name(),
            face.ranges().len()
        ),
    );
    match serve_fd(fd, &face) {
        Ok(()) => {
            fprint(2, format_args!("fontsrv: peer closed\n"));
            0
        }
        Err(e) => {
            fprint(2, format_args!("fontsrv: {e}\n"));
            1
        }
    }
}

// This executes in stdgfx's process (separate from the server child).
// The client verifies actual mounted file data and returns the resulting
// 12pt glyph sheet to its native PNG writer. It does not hold SFNT bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_classic_font_client(pixels: *mut u32, count: usize) -> bool {
    const WIDTH: usize = 272;
    const HEIGHT: usize = 22;
    if pixels.is_null() || count != WIDTH * HEIGHT {
        return false;
    }
    // Compose an independent name space; mount over existing directory
    // chosen for this fixture, never alter the parent's environment tree.
    if rfork(RFNAMEG) < 0 {
        fprint(2, format_args!("fontsrv client: rfork: {Errstr}\n"));
        return false;
    }
    let service = c"#s/r9-font-fixture";
    let target = c"/env";
    // Current test owns this fresh name. Never overwrite another service.
    let prior = open(service, OREAD);
    if prior >= 0 {
        close(prior);
        return false;
    }
    let pid = fork();
    if pid < 0 {
        fprint(2, format_args!("fontsrv client: fork: {Errstr}\n"));
        return false;
    }
    if pid == 0 {
        exec(c"/bin/fontsrv", &[c"fontsrv", service]);
        exits("fontsrv exec failed");
    }
    let mut fd = -1;
    for _ in 0..100 {
        fd = open(service, ORDWR);
        if fd >= 0 {
            break;
        }
        sleep(10);
    }
    if fd < 0 {
        fprint(2, format_args!("fontsrv client: open: {Errstr}\n"));
        return false;
    }
    if mount(fd, -1, target, MREPL, None) < 0 {
        fprint(2, format_args!("fontsrv client: mount: {Errstr}\n"));
        close(fd);
        remove(service);
        return false;
    }
    // mount consumed the fd on success. These are ordinary file reads.
    fprint(2, format_args!("fontsrv client: mounted\n"));
    let rendered = fontsrv_client::verify("/env");
    fprint(2, format_args!("fontsrv client: verified {}\n", rendered.is_some()));
    let unmounted = unmount(None, target) == 0;
    let removed = remove(service) == 0;
    // Reap the actual service; it should exit successfully on closed
    // connection with its per-fid snapshots released.
    let w = wait();
    let exited = w.as_ref().is_some_and(|w| w.pid == pid && w.msg().is_empty());
    fprint(
        2,
        format_args!("fontsrv client: unmount {unmounted}, remove {removed}, exit {exited}\n"),
    );
    let Some(rendered) = rendered else { return false };
    if !unmounted
        || !removed
        || !exited
        || rendered.width != WIDTH
        || rendered.height != HEIGHT
        || rendered.coverage.len() != count
    {
        return false;
    }
    // SAFETY: The C++ client owns count writable RGBA pixels for this call.
    let out = unsafe { ak::slice_from_raw_parts_mut(pixels, count) };
    for (out, grey) in out.iter_mut().zip(rendered.coverage) {
        // Black glyphs on white as a visual display of the genuine k8
        // client-read bitmap, not another font rasterizer.
        *out = 0xff000000 | (u32::from(255 - grey) * 0x010101);
    }
    true
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_fontsrv_png_check(
    bytes: *const u8,
    len: usize,
    pixels: *const u32,
    count: usize,
) -> bool {
    if bytes.is_null() || len == 0 || len > 16384 || pixels.is_null() || count != 272 * 22 {
        return false;
    }
    // SAFETY: The C++ client lends both immutable buffers for this call.
    let bytes = unsafe { ak::slice_from_raw_parts(bytes, len) };
    let pixels = unsafe { ak::slice_from_raw_parts(pixels, count) };
    let Ok(mut reader) = png::Decoder::new(std::io::Cursor::new(bytes)).read_info() else {
        return false;
    };
    let info = reader.info();
    if (info.width, info.height, info.color_type, info.bit_depth)
        != (272, 22, png::ColorType::Rgba, png::BitDepth::Eight)
    {
        return false;
    }
    let mut decoded = vec![0; count * 4];
    let Ok(frame) = reader.next_frame(&mut decoded) else { return false };
    // Golden from the inspected native client-read subfont PNG,
    // supplemented by independent FontTools metric and range checks.
    let signature = decoded.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    });
    frame.buffer_size() == decoded.len()
        && signature == 0x1060e686875b9e30
        && decoded.as_chunks::<4>().0.iter().zip(pixels).all(|(a, b)| *a == b.to_le_bytes())
        && reader.finish().is_ok()
}
