# Native HTTP file client (#251)

This is **r9 transport code**, not upstream LibRequests or an integrated
Ladybird WebContent runtime. It uses the pinned real LibHTTP C++ method,
status and token code plus the pinned upstream C++ Header validation/
normalization wrappers over the real generated libhttp_rust FFI. The retired #196 experimental token shim is not used.

* The mixed C++ guest borrows a process-local owner of the existing Rust
  `libc::net::TcpConnection`. The owner exclusively holds the native
  ctl/data file handles, and closes data then ctl as on the Rust side.
  No new socket, descriptor-passing protocol, global registry or
  inter-process pointer is introduced. The DNS query is made to the
  mounted `/net/dns` JetStream 9P file service using a zero-offset write
  and read; the TCP connection uses the native `/net/tcp/clone`,
  conversation ctl and data files. The shell's mounted private
  namespace is inherited at execution.
* Accept GET/HEAD and HTTP/1.0 or HTTP/1.1 final responses only. No request
  bodies, redirect following, TLS, cookie/cache integration, IPv6 or
  URL/IDNA parsing. Only status/body are returned by this initial client;
  browser-facing HeaderList delivery remains to be integrated. DNS names may end in a root dot; malformed numeric
  IPv4-like strings (including leading zeros and a root dot) cannot
  fall through into DNS. Request targets are bounded origin-form ASCII
  paths, controls/spaces/fragments refused.
* Read headers and aggregate chunk/trailer metadata up to 64 KiB,
  body up to 4 MiB. Strict CRLF; actual upstream header token/normalization
  and field-value validation plus wire-level control rejection. Reject
  all duplicate/malformed Content-Length, any TE+CL, and any transfer
  coding other than one exact case-insensitive chunked token. A HEAD or
  304 length is validated metadata, not an allocation. 204 carries no
  framing. Chunked parsing is incremental, checks each size before
  appending, and accepts a strict token or quoted-value extension subset;
  unsupported syntax and malformed/framing trailers are rejected. An
  EOF-framed body exactly at the cap uses a final one-byte probe; over-cap
  data is rejected before allocation.
* A complete fixed/chunked/bodyless response returns without waiting
  for EOF. Already buffered surplus bytes are errors; bytes arriving
  later cannot be inspected without waiting. Connections are always
  closed and never reused, so late data cannot poison another response.
  There is no caller-controlled/read deadline on native TCP yet; this
  is still a blocking prototype, not safe to expose as an unbounded
  general-purpose browser request service. TLS is tracked separately.

The boot-only std-smoke guest first exercises the parser with fragmented
and malformed input, including generated 4 MiB EOF tests. After the shell
mounts the real DNS service, it executes `stdhttp network` from the boot
tree. This performs real guest-to-guest DNS and HTTP transactions through
native files (fixed, EOF, chunked, status 404, HEAD and malformed routes).
The markers are exact native CI assertions in both entropy lanes.
The boot executable is registered only for std-smoke. This headless
client has no user-visible frame; it does not prove rendering.
