//! Loading a program into the current process, as Plan 9's sysexec does:
//! from a file, for the EXEC syscall, or from an image in the kernel, for a
//! process the kernel starts, whose start function enters the program with
//! the registers exec returns.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::chan::{Chan, NOPEN, OEXEC};
use crate::dat::{Access, MMU, Perm, ProcArch, PutError, UserRegs, UserSegment};
use crate::dev::open_name;
use crate::elf::{self, Elf, Segment};
use crate::error::{EBADARG, EBADEXEC, ENOVMEM, Error};
use crate::mem::{PAGE_SIZE_4K, VirtRange};
use crate::pagealloc::{allocate_physpage, free_physpage};
use crate::proc::pexit;
use crate::segment::{map_zeroed, set_bss, set_segments};
use crate::str::kstrcpy;
use crate::uaccess::{
    bad_address, copy_from_user, copy_to_user, try_copy_str_from_user, user_range_ok,
};

/// Exec the file `name`, with the arguments in the null-terminated array of
/// pointers at user address `argv`, as Plan 9's sysexec, and return the
/// registers to enter it with.  Before the point of no return, the file is
/// opened OEXEC, its header and program headers read and its layout
/// checked against its length, and the arguments copied in, and a failure
/// returns, leaving the process as it was.  The image itself is never held
/// in the kernel heap: past the point of no return each segment's pages
/// are read from the file where they belong, as Plan 9 pages from the
/// image channel on demand.  Holding a whole image — over a megabyte for
/// a user program — in the 4MiB heap exhausted it after a handful of
/// execs, since the heap allocator can't split or coalesce the blocks
/// images leave behind.  Plan 9 can't fail past the point of no return,
/// as it pages on demand, but r9 maps eagerly, so a failure there exits
/// the process with the error.
pub(crate) fn sysexec<A: ProcArch>(name: String, argv: usize) -> Result<UserRegs, Error> {
    let up = A::up();
    assert!(!up.is_null(), "exec: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, use its name space and current directory.  The new program
    // keeps both, as Plan 9's exec keeps up->pgrp and up->dot, so a
    // relative name execs from where the caller stands.
    let (pgrp, dot) = unsafe { ((*up).pgrp.clone(), (*up).dot().clone()) };
    let c = open_name(&name, OEXEC, &pgrp, &dot)?;
    let max = A::USTKTOP - A::USTKSIZE - PAGE_SIZE_4K - A::UTZERO;
    let length = usize::try_from(c.length()).unwrap_or(usize::MAX);
    if length < elf::EHDR_SIZE || length > max {
        return Err(EBADEXEC.into());
    }
    let mut ehdr = [0; elf::EHDR_SIZE];
    read_exact(&c, 0, &mut ehdr)?;
    let header = elf::header(&ehdr).map_err(|_| EBADEXEC)?;
    // The program headers' extent is validated against the file's
    // length, with checked arithmetic, before any read at the offset
    // the header claims: a mounted executable is untrusted, and its
    // phoff may be huge or wrap.  The buffer is bounded by
    // MAX_PHNUM and allocated fallibly, so a header the heap can't
    // hold is Enovmem, not an allocation panic.
    let phdr_len = header.phdr_len(length).map_err(|_| EBADEXEC)?;
    let mut phdr_bytes = Vec::new();
    phdr_bytes.try_reserve_exact(phdr_len).map_err(|_| ENOVMEM)?;
    phdr_bytes.resize(phdr_len, 0);
    read_exact(&c, header.phoff, &mut phdr_bytes)?;
    let phdrs: &[[u8; elf::PHDR_SIZE]] = phdr_bytes.as_chunks().0;
    let elf = elf::parse_phdrs(header, phdrs, length).map_err(|_| EBADEXEC)?;
    layout::<A>(&elf)?;
    tls_stack::<A>(elf.tls())?;
    let Some(args) = copy_argv::<A>(argv) else {
        // bad_address exits through pexit, which never unwinds this
        // stack, so every transient reference held here is released
        // explicitly first: the executable channel (not yet the
        // text channel, so this drop closes it, clunking a mounted
        // fid in this process's context), and the pgrp and dot
        // clones (the process's own are close_on_exit's to drop).
        drop((phdr_bytes, name, c, pgrp, dot));
        bad_address::<A>()
    };
    let args = args?;
    let pmmu = A::newpmmu().map_err(|_| ENOVMEM)?;
    close_cexec::<A>();
    replace_pmmu::<A>(pmmu);
    // The executable it was loaded from, for its text file, as Plan 9's
    // p->seg[TSEG].image->c: the channel opened OEXEC, kept past the
    // point of no return, so a failure before it leaves the old image's
    // channel in place, and a failure after it exits the process.  The
    // channel's mode is OREAD (openmode folds OEXEC to it), as Plan 9's
    // proctext expects.
    // SAFETY: up is the running process, and only its own syscalls, one
    // at a time, use its table entry.
    unsafe { (*up).info.set_text_chan(Some(c.clone())) };
    // What's left in the kernel is freed before a failure exits:
    // pexit never unwinds this stack, so the transient references
    // are released explicitly.  Dropping the local executable
    // channel, pgrp and dot clones only decrements them — the
    // process holds its own (the text channel set above, its pgrp
    // and its dot) — and close_on_exit, in pexit, drops those last
    // references in this process's context, clunking a mounted
    // executable's fid rather than leaking it on the dead stack.
    let r = {
        let argv: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
        exec_from::<A>(&elf, &mut |offset, buf| read_exact(&c, offset, buf), &name, &argv)
    };
    drop((args, phdr_bytes, name, c, pgrp, dot));
    match r {
        Ok(regs) => Ok(regs),
        Err(err) => pexit::<A>(err.as_bytes()),
    }
}

/// Fill `buf` with the file `c`'s bytes at `offset`, reading through its
/// device until it's full: a short file is Ebadexec, as a truncated image
/// is, and a device error is its own.  The offset arithmetic is checked
/// and a read that reports more bytes than it was given room for — a
/// malformed mounted peer's Rread count, say — is Ebadexec too, never
/// trusted into the buffer's accounting.
fn read_exact(c: &Arc<Chan>, offset: usize, buf: &mut [u8]) -> crate::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        let at = offset.checked_add(done).ok_or(EBADEXEC)?;
        let at = u64::try_from(at).map_err(|_| EBADEXEC)?;
        let n = c.dev().read(c, &mut buf[done..], at)?;
        let n = usize::try_from(n).map_err(|_| EBADEXEC)?;
        if n == 0 || n > buf.len() - done {
            return Err(EBADEXEC);
        }
        done += n;
    }
    Ok(())
}

/// The strings the null-terminated array of pointers at user address `argv`
/// points to, copied in, as sysexec's passes over it, but stopping with
/// Enovmem as soon as they won't fit on the new stack, as args_size checks.
/// None for a bad address, which kills the process, as sysexec's validaddr,
/// once the caller has freed what it holds.
fn copy_argv<A: ProcArch>(argv: usize) -> Option<crate::Result<Vec<Vec<u8>>>> {
    let limit = A::USTKSIZE / 4;
    let mut buf = vec![0; limit];
    let mut args: Vec<Vec<u8>> = Vec::new();
    let mut strings = 0;
    loop {
        let at = argv.saturating_add(8 * args.len());
        if !user_range_ok::<A>(at, 8, Access::Read) {
            return None;
        }
        let mut p = [0; 8];
        copy_from_user::<A>(&mut p, at);
        let s = u64::from_le_bytes(p) as usize;
        if s == 0 {
            return Some(Ok(args));
        }
        let n = try_copy_str_from_user::<A>(&mut buf, s)?;
        strings += n + 1;
        if n == limit || stack_size(strings, args.len() + 1) > limit {
            return Some(Err(ENOVMEM));
        }
        args.push(buf[..n].to_vec());
    }
}

/// Close the current process's descriptors opened OCEXEC, as sysexec's
/// fdclose of each CCEXEC channel, dropping them once the table's unlocked.
fn close_cexec<A: ProcArch>() {
    let up = A::up();
    assert!(!up.is_null(), "exec: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, replace its table.
    let closed: [Option<Arc<Chan>>; NOPEN] =
        unsafe { (*up).fds() }.with(|fds| core::array::from_fn(|i| fds[i].take_if(|c| c.cexec())));
    drop(closed);
}

/// Make `pmmu` the current process's address space, with no segments, and
/// release the old one and every page in it unless an RFMEM sibling
/// still shares it, in which case this process simply detaches and
/// the siblings keep the old image.
fn replace_pmmu<A: ProcArch>(pmmu: A::Pmmu) {
    let up = A::up();
    assert!(!up.is_null(), "exec: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, change its address space and segments.  Nothing refers to memory
    // through the old address space: what exec needs from it is copied in.
    unsafe {
        let old = (*up).pmmu.replace(Arc::new(pmmu));
        (*up).segments.clear();
        (*up).vm_regions.clear();
        (*up).bss = None;
        (*up).info.set_segments(Vec::new());
        (*up).info.set_bss(None);
        (*up).pmmu.with(|space| A::switch(space)).expect("the new space");
        if let Some(old) = old
            && let Some(old) = crate::dat::relinquish_space(old)
        {
            A::release(old, |pa| free_physpage(pa).expect("exec: couldn't free a process page"));
        }
    }
}

/// Load the ELF executable `image` into the current process, map its stack,
/// and push `argv` onto it, as Plan 9's sysexec does, and set the process's
/// text to the last element of `name`.  Return the registers to enter it
/// with.  The arguments are checked first, as in sysexec, so bad ones map
/// nothing.  As with load, a failure after that isn't undone: the caller
/// must exit the process.
pub fn exec<A: ProcArch>(image: &[u8], name: &str, argv: &[&[u8]]) -> crate::Result<UserRegs> {
    let elf = elf::parse(image).map_err(|_| EBADEXEC)?;
    exec_from::<A>(
        &elf,
        &mut |offset, buf| {
            buf.copy_from_slice(image.get(offset..offset + buf.len()).ok_or(EBADEXEC)?);
            Ok(())
        },
        name,
        argv,
    )
}

/// Exec the validated image `elf`, reading its segments' file bytes with
/// `read_at`, as exec does for an image in the kernel and sysexec for a
/// file.
fn exec_from<A: ProcArch>(
    elf: &Elf,
    read_at: &mut dyn FnMut(usize, &mut [u8]) -> crate::Result<()>,
    name: &str,
    argv: &[&[u8]],
) -> crate::Result<UserRegs> {
    args_size::<A>(argv)?;
    let tls = tls_stack::<A>(elf.tls())?;
    let (pc, mut segments) = load_from::<A>(elf, read_at)?;
    map_zeroed::<A>(stack::<A>()).map_err(|err| match err {
        PutError::AlreadyMapped => EBADEXEC,
        PutError::NoMemory => ENOVMEM,
    })?;
    // The argument stack grows down from below TLS, so neither pushing
    // arguments nor ordinary stack growth can overwrite the TLS template.
    if let Some(tls) = tls {
        copy_tls::<A>(tls, read_at)?;
    }
    let regs = push_args::<A>(pc, tls.map_or(A::USTKTOP, |tls| tls.tp), argv)?;
    segments.push(UserSegment { range: stack::<A>(), perm: Perm::Data });
    set_segments::<A>(segments);
    set_text::<A>(name);
    // The arguments, as the process was exec'd with, so its args file
    // can show them.
    let up = A::up();
    assert!(!up.is_null(), "exec: no current process");
    // SAFETY: up is the running process, which is setting itself up.
    unsafe {
        (*up).info.set_args(argv.iter().map(|a| a.to_vec()).collect());
    }
    // Last step of successful exec, also for kernel-launched executables.
    // An image without static TLS must not inherit the old thread pointer.
    A::user_tp_write(tls.map_or(0, |tls| tls.tp as u64));
    Ok(regs)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TlsStack {
    tp: usize,
    data: usize,
    template: elf::Tls,
}

/// AArch64 ELF Variant I: TP points to a 16-byte TCB, then alignment
/// padding, then the TLS image. See Arm SYSVABI64 TLS addressing and
/// lld's AArch64 getTlsTpOffset (preserve p_vaddr's alignment residue).
/// Reserve at most one quarter of the mapped stack above the initial SP;
/// another quarter can be arguments, leaving at least half for stack use.
/// There is no separate allocator or dynamic TLS area in this first slice.
fn tls_stack<A: MMU>(template: Option<elf::Tls>) -> crate::Result<Option<TlsStack>> {
    let Some(template) = template else { return Ok(None) };
    let align = template.align.max(16);
    let delta = 16 + (template.vaddr.wrapping_sub(16) & (template.align - 1));
    let size = delta.checked_add(template.memsz).ok_or(EBADEXEC)?;
    let tp = A::USTKTOP.checked_sub(size).ok_or(EBADEXEC)? & !(align - 1);
    if A::USTKTOP - tp > A::USTKSIZE / 4 {
        return Err(EBADEXEC);
    }
    Ok(Some(TlsStack { tp, data: tp + delta, template }))
}

/// The stack is freshly zeroed, including the TCB, padding and .tbss.
/// Copy only file bytes, without allocating an unbounded kernel buffer.
fn copy_tls<A: ProcArch>(
    tls: TlsStack,
    read_at: &mut dyn FnMut(usize, &mut [u8]) -> crate::Result<()>,
) -> crate::Result<()> {
    let mut buf = [0u8; 512];
    let mut done = 0;
    while done < tls.template.filesz {
        let n = buf.len().min(tls.template.filesz - done);
        read_at(tls.template.offset + done, &mut buf[..n])?;
        copy_to_user::<A>(tls.data + done, &buf[..n]);
        done += n;
    }
    Ok(())
}

/// Set the current process's text to the last element of `name`, as Plan
/// 9's sysexec sets up->text to elem.  Mirrored in its table entry.
fn set_text<A: ProcArch>(name: &str) {
    let elem = name.rsplit('/').next().unwrap_or_default();
    let up = A::up();
    assert!(!up.is_null(), "exec: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, change its text.
    unsafe {
        kstrcpy(&mut (*up).text, elem);
        (*up).info.set_text((*up).text);
    };
}

/// Check that `argv` can be pushed onto a stack, and return the size of its
/// strings, NULs included.  The arguments may use at most a quarter of the
/// stack, as in Linux, and a string may not contain a NUL.
fn args_size<A: MMU>(argv: &[&[u8]]) -> crate::Result<usize> {
    if argv.iter().any(|a| a.contains(&0)) {
        return Err(EBADARG);
    }
    let Some(strings) = argv.iter().try_fold(0usize, |n, a| n.checked_add(a.len() + 1)) else {
        return Err(ENOVMEM);
    };
    if stack_size(strings, argv.len()) > A::USTKSIZE / 4 {
        return Err(ENOVMEM);
    }
    Ok(strings)
}

/// The stack `nargs` arguments take, given their strings' size, NULs
/// included: the strings, their pointers and the null after them, and 8
/// bytes of padding, the most a 16-byte aligned top leaves below them.
fn stack_size(strings: usize, nargs: usize) -> usize {
    strings.next_multiple_of(8).saturating_add(8 * (nargs + 1) + 8)
}

/// Push `argv` below `top` in the current user address space: its strings,
/// each NUL-terminated, then below them the array of pointers to them, ending
/// in a null pointer.  Return the registers to start at `pc` with: a stack
/// pointer below the array, 16-byte aligned as AAPCS64 needs, and argc and
/// argv.  If args_size refuses the arguments, nothing is written.
pub fn push_args<A: ProcArch>(pc: usize, top: usize, argv: &[&[u8]]) -> crate::Result<UserRegs> {
    assert!(top.is_multiple_of(16), "push_args: top {top:#x} isn't 16-byte aligned");
    let strings = args_size::<A>(argv)?;
    let argvp = ((top - strings) & !7) - 8 * (argv.len() + 1);
    let mut s = top - strings;
    for (i, a) in argv.iter().enumerate() {
        copy_to_user::<A>(s, a);
        copy_to_user::<A>(s + a.len(), &[0]);
        copy_to_user::<A>(argvp + 8 * i, &(s as u64).to_le_bytes());
        s += a.len() + 1;
    }
    copy_to_user::<A>(argvp + 8 * argv.len(), &0u64.to_le_bytes());
    Ok(UserRegs { pc, sp: argvp & !15, argc: argv.len(), argv: argvp })
}

/// Load the ELF executable `image` into the current process: map each of its
/// segments, set its bss to what follows its data, and return its entry
/// point and the segments its pages make, for the caller to record.
pub fn load<A: ProcArch>(image: &[u8]) -> crate::Result<(usize, Vec<UserSegment>)> {
    let elf = elf::parse(image).map_err(|_| EBADEXEC)?;
    load_from::<A>(&elf, &mut |offset, buf| {
        buf.copy_from_slice(image.get(offset..offset + buf.len()).ok_or(EBADEXEC)?);
        Ok(())
    })
}

/// Load the validated image `elf` into the current process, reading each
/// segment's file bytes with `read_at` a page at a time, set its bss to
/// what follows its data, and return its entry point and the segments its
/// pages make, for the caller to record.  The layout is checked before
/// anything is mapped.  A failure while mapping isn't undone, as there's
/// no going back after Plan 9's point of no return: the caller must exit
/// the process, whose release frees what was mapped.
fn load_from<A: ProcArch>(
    elf: &Elf,
    read_at: &mut dyn FnMut(usize, &mut [u8]) -> crate::Result<()>,
) -> crate::Result<(usize, Vec<UserSegment>)> {
    let bss = layout::<A>(elf)?;
    // One bounded, reusable page of scratch for every segment page,
    // allocated fallibly and dropped on every exit from here: each
    // page's file bytes are read into it outside any kmap, since a
    // mounted executable's read is a 9P RPC that may sleep, and a
    // temporary per-CPU kmap slot must not be held across it.
    let mut scratch = Vec::new();
    scratch.try_reserve_exact(PAGE_SIZE_4K).map_err(|_| ENOVMEM)?;
    scratch.resize(PAGE_SIZE_4K, 0);
    for seg in elf.segments() {
        load_segment::<A>(&seg, &mut scratch, read_at)?;
    }
    set_bss::<A>(bss);
    Ok((elf.entry(), segments(elf, bss)))
}

/// The user stack's pages.
fn stack<A: MMU>() -> VirtRange {
    VirtRange::new(A::USTKTOP - A::USTKSIZE, A::USTKTOP)
}

/// The segments `elf`'s pages make, given its `bss`, as Plan 9's TSEG and
/// DSEG: each loadable segment's pages, but the data's only up to the bss's
/// start, rounded up, since the bss owns the pages from there, which brk_
/// frees when it shrinks.
fn segments(elf: &Elf, bss: VirtRange) -> Vec<UserSegment> {
    elf.segments()
        .map(|seg| {
            let start = seg.vaddr & !(PAGE_SIZE_4K - 1);
            let end = match seg.perm {
                Perm::Data => bss.start.next_multiple_of(PAGE_SIZE_4K),
                _ => (seg.vaddr + seg.memsz).next_multiple_of(PAGE_SIZE_4K),
            };
            UserSegment { range: VirtRange::new(start, end), perm: seg.perm }
        })
        .filter(|s| s.range.start < s.range.end)
        .collect()
}

/// Check that `elf` fits the user address space, between UTZERO and the guard
/// page below the stack, as text and rodata, then at most one data segment at
/// the top, which the bss follows.  Return the bss.
fn layout<A: MMU>(elf: &Elf) -> crate::Result<VirtRange> {
    let top = A::USTKTOP - A::USTKSIZE - PAGE_SIZE_4K;
    let mut data = None;
    let mut end = A::UTZERO;
    for seg in elf.segments() {
        if data.is_some() || seg.vaddr < A::UTZERO || seg.vaddr + seg.memsz > top {
            return Err(EBADEXEC);
        }
        end = seg.vaddr + seg.memsz;
        if seg.perm == Perm::Data {
            data = Some(seg);
        }
    }
    let pgend = |addr: usize| addr.next_multiple_of(PAGE_SIZE_4K);
    Ok(match data {
        Some(d) => VirtRange::new(d.vaddr + d.filesz, pgend(d.vaddr + d.memsz)),
        None => VirtRange::new(pgend(end), pgend(end)),
    })
}

/// Map each page `seg` touches, holding its file bytes, read with
/// `read_at` into `scratch`, and zero elsewhere.  A page's bytes are
/// read before its page is allocated and mapped: the read may block
/// (a mounted executable's 9P RPC), so it happens outside `A::kmap`,
/// whose temporary per-CPU slots are few and must not be retained
/// across sleeping I/O — concurrent execs from a slow mount would
/// exhaust them and panic the next kmap user.  The mapping is taken
/// only to zero the page and copy the staged bytes in, and a failed
/// read has allocated nothing to clean up.
fn load_segment<A: MMU>(
    seg: &Segment,
    scratch: &mut [u8],
    read_at: &mut dyn FnMut(usize, &mut [u8]) -> crate::Result<()>,
) -> crate::Result<()> {
    let start = seg.vaddr & !(PAGE_SIZE_4K - 1);
    let end = (seg.vaddr + seg.memsz).next_multiple_of(PAGE_SIZE_4K);
    for va in (start..end).step_by(PAGE_SIZE_4K) {
        let range = stage_page(seg, va, scratch, read_at)?;
        let pa = allocate_physpage().map_err(|_| ENOVMEM)?;
        A::kmap(pa, |p| {
            // SAFETY: p maps the whole of the newly allocated page, which
            // nothing else refers to.
            let page = unsafe { core::slice::from_raw_parts_mut(p, PAGE_SIZE_4K) };
            fill_page(page, &range, scratch);
        });
        A::put(va, pa, seg.perm).map_err(|err| {
            free_physpage(pa).expect("load: couldn't free an unmapped page");
            match err {
                PutError::AlreadyMapped => EBADEXEC,
                PutError::NoMemory => ENOVMEM,
            }
        })?;
    }
    Ok(())
}

/// Read the file bytes of the page at `va` in `seg` into the start of
/// `scratch` (a page of it), and return the range of the page they
/// belong in, empty for a page past the file bytes.  This is the
/// potentially blocking half of loading a page, kept apart from the
/// kmap half so it never runs with a mapping held.
fn stage_page(
    seg: &Segment,
    va: usize,
    scratch: &mut [u8],
    read_at: &mut dyn FnMut(usize, &mut [u8]) -> crate::Result<()>,
) -> crate::Result<core::ops::Range<usize>> {
    debug_assert!(scratch.len() >= PAGE_SIZE_4K);
    let file_end = seg.vaddr + seg.filesz;
    let (lo, hi) = (va.max(seg.vaddr), (va + PAGE_SIZE_4K).min(file_end));
    if lo >= hi {
        return Ok(0..0);
    }
    read_at(seg.offset + (lo - seg.vaddr), &mut scratch[..hi - lo])?;
    Ok(lo - va..hi - va)
}

/// Zero `page` and copy the staged bytes in `scratch` into `range`:
/// the whole of what loading a page does inside its kmap.
fn fill_page(page: &mut [u8], range: &core::ops::Range<usize>, scratch: &[u8]) {
    page.fill(0);
    page[range.clone()].copy_from_slice(&scratch[..range.len()]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dat::ProcArch;
    use crate::fake::{Fake, USTKTOP, mapped, user_mem};
    use crate::pgrp::Pgrp;

    /// The ELF loader's test program, built by xtask (user/elftest).
    static ELFTEST: &[u8] = include_bytes!(concat!(env!("R9_USER_BIN"), "/elftest"));

    /// ELFTEST with program header `i`'s field at `off` replaced by `value`.
    fn patched(i: usize, off: usize, value: u64) -> Vec<u8> {
        let mut image = ELFTEST.to_vec();
        let at = 64 + i * 56 + off;
        image[at..at + 8].copy_from_slice(&value.to_le_bytes());
        image
    }

    fn layout_of(image: &[u8]) -> crate::Result<VirtRange> {
        layout::<Fake>(&elf::parse(image).expect("didn't parse"))
    }

    #[test]
    fn tls_stack_variant_i_layout_is_bounded_and_preserves_residue() {
        assert_eq!(tls_stack::<Fake>(None), Ok(None));
        let template = elf::Tls { vaddr: 0x10170, offset: 0x170, filesz: 8, memsz: 20, align: 128 };
        let tls = tls_stack::<Fake>(Some(template)).unwrap().unwrap();
        assert_eq!(tls.tp % 128, 0);
        assert_eq!(tls.data - tls.tp, 112);
        assert_eq!(tls.data % 128, 0x70);
        assert!(tls.data + template.memsz <= USTKTOP);
        let limit = <Fake as MMU>::USTKSIZE / 4;
        assert!(USTKTOP - tls.tp <= limit);
        let tls =
            tls_stack::<Fake>(Some(elf::Tls { vaddr: 0, align: 1, ..template })).unwrap().unwrap();
        assert_eq!(tls.data - tls.tp, 16);
        assert_eq!(tls.tp % 16, 0);
        for bad in [
            elf::Tls { memsz: limit, ..template },
            elf::Tls { memsz: usize::MAX, ..template },
            elf::Tls { align: 1 << 30, ..template },
        ] {
            assert_eq!(tls_stack::<Fake>(Some(bad)), Err(EBADEXEC));
        }
    }

    #[test]
    fn static_tls_copies_only_template_file_bytes() {
        let mut mem = user_mem();
        let tp = mem.0.as_mut_ptr().addr();
        let data = tp + 128;
        let tls = TlsStack {
            tp,
            data,
            template: elf::Tls { vaddr: 0, offset: 500, filesz: 700, memsz: 1000, align: 128 },
        };
        let mut calls = Vec::new();
        copy_tls::<Fake>(tls, &mut |off, buf| {
            calls.push((off, buf.len()));
            buf.fill(0x42);
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, vec![(500, 512), (1012, 188)]);
        assert!(mem.0[..128].iter().all(|&x| x == 0));
        assert!(mem.0[128..828].iter().all(|&x| x == 0x42));
        assert!(mem.0[828..1128].iter().all(|&x| x == 0));
    }

    #[test]
    fn elftest_layout() {
        // The bss starts after the data's file bytes, and ends on a page.
        let elf = elf::parse(ELFTEST).expect("didn't parse");
        let data = elf.segments().find(|s| s.perm == Perm::Data).expect("no data");
        let end = (data.vaddr + data.memsz).next_multiple_of(PAGE_SIZE_4K);
        let bss = VirtRange::new(data.vaddr + data.filesz, end);
        assert_eq!(layout_of(ELFTEST), Ok(bss));
    }

    #[test]
    fn bad_layouts() {
        // Text moved down a page from UTZERO, and its entry with it.
        let entry = u64::from_le_bytes(ELFTEST[24..32].try_into().unwrap());
        let mut low = patched(0, 16, 0xf000);
        low[24..32].copy_from_slice(&(entry - 0x1000).to_le_bytes());
        assert_eq!(layout_of(&low), Err(EBADEXEC), "text below UTZERO");
        let guard = (USTKTOP - <Fake as MMU>::USTKSIZE - PAGE_SIZE_4K) as u64;
        assert_eq!(layout_of(&patched(2, 16, guard)), Err(EBADEXEC), "data in the guard page");
        // Rodata made writable: a second data segment.
        let mut two = ELFTEST.to_vec();
        two[64 + 56 + 4] = 6;
        assert_eq!(layout_of(&two), Err(EBADEXEC), "a segment above the data");
    }

    #[test]
    fn push_args_layout() {
        let mut mem = user_mem();
        // Not zero, so the NULs and the null pointer must be written.
        mem.0[..PAGE_SIZE_4K].fill(0xff);
        let base = mem.0.as_mut_ptr() as usize;
        let top = base + PAGE_SIZE_4K;
        let regs = push_args::<Fake>(0x10000, top, &[b"a", b"bc", b""]).expect("push_args");
        let UserRegs { pc, sp, argc, argv } = regs;
        assert_eq!((pc, argc), (0x10000, 3));
        assert_eq!(&mem.0[PAGE_SIZE_4K - 6..PAGE_SIZE_4K], b"a\0bc\0\0", "the strings");
        assert_eq!(argv, top - 8 - 32, "8-aligned below the strings");
        let at = argv - base;
        let ptrs: Vec<u64> = mem.0[at..at + 32]
            .chunks(8)
            .map(|p| u64::from_le_bytes(p.try_into().unwrap()))
            .collect();
        let s = (top - 6) as u64;
        assert_eq!(ptrs, [s, s + 2, s + 5, 0], "pointers to each, then null");
        assert_eq!(sp, argv & !15);
        assert!(sp.is_multiple_of(16));
    }

    #[test]
    fn push_args_empty() {
        let mut mem = user_mem();
        mem.0[..PAGE_SIZE_4K].fill(0xff);
        let top = mem.0.as_mut_ptr() as usize + PAGE_SIZE_4K;
        let UserRegs { sp, argc, argv, .. } = push_args::<Fake>(0, top, &[]).expect("push_args");
        assert_eq!(argc, 0);
        assert_eq!(argv, top - 8);
        assert_eq!(&mem.0[PAGE_SIZE_4K - 8..PAGE_SIZE_4K], &[0; 8], "just the null pointer");
        assert_eq!(sp, top - 16);
    }

    #[test]
    fn push_args_refuses_bad_args() {
        let mut mem = user_mem();
        let top = mem.0.as_mut_ptr() as usize + PAGE_SIZE_4K;
        let big = vec![b'x'; <Fake as MMU>::USTKSIZE / 4];
        assert_eq!(push_args::<Fake>(0, top, &[&big]), Err(ENOVMEM), "a quarter of the stack");
        assert_eq!(push_args::<Fake>(0, top, &[b"a\0b"]), Err(EBADARG), "a NUL in a string");
        assert!(mem.0.iter().all(|&b| b == 0), "something was written");
    }

    #[test]
    fn elftest_segments() {
        let elf = elf::parse(ELFTEST).expect("didn't parse");
        let bss = layout_of(ELFTEST).expect("a layout");
        let segs = segments(&elf, bss);
        let page = |a: usize| a & !(PAGE_SIZE_4K - 1);
        let pgend = |a: usize| a.next_multiple_of(PAGE_SIZE_4K);

        // One for each loadable segment, in order, with its perm.
        let perms: Vec<Perm> = elf.segments().map(|s| s.perm).collect();
        assert_eq!(segs.iter().map(|s| s.perm).collect::<Vec<_>>(), perms);

        // The text and rodata are their whole pages; the data, the pages up
        // to the bss's, which start with the page after its last file byte.
        for (seg, s) in elf.segments().zip(&segs) {
            let end = match seg.perm {
                Perm::Data => pgend(seg.vaddr + seg.filesz),
                _ => pgend(seg.vaddr + seg.memsz),
            };
            assert_eq!(s.range, VirtRange::new(page(seg.vaddr), end), "{:?}", seg.perm);
        }

        // Together with the bss's pages, they're the pages load maps, each
        // once.
        let mut pages: Vec<usize> =
            segs.iter().flat_map(|s| (s.range.start..s.range.end).step_by(PAGE_SIZE_4K)).collect();
        pages.extend((pgend(bss.start)..bss.end).step_by(PAGE_SIZE_4K));
        let mut loaded: Vec<usize> = elf
            .segments()
            .flat_map(|s| (page(s.vaddr)..pgend(s.vaddr + s.memsz)).step_by(PAGE_SIZE_4K))
            .collect();
        pages.sort();
        loaded.sort();
        assert_eq!(pages, loaded);
    }

    #[test]
    fn exec_checks_args_before_loading() {
        // A bad argument is refused before load, which would fail for want of
        // memory on the host.
        assert_eq!(exec::<Fake>(ELFTEST, "elftest", &[b"a\0b"]), Err(EBADARG));
        assert!(mapped().is_empty());
    }

    /// A device whose one file is `LEN` bytes of 'x'.
    struct Big;
    const LEN: u64 = 100;

    impl crate::dev::Dev for Big {
        fn dc(&self) -> char {
            'B'
        }
        fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
            unreachable!()
        }
        fn walk(&self, _c: &Arc<Chan>, _elems: &[&str]) -> crate::Result<Arc<Chan>> {
            unreachable!()
        }
        fn open(&self, _c: &Arc<Chan>, _omode: u32) -> crate::Result<Arc<Chan>> {
            unreachable!()
        }
        fn read(&self, _c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
            let n = (LEN.saturating_sub(offset) as usize).min(buf.len()).min(7);
            buf[..n].fill(b'x');
            Ok(n as u64)
        }
        fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
            unreachable!()
        }
        fn close(&self, _c: &Chan) {}
    }

    #[test]
    fn read_exact_fills_through_short_reads_or_reports_a_short_file() {
        let qid = crate::chan::Qid { path: 0, kind: 0 };
        let c = Chan::opened(&Big, qid, 0, LEN);
        let mut buf = [0; 100];
        read_exact(&c, 0, &mut buf).expect("the whole file, in short reads");
        assert_eq!(buf, [b'x'; 100]);
        // Past the end is a truncated image.
        assert_eq!(read_exact(&c, 99, &mut buf[..2]), Err(EBADEXEC));
        assert_eq!(read_exact(&c, 100, &mut buf[..1]), Err(EBADEXEC));
    }

    /// A device whose read reports `REPORT` bytes whatever room it
    /// was given, as a malformed mounted peer's Rread count would.
    struct Lying<const REPORT: u64>;

    impl<const REPORT: u64> crate::dev::Dev for Lying<REPORT> {
        fn dc(&self) -> char {
            'L'
        }
        fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
            unreachable!()
        }
        fn walk(&self, _c: &Arc<Chan>, _elems: &[&str]) -> crate::Result<Arc<Chan>> {
            unreachable!()
        }
        fn open(&self, _c: &Arc<Chan>, _omode: u32) -> crate::Result<Arc<Chan>> {
            unreachable!()
        }
        fn read(&self, _c: &Arc<Chan>, buf: &mut [u8], _offset: u64) -> crate::Result<u64> {
            let n = usize::try_from(REPORT).unwrap_or(usize::MAX).min(buf.len());
            buf[..n].fill(b'x');
            Ok(REPORT)
        }
        fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
            unreachable!()
        }
        fn close(&self, _c: &Chan) {}
    }

    #[test]
    fn read_exact_refuses_an_overreported_read() {
        let qid = crate::chan::Qid { path: 0, kind: 0 };
        let mut buf = [0; 8];
        // One byte more than the buffer, and a count that doesn't
        // fit a usize at all: both Ebadexec, neither trusted.
        let c = Chan::opened(&Lying::<9>, qid, 0, 100);
        assert_eq!(read_exact(&c, 0, &mut buf), Err(EBADEXEC), "overreported by one");
        let c = Chan::opened(&Lying::<{ u64::MAX }>, qid, 0, 100);
        assert_eq!(read_exact(&c, 0, &mut buf), Err(EBADEXEC), "a huge count");
        // Exactly the buffer is a full read, not an overreport.
        let c = Chan::opened(&Lying::<8>, qid, 0, 100);
        read_exact(&c, 0, &mut buf).expect("exactly full");
        assert_eq!(buf, [b'x'; 8]);
    }

    #[test]
    fn read_exact_checks_its_offset_arithmetic() {
        // A one-byte-at-a-time device: the second read's offset
        // would wrap past usize::MAX, so it is refused before the
        // device is asked again.
        let qid = crate::chan::Qid { path: 0, kind: 0 };
        let c = Chan::opened(&Lying::<1>, qid, 0, 100);
        let mut buf = [0; 2];
        assert_eq!(read_exact(&c, usize::MAX, &mut buf), Err(EBADEXEC));
        assert_eq!(buf, [b'x', 0], "only the first byte was read");
    }

    #[test]
    fn stage_and_fill_a_page_without_a_mapping_held() {
        // The two halves of loading a page: stage_page reads into
        // scratch (the blocking half, outside any kmap), fill_page
        // zeroes and copies (the whole kmap half).  A segment
        // starting mid-page, its file bytes ending mid-page, then a
        // bss-only page reusing the same scratch.
        let seg = Segment {
            vaddr: 0x10_800,
            memsz: 0x1800,
            offset: 0x800,
            filesz: 0x900,
            perm: Perm::Data,
        };
        let mut scratch = vec![0xee; PAGE_SIZE_4K];
        let reads = core::cell::RefCell::new(Vec::new());
        let mut read_at = |offset: usize, buf: &mut [u8]| {
            reads.borrow_mut().push((offset, buf.len()));
            buf.fill(b'y');
            Ok(())
        };
        let range = stage_page(&seg, 0x10_000, &mut scratch, &mut read_at).expect("stage");
        assert_eq!(range, 0x800..0x1000);
        assert_eq!(*reads.borrow(), [(0x800, 0x800)]);
        let mut page = [0xff; PAGE_SIZE_4K];
        fill_page(&mut page, &range, &scratch);
        assert!(page[..0x800].iter().all(|&b| b == 0), "zero before the segment");
        assert!(page[0x800..].iter().all(|&b| b == b'y'), "the file bytes");
        // The next page holds the last 0x100 file bytes, then bss:
        // the reused scratch's stale bytes past them must not leak.
        let range = stage_page(&seg, 0x11_000, &mut scratch, &mut read_at).expect("stage");
        assert_eq!(range, 0..0x100);
        assert_eq!(*reads.borrow(), [(0x800, 0x800), (0x1000, 0x100)]);
        fill_page(&mut page, &range, &scratch);
        assert!(page[..0x100].iter().all(|&b| b == b'y'));
        assert!(page[0x100..].iter().all(|&b| b == 0), "bss is zero, not stale scratch");
        // A page wholly past the file bytes reads nothing.
        let range = stage_page(&seg, 0x12_000, &mut scratch, &mut read_at).expect("stage");
        assert_eq!(range, 0..0);
        assert_eq!(reads.borrow().len(), 2, "no read for a bss page");
        // A failed read is the error, with nothing staged to copy.
        let err = stage_page(&seg, 0x10_000, &mut scratch, &mut |_, _| Err(EBADEXEC));
        assert_eq!(err, Err(EBADEXEC));
    }

    #[test]
    fn copy_argv_copies_or_reports_a_bad_address() {
        let mut mem = user_mem();
        let base = mem.base();
        let unmapped = base + 2 * PAGE_SIZE_4K;
        let put = |mem: &mut crate::fake::Mem, at: usize, p: usize| {
            mem.0[at..at + 8].copy_from_slice(&(p as u64).to_le_bytes())
        };
        mem.0[256..259].copy_from_slice(b"ab\0");
        mem.0[260..261].copy_from_slice(b"\0");
        put(&mut mem, 0, base + 256);
        put(&mut mem, 8, base + 260);
        put(&mut mem, 16, 0);
        assert_eq!(copy_argv::<Fake>(base), Some(Ok(vec![b"ab".to_vec(), vec![]])));
        assert_eq!(copy_argv::<Fake>(unmapped), None, "an unmapped array");
        put(&mut mem, 8, unmapped);
        assert_eq!(copy_argv::<Fake>(base), None, "an unmapped string");
        // A string that runs off its page into the unmapped one.
        mem.0[PAGE_SIZE_4K..2 * PAGE_SIZE_4K].fill(b'x');
        put(&mut mem, 8, base + PAGE_SIZE_4K);
        assert_eq!(copy_argv::<Fake>(base), None, "a string reaching an unmapped page");
        // Too many: the same string, a quarter of the stack.
        mem.0[2 * PAGE_SIZE_4K - 1] = 0;
        for i in 0..5 {
            put(&mut mem, 8 * i, base + PAGE_SIZE_4K);
        }
        put(&mut mem, 40, 0);
        assert_eq!(copy_argv::<Fake>(base), Some(Err(ENOVMEM)), "too many");
    }

    #[test]
    fn close_cexec_closes_only_ocexec() {
        use crate::chan::{OCEXEC, OWRITE};
        let mut p = crate::proc::newproc::<Fake>(|| {}).expect("newproc");
        Fake::set_up(&mut *p);
        let cexec = open_name("#c/cons", OWRITE | OCEXEC, &Pgrp::new(), &crate::dev::root())
            .expect("an OCEXEC open");
        assert!(cexec.cexec(), "OCEXEC is recorded");
        p.fds().with(|fds| {
            fds[3] = Some(cexec.clone());
            fds[4] = fds[1].clone();
            fds[5] = Some(cexec);
        });
        close_cexec::<Fake>();
        let open: Vec<bool> = p.fds().with(|fds| fds.iter().map(Option::is_some).collect());
        assert_eq!(&open[..6], [true, true, true, false, true, false], "both of OCEXEC's dups");
        Fake::set_up(core::ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { crate::proc::reap(*p) };
    }

    /// Exec detaches an RFMEM thread: replacing its address space
    /// leaves the sibling's space and metadata untouched, the
    /// sibling's layout mutable again, and each space released only
    /// at its last reference.  The /proc mem handle is the same one
    /// throughout; that it names the new space is dat's
    /// mem_handle_tracks_exec_replacing_the_address_space.
    #[test]
    fn exec_detaches_an_rfmem_sibling() {
        use crate::fake::held;
        use sys::{RFMEM, RFPROC};
        let mut parent = crate::proc::newproc::<Fake>(|| {}).expect("newproc");
        parent.segments =
            vec![UserSegment { range: VirtRange::new(0x20000, 0x21000), perm: Perm::Data }];
        parent.bss = Some(VirtRange::new(0x21000, 0x22000));
        Fake::set_up(&mut *parent);
        crate::proc::rfork::<Fake>(RFPROC | RFMEM).expect("rfork RFMEM");
        Fake::set_up(core::ptr::null_mut());
        let node = crate::mcslock::LockNode::new();
        let mut child = Fake::run_queue().ilock(&node).pop().expect("the RFMEM child");
        assert!(child.pmmu.same_space(&parent.pmmu), "shared before exec");
        assert_eq!(held().0, 1);
        assert!(child.info.address_space().is_some(), "a mem handle before exec");

        Fake::set_up(&mut *child);
        replace_pmmu::<Fake>(Fake::newpmmu().expect("a new address space"));
        Fake::set_up(core::ptr::null_mut());
        assert!(!child.pmmu.same_space(&parent.pmmu), "detached by exec");
        assert_eq!(held().0, 2, "the sibling keeps the old space");
        assert!(child.segments.is_empty() && child.vm_regions.is_empty() && child.bss.is_none());
        assert_eq!(parent.segments.len(), 1, "the sibling's metadata is untouched");
        assert_eq!(parent.bss, Some(VirtRange::new(0x21000, 0x22000)));
        assert!(child.info.address_space().is_some(), "a mem handle after exec");
        Fake::set_up(&mut *parent);
        assert_eq!(crate::proc::check_layout_mutable::<Fake>(), Ok(()), "mutable again");
        Fake::set_up(core::ptr::null_mut());

        // SAFETY: nothing runs in the fake processes.
        unsafe { crate::proc::reap(*parent) };
        assert_eq!(held().0, 1, "the exec'd child's own space remains");
        // SAFETY: as above.
        unsafe { crate::proc::reap(*child) };
        assert_eq!(held(), (0, 0), "each space released at its last reference");
    }

    #[test]
    fn load_maps_nothing_without_memory() {
        // The host page allocator has nothing free.
        assert_eq!(load::<Fake>(ELFTEST), Err(ENOVMEM));
        assert!(mapped().is_empty());
    }
}
