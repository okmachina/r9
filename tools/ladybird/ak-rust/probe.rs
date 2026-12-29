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
    // Genuine LibUnicode Rust/ICU4X calendar functions from the pinned
    // upstream crate. No C++ property helpers are fabricated. The
    // ASCII paths are inlined directly from upstream character_types.
    use libunicode_rust::{calendar, character_types};
    assert!(character_types::code_point_has_identifier_start_property(u32::from(
        std::hint::black_box(b'A') & 0x7f
    )));
    assert!(!character_types::code_point_has_identifier_start_property(u32::from(
        std::hint::black_box(b'1') & 0x7f
    )));
    assert!(character_types::code_point_has_identifier_continue_property(u32::from(
        std::hint::black_box(b'1') & 0x7f
    )));
    assert!(character_types::code_point_has_identifier_continue_property(u32::from(
        std::hint::black_box(b'_') & 0x7f
    )));
    let leap = calendar::iso_date_to_calendar_date("gregory", 2024, 2, 29);
    assert_eq!((leap.year, leap.month, leap.day), (2024, 2, 29));
    assert_eq!(leap.days_in_month, 29);
    assert!(leap.in_leap_year);
    assert_eq!(&leap.month_code[..leap.month_code_length as usize], b"M02");
    // The upstream ISO constructor intentionally converts via Rata Die;
    // an in-range day overflows into the next month.
    let normalized = calendar::iso_date_to_calendar_date("gregory", 2023, 2, 29);
    assert_eq!((normalized.year, normalized.month, normalized.day), (2023, 3, 1));
    assert_eq!(calendar::iso_date_to_calendar_date("gregory", 2023, 13, 1).day, 0);
    assert_eq!(calendar::iso_date_to_calendar_date("not-a-calendar", 2024, 2, 29).day, 0);
    // Nowruz 1403: a real non-Gregorian calculation, with round trip.
    let persian = b"persian";
    let new_year = unsafe {
        calendar::icu_iso_date_to_calendar_date(persian.as_ptr(), persian.len(), 2024, 3, 20)
    };
    assert_eq!((new_year.year, new_year.month, new_year.day), (1403, 1, 1));
    let back = unsafe {
        calendar::icu_calendar_date_to_iso_date(
            persian.as_ptr(),
            persian.len(),
            new_year.year,
            new_year.month,
            new_year.day,
        )
    };
    assert!(back.has_value);
    assert_eq!((back.iso_date.year, back.iso_date.month, back.iso_date.day), (2024, 3, 20));
    let invalid = unsafe {
        calendar::icu_calendar_date_to_iso_date(persian.as_ptr(), persian.len(), 1403, 13, 1)
    };
    assert!(!invalid.has_value);
    // Chinese New Year and a compiled-data calendar roundtrip.
    let chinese = calendar::iso_date_to_calendar_date("chinese", 2024, 2, 10);
    assert_eq!((chinese.year, chinese.month, chinese.day), (2024, 1, 1));
    let back =
        calendar::calendar_date_to_iso_date("chinese", chinese.year, chinese.month, chinese.day)
            .unwrap();
    assert_eq!((back.year, back.month, back.day), (2024, 2, 10));
    println!(
        "r9 actual LibUnicode Rust: ICU4X calendar conversions and ASCII identifier properties ok"
    );
    http_probe();
    println!("r9 actual LibHTTP Rust: header callbacks, framing and range FFI ok");
    println!(
        "r9 actual AK Rust: native zone decommit/recommit, zeroed memory, secondary stack, Unicode decode, monotonic clock ok"
    );
    libjs_abi_probe();
}

/// Actual pinned upstream `libjs_abi` (Libraries/LibJS/ABI, no_std, no
/// dependencies), byte-identical at the Ladybird pin. This exercises the
/// ABI values/types the interpreter, runtime, JIT and C++ API must agree
/// on; it does not execute any JavaScript. Inputs go through `black_box`
/// so the checks run at guest runtime, not at compile time.
fn libjs_abi_probe() {
    use libjs_abi::direct_getter::{ClassIdRange, DirectGetterField, FieldKind};
    use libjs_abi::feedback::{arith_feedback, value_feedback};
    use libjs_abi::helper_call::{HelperCall, HelperOperand, HelperResult, NO_COLLECTION};
    use libjs_abi::host_member::NodeClassIds;
    use libjs_abi::locations::Locations;
    use libjs_abi::{Builtin, CompletionType, PutKind, atomics, number, register, value};

    // NaN-boxed value tags: booleans differ only in the low bit, the tag
    // is the top 16 bits, cell tags carry the is-cell pattern, and the
    // canonical NaN really is a NaN.
    let true_value = core::hint::black_box(value::TRUE_VALUE);
    let false_value = core::hint::black_box(value::FALSE_VALUE);
    assert_eq!(true_value, false_value | 1);
    assert_eq!(true_value >> value::TAG_SHIFT, value::BOOLEAN_TAG);
    assert_eq!(
        core::hint::black_box(value::OBJECT_TAG) & value::IS_CELL_PATTERN,
        value::IS_CELL_PATTERN
    );
    assert_ne!(value::UNDEFINED_VALUE, value::NULL_VALUE);
    assert_ne!(value::EMPTY_VALUE, value::UNDEFINED_VALUE);
    assert!(f64::from_bits(core::hint::black_box(value::CANON_NAN_BITS)).is_nan());
    assert_eq!(f64::from_bits(value::POSITIVE_INFINITY_BITS), f64::INFINITY);
    assert_eq!(core::hint::black_box(number::MAX_SAFE_INTEGER), 9_007_199_254_740_991.0);
    // Atomics.isLockFree sizes: 4-byte is always lock-free.
    assert_ne!(core::hint::black_box(atomics::LOCK_FREE_SIZES) & (1 << 4), 0);
    assert_eq!(register::RESERVED_REGISTER_COUNT, register::SAVED_LEXICAL_ENVIRONMENT + 1);
    assert_eq!(NO_COLLECTION, value::EMPTY_VALUE | 1);

    // Every builtin id round-trips through from_u8; one past the end and
    // 255 do not name a builtin.
    let count = core::hint::black_box(Builtin::ALL.len());
    assert!(count > 0 && count < 256);
    for (index, builtin) in Builtin::ALL.iter().enumerate() {
        assert_eq!(Builtin::from_u8(index as u8), Some(*builtin));
        assert_eq!(*builtin as usize, index);
    }
    assert_eq!(Builtin::from_u8(count as u8), None);
    assert_eq!(Builtin::from_u8(u8::MAX), None);
    assert!(Builtin::ALL.contains(&Builtin::MathRandom));

    // Abstract-location set algebra, as the JIT passes use it.
    let named = core::hint::black_box(Locations::NAMED);
    assert!(named.intersects(Locations::SHAPES));
    assert!(named.intersects(Locations::NAMED_SLOTS));
    assert!(!named.intersects(Locations::ELEMENTS_AND_COUNTS));
    assert!(Locations::SYNCHRONIZED.intersects(Locations::BUFFER_BYTES));
    assert!(Locations::SYNCHRONIZED.intersects(Locations::DATES));
    assert!(!Locations::SYNCHRONIZED.intersects(Locations::FRAME));
    assert!(Locations::ALL.intersects(Locations::RANDOM_GENERATOR));
    assert!(Locations::NONE.is_empty());
    let mut writes = Locations::FRAME;
    writes |= Locations::ELEMENTS;
    assert!(writes.intersects(Locations::ELEMENTS_AND_COUNTS));
    assert!(!writes.is_empty());

    // Helper-call descriptor: a trailing Values operand is fed from the
    // input after the receiver and the fixed arguments.
    let variadic = HelperCall {
        receiver: HelperOperand::Value,
        arguments: &[HelperOperand::Value, HelperOperand::Values],
        result: HelperResult::Value,
        reads: Locations::NAMED,
        writes: Locations::NONE,
        extra_arguments_are_observable: false,
        declines_for_whole_kinds: false,
        reads_stack_frames: false,
    };
    assert_eq!(core::hint::black_box(variadic).values_input(), Some(2));
    let fixed = HelperCall { arguments: &[HelperOperand::Int32 { absent: Some(0) }], ..variadic };
    assert_eq!(core::hint::black_box(fixed).values_input(), None);

    // Direct-getter field descriptors and node class-id ranges.
    let flag = DirectGetterField::flag(core::hint::black_box(16), 0b100);
    assert_eq!(flag.offset, 16);
    assert_eq!(flag.mask, 0b100);
    assert!(!flag.kind.is_wrapper());
    let pointer = DirectGetterField::immutable(24, FieldKind::Pointer);
    assert!(pointer.immutable && pointer.kind.is_wrapper());
    let ids = NodeClassIds::new(ClassIdRange { offset: 8, first: 10, last: 13 });
    assert!(ids.contains(core::hint::black_box(10)));
    assert!(ids.contains(13));
    assert!(!ids.contains(9));
    assert!(!ids.contains(14));

    // Feedback bit sets and shared enum discriminants.
    assert_eq!(arith_feedback::SAW_INT32, arith_feedback::INT32 | arith_feedback::INT32_OVERFLOW);
    assert_eq!(arith_feedback::NON_NUMERIC & arith_feedback::INT32, 0);
    assert_ne!(value_feedback::OBJECT & value_feedback::OTHER_MASK, value_feedback::OBJECT);
    assert_eq!(core::hint::black_box(PutKind::Own) as u32, 4);
    assert_eq!(core::hint::black_box(CompletionType::Throw) as u32, 5);

    println!(
        "r9 actual libjs_abi: NaN-box tags, builtin ids, locations, helper-call and direct-getter descriptors ok (no JS executed)"
    );
}

fn http_probe() {
    use ak::Span;
    use core::ffi::c_void;
    use libhttp_rust::ffi::*;

    let token = |value: &[u8]| http_is_token(Span::new(value));
    assert!(token(b"Content-Type"));
    assert!(!token(b"Content Type"));
    assert!(!token(b""));
    assert!(http_is_header_value(Span::new(b"text/html")));
    assert!(!http_is_header_value(Span::new(b"x\r\ny")));
    assert!(!http_is_header_value(Span::new(b"x\0y")));
    assert!(!http_is_header_value(Span::new(b" x")));
    let normalized = http_normalize_header_value(Span::new(b" \ttext/html\t "));
    assert_eq!((normalized.offset, normalized.length), (2, 9));
    let empty = http_normalize_header_value(Span::new(b" \t "));
    assert_eq!((empty.offset, empty.length), (0, 0));
    assert!(http_is_forbidden_request_header(Span::new(b"HOST"), Span::new(b"example.test")));
    assert!(!http_is_forbidden_request_header(Span::new(b"X-r9"), Span::new(b"ok")));
    assert!(http_is_forbidden_response_header_name(Span::new(b"Set-Cookie")));

    unsafe extern "C" fn bytes_callback(ctx: *mut c_void, bytes: Span<'_, u8>) {
        // SAFETY: the caller supplies a live Vec and the upstream callback
        // lends each span only for the call, so copy rather than store it.
        unsafe { &mut *ctx.cast::<Vec<Vec<u8>>>() }.push(bytes.as_slice().to_vec());
    }
    let mut values: Vec<Vec<u8>> = Vec::new();
    let ctx = (&raw mut values).cast::<c_void>();
    assert!(unsafe {
        http_extract_header_values(
            Span::new(b"Access-Control-Allow-Methods"),
            Span::new(b" GET, POST "),
            ctx,
            bytes_callback,
        )
    });
    assert_eq!(values, [b"GET".to_vec(), b"POST".to_vec()]);
    values.clear();
    assert!(!unsafe {
        http_extract_header_values(
            Span::new(b"Access-Control-Allow-Methods"),
            Span::new(b"GET, bad token"),
            ctx,
            bytes_callback,
        )
    });
    assert!(values.is_empty());

    let make_header = |name: &'static [u8], value: &'static [u8]| FfiHeader {
        name: Span::new(name),
        value: Span::new(value),
    };
    let valid = [make_header(b"Content-Length", b"80"), make_header(b"content-length", b"80")];
    let length = http_header_list_extract_length(Span::new(&valid));
    assert!(matches!(length.extraction, FfiExtraction::Value));
    assert_eq!(length.length, 80);
    let conflicting =
        [make_header(b"Content-Length", b"80"), make_header(b"Content-Length", b"81")];
    assert!(matches!(
        http_header_list_extract_length(Span::new(&conflicting)).extraction,
        FfiExtraction::Failure
    ));
    let malformed = [make_header(b"Content-Length", b"8x")];
    // Fetch's extracted length is Null for invalid digits; a transport
    // must also check header presence and reject malformed framing.
    assert!(matches!(
        http_header_list_extract_length(Span::new(&malformed)).extraction,
        FfiExtraction::Null
    ));
    let valid_range = http_parse_single_range_header_value(Span::new(b"bytes=1-5"), false);
    assert!(valid_range.is_valid && valid_range.has_start && valid_range.has_end);
    assert_eq!((valid_range.start, valid_range.end), (1, 5));
    let suffix = http_parse_single_range_header_value(Span::new(b"bytes=-8"), false);
    assert!(suffix.is_valid && !suffix.has_start && suffix.has_end);
    assert_eq!(suffix.end, 8);
    assert!(!http_parse_single_range_header_value(Span::new(b"bytes=5-1"), false).is_valid);
    assert!(!http_parse_single_range_header_value(Span::new(b"bytes=1-2,3-4"), false).is_valid);

    type Headers = Vec<(Vec<u8>, Vec<u8>)>;
    unsafe extern "C" fn header_callback(
        ctx: *mut c_void,
        name: Span<'_, u8>,
        value: Span<'_, u8>,
    ) {
        // SAFETY: a live Headers vector is borrowed by this callback.
        unsafe { &mut *ctx.cast::<Headers>() }
            .push((name.as_slice().to_vec(), value.as_slice().to_vec()));
    }
    let entries = [
        make_header(b"X-r9", b"a"),
        make_header(b"x-R9", b"b"),
        make_header(b"Set-Cookie", b"x=1"),
        make_header(b"set-cookie", b"y=2"),
    ];
    let mut combined = Headers::new();
    unsafe {
        http_header_list_sort_and_combine(
            Span::new(&entries),
            (&raw mut combined).cast(),
            header_callback,
        );
    };
    assert_eq!(
        combined,
        [
            (b"set-cookie".to_vec(), b"x=1".to_vec()),
            (b"set-cookie".to_vec(), b"y=2".to_vec()),
            (b"x-r9".to_vec(), b"a, b".to_vec()),
        ]
    );
}
