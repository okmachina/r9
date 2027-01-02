//! Exercise the draw device, #i, from a real user process: opening
//! draw/new to make a client, allocating an image through the data
//! file's 'b' op, moving pixels with 'y' and 'r', reading the image
//! back through ctl, naming it, deriving it by name from a second
//! client, and the teardown that takes the name and the client
//! directory away when the second client's channels close. No screen
//! is registered in the guest, so image 0 is never touched: the
//! first client's id is learned from the draw directory's listing,
//! as a client with no display yet would find it.

use alloc::ffi::CString;
use alloc::format;
use alloc::vec::Vec;

use libc::{ORDWR, OREAD, close, entries, exits, open, read, write};

/// The RGBA32 channel descriptor's wire value, as the kernel's
/// libmemdraw core pins it: CHAN4(CRED, 8, CGREEN, 8, CBLUE, 8,
/// CALPHA, 8).
const RGBA32: u32 = 0x0818_2848;

fn long(b: &mut Vec<u8>, v: i32) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn rectb(b: &mut Vec<u8>, r: (i32, i32, i32, i32)) {
    long(b, r.0);
    long(b, r.1);
    long(b, r.2);
    long(b, r.3);
}

/// A 'b' message allocating `id` over (0,0,4,3) with clip the same.
fn alloc_msg(id: i32) -> Vec<u8> {
    let mut b = alloc::vec![b'b'];
    long(&mut b, id);
    long(&mut b, 0);
    b.push(0);
    long(&mut b, RGBA32 as i32);
    b.push(0);
    rectb(&mut b, (0, 0, 4, 3));
    rectb(&mut b, (0, 0, 4, 3));
    long(&mut b, 0);
    b
}

/// The numeric entries of the draw directory: its clients' ids, the
/// "new" entry skipped, in listing order.
fn client_ids() -> Vec<alloc::string::String> {
    let d = open(c"#i/draw", OREAD);
    if d < 0 {
        exits("draw smoke: open draw dir");
    }
    let mut buf = [0u8; 4096];
    let n = read(d, &mut buf);
    if close(d) != 0 {
        exits("draw smoke: close draw dir");
    }
    if n <= 0 {
        exits("draw smoke: read draw dir");
    }
    entries(&buf[..n as usize])
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| alloc::string::String::from_utf8_lossy(e.name).into_owned())
        .collect()
}

/// Open "#i/draw/<id>/<file>" for the client with decimal id `id`.
fn open_client_file(id: &str, file: &str, mode: u32) -> i32 {
    let path = CString::new(format!("#i/draw/{id}/{file}")).expect("a path");
    open(&path, mode)
}

/// One field of a ctl record: the eleven columns at `index`, trimmed
/// and parsed.
fn field(record: &[u8], index: usize) -> i64 {
    let start = index * 12;
    let text = core::str::from_utf8(&record[start..start + 11]).unwrap_or("");
    text.trim().parse().unwrap_or(i64::MIN)
}

/// The channel string field of a ctl record, trimmed.
fn chan_field(record: &[u8]) -> &str {
    let start = 2 * 12;
    core::str::from_utf8(&record[start..start + 11]).unwrap_or("").trim()
}

/// Write `msg` whole to a data fd, or exit naming `what`.
fn send(fd: i32, msg: &[u8], what: &str) {
    if write(fd, msg) != msg.len() as isize {
        exits(what);
    }
}

pub fn smoke() {
    // Client one: open new (its ctl), find its id in the listing,
    // and open its data file.
    let ctl = open(c"#i/draw/new", ORDWR);
    if ctl < 0 {
        exits("draw smoke: open new");
    }
    let ids = client_ids();
    if ids.len() != 1 {
        exits("draw smoke: one client listed");
    }
    let id1 = ids[0].clone();
    let data = open_client_file(&id1, "data", ORDWR);
    if data < 0 {
        exits("draw smoke: open data");
    }

    // Allocate image 5 and write a full frame of pixels into it.
    send(data, &alloc_msg(5), "draw smoke: alloc");
    let pixels: Vec<u8> = (0..48u8).collect();
    let mut y = alloc::vec![b'y'];
    long(&mut y, 5);
    rectb(&mut y, (0, 0, 4, 3));
    y.extend_from_slice(&pixels);
    send(data, &y, "draw smoke: write image");

    // Stage the pixels back and read them from the data file.
    let mut rd = alloc::vec![b'r'];
    long(&mut rd, 5);
    rectb(&mut rd, (0, 0, 4, 3));
    send(data, &rd, "draw smoke: read image op");
    let mut back = [0u8; 48];
    if read(data, &mut back) != 48 || back != pixels[..] {
        exits("draw smoke: pixels round trip");
    }

    // ctl names image 5: the record reports it with its rectangle.
    if write(ctl, &5i32.to_le_bytes()) != 4 {
        exits("draw smoke: ctl select");
    }
    let mut record = [0u8; 144];
    if read(ctl, &mut record) != 144 {
        exits("draw smoke: ctl read");
    }
    if field(&record, 1) != 5
        || chan_field(&record) != "r8g8b8a8"
        || field(&record, 3) != 0
        || field(&record, 4) != 0
        || field(&record, 5) != 0
        || field(&record, 6) != 4
        || field(&record, 7) != 3
    {
        exits("draw smoke: ctl record");
    }
    // The selection is spent: a second read with none set fails.
    if read(ctl, &mut record) >= 0 {
        exits("draw smoke: ctl read without selection");
    }

    // Name the image, then let a second client derive it by name.
    let mut n = alloc::vec![b'N'];
    long(&mut n, 5);
    n.push(1);
    n.push(9);
    n.extend_from_slice(b"guest.img");
    send(data, &n, "draw smoke: name image");

    let ctl2 = open(c"#i/draw/new", ORDWR);
    if ctl2 < 0 {
        exits("draw smoke: open second new");
    }
    let ids = client_ids();
    if ids.len() != 2 {
        exits("draw smoke: two clients listed");
    }
    let id2 = ids.iter().find(|i| *i != &id1).expect("the second id");
    let data2 = open_client_file(id2, "data", ORDWR);
    if data2 < 0 {
        exits("draw smoke: open second data");
    }
    let mut at = alloc::vec![b'n'];
    long(&mut at, 7);
    at.push(9);
    at.extend_from_slice(b"guest.img");
    send(data2, &at, "draw smoke: attach by name");
    // The attach selected image 7 on the second client: its ctl
    // reports the same rectangle.
    if read(ctl2, &mut record) != 144 || field(&record, 1) != 7 || field(&record, 6) != 4 {
        exits("draw smoke: derived ctl record");
    }

    // Closing the second client's channels tears it down: its
    // directory leaves the listing.
    if close(data2) != 0 || close(ctl2) != 0 {
        exits("draw smoke: close second client");
    }
    if client_ids().len() != 1 {
        exits("draw smoke: second client torn down");
    }

    // Free the image on the first client: the name dies with it, so
    // a third client cannot attach by it.
    let mut f = alloc::vec![b'f'];
    long(&mut f, 5);
    send(data, &f, "draw smoke: free image");
    let ctl3 = open(c"#i/draw/new", ORDWR);
    if ctl3 < 0 {
        exits("draw smoke: open third new");
    }
    let ids = client_ids();
    let id3 = ids.iter().find(|i| *i != &id1).expect("the third id");
    let data3 = open_client_file(id3, "data", ORDWR);
    if data3 < 0 {
        exits("draw smoke: open third data");
    }
    if write(data3, &at) >= 0 {
        exits("draw smoke: attach by a dead name");
    }
    if close(data3) != 0 || close(ctl3) != 0 {
        exits("draw smoke: close third client");
    }

    // An unported op is refused, not dropped: the write fails.
    if write(data, b"d") >= 0 {
        exits("draw smoke: unported op taken");
    }

    if close(data) != 0 || close(ctl) != 0 {
        exits("draw smoke: close first client");
    }
    if !client_ids().is_empty() {
        exits("draw smoke: first client torn down");
    }
    let marker = b"draw smoke: ok\n";
    if write(1, marker) != marker.len() as isize {
        exits("draw smoke: marker");
    }
}
