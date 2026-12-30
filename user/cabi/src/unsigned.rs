//! C-locale integer conversion for the native C ABI.
//! The reader supplies one byte at a time from a NUL-terminated string;
//! no allocation or host locale is involved.

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Conversion {
    InvalidBase,
    NoDigits,
    Value { value: u64, end: usize, overflow: bool },
}

fn digit(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some(u32::from(byte - b'0')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 10),
        b'A'..=b'Z' => Some(u32::from(byte - b'A') + 10),
        _ => None,
    }
}

/// Implements the subject sequence of ISO C strtoull. The reader must make
/// the terminating NUL available, but this routine never reads past it.
pub(super) fn parse(byte_at: impl FnMut(usize) -> u8, base: i32) -> Conversion {
    parse_integer(byte_at, base, false)
}

/// Signed long conversion returns the two's-complement bits of the i64 value.
/// All supported r9 C ABIs use 64-bit long.
pub(super) fn parse_signed(byte_at: impl FnMut(usize) -> u8, base: i32) -> Conversion {
    parse_integer(byte_at, base, true)
}

fn parse_integer(mut byte_at: impl FnMut(usize) -> u8, base: i32, signed: bool) -> Conversion {
    if base != 0 && !(2..=36).contains(&base) {
        return Conversion::InvalidBase;
    }

    let mut i = 0;
    // The C locale also treats vertical tab as whitespace (unlike
    // Rust's ASCII whitespace predicate).
    while matches!(byte_at(i), b' ' | b'\t'..=b'\r') {
        i += 1;
    }
    let negative = byte_at(i) == b'-';
    if negative || byte_at(i) == b'+' {
        i += 1;
    }

    let mut radix = base as u32;
    if byte_at(i) == b'0' {
        // A 0x prefix is part of the subject sequence only if a hex
        // digit follows it; otherwise the initial zero remains a digit.
        if (radix == 0 || radix == 16)
            && matches!(byte_at(i + 1), b'x' | b'X')
            && digit(byte_at(i + 2)).is_some_and(|d| d < 16)
        {
            radix = 16;
            i += 2;
        } else if radix == 0 {
            radix = 8;
        }
    } else if radix == 0 {
        radix = 10;
    }

    let limit = if signed { i64::MAX as u64 + u64::from(negative) } else { u64::MAX };
    let start = i;
    let mut value = 0u64;
    let mut overflow = false;
    while let Some(d) = digit(byte_at(i)).filter(|&d| d < radix) {
        if !overflow {
            match value.checked_mul(u64::from(radix)).and_then(|v| v.checked_add(u64::from(d))) {
                Some(v) if v <= limit => value = v,
                _ => overflow = true,
            }
        }
        // On overflow, still consume the complete subject sequence.
        i += 1;
    }
    if i == start {
        Conversion::NoDigits
    } else {
        Conversion::Value {
            value: if overflow {
                if signed && negative { limit.wrapping_neg() } else { limit }
            } else if negative {
                value.wrapping_neg()
            } else {
                value
            },
            end: i,
            overflow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(s: &[u8], base: i32) -> Conversion {
        assert_eq!(s.last(), Some(&0));
        parse(|index| s[index], base)
    }

    fn value(value: u64, end: usize) -> Conversion {
        Conversion::Value { value, end, overflow: false }
    }

    #[test]
    fn c_locale_base_and_prefix() {
        assert_eq!(convert(b" \t\r\n\x0b\x0c+0XfF!\0", 0), value(255, 11));
        assert_eq!(convert(b"0778\0", 0), value(63, 3));
        assert_eq!(convert(b"0x\0", 0), value(0, 1));
        assert_eq!(convert(b"0Xg\0", 16), value(0, 1));
        assert_eq!(convert(b"0xA\0", 10), value(0, 1));
        assert_eq!(convert(b"0b1\0", 0), value(0, 1)); // C17, no C23 prefix
        for base in 2..=36 {
            assert_eq!(convert(b"11\0", base), value((base + 1) as u64, 2));
        }
        assert_eq!(convert(b"zZ\0", 36), value(1295, 2));
    }

    #[test]
    fn no_conversion_and_invalid_base() {
        for input in [b"\0".as_slice(), b"  -\0", b"+z\0", b"\xff\0"] {
            assert_eq!(convert(input, 10), Conversion::NoDigits);
        }
        for base in [i32::MIN, -1, 1, 37, i32::MAX] {
            assert_eq!(parse(|_| panic!("invalid base read input"), base), Conversion::InvalidBase);
        }
    }

    #[test]
    fn signed_range_and_subject_sequence() {
        let signed = |s: &[u8], base| parse_signed(|i| s[i], base);
        assert_eq!(signed(b"9223372036854775807\0", 10), value(i64::MAX as u64, 19));
        assert_eq!(signed(b"-9223372036854775808\0", 10), value(i64::MIN as u64, 20));
        assert_eq!(signed(b" -0x2a!\0", 0), value((-42i64) as u64, 6));
        assert_eq!(signed(b"  -z\0", 10), Conversion::NoDigits);
        assert_eq!(signed(b"0x\0", 16), value(0, 1));
        assert_eq!(
            signed(b"922337203685477580800!\0", 10),
            Conversion::Value { value: i64::MAX as u64, end: 21, overflow: true }
        );
        assert_eq!(
            signed(b"-922337203685477580900!\0", 10),
            Conversion::Value { value: i64::MIN as u64, end: 22, overflow: true }
        );
        assert_eq!(parse_signed(|_| panic!("invalid base read input"), 1), Conversion::InvalidBase);
    }

    #[test]
    fn range_sign_and_complete_consumption() {
        assert_eq!(convert(b"18446744073709551615\0", 10), value(u64::MAX, 20));
        assert_eq!(convert(b"-18446744073709551615\0", 10), value(1, 21));
        assert_eq!(convert(b"-1\0", 0), value(u64::MAX, 2));
        assert_eq!(convert(b"0xffffffffffffffff\0", 0), value(u64::MAX, 18));
        assert_eq!(
            convert(b"-18446744073709551616000!\0", 10),
            Conversion::Value { value: u64::MAX, end: 24, overflow: true }
        );
        assert_eq!(
            convert(b"0x10000000000000000!\0", 0),
            Conversion::Value { value: u64::MAX, end: 19, overflow: true }
        );
    }
}
