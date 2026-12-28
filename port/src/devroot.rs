//! The root device, #/, as Plan 9's devroot: a root directory holding boot,
//! which holds the programs the architecture registers, as Plan 9's kernel
//! config puts its bootdir's files there.  It is also r9's name space
//! root: bin, dev, env, fd, net and proc stand in it for the directories Plan 9's
//! /lib/namespace and boot binds put there (#//boot, #c, #e, #d, #I and #p), so a
//! name from the root, or a relative name from a current directory at
//! the root, walks through them.  Walking one gives that directory's
//! own channel, so a bind over /dev hangs on #c's root, as it did when
//! the binds were a table in name resolution, and #/dev, #/env, #/fd and
//! #/proc work here where Plan 9's #/ holds only boot.  The env entry
//! is a plain #e attach, with no group of its own, so /env shows each
//! process its own environment, as the bind it models does, and
//! the fd entry is a plain #d attach, so /fd shows each process
//! its own descriptors.  A
//! directory the name space grows later is one more entry here.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

use sys::DMDIR;

use crate::chan::{Chan, OREAD, QTDIR, QTFILE, Qid, openmode};
use crate::dev::{self, Dev};
use crate::error::{EGREG, ENONEXIST, ENOTDIR, ENOTSUP, EPERM};
use crate::fcall::Stat;
use crate::{devcons, devdup, devenv, devip, devproc};

/// The root device, reached as #/.
pub struct Root;

pub static ROOT: Root = Root;

/// A file in #/boot: its name and its contents, as Plan 9's addbootfile
/// takes them.
pub struct BootFile {
    pub name: &'static str,
    pub data: &'static [u8],
}

/// The qid paths of the root and boot directories, as Plan 9's Qdir and
/// Qboot, and of the first boot file: a file's is that plus its index, as
/// addlist numbers them after the boot directory's own entry.
const QDIR: u64 = 0;
const QBOOT: u64 = 0x1000;
const QFILE0: u64 = QBOOT + 2;

// A reference to the slice, as AtomicPtr holds a thin pointer, and a
// slice's is fat.
#[cfg(not(test))]
static BOOT: AtomicPtr<&'static [BootFile]> = AtomicPtr::new(ptr::null_mut());

// Tests run in parallel threads, so each registers its own files.
#[cfg(test)]
std::thread_local! {
    static BOOT: AtomicPtr<&'static [BootFile]> = const { AtomicPtr::new(ptr::null_mut()) };
}

/// Register the architecture's programs, as the files of #/boot.
pub fn init(files: &'static &'static [BootFile]) {
    let files = ptr::from_ref(files).cast_mut();
    core::cfg_select! {
        test => BOOT.with(|b| b.store(files, Ordering::Release)),
        _ => BOOT.store(files, Ordering::Release),
    }
}

/// The files of #/boot: none until the architecture registers them.
fn boot() -> &'static [BootFile] {
    let files = core::cfg_select! {
        test => BOOT.with(|b| b.load(Ordering::Acquire)),
        _ => BOOT.load(Ordering::Acquire),
    };
    // SAFETY: BOOT is null, or was set from a &'static &'static [BootFile]
    // by init.
    unsafe { files.as_ref() }.copied().unwrap_or_default()
}

/// The boot file with qid path `path`.
fn file(path: u64) -> Option<&'static BootFile> {
    let i = path.checked_sub(QFILE0)?;
    boot().get(usize::try_from(i).ok()?)
}

/// The mode of a directory and of a boot file, as Plan 9's devroot
/// gives them: both 0555, the directory's with DMDIR, as addbootfile
/// and addrootdir give them.
const DIR_MODE: u32 = DMDIR | 0o555;
const FILE_MODE: u32 = 0o555;

/// The owner of the tree, as Plan 9's devroot gives it: eve, as
/// devproc's is.
const USER: &str = "eve";

/// A stat record for the file with `qid`, as Plan 9's rootgen gives
/// it: the root's name is "#/", boot's "boot", a file's its name.
fn stat_for(qid: &Qid) -> crate::Result<Stat> {
    let (name, mode, length) = match qid.path {
        QDIR => ("#/".into(), DIR_MODE, 0),
        QBOOT => ("boot".into(), DIR_MODE, 0),
        path => {
            let f = file(path).ok_or(ENONEXIST)?;
            (f.name.into(), FILE_MODE, f.data.len() as u64)
        }
    };
    Ok(Stat {
        qid: *qid,
        vers: 0,
        mode,
        atime: 0,
        mtime: 0,
        length,
        name,
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    })
}

/// The entries of the root directory, in the order a read of it lists
/// them: boot itself, then the directories that model the binds.
const ENTRIES: &[&str] = &["boot", "bin", "dev", "env", "fd", "net", "proc"];

/// The channel the root entry `name` walks to, or None if there is no
/// such entry: boot and bin the boot directory, dev, env, fd and
/// proc their devices' roots, unopened, as an attach gives them.
/// Env's
/// attach is the plain #e one, carrying no group, so the channel
/// shows the current process's environment, as devenv's envgrp
/// gives it, and not the #ec configuration group.
fn entry(name: &str) -> Option<Arc<Chan>> {
    match name {
        "boot" | "bin" => Some(Chan::new(&ROOT, Qid { path: QBOOT, kind: QTDIR })),
        // An attach of #c, #e or #p has nothing to fail it: their
        // roots are in their devices' tables, as newproc's open of
        // #c/cons is, and a plain #e attach names no group to make.
        "dev" => Some(devcons::CONS.attach("").expect("devcons attach")),
        "env" => Some(devenv::ENV.attach("").expect("devenv attach")),
        "fd" => Some(devdup::DUP.attach("").expect("devdup attach")),
        "net" => Some(devip::IP.attach("").expect("devip attach")),
        "proc" => Some(devproc::PROC.attach("").expect("devproc attach")),
        _ => None,
    }
}

/// A stat record for the root entry `name`, and its device's letter,
/// as a read of the root lists it: bin is the boot directory under
/// that name, and dev, env, fd and proc are their devices' roots, with
/// their qids and modes — env's 0775, as devenv gives #e, where the
/// others are 0555.  Env's version is 0 here: the group's version is
/// the current process's to report, through #e's own stat, and a
/// read of the root has no one process's group to take it from.
fn entry_stat(name: &str) -> (char, Stat) {
    let (dc, qid, mode) = match name {
        "dev" => ('c', Qid { path: 0, kind: QTDIR }, DIR_MODE),
        "env" => ('e', Qid { path: 0, kind: QTDIR }, DMDIR | 0o775),
        "fd" => ('d', Qid { path: 0, kind: QTDIR }, DIR_MODE),
        "net" => ('I', Qid { path: 0, kind: QTDIR }, DIR_MODE),
        "proc" => ('p', Qid { path: 0, kind: QTDIR }, DIR_MODE),
        _ => ('/', Qid { path: QBOOT, kind: QTDIR }, DIR_MODE),
    };
    let stat = Stat {
        qid,
        vers: 0,
        mode,
        atime: 0,
        mtime: 0,
        length: 0,
        name: name.into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    };
    (dc, stat)
}

/// Read a directory as 9P stat records, as devproc's read_dir does:
/// the root lists its entries, boot lists its files, the whole list
/// sliced by the offset.
fn read_dir(c: &Chan, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
    let mut bytes = Vec::new();
    match c.qid().path {
        QDIR => {
            for name in ENTRIES {
                let (dc, stat) = entry_stat(name);
                bytes.extend_from_slice(&stat.encode(dc));
            }
        }
        QBOOT => {
            for (i, _) in boot().iter().enumerate() {
                bytes.extend_from_slice(
                    &stat_for(&Qid { path: QFILE0 + i as u64, kind: QTFILE })?.encode('/'),
                );
            }
        }
        _ => return Err(ENOTDIR),
    }
    Ok(dev::readstr(offset, buf, &bytes))
}

impl Dev for Root {
    fn dc(&self) -> char {
        '/'
    }

    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&ROOT, Qid { path: QDIR, kind: QTDIR }))
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            // An entry that is another device's root walks on in that
            // device, as name resolution walks an element at a time
            // through whichever device holds the channel.
            if c.dev().dc() != '/' {
                c = c.dev().walk(&c, &[elem])?;
                continue;
            }
            c = match c.qid().path {
                // .. is the root, from boot and from the root itself, as
                // rootgen gives for DEVDOTDOT.  From dev, env or proc it
                // is that device's root, as its own walk gives: there
                // is no path back to here, as channels hold no name.
                QDIR | QBOOT if *elem == ".." => Chan::new(&ROOT, Qid { path: QDIR, kind: QTDIR }),
                QDIR => entry(elem).ok_or(ENONEXIST)?,
                QBOOT => {
                    let i = boot().iter().position(|f| f.name == *elem).ok_or(ENONEXIST)?;
                    Chan::new(&ROOT, Qid { path: QFILE0 + i as u64, kind: QTFILE })
                }
                _ => return Err(ENOTDIR),
            };
        }
        Ok(c)
    }

    /// Open as Plan 9's rootopen, whose devopen is given no table to find
    /// the file's mode in, so no permission is checked: only a directory's
    /// open is OREAD only.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind == QTDIR && omode != OREAD {
            return Err(EPERM);
        }
        let length = file(c.qid().path).map_or(0, |f| f.data.len() as u64);
        Ok(Chan::opened(&ROOT, *c.qid(), openmode(omode)?, length))
    }

    /// Stat the file on `c`, as Plan 9's rootstat does.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        Ok(('/', stat_for(c.qid())?))
    }

    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        if c.qid().kind == QTDIR {
            return read_dir(c, buf, offset);
        }
        let f = file(c.qid().path).ok_or(ENOTSUP)?;
        Ok(dev::readstr(offset, buf, f.data))
    }

    fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
        Err(EGREG)
    }

    fn close(&self, _c: &Chan) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::OWRITE;
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::pgrp::Pgrp;

    static FILES: &[BootFile] =
        &[BootFile { name: "echo", data: b"echo's image" }, BootFile { name: "cat", data: b"cat" }];

    /// What a read of `c` at `offset` gives, into a buffer of `n` bytes.
    fn read(c: &Arc<Chan>, offset: u64, n: usize) -> crate::Result<std::vec::Vec<u8>> {
        let mut buf = std::vec![0u8; n];
        let m = c.dev().read(c, &mut buf, offset)?;
        buf.truncate(m as usize);
        Ok(buf)
    }

    #[test]
    fn bin_reads_a_registered_file() {
        init(&FILES);
        let c =
            open_name("/bin/echo", OREAD, &Pgrp::new(), &crate::dev::root()).expect("/bin/echo");
        assert_eq!(c.length(), 12, "the image's length");
        assert_eq!(read(&c, 0, 100).expect("a read"), b"echo's image");
        assert_eq!(read(&c, 7, 3).expect("a read from an offset"), b"ima");
        assert_eq!(read(&c, 12, 100).expect("the end"), b"");

        let c = open_name("#//boot/cat", OREAD, &Pgrp::new(), &crate::dev::root())
            .expect("#//boot/cat");
        assert_eq!(read(&c, 0, 100).expect("a read"), b"cat", "the same files through #/");
    }

    #[test]
    fn boot_is_as_plan9s() {
        init(&FILES);
        // The directories are 0555, and open OREAD only.
        assert_eq!(
            open_name("/bin", OREAD, &Pgrp::new(), &crate::dev::root()).expect("/bin").qid().kind,
            QTDIR
        );
        assert_eq!(
            open_name("#/", OREAD, &Pgrp::new(), &crate::dev::root()).expect("#/").qid().kind,
            QTDIR
        );
        assert_eq!(
            open_name("/bin", OWRITE, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("/bin".into(), EPERM))
        );

        // A file's open checks no permission, as rootopen's, and its write
        // is Egreg, as rootwrite's.
        let c = open_name("/bin/echo", OWRITE, &Pgrp::new(), &crate::dev::root())
            .expect("a write open");
        assert_eq!(c.dev().write(&c, b"x", 0), Err(EGREG));

        assert_eq!(
            open_name("/bin/nosuch", OREAD, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("/bin/nosuch".into(), ENONEXIST))
        );
        assert_eq!(
            open_name("/bin/echo/x", OREAD, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("/bin/echo".into(), ENOTDIR))
        );
        assert_eq!(
            open_name("#//nosuch", OREAD, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("#//nosuch".into(), ENONEXIST)),
            "no such entry in the root"
        );
    }

    #[test]
    fn boot_is_empty_until_registered() {
        assert_eq!(
            open_name("/bin/echo", OREAD, &Pgrp::new(), &crate::dev::root()).err(),
            Some(Error::Name("/bin/echo".into(), ENONEXIST))
        );
    }

    /// The names in a directory read, decoded one record at a time.
    fn names(buf: &[u8]) -> Vec<String> {
        let mut names = Vec::new();
        let mut rest = buf;
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize + 2;
            let (_, s) = Stat::decode(&rest[..size]).expect("a record");
            names.push(s.name);
            rest = &rest[size..];
        }
        names
    }

    #[test]
    fn the_root_holds_the_bound_directories() {
        init(&FILES);
        let pgrp = Pgrp::new();
        let root = crate::dev::root();
        // dev, env and proc walk to their devices' roots, and on
        // into them, through / and through #/ alike: r9's root models
        // the binds, where Plan 9's #/ holds only boot.
        for (name, dc) in [
            ("/dev", 'c'),
            ("/env", 'e'),
            ("/net", 'I'),
            ("/proc", 'p'),
            ("#//dev", 'c'),
            ("#//env", 'e'),
            ("#//net", 'I'),
            ("#//proc", 'p'),
        ] {
            let c = open_name(name, OREAD, &pgrp, &root).expect(name);
            assert_eq!((c.dev().dc(), c.qid().path, c.qid().kind), (dc, 0, QTDIR), "{name}");
        }
        let c = open_name("/dev/cons", OWRITE, &pgrp, &root).expect("/dev/cons");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 1), "cons, through the entry");
        let c = open_name("#//dev/time", OREAD, &pgrp, &root).expect("#//dev/time");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 2), "time, through #/");
        // A walk of several elements crosses into the entry's device.
        let c = ROOT.walk(&root, &["dev", "cons"]).expect("dev/cons in one walk");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 1), "walked on in #c");
        let c = ROOT.walk(&root, &["bin", "echo"]).expect("bin/echo in one walk");
        assert_eq!(c.qid().kind, QTFILE, "walked on in boot");
        // Env's channel is a plain #e attach, with no group of its
        // own, so it shows the current process's environment and not
        // the configuration group's; and .. from it is #e's root, as
        // a walk crossing into #e gives.
        let c = ROOT.walk(&root, &["env"]).expect("env in one walk");
        assert!(c.egrp().is_none(), "no group of its own, as a plain #e");
        let c = ROOT.walk(&root, &["env", ".."]).expect("env/.. in one walk");
        assert_eq!((c.dev().dc(), c.qid().path, c.qid().kind), ('e', 0, QTDIR), ".. stays in #e");
        // A variable under /env is the current process's, and there
        // is none here to have one.
        assert_eq!(
            open_name("/env/x", OREAD, &pgrp, &root).err(),
            Some(Error::Name("/env/x".into(), ENONEXIST)),
            "no current process, no x"
        );
        // / itself is the root, and opens OREAD only, as #/ does.
        let c = open_name("/", OREAD, &pgrp, &root).expect("/");
        assert_eq!((c.dev().dc(), c.qid().path, c.qid().kind), ('/', QDIR, QTDIR), "the root");
        assert_eq!(
            open_name("/", OWRITE, &pgrp, &root).err(),
            Some(Error::Name("/".into(), EPERM)),
            "a write of the root"
        );
    }

    #[test]
    fn stat_and_dir_read_follow_plan9() {
        init(&FILES);
        let pgrp = Pgrp::new();
        let (dc, s) = ROOT
            .stat(&open_name("#/", OREAD, &pgrp, &crate::dev::root()).expect("#/"))
            .expect("stat #/");
        assert_eq!(dc, '/', "the device's letter");
        assert_eq!(s.name, "#/", "the root's name");
        assert_eq!(s.mode, DMDIR | 0o555, "the root's mode");
        assert_eq!(s.uid, "eve", "the root's owner");
        let (_, s) = ROOT
            .stat(&open_name("/bin", OREAD, &pgrp, &crate::dev::root()).expect("/bin"))
            .expect("stat /bin");
        assert_eq!(s.name, "boot", "boot's name");
        assert_eq!(s.mode, DMDIR | 0o555, "boot's mode");
        let (_, s) = ROOT
            .stat(&open_name("/bin/echo", OREAD, &pgrp, &crate::dev::root()).expect("/bin/echo"))
            .expect("stat /bin/echo");
        assert_eq!(s.name, "echo", "the file's name");
        assert_eq!(s.mode, 0o555, "a boot file is executable");
        assert_eq!(s.length, 12, "the file's length");
        assert_eq!(
            ROOT.stat(&Chan::new(&ROOT, Qid { path: QFILE0 + 99, kind: QTFILE })).err(),
            Some(ENONEXIST),
            "no file, no stat"
        );

        // A directory read is its entries' stat records, sliced by the
        // offset, as a directory read is.
        let c = open_name("#/", OREAD, &pgrp, &crate::dev::root()).expect("#/");
        let buf = read(&c, 0, 4096).expect("a dir read");
        assert_eq!(
            names(&buf),
            ["boot", "bin", "dev", "env", "fd", "net", "proc"],
            "the root's entries"
        );
        // Each entry's record is its directory's: bin the boot
        // directory under that name, dev, env, fd and proc their
        // devices' roots, with their letters, qids and modes.
        let mut rest = &buf[..];
        let mut records = Vec::new();
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize + 2;
            records.push(Stat::decode(&rest[..size]).expect("a record"));
            rest = &rest[size..];
        }
        let got: Vec<_> = records
            .iter()
            .map(|(dc, s)| (*dc, s.name.as_str(), s.qid.path, s.qid.kind, s.mode))
            .collect();
        assert_eq!(
            got,
            [
                ('/', "boot", QBOOT, QTDIR, DMDIR | 0o555),
                ('/', "bin", QBOOT, QTDIR, DMDIR | 0o555),
                ('c', "dev", 0, QTDIR, DMDIR | 0o555),
                ('e', "env", 0, QTDIR, DMDIR | 0o775),
                ('d', "fd", 0, QTDIR, DMDIR | 0o555),
                ('I', "net", 0, QTDIR, DMDIR | 0o555),
                ('p', "proc", 0, QTDIR, DMDIR | 0o555),
            ],
            "the entries' records"
        );
        let c = open_name("/bin", OREAD, &pgrp, &crate::dev::root()).expect("/bin");
        let buf = read(&c, 0, 4096).expect("a dir read");
        assert_eq!(names(&buf), ["echo", "cat"], "boot's files, in order");
        let first = u16::from_le_bytes([buf[0], buf[1]]) as usize + 2;
        assert_eq!(
            names(&read(&c, first as u64, 4096).expect("a read from an offset")),
            ["cat"],
            "the offset skips the first record"
        );
        assert_eq!(read(&c, buf.len() as u64, 4096).expect("the end"), b"");
    }
}
