# Nonconsuming pipe read readiness (#152)

The new r9-native `WAITREAD` syscall (53) takes a descriptor bitmask
and a signed millisecond timeout. It returns the ready subset; zero
means the timeout expired, and -1 is an error (see errstr).
Only open readable pipe data channels opt in. A generic mounted 9P
file, directory, console or network fd has no readiness contract yet
and is rejected, even when another requested fd is ready.

- Bits 0–15 correspond to the current descriptor table. Empty and
  out-of-range masks are rejected. The kernel holds references to the
  channels captured at entry; a concurrently recycled fd cannot
  substitute a different file during the wait.
- Timeout 0 is a snapshot, -1 waits indefinitely, and 1 through
  4294967295 ms uses a fixed monotonic deadline. Wakes from unrelated
  queue changes do not restart the timeout.
- Ready means a nonempty read can return data, EOF or an error.
  Nothing is consumed, and offsets are not changed. Another reader
  can still consume data first: readiness is not a reservation.
- A caller can include a dedicated wake/cancel pipe in the mask.
  Writing a byte (or closing the other end) wakes the wait and reports
  that bit. The owner decides what to do and drains the pipe itself.
  No helper process consumes the watched stream.

This is new r9 integration built on the already ported Plan 9 qio,
Rendez and tsleep rather than a Linux poll/select emulation. Each
waiting process gets its own Rendez, registered before the first scan;
a latched atomic notification prevents publication between the scan
and sleep from being lost. Queue writes wake before flow-control
sleep, and hangup/close wake while preserving normal EOF behavior.
The first implementation broadcasts queue changes to a bounded
64-entry registry on the uniprocessor; unsupported devices remain
explicit. No periodic polling or helper timers/processes.

Follow-ups: native /net TCP/UDP (including external NIC progress),
per-device registration/filtering for scale, C ABI integration and
notifier conversion, and independent readiness contracts for
appropriate remote file servers. This does not interrupt arbitrary
blocking reads, implement POSIX poll, or bring up threads.
