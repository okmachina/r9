# Native nonconsuming read readiness (#152, #167)

The new r9-native `WAITREAD` syscall (53) takes a descriptor bitmask
and a signed millisecond timeout. It returns the ready subset; zero
means the timeout expired, and -1 is an error (see errstr).
Open readable pipe data channels, native /net TCP/UDP data and TCP listen
channels opt in. A generic mounted 9P file, directory, console, /net
ctl/status file or other unsupported device is rejected, even when
another requested fd is ready.

- Bits 0–15 correspond to the current descriptor table. Empty and
  out-of-range masks are rejected. The kernel holds references to the
  channels captured at entry; a concurrently recycled fd cannot
  substitute a different file during the wait.
- Timeout 0 is a snapshot, -1 waits indefinitely, and 1 through
  4294967295 ms uses a fixed monotonic deadline. Wakes from unrelated
  queue changes do not restart the timeout.
- Ready means a nonempty read can return data, a datagram (including
  zero-length datagrams), a pending accepted TCP id, EOF or a read
  error. Nothing is consumed, and offsets are not changed. Another
  reader can still consume data first: readiness is not a reservation.
- Snapshot and already-ready calls do not allocate a waiting slot,
  even when all 64 sleep registrations are occupied.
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
The implementation broadcasts queue/conversation changes to a bounded
64-entry registry on the uniprocessor; unsupported devices remain
explicit. Pipe and loopback /net waits are entirely notification-driven.

The existing external GENET receive medium is genuinely polled.
A scan watching such a channel processes at most eight NIC packets
through the existing IP input path (not an application read), then
re-scans. When still empty, WAITREAD sleeps until the earlier of
the original absolute deadline or a 1 ms NIC progress deadline.
Only these polled external waits require a periodic wake; cancellation
still notifies through the same registry. There is no persistent
helper process, or polling for local pipes/loopback. This is a bridge
until the driver has interrupt-driven receive progress.

Follow-ups: interrupt-driven NIC receive, per-device registration
and filtering for scale, C ABI/notifier conversion and independent
readiness contracts for appropriate remote file servers. This does
not interrupt arbitrary blocking reads, implement POSIX poll, or
bring up threads.
