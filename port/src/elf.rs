//! ELF64 executables: validating a static ET_EXEC image and reading
//! its loadable segments, without allocating or holding the whole image:
//! a caller with a file reads the header and program headers, validates
//! them against the file's length, then reads each segment's file bytes
//! where they belong.  Offsets and values are from the
//! System V gABI's ELF-64 object file format.  The image is untrusted, so every
//! read is bounds-checked and every sum overflow-checked.  Where segments may
//! go in memory is the loader's business, not the parser's.

use crate::dat::Perm;
use crate::mem::PAGE_SIZE_4K;

pub const EHDR_SIZE: usize = 64;
pub const PHDR_SIZE: usize = 56;
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const EV_CURRENT: u8 = 1;
const ET_EXEC: u16 = 2;
const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_TLS: u32 = 7;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;

/// The target ELF machine, not the architecture of the code parsing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Machine {
    X86_64 = 62,
    Aarch64 = 183,
}

impl Machine {
    const fn entry_alignment(self) -> usize {
        match self {
            Self::X86_64 => 1,
            Self::Aarch64 => 4,
        }
    }
}

/// Why an image isn't a loadable executable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ElfError {
    /// Shorter than an ELF header.
    Truncated,
    BadMagic,
    NotElf64,
    NotLittleEndian,
    BadVersion,
    /// Not ET_EXEC: shared objects and PIEs aren't supported.
    NotExecutable,
    /// A dynamic segment or interpreter is unsupported by the static loader.
    DynamicExecutable,
    WrongMachine,
    BadPhentsize,
    /// The program headers aren't all within the image.
    PhdrsOutOfRange,
    /// A segment's file bytes aren't all within the image.
    SegmentOutOfRange,
    FileszOverMemsz,
    /// A segment's address and file offset differ within a page.
    Misaligned,
    /// A segment ends past the top of the address space.
    Overflow,
    /// A segment is writable and executable, or isn't readable.
    BadFlags,
    /// More than one PT_TLS header or invalid TLS alignment.
    BadTls,
    /// Segments aren't in ascending order, or two share a page.
    Unordered,
    /// The entry point isn't in a text segment.
    EntryNotInText,
    /// The entry point isn't on an instruction boundary.
    MisalignedEntry,
}

/// The most program headers an image may have.  A static executable
/// needs a handful; the bound keeps a caller reading them from a file
/// from allocating for a header count the file merely claims.
pub const MAX_PHNUM: usize = 128;

/// A validated ELF header: where the program headers are, and the entry
/// point they must contain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub entry: usize,
    pub phoff: usize,
    pub phnum: usize,
}

impl Header {
    /// The program headers' byte length, checked against a file of
    /// `file_len` bytes: the whole extent `phoff..phoff + phnum *
    /// PHDR_SIZE` must lie within the file, with checked arithmetic
    /// throughout, so a caller reading them from a file validates the
    /// extent before any I/O at an offset the file merely claims, and
    /// allocates at most `MAX_PHNUM * PHDR_SIZE` bytes for them.
    pub fn phdr_len(&self, file_len: usize) -> Result<usize, ElfError> {
        if self.phnum > MAX_PHNUM {
            return Err(ElfError::PhdrsOutOfRange);
        }
        let len = self.phnum.checked_mul(PHDR_SIZE).ok_or(ElfError::PhdrsOutOfRange)?;
        let end = self.phoff.checked_add(len).ok_or(ElfError::PhdrsOutOfRange)?;
        if end > file_len {
            return Err(ElfError::PhdrsOutOfRange);
        }
        Ok(len)
    }
}

/// A validated executable image: its program headers, checked against
/// the file's length, so every segment's file bytes are within it.
pub struct Elf<'a> {
    phdrs: &'a [[u8; PHDR_SIZE]],
    file_len: usize,
    entry: usize,
    tls: Option<Tls>,
}

/// A single static ELF TLS template. The address is used for its alignment
/// residue, not as the runtime TLS block address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tls {
    pub vaddr: usize,
    pub offset: usize,
    pub filesz: usize,
    pub memsz: usize,
    pub align: usize,
}

/// A loadable segment: `memsz` bytes at `vaddr`, the first `filesz` of
/// which are the file's bytes at `offset`, and the rest zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub vaddr: usize,
    pub memsz: usize,
    pub offset: usize,
    pub filesz: usize,
    pub perm: Perm,
}

impl Elf<'_> {
    pub fn entry(&self) -> usize {
        self.entry
    }

    /// The executable's nonempty static TLS template, if it has one.
    pub fn tls(&self) -> Option<Tls> {
        self.tls.filter(|tls| tls.memsz != 0)
    }

    /// The loadable segments, in ascending order, no two sharing a page.
    pub fn segments(&self) -> impl Iterator<Item = Segment> + use<'_> {
        let file_len = self.file_len;
        // parse has validated every segment, so none is dropped here.
        self.phdrs.iter().filter_map(move |ph| segment(file_len, ph).ok().flatten())
    }
}

/// Validate `image` for the current aarch64 process loader.
pub fn parse(image: &[u8]) -> Result<Elf<'_>, ElfError> {
    parse_for(image, Machine::Aarch64)
}

/// Validate `image` for the explicitly selected machine.
pub fn parse_for(image: &[u8], machine: Machine) -> Result<Elf<'_>, ElfError> {
    let header = parse_header(image, machine)?;
    let phdr_len = header.phdr_len(image.len())?;
    let phdrs = image[header.phoff..header.phoff + phdr_len].as_chunks::<PHDR_SIZE>().0;
    parse_phdrs(header, phdrs, image.len())
}

/// Validate the ELF header at the start of `bytes`, which need hold only
/// the header itself, for the current aarch64 process loader.
pub fn header(bytes: &[u8]) -> Result<Header, ElfError> {
    parse_header(bytes, Machine::Aarch64)
}

/// Validate the ELF header at the start of `bytes`, which need hold only
/// the header itself, for the explicitly selected machine.
pub fn parse_header(bytes: &[u8], machine: Machine) -> Result<Header, ElfError> {
    let h = bytes.first_chunk::<EHDR_SIZE>().ok_or(ElfError::Truncated)?;
    if h[..4] != *b"\x7fELF" {
        return Err(ElfError::BadMagic);
    }
    if h[4] != ELFCLASS64 {
        return Err(ElfError::NotElf64);
    }
    if h[5] != ELFDATA2LSB {
        return Err(ElfError::NotLittleEndian);
    }
    if h[6] != EV_CURRENT || u32_at(h, 20) != EV_CURRENT as u32 {
        return Err(ElfError::BadVersion);
    }
    if u16_at(h, 16) != ET_EXEC {
        return Err(ElfError::NotExecutable);
    }
    if u16_at(h, 18) != machine as u16 {
        return Err(ElfError::WrongMachine);
    }
    if u16_at(h, 54) as usize != PHDR_SIZE {
        return Err(ElfError::BadPhentsize);
    }
    let entry = u64_at(h, 24) as usize;
    if !entry.is_multiple_of(machine.entry_alignment()) {
        return Err(ElfError::MisalignedEntry);
    }
    let phnum = u16_at(h, 56) as usize;
    if phnum > MAX_PHNUM {
        return Err(ElfError::PhdrsOutOfRange);
    }
    Ok(Header { entry, phoff: u64_at(h, 32) as usize, phnum })
}

/// Validate `phdrs`, read from the file `header` came from, against the
/// file's length: every segment's file bytes within it, segments in
/// ascending order sharing no page, and the entry point in text.
pub fn parse_phdrs<'a>(
    header: Header,
    phdrs: &'a [[u8; PHDR_SIZE]],
    file_len: usize,
) -> Result<Elf<'a>, ElfError> {
    if phdrs.len() != header.phnum || header.phdr_len(file_len).is_err() {
        return Err(ElfError::PhdrsOutOfRange);
    }
    let mut prev_end = 0;
    let mut entry_in_text = false;
    let mut tls = None;
    for ph in phdrs {
        if u32_at(ph, 0) == PT_TLS {
            if tls.is_some() {
                return Err(ElfError::BadTls);
            }
            tls = Some(tls_template(file_len, ph)?);
        }
        let Some(seg) = segment(file_len, ph)? else {
            continue;
        };
        // segment checked that this can't overflow.
        let end = (seg.vaddr + seg.memsz).next_multiple_of(PAGE_SIZE_4K);
        if seg.vaddr & !(PAGE_SIZE_4K - 1) < prev_end {
            return Err(ElfError::Unordered);
        }
        prev_end = end;
        let file_end = seg.vaddr + seg.filesz;
        entry_in_text |= seg.perm == Perm::Text && (seg.vaddr..file_end).contains(&header.entry);
    }
    if !entry_in_text {
        return Err(ElfError::EntryNotInText);
    }
    Ok(Elf { phdrs, file_len, entry: header.entry, tls })
}

/// PT_TLS is a template, not a loadable segment. Validate its complete file
/// extent, memory extent and ELF alignment before the loader commits exec.
fn tls_template(file_len: usize, ph: &[u8; PHDR_SIZE]) -> Result<Tls, ElfError> {
    let offset = u64_at(ph, 8) as usize;
    let vaddr = u64_at(ph, 16) as usize;
    let filesz = u64_at(ph, 32) as usize;
    let memsz = u64_at(ph, 40) as usize;
    let align = (u64_at(ph, 48) as usize).max(1);
    if filesz > memsz {
        return Err(ElfError::FileszOverMemsz);
    }
    if offset.checked_add(filesz).is_none_or(|end| end > file_len) {
        return Err(ElfError::SegmentOutOfRange);
    }
    if vaddr.checked_add(memsz).is_none() {
        return Err(ElfError::Overflow);
    }
    if !align.is_power_of_two() || (vaddr ^ offset) & (align - 1) != 0 {
        return Err(ElfError::BadTls);
    }
    Ok(Tls { vaddr, offset, filesz, memsz, align })
}

/// The segment that program header `ph` describes, or None if it isn't a
/// non-empty PT_LOAD. Reject headers requiring unsupported dynamic linking.
fn segment(file_len: usize, ph: &[u8; PHDR_SIZE]) -> Result<Option<Segment>, ElfError> {
    match u32_at(ph, 0) {
        PT_DYNAMIC | PT_INTERP => return Err(ElfError::DynamicExecutable),
        PT_LOAD => {}
        _ => return Ok(None),
    }
    let memsz = u64_at(ph, 40) as usize;
    let flags = u32_at(ph, 4);
    let offset = u64_at(ph, 8) as usize;
    let vaddr = u64_at(ph, 16) as usize;
    let filesz = u64_at(ph, 32) as usize;
    if filesz > memsz {
        return Err(ElfError::FileszOverMemsz);
    }
    if memsz == 0 {
        return Ok(None);
    }
    if offset.checked_add(filesz).is_none_or(|end| end > file_len) {
        return Err(ElfError::SegmentOutOfRange);
    }
    if vaddr % PAGE_SIZE_4K != offset % PAGE_SIZE_4K {
        return Err(ElfError::Misaligned);
    }
    if vaddr.checked_add(memsz).and_then(|end| end.checked_next_multiple_of(PAGE_SIZE_4K)).is_none()
    {
        return Err(ElfError::Overflow);
    }
    let perm = match flags & (PF_R | PF_W | PF_X) {
        f if f == PF_R | PF_X => Perm::Text,
        f if f == PF_R => Perm::Rodata,
        f if f == PF_R | PF_W => Perm::Data,
        _ => return Err(ElfError::BadFlags),
    };
    Ok(Some(Segment { vaddr, memsz, offset, filesz, perm }))
}

// Callers pass the header or a program header, which are arrays long enough for
// every field read from them.
fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(*b[off..].first_chunk().unwrap())
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(*b[off..].first_chunk().unwrap())
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(*b[off..].first_chunk().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ELF loader's test program, built by xtask (user/elftest).
    static ELFTEST: &[u8] = include_bytes!(concat!(env!("R9_USER_BIN"), "/elftest"));

    /// The offset of program header `i`'s field at `off`.  The user linker
    /// script puts text, rodata and data in program headers 0, 1 and 2.
    fn ph(i: usize, off: usize) -> usize {
        u64_at(ELFTEST, 32) as usize + i * PHDR_SIZE + off
    }

    /// The 64-bit field at `off` in program header `i`.
    fn field(i: usize, off: usize) -> u64 {
        u64_at(ELFTEST, ph(i, off))
    }

    /// ELFTEST with the bytes at `off` replaced by `bytes`.
    fn patched(off: usize, bytes: &[u8]) -> Vec<u8> {
        let mut image = ELFTEST.to_vec();
        image[off..off + bytes.len()].copy_from_slice(bytes);
        image
    }

    fn err(image: &[u8]) -> ElfError {
        parse(image).err().expect("parsed")
    }

    fn tls_phdr() -> [u8; PHDR_SIZE] {
        let mut ph = [0; PHDR_SIZE];
        ph[..4].copy_from_slice(&PT_TLS.to_le_bytes());
        for (off, val) in [(8, 0x170u64), (16, 0x10170), (32, 8), (40, 20), (48, 128)] {
            ph[off..off + 8].copy_from_slice(&val.to_le_bytes());
        }
        ph
    }

    #[test]
    fn static_tls_template_validates_file_extent_and_alignment() {
        let ph = tls_phdr();
        assert_eq!(
            tls_template(0x178, &ph),
            Ok(Tls { vaddr: 0x10170, offset: 0x170, filesz: 8, memsz: 20, align: 128 })
        );
        assert_eq!(tls_template(0x177, &ph), Err(ElfError::SegmentOutOfRange));
        for (off, value, want) in [
            (8, u64::MAX, ElfError::SegmentOutOfRange),
            (16, u64::MAX, ElfError::Overflow),
            (32, 21, ElfError::FileszOverMemsz),
            (48, 3, ElfError::BadTls),
            (16, 0x10171, ElfError::BadTls),
        ] {
            let mut malformed = ph;
            malformed[off..off + 8].copy_from_slice(&value.to_le_bytes());
            assert_eq!(tls_template(0x178, &malformed), Err(want));
        }
    }

    #[test]
    fn static_tls_header_is_not_a_load_segment_and_duplicates_rejected() {
        let mut hdr = header(ELFTEST).unwrap();
        let mut phdrs = ELFTEST[hdr.phoff..hdr.phoff + hdr.phnum * PHDR_SIZE]
            .as_chunks::<PHDR_SIZE>()
            .0
            .to_vec();
        let count = parse(ELFTEST).unwrap().segments().count();
        assert!(parse(ELFTEST).unwrap().tls().is_none());
        phdrs.retain(|ph| u32_at(ph, 0) != PT_TLS);
        phdrs.push(tls_phdr());
        hdr.phnum = phdrs.len();
        let elf = parse_phdrs(hdr, &phdrs, ELFTEST.len()).unwrap();
        assert_eq!(elf.segments().count(), count);
        assert_eq!(elf.tls().unwrap().memsz, 20);
        phdrs.push(tls_phdr());
        hdr.phnum += 1;
        assert_eq!(parse_phdrs(hdr, &phdrs, ELFTEST.len()).err(), Some(ElfError::BadTls));
    }

    #[test]
    fn elftest_parses() {
        assert_elftest_layout(parse(ELFTEST).expect("elftest didn't parse"));
    }

    fn x86_64_user_image(name: &str) -> Vec<u8> {
        let dir = std::env::var_os("R9_USER_BIN_X86_64")
            .expect("run cargo xtask test to build the x86-64 ELF fixtures");
        let path = std::path::Path::new(&dir).join(name);
        std::fs::read(&path)
            .unwrap_or_else(|err| panic!("could not read {}: {err}", path.display()))
    }

    #[test]
    fn x86_64_user_images_parse() {
        for name in ["elftest", "sh", "echo"] {
            let image = x86_64_user_image(name);
            let elf = parse_for(&image, Machine::X86_64)
                .unwrap_or_else(|err| panic!("{name}: invalid x86-64 ELF: {err:?}"));
            assert_eq!(parse_for(&image, Machine::Aarch64).err(), Some(ElfError::WrongMachine));
            assert_eq!(elf.segments().next().expect("text segment").vaddr, 0x10000);
            if name == "elftest" {
                assert_elftest_layout(elf);
            }
        }
    }

    fn assert_elftest_layout(elf: Elf<'_>) {
        let segs: Vec<_> = elf.segments().collect();
        let perms: Vec<_> = segs.iter().map(|s| s.perm).collect();
        assert_eq!(perms, [Perm::Text, Perm::Rodata, Perm::Data]);
        assert_eq!(segs[0].vaddr, 0x10000, "text at UTZERO");
        assert!(segs.iter().all(|s| s.vaddr.is_multiple_of(PAGE_SIZE_4K)), "on pages");
        let text = &segs[0];
        assert!((text.vaddr..text.vaddr + text.filesz).contains(&elf.entry()));
        let data = &segs[2];
        assert!(data.filesz > PAGE_SIZE_4K, "the data's file bytes span two pages");
        let pages = |n: usize| n.div_ceil(PAGE_SIZE_4K);
        assert!(pages(data.memsz) > pages(data.filesz), "the bss runs onto another page");
    }

    #[test]
    fn header_and_phdrs_parse_without_the_image() {
        // What sysexec reads: the header, then the program headers,
        // validated against the file's length alone.
        let hdr = header(&ELFTEST[..EHDR_SIZE]).expect("header");
        let phdrs: &[[u8; PHDR_SIZE]] =
            ELFTEST[hdr.phoff..hdr.phoff + hdr.phnum * PHDR_SIZE].as_chunks().0;
        let elf = parse_phdrs(hdr, phdrs, ELFTEST.len()).expect("phdrs");
        let seg_end = elf.segments().map(|s| s.offset + s.filesz).max().unwrap();
        assert_elftest_layout(elf);
        // A file shorter than its segments claim is out of range, and a
        // header claiming more program headers than the cap is refused
        // before a caller allocates for them.
        assert_eq!(parse_phdrs(hdr, phdrs, seg_end - 1).err(), Some(ElfError::SegmentOutOfRange));
        let mut many = ELFTEST[..EHDR_SIZE].to_vec();
        many[56..58].copy_from_slice(&((MAX_PHNUM + 1) as u16).to_le_bytes());
        assert_eq!(header(&many).err(), Some(ElfError::PhdrsOutOfRange));
    }

    #[test]
    fn phdr_extent_is_checked_against_the_file_before_any_read() {
        // What sysexec validates before reading program headers from
        // a file it doesn't hold: the extent, not just the count.
        let hdr = header(&ELFTEST[..EHDR_SIZE]).expect("header");
        let len = hdr.phnum * PHDR_SIZE;
        assert_eq!(hdr.phdr_len(hdr.phoff + len), Ok(len), "exact fit");
        assert_eq!(hdr.phdr_len(hdr.phoff + len - 1), Err(ElfError::PhdrsOutOfRange), "short");
        for (phoff, phnum, file_len, what) in [
            (usize::MAX, 1, ELFTEST.len(), "a huge phoff"),
            (usize::MAX - PHDR_SIZE + 1, 1, usize::MAX, "phoff + extent wraps"),
            (ELFTEST.len(), 1, ELFTEST.len(), "phoff at the end, headers past it"),
            (ELFTEST.len() + 1, 0, ELFTEST.len(), "phoff past the end, no headers"),
            (0, MAX_PHNUM, MAX_PHNUM * PHDR_SIZE - 1, "the most headers, a byte short"),
        ] {
            let bad = Header { phoff, phnum, ..hdr };
            assert_eq!(bad.phdr_len(file_len), Err(ElfError::PhdrsOutOfRange), "{what}");
        }
        // No headers at the very end is a valid (if useless) extent;
        // parse_phdrs then refuses it for want of a text segment.
        let none = Header { phoff: ELFTEST.len(), phnum: 0, ..hdr };
        assert_eq!(none.phdr_len(ELFTEST.len()), Ok(0));
        // A header claiming a huge phoff is refused by parse_phdrs
        // too, however many header bytes the caller hands it.
        let huge = Header { phoff: usize::MAX, ..hdr };
        let phdrs: &[[u8; PHDR_SIZE]] = ELFTEST[hdr.phoff..hdr.phoff + len].as_chunks().0;
        assert_eq!(parse_phdrs(huge, phdrs, ELFTEST.len()).err(), Some(ElfError::PhdrsOutOfRange));
    }

    #[test]
    fn bad_headers() {
        assert_eq!(err(&ELFTEST[..EHDR_SIZE - 1]), ElfError::Truncated);
        assert_eq!(err(&patched(0, b"\x7fELG")), ElfError::BadMagic);
        assert_eq!(err(&patched(4, &[1])), ElfError::NotElf64);
        assert_eq!(err(&patched(5, &[2])), ElfError::NotLittleEndian);
        assert_eq!(err(&patched(6, &[0])), ElfError::BadVersion);
        assert_eq!(err(&patched(20, &[2])), ElfError::BadVersion);
        assert_eq!(err(&patched(16, &3u16.to_le_bytes())), ElfError::NotExecutable, "ET_DYN");
        assert_eq!(err(&patched(18, &62u16.to_le_bytes())), ElfError::WrongMachine, "x86-64");
        assert_eq!(err(&patched(54, &55u16.to_le_bytes())), ElfError::BadPhentsize);
        assert_eq!(err(&patched(32, &u64::MAX.to_le_bytes())), ElfError::PhdrsOutOfRange);
        assert_eq!(err(&ELFTEST[..ph(2, 0)]), ElfError::PhdrsOutOfRange, "truncated phdrs");
        let rodata = field(1, 16).to_le_bytes();
        assert_eq!(err(&patched(24, &rodata)), ElfError::EntryNotInText, "entry in rodata");
        let entry = (u64_at(ELFTEST, 24) + 2).to_le_bytes();
        assert_eq!(err(&patched(24, &entry)), ElfError::MisalignedEntry);
    }

    #[test]
    fn machine_selection_and_entry_alignment() {
        assert_eq!(parse_for(ELFTEST, Machine::X86_64).err(), Some(ElfError::WrongMachine));

        // The validator checks ELF layout, not the instruction stream.
        // Use the existing fixture to exercise the x86-64 header policy;
        // the QEMU boot probe executes an actual x86-64 ELF image.
        let entry = u64_at(ELFTEST, 24) + 1;
        let mut image = patched(24, &entry.to_le_bytes());
        assert_eq!(err(&image), ElfError::MisalignedEntry);
        image[18..20].copy_from_slice(&(Machine::X86_64 as u16).to_le_bytes());
        assert_eq!(err(&image), ElfError::WrongMachine);
        assert_eq!(parse_for(&image, Machine::X86_64).unwrap().entry(), entry as usize);
    }

    #[test]
    fn bad_segments() {
        let big = u64::MAX.to_le_bytes();
        assert_eq!(err(&patched(ph(2, 8), &big)), ElfError::SegmentOutOfRange, "offset");
        let data_end = (field(2, 8) + field(2, 32)) as usize;
        let short = &ELFTEST[..data_end - 1];
        assert_eq!(err(short), ElfError::SegmentOutOfRange, "truncated");
        let filesz = (field(2, 40) + 1).to_le_bytes();
        assert_eq!(err(&patched(ph(2, 32), &filesz)), ElfError::FileszOverMemsz);
        let off_page = (field(1, 16) + 8).to_le_bytes();
        assert_eq!(err(&patched(ph(1, 16), &off_page)), ElfError::Misaligned);
        let top = (u64::MAX & !0xfff).to_le_bytes();
        assert_eq!(err(&patched(ph(2, 16), &top)), ElfError::Overflow);
        let rwx = (PF_R | PF_W | PF_X).to_le_bytes();
        assert_eq!(err(&patched(ph(0, 4), &rwx)), ElfError::BadFlags, "W+X");
        assert_eq!(err(&patched(ph(0, 4), &PF_X.to_le_bytes())), ElfError::BadFlags, "X only");
        let shared = field(0, 16).to_le_bytes();
        assert_eq!(err(&patched(ph(1, 16), &shared)), ElfError::Unordered, "sharing a page");
        let below = (field(0, 16) - 0x1000).to_le_bytes();
        assert_eq!(err(&patched(ph(1, 16), &below)), ElfError::Unordered, "descending");
    }

    fn exec_fixtures() -> [(Machine, Vec<u8>); 2] {
        [(Machine::Aarch64, ELFTEST.to_vec()), (Machine::X86_64, x86_64_user_image("elftest"))]
    }

    #[test]
    fn dynamic_executables_are_rejected() {
        // Change the rodata header in each architecture's real executable,
        // keeping a valid entry and other loadable segments.
        for (machine, mut image) in exec_fixtures() {
            let rodata = u64_at(&image, 32) as usize + PHDR_SIZE;
            for kind in [PT_DYNAMIC, PT_INTERP] {
                image[rodata..rodata + 4].copy_from_slice(&kind.to_le_bytes());
                assert_eq!(parse_for(&image, machine).err(), Some(ElfError::DynamicExecutable));
            }
        }
    }

    #[test]
    fn empty_load_segments_must_have_no_file_bytes() {
        for (machine, mut image) in exec_fixtures() {
            // The rodata header is otherwise valid and has nonzero file bytes.
            let rodata = u64_at(&image, 32) as usize + PHDR_SIZE;
            assert!(u64_at(&image, rodata + 32) > 0);
            image[rodata + 40..rodata + 48].copy_from_slice(&0u64.to_le_bytes());
            assert_eq!(parse_for(&image, machine).err(), Some(ElfError::FileszOverMemsz));

            // A genuinely empty load segment is still permitted and omitted.
            image[rodata + 32..rodata + 40].copy_from_slice(&0u64.to_le_bytes());
            let elf = parse_for(&image, machine).expect("empty load segment");
            assert_eq!(elf.segments().count(), 2);
        }
    }

    #[test]
    fn other_segments_are_ignored() {
        // PT_NOTE
        let image = patched(ph(1, 0), &4u32.to_le_bytes());
        let elf = parse(&image).expect("didn't parse");
        assert_eq!(elf.segments().count(), 2);
    }
}
