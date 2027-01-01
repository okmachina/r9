// Native 9P client acceptance: reads mounted classic files using ordinary
// libc operations. No native font engine, no parsing SFNT in the client.
extern crate alloc;
use alloc::{ffi::CString, format, vec::Vec};
use r9_native::{OREAD, OWRITE, close, entries, fprint, open, read};

const FACE: &str = "FiraCodeLight-Regular";
const RANGES: [u32; 21] = [
    0, 1, 2, 3, 5, 6, 7, 8, 9, 0xa, 0x15, 0x16, 0x18, 0x100, 0x101, 0x102, 0x105, 0x109, 0x10c,
    0x110, 0x7f7,
];
struct Fd(i32);
impl Drop for Fd {
    fn drop(&mut self) {
        close(self.0);
    }
}

// Deliberately exercise the genuine JetStream framing over the delegated
// native 9P connection before mounting it. This is a protocol regression,
// not an alternative font IPC interface.
pub(crate) fn protocol_rpc(
    fd: i32,
    msg: jetstream_9p::core::Tmessage,
) -> Option<jetstream_9p::core::Rmessage> {
    use crate::fontsrv_classic_server::MAXRPC;
    use jetstream_9p::core as p9;
    use r9_native::{waitread, write};
    let tag = if matches!(msg, p9::Tmessage::Version { .. }) {
        p9::NOTAG
    } else {
        17 // serial requests; the tag is free after every complete reply
    };
    let mut buf = alloc::vec![0u8; MAXRPC];
    let n = p9::encode_tframe(&p9::Tframe { tag, msg }, &mut buf).ok()?;
    let mut sent = 0;
    while sent < n {
        let step = usize::try_from(write(fd, &buf[sent..n])).ok()?;
        if step == 0 || step > n - sent {
            return None;
        }
        sent += step;
    }
    let mask = 1u64.checked_shl(u32::try_from(fd).ok()?)?;
    let read_exact = |mut output: &mut [u8]| {
        while !output.is_empty() {
            if waitread(mask, 10_000) != mask as i64 {
                return None;
            }
            let n = usize::try_from(read(fd, output)).ok()?;
            if n == 0 || n > output.len() {
                return None;
            }
            output = &mut output[n..];
        }
        Some(())
    };
    read_exact(&mut buf[..4])?;
    let size = u32::from_le_bytes(buf[..4].try_into().ok()?) as usize;
    if !(7..=MAXRPC).contains(&size) {
        return None;
    }
    read_exact(&mut buf[4..size])?;
    let (reply, used) = p9::decode_rframe(&buf[..size]).ok()?;
    (reply.tag == tag && used == size).then_some(reply.msg)
}

pub fn verify_protocol(fd: i32) -> Option<()> {
    use jetstream_9p::core as p9;
    use p9::{Rmessage as R, Tmessage as T};
    let rpc = |msg| protocol_rpc(fd, msg);
    let attach = |fid, afid, aname: &str| T::Attach {
        fid,
        afid,
        uname: "font-test".into(),
        aname: aname.into(),
    };
    let version = |msize, version: &str| T::Version {
        msize,
        version: version.into(),
    };
    let walk = |fid, newfid, names: &[&str]| T::Walk {
        fid,
        newfid,
        wname: names.iter().map(|&s| s.into()).collect(),
    };
    let check = |ok: bool, label: &str| {
        if !ok {
            fprint(2, format_args!("fontsrv protocol: failed {label}\n"));
        }
        ok.then_some(())
    };
    let refused = |msg| matches!(rpc(msg), Some(R::Error { .. }));
    check(refused(attach(1, u32::MAX, "")), "attach before version")?;
    check(refused(version(128, "9P2000")), "too-small msize")?;
    check(
        matches!(rpc(version(u32::MAX, "9P2000")), Some(R::Version { msize, version }) if msize == crate::fontsrv_classic_server::MAXRPC as u32 && version == "9P2000"),
        "clamp requested msize",
    )?;
    check(
        matches!(rpc(version(1024, "9P9999")), Some(R::Version { msize: 1024, version }) if version == "unknown"),
        "unknown version reply",
    )?;
    check(
        refused(attach(1, u32::MAX, "")),
        "unknown version cannot attach",
    )?;
    check(
        matches!(rpc(version(1024, "9P2000.u")), Some(R::Version { msize: 1024, version }) if version == "9P2000"),
        "base version negotiation",
    )?;
    check(refused(attach(u32::MAX, u32::MAX, "")), "reserved fid")?;
    check(refused(attach(1, 2, "")), "authentication fid")?;
    check(refused(attach(1, u32::MAX, "foreign")), "unknown export")?;
    let R::Attach { qid: root } = rpc(attach(1, u32::MAX, ""))? else {
        return None;
    };
    check(refused(attach(1, u32::MAX, "")), "duplicate attach")?;
    check(
        refused(T::Read {
            fid: 1,
            offset: 0,
            count: 8,
        }),
        "unopened read",
    )?;
    check(
        matches!(rpc(walk(1, 2, &[FACE, "12a", "missing"])), Some(R::Walk { qid }) if qid.len() == 2),
        "partial walk",
    )?;
    check(
        refused(T::Stat { fid: 2 }),
        "partial walk leaves newfid unused",
    )?;
    check(
        matches!(rpc(walk(1, 1, &[FACE, "missing"])), Some(R::Walk { qid }) if qid.len() == 1),
        "partial in-place walk",
    )?;
    check(
        matches!(rpc(T::Stat { fid: 1 }), Some(R::Stat { stat }) if stat.qid == root),
        "partial walk preserves source",
    )?;
    check(
        matches!(rpc(walk(1, 2, &[])), Some(R::Walk { qid }) if qid.is_empty()),
        "zero-element clone",
    )?;
    check(refused(walk(1, 2, &[FACE])), "newfid collision")?;
    for mode in [
        p9::P9_OWRITE,
        p9::P9_ORDWR,
        p9::P9_OEXEC,
        p9::P9_OTRUNC,
        p9::P9_OCEXEC,
        p9::P9_ORCLOSE,
        p9::P9_OAPPEND,
    ] {
        check(refused(T::Open { fid: 2, mode }), "read-only wire mode")?;
    }
    check(
        matches!(rpc(T::Open { fid: 2, mode: p9::P9_OREAD }), Some(R::Open { qid, iounit: 1000 }) if qid == root),
        "open root",
    )?;
    check(refused(walk(2, 3, &[])), "opened fid cannot walk")?;
    check(
        refused(T::Open {
            fid: 2,
            mode: p9::P9_OREAD,
        }),
        "duplicate open",
    )?;
    check(
        matches!(rpc(T::Read { fid: 2, offset: 0, count: 1 }), Some(R::Read { data }) if data.0.is_empty()),
        "small directory read does not split stat",
    )?;
    let R::Read { data } = rpc(T::Read {
        fid: 2,
        offset: 0,
        count: 1024,
    })?
    else {
        return None;
    };
    let root_entries = entries(&data.0);
    check(
        root_entries.len() == 1
            && root_entries[0].name == FACE.as_bytes()
            && root_entries[0].is_dir,
        "root directory entry",
    )?;
    check(
        refused(T::Read {
            fid: 2,
            offset: 1,
            count: 1024,
        }),
        "bad directory offset",
    )?;
    check(
        matches!(rpc(T::Read { fid: 2, offset: data.0.len() as u64, count: 1024 }), Some(R::Read { data }) if data.0.is_empty()),
        "directory EOF",
    )?;
    check(
        matches!(rpc(T::Clunk { fid: 2 }), Some(R::Clunk)),
        "clunk root clone",
    )?;
    check(refused(T::Clunk { fid: 2 }), "duplicate clunk")?;
    check(
        matches!(rpc(walk(1, 2, &[FACE, "12a", "..", ".."])), Some(R::Walk { qid }) if qid.len() == 4 && qid[3] == root),
        "parent walks through size and face",
    )?;
    check(
        matches!(rpc(T::Clunk { fid: 2 }), Some(R::Clunk)),
        "clunk reused fid",
    )?;
    check(
        matches!(rpc(walk(1, 2, &[FACE, "12a", "font"])), Some(R::Walk { qid }) if qid.len() == 3),
        "walk descriptor",
    )?;
    check(
        matches!(rpc(T::Stat { fid: 2 }), Some(R::Stat { stat }) if stat.name == "font" && stat.length == (24+30*RANGES.len()) as u64),
        "descriptor stat length",
    )?;
    check(
        matches!(
            rpc(T::Open {
                fid: 2,
                mode: p9::P9_OREAD
            }),
            Some(R::Open { .. })
        ),
        "open descriptor",
    )?;
    check(
        matches!(rpc(T::Read { fid: 2, offset: 0, count: 1024 }), Some(R::Read { data }) if data.0.len() == 24+30*RANGES.len()),
        "descriptor full contents",
    )?;
    check(
        matches!(rpc(walk(1, 3, &[FACE, "12a", "x000000.bit"])), Some(R::Walk { qid }) if qid.len() == 3),
        "walk subfont",
    )?;
    // Original Plan9port dostat reports zero for generated subfont
    // lengths, even though the open/read stream contains the real bytes.
    check(
        matches!(rpc(T::Stat { fid: 3 }), Some(R::Stat { stat }) if stat.name == "x000000.bit" && stat.length == 0),
        "on-demand subfont stat",
    )?;
    check(
        matches!(rpc(T::Clunk { fid: 3 }), Some(R::Clunk)),
        "clunk subfont",
    )?;
    // Exhaust the actual session's capacity, release a slot, then reset
    // with both open and unopened fids. Use the same IDs afterwards.
    for fid in 3..=24 {
        check(
            matches!(rpc(walk(1, fid, &[])), Some(R::Walk { qid }) if qid.is_empty()),
            "allocate bounded fid",
        )?;
    }
    check(refused(walk(1, 25, &[])), "fid limit")?;
    check(
        matches!(rpc(T::Clunk { fid: 24 }), Some(R::Clunk)),
        "free fid slot",
    )?;
    check(
        matches!(rpc(walk(1, 25, &[])), Some(R::Walk { qid }) if qid.is_empty()),
        "reuse released slot",
    )?;
    check(
        matches!(rpc(version(1024, "9P9999")), Some(R::Version { version, .. }) if version == "unknown"),
        "unknown reset",
    )?;
    check(refused(T::Stat { fid: 1 }), "unknown reset fails closed")?;
    check(
        matches!(rpc(version(1024, "9P2000")), Some(R::Version { version, .. }) if version == "9P2000"),
        "renegotiate",
    )?;
    check(
        refused(T::Stat { fid: 1 })
            && refused(T::Read {
                fid: 2,
                offset: 0,
                count: 1,
            }),
        "reset drops old fids",
    )?;
    check(
        matches!(rpc(attach(1, u32::MAX, "")), Some(R::Attach { qid }) if qid == root),
        "reuse fid after reset",
    )?;
    check(
        matches!(rpc(T::Clunk { fid: 1 }), Some(R::Clunk)),
        "final clunk",
    )?;
    fprint(
        2,
        format_args!(
            "r9 actual fontsrv JetStream lifecycle: negotiation, partial walks, open modes, directory boundaries, fid limit, clunk and reset ok\n"
        ),
    );
    Some(())
}

fn read_file(path: &str) -> Option<Vec<u8>> {
    let path = CString::new(path).ok()?;
    let fd = open(&path, OREAD);
    if fd < 0 {
        return None;
    }
    let fd = Fd(fd);
    let mut bytes = Vec::new();
    // Uneven native reads split the ASCII headers and glyph records.
    let mut buf = [0u8; 1024];
    let mut turn = 0usize;
    loop {
        let count = [1, 7, 97, 13].get(turn).copied().unwrap_or(buf.len());
        turn += 1;
        let n = read(fd.0, &mut buf[..count]);
        if n < 0 || n as usize > count {
            return None;
        }
        if n == 0 {
            return Some(bytes);
        }
        if bytes.len() + n as usize > 300 * 1024 {
            return None;
        }
        bytes.try_reserve(n as usize).ok()?;
        bytes.extend_from_slice(&buf[..n as usize]);
    }
}
fn directory(path: &str, expected: &[(&str, bool)]) -> bool {
    let Ok(path) = CString::new(path) else {
        return false;
    };
    let fd = open(&path, OREAD);
    if fd < 0 {
        return false;
    }
    let fd = Fd(fd);
    let mut bytes = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = read(fd.0, &mut buf);
        if n < 0 || n as usize > buf.len() {
            return false;
        }
        if n == 0 {
            break;
        }
        if bytes.len() + n as usize > 64 * 1024 {
            return false;
        }
        bytes.extend_from_slice(&buf[..n as usize]);
    }
    let mut remaining = bytes.as_slice();
    while !remaining.is_empty() {
        let Some(header) = remaining.get(..2) else {
            return false;
        };
        let n = u16::from_le_bytes([header[0], header[1]]) as usize;
        if n == 0 || remaining.len() < n + 2 {
            return false;
        }
        remaining = &remaining[n + 2..];
    }
    let actual = entries(&bytes);
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, (name, dir))| a.name == name.as_bytes() && a.is_dir == *dir)
}

fn refused(path: &str, mode: u32) -> bool {
    let Ok(path) = CString::new(path) else {
        return false;
    };
    let fd = open(&path, mode);
    if fd < 0 {
        return true;
    }
    close(fd);
    false
}
fn number(field: &[u8]) -> Option<usize> {
    let s = core::str::from_utf8(field).ok()?.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

pub struct Bitmap {
    pub width: usize,
    pub height: usize,
    pub coverage: Vec<u8>,
}
fn subfont(
    bytes: &[u8],
    first: u32,
    aa: bool,
    w: usize,
    h: usize,
    ascent: usize,
    signature: u64,
) -> Option<Bitmap> {
    let chan = core::str::from_utf8(bytes.get(..12)?).ok()?.trim();
    if chan != if aa { "k8" } else { "k1" }
        || number(bytes.get(12..24)?)? != 0
        || number(bytes.get(24..36)?)? != 0
        || number(bytes.get(36..48)?)? != w
        || number(bytes.get(48..60)?)? != h
    {
        return None;
    }
    let stride = if aa { w } else { w / 8 };
    let bitmap_end = 60 + stride.checked_mul(h)?;
    let info_end = bitmap_end + 36;
    let bits = bytes.get(60..bitmap_end)?;
    if number(bytes.get(bitmap_end..bitmap_end + 12)?)? != 32
        || number(bytes.get(bitmap_end + 12..bitmap_end + 24)?)? != h
        || number(bytes.get(bitmap_end + 24..info_end)?)? != ascent
        || bytes.len() != info_end + 33 * 6
    {
        return None;
    }
    let chars = &bytes[info_end..];
    if fnv(chars) != signature {
        return None;
    }
    let coverage = if aa {
        bits.to_vec()
    } else {
        let mut out = Vec::new();
        out.try_reserve_exact(w.checked_mul(h)?).ok()?;
        for b in bits {
            for bit in 0..8 {
                out.push(if b & (0x80 >> bit) != 0 { 255 } else { 0 });
            }
        }
        out
    };
    if coverage.len() != w * h
        || coverage.iter().all(|p| *p == 0)
        || (aa && !coverage.iter().any(|p| *p != 0 && *p != 255))
    {
        return None;
    }
    // Check each glyph bitmap is painted only within its announced
    // vertical bounds, and that row padding stays black.
    let glyph_x = |i: usize| usize::from(u16::from_le_bytes([chars[i * 6], chars[i * 6 + 1]]));
    if glyph_x(0) != 0 || glyph_x(32) > w {
        return None;
    }
    for i in 0..32 {
        let (x, next) = (glyph_x(i), glyph_x(i + 1));
        let top = chars[i * 6 + 2] as usize;
        let bottom = chars[i * 6 + 3] as usize;
        if x > next || next > w || top > bottom || bottom > h {
            return None;
        }
        for y in 0..h {
            if (y < top || y >= bottom) && coverage[y * w + x..y * w + next].iter().any(|p| *p != 0)
            {
                return None;
            }
        }
    }
    // These actual cmap ranges contain mapped zero-advance glyphs:
    // combining grave, acute, tilde, macron, diaeresis; fraction slash.
    // Their nonempty Fontchar spans and actual ink must survive native
    // rendering independent of the pen advance (zero).
    let marks: &[usize] = match first {
        0x300 => &[0, 1, 3, 4, 8],
        0x2040 => &[4],
        _ => &[],
    };
    for &i in marks {
        let (x, next) = (glyph_x(i), glyph_x(i + 1));
        if chars[i * 6 + 5] != 0
            || x >= next
            || !(0..h).any(|y| coverage[y * w + x..y * w + next].iter().any(|p| *p != 0))
        {
            return None;
        }
    }
    for y in 0..h {
        if coverage[y * w + glyph_x(32)..(y + 1) * w].iter().any(|p| *p != 0) {
            return None;
        }
    }
    Some(Bitmap { width: w, height: h, coverage })
}

/// root is a caller-selected, privately mounted name; expected data is
/// from independent FontTools design metrics for the actual pinned face,
/// not from the service's own outputs. Return real k8 client bytes for
/// native PNG encoding.
pub fn verify(root: &str) -> Option<Bitmap> {
    if !directory(root, &[(FACE, true)]) {
        fprint(2, format_args!("fontsrv client: root listing failed\n"));
        return None;
    }
    let face = format!("{root}/{FACE}");
    let listed = [4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 28];
    let sizes: Vec<_> = listed.iter().flat_map(|p| [format!("{p}"), format!("{p}a")]).collect();
    let expected: Vec<_> = sizes.iter().map(|s| (s.as_str(), true)).collect();
    if !directory(&face, &expected) {
        fprint(2, format_args!("fontsrv client: sizes listing failed\n"));
        return None;
    }
    let mut image = None;
    let mut combining = None;
    let mut fraction = None;
    for (points, h, ascent, expected) in [
        (
            12,
            22,
            16,
            [
                (0x20, 224, 224, 0x8cfc150e956c25e6u64),
                (0x40, 272, 288, 0x90d8db950aadf1ce),
                (0x60, 240, 256, 0xc0b581a53087b4cb),
                (0x300, 28, 32, 0x73812b159fb90c1c),
                (0x2040, 12, 32, 0xdbd1d312102db798),
            ],
        ),
        (
            18,
            32,
            24,
            [
                (0x20, 316, 320, 0x22e3ec1751b6b5e7u64),
                (0x40, 388, 416, 0x523d57bd7088ad52),
                (0x60, 344, 352, 0xec0598a4aeb69b89),
                (0x300, 40, 64, 0x3cea8dbef0164a43),
                (0x2040, 16, 32, 0x40ddd0656d5163bc),
            ],
        ),
    ] {
        for aa in [false, true] {
            let dir = format!("{face}/{points}{}", if aa { "a" } else { "" });
            let mut names = Vec::new();
            names.push(alloc::string::String::from("font"));
            names.extend(RANGES.iter().map(|r| format!("x{:06x}.bit", r * 32)));
            let expected_names: Vec<_> = names.iter().map(|n| (n.as_str(), false)).collect();
            if !directory(&dir, &expected_names) {
                fprint(2, format_args!("fontsrv client: range listing failed {dir}\n"));
                return None;
            }

            let mut descriptor = format!("{h:11} {ascent:11}\n");
            use core::fmt::Write;
            for r in RANGES {
                let lo = r * 32;
                let hi = lo + 31;
                writeln!(&mut descriptor, "0x{lo:06x} 0x{hi:06x} x{lo:06x}.bit").ok()?;
            }
            let font = format!("{dir}/font");
            if read_file(&font)? != descriptor.as_bytes() || !refused(&font, OWRITE) {
                return None;
            }
            if !refused(&format!("{dir}/x000001.bit"), OREAD)
                || !refused(&format!("{dir}/x10ffe0.bit"), OREAD)
            {
                return None;
            }
            for (first, k8, k1, signature) in expected {
                let path = format!("{dir}/x{first:06x}.bit");
                let bytes = read_file(&path)?;
                let w = if aa { k8 } else { k1 };
                let Some(glyphs) = subfont(&bytes, first, aa, w, h, ascent, signature) else {
                    fprint(
                        2,
                        format_args!(
                            "fontsrv client: glyph check failed {path} bytes {}\n",
                            bytes.len()
                        ),
                    );
                    return None;
                };
                // Reopen after clunk and verify immutable data.
                if read_file(&path)? != bytes {
                    return None;
                }
                if points == 12 && aa {
                    match first {
                        0x40 => image = Some(glyphs),
                        0x300 => combining = Some(glyphs),
                        0x2040 => fraction = Some(glyphs),
                        _ => {}
                    }
                }
            }
        }
    }
    emit_zero_advance_png(&combining?, &fraction?)?;
    image
}

// Capture only the actual mounted client bitmap data; show the 28px
// combining-mark subfont and 12px fraction-slash subfont side by side.
fn emit_zero_advance_png(combining: &Bitmap, fraction: &Bitmap) -> Option<()> {
    use core::ffi::c_void;
    use libgfx_rust::png_encoder::{PNGEncodeOptions, png_rust_encode};
    use std::{fmt::Write, io::Cursor};
    const W: usize = 40;
    const H: usize = 22;
    if (combining.width, combining.height, fraction.width, fraction.height) != (28, H, 12, H) {
        return None;
    }
    let mut rgba = Vec::with_capacity(W * H * 4);
    for row in 0..H {
        for bitmap in [combining, fraction] {
            for &grey in &bitmap.coverage[row * bitmap.width..(row + 1) * bitmap.width] {
                rgba.extend_from_slice(&[255 - grey, 255 - grey, 255 - grey, 255]);
            }
        }
    }
    unsafe extern "C" fn append(ctx: *mut c_void, bytes: *const u8, len: usize) -> bool {
        // SAFETY: encoder lends its live bytes synchronously and ctx is our owned vector.
        let dst = unsafe { &mut *ctx.cast::<Vec<u8>>() };
        dst.extend_from_slice(unsafe { ak::slice_from_raw_parts(bytes, len) });
        true
    }
    let options = PNGEncodeOptions {
        icc_profile: core::ptr::null(),
        icc_profile_len: 0,
        has_cicp: false,
        cicp_color_primaries: 0,
        cicp_transfer_function: 0,
        cicp_matrix_coefficients: 0,
        cicp_video_full_range_flag: 0,
        fast: false,
        premultiplied: false,
    };
    let mut png = Vec::<u8>::new();
    // SAFETY: rgba owns exactly W*H RGBA pixels and the callback borrows png synchronously.
    if !unsafe {
        png_rust_encode(
            rgba.as_ptr(),
            W as u32,
            H as u32,
            W * 4,
            false,
            &raw const options,
            (&raw mut png).cast(),
            append,
        )
    } || png.len() > 4096
    {
        return None;
    }
    // Independent decoder compares every pixel against the actual client-read
    // source (each zero-advance span was independently required to contain ink).
    let mut reader = png::Decoder::new(Cursor::new(&png)).read_info().ok()?;
    if (
        reader.info().width,
        reader.info().height,
        reader.info().color_type,
        reader.info().bit_depth,
    ) != (W as u32, H as u32, png::ColorType::Rgba, png::BitDepth::Eight)
    {
        return None;
    }
    let mut decoded = vec![0; rgba.len()];
    if reader.next_frame(&mut decoded).ok()?.buffer_size() != rgba.len()
        || reader.finish().is_err()
        || decoded != rgba
    {
        return None;
    }
    let mut hex = alloc::string::String::with_capacity(png.len() * 2);
    for byte in png {
        write!(&mut hex, "{byte:02x}").ok()?;
    }
    println!("r9 guest-png fontsrv-zero-advance {hex}");
    println!(
        "r9 actual fontsrv zero-advance glyphs: mounted combining marks and fraction slash ink verified"
    );
    Some(())
}
