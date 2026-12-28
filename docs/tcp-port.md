# Native external TCP port: first client slice

Source: [Plan 9 tcp.c at ed1a9c21e3297d7497a48053d33683375c75fbb4](https://github.com/plan9foundation/plan9/blob/ed1a9c21e3297d7497a48053d33683375c75fbb4/sys/src/9/ip/tcp.c).
The original file was successfully translated using **c2rust 0.22.1** with
Clang/LLVM 18.1.8, real Plan 9 headers, and the repository's
`tools/libclang-fix/fix-anon-refs.py` (35 affected members in
`pc/dat.h`, `port/portdat.h`, and `ip/ip.h`). The transpiler build
used isolated stable Rust 1.79.0 for its older locked dependencies; r9
itself uses the pinned nightly. The Plan 9 compiler intrinsic USED(x)
was adapted to ((void)(x)) rather than inventing a header. Clang parsed
the source; c2rust generated 6,317 lines (scratch only).

The translation is a starting point, not a committed kernel. Cleanup
follows C2RUST.md: no raw C compound types or duplicate Conv, no C ABI,
no unsafe pointers, no translated file committed verbatim.

| Original translated routines | This subset of r9 |
| --- | --- |
| seq_lt/seq_le/seq_gt | tcpflow modular comparisons and ACK range |
| tcprxmit/tcptimeout | resend unacknowledged part of one segment, bounded exponential retry while polling |
| tcptrim/addreseq/getreseq | owned ordered reassembly with duplicate trim, window/segment cap and in-sequence FIN |
| procsyn/tcpiput/tcpoutput | external client handshake and ACK/data path using existing Conv, netwire, and GENET medium |

This deliberately preserves the existing loopback code and limits
external TCP to a connected client at the configured QEMU peer.
The native file ABI remains clone/ctl/data, not a socket proxy.
One conservative MSS (536 bytes) at a time avoids implementing a second
congestion-control algorithm. Outstanding gaps include real congestion
control, window persist/scaling, RTT-estimated timeout, complete FIN
retransmission/TIME_WAIT, TCP options, ICMP, routing and external DNS.
Do not present this as a production internet stack.

Tests: modular sequence wrap, lost SYN and data ACK via a simulated
medium, out-of-order and overlapping duplicate data/FIN, and bounded
receive queue. The network smoke lane additionally uses a real external
TCP peer via QEMU GENET: the guest writes 1600 bytes through /net files,
verifies all transformed response bytes, reads EOF and closes. Existing
raw and native UDP exchange and ordinary guest smoke remain required.
