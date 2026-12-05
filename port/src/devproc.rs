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
//! process, and a process that has gone is not found.  The files
//! Plan 9 has that r9 cannot serve are refused, not faked: mem and
//! text, because r9 has no way to read another process's memory and
//! keeps no image of a process's text, and note, because r9 has no
//! notes to send.  Only kill is implemented of ctl's commands.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sys::{DMDIR, MAFTER, MBEFORE, MCACHE, MCREATE};

use crate::chan::{Chan, ORDWR, OREAD, OWRITE, QTDIR, QTFILE, Qid, openmode};
use crate::dat::{KNAMELEN, Perm, State};
use crate::dev::{Dev, perm_ok, readstr};
use crate::error::{EBADCTL, EISDIR, ENONEXIST, ENOTDIR, ENOTSUP, EPERM, EPROCDIED};
use crate::fcall::Stat;
use crate::proc::wait_on;
use crate::proctab::{self, ProcInfo};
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
/// them reads r9's /proc as it reads Plan 9's.
struct File {
    name: &'static str,
    qtype: u64,
    mode: u32,
    length: u64,
}

const QARGS: u64 = 2;
const QCTL: u64 = 3;
const QFD: u64 = 4;
const QMEM: u64 = 7;
const QNOTE: u64 = 8;
const QNS: u64 = 11;
const QSEGMENT: u64 = 14;
const QSTATUS: u64 = 15;
const QTEXT: u64 = 16;
const QWAIT: u64 = 17;

/// The length of a status, as Plan 9's STATSIZE: two names, a state,
/// and nine numbers.
const STATSIZE: usize = 2 * KNAMELEN + 12 + 9 * 12;

const FILES: &[File] = &[
    File { name: "args", qtype: QARGS, mode: 0o444, length: 0 },
    File { name: "ctl", qtype: QCTL, mode: 0o660, length: 0 },
    File { name: "fd", qtype: QFD, mode: 0o444, length: 0 },
    File { name: "mem", qtype: QMEM, mode: 0o660, length: 0 },
    File { name: "note", qtype: QNOTE, mode: 0o660, length: 0 },
    File { name: "ns", qtype: QNS, mode: 0o444, length: 0 },
    File { name: "segment", qtype: QSEGMENT, mode: 0o444, length: 0 },
    File { name: "status", qtype: QSTATUS, mode: 0o444, length: STATSIZE as u64 },
    File { name: "text", qtype: QTEXT, mode: 0o660, length: 0 },
    File { name: "wait", qtype: QWAIT, mode: 0o444, length: 0 },
];

/// The qid of a file of a process, as Plan 9 packs it.
fn qid(info: &ProcInfo, file: u64, kind: u8) -> Qid {
    Qid { path: (info.pid << PIDSHIFT) | ((info.slot + 1) << QSHIFT) | file, kind }
}

/// The qid of a process's directory, whose file type is 0, as Plan
/// 9's Qdir.
fn dir_qid(info: &ProcInfo) -> Qid {
    qid(info, 0, QTDIR)
}

/// The process a qid path names, by its pid and slot, as Plan 9's
/// proctab finds a process by its slot and checks its pid.  A slot is
/// stored one up, so the root's zero names nothing, and a process
/// that has gone is not found.
fn proc_of(path: u64) -> Option<alloc::sync::Arc<ProcInfo>> {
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
/// procdir gives them: a directory 0555, a file its table's mode,
/// the status its fixed length.  A process that has gone is not
/// found, and the text file has no image to open, as exec keeps none
/// of it.
fn mode_of(c: &Chan) -> crate::Result<(u32, u64)> {
    if c.qid().path == 0 {
        return Ok((DIR_MODE, 0));
    }
    if proc_of(c.qid().path).is_none() {
        return Err(ENONEXIST);
    }
    if c.qid().kind == QTDIR {
        return Ok((DIR_MODE, 0));
    }
    let file = file_of(c.qid().path).ok_or(ENONEXIST)?;
    if file.qtype == QTEXT {
        return Err(ENOTSUP);
    }
    Ok((file.mode, file.length))
}

/// One step of a walk, as Plan 9's devproc walks a name: a pid from
/// the root, a file from a process's directory, and .. back to the
/// parent, the root from a process's directory and itself from the
/// root.
fn walk_one(c: &Arc<Chan>, elem: &str) -> crate::Result<Arc<Chan>> {
    if elem == ".." {
        let qid = match (c.qid().path, c.qid().kind) {
            (0, _) => Qid { path: 0, kind: QTDIR },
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
        let pid = elem.parse::<u64>().map_err(|_| ENONEXIST)?;
        let info = proctab::by_pid(pid).ok_or(ENONEXIST)?;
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
/// rendezvous, and its Exited is dead.
fn state_name(state: State) -> &'static str {
    match state {
        State::Ready => "Ready",
        State::Running => "Running",
        State::Sleeping => "Rendez",
        State::Queueing => "Queueing",
        State::Exited => "Dead",
    }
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
/// the memory in KiB, and two priorities, all zero here, as r9 keeps
/// none of them.
fn status(info: &ProcInfo) -> [u8; STATSIZE] {
    let mut buf = [b' '; STATSIZE];
    let s = format!(
        "{text:<w$}{user:<w$}{state:<12}{t0:>11} {t1:>11} {t2:>11} {t3:>11} {t4:>11} {t5:>11} {mem:>11} {bp:>11} {pri:>11} ",
        text = cstr(&info.text()),
        user = USER,
        state = state_name(info.state()),
        t0 = 0,
        t1 = 0,
        t2 = 0,
        t3 = 0,
        t4 = 0,
        t5 = 0,
        mem = memory_kib(info),
        bp = 0,
        pri = 0,
        w = KNAMELEN,
    );
    let n = s.len().min(STATSIZE);
    buf[..n].copy_from_slice(&s.as_bytes()[..n]);
    buf
}

/// A process's arguments, each %q-quoted and joined by spaces, as
/// Plan 9's procargs writes them.
fn args(info: &ProcInfo) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, arg) in info.args().iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        quote(arg, &mut out);
    }
    out
}

/// A process's descriptors, one per line, as Plan 9's procfdprint
/// writes them: the fd, the mode, the device letter, the qid path
/// and type, and the offset.  Plan 9's dev, version, iounit, and
/// path are not written, as r9 has none of them.
fn fds(info: &ProcInfo) -> Vec<u8> {
    let mut out = Vec::new();
    info.fds.with(|fds| {
        for (fd, chan) in fds.iter().enumerate() {
            let Some(chan) = chan else { continue };
            let mode = match chan.mode() {
                OREAD => "r ",
                OWRITE => " w",
                ORDWR => "rw",
                _ => "??",
            };
            out.extend_from_slice(
                format!(
                    "{fd:>3} {mode} {} {:016x} {:02x} {:>8}\n",
                    chan.dev().dc(),
                    chan.qid().path,
                    chan.qid().kind,
                    chan.offset()
                )
                .as_bytes(),
            );
        }
    });
    out
}

/// The flag string for a mount, as Plan 9's int2flag: a '-', then a
/// for MAFTER, b for MBEFORE, c for MCREATE, C for MCACHE.
fn int2flag(flags: u32) -> String {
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
/// its target is on a mounted tree.  No cd line is written, as r9
/// has no current directory.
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
/// writes them: "%-6s %c%c %.8lux %.8lux %4ld", the readonly and
/// profile flags spaces, as r9 has neither, and the reference 1, as
/// nothing shares a segment yet.  The bss is a line of its own, as
/// Plan 9's segment after the others.
fn segments(info: &ProcInfo) -> Vec<u8> {
    let mut out = Vec::new();
    for seg in info.segments() {
        let name = match seg.perm {
            Perm::Text => "Text",
            Perm::Rodata | Perm::Data => "Data",
        };
        out.extend_from_slice(
            format!(
                "{name:<6} {r}{p} {base:08x} {top:08x} {ref_:>4}\n",
                r = ' ',
                p = ' ',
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
                p = ' ',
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

/// A ctl write, as Plan 9's proccmd: only `kill` is implemented,
/// which asks the process to die on its next syscall return;
/// anything else is a bad control message, and a process that has
/// already died is gone.
fn ctl(info: &ProcInfo, buf: &[u8]) -> crate::Result<u64> {
    let cmd =
        buf.split(|b: &u8| b.is_ascii_whitespace()).find(|w| !w.is_empty()).unwrap_or_default();
    if cmd != b"kill" {
        return Err(EBADCTL);
    }
    if info.state() == State::Exited {
        return Err(EPROCDIED);
    }
    info.request_kill();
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
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// A stat record for a file of a process, as Plan 9's stat for it:
/// its version the pid, its mode and length the file's.
fn stat_file(info: &ProcInfo, file: &File) -> Stat {
    Stat {
        qid: qid(info, file.qtype, QTFILE),
        vers: info.pid as u32,
        mode: file.mode,
        atime: 0,
        mtime: 0,
        length: file.length,
        name: file.name.into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// Read a directory as 9P stat records, as devmnt returns them for a
/// mounted tree: each entry a record, the whole list sliced by the
/// offset, as a directory read is.
fn read_dir(c: &Chan, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
    let mut bytes = Vec::new();
    if c.qid().path == 0 {
        for info in proctab::all() {
            bytes.extend_from_slice(&stat_dir(&info).encode('p'));
        }
    } else {
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        for file in FILES {
            bytes.extend_from_slice(&stat_file(&info, file).encode('p'));
        }
    }
    Ok(readstr(offset, buf, &bytes))
}

impl Dev for ProcDev {
    fn dc(&self) -> char {
        'p'
    }

    /// The root directory, unopened, as Plan 9's devproc attach.
    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&PROC, Qid { path: 0, kind: QTDIR }))
    }

    /// Descend the name elements, as Plan 9's namec walks them.
    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            c = walk_one(&c, elem)?;
        }
        Ok(c)
    }

    /// Open as Plan 9's devopen: the permission check first, then a
    /// directory OREAD only, and the mode and length recorded.  ctl is
    /// write-only, as Plan 9's proccmd is written to: a read open is
    /// refused, though the mode's group bits would grant it.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        let (mode, length) = mode_of(c)?;
        if !perm_ok(mode, omode) {
            return Err(EPERM);
        }
        if c.qid().kind == QTDIR && omode != OREAD {
            return Err(EPERM);
        }
        let is_ctl =
            c.qid().kind == QTFILE && file_of(c.qid().path).is_some_and(|f| f.qtype == QCTL);
        if is_ctl && omode != OWRITE {
            return Err(EPERM);
        }
        Ok(Chan::opened(&PROC, *c.qid(), openmode(omode)?, length))
    }

    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        if c.qid().kind == QTDIR {
            return read_dir(c, buf, offset);
        }
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        let file = file_of(c.qid().path).ok_or(ENONEXIST)?;
        match file.qtype {
            QARGS => Ok(readstr(offset, buf, &args(&info))),
            QFD => Ok(readstr(offset, buf, &fds(&info))),
            QNS => Ok(readstr(offset, buf, &ns(&info))),
            QSEGMENT => Ok(readstr(offset, buf, &segments(&info))),
            QSTATUS => Ok(readstr(offset, buf, &status(&info))),
            // A note is never posted, as r9 has no notes, so a read
            // finds none.
            QNOTE => Ok(0),
            // No memory to read, as r9 has no way to read another
            // process's, and no image to read, as exec keeps none.
            QMEM | QTEXT => Err(ENOTSUP),
            QWAIT => {
                let msg = wait(&info)?;
                Ok(readstr(offset, buf, &msg))
            }
            _ => Err(ENOTSUP),
        }
    }

    fn write(&self, c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
        if c.qid().kind == QTDIR {
            return Err(EISDIR);
        }
        let info = proc_of(c.qid().path).ok_or(ENONEXIST)?;
        match file_of(c.qid().path).ok_or(ENONEXIST)?.qtype {
            QCTL => ctl(&info, buf),
            // No note to post, and no memory to write, as above.
            _ => Err(ENOTSUP),
        }
    }

    fn close(&self, _c: &Chan) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dat::{Proc, UserSegment, Waitmsg};
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::fake::Fake;
    use crate::mcslock::LockNode;
    use crate::mem::VirtRange;
    use crate::pgrp::{MountOrder, Pgrp};
    use crate::proc::{adopt, newproc, reap};
    use crate::str::kstrcpy;
    use alloc::boxed::Box;
    use std::string::String as StdString;
    use std::vec::Vec as StdVec;

    /// A process with its text set, as exec sets it, and its
    /// arguments set, as exec is given them.
    fn spawn(text: &str, argv: &[&[u8]]) -> Box<Proc<Fake>> {
        let p = newproc::<Fake>(|| {}).expect("newproc failed");
        let mut name = [0u8; KNAMELEN];
        kstrcpy(&mut name, text);
        p.info.set_text(name);
        p.info.set_args(argv.iter().map(|a| a.to_vec()).collect());
        p
    }

    /// A parent and a child of it, with an exit of the child queued
    /// in the parent's wait queue, as pexit queues it.
    fn family_with_exit() -> (Box<Proc<Fake>>, Box<Proc<Fake>>) {
        let parent = newproc::<Fake>(|| {}).expect("newproc failed");
        let mut child = newproc::<Fake>(|| {}).expect("newproc failed");
        adopt(&parent, &mut child);
        let node = LockNode::new();
        let mut state = parent.waitq.state.ilock(&node);
        state.exits.push_back(Waitmsg { pid: child.pid, msg: b"factor 5: done".to_vec() });
        drop(state);
        (parent, child)
    }

    /// Reap the fake processes, so their table entries go too.
    fn reap_all(ps: impl IntoIterator<Item = Box<Proc<Fake>>>) {
        for p in ps {
            // SAFETY: nothing runs in the fake processes.
            unsafe { reap(*p) };
        }
    }

    /// What a read of `c` at `offset` gives, into a buffer of `n` bytes.
    fn read(c: &Arc<Chan>, offset: u64, n: usize) -> crate::Result<StdVec<u8>> {
        let mut buf = StdVec::with_capacity(n);
        buf.resize(n, 0);
        let m = c.dev().read(c, &mut buf, offset)?;
        buf.truncate(m as usize);
        Ok(buf)
    }

    /// What a write of `buf` to `c` gives.
    fn write(c: &Arc<Chan>, buf: &[u8]) -> crate::Result<u64> {
        c.dev().write(c, buf, 0)
    }

    /// Open `name` in an empty name space.
    fn open(name: &str, omode: u32) -> Result<Arc<Chan>, Error> {
        open_name(name, omode, &Pgrp::new())
    }

    /// The names a directory read of `c` lists, decoded from its stat
    /// records, as a reader of 9P stats reads them.
    fn dir_names(c: &Arc<Chan>) -> StdVec<(StdString, u32)> {
        let bytes = read(c, 0, 4096).expect("a directory read");
        let mut names = StdVec::new();
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize;
            let (_dc, stat) = Stat::decode(&rest[..2 + size]).expect("a stat record");
            names.push((stat.name, stat.mode));
            rest = &rest[2 + size..];
        }
        names
    }

    #[test]
    fn lists_processes() {
        let a = spawn("factor", &[]);
        let b = spawn("sleep", &[]);
        let root = open("#p", OREAD).expect("/proc");
        let names = dir_names(&root);
        assert!(
            names.iter().any(|(n, m)| n == &a.pid.to_string() && m & DMDIR != 0),
            "a's directory"
        );
        assert!(
            names.iter().any(|(n, m)| n == &b.pid.to_string() && m & DMDIR != 0),
            "b's directory"
        );
        reap_all([a, b]);
    }

    #[test]
    fn lists_a_process_files() {
        let p = spawn("factor", &[]);
        let dir = open(&format!("#p/{}", p.pid), OREAD).expect("the process directory");
        let names = dir_names(&dir);
        assert_eq!(names.len(), FILES.len(), "one entry per file");
        for file in FILES {
            assert!(names.iter().any(|(n, _)| n == file.name), "{}", file.name);
        }
        reap_all([p]);
    }

    #[test]
    fn reads_a_status() {
        let p = spawn("factor", &[]);
        let status = open(&format!("#p/{}/status", p.pid), OREAD).expect("the status file");
        assert_eq!(status.length(), STATSIZE as u64, "the status length");
        let text = read(&status, 0, STATSIZE).expect("a status read");
        assert_eq!(text.len(), STATSIZE, "the status is its fixed length");
        let text = StdString::from_utf8(text).expect("the status is text");
        assert!(text.starts_with("factor"), "the name, space-padded");
        assert!(text[KNAMELEN..].starts_with("eve"), "the user");
        assert!(text[2 * KNAMELEN..].starts_with("Ready"), "the state");
        // Six times, the memory, and two priorities: nine numbers,
        // all zero, as r9 keeps none of them.
        let numbers: StdVec<&str> =
            text[2 * KNAMELEN + 12..].split(' ').filter(|s| !s.is_empty()).collect();
        assert_eq!(numbers.len(), 9, "nine numbers");
        assert!(numbers.iter().all(|n| *n == "0"), "all zero");
        reap_all([p]);
    }

    #[test]
    fn status_shows_the_memory() {
        let p = spawn("factor", &[]);
        p.info.set_segments(alloc::vec![UserSegment {
            range: VirtRange::new(0x1000, 0x3000),
            perm: Perm::Data,
        }]);
        p.info.set_bss(Some(VirtRange::new(0x3000, 0x4000)));
        let status = open(&format!("#p/{}/status", p.pid), OREAD).expect("the status file");
        let text =
            StdString::from_utf8(read(&status, 0, STATSIZE).expect("a status read")).expect("text");
        // 8 KiB of data plus 4 KiB of bss, in the seventh number.
        let numbers: StdVec<&str> =
            text[2 * KNAMELEN + 12..].split(' ').filter(|s| !s.is_empty()).collect();
        assert_eq!(numbers.len(), 9, "nine numbers");
        assert_eq!(numbers[6], "12", "the memory in KiB");
        reap_all([p]);
    }

    #[test]
    fn reads_args_fd_ns_and_segment() {
        let p = spawn("echo", &[b"hello world", b"it's"]);
        let args = open(&format!("#p/{}/args", p.pid), OREAD).expect("the args file");
        assert_eq!(
            read(&args, 0, 64).expect("an args read"),
            b"'hello world' 'it''s'".to_vec(),
            "each argument %q-quoted, joined by a space"
        );
        let fd = open(&format!("#p/{}/fd", p.pid), OREAD).expect("the fd file");
        let text = StdString::from_utf8(read(&fd, 0, 512).expect("an fd read")).expect("text");
        // The console on 0 read, and on 1 and 2 write.
        assert!(text.contains("  0 r  c"), "fd 0, read, on the console");
        assert!(text.contains("  1  w c"), "fd 1, write, on the console");
        assert!(text.contains("  2  w c"), "fd 2, write, on the console");
        let ns = open(&format!("#p/{}/ns", p.pid), OREAD).expect("the ns file");
        assert_eq!(read(&ns, 0, 64).expect("an ns read").len(), 0, "a fresh name space is empty");
        let segment = open(&format!("#p/{}/segment", p.pid), OREAD).expect("the segment file");
        assert_eq!(
            read(&segment, 0, 64).expect("a segment read").len(),
            0,
            "a process with no segments has none"
        );
        reap_all([p]);
    }

    #[test]
    fn segment_lists_the_segments_and_bss() {
        let p = spawn("factor", &[]);
        p.info.set_segments(alloc::vec![
            UserSegment { range: VirtRange::new(0x1000, 0x2000), perm: Perm::Text },
            UserSegment { range: VirtRange::new(0x2000, 0x3000), perm: Perm::Data },
        ]);
        p.info.set_bss(Some(VirtRange::new(0x3000, 0x4000)));
        let segment = open(&format!("#p/{}/segment", p.pid), OREAD).expect("the segment file");
        let text =
            StdString::from_utf8(read(&segment, 0, 256).expect("a segment read")).expect("text");
        assert_eq!(
            text,
            "Text      00001000 00002000    1\nData      00002000 00003000    1\nBss       00003000 00004000    1\n",
            "Plan 9's format, the bss after the segments"
        );
        reap_all([p]);
    }

    #[test]
    fn ns_lists_a_bind() {
        let p = spawn("sh", &[]);
        let source = open("#c", OREAD).expect("the console's root");
        let target = open("#p", OREAD).expect("the process root");
        p.pgrp.insert(&source, target, MountOrder::Replace, sys::MREPL, None);
        let ns = open(&format!("#p/{}/ns", p.pid), OREAD).expect("the ns file");
        let text = StdString::from_utf8(read(&ns, 0, 128).expect("an ns read")).expect("text");
        assert_eq!(text, "bind - #p #c\n", "the flag, the target, the source");
        reap_all([p]);
    }

    #[test]
    fn ctl_kill_asks_and_bad_ctl_is_refused() {
        let p = spawn("sleep", &[]);
        let ctl = open(&format!("#p/{}/ctl", p.pid), OWRITE).expect("the ctl file, write");
        assert_eq!(write(&ctl, b"kill\n"), Ok(5), "kill is taken");
        assert!(p.info.kill_requested(), "the flag is set");
        assert_eq!(
            write(&ctl, b"frobnicate"),
            Err(EBADCTL),
            "anything else is a bad control message"
        );
        reap_all([p]);
    }

    #[test]
    fn ctl_kill_of_an_exited_process_is_refused() {
        let p = spawn("sleep", &[]);
        p.info.set_state(State::Exited);
        let ctl = open(&format!("#p/{}/ctl", p.pid), OWRITE).expect("the ctl file, write");
        assert_eq!(write(&ctl, b"kill"), Err(EPROCDIED), "already dead");
        reap_all([p]);
    }

    #[test]
    fn a_reaped_process_is_not_found() {
        let p = spawn("sleep", &[]);
        let pid = p.pid;
        reap_all([p]);
        // The walk fails at the pid, so the error names the path
        // walked so far.
        assert_eq!(
            open(&format!("#p/{pid}/ctl"), OWRITE).err(),
            Some(Error::Name(format!("#p/{pid}"), ENONEXIST)),
            "the process is gone"
        );
    }

    #[test]
    fn wait_returns_a_childs_exit() {
        let (parent, child) = family_with_exit();
        let wait = open(&format!("#p/{}/wait", parent.pid), OREAD).expect("the wait file");
        let text = StdString::from_utf8(read(&wait, 0, 64).expect("a wait read")).expect("text");
        assert_eq!(
            text,
            format!("{} 0 0 0 'factor 5: done'", child.pid),
            "pid, times, %q-quoted message"
        );
        reap_all([parent, child]);
    }

    #[test]
    fn wait_with_no_child_is_enochild() {
        let p = spawn("sleep", &[]);
        let wait = open(&format!("#p/{}/wait", p.pid), OREAD).expect("the wait file");
        assert_eq!(
            read(&wait, 0, 64).err(),
            Some(crate::error::ENOCHILD),
            "no living children, nothing queued"
        );
        reap_all([p]);
    }

    #[test]
    fn mem_note_and_text_are_not_supported() {
        let p = spawn("sleep", &[]);
        let mem = open(&format!("#p/{}/mem", p.pid), OWRITE).expect("the mem file opens");
        assert_eq!(read(&mem, 0, 16).err(), Some(ENOTSUP), "no memory to read");
        assert_eq!(write(&mem, b"x"), Err(ENOTSUP), "no memory to write");
        let note = open(&format!("#p/{}/note", p.pid), OREAD).expect("the note file");
        assert_eq!(read(&note, 0, 16), Ok(StdVec::new()), "no notes ever");
        assert_eq!(write(&note, b"x"), Err(ENOTSUP), "no note to post");
        assert_eq!(
            open(&format!("#p/{}/text", p.pid), OREAD).err(),
            Some(Error::Name(format!("#p/{}/text", p.pid), ENOTSUP)),
            "no image to open"
        );
        reap_all([p]);
    }

    #[test]
    fn open_checks_the_mode() {
        let p = spawn("sleep", &[]);
        assert_eq!(
            open(&format!("#p/{}/status", p.pid), OWRITE).err(),
            Some(Error::Name(format!("#p/{}/status", p.pid), EPERM)),
            "status is read-only"
        );
        assert_eq!(
            open(&format!("#p/{}/ctl", p.pid), OREAD).err(),
            Some(Error::Name(format!("#p/{}/ctl", p.pid), EPERM)),
            "ctl is write-only"
        );
        assert_eq!(
            open(&format!("#p/{}", p.pid), OWRITE).err(),
            Some(Error::Name(format!("#p/{}", p.pid), EPERM)),
            "a directory is read-only"
        );
        reap_all([p]);
    }

    #[test]
    fn walk_rejects_unknown_names() {
        let p = spawn("sleep", &[]);
        assert_eq!(
            open("#p/99999/status", OREAD).err(),
            Some(Error::Name("#p/99999".into(), ENONEXIST)),
            "no such pid"
        );
        assert_eq!(
            open("#p/foo", OREAD).err(),
            Some(Error::Name("#p/foo".into(), ENONEXIST)),
            "not a pid"
        );
        assert_eq!(
            open(&format!("#p/{}/bogus", p.pid), OREAD).err(),
            Some(Error::Name(format!("#p/{}/bogus", p.pid), ENONEXIST)),
            "no such file"
        );
        assert_eq!(
            open(&format!("#p/{}/status/x", p.pid), OREAD).err(),
            Some(Error::Name(format!("#p/{}/status", p.pid), ENOTDIR)),
            "not a directory"
        );
        reap_all([p]);
    }
}
