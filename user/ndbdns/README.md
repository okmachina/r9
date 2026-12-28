# ndbdns

The first native userspace DNS service for r9 (#95). It speaks JetStream
9P2000, serves a root directory with one `dns` file, and sends DNS A
queries through `libc::net::dial_udp` to a numeric recursive resolver.
It is not a kernel resolver or a host proxy.

The file semantics follow Plan 9's
[ndb/dns](https://github.com/plan9foundation/plan9/blob/master/sys/src/cmd/ndb/dns.c)
(`rread`, `rwrite`, `respond`): open `/net/dns` ORDWR, write
`fixture.r9.test ip` at offset zero, then read one resource record at a
time starting at offset zero on that same fid. The record is
`owner ip<TAB>192.0.2.1` with no mandatory newline; smaller reads can
continue within a record, and reads do not cross record boundaries.
A new query replaces the previous reply; an error returns Rerror and
clears the old reply.

## Integration

Once #94 provides actual UDP transport and the boot image includes the
compiled binary:

```sh
ndbdns 10.0.2.3 &
mount -a '#s/dns' /net
```

Without an argument the service reads `dns=` and optional
`dnsdomain=` attributes from `/lib/ndb/local`. The explicit address
above is an example, not a claim that this address serves the fixture.
Single-label names receive the configured suffix; absolute names ending
in a dot bypass it. The started service can be replaced or unmounted.

The new program is built for r9's existing userspace targets via
`cargo xtask dist`, and tests run via `cargo xtask test`. The program
is deliberately not yet embedded in the boot image or advertised as
working DNS: the guest has no UDP transport, and its existing AArch64
exec smoke is red (#102). Integration must boot the real guest, mount the
service, and query an actual deterministic DNS peer through the guest
network stack; test fixtures here exercise packet and 9P behavior, not
that end-to-end milestone.

## Limits

This is an IPv4 A-only first slice: connected UDP, classic 512-byte DNS
packets, response ID/question and compression validation, and in-answer
CNAME resolution. No EDNS, TCP fallback, cache, IPv6, full ndb selection
semantics, DNSSEC, randomized transaction IDs, asynchronous flush or
retries/timeouts. The current UDP ABI has no timeout. Use a controlled
fixture/recursive peer, not untrusted production DNS. The guest allocator
also does not reclaim individual allocations; long-running service
memory management remains a separate prerequisite.

The original Plan 9 resolver uses Plan 9's C Fcall, Request, RR and
Mfile types, database and thread/lock machinery. r9 already represents
these boundaries with JetStream messages and its own libc and does not
have the original user-space C runtime. This implementation is new
Rust/JetStream glue and a bounded packet codec using the original
file contract, not an attempted direct translation of those C structs
or a claim to have ported Plan 9's full recursive ndb database.
