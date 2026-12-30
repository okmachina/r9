//! C ABI adapter, not a second implementation of the Plan 9 I/O or math
//! subsystem. All I/O and exit go through r9-libc. Four memory primitives
//! (memcpy, memmove, memset, memcmp) come from Rust compiler-builtins.

use core::alloc::Layout;
use core::ffi::{c_char, c_int, c_long, c_longlong, c_ulong, c_ulonglong, c_void};
use core::ptr;
use core::ptr::NonNull;
use core::slice;

pub(super) const EIO: c_int = 5;
pub(super) const EBADF: c_int = 9;
pub(super) const ENOMEM: c_int = 12;
pub(super) const EINVAL: c_int = 22;
pub(super) const EMFILE: c_int = 24;
pub(super) const ENOSYS: c_int = 38;
pub(super) const EFBIG: c_int = 27;
pub(super) const EDOM: c_int = 33;
pub(super) const ERANGE: c_int = 34;
pub(super) const EOVERFLOW: c_int = 75;

// errno is per-thread (#309): a created thread's errno lives in
// its TCB (pthread.rs asserts the layout: magic at offset 0, id at
// 8, errno at offset 16), reached through TPIDR_EL0. The layout
// is duplicated here by offset rather than by symbol so programs
// that use errno but no threads do not link the thread pool. The
// main thread uses the static below until pthread_create installs
// its TCB, whose errno field is then the main thread's.
//
// A TP is only ever compared against the registered TCB
// addresses below, never dereferenced to check a magic word: a
// foreign TP (static ELF TLS, a manually set value) need not
// point at mapped TCB storage, and probing it would fault. A
// foreign or zero TP falls back to the static errno. TCBs are
// statics that never move or free, so registration is permanent
// and address equality is the whole validation.
struct StaticErrno(core::cell::UnsafeCell<c_int>);
// SAFETY: the fallback errno is one cell; the main thread uses it
// before its TCB is installed, and a foreign-TP thread (which
// pthread_create refuses, ENOSYS) shares it — the documented
// fallback, not per-thread storage.
unsafe impl Sync for StaticErrno {}
static ERRNO: StaticErrno = StaticErrno(core::cell::UnsafeCell::new(0));

/// Registered TCB addresses: the main TCB plus pthread.rs's slot
/// pool (8). Kept here, not in pthread.rs, so __errno_location
/// validates without linking the pool into errno-only programs.
#[cfg(all(target_os = "none", target_arch = "aarch64"))]
static KNOWN_TCBS: [core::sync::atomic::AtomicUsize; 9] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; 9];

/// Register a TCB address as known, idempotently. Called by
/// pthread.rs before the TCB is installed in any TP, so a thread
/// calling __errno_location always finds its own TCB registered.
#[cfg(all(target_os = "none", target_arch = "aarch64"))]
pub(crate) fn register_known_tcb(addr: usize) {
    use core::sync::atomic::Ordering;
    for slot in &KNOWN_TCBS {
        match slot.compare_exchange(0, addr, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return,
            // Already registered (by us or a racing creator).
            Err(actual) if actual == addr => return,
            Err(_) => {}
        }
    }
    // More TCBs than main + pool cannot exist; if the pool ever
    // grows past this table, fail loudly rather than silently
    // falling back to a shared errno.
    panic!("register_known_tcb: table full");
}

#[unsafe(no_mangle)]
extern "C" fn __errno_location() -> *mut c_int {
    #[cfg(all(target_os = "none", target_arch = "aarch64"))]
    {
        let tp: u64;
        // SAFETY: EL0 may read its own thread pointer register.
        unsafe {
            core::arch::asm!("mrs {tp}, tpidr_el0", tp = out(reg) tp, options(nomem, nostack, preserves_flags));
        }
        if tp != 0
            && KNOWN_TCBS
                .iter()
                .any(|slot| slot.load(core::sync::atomic::Ordering::SeqCst) == tp as usize)
        {
            // A registered TCB: offset 16 is its errno field
            // (layout asserted in pthread.rs).
            return (tp as usize + 16) as *mut c_int;
        }
    }
    ERRNO.0.get()
}

pub(super) fn errno_value() -> c_int {
    // SAFETY: __errno_location names this thread's errno.
    unsafe { *__errno_location() }
}

pub(super) fn set_errno(error: c_int) {
    // SAFETY: as errno_value.
    unsafe { *__errno_location() = error };
}

/// Caller provides a valid, NUL-terminated C string.
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
unsafe extern "C" fn strlen(s: *const c_char) -> usize {
    let mut len = 0;
    // SAFETY: the caller guarantees readable memory up to the first NUL.
    // Volatile loads prevent LLVM replacing the implementation with a
    // recursive call to strlen.
    while unsafe { s.add(len).read_volatile() } != 0 {
        len += 1;
    }
    len
}

#[cfg(target_os = "r9")]
unsafe extern "C" {
    fn strlen(s: *const c_char) -> usize;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strnlen(s: *const c_char, count: usize) -> usize {
    let mut len = 0;
    // SAFETY: read no more than count bytes or the first NUL.
    while len < count && unsafe { s.add(len).read() } != 0 {
        len += 1;
    }
    len
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memchr(s: *const c_void, c: c_int, count: usize) -> *mut c_void {
    if count == 0 {
        return ptr::null_mut();
    }
    // SAFETY: caller provides count readable bytes.
    let bytes = unsafe { slice::from_raw_parts(s.cast::<u8>(), count) };
    bytes.iter().position(|&b| b == c as u8).map_or(ptr::null_mut(), |i| {
        // SAFETY: position was found inside the slice.
        unsafe { s.cast::<u8>().add(i).cast_mut().cast() }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strncmp(a: *const c_char, b: *const c_char, count: usize) -> c_int {
    for i in 0..count {
        // SAFETY: each string has count readable bytes or an earlier NUL.
        let (a, b) = unsafe { (a.cast::<u8>().add(i).read(), b.cast::<u8>().add(i).read()) };
        if a != b || a == 0 {
            return c_int::from(a) - c_int::from(b);
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strcmp(a: *const c_char, b: *const c_char) -> c_int {
    // SAFETY: both inputs are NUL-terminated.
    unsafe { strncmp(a, b, usize::MAX) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strchr(s: *const c_char, c: c_int) -> *mut c_char {
    // SAFETY: caller supplies a NUL-terminated string.
    let len = unsafe { strlen(s) };
    // SAFETY: include the terminator, which is also a valid match.
    unsafe { memchr(s.cast(), c, len + 1).cast() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strrchr(s: *const c_char, c: c_int) -> *mut c_char {
    // SAFETY: caller supplies a NUL-terminated string.
    let len = unsafe { strlen(s) };
    let bytes = unsafe { slice::from_raw_parts(s.cast::<u8>(), len + 1) };
    bytes.iter().rposition(|&b| b == c as u8).map_or(ptr::null_mut(), |i| {
        // SAFETY: i is inside bytes, including the terminator.
        unsafe { s.add(i).cast_mut() }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strcpy(dst: *mut c_char, src: *const c_char) -> *mut c_char {
    // SAFETY: src is NUL-terminated and the caller provides a disjoint
    // destination large enough for the entire string including NUL.
    unsafe { ptr::copy_nonoverlapping(src, dst, strlen(src) + 1) };
    dst
}

/// Copy at most count bytes of source, padding the destination with NUL.
#[unsafe(no_mangle)]
unsafe extern "C" fn strncpy(dst: *mut c_char, src: *const c_char, count: usize) -> *mut c_char {
    if count == 0 {
        return dst;
    }
    // SAFETY: source is readable up to its first NUL or count bytes;
    // destination is disjoint and writable for count bytes.
    let len = unsafe { strnlen(src, count) };
    unsafe {
        ptr::copy_nonoverlapping(src, dst, len);
        if len < count {
            ptr::write_bytes(dst.add(len), 0, count - len);
        }
    }
    dst
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strstr(haystack: *const c_char, needle: *const c_char) -> *mut c_char {
    // SAFETY: caller supplies NUL-terminated strings. A returned pointer
    // always stays within the original haystack, not a temporary slice.
    let needle = unsafe { slice::from_raw_parts(needle.cast::<u8>(), strlen(needle)) };
    if needle.is_empty() {
        return haystack.cast_mut();
    }
    let hay = unsafe { slice::from_raw_parts(haystack.cast::<u8>(), strlen(haystack)) };
    hay.windows(needle.len())
        .position(|window| window == needle)
        .map_or(ptr::null_mut(), |offset| unsafe { haystack.add(offset).cast_mut() })
}

/// Count the prefix of s whose bytes are (or are not) members of set.
unsafe fn byte_span(s: *const c_char, set: *const c_char, accept: bool) -> usize {
    // SAFETY: both inputs are NUL-terminated; membership never includes NUL.
    let set = unsafe { slice::from_raw_parts(set.cast::<u8>(), strlen(set)) };
    let mut offset = 0;
    loop {
        // SAFETY: read sequentially, stopping at or before the first NUL.
        let byte = unsafe { s.cast::<u8>().add(offset).read() };
        if byte == 0 || set.contains(&byte) != accept {
            return offset;
        }
        offset += 1;
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strspn(s: *const c_char, accept: *const c_char) -> usize {
    // SAFETY: caller provides two NUL-terminated strings.
    unsafe { byte_span(s, accept, true) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strcspn(s: *const c_char, reject: *const c_char) -> usize {
    // SAFETY: caller provides two NUL-terminated strings.
    unsafe { byte_span(s, reject, false) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtoull(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_ulonglong {
    // SAFETY: caller supplies a valid C string and optional writable endptr.
    unsafe { convert_integer(s, end, base, false) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtoul(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_ulong {
    // All supported r9 targets use LP64.
    unsafe { convert_integer(s, end, base, false) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtol(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_long {
    // SAFETY: same input contract as strtoull, returning signed LP64 bits.
    unsafe { convert_integer(s, end, base, true) as c_long }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn atoi(s: *const c_char) -> c_int {
    // C only defines atoi for an int-representable result. No errno change
    // is needed for that valid range; parse the same decimal subject.
    match super::unsigned::parse_signed(|i| unsafe { s.cast::<u8>().add(i).read() }, 10) {
        super::unsigned::Conversion::Value { value, .. } => value as c_int,
        _ => 0,
    }
}

unsafe fn convert_integer(
    s: *const c_char,
    end: *mut *mut c_char,
    base: c_int,
    signed: bool,
) -> u64 {
    use super::unsigned::Conversion;
    // SAFETY: caller supplies a NUL-terminated C string. The parser only
    // reads bytes up to and including NUL, and reads none for an invalid base.
    let reader = |i| unsafe { s.cast::<u8>().add(i).read() };
    let parsed = if signed {
        super::unsigned::parse_signed(reader, base)
    } else {
        super::unsigned::parse(reader, base)
    };
    let (value, offset) = match parsed {
        Conversion::InvalidBase => {
            set_errno(EINVAL);
            (0, 0)
        }
        Conversion::NoDigits => (0, 0),
        Conversion::Value { value, end, overflow } => {
            if overflow {
                set_errno(ERANGE);
            }
            (value, end)
        }
    };
    if !end.is_null() {
        // SAFETY: caller supplies a writable endptr when non-null; offset
        // always lies in s (including the terminator).
        unsafe { end.write(s.add(offset).cast_mut()) };
    }
    value
}

#[unsafe(no_mangle)]
extern "C" fn strerror(error: c_int) -> *mut c_char {
    let s = match error {
        0 => c"Success",
        EIO => c"I/O error",
        EBADF => c"Bad file descriptor",
        ENOMEM => c"Out of memory",
        EINVAL => c"Invalid argument",
        EMFILE => c"Too many open files",
        ENOSYS => c"Function not implemented",
        EFBIG => c"File too large",
        EDOM => c"Domain error",
        ERANGE => c"Range error",
        EOVERFLOW => c"Value too large",
        _ => c"Unknown error",
    };
    s.as_ptr().cast_mut()
}

// The 64-bit r9 C ABI guarantees 16-byte fundamental alignment.
// The Rust GlobalAlloc and every C allocation use the same native heap.
const MALLOC_ALIGN: usize = 16;

fn allocate(size: usize, align: usize) -> *mut c_void {
    let Ok(layout) = Layout::from_size_align(size, align) else {
        set_errno(ENOMEM);
        return ptr::null_mut();
    };
    match libc::heap_allocate(layout) {
        Some(p) => p.as_ptr().cast(),
        None => {
            set_errno(ENOMEM);
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn malloc(size: usize) -> *mut c_void {
    allocate(size, MALLOC_ALIGN)
}

#[unsafe(no_mangle)]
extern "C" fn calloc(count: usize, size: usize) -> *mut c_void {
    let Some(total) = count.checked_mul(size) else {
        set_errno(ENOMEM);
        return ptr::null_mut();
    };
    let data = malloc(total);
    if !data.is_null() {
        // SAFETY: malloc allocated at least total writable bytes.
        unsafe { data.cast::<u8>().write_bytes(0, total) };
    }
    data
}

#[unsafe(no_mangle)]
extern "C" fn aligned_alloc(alignment: usize, size: usize) -> *mut c_void {
    if !alignment.is_power_of_two() || !size.is_multiple_of(alignment) {
        set_errno(EINVAL);
        return ptr::null_mut();
    }
    allocate(size, alignment.max(MALLOC_ALIGN))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn free(data: *mut c_void) {
    if let Some(data) = NonNull::new(data.cast::<u8>()) {
        // SAFETY: C caller supplies a live block from the shared heap.
        unsafe { libc::heap_release(data) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn realloc(data: *mut c_void, size: usize) -> *mut c_void {
    let Some(data) = NonNull::new(data.cast::<u8>()) else {
        return malloc(size);
    };
    // Explicit r9 behavior (as Plan 9 realloc): free on zero.
    if size == 0 {
        unsafe { libc::heap_release(data) };
        return ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(size, MALLOC_ALIGN) else {
        set_errno(ENOMEM);
        return ptr::null_mut();
    };
    // SAFETY: C guarantees a live, exclusively owned block from this heap.
    match unsafe { libc::heap_reallocate(data, layout) } {
        Some(p) => p.as_ptr().cast(),
        None => {
            set_errno(ENOMEM);
            ptr::null_mut()
        }
    }
}

/// An immediate exit, not ISO C exit (which would run atexit handlers).
#[unsafe(no_mangle)]
pub(super) extern "C" fn _Exit(status: c_int) -> ! {
    libc::exits(if status == 0 { "" } else { "C exit failure" })
}

#[unsafe(no_mangle)]
extern "C" fn abort() -> ! {
    libc::exits("C abort")
}

/// The native r9 user linker/ELF page size is 4 KiB. The only sysconf
/// selector supported by our own header is _SC_PAGESIZE.
#[unsafe(no_mangle)]
extern "C" fn sysconf(name: c_int) -> c_long {
    if name == 1 {
        4096
    } else {
        set_errno(EINVAL);
        -1
    }
}

// C abs family (#239, LibGfx/Bitmap.cpp diff). INT_MIN/LONG_MIN
// wrap, as C leaves that case undefined; no panic path.
#[unsafe(no_mangle)]
extern "C" fn abs(x: c_int) -> c_int {
    x.wrapping_abs()
}

#[unsafe(no_mangle)]
extern "C" fn labs(x: c_long) -> c_long {
    x.wrapping_abs()
}

#[unsafe(no_mangle)]
extern "C" fn llabs(x: i64) -> i64 {
    x.wrapping_abs()
}

// C quotient/remainder ABI: both results follow truncation toward zero.
// C leaves division by zero and an unrepresentable quotient undefined;
// this restricted native runtime terminates rather than panicking.
macro_rules! integer_division {
    ($ty:ty, $result:ident, $name:ident) => {
        #[repr(C)]
        struct $result {
            quot: $ty,
            rem: $ty,
        }
        #[unsafe(no_mangle)]
        extern "C" fn $name(numer: $ty, denom: $ty) -> $result {
            match numer.checked_div(denom) {
                Some(quot) => $result { quot, rem: numer % denom },
                None => abort(),
            }
        }
    };
}
integer_division!(c_int, DivResult, div);
integer_division!(c_long, LongDivResult, ldiv);
integer_division!(c_longlong, LongLongDivResult, lldiv);

#[unsafe(no_mangle)]
extern "C" fn fma(x: f64, y: f64, z: f64) -> f64 {
    libc::fma(x, y, z)
}

#[unsafe(no_mangle)]
extern "C" fn fmaf(x: f32, y: f32, z: f32) -> f32 {
    libc::fmaf(x, y, z)
}

// Native r9 has the default round-to-nearest/even mode only (no fenv).
// Return LONG_MIN for non-representable values, and set EDOM rather than
// casting with Rust's saturation (which would silently return another value).
fn checked_long_round(rounded: f64) -> c_long {
    let lower = c_long::MIN as f64;
    let upper = -lower;
    if rounded >= lower && rounded < upper {
        rounded as c_long
    } else {
        set_errno(EDOM);
        c_long::MIN
    }
}

#[unsafe(no_mangle)]
extern "C" fn lrint(x: f64) -> c_long {
    checked_long_round(libc::rint(x))
}

#[unsafe(no_mangle)]
extern "C" fn lrintf(x: f32) -> c_long {
    checked_long_round(f64::from(libc::rintf(x)))
}

#[unsafe(no_mangle)]
extern "C" fn sqrt(x: f64) -> f64 {
    libc::sqrt(x)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn modf(x: f64, integer: *mut f64) -> f64 {
    let mut i = 0.0;
    let fraction = libc::modf(x, &mut i);
    // SAFETY: caller supplies room for one double.
    unsafe { integer.write(i) };
    fraction
}

// The libm surface (#236): the plain C99 names and, for AK, the
// `ladybird_math_*` names AK/MathFunctions.h declares at the
// Ladybird pin, all forwarding to r9-libc's math module, which
// is thin wrappers over the pinned `libm` crate (see
// user/libc/src/math.rs for provenance). Float variants forward
// to the provider's native f32 functions, never double-and-cast,
// so nextafterf steps one float ulp. Domain errors return NaN
// and overflow infinity; errno/fenv are not set.
macro_rules! math_unary {
    ($($name:ident => $ladybird:ident, $ladybird_f:ident, $name_f:ident);* $(;)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f64) -> f64 {
                libc::$name(x)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $ladybird(x: f64) -> f64 {
                libc::$name(x)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $ladybird_f(x: f32) -> f32 {
                libc::$name_f(x)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $name_f(x: f32) -> f32 {
                libc::$name_f(x)
            }
        )*
    };
}

math_unary! {
    acos => ladybird_math_acos, ladybird_math_acosf, acosf;
    asin => ladybird_math_asin, ladybird_math_asinf, asinf;
    atan => ladybird_math_atan, ladybird_math_atanf, atanf;
    cbrt => ladybird_math_cbrt, ladybird_math_cbrtf, cbrtf;
    cos => ladybird_math_cos, ladybird_math_cosf, cosf;
    cosh => ladybird_math_cosh, ladybird_math_coshf, coshf;
    exp => ladybird_math_exp, ladybird_math_expf, expf;
    exp2 => ladybird_math_exp2, ladybird_math_exp2f, exp2f;
    expm1 => ladybird_math_expm1, ladybird_math_expm1f, expm1f;
    log => ladybird_math_log, ladybird_math_logf, logf;
    log10 => ladybird_math_log10, ladybird_math_log10f, log10f;
    log1p => ladybird_math_log1p, ladybird_math_log1pf, log1pf;
    log2 => ladybird_math_log2, ladybird_math_log2f, log2f;
    sin => ladybird_math_sin, ladybird_math_sinf, sinf;
    sinh => ladybird_math_sinh, ladybird_math_sinhf, sinhf;
    tan => ladybird_math_tan, ladybird_math_tanf, tanf;
    tanh => ladybird_math_tanh, ladybird_math_tanhf, tanhf
}

macro_rules! math_binary {
    ($($name:ident => $ladybird:ident, $ladybird_f:ident, $name_f:ident);* $(;)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f64, y: f64) -> f64 {
                libc::$name(x, y)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $ladybird(x: f64, y: f64) -> f64 {
                libc::$name(x, y)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $ladybird_f(x: f32, y: f32) -> f32 {
                libc::$name_f(x, y)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $name_f(x: f32, y: f32) -> f32 {
                libc::$name_f(x, y)
            }
        )*
    };
}

math_binary! {
    atan2 => ladybird_math_atan2, ladybird_math_atan2f, atan2f;
    hypot => ladybird_math_hypot, ladybird_math_hypotf, hypotf;
    pow => ladybird_math_pow, ladybird_math_powf, powf
}

/// AK's sincos pair, plus the plain C name some TUs expect.
#[unsafe(no_mangle)]
unsafe extern "C" fn ladybird_math_sincos(x: f64, sin_value: *mut f64, cos_value: *mut f64) {
    let (s, c) = libc::sincos(x);
    // SAFETY: caller supplies room for one double each, as
    // AK/MathFunctions.h declares.
    unsafe {
        sin_value.write(s);
        cos_value.write(c);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ladybird_math_sincosf(x: f32, sin_value: *mut f32, cos_value: *mut f32) {
    let (s, c) = libc::sincosf(x);
    // SAFETY: caller supplies room for one float each.
    unsafe {
        sin_value.write(s);
        cos_value.write(c);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sincos(x: f64, sin_value: *mut f64, cos_value: *mut f64) {
    // SAFETY: same contract as ladybird_math_sincos.
    unsafe { ladybird_math_sincos(x, sin_value, cos_value) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sincosf(x: f32, sin_value: *mut f32, cos_value: *mut f32) {
    // SAFETY: same contract as ladybird_math_sincosf.
    unsafe { ladybird_math_sincosf(x, sin_value, cos_value) }
}

// The rest of the plain C99 surface AK and LibGfx reach for
// through <cmath>/<math.h>: rounding, classification helpers and
// the remaining transcendentals r9-libc implements. No
// ladybird_math_ names exist for these upstream.
macro_rules! math_unary_plain {
    ($($name:ident => $name_f:ident);* $(;)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f64) -> f64 {
                libc::$name(x)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $name_f(x: f32) -> f32 {
                libc::$name_f(x)
            }
        )*
    };
}

math_unary_plain! {
    fabs => fabsf;
    floor => floorf;
    ceil => ceilf;
    trunc => truncf;
    round => roundf;
    rint => rintf;
    exp10 => exp10f;
    asinh => asinhf;
    acosh => acoshf;
    atanh => atanhf
}

macro_rules! math_binary_plain {
    ($($name:ident => $name_f:ident);* $(;)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f64, y: f64) -> f64 {
                libc::$name(x, y)
            }
            #[unsafe(no_mangle)]
            extern "C" fn $name_f(x: f32, y: f32) -> f32 {
                libc::$name_f(x, y)
            }
        )*
    };
}

math_binary_plain! {
    fmod => fmodf;
    remainder => remainderf;
    fmax => fmaxf;
    fmin => fminf;
    fdim => fdimf;
    copysign => copysignf;
    nextafter => nextafterf
}

#[unsafe(no_mangle)]
extern "C" fn nearbyint(x: f64) -> f64 {
    libc::rint(x)
}

#[unsafe(no_mangle)]
extern "C" fn nearbyintf(x: f32) -> f32 {
    libc::rintf(x)
}

#[unsafe(no_mangle)]
extern "C" fn sqrtf(x: f32) -> f32 {
    libc::sqrtf(x)
}

#[unsafe(no_mangle)]
extern "C" fn scalbn(x: f64, n: c_int) -> f64 {
    libc::scalbn(x, n)
}

#[unsafe(no_mangle)]
extern "C" fn scalbnf(x: f32, n: c_int) -> f32 {
    libc::scalbnf(x, n)
}

#[unsafe(no_mangle)]
extern "C" fn ldexp(x: f64, n: c_int) -> f64 {
    libc::ldexp(x, n)
}

#[unsafe(no_mangle)]
extern "C" fn ldexpf(x: f32, n: c_int) -> f32 {
    libc::ldexpf(x, n)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn frexp(x: f64, exponent: *mut c_int) -> f64 {
    let (fraction, e) = libc::frexp(x);
    // SAFETY: caller supplies room for one int.
    unsafe { exponent.write(e) };
    fraction
}

#[unsafe(no_mangle)]
unsafe extern "C" fn frexpf(x: f32, exponent: *mut c_int) -> f32 {
    let (fraction, e) = libc::frexpf(x);
    // SAFETY: caller supplies room for one int.
    unsafe { exponent.write(e) };
    fraction
}

#[unsafe(no_mangle)]
unsafe extern "C" fn modff(x: f32, integer: *mut f32) -> f32 {
    // SAFETY: same contract as modf, for float.
    let mut i = 0.0f32;
    let fraction = libc::modff(x, &mut i);
    // SAFETY: caller supplies room for one float.
    unsafe { integer.write(i) };
    fraction
}

#[repr(C)]
struct Timespec {
    tv_sec: c_long,
    tv_nsec: c_long,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn clock_gettime(clock: c_int, out: *mut Timespec) -> c_int {
    // CLOCK_MONOTONIC = 1. Do not misrepresent boot-relative time as UTC.
    if clock != 1 {
        set_errno(if clock == 0 { ENOSYS } else { EINVAL });
        return -1;
    }
    if out.is_null() {
        set_errno(EINVAL);
        return -1;
    }
    let (sec, nsec) = match libc::monotonic_clock() {
        Ok(time) => time,
        Err(libc::ClockError::Io) => {
            set_errno(EIO);
            return -1;
        }
        Err(libc::ClockError::InvalidRecord) => {
            set_errno(EOVERFLOW);
            return -1;
        }
    };
    // SAFETY: caller supplied a writable timespec.
    unsafe { out.write(Timespec { tv_sec: sec, tv_nsec: nsec }) };
    0
}
