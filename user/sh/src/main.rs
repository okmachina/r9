//! A shell that runs simple commands as Plan 9's rc does: it prompts "% ",
//! reads a command, splits it into words with rc's quotes and comments,
//! finds the program as rc's searchpath does, and forks, execs and waits.
//! A failed exec prints the word and the error, as rc's Execute, and a
//! command's failing status prints nothing, as in rc.  At the end of its
//! input, it exits with the last command's status.  rc's other syntax isn't
//! built, so it isn't called rc.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use libc::{
    ERRMAX, Errstr, Lines, close, dup, exec, exits, fork, fprint, pipe, read, rerrstr, wait,
    werrstr, write,
};
use sh::{MAXSTAGES, Parsed, Stage, file, parse, words};

/// The longest command, its lines together, as a Biobuf's.
const CMDSIZE: usize = 8 * 1024;

/// Run the command whose `n` words parse left in `cmd`, as rc's Xsimple:
/// fork, then in the child exec it, and in the parent wait for it, as rc's
/// Waitfor, setting `status` to its exit's.  Return the status's length.
/// Failing to fork, it's rc's "try again".
fn run(cmd: &[u8], n: usize, status: &mut [u8]) -> usize {
    let pid = fork();
    if pid < 0 {
        fprint(2, format_args!("sh: try again: {Errstr}\n"));
        return copy(status, b"try again");
    }
    if pid == 0 {
        execute(cmd, n);
    }
    while let Some(w) = wait() {
        if w.pid == pid {
            return copy(status, w.msg());
        }
    }
    0
}

/// Run a pipeline, as rc's Xpipe: for each joint, make a pipe; fork a
/// process per stage, wiring the pipe ends onto stdin and stdout; and wait
/// for all the stages, setting `status` to the last stage's exit.  Return
/// the status's length.  The leftmost stage reads the shell's stdin, the
/// rightmost writes its stdout.  A failing pipe or fork is rc's "try
/// again": the pipe ends are closed and the stages already forked are left
/// to be reaped by the next wait, rather than waited for here, since a
/// stage reading the shell's stdin would hang the wait.
fn run_pipeline(
    cmd: &[u8],
    stages: [Stage; MAXSTAGES],
    nstages: usize,
    status: &mut [u8],
) -> usize {
    let mut pids = [0i32; MAXSTAGES];
    // The read end of the pipe feeding this stage, or -1 for the first.
    let mut prev = -1;
    for i in 0..nstages {
        // A pipe for this stage's stdout, unless it's the last stage.
        let mut p = [-1; 2];
        if i + 1 < nstages && pipe(&mut p) < 0 {
            if prev >= 0 {
                close(prev);
            }
            fprint(2, format_args!("sh: try again: {Errstr}\n"));
            return copy(status, b"try again");
        }
        let pid = fork();
        if pid < 0 {
            if i + 1 < nstages {
                close(p[0]);
                close(p[1]);
            }
            if prev >= 0 {
                close(prev);
            }
            fprint(2, format_args!("sh: try again: {Errstr}\n"));
            return copy(status, b"try again");
        }
        if pid == 0 {
            if prev >= 0 {
                dup(prev, 0);
                close(prev);
            }
            if i + 1 < nstages {
                dup(p[1], 1);
                close(p[0]);
                close(p[1]);
            }
            execute(&cmd[stages[i].offset as usize..], stages[i].count as usize);
        }
        pids[i] = pid;
        if prev >= 0 {
            close(prev);
        }
        if i + 1 < nstages {
            close(p[1]);
            prev = p[0];
        } else {
            prev = -1;
        }
    }
    if prev >= 0 {
        close(prev);
    }
    // Wait for all the stages, not just the next child to exit: a wait
    // reaps any child, so one from an earlier failed pipeline is ignored
    // and the wait goes on.  The status is the last stage's.
    let mut done = [false; MAXSTAGES];
    let mut ndone = 0;
    let mut slen = 0;
    while ndone < nstages {
        match wait() {
            Some(w) => {
                for (i, &pid) in pids[..nstages].iter().enumerate() {
                    if pid == w.pid && !done[i] {
                        done[i] = true;
                        ndone += 1;
                        if i == nstages - 1 {
                            slen = copy(status, w.msg());
                        }
                        break;
                    }
                }
            }
            None => break,
        }
    }
    slen
}

/// Exec the command, in the child, as rc's Execute, then, if that fails, say
/// why and exit, as rc's execforkexec does.  The heap the words' array uses
/// is the child's, so it goes when the child does.
fn execute(cmd: &[u8], n: usize) -> ! {
    let argv: Vec<_> = words(cmd, n).collect();
    let word = argv[0].to_bytes();
    let mut buf = [0; 1024];
    match file(word, &mut buf) {
        Some(f) => {
            exec(f, &argv);
        }
        None => werrstr("command name too long"),
    }
    let mut err = [0; ERRMAX];
    rerrstr(&mut err);
    let err = &err[..err.iter().position(|&b| b == 0).unwrap_or(0)];
    for s in [word, b": ", err, b"\n"] {
        write(2, s);
    }
    let mut msg = [0; ERRMAX];
    let n = copy(&mut msg, b"can't exec: ");
    let n = n + copy(&mut msg[n..], err);
    exits(core::str::from_utf8(&msg[..n]).unwrap_or("can't exec"))
}

/// Copy as much of `src` as fits into `dst`, and return how much.
fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

#[unsafe(no_mangle)]
extern "C" fn main(_argc: usize, _argv: *const *const u8) {
    let mut lines = Lines::default();
    let mut cmd = [0u8; CMDSIZE];
    let mut status = [0u8; ERRMAX];
    let mut slen = 0;
    let mut len = 0;
    loop {
        write(2, if len == 0 { b"% " } else { b"\t" });
        let Some(line) = lines.next(|buf| read(0, buf)) else {
            exits(core::str::from_utf8(&status[..slen]).unwrap_or("sh"));
        };
        if len + line.len() > CMDSIZE {
            fprint(2, format_args!("sh: command too long\n"));
            len = 0;
            continue;
        }
        cmd[len..len + line.len()].copy_from_slice(line);
        len += line.len();
        match parse(&mut cmd[..len]) {
            Parsed::More => continue,
            Parsed::Words(0) => {}
            Parsed::Words(n) => slen = run(&cmd[..len], n, &mut status),
            Parsed::Pipeline(stages, nstages) => {
                slen = run_pipeline(&cmd[..len], stages, nstages, &mut status)
            }
            Parsed::Unbuilt(c) => {
                fprint(2, format_args!("sh: rc's {} isn't built\n", c as char));
            }
            Parsed::EmptyStage => {
                fprint(2, format_args!("sh: empty stage in pipeline\n"));
            }
            Parsed::TooManyStages => {
                fprint(2, format_args!("sh: too many stages in pipeline\n"));
            }
        }
        len = 0;
    }
}
