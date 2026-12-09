//! Build the vendored codec exactly as a bare-metal library consumer does.

#![no_std]

use jetstream_9p::core::{self, Rmessage, Tframe};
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

/// Encode a 9P2000 `Tversion` frame into a caller-owned slice, and
/// report how many bytes it took, so a bare-metal build compiles the
/// vendored `jetstream_9p` core the way r9's mount client uses it.
pub fn encode_version(msize: u32, out: &mut [u8]) -> io::Result<usize> {
    let frame = Tframe { tag: core::NOTAG, msg: core::client_version(msize) };
    core::encode_tframe(&frame, out)
}

/// The message type of a 9P2000 `Tversion`, so the check crate names
/// the request type it encodes.
pub fn version_type() -> u8 {
    core::client_version(0).msg_type()
}

/// Whether a decoded 9P2000 reply is the version negotiation's answer.
pub fn is_version_reply(msg: &Rmessage) -> bool {
    matches!(msg, Rmessage::Version { .. })
}
