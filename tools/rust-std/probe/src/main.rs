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
        let mut map = std::collections::HashMap::new();
        map.insert(1u32, 2u32);
        panic!("secure entropy unexpectedly available without a native source");
    }
    assert_eq!(args, ["stdprobe", "native"]);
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
