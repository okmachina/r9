//! The process filesystem, after Plan 9's port/devproc.c: /proc lists
//! the processes, and /proc/<pid>/ shows one of them, its status,
//! arguments, descriptors, name space, segments, and control files.
//! It is how ps, debuggers, and kill work.  What Plan 9's devproc
//! reads from the process itself, r9 reads from the process table,
//! which mirrors the process as it changes, so no device code touches
//! a running process.
//!
//! The qid packs what Plan 9's packs: 5 bits of file type, the slot
//! above them, the pid above that, so a path names one file of one
//! process, and a process that has gone is not found.  Plan 9's qid
//! carries the pid in its version; r9's Qid has no version, so the
//! pid is in the path's high bits instead.
//!
//! The files Plan 9 has that r9 cannot serve are refused with a
//! reason, not faked: the register files and `proc`, because r9 has
//! no arch register-save primitive to read a stopped process's
//! registers from, and no stable C layout of its Proc to copy; the
//! EDF ctl commands, because r9 has no EDF scheduler; kernel
//! addresses in `mem`, because r9 has no kernel memory map exposed
//! to port code; and a
//! note to a process asleep on a Rendez, which is not woken by it
//! (see `post_note` in proctab: waking it needs a rendval, a
//! scheduler change, not a device one).

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sys::{DMDIR, ERRMAX, MAFTER, MBEFORE, MCACHE, MCREATE};

use crate::chan::{Chan, ORDWR, OREAD, OWRITE, QTDIR, QTFILE, Qid, openmode};
use crate::dat::{KNAMELEN, Perm, State};
use crate::dev::{Dev, perm_ok, readstr};
use crate::error::{
    EBADARG, EBADCTL, EBADFD, EGREG, EISDIR, ENONEXIST, ENOREG, ENOTDIR, ENOTSUP, EPERM, EPROCDIED,
    ETOOBIG, ETOOSMALL,
};
use crate::fcall::Stat;
use crate::mcslock::{Lock, LockNode};
use crate::proc::{procstopwait, start_stopped, wait_on};
use crate::proctab::{self, ProcCtl, ProcInfo};
use crate::syscall::quote;

/// The process device, as Plan 9's procdevtab, reached as #p.
pub struct ProcDev;

pub static PROC: ProcDev = ProcDev;

/// The user a /proc file belongs to, as Plan 9's host owner: r9 has
/// no user model, and its processes are the system user.
const USER: &str = "eve";

/// The mode of a directory, as Plan 9's procdir gives it.
const DIR_MODE: u32 = 0o555;

/// The bits of a qid path, as Plan 9 packs them: 5 bits of file, the
/// slot above them, the pid above that.
const QSHIFT: u64 = 5;
const PIDSHIFT: u64 = 32;

/// A file in a process's directory, as Plan 9's procdir: its name,
/// its qid's file type, its mode, and its length, where a length is
/// known.  The types keep Plan 9's numbers, so a reader that knows
/// them reads r9's /proc as it reads Plan 9's.  A mode of 0 takes
/// the process's procmode, as procgen does.
struct File {
    name: &'static str,
    qtype: u64,
    mode: u32,
    length: u64,
}

const QDIR: u64 = 0;
const QTRACE: u64 = 1;
const QARGS: u64 = 2;
const QCTL: u64 = 3;
const QFD: u64 = 4;
const QFPREGS: u64 = 5;
const QKREGS: u64 = 6;
const QMEM: u64 = 7;
const QNOTE: u64 = 8;
const QNOTEID: u64 = 9;
const QNOTEPG: u64 = 10;
const QNS: u64 = 11;
const QPROC: u64 = 12;
const QREGS: u64 = 13;
const QSEGMENT: u64 = 14;
const QSTATUS: u64 = 15;
const QTEXT: u64 = 16;
const QWAIT: u64 = 17;
const QPROFILE: u64 = 18;
const QSYSCALL: u64 = 19;

/// The length of a status, as Plan 9's STATSIZE: two names, a state,
/// and nine numbers.
const STATSIZE: usize = 2 * KNAMELEN + 12 + 9 * 12;

/// The size of a formatted number, as Plan 9's NUMSIZE: a number
/// right-aligned in 11, and a trailing space.
const NUMSIZE: usize = 12;

/// The log of a profile counter's resolution, as Plan 9's LRESPROF:
/// one counter per 8 bytes of text.
const LRESPROF: u32 = 3;

const FILES: &[File] = &[
    File { name: "args", qtype: QARGS, mode: 0o660, length: 0 },
    File { name: "ctl", qtype: QCTL, mode: 0, length: 0 },
    File { name: "fd", qtype: QFD, mode: 0o444, length: 0 },
    // The register files have no length in r9: there is no arch
    // register-save size to report, and their reads are refused.
    File { name: "fpregs", qtype: QFPREGS, mode: 0, length: 0 },
    File { name: "kregs", qtype: QKREGS, mode: 0o400, length: 0 },
    File { name: "mem", qtype: QMEM, mode: 0, length: 0 },
    File { name: "note", qtype: QNOTE, mode: 0, length: 0 },
    File { name: "noteid", qtype: QNOTEID, mode: 0o664, length: 0 },
    File { name: "notepg", qtype: QNOTEPG, mode: 0, length: 0 },
    File { name: "ns", qtype: QNS, mode: 0o444, length: 0 },
    File { name: "proc", qtype: QPROC, mode: 0o400, length: 0 },
    File { name: "regs", qtype: QREGS, mode: 0, length: 0 },
    File { name: "segment", qtype: QSEGMENT, mode: 0o444, length: 0 },
    File { name: "status", qtype: QSTATUS, mode: 0o444, length: STATSIZE as u64 },
    File { name: "text", qtype: QTEXT, mode: 0, length: 0 },
    File { name: "wait", qtype: QWAIT, mode: 0o400, length: 0 },
    File { name: "profile", qtype: QPROFILE, mode: 0o400, length: 0 },
    File { name: "syscall", qtype: QSYSCALL, mode: 0o400, length: 0 },
];

/// A trace event, as Plan 9's Traceevent: the pid, the event type,
/// and the time, 24 bytes on the wire.
#[derive(Clone, Copy, Default)]
struct TraceEvent {
    pid: u64,
    etype: u64,
    time: i64,
}

impl TraceEvent {
    /// Its 24 bytes, little-endian, as a trace read returns them.
    fn bytes(&self) -> [u8; 24] {
        let mut out = [0u8; 24];
        out[..8].copy_from_slice(&self.pid.to_le_bytes());
        out[8..16].copy_from_slice(&self.etype.to_le_bytes());
        out[16..24].copy_from_slice(&self.time.to_le_bytes());
        out
    }
}

/// The trace ring's size, as Plan 9's Nevents, and its mask.
const NEVENTS: usize = 0x4000;
const EMASK: usize = NEVENTS - 1;

/// The user event type, as Plan 9's Tevent SUser: the only event a
/// ctl `event` records.
const SEVENT_USER: u64 = 15;

/// The trace ring, as Plan 9's tevents: allocated on the first open
/// of the trace file, and the events a traced process records go
/// here, until the file is read.  `opens` is how many trace files
/// are open (at most one); `produced` and `consumed` are the ring's
/// ends.  An allocation failure panics, as a heap failure does
/// elsewhere in the kernel; Plan 9 returns Enomem for it, and r9
/// has no fallible heap allocation to do the same with.
struct TraceState {
    events: Option<Vec<TraceEvent>>,
    produced: usize,
    consumed: usize,
    opens: usize,
}

impl TraceState {
    const fn new() -> Self {
        TraceState { events: None, produced: 0, consumed: 0, opens: 0 }
    }
}

#[cfg(not(test))]
static TRACE: Lock<TraceState> = Lock::new("trace", TraceState::new());

// Tests run in parallel threads, so each has its own ring, as the
// process table is per thread too.
#[cfg(test)]
std::thread_local! {
    static TRACE: Lock<TraceState> = const { Lock::new("trace", TraceState::new()) };
}

/// Run `f` on the trace ring.
fn with_trace<R>(f: impl FnOnce(&Lock<TraceState>) -> R) -> R {
    core::cfg_select! {
        test => TRACE.with(f),
        _ => f(&TRACE),
    }
}

/// Record a trace event for `info`, as Plan 9's _proctrace does:
/// only if its trace flag is on, the trace file is open, and the
/// ring isn't full; otherwise the event is dropped.
fn trace_event(info: &Arc<ProcInfo>, etype: u64, time: i64) {
    if !info.trace() {
        return;
    }
    with_trace(|trace| {
        let node = LockNode::new();
        let mut trace = trace.ilock(&node);
        if trace.opens == 0 || trace.produced - trace.consumed >= NEVENTS {
            return;
        }
        let produced = trace.produced;
        let time = if time == 0 { crate::timer::ticks() as i64 } else { time };
        {
            let Some(events) = trace.events.as_mut() else {
                return;
            };
            events[produced & EMASK] = TraceEvent { pid: info.pid, etype, time };
        }
        trace.produced += 1;
    });
}

/// The qid of a file of a process, as Plan 9 packs it.
fn qid(info: &ProcInfo, file: u64, kind: u8) -> Qid {
    Qid { path: (info.pid << PIDSHIFT) | ((info.slot + 1) << QSHIFT) | file, kind }
}

/// The qid of a process's directory, whose file type is 0, as Plan
/// 9's Qdir.
fn dir_qid(info: &ProcInfo) -> Qid {
    qid(info, 0, QTDIR)
}

/// The qid of the trace file, as Plan 9's procgen gives it: the
/// root's first entry, a file, not a process's.
fn trace_qid() -> Qid {
    Qid { path: QTRACE, kind: QTFILE }
}

/// The process a qid path names, by its pid and slot, as Plan 9's
/// proctab finds a process by its slot and checks its pid.  A slot is
/// stored one up, so the root's zero names nothing, and a process
/// that has gone is not found.  The trace file's path is not a
/// process's, so it names none.
fn proc_of(path: u64) -> Option<Arc<ProcInfo>> {
    if path == QTRACE {
        return None;
    }
    let pid = path >> PIDSHIFT;
    let slot = (path >> QSHIFT) & 0x07ff_ffff;
    let info = proctab::by_slot(slot.checked_sub(1)?)?;
    (info.pid == pid).then_some(info)
}

/// The file a qid path names, by its file type.
fn file_of(path: u64) -> Option<&'static File> {
    FILES.iter().find(|f| f.qtype == path & 0x1f)
}

/// The mode and length of the file a channel names, as Plan 9's
/// procgen gives them: a directory 0555, a file its table's mode
/// (or the process's procmode where the table's is 0), the status
/// its fixed length, the wait its queued exits, the profile its
/// counters.  A process that has gone is not found, and the trace
/// file is 0444.
fn mode_of(c: &Chan) -> crate::Result<(u32, u64)> {
    if c.qid().path == 0 {
        return Ok((DIR_MODE, 0));
    }
    if c.qid().path == QTRACE {
        return Ok((0o444, 0));
    }
    let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
    if c.qid().kind == QTDIR {
        return Ok((DIR_MODE, 0));
    }
    let file = file_of(c.qid().path).ok_or(ENONEXIST)?;
    let mut mode = file.mode;
    if mode == 0 {
        mode = info.procmode();
    } else {
        mode |= info.procmode() & 0o444;
    }
    let mut length = file.length;
    match file.qtype {
        QWAIT => {
            let node = LockNode::new();
            length = info.waitq.state.ilock(&node).exits.len() as u64;
        }
        QPROFILE => {
            let profile = info.profile();
            if !profile.is_empty() {
                length = (profile.len() * 8) as u64;
            }
        }
        _ => {}
    }
    Ok((mode, length))
}

/// One step of a walk, as Plan 9's devproc walks a name: a pid from
/// the root, the trace file from the root, a file from a process's
/// directory, and .. back to the parent, the root from a process's
/// directory and itself from the root.
fn walk_one(c: &Arc<Chan>, elem: &str) -> crate::Result<Arc<Chan>> {
    if elem == ".." {
        let qid = match (c.qid().path, c.qid().kind) {
            (0, _) => Qid { path: 0, kind: QTDIR },
            (QTRACE, _) => Qid { path: 0, kind: QTDIR },
            (path, QTFILE) => {
                let info = proc_of(path).ok_or(ENONEXIST)?;
                dir_qid(&info)
            }
            (_, QTDIR) => Qid { path: 0, kind: QTDIR },
            _ => return Err(ENOTDIR),
        };
        return Ok(Chan::new(&PROC, qid));
    }
    if c.qid().path == 0 {
        if elem == "trace" {
            return Ok(Chan::new(&PROC, trace_qid()));
        }
        let pid = elem.parse::<u64>().map_err(|_| ENONEXIST)?;
        let info = proctab::by_pid(pid).ok_or(ENONEXIST)?;
        // The name must be the pid, as procgen checks it: "01" is
        // not pid 1.
        if elem != format!("{pid}") {
            return Err(ENONEXIST);
        }
        return Ok(Chan::new(&PROC, dir_qid(&info)));
    }
    if c.qid().kind != QTDIR {
        return Err(ENOTDIR);
    }
    let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
    let file = FILES.iter().find(|f| f.name == elem).ok_or(ENONEXIST)?;
    Ok(Chan::new(&PROC, qid(&info, file.qtype, QTFILE)))
}

/// The text of a NUL-terminated name, up to its first NUL, as Plan
/// 9's strings hold it.
fn cstr(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("")
}

/// A state's name, as Plan 9's statename: r9's Sleeping is a
/// rendezvous, and its Exited is dead.  A process's psstate, if it
/// has one, is what its status reports instead.
fn state_name(info: &ProcInfo) -> String {
    if let Some(psstate) = info.psstate() {
        return psstate;
    }
    match info.state() {
        State::Ready => "Ready".into(),
        State::Running => "Running".into(),
        State::Sleeping => "Rendez".into(),
        State::Queueing => "Queueing".into(),
        State::Stopped => "Stopped".into(),
        State::Exited => "Dead".into(),
    }
}

/// A number as Plan 9's readnum writes it: right-aligned in 11, and
/// a trailing space, 12 bytes, sliced by the offset.
fn readnum(off: u64, buf: &mut [u8], val: u64) -> u64 {
    let s = format!("{val:>11} ");
    debug_assert_eq!(s.len(), NUMSIZE);
    readstr(off, buf, s.as_bytes())
}

/// A process's memory in KiB, as Plan 9's procstatus counts it: its
/// segments but for its text, and its bss.
fn memory_kib(info: &ProcInfo) -> u64 {
    let mut bytes: u64 = 0;
    for seg in info.segments() {
        if seg.perm != Perm::Text {
            bytes += seg.range.size() as u64;
        }
    }
    if let Some(bss) = info.bss() {
        bytes += bss.size() as u64;
    }
    bytes >> 10
}

/// A process's status, as Plan 9's procstatus writes it: a fixed
/// 176-byte line, the name and user space-padded, the state, then
/// nine numbers right-aligned in 11 with a trailing space: six times,
/// the memory in KiB, and two priorities.  The times are all zero,
/// as r9 keeps none of them; the priorities are the stored ones.
fn status(info: &ProcInfo) -> [u8; STATSIZE] {
    let mut buf = [b' '; STATSIZE];
    let s = format!(
        "{text:<w$}{user:<w$}{state:<12}{t0:>11} {t1:>11} {t2:>11} {t3:>11} {t4:>11} {t5:>11} {mem:>11} {bp:>11} {pri:>11} ",
        text = cstr(&info.text()),
        user = info.user(),
        state = state_name(info),
        t0 = 0,
        t1 = 0,
        t2 = 0,
        t3 = 0,
        t4 = 0,
        t5 = 0,
        mem = memory_kib(info),
        bp = info.basepri(),
        pri = info.priority(),
        w = KNAMELEN,
    );
    let n = s.len().min(STATSIZE);
    buf[..n].copy_from_slice(&s.as_bytes()[..n]);
    buf
}

/// A process's arguments, as Plan 9's procargs writes them: if they
/// were set by a ctl write, the text and the args in brackets; else
/// each argument %q-quoted and joined by spaces.
fn args(info: &ProcInfo) -> Vec<u8> {
    if info.setargs() {
        let mut out = Vec::new();
        out.extend_from_slice(cstr(&info.text()).as_bytes());
        out.extend_from_slice(b" [");
        // The args as written, up to their first NUL, as %s reads them.
        if let Some(raw) = info.args().first() {
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            out.extend_from_slice(&raw[..end]);
        }
        out.extend_from_slice(b"]");
        out.push(0);
        return out;
    }
    let mut out = Vec::new();
    for (i, arg) in info.args().iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        quote(arg, &mut out);
    }
    out.push(0);
    out
}

/// A process's descriptors, one per line, as Plan 9's procfdprint
/// writes them: the fd, the mode, the device letter, the qid path
/// and type, and the offset.  Plan 9's dev, version, iounit, and
/// path are not written, as r9 has none of them, and the dot path
/// that procfds writes first is not written, as r9 has no current
/// directory.
fn fds(info: &ProcInfo) -> Vec<u8> {
    let mut out = Vec::new();
    info.fds().with(|fds| {
        for (fd, chan) in fds.iter().enumerate() {
            let Some(chan) = chan else { continue };
            out.extend_from_slice(fdprint(fd, chan).as_bytes());
        }
    });
    out
}

/// One descriptor's line, as Plan 9's procfdprint writes it for
/// a single channel: devdup's ctl file reads as this, as
/// dupread calls procfdprint for the one descriptor.
pub(crate) fn fdprint(fd: usize, chan: &Chan) -> String {
    let mode = match chan.mode() {
        OREAD => "r ",
        OWRITE => " w",
        ORDWR => "rw",
        _ => "??",
    };
    format!(
        "{fd:>3} {mode} {} {:016x} {:02x} {:>8}\n",
        chan.dev().dc(),
        chan.qid().path,
        chan.qid().kind,
        chan.offset()
    )
}

/// The flag string for a mount, as Plan 9's int2flag: empty for no
/// flags, else a '-', then a for MAFTER, b for MBEFORE, c for
/// MCREATE, C for MCACHE.
fn int2flag(flags: u32) -> String {
    if flags == 0 {
        return String::new();
    }
    let mut s = String::from("-");
    if flags & MAFTER != 0 {
        s.push('a');
    }
    if flags & MBEFORE != 0 {
        s.push('b');
    }
    if flags & MCREATE != 0 {
        s.push('c');
    }
    if flags & MCACHE != 0 {
        s.push('C');
    }
    s
}

/// A channel as a name, as Plan 9's chan names it: r9's channels have
/// no path string, so the device letter is what's shown.
fn chan_name(c: &Chan) -> String {
    format!("#{}", c.dev().dc())
}

/// A process's name space, one mount per line, as Plan 9's procns
/// writes it: a mount as "mount flag srv from spec", a bind as
/// "bind flag to from", where a mount is told from a bind by whether
/// its target is on a mounted tree.  Plan 9 reads one mount per
/// read, through the channel's aux, and prints a "cd" line at the
/// end; r9 has no aux on a channel, and its channels hold no name to
/// print a current directory by, so the whole list is returned at
/// once, sliced by the offset, and no cd line is written.
fn ns(info: &ProcInfo) -> Vec<u8> {
    let mut out = Vec::new();
    for (source, mount) in info.pgrp.mounts() {
        let flag = int2flag(mount.flags);
        let target = chan_name(&mount.target);
        let source = chan_name(&source);
        if mount.target.mnt().is_some() {
            let srv = mount.spec.as_deref().unwrap_or(&target);
            let spec = mount.spec.as_deref().unwrap_or("-");
            out.extend_from_slice(format!("mount {flag} {srv} {source} {spec}\n").as_bytes());
        } else {
            out.extend_from_slice(format!("bind {flag} {target} {source}\n").as_bytes());
        }
    }
    out
}

/// A process's segments, one per line, as Plan 9's procsegment
/// writes them: "%-6s %c%c %.8lux %.8lux %4ld", the readonly flag R
/// for text and rodata, the profile flag P where a profile array
/// exists, and the reference 1, as nothing shares a segment yet.
/// The bss is a line of its own, as Plan 9's segment after the
/// others (its BSEG is one of the segments).
fn segments(info: &ProcInfo) -> Vec<u8> {
    let mut out = Vec::new();
    let profile = !info.profile().is_empty();
    for seg in info.segments() {
        let (name, readonly) = match seg.perm {
            Perm::Text => ("Text", 'R'),
            Perm::Rodata => ("Data", 'R'),
            Perm::Data => ("Data", ' '),
        };
        out.extend_from_slice(
            format!(
                "{name:<6} {readonly}{p} {base:08x} {top:08x} {ref_:>4}\n",
                p = if profile { 'P' } else { ' ' },
                base = seg.range.start,
                top = seg.range.end,
                ref_ = 1,
            )
            .as_bytes(),
        );
    }
    if let Some(bss) = info.bss() {
        out.extend_from_slice(
            format!(
                "{name:<6} {r}{p} {base:08x} {top:08x} {ref_:>4}\n",
                name = "Bss",
                r = ' ',
                p = if profile { 'P' } else { ' ' },
                base = bss.start,
                top = bss.end,
                ref_ = 1,
            )
            .as_bytes(),
        );
    }
    out
}

/// Wait for one of a process's children to exit, and return its exit
/// as Plan 9's pwait formats it: "pid utime stime rtime msg", the
/// message %q-quoted, the times 0, as r9 doesn't account for them.
fn wait(info: &ProcInfo) -> crate::Result<Vec<u8>> {
    let w = wait_on(&info.waitq)?;
    let mut text = format!("{} 0 0 0 ", w.pid).into_bytes();
    quote(&w.msg, &mut text);
    Ok(text)
}

/// The segment, or the bss, that holds `addr`, as Plan 9's seg finds
/// the segment an address is in, or None if it is in none.
fn segment_at(info: &ProcInfo, addr: usize) -> Option<(usize, usize)> {
    for seg in info.segments() {
        if seg.range.start <= addr && addr < seg.range.end {
            return Some((seg.range.start, seg.range.end));
        }
    }
    if let Some(bss) = info.bss()
        && bss.start <= addr
        && addr < bss.end
    {
        return Some((bss.start, bss.end));
    }
    None
}

/// Read or write a process's memory at `offset`, as Plan 9's
/// procctlmemio does: the address must be in a segment or the bss,
/// else Ebadarg, and at most one page is copied, clamped to the
/// segment's end and the page's end.  A write to a text segment
/// needs no conversion to data, as Plan 9's txt2data does: r9 never
/// shares text pages between processes, so writing through the
/// mapping, with the instruction cache flushed, is safe, and the
/// segment stays Text.  A kernel address is refused, as r9 has no
/// kernel memory map to read it through.
fn memio(info: &ProcInfo, offset: u64, buf: &mut [u8], write: bool) -> crate::Result<u64> {
    let addr = usize::try_from(offset).map_err(|_| EBADARG)?;
    let (_start, end) = segment_at(info, addr).ok_or(EBADARG)?;
    let mem = info.address_space().ok_or(EBADARG)?;
    // One page, clamped to the segment's end, as procctlmemio does.
    let page_end = (addr | 0xfff) + 1;
    let n = buf.len().min(end - addr).min(page_end - addr);
    if n == 0 {
        return Ok(0);
    }
    // The address space's pages are 4 KiB; a read or write that
    // crosses into unmapped memory fails, as a fault would.
    let ok = if write { mem.write_mem(addr, &buf[..n]) } else { mem.read_mem(addr, &mut buf[..n]) };
    if !ok {
        return Err(EBADARG);
    }
    Ok(n as u64)
}

/// The text channel of a process, as Plan 9's proctext returns it:
/// the executable it was loaded from, opened OEXEC.  None for a
/// process loaded from an embedded image, which has no file, and an
/// error for a process that has died.
fn proctext(info: &ProcInfo) -> crate::Result<Arc<Chan>> {
    if info.state() == State::Exited {
        return Err(EPROCDIED);
    }
    let tc = info.text_chan().ok_or(ENONEXIST)?;
    if tc.mode() != OREAD {
        return Err(EPROCDIED);
    }
    tc.set_offset(0);
    Ok(tc)
}

/// The current process's table entry, as the debugger in a ctl
/// command, or None if there is none (as in a host test with no
/// Current registered).
fn current_info() -> Option<Arc<ProcInfo>> {
    let pid = crate::proc::current_pid()?;
    proctab::by_pid(pid)
}

/// Run `f` with `info`'s debug lock held, as Plan 9's procopen and
/// procwrite do, releasing it before returning.  `f` must not sleep;
/// a command that sleeps (procstopwait) releases the lock first, as
/// Plan 9 does, through `stop_wait` below.
fn with_debug<R>(info: &Arc<ProcInfo>, f: impl FnOnce() -> R) -> R {
    info.debug_lock().qlock();
    let r = f();
    info.debug_lock().qunlock();
    r
}

/// Wait for `target` to stop, releasing `info`'s debug lock first
/// and taking it again after, as Plan 9's procstopwait does: the
/// lock must not be held across the sleep.  The lock must be held
/// on entry, and is held again on return.
fn stop_wait(
    info: &Arc<ProcInfo>,
    dbg: &Arc<ProcInfo>,
    target: &Arc<ProcInfo>,
    ctl: Option<ProcCtl>,
) -> Result<(), &'static str> {
    info.debug_lock().qunlock();
    let r = procstopwait(dbg, target, ctl);
    info.debug_lock().qlock();
    r
}

/// Close one of a process's descriptors, as Plan 9's
/// procctlcloseone does: take it out of the table, drop the lock,
/// and then drop the channel, so closing it can't block on the
/// table.
fn close_one(info: &ProcInfo, fd: usize) -> crate::Result<()> {
    let chan = info.fds().with(|fds| fds.get_mut(fd).map(|slot| slot.take()).unwrap_or(None));
    match chan {
        Some(chan) => {
            drop(chan);
            Ok(())
        }
        None => Err(EBADFD),
    }
}

/// Close all of a process's descriptors, as Plan 9's
/// procctlclosefiles does.
fn close_files(info: &ProcInfo) {
    let chans = info.fds().with(|fds| fds.iter_mut().map(|slot| slot.take()).collect::<Vec<_>>());
    drop(chans);
}

/// A ctl write, as Plan 9's procctlreq: the commands in its proccmd
/// table, in its order.  The caller's debug lock is held across it,
/// except across a procstopwait, which releases it first, as Plan
/// 9's does.  `dbg` is the debugger, the current process; a command
/// that needs it and has none is refused.  The EDF commands
/// (period, deadline, cost, sporadic, deadlinenotes, admit, extra,
/// expel) are refused: r9 has no EDF scheduler and no Edf, so there
/// is nothing to set them on.
fn ctl(info: &Arc<ProcInfo>, buf: &[u8]) -> crate::Result<u64> {
    if info.state() == State::Exited {
        return Err(EPROCDIED);
    }
    // The command and its arguments, split on whitespace, as
    // parsecmd does; a command with the wrong number of arguments
    // is a bad control message, as lookupcmd checks narg.
    let words: Vec<&[u8]> =
        buf.split(|b: &u8| b.is_ascii_whitespace()).filter(|w| !w.is_empty()).collect();
    let Some(cmd) = words.first() else {
        return Err(EBADCTL);
    };
    let arg = |i: usize| -> crate::Result<&[u8]> { words.get(i).copied().ok_or(EBADCTL) };
    let num = |i: usize| -> crate::Result<i64> {
        let a = arg(i)?;
        core::str::from_utf8(a).ok().and_then(|s| s.parse::<i64>().ok()).ok_or(EBADCTL)
    };
    let narg =
        |n: usize| -> crate::Result<()> { if words.len() == n { Ok(()) } else { Err(EBADCTL) } };
    // A debugger, for the commands that wait for the process to
    // stop; the current process, as procstopwait records it.
    let dbg = || current_info().ok_or(EBADCTL);
    match *cmd {
        b"close" => {
            narg(2)?;
            let fd = num(1)?;
            if fd < 0 {
                return Err(EBADCTL);
            }
            close_one(info, fd as usize)?;
        }
        b"closefiles" => {
            narg(1)?;
            close_files(info);
        }
        b"fixedpri" => {
            narg(2)?;
            let pri = num(1)?;
            // A priority above normal needs eve; r9's user is
            // always eve, so it is allowed.
            info.set_priority(pri);
            info.set_fixedpri(true);
        }
        b"hang" => {
            narg(1)?;
            info.set_hang(true);
        }
        b"kill" => {
            narg(1)?;
            // As Plan 9's kill does: ask it to exit, post the note
            // it dies with, and set the kill flag.  A stopped
            // process is started, so it can exit; a process in
            // Broken is unbroken, but r9 has no Broken state.
            info.set_procctl(Some(ProcCtl::Exit));
            info.post_note(b"sys: killed".to_vec());
            info.request_kill();
            if info.state() == State::Stopped {
                start_stopped(info);
            }
        }
        b"nohang" => {
            narg(1)?;
            info.set_hang(false);
        }
        b"noswap" => {
            narg(1)?;
            info.set_noswap(true);
        }
        b"pri" => {
            narg(2)?;
            let pri = num(1)?;
            info.set_priority(pri);
        }
        b"private" => {
            narg(1)?;
            info.set_privatemem(true);
        }
        b"profile" => {
            narg(1)?;
            // The counters, one per 8 bytes of text, as Plan 9's
            // profile command allocates them.  Without a text
            // segment there is nothing to profile.
            let Some(seg) = info.segments().iter().find(|s| s.perm == Perm::Text).copied() else {
                return Err(EBADCTL);
            };
            let n = (seg.range.end - seg.range.start) >> LRESPROF;
            info.set_profile(alloc::vec![0u64; n]);
        }
        b"start" => {
            narg(1)?;
            if info.state() != State::Stopped {
                return Err(EBADCTL);
            }
            start_stopped(info);
        }
        b"startstop" => {
            narg(1)?;
            if info.state() != State::Stopped {
                return Err(EBADCTL);
            }
            info.set_procctl(Some(ProcCtl::Trace));
            start_stopped(info);
            stop_wait(info, &dbg()?, info, Some(ProcCtl::Trace))?;
        }
        b"startsyscall" => {
            narg(1)?;
            if info.state() != State::Stopped {
                return Err(EBADCTL);
            }
            info.set_procctl(Some(ProcCtl::TraceSyscall));
            start_stopped(info);
            stop_wait(info, &dbg()?, info, Some(ProcCtl::TraceSyscall))?;
        }
        b"stop" => {
            narg(1)?;
            stop_wait(info, &dbg()?, info, Some(ProcCtl::Stop))?;
        }
        b"waitstop" => {
            narg(1)?;
            stop_wait(info, &dbg()?, info, None)?;
        }
        b"wired" => {
            narg(2)?;
            let cpu = num(1)?;
            // r9 is a uniprocessor, so only 0 is accepted, as a
            // no-op; any other CPU is a bad argument.
            if cpu != 0 {
                return Err(EBADARG);
            }
            info.set_wired(0);
        }
        b"trace" => match words.len() {
            1 => info.set_trace(!info.trace()),
            2 => info.set_trace(num(1)? != 0),
            _ => return Err(EBADCTL),
        },
        b"event" => {
            // Record a user event for the debugger, as Plan 9's
            // CMevent does, if its trace flag is on and the trace
            // file is open; trace_event checks both.  The argument,
            // if given, is the event type.
            let etype = match words.len() {
                1 => SEVENT_USER,
                2 => num(1)? as u64,
                _ => return Err(EBADCTL),
            };
            if let Some(dbg) = current_info() {
                trace_event(&dbg, etype, 0);
            }
        }
        // The EDF commands: r9 has no EDF scheduler and no Edf, so
        // there is nothing to set them on.  Refused, with the
        // reason, not silently.
        b"period" | b"deadline" | b"cost" | b"sporadic" | b"deadlinenotes" | b"admit"
        | b"extra" | b"expel" => {
            return Err("no EDF scheduler");
        }
        _ => return Err(EBADCTL),
    }
    Ok(buf.len() as u64)
}

/// A stat record for a process's directory, as Plan 9's stat for it:
/// its name the pid, its version the pid, its mode the directory's.
fn stat_dir(info: &ProcInfo) -> Stat {
    Stat {
        qid: dir_qid(info),
        vers: info.pid as u32,
        mode: DMDIR | DIR_MODE,
        atime: 0,
        mtime: 0,
        length: 0,
        name: format!("{}", info.pid),
        uid: info.user(),
        gid: info.user(),
        muid: info.user(),
    }
}

/// A stat record for the root, as Plan 9's stat for it: its name
/// "#p", its owner eve, its mode the directory's.
fn stat_root() -> Stat {
    Stat {
        qid: Qid { path: QDIR, kind: QTDIR },
        vers: 0,
        mode: DMDIR | DIR_MODE,
        atime: 0,
        mtime: 0,
        length: 0,
        name: "#p".into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// A stat record for the trace file, as Plan 9's stat for it: its
/// name "trace", its version -1, its mode 0444.
fn stat_trace() -> Stat {
    Stat {
        qid: trace_qid(),
        vers: u32::MAX,
        mode: 0o444,
        atime: 0,
        mtime: 0,
        length: 0,
        name: "trace".into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// A stat record for a file of a process, as Plan 9's stat for it:
/// its version the pid, its mode and length the file's.
fn stat_file(info: &ProcInfo, file: &File) -> Stat {
    let (mode, length) = mode_of_file(info, file);
    Stat {
        qid: qid(info, file.qtype, QTFILE),
        vers: info.pid as u32,
        mode,
        atime: 0,
        mtime: 0,
        length,
        name: file.name.into(),
        uid: info.user(),
        gid: info.user(),
        muid: info.user(),
    }
}

/// The mode and length of a file of a process, as procgen gives
/// them, without a channel.
fn mode_of_file(info: &ProcInfo, file: &File) -> (u32, u64) {
    let mut mode = file.mode;
    if mode == 0 {
        mode = info.procmode();
    } else {
        mode |= info.procmode() & 0o444;
    }
    let mut length = file.length;
    match file.qtype {
        QWAIT => {
            let node = LockNode::new();
            length = info.waitq.state.ilock(&node).exits.len() as u64;
        }
        QPROFILE => {
            let profile = info.profile();
            if !profile.is_empty() {
                length = (profile.len() * 8) as u64;
            }
        }
        _ => {}
    }
    (mode, length)
}

/// Read a directory as 9P stat records, as devmnt returns them for a
/// mounted tree: each entry a record, the whole list sliced by the
/// offset, as a directory read is.  The root lists the trace file
/// first, then the processes, as procgen does.
fn read_dir(c: &Chan, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
    let mut bytes = Vec::new();
    if c.qid().path == 0 {
        bytes.extend_from_slice(&stat_trace().encode('p'));
        for info in proctab::all() {
            bytes.extend_from_slice(&stat_dir(&info).encode('p'));
        }
    } else if c.qid().path == QTRACE {
        bytes.extend_from_slice(&stat_trace().encode('p'));
    } else {
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        for file in FILES {
            bytes.extend_from_slice(&stat_file(&info, file).encode('p'));
        }
    }
    Ok(readstr(offset, buf, &bytes))
}

/// Read the trace ring, as Plan 9's procread does for Qtrace: the
/// events available, up to what fits in the buffer, wrapping the
/// ring, and the count read.  Nothing available reads 0.
fn read_trace(buf: &mut [u8]) -> u64 {
    with_trace(|trace| {
        let node = LockNode::new();
        let mut trace = trace.ilock(&node);
        let Some(events) = &trace.events else {
            return 0;
        };
        let mut navail = trace.produced - trace.consumed;
        let capacity = buf.len() / 24;
        if navail > capacity {
            navail = capacity;
        }
        let mut consumed = trace.consumed;
        let mut done = 0;
        while navail > 0 {
            let at = consumed & EMASK;
            let ne = if at + navail > NEVENTS { NEVENTS - at } else { navail };
            for i in 0..ne {
                let bytes = events[at + i].bytes();
                buf[done * 24..(done + 1) * 24].copy_from_slice(&bytes);
                done += 1;
            }
            consumed += ne;
            navail -= ne;
        }
        trace.consumed = consumed;
        (done * 24) as u64
    })
}

impl Dev for ProcDev {
    fn dc(&self) -> char {
        'p'
    }

    /// The root directory, unopened, as Plan 9's devproc attach.
    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&PROC, Qid { path: QDIR, kind: QTDIR }))
    }

    /// Descend the name elements, as Plan 9's namec walks them.
    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            c = walk_one(&c, elem)?;
        }
        Ok(c)
    }

    /// Open as Plan 9's procopen: the permission check first, then
    /// the per-file checks, and the mode and length recorded.  The
    /// trace file is read-only and only one may be open at a time;
    /// opening it allocates the ring.  The text file is read-only
    /// and returns the process's text channel, not a /proc channel.
    /// ctl is write-only, as Plan 9's proccmd is written to: a read
    /// open is refused, though the mode's group bits would grant it.
    /// A private process's mem, note and ctl are refused to another
    /// process, as procopen does.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        // The trace file, as procopen handles it before the process.
        if c.qid().path == QTRACE {
            if omode != OREAD {
                return Err(EPERM);
            }
            return with_trace(|trace| {
                let node = LockNode::new();
                let mut trace = trace.ilock(&node);
                if trace.opens > 0 {
                    return Err("already open");
                }
                trace.opens += 1;
                if trace.events.is_none() {
                    trace.events = Some(alloc::vec![TraceEvent::default(); NEVENTS]);
                    trace.consumed = 0;
                    trace.produced = 0;
                }
                Ok(Chan::opened(&PROC, *c.qid(), openmode(omode)?, 0))
            });
        }
        let (mode, length) = mode_of(c)?;
        if !perm_ok(mode, omode) {
            return Err(EPERM);
        }
        if c.qid().kind == QTDIR {
            if omode != OREAD {
                return Err(EPERM);
            }
            return Ok(Chan::opened(&PROC, *c.qid(), openmode(omode)?, length));
        }
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        let file = file_of(c.qid().path).ok_or(ENONEXIST)?;
        let omode = openmode(omode)?;
        // The text file returns the process's text channel.
        if file.qtype == QTEXT {
            if omode != OREAD {
                return Err(EPERM);
            }
            return with_debug(&info, || proctext(&info));
        }
        with_debug(&info, || {
            if info.state() == State::Exited {
                return Err(EPROCDIED);
            }
            match file.qtype {
                QPROC | QKREGS | QSEGMENT | QPROFILE | QFD => {
                    if omode != OREAD {
                        return Err(EPERM);
                    }
                }
                QNOTE => {
                    if info.privatemem() {
                        return Err(EPERM);
                    }
                }
                QMEM | QCTL => {
                    if info.privatemem() {
                        return Err(EPERM);
                    }
                    // nonone: a process running as "none" can't
                    // read or write another's state.  r9 has no
                    // user model and no "none" user, so this is
                    // vacuous.
                }
                QNS => {
                    if omode != OREAD {
                        return Err(EPERM);
                    }
                }
                QNOTEPG => {
                    if omode != OWRITE || info.pgrp.id() == 1 {
                        return Err(EPERM);
                    }
                    // Remember the note group, as procopen does:
                    // the noteid, which a write posts to.  It goes
                    // on the channel returned, not the one walked
                    // to it.
                    let opened = Chan::opened(&PROC, *c.qid(), omode, length);
                    opened.set_pgrpid(info.noteid());
                    return Ok(opened);
                }
                _ => {}
            }
            Ok(Chan::opened(&PROC, *c.qid(), omode, length))
        })
    }

    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        if c.qid().kind == QTDIR {
            return read_dir(c, buf, offset);
        }
        if c.qid().path == QTRACE {
            return Ok(read_trace(buf));
        }
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        if info.state() == State::Exited {
            return Err(EPROCDIED);
        }
        let file = file_of(c.qid().path).ok_or(ENONEXIST)?;
        match file.qtype {
            QARGS => Ok(with_debug(&info, || readstr(offset, buf, &args(&info)))),
            QSYSCALL => {
                let trace = info.syscalltrace();
                Ok(readstr(offset, buf, &trace))
            }
            QMEM => memio(&info, offset, buf, false),
            QPROFILE => {
                let profile = info.profile();
                if profile.is_empty() {
                    return Err("profile is off");
                }
                let mut bytes = Vec::new();
                for counter in profile {
                    bytes.extend_from_slice(&counter.to_le_bytes());
                }
                Ok(readstr(offset, buf, &bytes))
            }
            QNOTE => with_debug(&info, || {
                if buf.is_empty() {
                    return Err(ETOOSMALL);
                }
                match info.take_note() {
                    None => Ok(0),
                    Some(note) => {
                        // The note, NUL-terminated, as procread
                        // returns it, clamped to the buffer.
                        let mut m = note.len() + 1;
                        if m > buf.len() {
                            m = buf.len();
                        }
                        buf[..m - 1].copy_from_slice(&note[..m - 1]);
                        buf[m - 1] = 0;
                        Ok(m as u64)
                    }
                }
            }),
            QNOTEID => Ok(readnum(offset, buf, info.noteid())),
            QNS => with_debug(&info, || Ok(readstr(offset, buf, &ns(&info)))),
            QFD => with_debug(&info, || Ok(readstr(offset, buf, &fds(&info)))),
            QSEGMENT => Ok(readstr(offset, buf, &segments(&info))),
            QSTATUS => Ok(readstr(offset, buf, &status(&info))),
            QWAIT => {
                let msg = wait(&info)?;
                Ok(readstr(offset, buf, &msg))
            }
            // No saved registers to read, as r9 has no arch
            // register-save primitive: the next slice for these is
            // one that saves a stopped process's registers.
            QPROC | QREGS | QKREGS | QFPREGS => Err(ENOREG),
            _ => Err(ENOTSUP),
        }
    }

    fn write(&self, c: &Arc<Chan>, buf: &[u8], offset: u64) -> crate::Result<u64> {
        if c.qid().kind == QTDIR {
            return Err(EISDIR);
        }
        // The notepg file posts to its remembered note group, as
        // procwrite does before the debug lock.
        if c.qid().path != QTRACE && file_of(c.qid().path).is_some_and(|f| f.qtype == QNOTEPG) {
            // Post to every process in the group, as pgrpnote does,
            // even if there are none.
            let id = c.pgrpid();
            for target in proctab::all() {
                if target.noteid() == id && target.state() != State::Exited {
                    target.post_note(buf.to_vec());
                }
            }
            return Ok(buf.len() as u64);
        }
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        let file = file_of(c.qid().path).ok_or(ENONEXIST)?;
        with_debug(&info, || {
            if info.state() == State::Exited {
                return Err(EPROCDIED);
            }
            match file.qtype {
                QARGS => {
                    if buf.is_empty() {
                        return Err("short");
                    }
                    if buf.len() >= ERRMAX {
                        return Err(ETOOBIG);
                    }
                    info.set_args(alloc::vec![buf.to_vec()]);
                    info.set_setargs(true);
                    Ok(buf.len() as u64)
                }
                QMEM => {
                    // A mem write needs the process stopped, as
                    // procwrite checks.
                    if info.state() != State::Stopped {
                        return Err(EBADCTL);
                    }
                    let mut data = buf.to_vec();
                    memio(&info, offset, &mut data, true)
                }
                QCTL => ctl(&info, buf),
                QNOTE => {
                    if buf.len() >= ERRMAX - 1 {
                        return Err(ETOOBIG);
                    }
                    if !info.post_note(buf.to_vec()) {
                        return Err("note not posted");
                    }
                    Ok(buf.len() as u64)
                }
                QNOTEID => {
                    let id = parse_num(buf).ok_or(EBADARG)?;
                    if id as u64 == info.pid {
                        info.set_noteid(id as u64);
                        return Ok(buf.len() as u64);
                    }
                    // Join a group: some process must already have
                    // that noteid, as procwrite scans for it.
                    for target in proctab::all() {
                        if target.state() != State::Exited && target.noteid() == id as u64 {
                            info.set_noteid(id as u64);
                            return Ok(buf.len() as u64);
                        }
                    }
                    Err(EBADARG)
                }
                // No saved registers to write, as for the read.
                QREGS | QKREGS | QFPREGS => Err(ENOREG),
                _ => Err(EGREG),
            }
        })
    }

    /// Stat the file `c` is on, as Plan 9's procstat does through
    /// procgen: the root, the trace file, a process's directory, or
    /// one of its files, and a process that has gone is not found.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        let path = c.qid().path;
        if path == QDIR {
            return Ok(('p', stat_root()));
        }
        if path == QTRACE {
            return Ok(('p', stat_trace()));
        }
        let info = proc_of(path).ok_or(ENONEXIST)?;
        if c.qid().kind == QTDIR {
            return Ok(('p', stat_dir(&info)));
        }
        let file = file_of(path).ok_or(ENONEXIST)?;
        Ok(('p', stat_file(&info, file)))
    }

    /// Change a process's properties, as Plan 9's procwstat: a
    /// directory and the trace file are refused, and for a file of
    /// a process the user and the mode are the fields that apply —
    /// the mode masked to 0777 becomes the process's procmode, and
    /// a new user becomes its user.  Plan 9 lets only eve change
    /// the user and the owner or eve wstat at all; r9's caller is
    /// eve, as it has no user model, so both checks pass.  The
    /// rest of the record is ignored, as Plan 9 ignores it.
    fn wstat(&self, c: &Arc<Chan>, stat: &Stat) -> crate::Result<()> {
        if c.qid().kind == QTDIR || c.qid().path == QTRACE {
            return Err(EPERM);
        }
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        with_debug(&info, || {
            if info.state() == State::Exited {
                return Err(EPROCDIED);
            }
            if !stat.uid.is_empty() && stat.uid != info.user() {
                info.set_user(stat.uid.clone());
            }
            if stat.mode != u32::MAX {
                info.set_procmode(stat.mode & 0o777);
            }
            Ok(())
        })
    }

    fn close(&self, c: &Chan) {
        // The trace file: one fewer open, and the hook goes when
        // the last closes, as procclose does.
        if c.qid().path == QTRACE {
            with_trace(|trace| {
                let node = LockNode::new();
                let mut trace = trace.ilock(&node);
                if trace.opens > 0 {
                    trace.opens -= 1;
                }
            });
        }
    }
}

/// A decimal number at the start of `buf`, as atoi reads it, or None
/// if there is none.
fn parse_num(buf: &[u8]) -> Option<i64> {
    let mut n: i64 = 0;
    let mut any = false;
    for &b in buf {
        if !b.is_ascii_digit() {
            break;
        }
        any = true;
        n = n.checked_mul(10)?.checked_add((b - b'0') as i64)?;
    }
    any.then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::Fds;
    use crate::dat::{MMU, Perm, State, UserSegment, WaitQueue, Waitmsg};
    use crate::error::ENOCHILD;
    use crate::fake::{Fake, user_pages};
    use crate::mem::{PAGE_SIZE_4K, VirtRange};
    use crate::pgrp::Pgrp;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A pid no other test uses, so parallel tests don't share a
    /// process table entry.
    static NEXT_PID: AtomicU64 = AtomicU64::new(10000);

    fn next_pid() -> u64 {
        NEXT_PID.fetch_add(1, Ordering::Relaxed)
    }

    /// A registered process that never ran, with no files, in an
    /// empty name space, and no children.  Unregister it when done.
    fn make_info(pid: u64) -> Arc<ProcInfo> {
        let info = ProcInfo::new(
            pid,
            Arc::new(Fds::empty()),
            Arc::new(Pgrp::new()),
            Arc::new(crate::devenv::Egrp::new()),
            Arc::new(WaitQueue::new()),
        );
        proctab::register(info.clone());
        info
    }

    /// The root channel, and the channel for `path` under it, opened
    /// in `omode`.
    fn open_path(path: &str, omode: u32) -> crate::Result<Arc<Chan>> {
        let root = PROC.attach("")?;
        let elems: Vec<&str> = path.split('/').collect();
        let c = PROC.walk(&root, &elems)?;
        PROC.open(&c, omode)
    }

    /// What a read of `c` at `offset` gives, into a buffer of `n` bytes.
    fn read(c: &Arc<Chan>, offset: u64, n: usize) -> crate::Result<Vec<u8>> {
        let mut buf = vec![0u8; n];
        let m = PROC.read(c, &mut buf, offset)?;
        buf.truncate(m as usize);
        Ok(buf)
    }

    /// A process with a data segment over `pages` of user memory,
    /// so its mem file can be read and written. FakeProcMem holds only
    /// the virtual addresses: the caller must retain these pages until
    /// the process and its memory-file channels are finished.
    fn with_mem(info: &Arc<ProcInfo>, pages: &mut [crate::fake::Page]) -> usize {
        let base = pages.as_mut_ptr().addr();
        let n = pages.len() * PAGE_SIZE_4K;
        info.set_segments(vec![UserSegment {
            range: VirtRange::new(base, base + n),
            perm: Perm::Data,
        }]);
        // The Fake's handle ignores the slot; its pages are the
        // global user memory above.
        info.set_address_space(<Fake as MMU>::proc_mem(&alloc::sync::Arc::new(
            crate::dat::PmmuSlot::new(alloc::sync::Arc::new(0)),
        )));
        base
    }

    #[test]
    fn root_lists_trace_and_processes() {
        let pid = next_pid();
        let info = make_info(pid);
        let root = PROC.attach("").expect("attach");
        let root = PROC.open(&root, OREAD).expect("open root");
        let bytes = read(&root, 0, 4096).expect("a read");
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(has(b"trace"), "the trace file first");
        assert!(has(format!("{pid}").as_bytes()), "the process");
        // A pid name must match exactly: "01" is not pid 1.
        let root2 = PROC.attach("").expect("attach");
        assert!(PROC.walk(&root2, &["01"]).is_err(), "no pid 01");
        proctab::unregister(info.pid);
    }

    #[test]
    fn status_and_args_follow_the_translation() {
        let pid = next_pid();
        let info = make_info(pid);
        let mut name = [0u8; KNAMELEN];
        name[..2].copy_from_slice(b"sh");
        info.set_text(name);
        info.set_state(State::Running);
        info.set_args(vec![b"sh".to_vec(), b"-c".to_vec()]);
        let status = open_path(&format!("{pid}/status"), OREAD).expect("status");
        let text = read(&status, 0, 512).expect("a read");
        assert_eq!(text.len(), STATSIZE, "Plan 9's fixed line");
        let text = core::str::from_utf8(&text).expect("utf8");
        assert!(text.starts_with("sh"), "the name first");
        assert!(text.contains("Running"), "the state");
        let args = open_path(&format!("{pid}/args"), OREAD).expect("args");
        let text = read(&args, 0, 512).expect("a read");
        assert_eq!(text, b"sh -c\0", "nul-separated");
        // Writing args sets them, and the read then brackets them.
        let args = open_path(&format!("{pid}/args"), OWRITE).expect("args, write");
        PROC.write(&args, b"new args", 0).expect("a write");
        assert!(info.setargs());
        let args = open_path(&format!("{pid}/args"), OREAD).expect("args");
        let text = read(&args, 0, 512).expect("a read");
        assert_eq!(text, b"sh [new args]\0", "text, then args in brackets");
        proctab::unregister(info.pid);
    }

    #[test]
    fn mem_reads_and_writes_a_process() {
        let pid = next_pid();
        let info = make_info(pid);
        let mut pages = user_pages(2);
        let base = with_mem(&info, &mut pages);
        let mem = open_path(&format!("{pid}/mem"), ORDWR).expect("mem");
        // A mem write needs the process stopped.
        info.set_state(State::Stopped);
        // Write a byte at the start of the first page, and one at the
        // end of the second, then read them back.
        PROC.write(&mem, b"hello", base as u64).expect("a write");
        let text = read(&mem, base as u64, 5).expect("a read");
        assert_eq!(text, b"hello");
        PROC.write(&mem, b"!", (base + 2 * PAGE_SIZE_4K - 1) as u64).expect("a write");
        let text = read(&mem, (base + 2 * PAGE_SIZE_4K - 1) as u64, 1).expect("a read");
        assert_eq!(text, b"!");
        assert_eq!(&pages[0].0[..5], b"hello", "writes reach live backing pages");
        assert_eq!(pages[1].0[PAGE_SIZE_4K - 1], b'!');
        // Outside a segment, and past the end of the address space,
        // are refused.
        assert_eq!(read(&mem, 0, 1).err(), Some(EBADARG), "below the segment");
        assert_eq!(
            read(&mem, (base + 2 * PAGE_SIZE_4K) as u64, 1).err(),
            Some(EBADARG),
            "past the segment"
        );
        // Running again, a mem write is refused.
        info.set_state(State::Running);
        let mem2 = open_path(&format!("{pid}/mem"), OWRITE).expect("mem, write");
        assert_eq!(PROC.write(&mem2, b"x", base as u64).err(), Some(EBADCTL), "not stopped");
        drop((mem, mem2));
        proctab::unregister(info.pid);
        drop(info);
    }

    #[test]
    fn mem_write_needs_a_stopped_process() {
        let pid = next_pid();
        let info = make_info(pid);
        let mut pages = user_pages(1);
        let base = with_mem(&info, &mut pages);
        info.set_state(State::Stopped);
        let mem = open_path(&format!("{pid}/mem"), OWRITE).expect("mem");
        PROC.write(&mem, b"ok", base as u64).expect("a write to a stopped process");
        let text = read(&mem, base as u64, 2).expect("a read");
        assert_eq!(text, b"ok");
        assert_eq!(&pages[0].0[..2], b"ok", "write reaches the live allocation");
        drop(mem);
        proctab::unregister(info.pid);
        drop(info);
    }

    /// The same open mem channel across an exec and an exit: after
    /// exec mirrors the new image's segments it reads the new image
    /// and refuses the old one's addresses, and after exit (and
    /// reaping, which unregisters) it refuses everything rather
    /// than reaching freed or a sibling's memory.  That the handle
    /// itself follows the replaced address space is dat's
    /// mem_handle_tracks_exec_replacing_the_address_space; here the
    /// exec is the segment mirror replace_pmmu and load make.
    #[test]
    fn mem_follows_exec_and_refuses_after_exit() {
        let pid = next_pid();
        let info = make_info(pid);
        let mut pages = user_pages(2);
        let base = with_mem(&info, &mut pages);
        pages[0].0[..4].copy_from_slice(b"old!");
        pages[1].0[..4].copy_from_slice(b"new!");
        let mem = open_path(&format!("{pid}/mem"), OREAD).expect("mem");
        assert_eq!(read(&mem, base as u64, 4).expect("before exec"), b"old!");

        // Exec: the old segments are gone, the new image's are here.
        info.set_segments(vec![UserSegment {
            range: VirtRange::new(base + PAGE_SIZE_4K, base + 2 * PAGE_SIZE_4K),
            perm: Perm::Data,
        }]);
        info.set_bss(None);
        assert_eq!(read(&mem, base as u64, 4).err(), Some(EBADARG), "the old image is gone");
        assert_eq!(
            read(&mem, (base + PAGE_SIZE_4K) as u64, 4).expect("after exec"),
            b"new!",
            "the new image, through the same channel"
        );

        // Exit, then reap: no read reaches the freed space.
        info.set_state(State::Exited);
        assert_eq!(read(&mem, (base + PAGE_SIZE_4K) as u64, 4).err(), Some(EPROCDIED), "exited");
        proctab::unregister(info.pid);
        assert_eq!(read(&mem, (base + PAGE_SIZE_4K) as u64, 4).err(), Some(ENONEXIST), "reaped");
        drop(mem);
        drop(info);
    }

    #[test]
    fn text_returns_the_executable_channel() {
        let pid = next_pid();
        let info = make_info(pid);
        // No text channel: the file is refused.
        assert_eq!(open_path(&format!("{pid}/text"), OREAD).err(), Some(ENONEXIST), "no image");
        let tc = Chan::opened(&PROC, Qid { path: 0, kind: QTFILE }, OREAD, 0);
        info.set_text_chan(Some(tc));
        let text = open_path(&format!("{pid}/text"), OREAD).expect("text");
        assert_eq!(text.mode(), OREAD, "the text channel itself");
        assert_eq!(text.offset(), 0, "offset reset");
        proctab::unregister(info.pid);
    }

    #[test]
    fn notes_post_read_and_queue() {
        let pid = next_pid();
        let info = make_info(pid);
        let note = open_path(&format!("{pid}/note"), ORDWR).expect("note");
        PROC.write(&note, b"hello", 0).expect("a post");
        PROC.write(&note, b"second", 0).expect("a second post");
        assert_eq!(info.note_count(), 2);
        let text = read(&note, 0, 128).expect("a read");
        assert_eq!(text, b"hello\0", "the first note, NUL-terminated");
        let text = read(&note, 0, 128).expect("a read");
        assert_eq!(text, b"second\0");
        let text = read(&note, 0, 128).expect("a read");
        assert_eq!(text.len(), 0, "no notes left");
        // A read of no bytes is too small.
        assert_eq!(read(&note, 0, 0).err(), Some(ETOOSMALL));
        // A note of ERRMAX-1 or more is too big.
        let big = vec![b'x'; ERRMAX - 1];
        assert_eq!(PROC.write(&note, &big, 0).err(), Some(ETOOBIG));
        proctab::unregister(info.pid);
    }

    #[test]
    fn noteid_defaults_to_the_pid_and_joins_a_group() {
        let pid = next_pid();
        let a = make_info(pid);
        let other = next_pid();
        let b = make_info(other);
        assert_eq!(a.noteid(), pid, "the default noteid is the pid");
        let id = open_path(&format!("{pid}/noteid"), ORDWR).expect("noteid");
        let text = read(&id, 0, 12).expect("a read");
        assert_eq!(text, format!("{pid:>11} ").as_bytes(), "readnum's 12-byte field");
        // Join b's group: some process already has that noteid.
        PROC.write(&id, other.to_string().as_bytes(), 0).expect("a join");
        assert_eq!(a.noteid(), other);
        // No process has this noteid, so the join is refused.
        assert_eq!(PROC.write(&id, b"99999", 0).err(), Some(EBADARG), "no such group");
        proctab::unregister(a.pid);
        proctab::unregister(b.pid);
    }

    #[test]
    fn notepg_posts_to_the_group() {
        let pid = next_pid();
        let a = make_info(pid);
        let other = next_pid();
        let b = make_info(other);
        b.set_noteid(pid);
        // Open the notepg file: it remembers a's noteid.
        let pg = open_path(&format!("{pid}/notepg"), OWRITE).expect("notepg");
        PROC.write(&pg, b"group note", 0).expect("a post");
        assert_eq!(a.note_count(), 1, "a is in its own group");
        assert_eq!(b.note_count(), 1, "b joined a's group");
        assert_eq!(a.take_note().as_deref(), Some(b"group note".as_slice()));
        proctab::unregister(a.pid);
        proctab::unregister(b.pid);
    }

    #[test]
    fn ctl_sets_flags_and_priorities() {
        let pid = next_pid();
        let info = make_info(pid);
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        PROC.write(&ctl, b"hang", 0).expect("hang");
        assert!(info.hang());
        PROC.write(&ctl, b"nohang", 0).expect("nohang");
        assert!(!info.hang());
        PROC.write(&ctl, b"noswap", 0).expect("noswap");
        assert!(info.noswap());
        PROC.write(&ctl, b"pri 5", 0).expect("pri");
        assert_eq!(info.basepri(), 5);
        PROC.write(&ctl, b"fixedpri 7", 0).expect("fixedpri");
        assert!(info.fixedpri());
        assert_eq!(info.basepri(), 7);
        PROC.write(&ctl, b"private", 0).expect("private");
        assert!(info.privatemem());
        PROC.write(&ctl, b"wired 0", 0).expect("wired 0");
        assert_eq!(info.wired(), 0);
        // An unknown command, and a wired cpu that doesn't exist.
        assert_eq!(PROC.write(&ctl, b"frobnicate", 0).err(), Some(EBADCTL));
        assert_eq!(PROC.write(&ctl, b"wired 1", 0).err(), Some(EBADARG));
        // The EDF commands are refused: no EDF scheduler.
        assert_eq!(PROC.write(&ctl, b"period 100", 0).err(), Some("no EDF scheduler"));
        proctab::unregister(info.pid);
    }

    #[test]
    fn ctl_close_and_closefiles_drop_descriptors() {
        let pid = next_pid();
        let info = make_info(pid);
        let fds = info.fds();
        // Give it a channel on fd 0 and fd 1.
        let c0 = Chan::opened(&PROC, Qid { path: 0, kind: QTFILE }, OREAD, 0);
        let c1 = Chan::opened(&PROC, Qid { path: 0, kind: QTFILE }, OREAD, 0);
        fds.with(|table| {
            table[0] = Some(c0);
            table[1] = Some(c1);
        });
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        PROC.write(&ctl, b"close 0", 0).expect("close 0");
        assert!(fds.with(|t| t[0].is_none()), "fd 0 gone");
        assert!(fds.with(|t| t[1].is_some()), "fd 1 kept");
        PROC.write(&ctl, b"closefiles", 0).expect("closefiles");
        assert!(fds.with(|t| t[1].is_none()), "fd 1 gone too");
        // Closing a free descriptor is refused.
        assert_eq!(PROC.write(&ctl, b"close 0", 0).err(), Some(EBADFD));
        proctab::unregister(info.pid);
    }

    #[test]
    fn ctl_profile_sizes_counters_from_text() {
        let pid = next_pid();
        let info = make_info(pid);
        info.set_segments(vec![UserSegment {
            range: VirtRange::new(0x10000, 0x11000),
            perm: Perm::Text,
        }]);
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        PROC.write(&ctl, b"profile", 0).expect("profile");
        // One counter per 8 bytes of text.
        assert_eq!(info.profile().len(), 0x1000 / 8);
        let profile = open_path(&format!("{pid}/profile"), OREAD).expect("profile");
        let bytes = read(&profile, 0, 4096).expect("a read");
        assert_eq!(bytes.len(), 0x1000, "8 bytes a counter, all zero");
        assert!(bytes.iter().all(|&b| b == 0));
        proctab::unregister(info.pid);
    }

    #[test]
    fn ctl_trace_and_event_toggle_the_flag() {
        let pid = next_pid();
        let info = make_info(pid);
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        PROC.write(&ctl, b"trace", 0).expect("trace");
        assert!(info.trace());
        PROC.write(&ctl, b"trace 0", 0).expect("trace 0");
        assert!(!info.trace());
        // An event with no debugger waiting is dropped, not an error.
        PROC.write(&ctl, b"event 42", 0).expect("event");
        proctab::unregister(info.pid);
    }

    #[test]
    fn ctl_kill_posts_and_flags_the_exit() {
        let pid = next_pid();
        let info = make_info(pid);
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        PROC.write(&ctl, b"kill", 0).expect("kill");
        assert_eq!(info.procctl(), Some(ProcCtl::Exit), "asked to exit");
        assert!(info.kill_requested(), "the kill flag set");
        assert_eq!(info.note_count(), 1, "sys: killed posted");
        assert_eq!(info.take_note().as_deref(), Some(b"sys: killed".as_slice()));
        proctab::unregister(info.pid);
    }

    #[test]
    fn stop_wait_refuses_without_a_debugger() {
        let pid = next_pid();
        let info = make_info(pid);
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        // No Current registered, so there is no debugger: stop and
        // waitstop are refused, not a hang.
        assert_eq!(PROC.write(&ctl, b"stop", 0).err(), Some(EBADCTL));
        assert_eq!(PROC.write(&ctl, b"waitstop", 0).err(), Some(EBADCTL));
        assert_eq!(PROC.write(&ctl, b"startstop", 0).err(), Some(EBADCTL));
        assert_eq!(PROC.write(&ctl, b"startsyscall", 0).err(), Some(EBADCTL));
        proctab::unregister(info.pid);
    }

    #[test]
    fn start_on_a_stopped_process_resumes_it() {
        let pid = next_pid();
        let info = make_info(pid);
        info.set_state(State::Stopped);
        let ctl = open_path(&format!("{pid}/ctl"), OWRITE).expect("ctl");
        PROC.write(&ctl, b"start", 0).expect("start");
        // The resume flag is set and the stop rendez is woken; the
        // state itself is cleared when the process runs again.
        assert!(info.resume());
        proctab::unregister(info.pid);
    }

    #[test]
    fn trace_file_opens_reads_and_closes() {
        let root = PROC.attach("").expect("attach");
        let trace = PROC.walk(&root, &["trace"]).expect("trace");
        let trace = PROC.open(&trace, OREAD).expect("open");
        // A second open is refused while the first is open.
        let root2 = PROC.attach("").expect("attach");
        let trace2 = PROC.walk(&root2, &["trace"]).expect("trace");
        assert_eq!(
            PROC.open(&trace2, OREAD).err(),
            Some("already open"),
            "one trace reader at a time"
        );
        // Nothing recorded, so a read gives 0.
        let bytes = read(&trace, 0, 1024).expect("a read");
        assert_eq!(bytes.len(), 0);
        PROC.close(&trace);
        // Closed, so it opens again.
        let root3 = PROC.attach("").expect("attach");
        let trace3 = PROC.walk(&root3, &["trace"]).expect("trace");
        let trace3 = PROC.open(&trace3, OREAD).expect("open again");
        PROC.close(&trace3);
    }

    #[test]
    fn trace_records_an_event_for_a_traced_process() {
        let pid = next_pid();
        let info = make_info(pid);
        info.set_trace(true);
        let root = PROC.attach("").expect("attach");
        let trace = PROC.walk(&root, &["trace"]).expect("trace");
        let trace = PROC.open(&trace, OREAD).expect("open");
        trace_event(&info, SEVENT_USER, 0);
        let bytes = read(&trace, 0, 1024).expect("a read");
        assert_eq!(bytes.len(), 24, "one 24-byte event");
        assert_eq!(u64::from_le_bytes(bytes[0..8].try_into().unwrap()), pid, "the pid");
        assert_eq!(bytes[8], SEVENT_USER as u8, "the type");
        PROC.close(&trace);
        proctab::unregister(info.pid);
    }

    #[test]
    fn wait_returns_a_queued_exit() {
        let pid = next_pid();
        let info = make_info(pid);
        // No children: the wait is refused.
        let wait = open_path(&format!("{pid}/wait"), OREAD).expect("wait");
        assert_eq!(read(&wait, 0, 512).err(), Some(ENOCHILD));
        // Queue an exit, and the wait takes it without sleeping.
        let child = next_pid();
        {
            let node = LockNode::new();
            let mut state = info.waitq.state.ilock(&node);
            state.nchild = 1;
            state.exits.push_back(Waitmsg { pid: child, msg: b"done".to_vec() });
        }
        let text = read(&wait, 0, 512).expect("a read");
        assert_eq!(text, format!("{child} 0 0 0 done").as_bytes());
        proctab::unregister(info.pid);
    }

    #[test]
    fn registers_have_no_saved_state() {
        let pid = next_pid();
        let info = make_info(pid);
        for file in ["proc", "regs", "kregs", "fpregs"] {
            let c = open_path(&format!("{pid}/{file}"), OREAD).expect(file);
            assert_eq!(read(&c, 0, 64).err(), Some(ENOREG), "{file} has no registers");
        }
        proctab::unregister(info.pid);
    }

    #[test]
    fn segment_lists_text_and_bss() {
        let pid = next_pid();
        let info = make_info(pid);
        info.set_segments(vec![
            UserSegment { range: VirtRange::new(0x10000, 0x11000), perm: Perm::Text },
            UserSegment { range: VirtRange::new(0x20000, 0x21000), perm: Perm::Data },
        ]);
        info.set_bss(Some(VirtRange::new(0x30000, 0x31000)));
        let seg = open_path(&format!("{pid}/segment"), OREAD).expect("segment");
        let text = read(&seg, 0, 4096).expect("a read");
        let text = core::str::from_utf8(&text).expect("utf8");
        assert!(text.contains("Text"), "the text segment");
        assert!(text.contains("Data"), "the data segment");
        assert!(text.contains("Bss"), "the bss line");
        proctab::unregister(info.pid);
    }

    #[test]
    fn ns_lists_the_mounts() {
        let pid = next_pid();
        let info = make_info(pid);
        let ns = open_path(&format!("{pid}/ns"), OREAD).expect("ns");
        let text = read(&ns, 0, 4096).expect("a read");
        // An empty name space lists nothing, and the read is empty.
        assert_eq!(text.len(), 0);
        proctab::unregister(info.pid);
    }

    #[test]
    fn fd_lists_the_descriptors() {
        let pid = next_pid();
        let info = make_info(pid);
        let c0 = Chan::opened(&PROC, Qid { path: 0, kind: QTFILE }, OREAD, 0);
        info.fds().with(|table| table[0] = Some(c0));
        let fd = open_path(&format!("{pid}/fd"), OREAD).expect("fd");
        let text = read(&fd, 0, 4096).expect("a read");
        let text = core::str::from_utf8(&text).expect("utf8");
        assert!(text.contains("  0 "), "fd 0 listed");
        proctab::unregister(info.pid);
    }

    #[test]
    fn procwstat_changes_mode_and_user() {
        let pid = next_pid();
        let info = make_info(pid);
        let root = PROC.attach("").expect("attach");
        let walk = |path: &str| {
            let elems: Vec<&str> = path.split('/').collect();
            PROC.walk(&root, &elems).expect("a walk")
        };
        // A directory and the trace file are refused, as Plan 9
        // refuses them.
        let dir = walk(&format!("{pid}"));
        assert_eq!(PROC.wstat(&dir, &Stat::unchanged()).err(), Some(EPERM), "a directory");
        let trace = walk("trace");
        assert_eq!(PROC.wstat(&trace, &Stat::unchanged()).err(), Some(EPERM), "the trace file");
        // The mode becomes the procmode, masked to 0777, and the
        // files whose table mode is 0 show it.
        let ctl = walk(&format!("{pid}/ctl"));
        let mut stat = Stat::unchanged();
        stat.mode = DMDIR | 0o640;
        PROC.wstat(&ctl, &stat).expect("a wstat");
        assert_eq!(info.procmode(), 0o640, "the procmode");
        let (_, s) = PROC.stat(&ctl).expect("stat ctl");
        assert_eq!(s.mode, 0o640, "ctl's mode is the procmode");
        assert_eq!(s.uid, "eve", "the user, before");
        // A new user becomes the process's, in its files' records
        // and its status; an unchanged record changes nothing.
        let mut stat = Stat::unchanged();
        stat.uid = "sevki".into();
        PROC.wstat(&ctl, &stat).expect("a wstat");
        PROC.wstat(&ctl, &Stat::unchanged()).expect("an unchanged wstat");
        assert_eq!(info.user(), "sevki", "the user");
        assert_eq!(info.procmode(), 0o640, "the procmode, unchanged");
        let (_, s) = PROC.stat(&ctl).expect("stat ctl");
        assert_eq!(s.uid, "sevki", "ctl's owner");
        let status = open_path(&format!("{pid}/status"), OREAD).expect("status");
        let text = read(&status, 0, 512).expect("a read");
        let text = core::str::from_utf8(&text).expect("utf8");
        assert!(text.contains("sevki"), "the status user");
        // The root and the directory stat as themselves.
        let (dc, s) = PROC.stat(&root).expect("stat root");
        assert_eq!((dc, s.name.as_str(), s.mode), ('p', "#p", DMDIR | 0o555), "the root");
        let (_, s) = PROC.stat(&dir).expect("stat dir");
        assert_eq!(s.name, format!("{pid}"), "the directory's name");
        assert_eq!(s.uid, "sevki", "the directory's owner");
        // A dead process is refused.
        info.set_state(State::Exited);
        assert_eq!(PROC.wstat(&ctl, &Stat::unchanged()).err(), Some(EPROCDIED), "dead");
        proctab::unregister(info.pid);
    }

    #[test]
    fn args_write_refuses_a_long_arg() {
        let pid = next_pid();
        let info = make_info(pid);
        let args = open_path(&format!("{pid}/args"), OWRITE).expect("args");
        let big = vec![b'x'; ERRMAX];
        assert_eq!(PROC.write(&args, &big, 0).err(), Some(ETOOBIG));
        assert_eq!(PROC.write(&args, &[], 0).err(), Some("short"));
        proctab::unregister(info.pid);
    }
}
