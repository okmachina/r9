//! Convert the real Plan 9 #c/time counter and frequency to monotonic time.
//! The wall clock fields are not used: r9 has no verified UTC clock yet.

/// Parse exactly four whitespace-delimited decimal fields. The first two
/// can be signed (the user can set the wall clock offset); the hardware
/// count and frequency must be unsigned.
pub(crate) fn monotonic_time(text: &[u8]) -> Option<(i64, i64)> {
    let text = core::str::from_utf8(text).ok()?;
    let mut fields = text.split_ascii_whitespace();
    fields.next()?.parse::<i128>().ok()?;
    fields.next()?.parse::<i128>().ok()?;
    let ticks = fields.next()?.parse::<u64>().ok()?;
    let freq = fields.next()?.parse::<u64>().ok()?;
    if fields.next().is_some() || freq == 0 {
        return None;
    }
    let seconds = i64::try_from(ticks / freq).ok()?;
    // u128 keeps the fractional conversion exact even at an unusual
    // counter frequency. No floating point or wall-time offset.
    let nanos = (u128::from(ticks % freq) * 1_000_000_000) / u128::from(freq);
    Some((seconds, i64::try_from(nanos).ok()?))
}

/// A failed native monotonic clock read. UTC is not provided by this device.
#[cfg(any(target_os = "none", target_os = "r9"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockError {
    Io,
    InvalidRecord,
}

/// Read one complete Plan 9 #c/time snapshot and derive boot-relative time.
#[cfg(any(target_os = "none", target_os = "r9"))]
pub fn monotonic_clock() -> Result<(i64, i64), ClockError> {
    use crate::{OREAD, close, open, read};
    let fd = open(c"#c/time", OREAD);
    if fd < 0 {
        return Err(ClockError::Io);
    }
    let mut buf = [0_u8; 128];
    let n = read(fd, &mut buf);
    let closed = close(fd);
    if n != 78 || closed < 0 {
        return Err(ClockError::Io);
    }
    monotonic_time(&buf[..78]).ok_or(ClockError::InvalidRecord)
}

// Restricted Rust std Instant uses the same verified native clock, without
// exporting the boot-relative counter as UTC.
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_std_monotonic_clock(seconds: *mut u64, nanos: *mut u32) -> bool {
    if seconds.is_null() || nanos.is_null() {
        return false;
    }
    let Ok((sec, ns)) = monotonic_clock() else {
        return false;
    };
    let (Ok(sec), Ok(ns)) = (u64::try_from(sec), u32::try_from(ns)) else {
        return false;
    };
    if ns >= 1_000_000_000 {
        return false;
    }
    // SAFETY: the std PAL passes two distinct, properly aligned, live
    // writable variables. No output is written on failure.
    unsafe {
        seconds.write(sec);
        nanos.write(ns);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_ignores_wall_adjustments_and_normalizes() {
        assert_eq!(monotonic_time(b" 2 2500000000 2500 1000 "), Some((2, 500_000_000)));
        assert_eq!(monotonic_time(b" -19 -19000000000 2500 1000 "), Some((2, 500_000_000)));
        assert_eq!(monotonic_time(b" 0 0 1 3 "), Some((0, 333_333_333)));
        assert_eq!(
            monotonic_time(b" 0 0 18446744073709551614 18446744073709551615 "),
            Some((0, 999_999_999))
        );
    }

    #[test]
    fn rejects_malformed_and_unrepresentable_time() {
        for input in [
            &b""[..],
            b"0 0 10",
            b"0 0 10 0",
            b"0 0 -10 10",
            b"0 0 10 10 extra",
            b"0 0 18446744073709551615 1",
            b"garbage 0 10 10",
        ] {
            assert_eq!(monotonic_time(input), None);
        }
    }
}
