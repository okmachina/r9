#![feature(restricted_std)]
use libc as _;
use std::{
    alloc::{Layout, alloc_zeroed, dealloc, realloc},
    io::Write,
};
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.as_slice() == ["stdprobe", "random"] {
        println!("r9 std random: requesting secure entropy");
        let mut bytes = [0x55; 32];
        assert!(getrandom::fill(&mut bytes).is_err());
        let fd = libc::open(c"#c/random", libc::OREAD | libc::OCEXEC);
        assert!(fd >= 0);
        let mut untouched = [0x55; 16];
        assert!(libc::read(fd, &mut untouched) < 0);
        assert!(untouched == [0x55; 16]);
        assert_eq!(libc::close(fd), 0);
        println!("r9 getrandom: unseeded rejected");
        let mut map = std::collections::HashMap::new();
        map.insert(1u32, 2u32);
        panic!("secure entropy unexpectedly available without a native source");
    }
    if args.as_slice() == ["stdprobe", "random-seeded"] {
        let mut first = vec![0u8; 8193];
        let mut second = vec![0u8; 8193];
        getrandom::fill(&mut first).expect("trusted boot entropy");
        assert!(libc::secure_random(&mut second));
        // Smoke checks not statistical proof; these catch constant/reused output.
        assert!(first != second);
        assert!(libc::open(c"#c/random", libc::OWRITE) < 0);
        let fd = libc::open(c"#c/random", libc::OREAD | libc::OCEXEC);
        assert!(fd >= 0);
        let mut direct = vec![0x55; 4097];
        assert_eq!(libc::pread(fd, &mut direct, 0), 4096);
        assert!(direct[4096] == 0x55);
        let mut next = vec![0; 4096];
        assert_eq!(libc::pread(fd, &mut next, 0), 4096);
        assert!(direct[..4096] != next);
        assert_eq!(libc::close(fd), 0);
        assert!(first.iter().any(|&b| b != 0));
        let mut map = std::collections::HashMap::new();
        map.insert(1u32, 2u32);
        assert_eq!(map.get(&1), Some(&2));
        println!("r9 std and getrandom: seeded native entropy ok");
        return;
    }
    assert_eq!(args, ["stdprobe", "native"]);
    // Native #c/time is monotonic and independent of wall-clock policy.
    let first = std::time::Instant::now();
    let second = std::time::Instant::now();
    assert!(second >= first);
    assert_eq!(libc::sleep(5), 0);
    let third = std::time::Instant::now();
    let elapsed = third.checked_duration_since(second).expect("monotonic clock");
    assert!(elapsed >= std::time::Duration::from_millis(5));
    assert_eq!(second.checked_duration_since(third), None);
    assert_eq!(second.checked_add(elapsed), Some(third));
    assert_eq!(third.checked_sub(elapsed), Some(second));
    assert!(third.checked_add(std::time::Duration::MAX).is_none());
    assert!(first.checked_sub(std::time::Duration::MAX).is_none());
    println!("r9 std monotonic Instant: native clock and checked arithmetic ok");

    let mut v = Vec::new();
    for i in 1..=16 {
        v.push(i);
    }
    assert_eq!(v.iter().sum::<i32>(), 136);
    let layout = Layout::from_size_align(64, 4096).unwrap();
    unsafe {
        let p = alloc_zeroed(layout);
        assert!(!p.is_null() && p.addr() % 4096 == 0);
        assert!(std::slice::from_raw_parts(p, 64).iter().all(|&b| b == 0));
        p.write_bytes(0x42, 64);
        let q = realloc(p, layout, 128);
        assert!(!q.is_null() && q.addr() % 4096 == 0);
        assert!(std::slice::from_raw_parts(q, 64).iter().all(|&b| b == 0x42));
        dealloc(q, Layout::from_size_align(128, 4096).unwrap());
    }
    let message = format!("r9 std proof: {} {}", args[1], v.len());
    println!("{message}");
    std::io::stdout().flush().unwrap();
    // Child's own descriptor table, do not affect the next program.
    assert_eq!(libc::close(2), 0);
    assert!(std::io::stderr().write_all(b"closed native fd").is_err());
    println!("r9 std io error: ok");
}

#[path = "../../getrandom-r9.rs"]
mod getrandom_r9;
