#![feature(restricted_std)]
use ak::{
    ZeroedMemory, Zone, address_space_size,
    secondary_stack::{Stack, switch_stacks},
    time::MonotonicTime,
};
use r9_native as _;

fn main() {
    assert_eq!(address_space_size(), 1usize << 47);
    let mut zone = Zone::new(16 << 20, c"r9-ak-zone");
    let base = zone.alloc_slice_fill(128 * 1024, 0x42u8).as_ptr();
    assert!(zone.memory() >= 128 * 1024);
    zone.reset();
    zone.trim(0);
    assert_eq!(zone.memory(), 0);
    let again = zone.alloc_uninit_slice::<u8>(128 * 1024);
    assert_eq!(again.as_ptr().cast::<u8>(), base);
    // SAFETY: a newly committed native region contains zeroed bytes.
    assert!(again.iter().all(|b| unsafe { b.assume_init() } == 0));
    drop(zone);
    let mem = ZeroedMemory::new(8193, c"r9-ak-zeroed");
    // SAFETY: the allocation is at least 8193 bytes and has no other borrowers.
    let bytes = unsafe { ak::slice_from_raw_parts_mut(mem.base().as_ptr(), 8193) };
    assert!(bytes.iter().all(|&b| b == 0));
    bytes[8192] = 42;
    assert_eq!(bytes[8192], 42);
    drop(mem);
    let mut stack = Stack::new(65536).expect("native secondary stack");
    assert!(stack.top() - stack.lowest_address() >= 65536);
    struct Context {
        child_sp: usize,
        caller_sp: usize,
        local_address: usize,
    }
    unsafe extern "C" fn entry(context: *mut core::ffi::c_void) -> ! {
        let context = context.cast::<Context>();
        let local = 42u64;
        // SAFETY: The caller's context lives until the secondary stack stops.
        unsafe {
            (*context).local_address = (&raw const local).addr();
            switch_stacks(&raw mut (*context).child_sp, &raw const (*context).caller_sp);
        }
        unreachable!()
    }
    let mut context = Context { child_sp: 0, caller_sp: 0, local_address: 0 };
    let ctx = &raw mut context;
    // SAFETY: Newly prepared stack, caller context remains live, no resumption after return.
    unsafe {
        (*ctx).child_sp = stack.prepare(entry, ctx.cast());
        switch_stacks(&raw mut (*ctx).caller_sp, &raw const (*ctx).child_sp);
    }
    assert!((stack.lowest_address()..stack.top()).contains(&context.local_address));
    let guard = stack.lowest_address() - 1;
    let pid = r9_native::fork();
    assert!(pid >= 0);
    if pid == 0 {
        // Deliberate guest protection fault via raw instruction, not Rust UB.
        unsafe {
            core::arch::asm!("ldrb w8, [{addr}]", addr = in(reg) guard, out("w8") _, options(nostack, readonly, preserves_flags));
        }
        r9_native::exits("secondary stack guard was readable");
    }
    let wait = r9_native::wait().expect("guard child wait");
    assert_eq!(wait.pid, pid);
    assert_eq!(wait.msg(), format!("stdak {pid}: sys: trap: fault read va={guard:#x}").as_bytes());
    drop(stack);
    // Actual upstream SIMD/storage-independent Unicode decode/validation.
    let unicode = "r9 é 🌍";
    assert_eq!(ak::utf16_from_utf8(unicode), unicode.encode_utf16().collect::<Vec<_>>());
    assert!(ak::validate_utf8(unicode.as_bytes()));
    assert!(!ak::validate_utf8(b"\xed\xa0\x80"));
    assert!(ak::validate_wtf8(b"\xed\xa0\x80"));
    assert_eq!(ak::utf16_from_wtf8(b"\xed\xa0\x80").unwrap(), [0xd800]);
    assert!(!ak::validate_utf16(&[0xd800]));
    let first = MonotonicTime::now();
    assert_eq!(r9_native::sleep(20), 0);
    assert!(MonotonicTime::now_coarse() > first);
    println!(
        "r9 actual AK Rust: native zone decommit/recommit, zeroed memory, secondary stack, Unicode decode, monotonic clock ok"
    );
}
