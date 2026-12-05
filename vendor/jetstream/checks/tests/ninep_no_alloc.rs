//! Exercises the vendored 9P2000 core with only `core` + `alloc`: a
//! frame round-trips, version negotiation refuses anything but
//! 9P2000, and a session hands out tags and records fids. Runs on the
//! host; the bare-metal build check in VENDOR.md compiles the same
//! code for the three targets.
use jetstream_9p::core::{
    self, Negotiated, Rmessage, Session, Tframe, Tmessage, VersionError,
};
use jetstream_wireformat::Data;

#[test]
fn version_frame_roundtrips() {
    let frame = Tframe { tag: core::NOTAG, msg: core::client_version(8216) };
    let mut buf = [0u8; 64];
    let n = core::encode_tframe(&frame, &mut buf).expect("encode");
    assert_eq!(n, 19, "size[4] type[1] tag[2] msize[4] version[2+6]");
    assert_eq!(
        &buf[..n],
        [
            19, 0, 0, 0, 100, 0xFF, 0xFF, 0x18, 0x20, 0, 0, 6, 0, b'9', b'P', b'2', b'0', b'0',
            b'0'
        ],
        "the bytes Plan 9's convS2M writes for a Tversion"
    );
    let (back, used) = core::decode_tframe(&buf[..n]).expect("decode");
    assert_eq!(used, n, "the whole frame is consumed");
    assert_eq!(back, frame, "the frame comes back");
}

#[test]
fn request_and_reply_roundtrip() {
    let t = Tframe {
        tag: 3,
        msg: Tmessage::Walk {
            fid: 1,
            newfid: 2,
            wname: vec!["a".into(), "b".into()],
        },
    };
    let mut buf = [0u8; 64];
    let n = core::encode_tframe(&t, &mut buf).expect("encode");
    let (back, _) = core::decode_tframe(&buf[..n]).expect("decode");
    assert_eq!(back, t, "a Twalk comes back");

    let r = jetstream_9p::core::Rframe {
        tag: 5,
        msg: Rmessage::Read { data: Data(b"hello".to_vec()) },
    };
    let n = core::encode_rframe(&r, &mut buf).expect("encode");
    let (back, _) = core::decode_rframe(&buf[..n]).expect("decode");
    assert_eq!(back, r, "an Rread comes back");
}

#[test]
fn version_negotiation() {
    let reply = Rmessage::Version { msize: 4096, version: "9P2000".into() };
    assert_eq!(
        core::negotiate_version(8216, &reply).expect("negotiate"),
        Negotiated { msize: 4096, version: "9P2000".into() },
        "the server may lower the msize"
    );
    let reply = Rmessage::Version { msize: 9000, version: "9P2000".into() };
    assert_eq!(
        core::negotiate_version(8216, &reply).err(),
        Some(VersionError::Protocol("server msize is out of range")),
        "the server may not raise it"
    );
    let reply = Rmessage::Version { msize: 4096, version: "9P2000.L".into() };
    assert_eq!(
        core::negotiate_version(8216, &reply).err(),
        Some(VersionError::Protocol("server does not speak 9P2000")),
        "9P2000.L is refused"
    );
    let reply = Rmessage::Error { ename: "unknown version".into() };
    assert_eq!(
        core::negotiate_version(8216, &reply).err(),
        Some(VersionError::Server("unknown version".into())),
        "the server's error reaches the caller"
    );
}

#[test]
fn session_tags_and_fids() {
    let mut session = Session::new();
    assert_eq!(session.next_tag(), 0, "the first tag");
    assert_ne!(session.next_tag(), core::NOTAG, "NOTAG is never handed out");
    assert!(session.alloc_fid(1), "a new fid records");
    assert!(!session.alloc_fid(1), "a duplicate does not");
    assert!(session.has_fid(1), "the fid is live");
    assert_eq!(session.fid_count(), 1, "one live fid");
    assert!(session.free_fid(1), "the fid is forgotten");
    assert!(!session.has_fid(1), "the fid is gone");
    assert!(!session.free_fid(1), "forgetting twice fails");
}
