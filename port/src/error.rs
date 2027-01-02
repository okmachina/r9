//! Error strings, as Plan 9's port/error.h, and the errors a syscall reports.

use alloc::string::String;

pub const EBADARG: &str = "bad arg in system call";
/// A bad character in a file name, as Plan 9's Ebadchar: a rename to
/// a name with a slash in it, which no directory holds.
pub const EBADCHAR: &str = "bad character in file name";
pub const EBADFD: &str = "fd out of range or not open";
pub const EBADSHARP: &str = "unknown device in # filename";
pub const EBADTIMECTL: &str = "bad time control";
pub const EBADUSEFD: &str = "inappropriate use of fd";
pub const EBADEXEC: &str = "exec header invalid";
/// A bad ctl message, as Plan 9's Ebadctl: a ctl write whose command
/// devproc doesn't know, or whose command the process can't take.
pub const EBADCTL: &str = "bad control message";
pub const ECONNREFUSED: &str = "connection refused";
pub const ECONNRESET: &str = "connection reset";
pub const EEMPTYNAME: &str = "empty file name";
pub const EEXECDIR: &str = "cannot exec directory";
/// A file already exists, as Plan 9's Eexist.
pub const EEXIST: &str = "file exists";
pub const EGREG: &str = "jmk added reentrancy for threads";
/// The named pipe was closed on the other side: Plan 9's Ehungup,
/// "i/o on hungup channel" (error.h). A read past a hung-up queue's EOFs,
/// and a write on a closed pipe, report this.
pub const EHUNGUP: &str = "i/o on hungup channel";
pub const EINUSE: &str = "device or object already in use";
pub const EISDIR: &str = "file is a directory";
/// Renaming a mount point, as Plan 9's Eismtpt: which of the mount
/// point and what is mounted on it would be renamed is ambiguous.
pub const EISMTPT: &str = "is a mount point";
/// The two sides of a mount are not both directories, as Plan 9's
/// Emount, "inconsistent mount" (error.h).
pub const EMOUNT: &str = "inconsistent mount";
pub const ENAMETOOLONG: &str = "name too long";
pub const ENEGOFF: &str = "negative i/o offset";
/// A mount is not allowed here, as Plan 9's Enoattach,
/// "mount/attach disallowed" (error.h).
pub const ENOATTACH: &str = "mount/attach disallowed";
pub const ENOCHILD: &str = "no living children";
pub const ENOFD: &str = "no free file descriptors";
pub const ENOROUTE: &str = "no route to host";
pub const ENONEXIST: &str = "file does not exist";
pub const ENOMEM: &str = "kernel allocate failed";
/// The process has no saved registers, as Plan 9's Enoreg.
pub const ENOREG: &str = "process has no saved registers";
pub const ENOTSUP: &str = "not supported";
pub const ENOTDIR: &str = "not a directory";
pub const ENOVMEM: &str = "virtual memory allocation failed";
pub const EPERM: &str = "permission denied";
/// The process died, as Plan 9's Eprocdied: a /proc file's process
/// exited, or its slot was taken by another.
pub const EPROCDIED: &str = "process died";
/// A read or write shorter than the file's fixed record, as Plan 9's
/// Eshort: the cursor file read into a buffer under its 72 bytes, and a
/// mousein write with a field missing.
pub const ESHORT: &str = "short read";
pub const ESOVERLAP: &str = "segments overlap";
/// The name is not mounted, as Plan 9's Eunmount, "not mounted"
/// (error.h).
pub const ETOOBIG: &str = "read or write too large";
/// A read or write too small, as Plan 9's Etoosmall.
pub const ETOOSMALL: &str = "read or write too small";
pub const EUNMOUNT: &str = "not mounted";
/// The mount is not in the union, as Plan 9's Eunion, "not in union"
/// (error.h).
pub const EUNION: &str = "not in union";
/// A nonblocking read or write that cannot proceed now (r9's
/// ONONBLOCK channels, #184): Plan 9 has no such error — its
/// qnoblock drops over-limit blocks and reports them written —
/// but a channel that promises not to block must say so when it
/// cannot move bytes, rather than drop them silently or wait.
/// The C ABI maps this to EAGAIN.
pub const EWOULDBLOCK: &str = "i/o would block";

/// An error as a syscall reports it: one of the strings above, or one from
/// resolving a name, which shows the name, as Plan 9's namelenerror does,
/// or a string of the caller's own, as a 9P server's Rerror is.
#[derive(Debug, PartialEq)]
pub enum Error {
    Str(&'static str),
    /// The part of the name to show, shortened to fit, and the error.
    Name(String, &'static str),
    /// A string of the caller's own, written as it stands.
    Msg(String),
}

impl From<&'static str> for Error {
    fn from(err: &'static str) -> Error {
        Error::Str(err)
    }
}

impl Error {
    /// Write the error's text into `buf`, as much as fits, ending on a
    /// character, and return its length, as Plan 9's snprint does.  A name
    /// is quoted as Plan 9's %#q quotes it, always, with its quotes doubled,
    /// and followed by a space and the error.
    pub fn text(&self, buf: &mut [u8]) -> usize {
        let mut t = Text { buf, n: 0, full: false };
        match self {
            Error::Str(err) => t.put(err),
            Error::Msg(err) => t.put(err),
            Error::Name(name, err) => {
                t.put("'");
                for (i, part) in name.split('\'').enumerate() {
                    if i > 0 {
                        t.put("''");
                    }
                    t.put(part);
                }
                t.put("' ");
                t.put(err);
            }
        }
        t.n
    }
}

/// A buffer being filled with text, which stops at the first string that
/// doesn't fit, after as many of its characters as do.
struct Text<'a> {
    buf: &'a mut [u8],
    n: usize,
    full: bool,
}

impl Text<'_> {
    fn put(&mut self, s: &str) {
        if self.full {
            return;
        }
        let k = s.floor_char_boundary(s.len().min(self.buf.len() - self.n));
        self.buf[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        self.full = k < s.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(err: &Error, len: usize) -> String {
        let mut buf = alloc::vec![0u8; len];
        let n = err.text(&mut buf);
        String::from_utf8(buf[..n].to_vec()).expect("UTF-8")
    }

    #[test]
    fn texts() {
        assert_eq!(text(&Error::Str(EPERM), 128), "permission denied");
        let missing = Error::Name("/dev/nope".into(), ENONEXIST);
        assert_eq!(text(&missing, 128), "'/dev/nope' file does not exist");
        assert_eq!(text(&Error::Name("it's".into(), EPERM), 128), "'it''s' permission denied", "a quote doubled");
        assert_eq!(text(&Error::Name("plain".into(), EPERM), 128), "'plain' permission denied", "always quoted");
        assert_eq!(text(&missing, 7), "'/dev/n", "cut to fit");
        assert_eq!(text(&Error::Name("aé".into(), EPERM), 3), "'a", "on a character");
        assert_eq!(text(&Error::Name("é".into(), EPERM), 128).len(), "'é' permission denied".len());
    }
}
