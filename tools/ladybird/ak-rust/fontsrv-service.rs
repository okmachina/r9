// Trusted installed-font service and separate guest client acceptance.
// Both sides communicate exclusively through actual mounted JetStream 9P.
// No client-side SFNT or HarfBuzz handles.
use crate::font_unpack_probe::{FIRA, OUTPUT_CAP, own_sfnt};
use crate::fontsrv_client;
use crate::fontsrv_native_face::Face;
use crate::fontsrv_runner::serve_fd;
use core::ffi::{CStr, c_char, c_int};
use r9_native::{
    Errstr, MREPL, OWRITE, RFNAMEG, close, exec, exits, fork, fprint, mount, open, pipe, rfork,
    unmount, wait, write,
};
use std::ffi::CString;

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_fontsrv_main(argc: c_int, argv: *const *const c_char) -> c_int {
    if argc != 3 || argv.is_null() {
        return 1;
    }
    // SAFETY: C ABI supplies argc live C strings. The supervisor delegates
    // an inherited native transport descriptor, not a globally named #s
    // endpoint or a resource authority supplied by a remote client.
    let option = unsafe { CStr::from_ptr(*argv.add(1)) };
    let number = unsafe { CStr::from_ptr(*argv.add(2)) };
    if option != c"--fd" {
        return 1;
    }
    let Some(fd) = number.to_str().ok().and_then(|n| n.parse::<i32>().ok()) else {
        return 1;
    };
    if !(3..64).contains(&fd) {
        return 1;
    }
    crate::font_cascade_probe::run();
    let Ok(bytes) = own_sfnt(FIRA, OUTPUT_CAP) else {
        return 1;
    };
    let Some(face) = Face::installed(&bytes) else {
        fprint(2, format_args!("fontsrv: installed face metadata failed\n"));
        return 1;
    };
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

// The fixture now owns one native anonymous full-duplex channel per
// spawned service. No readiness polling or #s registry entry survives
// failure. This is trusted endpoint delegation, not #299 authorization.
fn start_service() -> Option<(i32, i32)> {
    let mut fds = [-1; 2];
    if pipe(&mut fds) < 0 {
        return None;
    }
    let [client, server] = fds;
    let argument = CString::new(server.to_string()).ok();
    let Some(argument) = argument else {
        close(client);
        close(server);
        return None;
    };
    if !(3..64).contains(&server) || !(3..64).contains(&client) {
        close(client);
        close(server);
        return None;
    }
    let pid = fork();
    if pid < 0 {
        close(client);
        close(server);
        return None;
    }
    if pid == 0 {
        close(client);
        exec(c"/bin/fontsrv", &[c"fontsrv", c"--fd", &argument]);
        exits("fontsrv exec failed");
    }
    close(server);
    Some((pid, client))
}

fn reap_service(pid: i32) -> bool {
    wait()
        .as_ref()
        .is_some_and(|w| w.pid == pid && w.msg().is_empty())
}

// Only on an exceptional fixture failure (e.g. no response before the
// deadline), stop our own unreaped child using the native process control
// file. Never kill an arbitrary process or poll/remove another #s name.
pub(crate) fn abort_service(pid: i32) {
    if let Ok(path) = CString::new(format!("/proc/{pid}/ctl")) {
        let ctl = open(&path, OWRITE);
        if ctl >= 0 {
            write(ctl, b"kill");
            close(ctl);
        }
    }
    let _ = wait();
}

fn verify_failed_mount_cleanup() -> bool {
    let Some((pid, fd)) = start_service() else {
        return false;
    };
    if fontsrv_client::verify_protocol(fd).is_none() {
        close(fd);
        abort_service(pid);
        return false;
    }
    // Failed attach leaves the fd owned by the caller. A failed bind
    // after a successful attach can consume it: test both native paths.
    if mount(fd, -1, c"/env", MREPL, Some(c"foreign")) >= 0 {
        unmount(None, c"/env");
        abort_service(pid);
        return false;
    }
    let missing = c"/no-such-fontsrv-mount";
    if mount(fd, -1, missing, MREPL, None) >= 0 {
        unmount(None, missing);
        abort_service(pid);
        return false;
    }
    // sysmount consumes the fd after successful attach, before resolving
    // the target. No unrelated fd can have been allocated in this client.
    let consumed = close(fd) < 0;
    let reaped = reap_service(pid);
    if consumed && reaped {
        fprint(
            2,
            format_args!(
                "r9 actual fontsrv: failed attach and mount drop delegated transport, child reaped ok\n"
            ),
        );
    }
    consumed && reaped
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
    if !verify_failed_mount_cleanup() {
        return false;
    }
    let Some((pid, fd)) = start_service() else {
        return false;
    };
    let target = c"/env";
    // A real bounded RPC establishes readiness before handing the channel
    // to the kernel mount client, whose version negotiation resets fids.
    if fontsrv_client::verify_protocol(fd).is_none() {
        close(fd);
        abort_service(pid);
        return false;
    }
    if mount(fd, -1, target, MREPL, None) < 0 {
        fprint(2, format_args!("fontsrv client: mount: {Errstr}\n"));
        close(fd);
        abort_service(pid);
        return false;
    }
    // mount consumed the fd on success. These are ordinary file reads.
    fprint(2, format_args!("fontsrv client: mounted\n"));
    let rendered = fontsrv_client::verify("/env");
    fprint(
        2,
        format_args!("fontsrv client: verified {}\n", rendered.is_some()),
    );
    let unmounted = unmount(None, target) == 0;
    if !unmounted {
        abort_service(pid);
        return false;
    }
    let exited = reap_service(pid);
    fprint(
        2,
        format_args!("fontsrv client: unmount {unmounted}, exit {exited}\n"),
    );
    let Some(rendered) = rendered else {
        return false;
    };
    if !exited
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
