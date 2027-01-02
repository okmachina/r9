//! Producer-neutral reader for the existing v1 completed surface projection.
//! A caller supplies a previously authorized context export; this crate never
//! grants authority, discovers a global service, or opens a writable file.
#![no_std]
extern crate alloc;

use alloc::vec::Vec;
use core::num::NonZeroU64;

const MAX_METADATA: usize = 512;
const MAX_DIMENSION: u32 = 2048;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const READ_CHUNK: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Io,
    Malformed,
    TooLarge,
    Stale,
    Inactive,
    Truncated,
    Trailing,
    InvalidPixel,
    Allocation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Generation(NonZeroU64);
impl Generation {
    pub const fn new(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelFormat {
    Rgba8888,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PngState {
    Lazy,
    Ready,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextState {
    Active,
    Retiring,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    width: u32,
    height: u32,
    stride: u32,
    bytes: usize,
}
impl Extent {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 {
            return Err(Error::Malformed);
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(Error::TooLarge);
        }
        let stride = width.checked_mul(4).ok_or(Error::TooLarge)?;
        let bytes = stride.checked_mul(height).ok_or(Error::TooLarge)?;
        let bytes = usize::try_from(bytes).map_err(|_| Error::TooLarge)?;
        if bytes > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(Self { width, height, stride, bytes })
    }

    pub const fn width(self) -> u32 {
        self.width
    }
    pub const fn height(self) -> u32 {
        self.height
    }
    pub const fn stride(self) -> u32 {
        self.stride
    }
    pub const fn bytes(self) -> usize {
        self.bytes
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextInfo {
    pub latest: Option<Generation>,
    pub desired: Option<Extent>,
    pub staging: Option<Generation>,
    pub sequence: u64,
    pub state: ContextState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameInfo {
    pub generation: Generation,
    pub extent: Extent,
    pub format: PixelFormat,
    pub png: PngState,
    pub commit_time: u64,
}

/// Strictly bounded ASCII records; literal order and number of fields are
/// part of v1. No trim, whitespace normalization, signed or hex integers.
fn fields(line: &[u8]) -> Result<impl Iterator<Item = &str>, Error> {
    if line.len() > MAX_METADATA {
        return Err(Error::TooLarge);
    }
    let line = line.strip_suffix(b"\n").ok_or(Error::Malformed)?;
    if !line.iter().all(|b| (b' '..=b'~').contains(b)) {
        return Err(Error::Malformed);
    }
    let mut fields = core::str::from_utf8(line).map_err(|_| Error::Malformed)?.split(' ');
    if fields.next() != Some("v1") {
        return Err(Error::Malformed);
    }
    Ok(fields)
}

fn field<'a>(fields: &mut impl Iterator<Item = &'a str>, key: &str) -> Result<&'a str, Error> {
    let (name, value) = fields.next().and_then(|s| s.split_once('=')).ok_or(Error::Malformed)?;
    if name != key || value.is_empty() {
        return Err(Error::Malformed);
    }
    Ok(value)
}

fn number(value: &str) -> Result<u64, Error> {
    if value.is_empty() {
        return Err(Error::Malformed);
    }
    value.bytes().try_fold(0u64, |n, b| {
        if !b.is_ascii_digit() {
            return Err(Error::Malformed);
        }
        n.checked_mul(10).and_then(|n| n.checked_add(u64::from(b - b'0'))).ok_or(Error::Malformed)
    })
}

fn dimension(value: &str) -> Result<u32, Error> {
    u32::try_from(number(value)?).map_err(|_| Error::TooLarge)
}

fn done(mut fields: impl Iterator<Item = impl Sized>) -> Result<(), Error> {
    if fields.next().is_none() { Ok(()) } else { Err(Error::Malformed) }
}

impl ContextInfo {
    pub fn parse(line: &[u8]) -> Result<Self, Error> {
        let mut f = fields(line)?;
        let latest = Generation::new(number(field(&mut f, "latest")?)?);
        let (w, h) = field(&mut f, "desired")?.split_once('x').ok_or(Error::Malformed)?;
        let (w, h) = (dimension(w)?, dimension(h)?);
        let desired = if (w, h) == (0, 0) { None } else { Some(Extent::new(w, h)?) };
        let staging = Generation::new(number(field(&mut f, "staging")?)?);
        let sequence = number(field(&mut f, "seq")?)?;
        let state = match field(&mut f, "state")? {
            "active" => ContextState::Active,
            "retiring" => ContextState::Retiring,
            "error" => ContextState::Error,
            _ => return Err(Error::Malformed),
        };
        done(f)?;
        Ok(Self { latest, desired, staging, sequence, state })
    }
}

impl FrameInfo {
    /// Write the canonical v1 record without changing its meaning.
    pub fn write_record(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        let format = match self.format {
            PixelFormat::Rgba8888 => "RGBA8888",
        };
        let png = match self.png {
            PngState::Lazy => "lazy",
            PngState::Ready => "ready",
            PngState::Unsupported => "unsupported",
        };
        writeln!(
            out,
            "v1 generation={} width={} height={} stride={} format={} bytes={} png={} commit-time={}",
            self.generation.get(),
            self.extent.width(),
            self.extent.height(),
            self.extent.stride(),
            format,
            self.extent.bytes(),
            png,
            self.commit_time
        )
    }

    /// The trusted kernel scanout resource consumes one exact v1 record
    /// followed by its pixel bytes in a single device write, not IPC.
    /// The sink independently validates geometry, generation and pixels
    /// before physical stores. Never scan more than the bounded metadata.
    pub fn split_device_write(bytes: &[u8]) -> Result<(Self, &[u8]), Error> {
        let prefix = &bytes[..bytes.len().min(MAX_METADATA)];
        let end = prefix.iter().position(|&b| b == b'\n').ok_or(Error::Malformed)? + 1;
        let (record, pixels) = bytes.split_at(end);
        let info = Self::parse(record)?;
        match pixels.len().cmp(&info.extent.bytes()) {
            core::cmp::Ordering::Less => Err(Error::Truncated),
            core::cmp::Ordering::Greater => Err(Error::Trailing),
            core::cmp::Ordering::Equal => Ok((info, pixels)),
        }
    }

    pub fn parse(line: &[u8]) -> Result<Self, Error> {
        let mut f = fields(line)?;
        let generation =
            Generation::new(number(field(&mut f, "generation")?)?).ok_or(Error::Malformed)?;
        let width = dimension(field(&mut f, "width")?)?;
        let height = dimension(field(&mut f, "height")?)?;
        let extent = Extent::new(width, height)?;
        if number(field(&mut f, "stride")?)? != u64::from(extent.stride()) {
            return Err(Error::Malformed);
        }
        let format = match field(&mut f, "format")? {
            "RGBA8888" => PixelFormat::Rgba8888,
            _ => return Err(Error::Malformed),
        };
        if number(field(&mut f, "bytes")?)? != extent.bytes() as u64 {
            return Err(Error::Malformed);
        }
        let png = match field(&mut f, "png")? {
            "lazy" => PngState::Lazy,
            "ready" => PngState::Ready,
            "unsupported" => PngState::Unsupported,
            _ => return Err(Error::Malformed),
        };
        let commit_time = number(field(&mut f, "commit-time")?)?;
        done(f)?;
        Ok(Self { generation, extent, format, png, commit_time })
    }
}

/// The only files a presenter requests. The caller's adapter resolves each
/// against its already-mounted context; a generation is an index, not
/// an access credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReaderFile {
    ContextInfo,
    FrameInfo(Generation),
    Pixels(Generation),
}

/// A real opened file/fid, owned by the caller's adapter. Drop must close
/// the native descriptor (clunk the 9P fid) exactly once.
pub trait ReadAt {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Error>;
}

pub trait ContextFiles {
    type File: ReadAt;
    fn open_read(&mut self, file: ReaderFile) -> Result<Self::File, Error>;
}

#[derive(Debug)]
pub struct CompletedFrame {
    info: FrameInfo,
    pixels: Vec<u8>,
}
impl CompletedFrame {
    pub const fn info(&self) -> FrameInfo {
        self.info
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

fn read_checked(file: &mut impl ReadAt, offset: usize, buf: &mut [u8]) -> Result<usize, Error> {
    let n = file.read_at(u64::try_from(offset).map_err(|_| Error::TooLarge)?, buf)?;
    if n > buf.len() { Err(Error::Io) } else { Ok(n) }
}

fn metadata<T>(
    mut file: impl ReadAt,
    parse: impl FnOnce(&[u8]) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut bytes = [0u8; MAX_METADATA + 1];
    let mut used = 0;
    loop {
        let n = read_checked(&mut file, used, &mut bytes[used..])?;
        if n == 0 {
            break;
        }
        used += n;
        if used > MAX_METADATA {
            return Err(Error::TooLarge);
        }
    }
    parse(&bytes[..used])
}

/// Discover the latest generation once, then read that exact generation.
/// A stale/failed open is returned to the caller; resynchronization must
/// re-open context info, never relabel replacement bytes as the old frame.
pub fn read_latest(source: &mut impl ContextFiles) -> Result<Option<CompletedFrame>, Error> {
    let ctx = metadata(source.open_read(ReaderFile::ContextInfo)?, ContextInfo::parse)?;
    if ctx.state != ContextState::Active {
        return Err(Error::Inactive);
    }
    ctx.latest.map(|generation| read_generation(source, generation)).transpose()
}

/// Metadata is a snapshot, not a lease. Opening pixels then pins exactly
/// this generation; the file closes on every return including allocation,
/// I/O, or pixel validation failure. No lease survives into presentation.
pub fn read_generation(
    source: &mut impl ContextFiles,
    generation: Generation,
) -> Result<CompletedFrame, Error> {
    let info = metadata(source.open_read(ReaderFile::FrameInfo(generation))?, FrameInfo::parse)?;
    if info.generation != generation {
        return Err(Error::Stale);
    }
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(info.extent.bytes()).map_err(|_| Error::Allocation)?;
    pixels.resize(info.extent.bytes(), 0);
    let mut file = source.open_read(ReaderFile::Pixels(generation))?;
    let mut used = 0;
    while used < pixels.len() {
        let end = pixels.len().min(used + READ_CHUNK);
        let n = read_checked(&mut file, used, &mut pixels[used..end])?;
        if n == 0 {
            return Err(Error::Truncated);
        }
        used += n;
    }
    if read_checked(&mut file, used, &mut [0u8; 1])? != 0 {
        return Err(Error::Trailing);
    }
    drop(file);
    if pixels.as_chunks::<4>().0.iter().any(|p| p[..3].iter().any(|&channel| channel > p[3])) {
        return Err(Error::InvalidPixel);
    }
    Ok(CompletedFrame { info, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{collections::VecDeque, rc::Rc, vec, vec::Vec};
    use core::cell::Cell;

    const CTX: &[u8] = b"v1 latest=9 desired=8x4 staging=0 seq=6 state=active\n";
    const META: &[u8] = b"v1 generation=9 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0\n";
    const PIXELS: &[u8] = &[255, 0, 0, 255, 64, 32, 0, 64];

    fn generation() -> Generation {
        Generation::new(9).unwrap()
    }

    #[test]
    fn parses_exact_records_and_preserves_snapshot_states() {
        let ctx = ContextInfo::parse(CTX).unwrap();
        assert_eq!(ctx.latest, Some(generation()));
        assert_eq!(ctx.desired.unwrap().bytes(), 128);
        assert_eq!(ctx.staging, None);
        assert_eq!(ctx.sequence, 6);
        assert_eq!(ctx.state, ContextState::Active);
        let initial =
            ContextInfo::parse(b"v1 latest=0 desired=0x0 staging=0 seq=0 state=active\n").unwrap();
        assert_eq!((initial.latest, initial.desired), (None, None));
        let frame = FrameInfo::parse(META).unwrap();
        assert_eq!(frame.generation, generation());
        assert_eq!(
            (
                frame.extent.width(),
                frame.extent.height(),
                frame.extent.stride(),
                frame.extent.bytes()
            ),
            (2, 1, 8, 8)
        );
        assert_eq!(frame.format, PixelFormat::Rgba8888);
        assert_eq!(frame.png, PngState::Lazy);
        assert_eq!(frame.commit_time, 0);
        assert_eq!(Extent::new(2048, 2048).unwrap().bytes(), 16 * 1024 * 1024);
        assert_eq!(Extent::new(2049, 2048), Err(Error::TooLarge));
        assert_eq!(Extent::new(0, 1), Err(Error::Malformed));
        assert_eq!(Extent::new(u32::MAX, u32::MAX), Err(Error::TooLarge));
    }

    #[test]
    fn private_device_write_is_one_exact_record_and_extent() {
        use alloc::string::String;
        let info = FrameInfo::parse(META).unwrap();
        let mut record = String::new();
        info.write_record(&mut record).unwrap();
        assert_eq!(record.as_bytes(), META);
        let mut bytes = record.into_bytes();
        bytes.extend_from_slice(PIXELS);
        assert_eq!(FrameInfo::split_device_write(&bytes), Ok((info, PIXELS)));
        assert_eq!(FrameInfo::split_device_write(&bytes[..bytes.len() - 1]), Err(Error::Truncated));
        bytes.push(0);
        assert_eq!(FrameInfo::split_device_write(&bytes), Err(Error::Trailing));
        assert!(FrameInfo::split_device_write(&[b' '; MAX_METADATA + 1]).is_err());
        let mut wrong_size = META.to_vec();
        wrong_size.extend_from_slice(PIXELS);
        let i = wrong_size.iter().position(|&b| b == b'8').unwrap();
        wrong_size[i] = b'9';
        assert!(FrameInfo::split_device_write(&wrong_size).is_err());
    }

    #[test]
    fn malformed_unbounded_or_inconsistent_metadata_fails_closed() {
        for line in [
            b"v1 generation=0 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0\n".as_slice(),
            b"v1 generation=9 width=2 height=1 stride=9 format=RGBA8888 bytes=8 png=lazy commit-time=0\n",
            b"v1 generation=9 width=2 height=1 stride=8 format=BGRA8888 bytes=8 png=lazy commit-time=0\n",
            b"v1 generation=9 width=2 height=1 stride=8 format=RGBA8888 bytes=9 png=lazy commit-time=0\n",
            b"v1 generation=9 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=maybe commit-time=0\n",
            b"v1 generation=9 width=0 height=1 stride=0 format=RGBA8888 bytes=0 png=lazy commit-time=0\n",
            b"v1 generation=9 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0",
            b"v1 generation=9 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0\r\n",
            b"v1 generation=9 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0 extra=0\n",
            b"v1 generation=+9 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0\n",
            b"v1 generation=18446744073709551616 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0\n",
        ] { assert!(FrameInfo::parse(line).is_err(),"{line:?}"); }
        for line in [
            b"v2 latest=9 desired=8x4 staging=0 seq=6 state=active\n".as_slice(),
            b"v1 latest=9 desired=8x0 staging=0 seq=6 state=active\n",
            b"v1 latest=9 desired=8x4 staging=0 seq=6 state=unknown\n",
            b"v1 latest=9 desired=8x4 staging=0 seq=-1 state=active\n",
            b"v1  latest=9 desired=8x4 staging=0 seq=6 state=active\n",
            b"v1 latest=9 desired=8x4 staging=0 seq=6 state=active\n\n",
        ] {
            assert!(ContextInfo::parse(line).is_err(), "{line:?}");
        }
        assert_eq!(FrameInfo::parse(&[b' '; 513]), Err(Error::TooLarge));
    }

    struct TestFile {
        bytes: Vec<u8>,
        step: usize,
        fail_at: Option<usize>,
        overreport: bool,
        closes: Rc<Cell<usize>>,
    }
    impl Drop for TestFile {
        fn drop(&mut self) {
            self.closes.set(self.closes.get() + 1);
        }
    }
    impl ReadAt for TestFile {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
            let offset = offset as usize;
            if self.fail_at.is_some_and(|n| offset >= n) {
                return Err(Error::Io);
            }
            if self.overreport {
                return Ok(buf.len() + 1);
            }
            if offset >= self.bytes.len() {
                return Ok(0);
            }
            let n = self.step.min(buf.len()).min(self.bytes.len() - offset);
            buf[..n].copy_from_slice(&self.bytes[offset..offset + n]);
            Ok(n)
        }
    }

    struct Source {
        pending: VecDeque<(ReaderFile, Result<Vec<u8>, Error>)>,
        opened: usize,
        closes: Rc<Cell<usize>>,
        fail_pixels: Option<usize>,
        overreport_pixels: bool,
    }
    impl Source {
        fn new(ctx: &[u8], meta: &[u8], pixels: &[u8]) -> Self {
            Self {
                pending: VecDeque::from([
                    (ReaderFile::ContextInfo, Ok(ctx.to_vec())),
                    (ReaderFile::FrameInfo(generation()), Ok(meta.to_vec())),
                    (ReaderFile::Pixels(generation()), Ok(pixels.to_vec())),
                ]),
                opened: 0,
                closes: Rc::new(Cell::new(0)),
                fail_pixels: None,
                overreport_pixels: false,
            }
        }
        fn all_closed(&self) {
            assert_eq!(self.opened, self.closes.get());
        }
    }
    impl ContextFiles for Source {
        type File = TestFile;
        fn open_read(&mut self, node: ReaderFile) -> Result<Self::File, Error> {
            let (expected, bytes) = self.pending.pop_front().expect("unexpected open");
            assert_eq!(node, expected);
            let bytes = bytes?;
            self.opened += 1;
            let pixels = matches!(node, ReaderFile::Pixels(_));
            Ok(TestFile {
                bytes,
                step: 3,
                fail_at: if pixels { self.fail_pixels } else { None },
                overreport: pixels && self.overreport_pixels,
                closes: self.closes.clone(),
            })
        }
    }

    #[test]
    fn real_offsets_are_requested_and_every_fid_closed_before_return() {
        let mut source = Source::new(CTX, META, PIXELS);
        let frame = read_latest(&mut source).unwrap().unwrap();
        assert_eq!(frame.info().generation, generation());
        assert_eq!(frame.pixels(), PIXELS);
        assert!(source.pending.is_empty());
        source.all_closed();
        assert_eq!(source.opened, 3);
    }

    #[test]
    fn stale_or_unavailable_generation_is_not_silently_replaced() {
        let mut source=Source::new(CTX,b"v1 generation=10 width=2 height=1 stride=8 format=RGBA8888 bytes=8 png=lazy commit-time=0\n",PIXELS);
        assert_eq!(read_latest(&mut source).unwrap_err(), Error::Stale);
        source.all_closed();
        assert_eq!(source.opened, 2); // no pixel lease
        let mut source = Source::new(CTX, META, PIXELS);
        source.pending[2].1 = Err(Error::Stale);
        assert_eq!(read_latest(&mut source).unwrap_err(), Error::Stale);
        source.all_closed();
        assert_eq!(source.opened, 2);
    }

    #[test]
    fn rejects_truncated_oversized_and_bad_last_pixel_without_leaking_lease() {
        for (pixels, error) in [
            (&PIXELS[..7], Error::Truncated),
            (&[255, 0, 0, 255, 64, 32, 0, 64, 0][..], Error::Trailing),
            (&[255, 0, 0, 255, 64, 32, 0, 0][..], Error::InvalidPixel),
        ] {
            let mut source = Source::new(CTX, META, pixels);
            assert_eq!(read_latest(&mut source).unwrap_err(), error);
            assert_eq!(source.opened, 3);
            source.all_closed();
        }
        let mut source = Source::new(CTX, META, PIXELS);
        source.fail_pixels = Some(3);
        assert_eq!(read_latest(&mut source).unwrap_err(), Error::Io);
        source.all_closed();
        let mut source = Source::new(CTX, META, PIXELS);
        source.overreport_pixels = true;
        assert_eq!(read_latest(&mut source).unwrap_err(), Error::Io);
        source.all_closed();
    }

    #[test]
    fn discovery_is_bounded_and_inactive_or_empty_does_not_open_frame() {
        let mut source = Source::new(&vec![b'x'; 513], META, PIXELS);
        assert_eq!(read_latest(&mut source).unwrap_err(), Error::TooLarge);
        source.all_closed();
        assert_eq!(source.opened, 1);
        let mut source =
            Source::new(b"v1 latest=9 desired=8x4 staging=0 seq=6 state=retiring\n", META, PIXELS);
        assert_eq!(read_latest(&mut source).unwrap_err(), Error::Inactive);
        source.all_closed();
        assert_eq!(source.opened, 1);
        let mut source =
            Source::new(b"v1 latest=0 desired=0x0 staging=0 seq=0 state=active\n", META, PIXELS);
        assert!(read_latest(&mut source).unwrap().is_none());
        source.all_closed();
        assert_eq!(source.opened, 1);
    }
}
