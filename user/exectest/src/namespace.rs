//! Exercise the copied mount table and the current directory through
//! the real guest syscalls.

use core::ffi::CStr;
use libc::{
    MREPL, OREAD, RFFDG, RFNAMEG, RFPROC, bind, chdir, close, exits, open, rerrstr, rfork, unmount,
    wait,
};

const BIN: &CStr = c"/bin";
const TIME: &CStr = c"/bin/time";

fn time_exists(failed: &str) {
    let fd = open(TIME, OREAD);
    if fd < 0 || close(fd) != 0 {
        exits(failed);
    }
}

fn time_missing(failed: &str) {
    if open(TIME, OREAD) != -1 {
        exits(failed);
    }
    let mut err = [0; 128];
    rerrstr(&mut err);
    if !err.starts_with(b"'/bin/time' file does not exist\0") {
        exits(failed);
    }
}

pub(super) fn smoke() {
    time_missing("namespace: /bin/time should start absent");
    if bind(c"/dev", BIN, MREPL) < 0 {
        exits("namespace: bind");
    }
    time_exists("namespace: parent cannot see binding");

    let pid = rfork(RFPROC | RFFDG | RFNAMEG);
    if pid < 0 {
        exits("namespace: rfork");
    }
    if pid == 0 {
        time_exists("namespace: child did not inherit binding");
        if unmount(None, BIN) != 0 {
            exits("namespace: child unmount");
        }
        time_missing("namespace: child still sees binding");
        exits("");
    }
    let Some(w) = wait() else {
        exits("namespace: wait");
    };
    if w.pid != pid {
        exits("namespace: waited for wrong child");
    }
    if !w.msg().is_empty() {
        let message = core::str::from_utf8(w.msg()).unwrap_or("invalid child status");
        libc::fprint(2, format_args!("{message}\n"));
        exits("namespace: child failed");
    }
    time_exists("namespace: child unmount removed parent's binding");

    if unmount(None, BIN) != 0 {
        exits("namespace: parent unmount");
    }
    time_missing("namespace: parent still sees binding after unmount");

    // The current directory: chdir to /dev, and time is there by its
    // relative name; a file is no directory to chdir to, and neither
    // is no name at all.
    if chdir(c"/dev") != 0 {
        exits("namespace: chdir /dev");
    }
    let fd = open(c"time", OREAD);
    if fd < 0 || close(fd) != 0 {
        exits("namespace: relative time");
    }
    if chdir(c"time") != -1 {
        exits("namespace: chdir to a file");
    }
    let mut err = [0; 128];
    rerrstr(&mut err);
    if !err.starts_with(b"not a directory\0") {
        exits("namespace: chdir to a file's error");
    }
    if chdir(c"") != -1 {
        exits("namespace: chdir of nothing");
    }
    rerrstr(&mut err);
    if !err.starts_with(b"empty file name\0") {
        exits("namespace: chdir of nothing's error");
    }
    // .. from /dev stays in #c, as its walk gives, so time is still
    // there; the root is reached by its absolute name.
    if chdir(c"..") != 0 {
        exits("namespace: chdir ..");
    }
    let fd = open(c"time", OREAD);
    if fd < 0 || close(fd) != 0 {
        exits("namespace: .. stayed in /dev");
    }

    // A child inherits the directory, and its own chdir leaves the
    // parent where it stands.
    let pid = rfork(RFPROC | RFFDG);
    if pid < 0 {
        exits("namespace: rfork for dot");
    }
    if pid == 0 {
        let fd = open(c"time", OREAD);
        if fd < 0 || close(fd) != 0 {
            exits("namespace: child did not inherit dot");
        }
        if chdir(c"/bin") != 0 {
            exits("namespace: child chdir /bin");
        }
        let fd = open(c"echo", OREAD);
        if fd < 0 || close(fd) != 0 {
            exits("namespace: relative echo");
        }
        exits("");
    }
    let Some(w) = wait() else {
        exits("namespace: wait for dot");
    };
    if w.pid != pid || !w.msg().is_empty() {
        exits("namespace: dot child failed");
    }
    let fd = open(c"time", OREAD);
    if fd < 0 || close(fd) != 0 {
        exits("namespace: child's chdir moved the parent");
    }
    if chdir(c"/") != 0 {
        exits("namespace: chdir /");
    }
    let fd = open(c"dev/time", OREAD);
    if fd < 0 || close(fd) != 0 {
        exits("namespace: dev/time from the root");
    }
    libc::fprint(1, format_args!("namespace smoke: ok\n"));
}
