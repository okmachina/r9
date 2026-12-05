//! Build the vendored codec exactly as a bare-metal library consumer does.

#![no_std]

use jetstream_wireformat::{JetStreamWireFormat, WireFormat, io};

#[derive(JetStreamWireFormat)]
struct Header {
    tag: u16,
    size: u32,
}

/// Encode one fixed-size header into a caller-owned slice.
pub fn encode_header(tag: u16, size: u32, mut out: &mut [u8]) -> io::Result<()> {
    Header { tag, size }.encode(&mut out)
}
