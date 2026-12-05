//! Exercise the copied mount table through the real guest syscalls.

use core::ffi::CStr;
use libc::{
    MREPL, OREAD, RFFDG, RFNAMEG, RFPROC, bind, close, exits, open, rerrstr, rfork, unmount, wait,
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
    libc::fprint(1, format_args!("namespace smoke: ok\n"));
}
