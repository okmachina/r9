// r9 has a native monotonic counter but no verified wall clock.
use super::Duration;

pub(super) fn monotonic() -> Duration {
    let (seconds, nanos) =
        r9_native::monotonic_clock().expect("native monotonic clock unavailable");
    Duration::from_saturated_nanoseconds(i128::from(seconds) * 1_000_000_000 + i128::from(nanos))
}

pub(super) fn monotonic_coarse() -> Duration {
    monotonic()
}

pub(super) fn realtime() -> Duration {
    // Do not use the boot-relative time as UTC.
    panic!("native UTC clock unavailable")
}
